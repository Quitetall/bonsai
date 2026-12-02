//! Local-first, content-addressed repository facts and bounded impact queries.
//!
//! A [`Fact`] is a typed, provenance-bearing statement (`subject predicate object`). A
//! [`SqliteFactStore`] keeps immutable, content-addressed [`Snapshot`]s of them; the snapshot
//! id is the BLAKE3 hash of its canonical facts, so the same inputs always give the same id.
//! [`BqlQuery`] runs bounded `IMPACT` / `DEPENDENCIES` traversals over a snapshot, and the
//! `graphql` feature (on by default) adds a read-only GraphQL projection.
//!
//! The on-disk schema and snapshot ids are those of Bonsai 0.x, so an existing
//! `.bonsai/facts.db` keeps working.

mod bql;
mod error;
mod fact;
mod from;
#[cfg(feature = "graphql")]
mod graphql;
mod store;

pub use bql::{BqlQuery, QueryResult, Traversal};
pub use error::{Error, Result};
pub use fact::{Fact, FactObject, Snapshot, SourceRef};
pub use from::{facts_from_blueprint, facts_from_scip};
#[cfg(feature = "graphql")]
pub use graphql::execute_query;
pub use store::{FactStore, SqliteFactStore};
