//! Bonsai Query Language: bounded dependency and impact traversals.

use crate::{Error, Fact, Result};
use serde::{Deserialize, Serialize};

/// Which way a query walks `depends-on` edges.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Traversal {
    /// What the entity depends on.
    Dependencies,
    /// What depends on the entity.
    Impact,
}

/// A parsed `(DEPENDENCIES|IMPACT) <entity> DEPTH <1..64>` query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BqlQuery {
    /// The walk direction.
    pub traversal: Traversal,
    /// The entity to start from.
    pub entity: String,
    /// Maximum hops, 1 to 64.
    pub depth: usize,
}

impl BqlQuery {
    /// Parses query text; keywords are case-insensitive.
    pub fn parse(text: &str) -> Result<Self> {
        let parts: Vec<&str> = text.split_whitespace().collect();
        if parts.len() != 4 || !parts[2].eq_ignore_ascii_case("DEPTH") {
            return Err(Error::new(
                "BQL syntax: (DEPENDENCIES|IMPACT) <entity> DEPTH <1..64>",
            ));
        }
        let traversal = if parts[0].eq_ignore_ascii_case("DEPENDENCIES") {
            Traversal::Dependencies
        } else if parts[0].eq_ignore_ascii_case("IMPACT") {
            Traversal::Impact
        } else {
            return Err(Error::new(format!(
                "unknown BQL traversal '{}': expected DEPENDENCIES or IMPACT",
                parts[0]
            )));
        };
        let depth: usize = parts[3].parse().map_err(|e: std::num::ParseIntError| {
            Error::new(format!("BQL depth must be an integer: {e}"))
        })?;
        if !(1..=64).contains(&depth) {
            return Err(Error::new("BQL depth must be between 1 and 64"));
        }
        Ok(Self {
            traversal,
            entity: parts[1].into(),
            depth,
        })
    }
}

/// The entities a query reached, nearest first, and the facts that connect them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueryResult {
    /// Reached entities in breadth-first order (ties by id).
    pub entities: Vec<String>,
    /// Every `depends-on` fact the walk followed, sorted.
    pub supporting_facts: Vec<Fact>,
}
