//! SCIP indexes, read into a [`SemanticIndex`]: the symbols each file defines, which symbols
//! reference which, and the file→file dependency graph that layering, placement and cycle
//! rules judge.
//!
//! Indexes are produced outside Bonsai (`rust-analyzer scip .`, `scip-python`, …); this crate
//! only reads them. [`discover`] finds them, [`freshness`] says whether one is older than the
//! sources it describes.

mod graph;

pub use graph::{cycles, misplacements, Misplacement, SemanticIndex, Symbol};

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

/// Reads and merges `paths`. Symbol ids are global, so merging is a union.
pub fn load(paths: &[PathBuf]) -> Result<SemanticIndex, Error> {
    let mut merged = SemanticIndex::default();
    for path in paths {
        let bytes = std::fs::read(path).map_err(|e| Error {
            path: path.clone(),
            message: e.to_string(),
        })?;
        let index =
            <scip::types::Index as protobuf::Message>::parse_from_bytes(&bytes).map_err(|e| {
                Error {
                    path: path.clone(),
                    message: e.to_string(),
                }
            })?;
        merged.merge(SemanticIndex::from_index(&index));
    }
    Ok(merged)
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
