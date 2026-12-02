//! Shared helpers for the compatibility harness.
//!
//! The harness runs a built `bonsai` binary against small git repositories and checks the
//! behaviour that other projects depend on. `BONSAI_BIN` selects the binary (default: the
//! `bonsai` built beside this test executable). `BONSAI_COMPAT_TARGET` says which
//! implementation it is (`legacy`, the default, or `next`), because a few checks pin a known
//! legacy defect: on legacy they assert the defect exists, on next they assert the fix.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The implementation under test.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Legacy,
    Next,
}

/// Reads `BONSAI_COMPAT_TARGET`.
pub fn target() -> Target {
    match std::env::var("BONSAI_COMPAT_TARGET").as_deref() {
        Err(_) | Ok("legacy") => Target::Legacy,
        Ok("next") => Target::Next,
        Ok(other) => panic!("BONSAI_COMPAT_TARGET must be `legacy` or `next`, not `{other}`"),
    }
}

/// The binary under test: `BONSAI_BIN`, else `bonsai` in the workspace's target directory
/// for the profile this test was built with.
pub fn bonsai_bin() -> PathBuf {
    if let Some(path) = std::env::var_os("BONSAI_BIN") {
        return PathBuf::from(path);
    }
    sibling_bin("bonsai")
}

/// The 1.0 CLI (`bonsai-next`): `BONSAI_NEXT_BIN`, else the one built beside `bonsai`.
pub fn next_bin() -> PathBuf {
    if let Some(path) = std::env::var_os("BONSAI_NEXT_BIN") {
        return PathBuf::from(path);
    }
    sibling_bin("bonsai-next")
}

/// The legacy `bonsai` binary, for tests that compare legacy with the 1.0 CLI:
/// `BONSAI_LEGACY_BIN`, else the workspace's `bonsai`. Unlike [`bonsai_bin`], `BONSAI_BIN`
/// does not redirect it, so the harness can judge `bonsai-next` while these tests still
/// compare against legacy.
pub fn legacy_bin() -> PathBuf {
    if let Some(path) = std::env::var_os("BONSAI_LEGACY_BIN") {
        return PathBuf::from(path);
    }
    sibling_bin("bonsai")
}

/// The workspace binary `name` for the profile this test was built with.
fn sibling_bin(name: &str) -> PathBuf {
    // The test executable lives in <dir>/<profile>/deps/. With a cargo `build-dir`, <dir> is
    // not the target directory, so take only the profile name from it.
    let exe = std::env::current_exe().expect("test executable path");
    let profile_dir = exe
        .parent()
        .and_then(Path::parent)
        .expect("test executable sits in <dir>/<profile>/deps");
    let profile = profile_dir.file_name().expect("profile directory name");
    let name = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let target_dir = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"));
    let candidates = [
        target_dir.join(profile).join(&name),
        profile_dir.join(&name),
    ];
    candidates
        .iter()
        .find(|bin| bin.is_file())
        .cloned()
        .unwrap_or_else(|| {
            panic!(
                "no {name} binary at {candidates:?}: run `cargo test --workspace`, or set BONSAI_BIN / BONSAI_NEXT_BIN"
            )
        })
}

/// The `X.Y.Z` that `bonsai --version` reports.
pub fn bonsai_version() -> String {
    let out = Command::new(bonsai_bin())
        .arg("--version")
        .output()
        .expect("run bonsai --version");
    let text = String::from_utf8(out.stdout).expect("--version is UTF-8");
    text.trim_end()
        .strip_prefix("bonsai ")
        .unwrap_or_else(|| panic!("--version printed {text:?}, expected `bonsai X.Y.Z`"))
        .to_string()
}

/// The result of one `bonsai` run.
#[derive(Debug)]
pub struct Run {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl Run {
    /// Parses the whole of stdout as one JSON document, as OpenWarrant does.
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.stdout).unwrap_or_else(|e| {
            panic!(
                "stdout is not one JSON document ({e})\n--- stdout\n{}\n--- stderr\n{}",
                self.stdout, self.stderr
            )
        })
    }

    /// Panics with both streams unless the exit code is `code`.
    pub fn expect_code(&self, code: i32) -> &Self {
        assert_eq!(
            self.code,
            Some(code),
            "unexpected exit code\n--- stdout\n{}\n--- stderr\n{}",
            self.stdout,
            self.stderr
        );
        self
    }

    /// Rule ids of a `--format json` report, in output order.
    pub fn rules(&self) -> Vec<String> {
        self.json()["findings"]
            .as_array()
            .expect("findings is an array")
            .iter()
            .map(|f| f["rule"].as_str().expect("rule is a string").to_string())
            .collect()
    }
}

/// A throwaway git repository, isolated from the user's git configuration.
pub struct Repo {
    dir: tempfile::TempDir,
}

impl Default for Repo {
    fn default() -> Self {
        Self::new()
    }
}

impl Repo {
    pub fn new() -> Self {
        let repo = Repo {
            dir: tempfile::tempdir().expect("temp dir"),
        };
        repo.git(&["init", "-q", "-b", "main"]);
        repo
    }

    /// A repository holding a copy of `tests/compat/fixtures/<name>`.
    pub fn from_fixture(name: &str) -> Self {
        let repo = Repo::new();
        let src = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("fixtures")
            .join(name);
        copy_tree(&src, repo.path());
        repo
    }

    pub fn path(&self) -> &Path {
        self.dir.path()
    }

    /// Writes `contents` to `rel`, creating parent directories.
    pub fn write(&self, rel: &str, contents: impl AsRef<[u8]>) -> &Self {
        let path = self.path().join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create parent dirs");
        }
        std::fs::write(&path, contents).expect("write fixture file");
        self
    }

    /// Marks `rel` as modified after every other file, so a SCIP index counts as fresh.
    pub fn touch_newest(&self, rel: &str) -> &Self {
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
        std::fs::File::options()
            .write(true)
            .open(self.path().join(rel))
            .and_then(|f| f.set_modified(later))
            .expect("set mtime");
        self
    }

    /// Stages everything and commits; returns the new commit id.
    pub fn commit(&self, message: &str) -> String {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", message]);
        self.git(&["rev-parse", "HEAD"]).trim().to_string()
    }

    /// Runs git in the repository and returns stdout; panics on failure.
    pub fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(args)
            .current_dir(self.path())
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "compat")
            .env("GIT_AUTHOR_EMAIL", "compat@example.invalid")
            .env("GIT_COMMITTER_NAME", "compat")
            .env("GIT_COMMITTER_EMAIL", "compat@example.invalid")
            .output()
            .expect("run git");
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).expect("git output is UTF-8")
    }

    /// Runs `bonsai <args>` with the repository as the working directory.
    pub fn bonsai(&self, args: &[&str]) -> Run {
        self.run_bin(&bonsai_bin(), args)
    }

    /// Runs the binary `bin` with the repository as the working directory.
    pub fn run_bin(&self, bin: &Path, args: &[&str]) -> Run {
        let out = Command::new(bin)
            .args(args)
            .current_dir(self.path())
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .expect("run bonsai");
        Run {
            code: out.status.code(),
            stdout: String::from_utf8(out.stdout).expect("bonsai stdout is UTF-8"),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    }
}

fn copy_tree(src: &Path, dst: &Path) {
    for entry in std::fs::read_dir(src).expect("read fixture dir") {
        let entry = entry.expect("fixture entry");
        let to = dst.join(entry.file_name());
        if entry.file_type().expect("file type").is_dir() {
            std::fs::create_dir_all(&to).expect("create fixture dir");
            copy_tree(&entry.path(), &to);
        } else {
            std::fs::copy(entry.path(), &to).expect("copy fixture file");
        }
    }
}

/// OpenWarrant's acceptance test for one finding (`openwarrant-cli/src/bonsai.rs`,
/// `valid_finding`), ported verbatim in behaviour.
pub fn openwarrant_valid_finding(finding: &Value) -> bool {
    let Some(object) = finding.as_object() else {
        return false;
    };
    let valid_text = |field: &str| {
        object
            .get(field)
            .and_then(Value::as_str)
            .is_some_and(|value| !value.is_empty())
    };
    let valid_location = |location: &Value| {
        location
            .get("file")
            .and_then(Value::as_str)
            .is_some_and(|file| !file.is_empty())
            && location
                .get("line")
                .is_none_or(|line| line.as_u64().is_some_and(|line| line <= u32::MAX.into()))
    };
    valid_text("rule")
        && valid_text("message")
        && matches!(
            object.get("severity").and_then(Value::as_str),
            Some("error" | "warning" | "info")
        )
        && object.get("location").is_some_and(valid_location)
        && object.get("related").is_none_or(|related| {
            related
                .as_array()
                .is_some_and(|locations| locations.iter().all(valid_location))
        })
        && object
            .get("fix")
            .is_none_or(|fix| fix.as_str().is_some_and(|value| !value.is_empty()))
}

/// Everything OpenWarrant requires of a `check --format json` run, plus the exact
/// top-level layout Bonsai has always printed.
pub fn assert_openwarrant_report(run: &Run) {
    let version = bonsai_version();
    let prefix =
        format!("{{\n  \"tool\": \"bonsai\",\n  \"version\": \"{version}\",\n  \"findings\": [");
    assert!(
        run.stdout.starts_with(&prefix),
        "report does not start with the pinned layout {prefix:?}:\n{}",
        run.stdout
    );
    assert!(run.stdout.ends_with("}\n"), "report must end with `}}\\n`");
    let report = run.json();
    let findings = report["findings"].as_array().expect("findings array");
    for finding in findings {
        assert!(
            openwarrant_valid_finding(finding),
            "OpenWarrant would reject {finding}"
        );
    }
    let has_error = findings.iter().any(|f| f["severity"] == "error");
    assert_eq!(
        run.code,
        Some(if has_error { 1 } else { 0 }),
        "exit code must be 1 exactly when an error finding exists\n{}",
        run.stdout
    );
}
