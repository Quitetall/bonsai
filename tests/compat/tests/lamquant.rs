//! The LamQuant contract: its `bonsai.toml` shape, its `bonsai.lean.json` baseline with
//! free-text `_note` keys, and a locked blueprint under `.bonsai/blueprints/` (lock schema v2).
//! LamQuant runs `bonsai check` in CI and in its pre-commit hook.

use bonsai_compat::{assert_openwarrant_report, target, Repo, Target};

/// The key set LamQuant's 4,250-line `bonsai.toml` uses, in its layout.
const LAMQUANT_STYLE_TOML: &str = r#"[bonsai]
root = "."
version = 1
skip = [
    "target",
    ".git",
    ".bonsai",
    # comments inside arrays are kept by LamQuant's text-editing tools
    "data",
]

[[node]]
id = "docs"
kind = "composite"
plane = "docs"
parent = "."
anchors = ["docs"]

[node.facets]
language = "markdown"
plane = "docs"

[[node]]
id = "codecs"
kind = "composite"
plane = "code"
parent = "."
anchors = ["codecs"]

[node.facets]
language = "rust"
"#;

fn json_check(repo: &Repo) -> bonsai_compat::Run {
    repo.bonsai(&["check", "--root", ".", "--no-cache", "--format", "json"])
}

#[test]
fn lamquant_style_config_loads_and_passes() {
    let repo = Repo::new();
    repo.write("bonsai.toml", LAMQUANT_STYLE_TOML)
        .write("docs/README.md", "# docs\n")
        .write("codecs/lib.rs", "pub fn f() {}\n");
    repo.commit("base");
    let run = json_check(&repo);
    assert_openwarrant_report(&run);
    run.expect_code(0);
    let text = repo.bonsai(&["check", "--root", "."]);
    text.expect_code(0);
}

/// Underscore keys are notes for humans; the ratchet must read the numbers around them.
const BASELINE_WITH_NOTES: &str = r#"{
  "min_score": 0.0,
  "max_dup_files": 0,
  "max_empty_dirs": 0,
  "_max_dup_files_note": "free text explaining why a ceiling moved",
  "_note_2026_08_27": "another note"
}
"#;

#[test]
fn lean_baseline_with_note_keys_is_enforced() {
    let repo = Repo::new();
    repo.write("bonsai.lean.json", BASELINE_WITH_NOTES)
        .write("src/a.rs", "pub fn a() -> u32 { 1 }\n");
    repo.commit("base");
    json_check(&repo).expect_code(0);

    repo.write("src/b.rs", "pub fn a() -> u32 { 1 }\n");
    repo.commit("an exact duplicate breaks max_dup_files = 0");
    let run = json_check(&repo);
    assert_openwarrant_report(&run);
    run.expect_code(1);
    assert!(run.rules().contains(&"leanness-ratchet".to_string()));
}

const BLUEPRINT: &str = r#"[blueprint]
id = "demo.v1"
lifecycle = "locked"

[[slot]]
id = "ingest"

[[slot]]
id = "process"

[[port]]
id = "records"
slot = "ingest"
direction = "output"
schema = "Records/v1"

[[port]]
id = "input"
slot = "process"
direction = "input"
schema = "Records/v1"

[[flow]]
from = "records"
to = "input"

[[witness]]
id = "says-hello"
kind = "golden"
command = "echo witness-ran"
covers = ["records"]
"#;

/// A repository with a verified, locked blueprint, laid out as LamQuant's is.
fn locked_repo() -> Repo {
    locked_repo_with(BLUEPRINT, |_| {})
}

/// [`locked_repo`] with another blueprint text, after `setup` has prepared the repository.
fn locked_repo_with(blueprint: &str, setup: impl Fn(&Repo)) -> Repo {
    let repo = Repo::new();
    setup(&repo);
    let dir = ".bonsai/blueprints";
    repo.write(&format!("{dir}/demo.toml"), blueprint);
    repo.bonsai(&[
        "blueprint",
        "verify",
        &format!("{dir}/demo.toml"),
        "--out",
        &format!("{dir}/demo.witnesses.json"),
    ])
    .expect_code(0);
    repo.bonsai(&[
        "blueprint",
        "lock",
        &format!("{dir}/demo.toml"),
        "--results",
        &format!("{dir}/demo.witnesses.json"),
        "--out",
        &format!("{dir}/demo.lock.json"),
    ])
    .expect_code(0);
    repo.commit("lock demo.v1");
    repo
}

#[test]
fn lock_file_is_schema_v2() {
    let repo = locked_repo();
    let lock: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(repo.path().join(".bonsai/blueprints/demo.lock.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(lock["schema_version"], 2);
    assert_eq!(lock["blueprint_id"], "demo.v1");
    assert!(lock["shape_digest"]
        .as_str()
        .is_some_and(|d| d.starts_with("b3:")));
    assert_eq!(lock["witnesses"][0]["id"], "says-hello");
    assert_eq!(lock["witnesses"][0]["command"], "echo witness-ran");
}

#[test]
fn unchanged_locked_blueprint_passes_check() {
    let repo = locked_repo();
    repo.bonsai(&["check", "--root", "."]).expect_code(0);
}

#[test]
fn shape_change_against_the_lock_fails_check() {
    let repo = locked_repo();
    let path = repo.path().join(".bonsai/blueprints/demo.toml");
    let changed = BLUEPRINT.replace("Records/v1", "Records/v2");
    std::fs::write(&path, changed).unwrap();
    let run = json_check(&repo);
    run.expect_code(1);
    assert!(
        run.rules().contains(&"blueprint-lock".to_string()),
        "{:?}",
        run.rules()
    );
}

/// Legacy bug #16 (FINDINGS.md): witness commands inherit stdout, so their output lands in
/// front of the JSON report and a strict parser of stdout fails.
#[test]
fn witness_output_stays_out_of_the_json_report() {
    let repo = locked_repo();
    let run = json_check(&repo);
    run.expect_code(0);
    let polluted = run.stdout.contains("witness-ran");
    match target() {
        Target::Legacy => assert!(polluted, "legacy bug #16 is fixed: update this test"),
        Target::Next => {
            assert!(!polluted, "witness output leaked into stdout");
            assert_openwarrant_report(&run);
        }
    }
}

/// `check --quiet` stays silent when a witness passes, and a failing witness's output reaches
/// the finding instead of the terminal (1.0 only: legacy has no `--quiet`).
#[test]
fn quiet_check_captures_witness_output() {
    if target() == Target::Legacy {
        return;
    }
    let repo = locked_repo();
    let run = repo.bonsai(&["check", "--quiet", "--root", "."]);
    run.expect_code(0);
    assert_eq!((run.stdout.as_str(), run.stderr.as_str()), ("", ""));

    let guarded = BLUEPRINT.replace(
        "command = \"echo witness-ran\"",
        "command = \"echo witness-ran; test -f keep.txt\"",
    );
    let repo = locked_repo_with(&guarded, |r| {
        r.write("keep.txt", "kept\n");
    });
    std::fs::remove_file(repo.path().join("keep.txt")).unwrap();
    let run = repo.bonsai(&["check", "--quiet", "--root", "."]);
    run.expect_code(1);
    assert_eq!(run.stdout, "");
    assert!(
        run.stderr.contains("[blueprint-contract]")
            && run.stderr.contains("witness 'says-hello' failed")
            && run.stderr.contains("    witness-ran"),
        "{}",
        run.stderr
    );
}
