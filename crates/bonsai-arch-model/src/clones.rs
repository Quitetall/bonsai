//! Function clones: bodies that are copies of each other, read from syntax items.
//!
//! Every Rust, Python and TypeScript function, method and trait default with a body is a
//! candidate unless it is test code or trivial (fewer than [`MIN_BODY_LINES`] normalized
//! lines). A body is normalized by dropping comments and whitespace; equal normalized bodies
//! are clones. Candidates come from syntax spans, never from a line cutoff, so code after a
//! `#[cfg(test)]` import is seen (BLUT #6), and copies are counted one by one (BLUT #7).

use crate::RepoModel;
use bonsai_arch_lang::{Item, ItemKind};
use std::collections::BTreeMap;

/// A body shorter than this, after normalization, is too small to be worth deduplicating.
pub const MIN_BODY_LINES: usize = 6;

/// One copy of a cloned function.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct CloneSite {
    /// Repository-relative file.
    pub file: String,
    /// The function's name.
    pub name: String,
    /// 1-based line of the definition.
    pub line: u32,
}

/// Functions whose normalized bodies are identical.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloneGroup {
    /// Every copy, sorted.
    pub sites: Vec<CloneSite>,
    /// Normalized body lines.
    pub lines: usize,
}

impl CloneGroup {
    /// Copies beyond the first.
    pub fn redundant(&self) -> usize {
        self.sites.len().saturating_sub(1)
    }
}

/// Redundant copies over all of `groups`.
pub fn redundant_copies(groups: &[CloneGroup]) -> usize {
    groups.iter().map(CloneGroup::redundant).sum()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Syntax {
    CLike,
    Python,
}

/// Every clone group of the repository, largest first.
pub fn function_clones(model: &RepoModel) -> Vec<CloneGroup> {
    let mut found: BTreeMap<[u8; 32], (usize, Vec<CloneSite>)> = BTreeMap::new();
    let mut add =
        |path: &str, text: &str, syntax: Syntax, items: &mut dyn Iterator<Item = Item>| {
            for item in items {
                if let Some((hash, lines, site)) = candidate(path, text, syntax, &item) {
                    found
                        .entry(hash)
                        .or_insert_with(|| (lines, Vec::new()))
                        .1
                        .push(site);
                }
            }
        };
    for f in model.rust().files.values() {
        add(&f.path, &f.text, Syntax::CLike, &mut f.items());
    }
    for f in model.python().files.values() {
        add(&f.path, &f.text, Syntax::Python, &mut f.items());
    }
    for f in model.typescript().files.values() {
        add(&f.path, &f.text, Syntax::CLike, &mut f.items());
    }
    let mut groups: Vec<CloneGroup> = found
        .into_values()
        .filter(|(_, sites)| sites.len() > 1)
        .map(|(lines, mut sites)| {
            sites.sort();
            CloneGroup { sites, lines }
        })
        .collect();
    groups.sort_by(|a, b| {
        b.sites
            .len()
            .cmp(&a.sites.len())
            .then(b.lines.cmp(&a.lines))
            .then_with(|| a.sites[0].cmp(&b.sites[0]))
    });
    groups
}

fn candidate(
    path: &str,
    text: &str,
    syntax: Syntax,
    item: &Item,
) -> Option<([u8; 32], usize, CloneSite)> {
    let function = matches!(
        item.kind,
        ItemKind::Function | ItemKind::Method | ItemKind::TraitMethod
    );
    if !function || item.in_test || item.name.starts_with("test_") {
        return None;
    }
    let body = text.get(item.body?.start_byte..item.body?.end_byte)?;
    let lines = normalized_lines(body, syntax);
    if lines.len() < MIN_BODY_LINES {
        return None;
    }
    let hash = *blake3::hash(lines.join("\n").as_bytes()).as_bytes();
    let site = CloneSite {
        file: path.to_string(),
        name: item.name.clone(),
        line: item.span.start_line,
    };
    Some((hash, lines.len(), site))
}

/// The body without comments, enclosing braces and blank space, one string per line.
fn normalized_lines(body: &str, syntax: Syntax) -> Vec<String> {
    let inner = match syntax {
        Syntax::CLike => body
            .strip_prefix('{')
            .and_then(|b| b.strip_suffix('}'))
            .unwrap_or(body),
        Syntax::Python => body,
    };
    strip_comments(inner, syntax)
        .lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|l| !l.is_empty())
        .collect()
}

/// `src` with comments replaced by blanks. String and character literals are copied whole, so
/// comment markers inside them survive.
fn strip_comments(src: &str, syntax: Syntax) -> String {
    let c: Vec<char> = src.chars().collect();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    while i < c.len() {
        let rest = &c[i..];
        match syntax {
            Syntax::CLike if rest.starts_with(&['/', '/']) => {
                while i < c.len() && c[i] != '\n' {
                    i += 1;
                }
            }
            Syntax::CLike if rest.starts_with(&['/', '*']) => {
                i += 2;
                while i < c.len() && !c[i..].starts_with(&['*', '/']) {
                    if c[i] == '\n' {
                        out.push('\n');
                    }
                    i += 1;
                }
                i = (i + 2).min(c.len());
            }
            Syntax::Python if c[i] == '#' => {
                while i < c.len() && c[i] != '\n' {
                    i += 1;
                }
            }
            _ => {
                let end = literal_end(&c, i, syntax).unwrap_or(i + 1);
                out.extend(&c[i..end]);
                i = end;
            }
        }
    }
    out
}

/// The index just past the string or character literal starting at `i`, if one does.
fn literal_end(c: &[char], i: usize, syntax: Syntax) -> Option<usize> {
    let quote = c[i];
    if quote == '\'' && syntax == Syntax::CLike {
        // A character literal; otherwise a Rust lifetime, which is plain text.
        return match (c.get(i + 1), c.get(i + 2)) {
            (Some('\\'), _) => c[i + 2..]
                .iter()
                .position(|&x| x == '\'')
                .map(|p| i + 3 + p),
            (Some(_), Some('\'')) => Some(i + 3),
            _ => None,
        };
    }
    if !matches!(quote, '"' | '\'' | '`') {
        return None;
    }
    let triple = syntax == Syntax::Python && c[i..].starts_with(&[quote, quote, quote]);
    let mut j = i + if triple { 3 } else { 1 };
    while j < c.len() {
        if c[j] == '\\' {
            j += 2;
        } else if triple && c[j..].starts_with(&[quote, quote, quote]) {
            return Some(j + 3);
        } else if !triple && c[j] == quote {
            return Some(j + 1);
        } else {
            j += 1;
        }
    }
    Some(c.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(files: &[(&str, &str)]) -> (tempfile::TempDir, RepoModel) {
        let dir = tempfile::tempdir().unwrap();
        for (path, text) in files {
            let p = dir.path().join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        let m = RepoModel::load(dir.path()).unwrap();
        let _ = (m.rust(), m.python(), m.typescript());
        (dir, m)
    }

    const BODY: &str = "{\n    let mut out = Vec::new();\n    for p in s.as_bytes().chunks(2) {\n        // pair\n        out.push(p[0] ^ p[1]);\n    }\n    out.sort();\n    out.dedup();\n    out\n}\n";

    fn rust_fn(name: &str) -> String {
        format!("pub fn {name}(s: &str) -> Vec<u8> {BODY}")
    }

    #[test]
    fn three_copies_are_two_redundant_and_renames_still_match() {
        let (_d, m) = model(&[
            ("Cargo.toml", "[package]\nname = \"p\"\n"),
            ("src/lib.rs", "pub mod a;\npub mod b;\npub mod c;\n"),
            ("src/a.rs", &rust_fn("one")),
            ("src/b.rs", &rust_fn("two")),
            ("src/c.rs", &rust_fn("three")),
        ]);
        let groups = function_clones(&m);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].sites.len(), 3);
        assert_eq!(redundant_copies(&groups), 2);
    }

    #[test]
    fn test_code_and_trivial_bodies_are_not_clones() {
        let small = "pub fn f() -> u8 {\n    1\n}\n";
        let test_fn = format!("#[cfg(test)]\nmod tests {{\n    {}\n}}\n", rust_fn("t"));
        let (_d, m) = model(&[
            ("Cargo.toml", "[package]\nname = \"p\"\n"),
            ("src/lib.rs", "pub mod a;\npub mod b;\n"),
            ("src/a.rs", &format!("{small}{test_fn}")),
            ("src/b.rs", &format!("{small}{test_fn}")),
        ]);
        assert!(function_clones(&m).is_empty());
    }

    #[test]
    fn comment_markers_inside_strings_are_kept() {
        let a = normalized_lines(
            "{ let u = \"http://x\"; // c\n let v = '/'; }",
            Syntax::CLike,
        );
        assert_eq!(a, ["let u = \"http://x\";", "let v = '/';"]);
        let py = normalized_lines("x = 1  # one\ny = '#'\n", Syntax::Python);
        assert_eq!(py, ["x = 1", "y = '#'"]);
    }

    #[test]
    fn python_and_typescript_bodies_are_clones_too() {
        let py = "def f(a):\n    x = a + 1\n    y = x * 2\n    z = y - 3\n    w = z / 4\n    v = w + 5\n    return v\n";
        let ts = "export function f(a: number) {\n  const x = a + 1;\n  const y = x * 2;\n  const z = y - 3;\n  const w = z / 4;\n  const v = w + 5;\n  return v;\n}\n";
        let (_d, m) = model(&[("a.py", py), ("b.py", py), ("a.ts", ts), ("b.ts", ts)]);
        let groups = function_clones(&m);
        assert_eq!(groups.len(), 2, "{groups:?}");
        assert_eq!(redundant_copies(&groups), 2);
    }
}
