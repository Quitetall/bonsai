//! Language-neutral syntax facts.

/// A region of one file: 1-based inclusive lines and a byte range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Span {
    pub start_line: u32,
    pub end_line: u32,
    pub start_byte: usize,
    pub end_byte: usize,
}

impl Span {
    pub(crate) fn of(node: &tree_sitter::Node<'_>) -> Self {
        Span {
            start_line: node.start_position().row as u32 + 1,
            end_line: node.end_position().row as u32 + 1,
            start_byte: node.start_byte(),
            end_byte: node.end_byte(),
        }
    }

    /// Number of lines covered.
    pub fn lines(&self) -> u32 {
        self.end_line - self.start_line + 1
    }
}

/// Why a file exists in its package. Decided by the build target that reaches it, never by
/// the file's name alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum FileRole {
    /// Library or binary code.
    Source,
    /// Reached only from a test target (`tests/`, or a test-only module).
    Test,
    Bench,
    Example,
    /// A build script and what it includes.
    Build,
    /// No build target reaches it.
    Unwired,
}

/// How far an item is visible.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Visibility {
    Private,
    /// Visible inside a parent module only (`pub(super)`, `pub(in path)`, `pub(self)`).
    Restricted,
    /// `pub(crate)`.
    Crate,
    /// `pub`.
    Public,
}

/// Whether an item carries documentation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DocState {
    /// An outer doc comment or `#[doc]` attribute is attached to the item.
    Outer,
    /// A module documented from inside (`//!`, `/*!`, `#![doc]`).
    Inner,
    Missing,
}

impl DocState {
    pub fn is_documented(self) -> bool {
        self != DocState::Missing
    }
}

/// What kind of item a syntax node declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ItemKind {
    Function,
    /// A function inside an `impl` block.
    Method,
    /// A function declared in a trait (with or without a default body).
    TraitMethod,
    Struct,
    /// A Python `class`.
    Class,
    Enum,
    Union,
    Trait,
    Impl,
    TypeAlias,
    Const,
    Static,
    Module,
    Macro,
    Use,
}

/// One item of a source file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub kind: ItemKind,
    /// The declared name; for an `impl`, the implementing type's text.
    pub name: String,
    /// Path of the enclosing module inside its file (inline `mod` blocks), outermost first.
    pub inline_modules: Vec<String>,
    /// The whole item, attributes and doc comments excluded.
    pub span: Span,
    /// The body (`{ … }`), when the item has one.
    pub body: Option<Span>,
    pub visibility: Visibility,
    pub doc: DocState,
    /// Inside test-only code: `#[cfg(test)]` on the item or an enclosing module, a test
    /// attribute (`#[test]`, `#[tokio::test]`, …), or a test-role file.
    pub in_test: bool,
    /// Outer attributes, as written (`#[derive(Debug)]`).
    pub attrs: Vec<String>,
    /// Function or module names given as strings in attributes, which make the target
    /// reachable (`#[serde(default = "f")]`, `with = "m"`, …).
    pub string_refs: Vec<String>,
    /// For an `impl` and its methods: the implemented trait, if any.
    pub trait_name: Option<String>,
    /// For a Python class: its base-class expressions as written (`Base`, `abc.ABC`), in
    /// order, keyword arguments (`metaclass=…`) left out. Empty for everything else.
    pub bases: Vec<String>,
}
