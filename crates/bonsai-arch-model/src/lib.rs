//! The repository as every rule sees it: its configuration, its file list and the syntax
//! facts for each language, loaded once per run.

use bonsai_arch_config::{Config, ConfigFile, CONFIG_FILE};
use bonsai_arch_lang::rust::RustProject;
use bonsai_arch_lang::walk;
use std::path::{Path, PathBuf};

/// A loaded repository.
#[derive(Debug, Clone)]
pub struct RepoModel {
    pub root: PathBuf,
    pub config: Config,
    /// Whether `bonsai.toml` exists (otherwise `config` holds the defaults).
    pub configured: bool,
    /// Every walked file, repository-relative and sorted.
    pub files: Vec<String>,
    pub rust: RustProject,
}

impl RepoModel {
    /// Loads `root`: `bonsai.toml` if present, the file list, then each language's facts.
    pub fn load(root: &Path) -> bonsai_arch_config::Result<Self> {
        let path = root.join(CONFIG_FILE);
        let (config, configured) = if path.is_file() {
            (ConfigFile::load(&path)?.config, true)
        } else {
            (Config::default(), false)
        };
        let files = walk::files(root, &config.bonsai.skip);
        let rust = RustProject::load(root, &files);
        Ok(RepoModel {
            root: root.to_path_buf(),
            config,
            configured,
            files,
            rust,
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
        assert_eq!(m.rust.packages.len(), 1);
    }
}
