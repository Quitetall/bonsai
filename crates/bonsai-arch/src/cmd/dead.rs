//! Symbols no public item, `main` or trait impl reaches: what `bonsai index` lists as dead.
//!
//! Deliberately conservative and Rust-only: liveness rests on a source heuristic (`pub`,
//! `impl Trait for`), which says nothing about a Python or TypeScript symbol.

use bonsai_arch_scip::{SemanticIndex, Symbol};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Rust symbols not reachable from the public API, `main` and trait impls, outside any
/// `#[cfg(test)]` region, ordered by file and line.
pub fn dead_symbols<'a>(index: &'a SemanticIndex, root: &Path) -> Vec<&'a Symbol> {
    let live = reachable(index, &roots(index, root));
    let mut test_from: BTreeMap<&str, Option<usize>> = BTreeMap::new();
    let mut dead: Vec<&Symbol> = index
        .symbols
        .iter()
        .filter(|(id, _)| !live.contains(*id))
        .map(|(_, s)| s)
        .filter(|s| s.file.ends_with(".rs"))
        .filter(|s| {
            let cutoff = *test_from
                .entry(&s.file)
                .or_insert_with(|| test_region_start(root, &s.file));
            cutoff.is_none_or(|line| (s.line as usize - 1) < line)
        })
        .collect();
    dead.sort_by(|a, b| (&a.file, a.line).cmp(&(&b.file, b.line)));
    dead
}

/// `main`, every SCIP-declared implementation, every `pub` definition, and every method of
/// an `impl Trait for Type` (reached by dynamic dispatch, which SCIP does not record).
fn roots(index: &SemanticIndex, root: &Path) -> BTreeSet<String> {
    let mut roots = BTreeSet::new();
    let mut cache: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for (id, sym) in &index.symbols {
        if sym.is_implementation || sym.display_name == "main" {
            roots.insert(id.clone());
            continue;
        }
        let lines = cache
            .entry(&sym.file)
            .or_insert_with(|| read_lines(root, &sym.file));
        let at = (sym.line as usize).saturating_sub(1);
        if let Some(line) = lines.get(at) {
            let t = line.trim_start();
            if t.starts_with("pub ") || t.starts_with("pub(") {
                roots.insert(id.clone());
                continue;
            }
        }
        if enclosing_impl_is_trait(lines, at) {
            roots.insert(id.clone());
        }
    }
    roots
}

/// Every symbol reachable from `entry` along reference edges.
fn reachable(index: &SemanticIndex, entry: &BTreeSet<String>) -> BTreeSet<String> {
    let mut seen = entry.clone();
    let mut stack: Vec<String> = entry.iter().cloned().collect();
    while let Some(s) = stack.pop() {
        for out in index.refs.get(&s).into_iter().flatten() {
            if seen.insert(out.clone()) {
                stack.push(out.clone());
            }
        }
    }
    seen
}

/// Whether the nearest `impl` header above `def_line` is `impl Trait for Type`.
fn enclosing_impl_is_trait(lines: &[String], def_line: usize) -> bool {
    if lines.is_empty() {
        return false;
    }
    let mut i = def_line.min(lines.len() - 1);
    loop {
        let t = lines[i].trim_start();
        if t.starts_with("impl ") || t.starts_with("impl<") {
            return t.split('{').next().unwrap_or(t).contains(" for ");
        }
        if i == 0 {
            return false;
        }
        i -= 1;
    }
}

fn read_lines(root: &Path, file: &str) -> Vec<String> {
    std::fs::read_to_string(root.join(file))
        .map(|t| t.lines().map(String::from).collect())
        .unwrap_or_default()
}

/// The 0-based line of the first `#[cfg(test)]` in a file; everything after it is test code.
fn test_region_start(root: &Path, file: &str) -> Option<usize> {
    read_lines(root, file)
        .iter()
        .position(|l| l.trim_start().starts_with("#[cfg(test)]"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sym(name: &str, line: u32) -> Symbol {
        Symbol {
            display_name: name.to_string(),
            kind: 17,
            file: "src/lib.rs".to_string(),
            line,
            is_implementation: false,
        }
    }

    #[test]
    fn only_what_nothing_public_reaches_is_dead() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(
            dir.path().join("src/lib.rs"),
            "pub fn api() { used(); }\nfn used() {}\nfn unused() {}\nimpl Tr for X {\n    fn m(&self) {}\n}\n#[cfg(test)]\nmod t {\n    fn in_tests() {}\n}\n",
        )
        .unwrap();
        let mut index = SemanticIndex::default();
        for (id, name, line) in [
            ("api", "api", 1),
            ("used", "used", 2),
            ("unused", "unused", 3),
            ("m", "m", 5),
            ("t", "in_tests", 9),
        ] {
            index.symbols.insert(id.to_string(), sym(name, line));
        }
        index
            .refs
            .entry("api".to_string())
            .or_default()
            .insert("used".to_string());
        let dead: Vec<_> = dead_symbols(&index, dir.path())
            .iter()
            .map(|s| s.display_name.as_str())
            .collect();
        assert_eq!(dead, ["unused"]);
    }
}
