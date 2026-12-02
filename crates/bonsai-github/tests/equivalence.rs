//! `bonsai-github` must behave exactly like the legacy `bonsai github` it replaces: same
//! stdout, stderr and exit status for the same `[github]` profile and the same fake responses.
//!
//! Both binaries talk to a local fake server; nothing here reaches api.github.com. The one
//! sanctioned difference is the command name inside hints and errors (`bonsai-github plan`
//! versus `bonsai github plan`), which is normalised before comparing.

mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use support::{compliant_routes, drifted_routes, FakeGithub};
use tempfile::{tempdir, TempDir};

fn new_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_bonsai-github"))
}

/// The legacy binary (`bonsai-legacy`) beside this crate's binary, built on demand if the test
/// run did not build it.
fn legacy_bin() -> PathBuf {
    let path = new_bin().with_file_name(format!("bonsai-legacy{}", std::env::consts::EXE_SUFFIX));
    if !path.exists() {
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        let status = Command::new(cargo)
            .args(["build", "-p", "bonsai-legacy", "--bin", "bonsai-legacy"])
            .status()
            .expect("run cargo build for the legacy binary");
        assert!(status.success(), "building bonsai-legacy failed");
    }
    assert!(path.exists(), "no bonsai-legacy at {}", path.display());
    path
}

/// A project initialised by the legacy binary, so both tools read the same bytes.
fn project(governed: bool) -> TempDir {
    let dir = tempdir().unwrap();
    fs::write(
        dir.path().join("bonsai.toml"),
        "[bonsai]\nroot = \".\"\nversion = 1\n",
    )
    .unwrap();
    let mut command = Command::new(legacy_bin());
    command
        .args(["github", "init", "--root"])
        .arg(dir.path())
        .args([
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

fn run(bin: &Path, legacy: bool, env: &Env, args: &[&str]) -> Output {
    let mut command = Command::new(bin);
    command.env_clear().env("BONSAI_GITHUB_API_URL", env.url);
    if let Some(token) = env.token {
        command.env("BONSAI_GITHUB_TOKEN", token);
    }
    if legacy {
        command.arg("github");
    }
    command.args(args).output().unwrap()
}

/// `(stdout, stderr, exit code)` with the command name normalised to the legacy spelling.
fn normalised(output: &Output) -> (String, String, Option<i32>) {
    let fix =
        |bytes: &[u8]| String::from_utf8_lossy(bytes).replace("`bonsai-github ", "`bonsai github ");
    (
        fix(&output.stdout),
        fix(&output.stderr),
        output.status.code(),
    )
}

fn assert_same(dir: &TempDir, env: &Env, args: &[&str]) {
    let mut full = args.to_vec();
    full.extend(["--root", dir.path().to_str().unwrap()]);
    let old = normalised(&run(&legacy_bin(), true, env, &full));
    let new = normalised(&run(&new_bin(), false, env, &full));
    assert_eq!(old, new, "args {args:?}");
}

#[test]
fn check_plan_and_doctor_match_legacy_on_every_scenario() {
    let scenarios: [(
        &str,
        std::collections::HashMap<String, serde_json::Value>,
        bool,
    ); 3] = [
        ("compliant", compliant_routes(), true),
        ("drifted", drifted_routes(), true),
        ("no token", compliant_routes(), false),
    ];
    for (name, routes, token) in scenarios {
        let server = FakeGithub::start(routes);
        let env = Env {
            url: &server.url,
            token: token.then_some("test-token"),
        };
        for governed in [false, true] {
            let dir = project(governed);
            for format in ["text", "json"] {
                for command in ["check", "plan"] {
                    eprintln!("{name} governed={governed} {command} {format}");
                    assert_same(&dir, &env, &[command, "--format", format]);
                }
            }
            assert_same(&dir, &env, &["doctor"]);
        }
    }
}

#[test]
fn local_drift_and_candidate_policy_drift_match_legacy() {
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
        let old = normalised(&run(&legacy_bin(), true, &env, &args));
        let new = normalised(&run(&new_bin(), false, &env, &args));
        assert_eq!(old, new, "{format}");
        assert!(old.0.contains("github-policy-drift"), "{}", old.0);
        assert!(old.0.contains("github-managed-file:SECURITY.md"));
    }
}

#[test]
fn init_writes_byte_identical_files_and_output() {
    for governed in [false, true] {
        let make = |legacy: bool| {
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
            let bin = if legacy { legacy_bin() } else { new_bin() };
            let output = run(
                &bin,
                legacy,
                &Env {
                    url: "http://127.0.0.1:1",
                    token: None,
                },
                &args,
            );
            assert!(output.status.success(), "{output:?}");
            (dir, output)
        };
        let (old_dir, old_out) = make(true);
        let (new_dir, new_out) = make(false);
        for relative in [
            "bonsai.toml",
            "SECURITY.md",
            ".github/CODEOWNERS",
            ".github/dependabot.yml",
            ".github/pull_request_template.md",
            ".github/workflows/bonsai-compliance.yml",
        ] {
            assert_eq!(
                fs::read(old_dir.path().join(relative)).unwrap(),
                fs::read(new_dir.path().join(relative)).unwrap(),
                "{relative} governed={governed}"
            );
        }
        // Only the temp path and the command name in the final hint may differ.
        let strip = |output: &Output, dir: &TempDir| {
            normalised(output)
                .0
                .replace(dir.path().to_str().unwrap(), "<root>")
        };
        assert_eq!(strip(&old_out, &old_dir), strip(&new_out, &new_dir));
    }
}

#[test]
fn error_paths_match_legacy() {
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
        let mut full = args.to_vec();
        full.extend(["--root", bare.path().to_str().unwrap()]);
        let old = normalised(&run(&legacy_bin(), true, &env, &full));
        let new = normalised(&run(&new_bin(), false, &env, &full));
        // The error names the temp path, which is the same for both runs.
        assert_eq!(old, new, "{args:?}");
        assert_ne!(old.2, Some(0));
    }
    // apply without --confirm.
    let dir = project(false);
    let args = ["apply", "--root", dir.path().to_str().unwrap()];
    assert_eq!(
        normalised(&run(&legacy_bin(), true, &env, &args)),
        normalised(&run(&new_bin(), false, &env, &args))
    );
}
