//! `bonsai index --generate`: one SCIP index per Cargo workspace.
//!
//! rust-analyzer indexes one workspace at a time, and a repository often holds several (a
//! crate excluded from the root workspace, a fuzz target, a nested product). Each gets its own
//! `.bonsai/indexes/rust-<dir>.scip`; the loader rebases its paths onto the repository root.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

/// Where generated indexes go, relative to the repository root.
const INDEX_DIR: &str = ".bonsai/indexes";

/// The workspace roots (repository-relative, `""` for the root) of every Cargo manifest in
/// `manifests`, as `cargo metadata` reports them. Roots outside the repository are dropped.
pub fn workspace_roots(root: &Path, manifests: &[&str]) -> Vec<String> {
    let canonical = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let mut roots = BTreeSet::new();
    for manifest in manifests {
        let out = Command::new("cargo")
            .args([
                "metadata",
                "--no-deps",
                "--offline",
                "--format-version",
                "1",
            ])
            .arg("--manifest-path")
            .arg(root.join(manifest))
            .stderr(Stdio::null())
            .output();
        let Ok(out) = out else { continue };
        if !out.status.success() {
            continue;
        }
        let Ok(meta) = serde_json::from_slice::<serde_json::Value>(&out.stdout) else {
            continue;
        };
        let Some(ws) = meta["workspace_root"].as_str() else {
            continue;
        };
        if let Ok(rel) = Path::new(ws).strip_prefix(&canonical) {
            roots.insert(rel.to_string_lossy().replace('\\', "/"));
        }
    }
    roots.into_iter().collect()
}

/// The index file for the workspace at `rel`.
fn index_name(rel: &str) -> String {
    let slug = if rel.is_empty() {
        "root".to_string()
    } else {
        rel.replace('/', "-")
    };
    format!("rust-{slug}.scip")
}

/// Indexes every workspace, `jobs` at a time, replacing the previous `rust-*.scip` files.
/// Returns the indexes written; a workspace rust-analyzer cannot index is reported on stderr
/// and left out.
pub fn generate(root: &Path, workspaces: &[String], jobs: usize) -> std::io::Result<Vec<PathBuf>> {
    let dir = root.join(INDEX_DIR);
    std::fs::create_dir_all(&dir)?;
    let next = AtomicUsize::new(0);
    let written = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..jobs.max(1) {
            scope.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(rel) = workspaces.get(i) else { break };
                let target = dir.join(index_name(rel));
                let partial = target.with_extension("scip.partial");
                let shown = if rel.is_empty() { "." } else { rel.as_str() };
                eprintln!("bonsai index: rust-analyzer scip {shown}");
                let status = Command::new("rust-analyzer")
                    .arg("scip")
                    .arg(root.join(rel))
                    .arg("--output")
                    .arg(&partial)
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
                match status {
                    Ok(s) if s.success() && std::fs::rename(&partial, &target).is_ok() => {
                        written.lock().expect("no worker panics").push(target);
                    }
                    Ok(s) => {
                        let _ = std::fs::remove_file(&partial);
                        eprintln!("bonsai index: {shown}: rust-analyzer scip exited with {s}");
                    }
                    Err(e) => eprintln!(
                        "bonsai index: {shown}: running rust-analyzer (is it installed?): {e}"
                    ),
                }
            });
        }
    });
    let mut written = written.into_inner().expect("no worker panics");
    written.sort();
    for entry in std::fs::read_dir(&dir)?.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("rust-") && name.ends_with(".scip") && !written.contains(&path) {
            std::fs::remove_file(&path)?;
        }
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::index_name;

    #[test]
    fn index_names_are_flat_and_distinct() {
        assert_eq!(index_name(""), "rust-root.scip");
        assert_eq!(index_name("crates/blut-dsl"), "rust-crates-blut-dsl.scip");
        assert_ne!(index_name("a/b"), index_name("a-b/c"));
    }
}
