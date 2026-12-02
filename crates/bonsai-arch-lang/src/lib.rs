//! Bonsai's language layer: what files a repository has, which package and build target
//! each belongs to, how modules resolve, and the items (functions, types, modules…) in each
//! file, read from syntax trees rather than text lines.
//!
//! Languages plug in as adapters; Rust ([`rust`]), Python ([`python`]),
//! TypeScript/JavaScript ([`typescript`]) and C/C++ ([`cpp`]) are in. Everything a rule needs to know about a language (test spans, visibility, attached docs, module wiring) is decided
//! here, once, so rules never re-derive it from source text.

/// The C and C++ adapter: build units (`compile_commands.json`, CMake), `#include` resolution,
/// file roles and items read from tree-sitter-c and tree-sitter-cpp syntax trees.
pub mod cpp;
mod item;
/// The Python adapter: projects and import roots, module and import resolution, file roles and
/// items read from tree-sitter-python syntax trees.
pub mod python;
/// The Rust adapter.
pub mod rust;
/// The TypeScript and JavaScript adapter: npm packages and tsconfig options, import resolution
/// (`paths`, workspace packages, `exports`), file roles and items read from tree-sitter-typescript
/// syntax trees.
pub mod typescript;
/// The repository file list.
pub mod walk;

pub use item::{DocState, FileRole, Item, ItemKind, Span, Visibility};
