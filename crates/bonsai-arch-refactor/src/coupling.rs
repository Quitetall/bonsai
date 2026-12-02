//! The dependency oracle behind `place` and `tidy`: one function ranks the directories a file
//! could live in, so the two commands cannot disagree. Edges come from the model's
//! dependency graph (SCIP, Python imports) and, for Rust, from `use` paths read out of syntax.

use crate::plan::parent;
use bonsai_arch_lang::FileRole;
use bonsai_arch_model::RepoModel;
use std::collections::{BTreeMap, BTreeSet};
use tree_sitter::{Node, Parser};

/// File → files it depends on.
pub type Edges = BTreeMap<String, BTreeSet<String>>;

/// Every dependency edge the model can see.
pub fn edges(model: &RepoModel) -> (Edges, Vec<&'static str>) {
    let mut sources = Vec::new();
    let mut graph = Edges::new();
    if let Some(g) = model.dependency_graph() {
        sources.extend(g.sources.iter().copied());
        graph = g.edges;
    }
    if !sources.contains(&"scip") && model.files.iter().any(|f| f.ends_with(".rs")) {
        sources.push("rust-syntax");
        for (from, tos) in rust_edges(model) {
            graph.entry(from).or_default().extend(tos);
        }
    }
    (graph, sources)
}

/// `a::{b::c, d::{e, f}}` as `a::b::c`, `a::d::e`, `a::d::f`.
fn expand(s: &str) -> Vec<String> {
    let Some(open) = s.find('{') else {
        let path = s.split(" as ").next().unwrap_or(s).trim();
        return vec![path
            .trim_end_matches("::*")
            .trim_end_matches("::self")
            .to_string()];
    };
    let prefix = &s[..open];
    let mut depth = 0;
    let mut close = s.len();
    let mut parts = Vec::new();
    let mut from = open + 1;
    for (i, c) in s.char_indices().skip(open) {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    close = i;
                    parts.push(&s[from..i]);
                    break;
                }
            }
            ',' if depth == 1 => {
                parts.push(&s[from..i]);
                from = i + 1;
            }
            _ => {}
        }
    }
    let _ = close;
    parts
        .into_iter()
        .filter(|p| !p.trim().is_empty())
        .flat_map(|p| expand(p.trim()))
        .map(|e| {
            if e.is_empty() {
                prefix.trim_end_matches("::").to_string()
            } else {
                format!("{prefix}{e}")
            }
        })
        .collect()
}

fn collect_paths(node: Node<'_>, text: &str, out: &mut Vec<String>) {
    match node.kind() {
        "use_declaration" => {
            if let Some(arg) = node.child_by_field_name("argument") {
                let flat = text[arg.start_byte()..arg.end_byte()]
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                let flat = flat
                    .replace(" ::", "::")
                    .replace(":: ", "::")
                    .replace("{ ", "{")
                    .replace(" }", "}");
                out.extend(expand(&flat));
            }
        }
        "scoped_identifier" | "scoped_type_identifier" => {
            let t: String = text[node.start_byte()..node.end_byte()]
                .split_whitespace()
                .collect();
            if !t.contains('<') {
                out.push(t);
            }
        }
        "attribute_item" | "inner_attribute_item" | "token_tree" => {}
        _ => {
            let mut cursor = node.walk();
            let children: Vec<Node<'_>> = node.children(&mut cursor).collect();
            for c in children {
                collect_paths(c, text, out);
            }
        }
    }
}

/// File-to-file edges from `use` and scoped paths, resolved through each crate's module tree.
pub fn rust_edges(model: &RepoModel) -> Edges {
    let rust = model.rust();
    let mut graph = Edges::new();
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_rust::LANGUAGE.into())
        .expect("tree-sitter-rust matches the tree-sitter version");
    for tree in rust.crates.values() {
        let by_path: BTreeMap<&[String], &str> = tree
            .modules
            .iter()
            .map(|m| (m.path.as_slice(), m.file.as_str()))
            .collect();
        for m in tree.modules.iter().filter(|m| !m.inline) {
            let Some(file) = rust.files.get(&m.file) else {
                continue;
            };
            let Some(parsed) = parser.parse(&*file.text, None) else {
                continue;
            };
            let mut paths = Vec::new();
            collect_paths(parsed.root_node(), &file.text, &mut paths);
            for p in paths {
                if let Some(target) = resolve(&p, &m.path, &by_path) {
                    if target != m.file {
                        graph
                            .entry(m.file.clone())
                            .or_default()
                            .insert(target.to_string());
                    }
                }
            }
        }
    }
    graph
}

fn resolve<'a>(
    path: &str,
    module: &[String],
    by_path: &BTreeMap<&[String], &'a str>,
) -> Option<&'a str> {
    let segs: Vec<&str> = path.split("::").filter(|s| !s.is_empty()).collect();
    let first = *segs.first()?;
    let (mut base, rest): (Vec<String>, &[&str]) = match first {
        "crate" => (Vec::new(), &segs[1..]),
        "self" => (module.to_vec(), &segs[1..]),
        "super" => {
            let k = segs.iter().take_while(|s| **s == "super").count();
            if k > module.len() {
                return None;
            }
            (module[..module.len() - k].to_vec(), &segs[k..])
        }
        _ => (module.to_vec(), &segs[..]),
    };
    let start = base.len();
    for n in (0..=rest.len()).rev() {
        base.truncate(start);
        base.extend(rest[..n].iter().map(|s| s.to_string()));
        if let Some(file) = by_path.get(base.as_slice()) {
            return Some(file);
        }
    }
    None
}

/// Where a file belongs, by coupling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Advice {
    /// The file.
    pub file: String,
    /// The directory it is in.
    pub current_dir: String,
    /// Neighbours in that directory.
    pub current_score: usize,
    /// Candidate directories with their neighbour counts, best first.
    pub ranking: Vec<(String, usize)>,
    /// The directory to move it to, when one beats the current by a clear margin.
    pub proposal: Option<String>,
    /// Why the graph could say nothing (no edges at all), when so.
    pub unmeasured: Option<String>,
}

/// Neighbours of `file` (either direction) that are production files of the same package,
/// per directory.
fn neighbours(model: &RepoModel, edges: &Edges, file: &str) -> BTreeMap<String, usize> {
    let package_of = |f: &str| -> Option<String> {
        if f.ends_with(".rs") {
            let rf = model.rust().files.get(f)?;
            if rf.role != FileRole::Source {
                return None;
            }
            Some(model.rust().packages[rf.package?].manifest.clone())
        } else {
            let pf = model.python().files.get(f)?;
            if pf.role != FileRole::Source {
                return None;
            }
            Some(model.python().projects[pf.project?].manifest.clone())
        }
    };
    let Some(mine) = package_of(file) else {
        return BTreeMap::new();
    };
    let mut near: BTreeSet<&str> = edges
        .get(file)
        .map(|s| s.iter().map(String::as_str).collect())
        .unwrap_or_default();
    near.extend(
        edges
            .iter()
            .filter(|(_, tos)| tos.contains(file))
            .map(|(f, _)| f.as_str()),
    );
    let mut per_dir: BTreeMap<String, usize> = BTreeMap::new();
    let skeleton = |f: &str| {
        matches!(
            f.rsplit('/').next(),
            Some("lib.rs" | "main.rs" | "mod.rs" | "build.rs" | "__init__.py")
        )
    };
    for n in near.into_iter().filter(|n| *n != file && !skeleton(n)) {
        if package_of(n).as_deref() == Some(mine.as_str()) {
            *per_dir.entry(parent(n).to_string()).or_default() += 1;
        }
    }
    per_dir
}

/// The coupling verdict for one file. `None` when the file is not a movable source file.
pub fn advise(model: &RepoModel, edges: &Edges, file: &str) -> Option<Advice> {
    let per_dir = neighbours(model, edges, file);
    let current_dir = parent(file).to_string();
    let current_score = per_dir.get(&current_dir).copied().unwrap_or(0);
    let mut ranking: Vec<(String, usize)> = per_dir.into_iter().collect();
    ranking.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let proposal = ranking
        .first()
        .filter(|(dir, score)| *dir != current_dir && *score >= 2 && *score > current_score * 2)
        .map(|(dir, _)| dir.clone());
    let unmeasured = (edges.get(file).is_none_or(BTreeSet::is_empty)
        && !edges.values().any(|t| t.contains(file)))
    .then(|| "no dependency edge touches this file".to_string());
    Some(Advice {
        file: file.to_string(),
        current_dir,
        current_score,
        ranking,
        proposal,
        unmeasured,
    })
}
