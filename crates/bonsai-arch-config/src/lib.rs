//! Loaders for the files Bonsai reads and writes.
//!
//! | File | Type |
//! |---|---|
//! | `bonsai.toml` | [`ConfigFile`] (typed [`Config`] plus the lossless document) |
//! | `bonsai.lean.json` | [`BaselineFile`] (typed [`LeanBaseline`]; `_*` note keys kept) |
//! | `*.toml` blueprint | [`Blueprint`] |
//! | blueprint lock | [`BlueprintLock`] (schema version 2) |
//! | witness results | `Vec<`[`WitnessResult`]`>` |
//!
//! Every loader that writes back preserves what it does not own: comments and layout in
//! `bonsai.toml`, note keys and their order in `bonsai.lean.json`.

mod baseline;
mod blueprint;
mod config;
mod error;
mod glob;

pub use baseline::{BaselineFile, LeanBaseline};
pub use blueprint::{
    Blueprint, BlueprintLock, BlueprintMeta, CompatibilityAdapter, CompatibilityPolicy, Direction,
    Flow, Implementation, Lifecycle, Port, Slot, Witness, WitnessKind, WitnessResult,
    LOCK_SCHEMA_VERSION,
};
pub use config::{
    Config, ConfigFile, Contract, DocsCfg, Health, Meta, NodeSpec, RefactorCfg, Rules, DEFAULT_SKIP,
};
pub use error::{Error, Result};
pub use glob::glob_match;

/// The configuration file name at a repository root.
pub const CONFIG_FILE: &str = "bonsai.toml";
/// The leanness ratchet baseline at a repository root.
pub const BASELINE_FILE: &str = "bonsai.lean.json";
