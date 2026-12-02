//! Doxygen comments: which declaration a comment documents, and file-level docs.

use crate::item::DocState;
use tree_sitter::Node;

/// Whether comment `text` is Doxygen-style: `/** */`, `/*! */`, `///` or `//!`.
fn is_doxygen(text: &str) -> bool {
    (text.starts_with("/**") && !text.starts_with("/**/"))
        || text.starts_with("/*!")
        || text.starts_with("///")
        || text.starts_with("//!")
}

/// [`DocState::Outer`] when a Doxygen comment sits directly above `outer`; plain comments
/// may sit between. A comment trailing the previous declaration on its own line (`///<`)
/// belongs to that declaration, not to `outer`.
pub(super) fn leading(outer: &Node<'_>, src: &[u8]) -> DocState {
    let mut first_row = outer.start_position().row;
    let mut prev = outer.prev_sibling();
    while let Some(c) = prev.filter(|c| c.kind() == "comment") {
        if c.end_position().row + 1 < first_row {
            break;
        }
        let before = c.prev_sibling();
        if before.is_some_and(|b| b.end_position().row == c.start_position().row) {
            break;
        }
        if is_doxygen(c.utf8_text(src).unwrap_or_default()) {
            return DocState::Outer;
        }
        first_row = c.start_position().row;
        prev = before;
    }
    DocState::Missing
}

/// The file opens with a Doxygen comment that documents the file: `//!`, `/*! */`, a
/// `@file`/`\file` tag, or a block followed by a blank line.
pub(super) fn file_doc(root: &Node<'_>, src: &[u8]) -> bool {
    let Some(first) = root.named_child(0).filter(|n| n.kind() == "comment") else {
        return false;
    };
    let text = first.utf8_text(src).unwrap_or_default();
    if !is_doxygen(text) {
        return false;
    }
    if text.starts_with("/*!") || text.starts_with("//!") {
        return true;
    }
    if text.contains("@file") || text.contains("\\file") {
        return true;
    }
    first
        .next_sibling()
        .is_none_or(|n| n.start_position().row > first.end_position().row + 1)
}
