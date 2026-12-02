//! Bonsai's language layer: what files a repository has, which package and build target
//! each belongs to, how modules resolve, and the items (functions, types, modules…) in each
//! file, read from syntax trees rather than text lines.
//!
//! Languages plug in as adapters; Rust is the first ([`rust`]). Everything a rule needs to
//! know about a language (test spans, visibility, attached docs, module wiring) is decided
//! here, once, so rules never re-derive it from source text.

mod item;
/// The Rust adapter.
pub mod rust;
/// The repository file list.
pub mod walk;

pub use item::{DocState, FileRole, Item, ItemKind, Span, Visibility};
