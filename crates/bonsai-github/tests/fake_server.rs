//! End to end against a local fake GitHub: what `check`, `plan` and `apply` do on the wire.

mod support;

use std::fs;
use std::process::{Command, Output};
use support::{compliant_routes, drifted_routes, FakeGithub};
use tempfile::{tempdir, TempDir};

fn project() -> TempDir {
    let dir = tempdir().unwrap();
    fs::write(
        dir.path().join("bonsai.toml"),
        "[bonsai]\nroot = \".\"\nversion = 1\n",
    )
    .unwrap();
    let status = Command::new(env!("CARGO_BIN_EXE_bonsai-github"))
        .args(["init", "--root"])
        .arg(dir.path())
        .args(["--repo", "example/widget"])
        .output()
        .unwrap();
    assert!(status.status.success());
    dir
}

fn run(dir: &TempDir, server: &FakeGithub, token: bool, args: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_bonsai-github"));
    command
        .env_clear()
        .env("BONSAI_GITHUB_API_URL", &server.url)
        .args(args)
        .arg("--root")
        .arg(dir.path());
    if token {
        command.env("BONSAI_GITHUB_TOKEN", "test-token");
    }
    command.output().unwrap()
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn check_passes_against_a_compliant_remote() {
    let dir = project();
    let server = FakeGithub::start(compliant_routes());
    let output = run(&dir, &server, true, &["check"]);
    assert!(output.status.success(), "{output:?}");
    assert!(stdout(&output).starts_with("GitHub compliance PASS for example/widget"));
    assert!(server.requests().iter().all(|r| r.starts_with("GET ")));
}

#[test]
fn check_fails_and_names_each_drifted_control() {
    let dir = project();
    let server = FakeGithub::start(drifted_routes());
    let output = run(&dir, &server, true, &["check"]);
    assert!(!output.status.success());
    let text = stdout(&output);
    for rule in [
        "github-no-bypass",
        "github-secret-scanning",
        "github-push-protection-unknown",
        "github-actions-sha-pinning",
    ] {
        assert!(text.contains(rule), "{rule} missing from {text}");
    }
    assert!(text.contains("UNKNOWN"), "unknown must dominate: {text}");
}

#[test]
fn check_without_a_token_is_unknown_and_makes_no_request() {
    let dir = project();
    let server = FakeGithub::start(compliant_routes());
    let output = run(&dir, &server, false, &["check", "--format", "json"]);
    assert!(!output.status.success());
    assert!(stdout(&output).contains("github-auth-unknown"));
    assert!(server.requests().is_empty());
}

#[test]
fn plan_never_mutates_and_lists_reconciliation_steps() {
    let dir = project();
    let server = FakeGithub::start(drifted_routes());
    let output = run(&dir, &server, true, &["plan"]);
    assert!(output.status.success());
    let text = stdout(&output);
    assert!(text.contains("plan: enable secret scanning (github-secret-scanning)"));
    assert!(text.contains("No mutation performed."));
    assert!(server.requests().iter().all(|r| r.starts_with("GET ")));
}

#[test]
fn apply_without_confirm_sends_nothing() {
    let dir = project();
    let server = FakeGithub::start(drifted_routes());
    let output = run(&dir, &server, true, &["apply"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("without --confirm"));
    assert!(server.requests().is_empty());
}

#[test]
fn apply_without_a_token_refuses_before_any_request() {
    let dir = project();
    let server = FakeGithub::start(compliant_routes());
    let output = run(&dir, &server, false, &["apply", "--confirm"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("without BONSAI_GITHUB_TOKEN"));
    assert!(server.requests().is_empty());
}

#[test]
fn apply_with_confirm_mutates_only_bonsai_owned_settings() {
    let dir = project();
    // Same as `drifted_routes` but with every control observable, so apply may proceed.
    let mut routes = drifted_routes();
    routes.insert(
        "/repos/example/widget".into(),
        serde_json::json!({"default_branch": "main", "security_and_analysis": {
            "dependabot_security_updates": {"status": "disabled"},
            "secret_scanning": {"status": "disabled"},
            "secret_scanning_push_protection": {"status": "disabled"}}}),
    );
    let server = FakeGithub::start(routes);
    let output = run(&dir, &server, true, &["apply", "--confirm"]);
    let writes: Vec<String> = server
        .requests()
        .into_iter()
        .filter(|r| !r.starts_with("GET "))
        .collect();
    assert_eq!(
        writes,
        [
            "PUT /repos/example/widget/rulesets/7",
            "PUT /repos/example/widget/actions/permissions",
            "PATCH /repos/example/widget",
        ],
        "{output:?}"
    );
}
