//! SCIP indexes, read into a [`SemanticIndex`]: the symbols each file defines, which symbols
//! reference which, and the file→file dependency graph that layering, placement and cycle
//! rules judge.
//!
//! Indexes are produced outside Bonsai (`rust-analyzer scip .`, `scip-python`, …); this crate
//! only reads them. [`discover`] finds them, [`freshness`] says whether one is older than the
//! sources it describes.

mod graph;

pub use graph::{cycles, misplacements, LooseRef, Misplacement, SemanticIndex, Symbol};

use std::path::{Path, PathBuf};

/// An index that could not be read.
#[derive(Debug)]
pub struct Error {
    pub path: PathBuf,
    pub message: String,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "reading SCIP index {}: {}",
            self.path.display(),
            self.message
        )
    }
}

impl std::error::Error for Error {}

/// Every SCIP index of a repository, sorted: `*.scip` at the root, `.bonsai/index.scip`, and
/// `.bonsai/indexes/*.scip`.
pub fn discover(root: &Path) -> Vec<PathBuf> {
    let scip_in = |dir: PathBuf| -> Vec<PathBuf> {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file() && p.extension().and_then(|e| e.to_str()) == Some("scip"))
            .collect()
    };
    let mut out = scip_in(root.to_path_buf());
    let bonsai = root.join(".bonsai/index.scip");
    if bonsai.is_file() {
        out.push(bonsai);
    }
    out.extend(scip_in(root.join(".bonsai/indexes")));
    out.sort();
    out.dedup();
    out
}

/// Reads and merges `paths`, keeping each index's document paths as written. Symbol ids are
/// global, so merging is a union.
pub fn load(paths: &[PathBuf]) -> Result<SemanticIndex, Error> {
    load_inner(None, paths)
}

/// Reads and merges `paths`, with every document path made relative to the repository `root`.
/// An index records paths relative to its own project root (`metadata.project_root`), which
/// for a nested Cargo workspace is a subdirectory: `src/lib.rs` of `crates/x` becomes
/// `crates/x/src/lib.rs`. An index whose project root is not under `root` keeps its paths.
pub fn load_under(root: &Path, paths: &[PathBuf]) -> Result<SemanticIndex, Error> {
    load_inner(Some(root), paths)
}

fn load_inner(root: Option<&Path>, paths: &[PathBuf]) -> Result<SemanticIndex, Error> {
    let root = root.map(|r| r.canonicalize().unwrap_or_else(|_| r.to_path_buf()));
    let mut merged = SemanticIndex::default();
    for path in paths {
        let bytes = std::fs::read(path).map_err(|e| Error {
            path: path.clone(),
            message: e.to_string(),
        })?;
        let mut index = <scip::types::Index as protobuf::Message>::parse_from_bytes(&bytes)
            .map_err(|e| Error {
                path: path.clone(),
                message: e.to_string(),
            })?;
        if let Some(prefix) = root
            .as_deref()
            .and_then(|r| prefix_under(r, &index.metadata.project_root))
        {
            for doc in &mut index.documents {
                doc.relative_path = format!("{prefix}/{}", doc.relative_path);
            }
        }
        merged.merge(SemanticIndex::from_index(&index));
    }
    Ok(merged)
}

/// The path of the `file://` URI `project_root` below `root`, when it is strictly below it.
fn prefix_under(root: &Path, project_root: &str) -> Option<String> {
    let local = percent_decode(project_root.strip_prefix("file://")?);
    let project = Path::new(&local);
    let project = project
        .canonicalize()
        .unwrap_or_else(|_| project.to_path_buf());
    let rel = project.strip_prefix(root).ok()?;
    let rel = rel.to_str()?.trim_matches('/');
    (!rel.is_empty()).then(|| rel.replace('\\', "/"))
}

/// Decodes `%XX` escapes; anything malformed is kept as written.
fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Some(b) = s
                .get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
            {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Whether an index is at least as new as every source it covers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Freshness {
    Fresh,
    /// `source` was modified after `index`.
    Stale {
        index: PathBuf,
        source: String,
    },
}

/// Compares index modification times with the newest of `sources` (repository-relative).
pub fn freshness(
    root: &Path,
    indexes: &[PathBuf],
    sources: &[String],
) -> std::io::Result<Freshness> {
    let mut newest: Option<(std::time::SystemTime, &String)> = None;
    for rel in sources {
        let modified = std::fs::metadata(root.join(rel))?.modified()?;
        if newest.is_none_or(|(t, _)| modified > t) {
            newest = Some((modified, rel));
        }
    }
    let Some((source_time, source)) = newest else {
        return Ok(Freshness::Fresh);
    };
    for index in indexes {
        if std::fs::metadata(index)?.modified()? < source_time {
            return Ok(Freshness::Stale {
                index: index.clone(),
                source: source.clone(),
            });
        }
    }
    Ok(Freshness::Fresh)
}

#[cfg(test)]
mod rebase_tests {
    use super::{percent_decode, prefix_under};
    use std::path::Path;

    #[test]
    fn nested_project_roots_become_prefixes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("crates/my x")).unwrap();
        let uri = |p: &Path| format!("file://{}", p.display()).replace(' ', "%20");
        assert_eq!(
            prefix_under(&root, &uri(&root.join("crates/my x"))).as_deref(),
            Some("crates/my x")
        );
        assert_eq!(
            prefix_under(&root, &uri(&root)),
            None,
            "the root itself needs none"
        );
        assert_eq!(prefix_under(&root, "file:///elsewhere/repo"), None);
        assert_eq!(prefix_under(&root, ""), None);
    }

    #[test]
    fn percent_escapes_decode_and_bad_ones_stay() {
        assert_eq!(percent_decode("/a%20b/%2Fc"), "/a b//c");
        assert_eq!(percent_decode("/50%/x%zz%2"), "/50%/x%zz%2");
    }
}
