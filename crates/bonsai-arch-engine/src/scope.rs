//! Diff scoping: `--staged` and `--since <ref>` keep file findings on changed files only.
//!
//! Scoping fails closed. If git cannot answer (unknown ref, not a repository), `check` stops
//! with an error instead of treating "no answer" as "nothing changed".

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

/// Which changes `check` judges.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiffScope {
    /// Index against `HEAD`.
    pub staged: bool,
    /// Working tree against this ref.
    pub since: Option<String>,
}

impl DiffScope {
    pub fn is_whole_repo(&self) -> bool {
        !self.staged && self.since.is_none()
    }
}

/// git could not list changed files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeError {
    pub command: String,
    pub detail: String,
}

impl std::fmt::Display for ScopeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "cannot scope the check: `{}` failed: {}",
            self.command, self.detail
        )
    }
}

impl std::error::Error for ScopeError {}

/// Changed files relative to `root`, or `None` for a whole-repository check.
pub fn changed_files(
    root: &Path,
    scope: &DiffScope,
) -> Result<Option<BTreeSet<String>>, ScopeError> {
    if scope.is_whole_repo() {
        return Ok(None);
    }
    let mut set = BTreeSet::new();
    if scope.staged {
        set.extend(git(
            root,
            &["diff", "--cached", "--name-only", "--relative", "-z"],
        )?);
    }
    if let Some(base) = &scope.since {
        set.extend(git(
            root,
            &[
                "diff",
                "--name-only",
                "--relative",
                "-z",
                base.as_str(),
                "--",
            ],
        )?);
    }
    Ok(Some(set))
}

fn git(root: &Path, args: &[&str]) -> Result<Vec<String>, ScopeError> {
    let command = format!("git {}", args.join(" "));
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .map_err(|e| ScopeError {
            command: command.clone(),
            detail: e.to_string(),
        })?;
    if !out.status.success() {
        return Err(ScopeError {
            command,
            detail: String::from_utf8_lossy(&out.stderr).trim().to_string(),
        });
    }
    Ok(out
        .stdout
        .split(|b| *b == 0)
        .filter(|p| !p.is_empty())
        .map(|p| String::from_utf8_lossy(p).into_owned())
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git_ok(dir: &Path, args: &[&str]) {
        let st = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
            .status()
            .unwrap();
        assert!(st.success());
    }

    #[test]
    fn since_lists_changes_and_bad_refs_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git_ok(root, &["init", "-q"]);
        std::fs::write(root.join("a.rs"), "1").unwrap();
        git_ok(root, &["add", "-A"]);
        git_ok(root, &["commit", "-q", "-m", "a"]);
        std::fs::create_dir(root.join("sub")).unwrap();
        std::fs::write(root.join("sub/b.rs"), "2").unwrap();
        git_ok(root, &["add", "-A"]);
        git_ok(root, &["commit", "-q", "-m", "b"]);

        let since = |r: &str| DiffScope {
            staged: false,
            since: Some(r.to_string()),
        };
        let got = changed_files(root, &since("HEAD~1")).unwrap().unwrap();
        assert_eq!(got.into_iter().collect::<Vec<_>>(), ["sub/b.rs"]);
        assert!(changed_files(root, &since("no-such-ref")).is_err());
        assert_eq!(changed_files(root, &DiffScope::default()).unwrap(), None);
    }
}
