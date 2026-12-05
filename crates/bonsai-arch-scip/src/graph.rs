//! Building the symbol and file graphs from a SCIP index.

use scip::types::Index;
use std::collections::{BTreeMap, BTreeSet};

/// `SymbolRole::Definition`.
const ROLE_DEFINITION: i32 = 1;
/// `SymbolInformation.Kind::Module`.
const KIND_MODULE: i32 = 29;

/// A SCIP range normalized to (start line, start column, end line, end column), 0-based.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Range {
    sl: i32,
    sc: i32,
    el: i32,
    ec: i32,
}

impl Range {
    fn from_scip(r: &[i32]) -> Option<Range> {
        match *r {
            [sl, sc, ec] => Some(Range { sl, sc, el: sl, ec }),
            [sl, sc, el, ec, ..] => Some(Range { sl, sc, el, ec }),
            _ => None,
        }
    }

    fn contains(&self, line: i32, col: i32) -> bool {
        (line, col) >= (self.sl, self.sc) && (line, col) <= (self.el, self.ec)
    }

    fn span(&self) -> (i32, i32) {
        (self.el - self.sl, self.ec - self.sc)
    }
}

/// A symbol defined in an indexed file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Symbol {
    pub display_name: String,
    pub kind: i32,
    pub file: String,
    /// 1-based line of the definition.
    pub line: u32,
    /// SCIP marks it as implementing another symbol (a trait method).
    pub is_implementation: bool,
}

/// A reference SCIP did not place inside any definition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LooseRef {
    /// The file it occurs in.
    pub file: String,
    /// 1-based line.
    pub line: u32,
    /// The referenced symbol.
    pub target: String,
}

/// Symbols, symbol references and file dependencies from one or more indexes.
#[derive(Debug, Clone, Default)]
pub struct SemanticIndex {
    pub symbols: BTreeMap<String, Symbol>,
    /// Symbol → the symbols its definition references.
    pub refs: BTreeMap<String, BTreeSet<String>>,
    /// File → the files whose symbols it uses. Module references (`mod x;`, `use a::b` of a
    /// module) are containment, not use, and are left out.
    pub file_deps: BTreeMap<String, BTreeSet<String>>,
    /// References no definition's enclosing range contains: module-level code, or an indexer
    /// that records no enclosing ranges (scip-python). Consumers attribute them by syntax.
    pub loose_refs: Vec<LooseRef>,
    /// Every file the indexes cover.
    pub documents: BTreeSet<String>,
    /// Reference occurrences seen (every non-definition occurrence, resolved or not).
    pub occurrences: usize,
}

/// The name in a SCIP symbol's last descriptor, for indexers that leave `display_name` empty
/// (scip-python): `` `pkg._impl`/helper(). `` is `helper`, `pkg/Thing#` is `Thing`,
/// `` `a.b`/C#run(). `` is `run`. Backquoted names lose their quotes.
fn descriptor_name(symbol: &str) -> String {
    let mut rest = symbol.trim_end();
    // Suffix of the last descriptor: `().` method, `#` type, `.` term, `/` namespace, `:` meta.
    for suffix in ["().", "#", ".", "/", ":", "!"] {
        if let Some(r) = rest.strip_suffix(suffix) {
            rest = r;
            break;
        }
    }
    // A method disambiguator: `name(+1).` leaves `name(+1)` here.
    if let Some(open) = rest.rfind('(').filter(|_| rest.ends_with(')')) {
        rest = &rest[..open];
    }
    if let Some(r) = rest.strip_suffix('`') {
        let start = r.rfind('`').map_or(0, |i| i + 1);
        return r[start..].to_string();
    }
    let start = rest
        .rfind(|c: char| matches!(c, '/' | '#' | '.' | ' ' | ':' | '`'))
        .map_or(0, |i| i + 1);
    rest[start..].to_string()
}

impl SemanticIndex {
    pub(crate) fn from_index(index: &Index) -> Self {
        let mut g = SemanticIndex::default();
        // Definitions first, with each file's enclosing ranges, tightest first, so a
        // reference is attributed to the innermost definition around it.
        let mut enclosers: BTreeMap<&str, Vec<(String, Range)>> = BTreeMap::new();
        for doc in &index.documents {
            g.documents.insert(doc.relative_path.clone());
            for occ in &doc.occurrences {
                let is_def = occ.symbol_roles & ROLE_DEFINITION != 0;
                if !is_def || occ.symbol.is_empty() || occ.symbol.starts_with("local ") {
                    continue;
                }
                let Some(def) = Range::from_scip(&occ.range) else {
                    continue;
                };
                let enclosing = Range::from_scip(&occ.enclosing_range).unwrap_or(def);
                let info = doc.symbols.iter().find(|s| s.symbol == occ.symbol);
                g.symbols.insert(
                    occ.symbol.clone(),
                    Symbol {
                        display_name: info
                            .map(|s| s.display_name.clone())
                            .filter(|n| !n.is_empty())
                            .unwrap_or_else(|| descriptor_name(&occ.symbol)),
                        kind: info.map(|s| s.kind.value()).unwrap_or_default(),
                        file: doc.relative_path.clone(),
                        line: def.sl as u32 + 1,
                        is_implementation: info
                            .is_some_and(|s| s.relationships.iter().any(|r| r.is_implementation)),
                    },
                );
                enclosers
                    .entry(doc.relative_path.as_str())
                    .or_default()
                    .push((occ.symbol.clone(), enclosing));
            }
        }
        for list in enclosers.values_mut() {
            list.sort_by_key(|(_, r)| r.span());
        }

        for doc in &index.documents {
            let file = doc.relative_path.as_str();
            let table = enclosers.get(file);
            for occ in &doc.occurrences {
                if occ.symbol_roles & ROLE_DEFINITION != 0 {
                    continue;
                }
                g.occurrences += 1;
                let Some(target) = g.symbols.get(&occ.symbol) else {
                    continue;
                };
                let (target_file, target_kind) = (target.file.clone(), target.kind);
                let Some(at) = Range::from_scip(&occ.range) else {
                    continue;
                };
                let from = table
                    .and_then(|list| list.iter().find(|(_, r)| r.contains(at.sl, at.sc)))
                    .map(|(s, _)| s.clone());
                match from {
                    Some(from) if from != occ.symbol => {
                        g.refs.entry(from).or_default().insert(occ.symbol.clone());
                    }
                    Some(_) => {}
                    None => g.loose_refs.push(LooseRef {
                        file: file.to_string(),
                        line: at.sl as u32 + 1,
                        target: occ.symbol.clone(),
                    }),
                }
                if file != target_file && target_kind != KIND_MODULE {
                    g.file_deps
                        .entry(file.to_string())
                        .or_default()
                        .insert(target_file);
                }
            }
        }
        g
    }

    pub(crate) fn merge(&mut self, other: SemanticIndex) {
        self.symbols.extend(other.symbols);
        for (k, v) in other.refs {
            self.refs.entry(k).or_default().extend(v);
        }
        for (k, v) in other.file_deps {
            self.file_deps.entry(k).or_default().extend(v);
        }
        self.documents.extend(other.documents);
        self.loose_refs.extend(other.loose_refs);
        self.occurrences += other.occurrences;
    }

    /// Files used only from one directory other than their own.
    pub fn misplacements(&self) -> Vec<Misplacement> {
        misplacements(&self.file_deps)
    }

    /// Strongly connected components of the file graph with more than one file, each sorted,
    /// in sorted order. Iterative Tarjan, so deep graphs cannot overflow the stack.
    pub fn cycles(&self) -> Vec<Vec<String>> {
        cycles(&self.file_deps)
    }
}

/// A file whose users all live in one other directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Misplacement {
    pub file: String,
    pub current_dir: String,
    pub suggested_dir: String,
    pub dependents: usize,
}

fn dir_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(d, _)| d)
}

/// Files used only from one directory other than their own.
pub fn misplacements(file_deps: &BTreeMap<String, BTreeSet<String>>) -> Vec<Misplacement> {
    let mut users: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for (from, tos) in file_deps {
        for to in tos {
            users.entry(to).or_default().insert(from);
        }
    }
    let mut out: Vec<Misplacement> = users
        .into_iter()
        .filter_map(|(file, dependents)| {
            let dirs: BTreeSet<&str> = dependents.iter().map(|d| dir_of(d)).collect();
            let [only] = dirs.iter().copied().collect::<Vec<_>>()[..] else {
                return None;
            };
            (only != dir_of(file)).then(|| Misplacement {
                file: file.to_string(),
                current_dir: dir_of(file).to_string(),
                suggested_dir: only.to_string(),
                dependents: dependents.len(),
            })
        })
        .collect();
    out.sort_by(|a, b| a.file.cmp(&b.file));
    out
}

/// Strongly connected components of the file graph with more than one file, each sorted,
/// in sorted order. Iterative Tarjan, so deep graphs cannot overflow the stack.
pub fn cycles(file_deps: &BTreeMap<String, BTreeSet<String>>) -> Vec<Vec<String>> {
    let mut names: Vec<&str> = Vec::new();
    let mut index_of: BTreeMap<&str, usize> = BTreeMap::new();
    for (from, tos) in file_deps {
        for f in std::iter::once(from).chain(tos) {
            index_of.entry(f.as_str()).or_insert_with(|| {
                names.push(f.as_str());
                names.len() - 1
            });
        }
    }
    let n = names.len();
    let mut adj = vec![Vec::new(); n];
    for (from, tos) in file_deps {
        adj[index_of[from.as_str()]].extend(tos.iter().map(|t| index_of[t.as_str()]));
    }

    const UNSEEN: usize = usize::MAX;
    let (mut index, mut low) = (vec![UNSEEN; n], vec![0; n]);
    let mut on_stack = vec![false; n];
    let (mut stack, mut next, mut out) = (Vec::new(), 0, Vec::new());
    for start in 0..n {
        if index[start] != UNSEEN {
            continue;
        }
        index[start] = next;
        low[start] = next;
        next += 1;
        stack.push(start);
        on_stack[start] = true;
        let mut calls = vec![(start, 0usize)];
        while let Some(&(v, child)) = calls.last() {
            if let Some(&w) = adj[v].get(child) {
                calls.last_mut().expect("non-empty").1 += 1;
                if index[w] == UNSEEN {
                    index[w] = next;
                    low[w] = next;
                    next += 1;
                    stack.push(w);
                    on_stack[w] = true;
                    calls.push((w, 0));
                } else if on_stack[w] {
                    low[v] = low[v].min(index[w]);
                }
                continue;
            }
            if low[v] == index[v] {
                let mut component = Vec::new();
                loop {
                    let w = stack.pop().expect("v is on the stack");
                    on_stack[w] = false;
                    component.push(names[w].to_string());
                    if w == v {
                        break;
                    }
                }
                if component.len() > 1 {
                    component.sort();
                    out.push(component);
                }
            }
            calls.pop();
            if let Some(&(parent, _)) = calls.last() {
                low[parent] = low[parent].min(low[v]);
            }
        }
    }
    out.sort();
    out
}

#[cfg(test)]
mod descriptor_tests {
    use super::descriptor_name;

    #[test]
    fn names_come_from_the_last_descriptor() {
        let p = "scip-python python pkg 0abc";
        assert_eq!(
            descriptor_name(&format!("{p} `pkg._impl`/helper().")),
            "helper"
        );
        assert_eq!(descriptor_name(&format!("{p} `pkg._impl`/Thing#")), "Thing");
        assert_eq!(
            descriptor_name(&format!("{p} `pkg._impl`/Thing#run().")),
            "run"
        );
        assert_eq!(descriptor_name(&format!("{p} `pkg._impl`/LIMIT.")), "LIMIT");
        assert_eq!(
            descriptor_name(&format!("{p} `pkg._impl`/__init__:")),
            "__init__"
        );
        assert_eq!(descriptor_name("rust-analyzer cargo c 1.0 m/f(+1)."), "f");
        assert_eq!(
            descriptor_name("npm p 1.0 src/`a.ts`/`weird name`()."),
            "weird name"
        );
    }
}
