//! The repository's file list.
//!
//! Hidden files and directories are walked like any other (`.github/` holds CI, which is
//! architecture). Only version-control metadata, `.gitignore`d paths and directory names in
//! the skip list are left out. Symlinks are not followed.

use ignore::WalkBuilder;
use std::collections::BTreeSet;
use std::path::Path;

/// Version-control directories, never walked whatever the skip list says.
const VCS_DIRS: &[&str] = &[".git", ".hg", ".svn", ".jj"];

/// Repository-relative, `/`-separated paths of every regular file under `root`, sorted.
/// `skip` names directories (by name, at any depth) to leave out.
pub fn files(root: &Path, skip: &[String]) -> Vec<String> {
    let skip: BTreeSet<String> = skip
        .iter()
        .cloned()
        .chain(VCS_DIRS.iter().map(|d| d.to_string()))
        .collect();
    let mut builder = WalkBuilder::new(root);
    builder
        .hidden(false)
        .git_ignore(true)
        .git_global(false)
        .git_exclude(true)
        .require_git(false)
        .follow_links(false)
        .filter_entry(move |entry| {
            let is_dir = entry.file_type().is_some_and(|t| t.is_dir());
            !(is_dir
                && entry.depth() > 0
                && skip.contains(entry.file_name().to_string_lossy().as_ref() as &str))
        });
    let mut out: Vec<String> = builder
        .build()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_some_and(|t| t.is_file()))
        .filter_map(|entry| {
            let rel = entry.path().strip_prefix(root).ok()?;
            let parts: Vec<_> = rel
                .components()
                .map(|c| c.as_os_str().to_str())
                .collect::<Option<_>>()?;
            Some(parts.join("/"))
        })
        .collect();
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_files_are_walked_and_vcs_and_skips_are_not() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for path in [
            ".github/workflows/ci.yml",
            ".git/config",
            "src/lib.rs",
            "target/debug/x",
            "vendor/a.rs",
            "ignored.log",
        ] {
            let p = root.join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "x").unwrap();
        }
        std::fs::write(root.join(".gitignore"), "*.log\n").unwrap();
        let got = files(root, &["target".into(), "vendor".into()]);
        assert_eq!(
            got,
            [".github/workflows/ci.yml", ".gitignore", "src/lib.rs"]
        );
    }
}
