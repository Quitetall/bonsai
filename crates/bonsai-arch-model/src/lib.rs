//! The repository as every rule sees it: its configuration, its file list and the syntax
//! facts for each language, loaded once per run.

/// Function clones from syntax.
pub mod clones;
/// Which packages the SCIP indexes cover.
pub mod coverage;
/// Dead code over SCIP references.
pub mod dead;
/// Deriving `bonsai.toml` from the directory layout.
pub mod derive;
/// The Python to Rust FFI boundary.
pub mod ffi;
/// Unwired files and undocumented public items.
pub mod forgotten;
/// The leanness measurement.
pub mod lean;
/// The whole measurement, once.
pub mod measure;
/// Near-duplicate files.
pub mod near;
/// The content scan behind it.
pub mod scan;
/// Dependency cycles and misplaced files.
pub mod structure;
/// The capability tree and its invariants.
pub mod tree;
mod tree_build;

pub use lean::{DupGroup, LeanReport};
pub use measure::Measurement;
pub use scan::Scan;
pub use tree::{Kind, Node, NodeId, Tree};

use bonsai_arch_config::{Config, ConfigFile, CONFIG_FILE};
use bonsai_arch_lang::cpp::CppProject;
use bonsai_arch_lang::python::PythonProject;
use bonsai_arch_lang::rust::RustProject;
use bonsai_arch_lang::typescript::TypeScriptProject;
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
    /// Parsed on first use, like `rust`.
    python: OnceLock<PythonProject>,
    /// Parsed on first use, like `rust`.
    typescript: OnceLock<TypeScriptProject>,
    /// Parsed on first use, like `rust`.
    cpp: OnceLock<CppProject>,
    /// Facts from the repository's SCIP indexes, when it has any.
    pub semantic: Option<Semantic>,
}

/// A TypeScript or JavaScript source file.
fn is_script(file: &str) -> bool {
    [".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs"]
        .iter()
        .any(|ext| file.ends_with(ext))
}

/// A C or C++ source or header file.
fn is_cpp(file: &str) -> bool {
    [
        ".c", ".h", ".cc", ".cpp", ".cxx", ".hpp", ".hh", ".hxx", ".ipp", ".inl",
    ]
    .iter()
    .any(|ext| file.ends_with(ext))
}

/// File → files it depends on, from every available source.
#[derive(Debug, Clone, Default)]
pub struct DependencyGraph {
    pub edges: std::collections::BTreeMap<String, std::collections::BTreeSet<String>>,
    /// Where the edges came from (`scip`, `python-imports`, `typescript-imports`, `cpp-includes`).
    pub sources: Vec<&'static str>,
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
    /// The Python view of the repository, parsed on first call.
    pub fn python(&self) -> &PythonProject {
        self.python
            .get_or_init(|| PythonProject::load(&self.root, &self.files))
    }

    /// The TypeScript/JavaScript view of the repository, parsed on first call.
    pub fn typescript(&self) -> &TypeScriptProject {
        self.typescript
            .get_or_init(|| TypeScriptProject::load(&self.root, &self.files))
    }

    /// The C/C++ view of the repository, parsed on first call.
    pub fn cpp(&self) -> &CppProject {
        self.cpp
            .get_or_init(|| CppProject::load(&self.root, &self.files))
    }

    /// The file dependency graph the conformance rules judge: SCIP's file graph (every
    /// indexed language) united with the Python and TypeScript import graphs and the C/C++ include graph from syntax. `None` when neither
    /// exists, so a rule can say it was not measured instead of passing.
    pub fn dependency_graph(&self) -> Option<DependencyGraph> {
        let mut graph = DependencyGraph::default();
        if let Some(semantic) = &self.semantic {
            graph.sources.push("scip");
            for (from, tos) in &semantic.index.file_deps {
                graph
                    .edges
                    .entry(from.clone())
                    .or_default()
                    .extend(tos.iter().cloned());
            }
        }
        if self.files.iter().any(|f| f.ends_with(".py")) {
            graph.sources.push("python-imports");
            for (from, tos) in &self.python().imports.graph {
                let tos = tos.iter().filter(|t| *t != from).cloned();
                graph.edges.entry(from.clone()).or_default().extend(tos);
            }
        }
        if self.files.iter().any(|f| is_script(f)) {
            graph.sources.push("typescript-imports");
            for (from, tos) in &self.typescript().imports.graph {
                let tos = tos.iter().filter(|t| *t != from).cloned();
                graph.edges.entry(from.clone()).or_default().extend(tos);
            }
        }
        if self.files.iter().any(|f| is_cpp(f)) {
            graph.sources.push("cpp-includes");
            for (from, tos) in &self.cpp().includes.graph {
                let tos = tos.iter().filter(|t| *t != from).cloned();
                graph.edges.entry(from.clone()).or_default().extend(tos);
            }
        }
        (!graph.sources.is_empty()).then_some(graph)
    }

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
            let index = bonsai_arch_scip::load_under(root, &indexes).map_err(LoadError::Scip)?;
            Some(Semantic { indexes, index })
        };
        Ok(RepoModel {
            root: root.to_path_buf(),
            config,
            configured,
            files,
            rust: OnceLock::new(),
            python: OnceLock::new(),
            typescript: OnceLock::new(),
            cpp: OnceLock::new(),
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
