//! The repository as every rule sees it: its configuration, its file list and the syntax
//! facts for each language, loaded once per run.

/// The leanness measurement.
pub mod lean;
/// The content scan behind it.
pub mod scan;
/// The capability tree and its invariants.
pub mod tree;
mod tree_build;

pub use lean::{DupGroup, LeanReport};
pub use scan::Scan;
pub use tree::{Kind, Node, NodeId, Tree};

use bonsai_arch_config::{Config, ConfigFile, CONFIG_FILE};
use bonsai_arch_lang::rust::RustProject;
use bonsai_arch_lang::walk;
use bonsai_arch_scip::SemanticIndex;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// A loaded repository.
#[derive(Debug, Clone)]
pub struct RepoModel {
    pub root: PathBuf,
    pub config: Config,
    /// Whether `bonsai.toml` exists (otherwise `config` holds the defaults).
    pub configured: bool,
    /// Every walked file, repository-relative and sorted.
    pub files: Vec<String>,
    /// Parsed on first use: only some rules need syntax.
    rust: OnceLock<RustProject>,
    /// Facts from the repository's SCIP indexes, when it has any.
    pub semantic: Option<Semantic>,
}

/// The SCIP view of the repository and where it came from.
#[derive(Debug, Clone)]
pub struct Semantic {
    pub indexes: Vec<PathBuf>,
    pub index: SemanticIndex,
}

/// The repository could not be loaded.
#[derive(Debug)]
pub enum LoadError {
    Config(bonsai_arch_config::Error),
    Scip(bonsai_arch_scip::Error),
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LoadError::Config(e) => e.fmt(f),
            LoadError::Scip(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for LoadError {}

impl RepoModel {
    /// The Rust view of the repository, parsed on first call.
    pub fn rust(&self) -> &RustProject {
        self.rust
            .get_or_init(|| RustProject::load(&self.root, &self.files))
    }

    /// The capability tree: the declared nodes and every file, with a node per directory
    /// when the repository has no `bonsai.toml`.
    pub fn capability_tree(&self) -> Tree {
        if self.configured {
            Tree::build(&self.config, &self.files)
        } else {
            Tree::build_derived(&self.config, &self.files)
        }
    }

    /// Scans the content of every file of the model.
    pub fn scan(&self) -> Scan {
        Scan::run(&self.root, &self.files)
    }

    /// Loads `root`: `bonsai.toml` if present, the file list, each language's facts, and
    /// the SCIP indexes. An index that exists but cannot be read is an error, not an absence.
    pub fn load(root: &Path) -> Result<Self, LoadError> {
        let path = root.join(CONFIG_FILE);
        let (config, configured) = if path.is_file() {
            (
                ConfigFile::load(&path).map_err(LoadError::Config)?.config,
                true,
            )
        } else {
            (Config::default(), false)
        };
        let files = walk::files(root, &config.bonsai.skip);
        let indexes = bonsai_arch_scip::discover(root);
        let semantic = if indexes.is_empty() {
            None
        } else {
            let index = bonsai_arch_scip::load(&indexes).map_err(LoadError::Scip)?;
            Some(Semantic { indexes, index })
        };
        Ok(RepoModel {
            root: root.to_path_buf(),
            config,
            configured,
            files,
            rust: OnceLock::new(),
            semantic,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_config_files_and_rust() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("bonsai.toml"), "[bonsai]\nskip = [\"gen\"]\n").unwrap();
        std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"p\"\n").unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join("gen")).unwrap();
        std::fs::write(root.join("src/lib.rs"), "pub fn f() {}\n").unwrap();
        std::fs::write(root.join("gen/out.rs"), "").unwrap();
        let m = RepoModel::load(root).unwrap();
        assert!(m.configured);
        assert_eq!(m.files, ["Cargo.toml", "bonsai.toml", "src/lib.rs"]);
        assert_eq!(m.rust().packages.len(), 1);
    }
}
