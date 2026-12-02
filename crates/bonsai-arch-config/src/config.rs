//! `bonsai.toml`: the declared architecture of a repository.
//!
//! [`Config`] is the typed view. [`ConfigFile`] also keeps the parsed document, so a tool
//! that edits the file (or a repository that edits it as text, as LamQuant does) keeps its
//! comments and layout.

use crate::error::{read, Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// Directory names never descended into unless `[bonsai].skip` says otherwise.
pub const DEFAULT_SKIP: &[&str] = &[
    "target",
    ".git",
    ".bonsai",
    "node_modules",
    "__pycache__",
    ".venv",
    "_dist",
];

/// The whole `bonsai.toml`. Field names and defaults match Bonsai 0.1 exactly.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
pub struct Config {
    #[serde(default)]
    pub bonsai: Meta,
    /// The repository's own docs compose/check command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub docs: Option<DocsCfg>,
    /// Conformance rules for `check`. Absent: only the leanness ratchet applies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rules: Option<Rules>,
    /// `[health]`: what the code-health signals (`lean`) leave out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health: Option<Health>,
    /// The `bonsai-github` compliance profile, kept as raw TOML: that tool owns its schema.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github: Option<toml::Table>,
    /// `[refactor]`: how `move` verifies a change and which language servers it asks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refactor: Option<RefactorCfg>,
    #[serde(default, rename = "contract", skip_serializing_if = "Vec::is_empty")]
    pub contracts: Vec<Contract>,
    #[serde(default, rename = "node")]
    pub nodes: Vec<NodeSpec>,
}

/// `[bonsai]`.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct Meta {
    /// The root node id.
    #[serde(default = "default_root")]
    pub root: String,
    #[serde(default = "default_version")]
    pub version: u32,
    /// Directory names never descended into. Replaces [`DEFAULT_SKIP`] when present.
    #[serde(default = "default_skip")]
    pub skip: Vec<String>,
    /// Depth cap for `init` (`None`: unbounded).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_init_depth: Option<usize>,
}

impl Default for Meta {
    fn default() -> Self {
        Meta {
            root: default_root(),
            version: default_version(),
            skip: default_skip(),
            max_init_depth: None,
        }
    }
}

fn default_root() -> String {
    ".".to_string()
}

fn default_version() -> u32 {
    1
}

fn default_skip() -> Vec<String> {
    DEFAULT_SKIP.iter().map(|s| s.to_string()).collect()
}

/// `[health]`: exemptions for the code-health signals.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
pub struct Health {
    /// Globs of files that are duplicated by design (a `LICENSE` per published package,
    /// benchmark metadata). A matching file is dropped from `duplicate` and `near-duplicate`
    /// and counted as allowed instead.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow_duplicates: Vec<String>,
}

/// `[docs]`. Bonsai has no built-in composer; this names the repository's.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct DocsCfg {
    /// Shell command run at the repository root.
    pub compose: String,
}

/// `[refactor]`: settings of the safe-refactoring engine.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
pub struct RefactorCfg {
    /// Shell command run in the package directory after a change; failure rolls it back.
    /// Absent: the language default (`cargo check --all-targets`, `compileall` + pyright).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verify: Option<String>,
    /// Language server command per language (`rust`, `python`, `typescript`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub lsp: BTreeMap<String, String>,
}

/// `[rules]`. Every rule is opt-in.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
pub struct Rules {
    /// Architecture layers, most stable first. Dependencies must point down this list.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<String>,
    /// Ceiling on files directly inside one directory (0: unbounded).
    #[serde(default)]
    pub max_files_per_dir: usize,
    /// A misplaced file fails the gate instead of only being reported.
    #[serde(default)]
    pub enforce_placement: bool,
    /// A dependency cycle fails the gate instead of only being reported.
    #[serde(default)]
    pub forbid_cycles: bool,
    /// Ceiling on containment depth (0: unbounded).
    #[serde(default)]
    pub max_depth: usize,
    /// Ceiling on the number of declared layers (0: unbounded).
    #[serde(default)]
    pub max_layers: usize,
    /// Exemptions, each `rule` or `rule:path-glob`. Exempted findings are still reported.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow: Vec<String>,
}

/// `[[contract]]`: what code under `path` must do, must not do, and must keep.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
pub struct Contract {
    /// Repository-relative path prefix the contract governs.
    pub path: String,
    /// Name used in messages.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub level: String,
    /// Source text that marks a file as a member of this level. Absent: every file is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when_defines: Option<String>,
    /// The trait a member must implement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub must_impl: Option<String>,
    /// Source text forbidden anywhere under `path`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub forbid: Vec<String>,
    /// A trait that must keep existing in the repository.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sealed: Option<String>,
}

/// `[[node]]`: one declared node of the capability tree.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct NodeSpec {
    pub id: String,
    /// `atom` or `composite`; inferred when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// `code` or `docs`; inferred when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plane: Option<String>,
    /// The node's declared home; the root when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub anchors: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depends_on: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub facets: BTreeMap<String, String>,
}

impl Config {
    pub fn parse(text: &str) -> std::result::Result<Self, toml::de::Error> {
        toml::from_str(text)
    }
}

/// A loaded `bonsai.toml`: the typed [`Config`] and the document it came from.
#[derive(Debug, Clone)]
pub struct ConfigFile {
    pub config: Config,
    document: toml_edit::DocumentMut,
}

impl ConfigFile {
    pub fn load(path: &Path) -> Result<Self> {
        Self::parse_at(path, &read(path)?)
    }

    /// Parses `text`; `path` is used in error messages only.
    pub fn parse_at(path: &Path, text: &str) -> Result<Self> {
        let config = Config::parse(text).map_err(|e| Error::parse(path, e))?;
        let document = text
            .parse::<toml_edit::DocumentMut>()
            .map_err(|e| Error::parse(path, e))?;
        Ok(ConfigFile { config, document })
    }

    /// A file holding `config`, serialized as Bonsai 0.1 wrote `bonsai.toml` (pretty TOML).
    /// `path` is used in error messages only.
    pub fn from_config(path: &Path, config: Config) -> Result<Self> {
        let text = toml::to_string_pretty(&config).map_err(|e| Error::parse(path, e))?;
        let document = text
            .parse::<toml_edit::DocumentMut>()
            .map_err(|e| Error::parse(path, e))?;
        Ok(ConfigFile { config, document })
    }

    /// Writes [`to_text`](Self::to_text) to `path`.
    pub fn write(&self, path: &Path) -> Result<()> {
        std::fs::write(path, self.to_text()).map_err(|source| Error::Io {
            path: path.to_path_buf(),
            source,
        })
    }

    /// The file as it should be written back. Unchanged input round-trips byte for byte.
    pub fn to_text(&self) -> String {
        self.document.to_string()
    }

    /// The lossless document, for edits that must keep comments and layout.
    pub fn document(&self) -> &toml_edit::DocumentMut {
        &self.document
    }
}

#[cfg(test)]
mod from_config_tests {
    use super::*;

    #[test]
    fn a_serialized_config_parses_back_and_round_trips_its_text() {
        let config = Config::parse("[[node]]\nid = \"src\"\n").unwrap();
        let file = ConfigFile::from_config(Path::new("bonsai.toml"), config.clone()).unwrap();
        let text = file.to_text();
        let again = ConfigFile::parse_at(Path::new("bonsai.toml"), &text).unwrap();
        assert_eq!(again.config, config);
        assert_eq!(again.to_text(), text);
    }
}
