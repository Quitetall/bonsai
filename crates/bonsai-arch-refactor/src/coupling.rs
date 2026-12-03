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
    let Some(mine) = package_of(model, file) else {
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
    per_dir(model, &mine, file, near)
}

/// The manifest of the package a production source file belongs to.
fn package_of(model: &RepoModel, f: &str) -> Option<String> {
    if f.ends_with(".rs") {
        let rf = model.rust().files.get(f)?;
        if rf.role != FileRole::Source {
            return None;
        }
        Some(model.rust().packages[rf.package?].manifest.clone())
    } else if crate::plan_ts::is_script(f) {
        let tf = model.typescript().files.get(f)?;
        if tf.role != FileRole::Source {
            return None;
        }
        Some(model.typescript().packages[tf.package?].manifest.clone())
    } else {
        let pf = model.python().files.get(f)?;
        if pf.role != FileRole::Source {
            return None;
        }
        Some(model.python().projects[pf.project?].manifest.clone())
    }
}

/// Counts, per directory, the files of `near` that are production files of package `mine`.
fn per_dir<'a>(
    model: &RepoModel,
    mine: &str,
    file: &str,
    near: impl IntoIterator<Item = &'a str>,
) -> BTreeMap<String, usize> {
    let skeleton = |f: &str| {
        matches!(
            f.rsplit('/').next(),
            Some("lib.rs" | "main.rs" | "mod.rs" | "build.rs" | "__init__.py")
        ) || (crate::plan::stem(f) == "index" && crate::plan_ts::is_script(f))
    };
    let mut per_dir: BTreeMap<String, usize> = BTreeMap::new();
    for n in near.into_iter().filter(|n| *n != file && !skeleton(n)) {
        if package_of(model, n).as_deref() == Some(mine) {
            *per_dir.entry(parent(n).to_string()).or_default() += 1;
        }
    }
    per_dir
}

/// The coupling verdict for one file. `None` when the file is not a movable source file.
pub fn advise(model: &RepoModel, edges: &Edges, file: &str) -> Option<Advice> {
    let per_dir = neighbours(model, edges, file);
    let unmeasured = (edges.get(file).is_none_or(BTreeSet::is_empty)
        && !edges.values().any(|t| t.contains(file)))
    .then(|| "no dependency edge touches this file".to_string());
    Some(verdict(file, per_dir, unmeasured))
}

/// Where a file that does not exist yet belongs, judged by what `text`, its intended contents,
/// uses: the directories of its package holding the files it would import. `None` when `file`
/// is not a Rust, Python, TypeScript or JavaScript path inside a package.
pub fn advise_draft(model: &RepoModel, file: &str, text: &str) -> Option<Advice> {
    let (mine, uses) = if file.ends_with(".rs") {
        rust_draft_uses(model, file, text)?
    } else if file.ends_with(".py") {
        python_draft_uses(model, file, text)?
    } else if crate::plan_ts::is_script(file) {
        typescript_draft_uses(model, file, text)?
    } else {
        return None;
    };
    let unmeasured = uses
        .is_empty()
        .then(|| "the draft uses no other file".to_string());
    let per_dir = per_dir(model, &mine, file, uses.iter().map(String::as_str));
    Some(verdict(file, per_dir, unmeasured))
}

/// The package of a new `.rs` file and the files its `use` paths reach, resolved as if it were
/// a module of its directory's module.
fn rust_draft_uses(
    model: &RepoModel,
    file: &str,
    text: &str,
) -> Option<(String, BTreeSet<String>)> {
    let rust = model.rust();
    let (index, package) = rust
        .packages
        .iter()
        .enumerate()
        .filter(|(_, p)| p.contains(file))
        .max_by_key(|(_, p)| p.root.len())?;
    let dir = parent(file);
    let stem = file.rsplit('/').next()?.strip_suffix(".rs")?;
    // The library's module tree first: a new source file most often joins the library.
    let mut trees: Vec<(&String, &bonsai_arch_lang::rust::modules::ModuleTree)> = rust
        .crates
        .iter()
        .filter(|((i, _), _)| *i == index)
        .map(|((_, root), tree)| (root, tree))
        .collect();
    let lib = package.lib().map(|t| t.root_file.as_str());
    trees.sort_by_key(|(root, _)| Some(root.as_str()) != lib);
    let (tree, mut module) = trees.into_iter().find_map(|(root, tree)| {
        let parent_module = tree.modules.iter().filter(|m| !m.inline).find_map(|m| {
            let name = m.file.rsplit('/').next().unwrap_or(&m.file);
            if m.file == format!("{dir}/mod.rs")
                || m.file == format!("{dir}.rs")
                || (m.file == *root && parent(&m.file) == dir)
            {
                Some(m.path.clone())
            } else if parent(&m.file) == dir && !matches!(name, "mod.rs" | "lib.rs" | "main.rs") {
                Some(m.path[..m.path.len().saturating_sub(1)].to_vec())
            } else {
                None
            }
        })?;
        Some((tree, parent_module))
    })?;
    module.push(stem.to_string());
    let by_path: BTreeMap<&[String], &str> = tree
        .modules
        .iter()
        .map(|m| (m.path.as_slice(), m.file.as_str()))
        .collect();
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_rust::LANGUAGE.into())
        .expect("tree-sitter-rust matches the tree-sitter version");
    let parsed = parser.parse(text, None)?;
    let mut paths = Vec::new();
    collect_paths(parsed.root_node(), text, &mut paths);
    let uses = paths
        .iter()
        .filter_map(|p| resolve(p, &module, &by_path))
        .filter(|t| *t != file)
        .map(str::to_string)
        .collect();
    Some((package.manifest.clone(), uses))
}

/// The project of a new `.py` file and the files its imports resolve to, resolved with the
/// draft added to the repository.
fn python_draft_uses(
    model: &RepoModel,
    file: &str,
    text: &str,
) -> Option<(String, BTreeSet<String>)> {
    let python = model.python();
    let project = python
        .projects
        .iter()
        .filter(|p| p.contains(file))
        .max_by_key(|p| p.root.len())?;
    let mut files = model.files.clone();
    files.push(file.to_string());
    files.sort();
    let read = |rel: &str| -> Option<String> {
        if rel == file {
            return Some(text.to_string());
        }
        match python.files.get(rel) {
            Some(f) => Some(f.text.to_string()),
            None => std::fs::read_to_string(model.root.join(rel)).ok(),
        }
    };
    let with_draft = bonsai_arch_lang::python::PythonProject::load_with(&files, &read);
    let uses = with_draft
        .imports
        .graph
        .get(file)
        .cloned()
        .unwrap_or_default();
    Some((project.manifest.clone(), uses))
}

/// The package of a new TypeScript/JavaScript file and the files its imports resolve to,
/// resolved with the draft added to the repository.
fn typescript_draft_uses(
    model: &RepoModel,
    file: &str,
    text: &str,
) -> Option<(String, BTreeSet<String>)> {
    let ts = model.typescript();
    let (_, package) = bonsai_arch_lang::typescript::packages::owner(&ts.packages, file)?;
    let mut files = model.files.clone();
    files.push(file.to_string());
    files.sort();
    let read = |rel: &str| -> Option<String> {
        if rel == file {
            return Some(text.to_string());
        }
        match ts.files.get(rel) {
            Some(f) => Some(f.text.to_string()),
            None => std::fs::read_to_string(model.root.join(rel)).ok(),
        }
    };
    let with_draft = bonsai_arch_lang::typescript::TypeScriptProject::load_with(&files, &read);
    let uses = with_draft
        .imports
        .graph
        .get(file)
        .cloned()
        .unwrap_or_default();
    Some((package.manifest.clone(), uses))
}

fn verdict(file: &str, per_dir: BTreeMap<String, usize>, unmeasured: Option<String>) -> Advice {
    let current_dir = parent(file).to_string();
    let current_score = per_dir.get(&current_dir).copied().unwrap_or(0);
    let mut ranking: Vec<(String, usize)> = per_dir.into_iter().collect();
    ranking.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let proposal = ranking
        .first()
        .filter(|(dir, score)| *dir != current_dir && *score >= 2 && *score > current_score * 2)
        .map(|(dir, _)| dir.clone());
    Advice {
        file: file.to_string(),
        current_dir,
        current_score,
        ranking,
        proposal,
        unmeasured,
    }
}
