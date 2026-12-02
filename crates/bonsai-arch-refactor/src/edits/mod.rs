//! Edits as data: a per-file list of byte-range replacements, each file pinned by the hash
//! it must have before the edit. Producers (`lsp`, `syntax`) emit these; the transaction
//! checks and applies them.

/// A language server asked for the edit.
pub mod lsp;
mod python_imports;
mod rust_paths;
/// Bonsai's own rewriter, from tree-sitter facts.
pub mod syntax;

use crate::error::RefactorError;
use std::collections::BTreeMap;

/// Replace `start..end` (bytes) with `new_text`. `start == end` inserts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEdit {
    /// First byte replaced.
    pub start: usize,
    /// One past the last byte replaced.
    pub end: usize,
    /// The replacement.
    pub new_text: String,
}

/// The edits to one file, valid only against the content with `before_hash`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEdit {
    /// Repository-relative path of the file as it is before the move.
    pub file: String,
    /// BLAKE3 (hex) of the file's bytes the edits were computed against.
    pub before_hash: String,
    /// Non-overlapping replacements.
    pub edits: Vec<TextEdit>,
}

/// Which producer made a [`WorkspaceEdit`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditSource {
    /// A language server's `workspace/willRenameFiles` answer; the command that ran.
    Lsp(String),
    /// Bonsai's own rewriter.
    Syntax,
}

impl std::fmt::Display for EditSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EditSource::Lsp(cmd) => write!(f, "language server ({cmd})"),
            EditSource::Syntax => write!(f, "syntax rewriter"),
        }
    }
}

/// Every edit of one move.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceEdit {
    /// Per-file edits, sorted by path.
    pub files: Vec<FileEdit>,
    /// Who produced them.
    pub source: EditSource,
}

/// BLAKE3 of `bytes`, hex.
pub fn hash(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

/// Collects edits per file and builds the [`FileEdit`]s against the files' current text.
#[derive(Default)]
pub(crate) struct EditSet {
    by_file: BTreeMap<String, Vec<TextEdit>>,
}

impl EditSet {
    /// Records an edit; an identical edit made twice (a file reached through two targets)
    /// counts once.
    pub(crate) fn push(&mut self, file: &str, edit: TextEdit) {
        let list = self.by_file.entry(file.to_string()).or_default();
        if !list.contains(&edit) {
            list.push(edit);
        }
    }

    /// Pins each file to the hash of `text_of(file)`.
    pub(crate) fn finish(
        self,
        source: EditSource,
        text_of: &dyn Fn(&str) -> Option<String>,
    ) -> Result<WorkspaceEdit, RefactorError> {
        let mut files = Vec::new();
        for (file, mut edits) in self.by_file {
            let text = text_of(&file)
                .ok_or_else(|| RefactorError::Edit(format!("cannot read `{file}`")))?;
            edits.sort_by_key(|e| (e.start, e.end));
            files.push(FileEdit {
                before_hash: hash(text.as_bytes()),
                file,
                edits,
            });
        }
        Ok(WorkspaceEdit { files, source })
    }
}

/// Checks `edits` against `text`: in range, on character boundaries, not overlapping.
pub fn check_edits(file: &str, text: &str, edits: &[TextEdit]) -> Result<(), RefactorError> {
    let mut sorted: Vec<&TextEdit> = edits.iter().collect();
    sorted.sort_by_key(|e| (e.start, e.end));
    let mut previous_end = 0;
    for e in sorted {
        if e.start > e.end || e.end > text.len() {
            return Err(RefactorError::Edit(format!(
                "`{file}`: edit {}..{} is out of range (file has {} bytes)",
                e.start,
                e.end,
                text.len()
            )));
        }
        if !text.is_char_boundary(e.start) || !text.is_char_boundary(e.end) {
            return Err(RefactorError::Edit(format!(
                "`{file}`: edit {}..{} splits a character",
                e.start, e.end
            )));
        }
        if e.start < previous_end {
            return Err(RefactorError::Edit(format!(
                "`{file}`: edits overlap at byte {}",
                e.start
            )));
        }
        previous_end = e.end;
    }
    Ok(())
}

/// `text` with `edits` applied; the edits must have passed [`check_edits`].
pub fn apply_edits(text: &str, edits: &[TextEdit]) -> String {
    let mut sorted: Vec<&TextEdit> = edits.iter().collect();
    sorted.sort_by_key(|e| (e.start, e.end));
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for e in sorted {
        out.push_str(&text[at..e.start]);
        out.push_str(&e.new_text);
        at = e.end;
    }
    out.push_str(&text[at..]);
    out
}

/// The byte offset of an LSP position (0-based line, UTF-16 code units in the line).
/// Characters past the end of a line clamp to the line end, as the protocol says.
pub fn utf16_to_byte(text: &str, line: u32, character: u32) -> Option<usize> {
    let mut start = 0;
    for _ in 0..line {
        start += text[start..].find('\n')? + 1;
    }
    let rest = &text[start..];
    let line_len = rest.find('\n').unwrap_or(rest.len());
    let content = rest[..line_len].trim_end_matches('\r');
    let mut units = 0u32;
    for (offset, ch) in content.char_indices() {
        if units >= character {
            return Some(start + offset);
        }
        units += ch.len_utf16() as u32;
        if units > character {
            return None; // inside a surrogate pair
        }
    }
    Some(start + content.len())
}

/// A readable before/after of every edit, grouped by the lines they touch.
pub fn render_diff(file: &str, text: &str, edits: &[TextEdit]) -> String {
    let mut sorted: Vec<&TextEdit> = edits.iter().collect();
    sorted.sort_by_key(|e| (e.start, e.end));
    let line_start = |at: usize| text[..at].rfind('\n').map_or(0, |i| i + 1);
    let line_end = |at: usize| text[at..].find('\n').map_or(text.len(), |i| at + i);
    let mut groups: Vec<(usize, usize, Vec<&TextEdit>)> = Vec::new();
    for e in sorted {
        let (s, t) = (line_start(e.start), line_end(e.end));
        match groups.last_mut() {
            Some((_, end, list)) if s <= *end => {
                *end = (*end).max(t);
                list.push(e);
            }
            _ => groups.push((s, t, vec![e])),
        }
    }
    let mut out = String::new();
    for (s, t, list) in groups {
        let line = text[..s].matches('\n').count() + 1;
        out.push_str(&format!("--- {file}:{line}\n"));
        for l in text[s..t].split('\n') {
            out.push_str(&format!("- {l}\n"));
        }
        let local: Vec<TextEdit> = list
            .iter()
            .map(|e| TextEdit {
                start: e.start - s,
                end: e.end - s,
                new_text: e.new_text.clone(),
            })
            .collect();
        let after = apply_edits(&text[s..t], &local);
        if after.is_empty() {
            continue;
        }
        for l in after.trim_end_matches('\n').split('\n') {
            out.push_str(&format!("+ {l}\n"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(start: usize, end: usize, new_text: &str) -> TextEdit {
        TextEdit {
            start,
            end,
            new_text: new_text.to_string(),
        }
    }

    #[test]
    fn utf16_positions_count_code_units_not_bytes() {
        // "é" is 2 bytes / 1 unit; "😀" is 4 bytes / 2 units.
        let text = "aé😀b\nsecond é\n";
        assert_eq!(utf16_to_byte(text, 0, 0), Some(0));
        assert_eq!(utf16_to_byte(text, 0, 2), Some(3));
        assert_eq!(utf16_to_byte(text, 0, 4), Some(7));
        assert_eq!(&text[utf16_to_byte(text, 0, 4).unwrap()..][..1], "b");
        assert_eq!(utf16_to_byte(text, 0, 3), None, "inside a surrogate pair");
        assert_eq!(utf16_to_byte(text, 1, 7), Some(text.len() - 3));
        assert_eq!(utf16_to_byte(text, 1, 99), Some(text.len() - 1), "clamps");
        assert_eq!(utf16_to_byte(text, 9, 0), None);
        assert_eq!(utf16_to_byte("a\r\nb", 0, 9), Some(1), "CR is not content");
    }

    #[test]
    fn overlapping_and_out_of_range_edits_are_rejected() {
        let text = "héllo";
        assert!(check_edits("f", text, &[edit(0, 1, "x"), edit(2, 3, "y")]).is_err());
        assert!(check_edits("f", text, &[edit(0, 3, "x"), edit(2, 4, "y")]).is_err());
        assert!(check_edits("f", text, &[edit(0, 99, "x")]).is_err());
        assert!(check_edits("f", text, &[edit(0, 1, "x"), edit(1, 1, "y")]).is_ok());
        assert_eq!(
            apply_edits(text, &[edit(3, 4, "L"), edit(0, 1, "H")]),
            "HéLlo"
        );
    }

    #[test]
    fn diff_shows_the_changed_lines() {
        let text = "a\nuse x::y;\nb\n";
        let d = render_diff("f.rs", text, &[edit(6, 10, "z::w")]);
        assert_eq!(d, "--- f.rs:2\n- use x::y;\n+ use z::w;\n");
    }
}
