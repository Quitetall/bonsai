//! The little of git the engine needs: is the tree clean, and what exactly is its state.

use crate::error::Precondition;
use std::path::Path;
use std::process::Command;

/// `git status --porcelain` with untracked files listed individually.
pub fn status(root: &Path) -> Result<String, Precondition> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["status", "--porcelain", "--untracked-files=all"])
        .output()
        .map_err(|e| Precondition::NotAGitRepo(e.to_string()))?;
    if !out.status.success() {
        return Err(Precondition::NotAGitRepo(
            String::from_utf8_lossy(&out.stderr).trim().to_string(),
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Ok when the working tree has no modified, staged or untracked file.
pub fn require_clean(root: &Path) -> Result<(), Precondition> {
    let status = status(root)?;
    if status.trim().is_empty() {
        Ok(())
    } else {
        Err(Precondition::DirtyTree(status))
    }
}
