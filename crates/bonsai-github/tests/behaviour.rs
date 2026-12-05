//! `bonsai-github` end to end: stdout, stderr and exit status for a `[github]` profile against
//! fake responses. The binary talks to a local fake server; nothing here reaches
//! api.github.com.

mod support;

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use support::{compliant_routes, drifted_routes, FakeGithub};
use tempfile::{tempdir, TempDir};

fn new_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_bonsai-github"))
}

/// A project initialised by `bonsai-github init`.
fn project(governed: bool) -> TempDir {
    let dir = tempdir().unwrap();
    fs::write(
        dir.path().join("bonsai.toml"),
        "[bonsai]\nroot = \".\"\nversion = 1\n",
    )
    .unwrap();
    let mut command = Command::new(new_bin());
    command.args(["init", "--root"]).arg(dir.path()).args([
        "--repo",
        "example/widget",
        "--codeowner",
        "@example/maintainers",
    ]);
    if governed {
        command.arg("--governed");
    }
    assert!(command.output().unwrap().status.success());
    dir
}

struct Env<'a> {
    url: &'a str,
    token: Option<&'a str>,
}

fn run(env: &Env, args: &[&str]) -> Output {
    let mut command = Command::new(new_bin());
    command.env_clear().env("BONSAI_GITHUB_API_URL", env.url);
    if let Some(token) = env.token {
        command.env("BONSAI_GITHUB_TOKEN", token);
    }
    command.args(args).output().unwrap()
}

/// `(stdout, stderr, exit code)`.
fn observed(output: &Output) -> (String, String, Option<i32>) {
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

fn observe(dir: &TempDir, env: &Env, args: &[&str]) -> (String, String, Option<i32>) {
    let mut full = args.to_vec();
    full.extend(["--root", dir.path().to_str().unwrap()]);
    observed(&run(env, &full))
}

#[test]
fn check_plan_and_doctor_on_every_scenario() {
    for governed in [false, true] {
        let profile = if governed {
            "governed-v1"
        } else {
            "standard-v1"
        };

        // Compliant: everything passes and nothing is planned.
        let server = FakeGithub::start(compliant_routes());
        let env = Env {
            url: &server.url,
            token: Some("test-token"),
        };
        let dir = project(governed);
        for command in ["check", "plan"] {
            let (out, err, code) = observe(&dir, &env, &[command, "--format", "text"]);
            assert_eq!(code, Some(0), "{command}: {err}");
            assert!(
                out.contains(&format!(
                    "GitHub compliance PASS for example/widget ({profile})"
                )),
                "{out}"
            );
            assert!(!out.contains("plan:"), "{out}");
            let (out, _, code) = observe(&dir, &env, &[command, "--format", "json"]);
            assert_eq!(code, Some(0));
            let json: serde_json::Value = serde_json::from_str(&out).unwrap();
            assert_eq!(json["schema"], "oh.bonsai/github-compliance/v1");
            assert_eq!(json["profile"], profile);
            assert_eq!(json["repository"], "example/widget");
            assert_eq!(json["verdict"], "pass");
        }
        let (out, _, code) = observe(&dir, &env, &["doctor"]);
        assert_eq!(code, Some(0));
        assert!(
            out.contains(&format!("policy: {profile} for example/widget")),
            "{out}"
        );
        assert!(out.contains("credential: BONSAI_GITHUB_TOKEN"), "{out}");

        // Drifted: check fails (exit 1) naming the controls; plan lists fixes and mutates nothing.
        let server = FakeGithub::start(drifted_routes());
        let env = Env {
            url: &server.url,
            token: Some("test-token"),
        };
        let dir = project(governed);
        let (out, err, code) = observe(&dir, &env, &["check", "--format", "text"]);
        assert_eq!(code, Some(1), "{out}");
        assert!(out.contains("GitHub compliance UNKNOWN"), "{out}");
        assert!(out.contains("github-secret-scanning"), "{out}");
        assert!(err.contains("GitHub compliance is Unknown"), "{err}");
        let (out, _, code) = observe(&dir, &env, &["check", "--format", "json"]);
        assert_eq!(code, Some(1));
        let json: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(json["verdict"], "unknown");
        assert!(json["rules"]
            .as_array()
            .unwrap()
            .contains(&"github-no-bypass".into()));
        let (out, _, code) = observe(&dir, &env, &["plan", "--format", "text"]);
        assert_eq!(code, Some(0));
        assert!(
            out.contains("plan: enable secret scanning (github-secret-scanning)"),
            "{out}"
        );
        assert!(out.contains("No mutation performed."), "{out}");
        let (_, _, code) = observe(&dir, &env, &["doctor"]);
        assert_eq!(code, Some(0));

        // No token: the verdict is unknown because auth is unknown.
        let server = FakeGithub::start(compliant_routes());
        let env = Env {
            url: &server.url,
            token: None,
        };
        let dir = project(governed);
        let (out, err, code) = observe(&dir, &env, &["check", "--format", "text"]);
        assert_eq!(code, Some(1), "{out}");
        assert!(out.contains("github-auth-unknown"), "{out}");
        assert!(err.contains("GitHub compliance is Unknown"), "{err}");
        let (out, _, code) = observe(&dir, &env, &["plan", "--format", "json"]);
        assert_eq!(code, Some(0));
        assert!(out.contains("github-auth-unknown"), "{out}");
        let (out, _, code) = observe(&dir, &env, &["doctor"]);
        assert_eq!(code, Some(0));
        assert!(out.contains("credential: missing"), "{out}");
    }
}

#[test]
fn local_drift_and_candidate_policy_drift() {
    let server = FakeGithub::start(compliant_routes());
    let env = Env {
        url: &server.url,
        token: Some("test-token"),
    };
    let base = project(false);
    let candidate = project(false);
    fs::write(candidate.path().join("SECURITY.md"), "edited\n").unwrap();
    let toml = candidate.path().join("bonsai.toml");
    let text = fs::read_to_string(&toml)
        .unwrap()
        .replace("example/widget", "attacker/repo");
    fs::write(&toml, text).unwrap();
    for format in ["text", "json"] {
        let args = [
            "check",
            "--format",
            format,
            "--root",
            candidate.path().to_str().unwrap(),
            "--policy-root",
            base.path().to_str().unwrap(),
        ];
        let (out, _, code) = observed(&run(&env, &args));
        assert_ne!(code, Some(0), "{format}: {out}");
        assert!(out.contains("github-policy-drift"), "{out}");
        assert!(out.contains("github-managed-file:SECURITY.md"), "{out}");
    }
}

#[test]
fn init_writes_the_managed_files() {
    for governed in [false, true] {
        let dir = tempdir().unwrap();
        fs::write(
            dir.path().join("bonsai.toml"),
            "# comment\n[bonsai]\nroot = \".\"\nversion = 1\n",
        )
        .unwrap();
        let mut args = vec!["init", "--repo", "example/widget", "--codeowner", "@a/b"];
        if governed {
            args.push("--governed");
        }
        args.extend(["--root", dir.path().to_str().unwrap()]);
        let output = run(
            &Env {
                url: "http://127.0.0.1:1",
                token: None,
            },
            &args,
        );
        assert!(output.status.success(), "{output:?}");
        for relative in [
            "SECURITY.md",
            ".github/CODEOWNERS",
            ".github/dependabot.yml",
            ".github/pull_request_template.md",
            ".github/workflows/bonsai-compliance.yml",
        ] {
            assert!(
                !fs::read(dir.path().join(relative)).unwrap().is_empty(),
                "{relative} governed={governed}"
            );
        }
        let codeowners = fs::read_to_string(dir.path().join(".github/CODEOWNERS")).unwrap();
        assert!(codeowners.contains("@a/b"), "{codeowners}");
        let toml = fs::read_to_string(dir.path().join("bonsai.toml")).unwrap();
        assert!(toml.starts_with("# comment\n"), "comments survive: {toml}");
        assert!(toml.contains("example/widget"), "{toml}");
        assert_eq!(toml.contains("governed-v1"), governed, "{toml}");
    }
}

#[test]
fn error_paths() {
    let server = FakeGithub::start(compliant_routes());
    let env = Env {
        url: &server.url,
        token: Some("test-token"),
    };
    // No [github] policy at all.
    let bare = tempdir().unwrap();
    fs::write(
        bare.path().join("bonsai.toml"),
        "[bonsai]\nroot = \".\"\nversion = 1\n",
    )
    .unwrap();
    for args in [&["check"][..], &["doctor"], &["plan"]] {
        let (out, err, code) = observe(&bare, &env, args);
        assert_ne!(code, Some(0), "{args:?}: {out}");
        assert!(!err.is_empty(), "{args:?} explains the failure");
    }
    // apply without --confirm.
    let dir = project(false);
    let (out, err, code) = observe(&dir, &env, &["apply"]);
    assert_ne!(code, Some(0), "{out}");
    assert!(!err.is_empty());
}
