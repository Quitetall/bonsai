//! Blueprint files: a declared logical shape (TOML), its lock (JSON, schema 2) and the
//! results of running its witnesses (JSON). Data only; validation, digests and evolution
//! checks live in `bonsai-arch-blueprint`.

use crate::error::{read, Error, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// The lock schema this version reads and writes.
pub const LOCK_SCHEMA_VERSION: u32 = 2;

/// A blueprint file: one logical shape and the code bound to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Blueprint {
    #[serde(rename = "blueprint")]
    pub meta: BlueprintMeta,
    #[serde(default, rename = "slot")]
    pub slots: Vec<Slot>,
    #[serde(default, rename = "port")]
    pub ports: Vec<Port>,
    #[serde(default, rename = "flow")]
    pub flows: Vec<Flow>,
    #[serde(default, rename = "implementation")]
    pub implementations: Vec<Implementation>,
    #[serde(default, rename = "adapter")]
    pub adapters: Vec<CompatibilityAdapter>,
    #[serde(default, rename = "witness")]
    pub witnesses: Vec<Witness>,
}

/// `[blueprint]`: identity and lifecycle of the shape.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlueprintMeta {
    pub id: String,
    #[serde(default)]
    pub lifecycle: Lifecycle,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub supersedes: Option<String>,
}

/// Only a `Locked` shape can be frozen into a lock file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lifecycle {
    #[default]
    Draft,
    Locked,
    Superseded,
}

/// A logical stage of the shape.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Slot {
    pub id: String,
    #[serde(default)]
    pub responsibility: String,
    #[serde(default)]
    pub invariants: Vec<String>,
    /// Implementations may fuse this slot with its neighbours.
    #[serde(default)]
    pub allow_fusion: bool,
}

/// A typed boundary of a slot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Port {
    pub id: String,
    pub slot: String,
    pub direction: Direction,
    pub schema: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub compatibility: CompatibilityPolicy,
}

/// Whether data enters or leaves a slot through the port.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Input,
    Output,
}

/// How a port's schema may change: freely (`internal`), by version, or never (`permanent`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CompatibilityPolicy {
    #[default]
    Internal,
    Versioned,
    Permanent,
}

/// An edge from an output port to an input port.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Flow {
    pub from: String,
    pub to: String,
    #[serde(default)]
    pub stateful: bool,
    #[serde(default)]
    pub optional: bool,
}

/// Code that realizes one or more slots.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Implementation {
    pub id: String,
    pub slots: Vec<String>,
    #[serde(default)]
    pub bindings: Vec<String>,
    #[serde(default)]
    pub variant_of: Option<String>,
}

/// Code that converts between two port schemas, with the witnesses that prove it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompatibilityAdapter {
    pub id: String,
    pub from: String,
    pub to: String,
    #[serde(default)]
    pub binding: String,
    #[serde(default)]
    pub witnesses: Vec<String>,
}

/// A command whose success proves part of the shape's contract.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Witness {
    pub id: String,
    pub kind: WitnessKind,
    #[serde(default)]
    pub command: String,
    /// Port ids the witness covers.
    #[serde(default)]
    pub covers: Vec<String>,
}

/// What kind of evidence a witness command produces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WitnessKind {
    Static,
    Typecheck,
    Schema,
    Golden,
    Property,
    Differential,
    Abi,
    Command,
}

/// One witness run, as `blueprint verify` records it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WitnessResult {
    pub id: String,
    pub passed: bool,
    #[serde(default)]
    pub detail: String,
}

/// A frozen shape: its digest, its permanent ports and the witnesses that proved it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlueprintLock {
    pub schema_version: u32,
    pub blueprint_id: String,
    pub shape_digest: String,
    pub permanent_ports: Vec<String>,
    pub witnesses: Vec<Witness>,
}

impl Blueprint {
    pub fn load(path: &Path) -> Result<Self> {
        toml::from_str(&read(path)?).map_err(|e| Error::parse(path, e))
    }
}

impl BlueprintLock {
    pub fn load(path: &Path) -> Result<Self> {
        serde_json::from_str(&read(path)?).map_err(|e| Error::parse(path, e))
    }

    /// Pretty JSON with a trailing newline, as lock files are committed.
    pub fn to_text(&self) -> String {
        serde_json::to_string_pretty(self).expect("lock serializes") + "\n"
    }
}

impl WitnessResult {
    pub fn load_all(path: &Path) -> Result<Vec<Self>> {
        serde_json::from_str(&read(path)?).map_err(|e| Error::parse(path, e))
    }

    /// Pretty JSON with a trailing newline, as `blueprint verify` writes it.
    pub fn to_text(results: &[Self]) -> String {
        serde_json::to_string_pretty(results).expect("results serialize") + "\n"
    }
}
