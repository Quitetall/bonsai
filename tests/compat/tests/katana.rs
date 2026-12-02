#![cfg(unix)]
//! The Katana contract (`katana/crates/katana/src/{bonsai,oracle}.rs`).
//!
//! Katana runs these exact shell strings in a repository and hands the output to an agent:
//! a refresh (`graph snapshot --discover --require-fresh-scip --ref main`), then a BQL query
//! against `.bonsai/facts.db`, and `check --root .` as its architecture oracle.

use bonsai_compat::{bonsai_bin, Repo};
use serde_json::Value;
use std::process::Command;

const REFRESH: &str = "bonsai graph --root . snapshot --discover --require-fresh-scip --ref main";

fn query(bql: &str) -> String {
    format!("bonsai graph --root . query --db .bonsai/facts.db --snapshot main --bql '{bql}'")
}

/// Runs a Katana command string through `sh -c`, with `bonsai` on PATH resolving to the
/// binary under test (linked under that name, so a `bonsai-next` build works too).
/// Returns (exit code, stdout, stderr).
fn sh(repo: &Repo, command: &str) -> (Option<i32>, String, String) {
    let shim = tempfile::tempdir().expect("shim dir");
    std::os::unix::fs::symlink(bonsai_bin(), shim.path().join("bonsai")).expect("link bonsai");
    let path = format!(
        "{}:{}",
        shim.path().display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let out = Command::new("sh")
        .args(["-c", command])
        .current_dir(repo.path())
        .env("PATH", path)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("run sh");
    (
        out.status.code(),
        String::from_utf8(out.stdout).expect("UTF-8 stdout"),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn indexed_repo() -> Repo {
    let repo = Repo::from_fixture("layered");
    repo.touch_newest("index.scip");
    repo.commit("layered fixture");
    repo
}

#[test]
fn refresh_then_impact_and_dependency_queries_return_entities() {
    let repo = indexed_repo();
    let (code, out, err) = sh(&repo, REFRESH);
    assert_eq!(code, Some(0), "refresh failed: {err}");
    let snapshot: Value = serde_json::from_str(&out).expect("snapshot prints JSON");
    assert!(snapshot["id"]
        .as_str()
        .is_some_and(|id| id.starts_with("b3:")));
    assert!(snapshot["fact_count"].as_u64().is_some_and(|n| n > 0));

    let (code, out, err) = sh(
        &repo,
        &format!(
            "{REFRESH} && {}",
            query("IMPACT scip:file/src/core/helper.rs DEPTH 2")
        ),
    );
    assert_eq!(code, Some(0), "impact query failed: {err}");
    // The refresh prints its own document first; the query's document is the last one.
    let impact = last_json(&out);
    assert_eq!(
        impact["entities"],
        serde_json::json!(["scip:file/src/app/mod.rs", "scip:file/src/core/mod.rs"])
    );
    assert!(impact["supporting_facts"]
        .as_array()
        .is_some_and(|f| !f.is_empty()));

    let (code, out, err) = sh(
        &repo,
        &query("DEPENDENCIES scip:file/src/app/mod.rs DEPTH 1"),
    );
    assert_eq!(code, Some(0), "dependency query failed: {err}");
    let deps: Value = serde_json::from_str(&out).expect("query prints JSON");
    assert_eq!(
        deps["entities"],
        serde_json::json!(["scip:file/src/core/helper.rs", "scip:file/src/core/mod.rs"])
    );
}

#[test]
fn refresh_refuses_a_stale_index() {
    let repo = indexed_repo();
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(120);
    std::fs::File::options()
        .write(true)
        .open(repo.path().join("src/app/mod.rs"))
        .and_then(|f| f.set_modified(later))
        .expect("touch source");
    let (code, _, err) = sh(&repo, REFRESH);
    assert_ne!(code, Some(0), "a stale index must fail the refresh");
    assert!(
        err.contains("stale"),
        "stderr should say the index is stale: {err}"
    );
}

#[test]
fn check_oracle_runs_from_the_repository_root() {
    let repo = indexed_repo();
    let (code, _, err) = sh(&repo, "bonsai check --root .");
    assert_eq!(
        code,
        Some(0),
        "check on a repo without rules must pass: {err}"
    );
}

/// Splits concatenated pretty-printed JSON documents and returns the last one.
fn last_json(out: &str) -> Value {
    let mut stream = serde_json::Deserializer::from_str(out).into_iter::<Value>();
    let mut last = None;
    for doc in stream.by_ref() {
        last = Some(doc.expect("valid JSON document"));
    }
    last.expect("at least one JSON document")
}
