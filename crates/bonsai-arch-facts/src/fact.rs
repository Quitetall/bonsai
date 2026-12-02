//! The fact model.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The object of a fact: another entity or a literal.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "kebab-case")]
pub enum FactObject {
    /// Another entity, by id.
    Entity(String),
    /// A text literal.
    Text(String),
    /// An integer literal.
    Integer(i64),
    /// A boolean literal.
    Boolean(bool),
}

/// Where a fact came from.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SourceRef {
    /// The adapter that produced the fact (`bonsai-blueprint`, `scip`).
    pub adapter: String,
    /// The input it read, relative to the graph root when possible.
    pub locator: String,
    /// `b3:` digest of that input.
    pub digest: String,
}

/// One typed, provenance-bearing statement.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Fact {
    /// The entity the fact is about.
    pub subject: String,
    /// The relation (`depends-on`, `member-of`, `defined-in`, `realizes`).
    pub predicate: String,
    /// The other end of the relation.
    pub object: FactObject,
    /// Extra string attributes.
    #[serde(default)]
    pub attributes: BTreeMap<String, String>,
    /// Provenance.
    pub source: SourceRef,
}

/// An immutable, content-addressed set of facts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    /// `b3:` hash of the parent id and the canonical facts.
    pub id: String,
    /// The snapshot this one was built on, if any.
    pub parent_id: Option<String>,
    /// Number of distinct facts.
    pub fact_count: usize,
}
