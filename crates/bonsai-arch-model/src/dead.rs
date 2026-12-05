//! Dead code: items that no root reaches, judged over SCIP references.
//!
//! An item is dead when it is a candidate (a function, method or type of non-test code in an
//! indexed file) and no chain of references leads to it from a root:
//!
//! - binaries' `main`, and every item of test, bench, example and build files;
//! - the public API of library packages: `pub` items reachable from the crate root, or named
//!   by a `pub use`. A package marked `publish = false` has no users outside the repository,
//!   so its public API is a root only while some Rust package is unindexed; once every one
//!   is indexed, an internal `pub` item must be reached like any other;
//! - trait declarations and everything implementing a trait;
//! - `extern` items, `#[no_mangle]`, and items with an attribute that registers them
//!   (`#[tokio::main]`, `#[pyfunction]`, …);
//! - items named by a string in an attribute (`#[serde(default = "f")]`);
//! - for Python and TypeScript, every public or exported name, and decorated definitions. A
//!   Python module whose dotted path has a private segment (`pkg/_impl.py`, `pkg/_x/y.py`)
//!   is not public API: its public names are roots only when some module imports them by
//!   name (`from ._impl import Api`) or with `*`; otherwise they must be reached. Likewise, in
//!   an npm package that declares entry points, only the files those entry points reach
//!   through `export … from` are public API; exports of the other files must be reached. A
//!   package with no resolved entry point, or with a wildcard subpath, keeps every export.
//!
//! Fields and variants are not candidates: they live and die with their type. SCIP symbols
//! that no syntax item explains are treated as roots, so an unknown construct hides a finding
//! rather than inventing one. A repository with no covered package yields `None`.

use crate::coverage::Coverage;
use crate::RepoModel;
use bonsai_arch_lang::rust::modules::ModuleTree;
use bonsai_arch_lang::{FileRole, Item, ItemKind, Visibility};
use bonsai_arch_scip::Symbol;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// SCIP kinds that are parts of another item, never items of their own.
const PART_KINDS: [i32; 5] = [12, 15, 29, 37, 58];

/// An item nothing reachable uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeadItem {
    /// The item's name.
    pub name: String,
    /// What it is.
    pub kind: ItemKind,
    /// Repository-relative file.
    pub file: String,
    /// 1-based line of the definition.
    pub line: u32,
    /// Public API of a `publish = false` crate: it is dead because no package in the
    /// repository uses it, although it is `pub`.
    pub internal_api: bool,
}

/// What the rules need to know about one file.
struct FileView<'a> {
    path: String,
    role: FileRole,
    /// The library crate's module tree, for a Rust file of a package that has a library.
    tree: Option<&'a ModuleTree>,
    /// The module paths (from the crate root) the file defines.
    bases: Vec<Vec<String>>,
    /// Rust `pub use` names (or `*`) of the file's package.
    exports: Option<Arc<BTreeSet<String>>>,
    /// The file's package is `publish = false`: nothing outside the repository uses its API.
    internal: bool,
    python_or_ts: bool,
    /// The file is not public API of its package: a Python module with a private segment in
    /// its dotted path, or a TypeScript file no entry point reaches through re-exports. Holds
    /// the names other modules import from it by name (`*` for all of them); a TypeScript
    /// import is a reference SCIP already records, so its set is empty.
    off_surface: Option<BTreeSet<String>>,
    items: Vec<Item>,
    /// Spans (start line, end line) of the file's trait `impl` blocks, trait declarations and
    /// `impl` blocks registered by an attribute (`#[pymethods]`, `#[wasm_bindgen]`): their
    /// members are called from outside the code.
    trait_impls: Vec<(u32, u32)>,
}

/// The dead items of the covered packages, or `None` when no package is covered.
pub fn dead_code(model: &RepoModel, coverage: &Coverage) -> Option<Vec<DeadItem>> {
    if coverage.measured() == 0 {
        return None;
    }
    let index = &model.semantic.as_ref()?.index;
    let views = views(model);
    // An unindexed Rust package could be the only user of an internal crate's API.
    let internal_api_judged = coverage.unindexed().all(|p| p.lang != "rust");
    let string_refs: BTreeSet<&str> = views
        .iter()
        .flat_map(|v| &v.items)
        .flat_map(|i| &i.string_refs)
        .map(|s| s.rsplit("::").next().unwrap_or(s))
        .collect();
    let inline_args = inline_format_args(model);
    // Macro and attribute arguments: rust-analyzer often records no reference there.
    let token_idents: BTreeSet<&str> = model
        .rust()
        .files
        .values()
        .flat_map(|f| f.parsed.token_idents.iter().map(String::as_str))
        .collect();
    let string_refs: BTreeSet<&str> = string_refs
        .into_iter()
        .chain(inline_args.iter().map(String::as_str))
        .chain(token_idents)
        .collect();
    // Python attribute and import names, which scip-python leaves unresolved when the receiver
    // has no known type; they count only for Python items.
    let py_uses: BTreeSet<&str> = model
        .python()
        .files
        .values()
        .flat_map(|f| f.parsed.used_names.iter().map(String::as_str))
        .collect();
    let mut by_file: BTreeMap<&str, Vec<(&String, &Symbol)>> = BTreeMap::new();
    for (id, symbol) in &index.symbols {
        by_file.entry(&symbol.file).or_default().push((id, symbol));
    }
    let mut loose_by_file: BTreeMap<&str, Vec<&bonsai_arch_scip::LooseRef>> = BTreeMap::new();
    for r in &index.loose_refs {
        loose_by_file.entry(r.file.as_str()).or_default().push(r);
    }
    let mut roots: BTreeSet<&String> = BTreeSet::new();
    let mut candidates: Vec<(&String, DeadItem)> = Vec::new();
    let mut contains: BTreeMap<&String, Vec<&String>> = BTreeMap::new();
    for view in &views {
        if !index.documents.contains(&view.path) || view.role == FileRole::Unwired {
            continue;
        }
        let symbols = by_file
            .get(view.path.as_str())
            .map_or(&[][..], Vec::as_slice);
        let mut taken: BTreeSet<&String> = BTreeSet::new();
        let mut ranges: Vec<(u32, u32, &String, ItemKind)> = Vec::new();
        for item in &view.items {
            if matches!(
                item.kind,
                ItemKind::Use | ItemKind::Module | ItemKind::Impl | ItemKind::Macro
            ) {
                continue;
            }
            let end = item.body.map_or(item.span.end_line, |b| b.start_line);
            let found = symbols.iter().find(|(id, s)| {
                !taken.contains(id)
                    && !PART_KINDS.contains(&s.kind)
                    && s.display_name == item.name
                    && (item.span.start_line..=end).contains(&s.line)
            });
            let Some(&(id, symbol)) = found else { continue };
            taken.insert(id);
            ranges.push((item.span.start_line, item.span.end_line, id, item.kind));
            if is_root(
                view,
                item,
                symbol,
                &string_refs,
                &py_uses,
                internal_api_judged,
            ) {
                roots.insert(id);
            } else if is_candidate(item) {
                candidates.push((
                    id,
                    DeadItem {
                        name: item.name.clone(),
                        kind: item.kind,
                        file: view.path.clone(),
                        line: symbol.line,
                        internal_api: view.internal
                            && item.visibility == Visibility::Public
                            && public_api(view, item),
                    },
                ));
            }
        }
        // Python and TypeScript references outside every enclosing range: module-level code
        // (run at import), or an indexer with no enclosing ranges. The innermost syntax item
        // around the line uses the target; with none around it, the module does, so it lives.
        // Rust is left as is: there such references are `use` paths, which are not uses.
        if view.python_or_ts {
            for r in loose_by_file.get(view.path.as_str()).into_iter().flatten() {
                // Only a function body waits to be called; a module-level assignment or a
                // class body runs at import, so a reference there is a use.
                let parent = ranges
                    .iter()
                    .filter(|(s, e, _, _)| (*s..=*e).contains(&r.line))
                    .min_by_key(|(s, e, _, _)| e - s)
                    .filter(|(_, _, _, k)| matches!(k, ItemKind::Function | ItemKind::Method));
                match parent {
                    Some((_, _, parent, _)) if **parent != r.target => {
                        contains.entry(parent).or_default().push(&r.target)
                    }
                    Some(_) => {}
                    None => {
                        roots.insert(&r.target);
                    }
                }
            }
        }
        for (id, symbol) in symbols {
            if taken.contains(id) || symbol.kind == 29 {
                continue;
            }
            let parent = ranges
                .iter()
                .filter(|(s, e, _, _)| (*s..=*e).contains(&symbol.line))
                .min_by_key(|(s, e, _, _)| e - s);
            match parent {
                Some((_, _, parent, _)) => contains.entry(parent).or_default().push(id),
                None => {
                    roots.insert(id);
                }
            }
        }
    }
    let seen = reach(&roots, index, &contains);
    let mut dead: Vec<DeadItem> = candidates
        .into_iter()
        .filter(|(id, _)| !seen.contains(*id))
        .map(|(_, item)| item)
        .collect();
    dead.sort_by(|a, b| (&a.file, a.line).cmp(&(&b.file, b.line)));
    Some(dead)
}

/// Identifiers written as inline format arguments (`{NAME}`, `{NAME:?}`). rust-analyzer's SCIP
/// output carries no reference for them, so a constant used only there would look unused.
fn inline_format_args(model: &RepoModel) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for f in model.rust().files.values() {
        let mut rest: &str = &f.text;
        while let Some(open) = rest.find('{') {
            rest = &rest[open + 1..];
            let word: &str = rest
                .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                .next()
                .unwrap_or("");
            let after = &rest[word.len()..];
            if !word.is_empty()
                && !word.starts_with(|c: char| c.is_ascii_digit())
                && (after.starts_with('}') || after.starts_with(':'))
            {
                names.insert(word.to_string());
            }
        }
    }
    names
}

fn reach<'a>(
    roots: &BTreeSet<&'a String>,
    index: &'a bonsai_arch_scip::SemanticIndex,
    contains: &BTreeMap<&'a String, Vec<&'a String>>,
) -> BTreeSet<&'a String> {
    let mut seen: BTreeSet<&String> = BTreeSet::new();
    let mut stack: Vec<&String> = roots.iter().copied().collect();
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        stack.extend(index.refs.get(id).into_iter().flatten());
        stack.extend(contains.get(id).into_iter().flatten().copied());
    }
    seen
}

fn is_candidate(item: &Item) -> bool {
    matches!(
        item.kind,
        ItemKind::Function
            | ItemKind::Method
            | ItemKind::Struct
            | ItemKind::Enum
            | ItemKind::Union
            | ItemKind::Const
            | ItemKind::Static
            | ItemKind::TypeAlias
            | ItemKind::Class
    )
}

fn is_root(
    view: &FileView<'_>,
    item: &Item,
    symbol: &Symbol,
    string_refs: &BTreeSet<&str>,
    py_uses: &BTreeSet<&str>,
    internal_api_judged: bool,
) -> bool {
    let in_trait_impl = view
        .trait_impls
        .iter()
        .any(|&(s, e)| s <= item.span.start_line && item.span.end_line <= e);
    if in_trait_impl
        || item.attrs.iter().any(|a| records_dead_code(a))
        || item.in_test
        || view.role != FileRole::Source
        || symbol.is_implementation
        || item.trait_name.is_some()
        || matches!(item.kind, ItemKind::Trait | ItemKind::TraitMethod)
        || string_refs.contains(item.name.as_str())
        || serde_with_function(view, item, string_refs)
    {
        return true;
    }
    if view.path.ends_with(".py") && py_uses.contains(item.name.as_str()) {
        return true;
    }
    if view.python_or_ts {
        // Off the public surface, a module-level name must be imported to count; a public
        // method stays a root, since its class may be reached any way at all.
        let public = item.visibility == Visibility::Public
            && (item.kind == ItemKind::Method
                || view.off_surface.as_ref().is_none_or(|imported| {
                    imported.contains("*") || imported.contains(item.name.as_str())
                }));
        return public
            || !item.attrs.is_empty()
            || (item.name.starts_with("__") && item.name.ends_with("__"));
    }
    if item.kind == ItemKind::Function && item.body.is_none() {
        return true; // a declaration inside an `extern` block
    }
    if item.name == "main" && item.inline_modules.is_empty() {
        return true;
    }
    if item.attrs.iter().any(|a| registers(a)) {
        return true;
    }
    item.visibility == Visibility::Public
        && public_api(view, item)
        && !(view.internal && internal_api_judged)
}

/// `serialize` or `deserialize` in a module named by `#[serde(with = "…")]`.
fn serde_with_function(view: &FileView<'_>, item: &Item, string_refs: &BTreeSet<&str>) -> bool {
    if item.kind != ItemKind::Function || !matches!(item.name.as_str(), "serialize" | "deserialize")
    {
        return false;
    }
    match item.inline_modules.last() {
        Some(m) => string_refs.contains(m.as_str()),
        None => view
            .bases
            .iter()
            .filter_map(|b| b.last())
            .any(|m| string_refs.contains(m.as_str())),
    }
}

/// Attributes that change nothing about whether the item is used.
const INERT_ATTRS: [&str; 17] = [
    "derive",
    "cfg",
    "cfg_attr",
    "allow",
    "warn",
    "deny",
    "forbid",
    "expect",
    "doc",
    "inline",
    "must_use",
    "deprecated",
    "repr",
    "serde",
    "non_exhaustive",
    "track_caller",
    "cold",
];

/// `#[allow(dead_code)]` or `#[expect(dead_code)]`: the author recorded that the item is kept.
fn records_dead_code(attr: &str) -> bool {
    (attr.starts_with("#[allow(") || attr.starts_with("#[expect(")) && attr.contains("dead_code")
}

/// An attribute that registers the item with something outside the code (`no_mangle`,
/// `export_name`, a proc-macro attribute).
fn registers(attr: &str) -> bool {
    let path = attr
        .trim_start_matches("#[")
        .split(['(', '=', ']', ' '])
        .next()
        .unwrap_or("");
    !INERT_ATTRS.contains(&path) && !path.starts_with("clippy::") && !path.starts_with("rustfmt::")
}

/// Whether a `pub` item of a library is reachable from outside: its module chain is public,
/// a `pub use` names it, or it belongs to an inherent `impl` of a type that is itself public
/// API (a type re-exported from a private module carries its methods and constants along).
fn public_api(view: &FileView<'_>, item: &Item) -> bool {
    if view.tree.is_none() {
        return false;
    }
    if let Some(ty) = impl_self_type(view, item) {
        if let Some(def) = view.items.iter().find(|i| {
            i.name == ty
                && matches!(
                    i.kind,
                    ItemKind::Struct | ItemKind::Enum | ItemKind::Union | ItemKind::TypeAlias
                )
        }) {
            return def.visibility == Visibility::Public && path_public(view, def);
        }
        return exported(view, ty);
    }
    path_public(view, item)
}

/// The type named by the inherent `impl` block around `item`, generics and path stripped.
fn impl_self_type<'v>(view: &'v FileView<'_>, item: &Item) -> Option<&'v str> {
    let block = view.items.iter().find(|i| {
        i.kind == ItemKind::Impl
            && i.trait_name.is_none()
            && i.inline_modules == item.inline_modules
            && i.span.start_line < item.span.start_line
            && item.span.end_line <= i.span.end_line
    })?;
    let ty = block.name.split('<').next().unwrap_or(&block.name).trim();
    Some(ty.rsplit("::").next().unwrap_or(ty))
}

fn exported(view: &FileView<'_>, name: &str) -> bool {
    view.exports
        .as_ref()
        .is_some_and(|names| names.contains("*") || names.contains(name))
}

/// The item's module chain is public, or a `pub use` names it.
fn path_public(view: &FileView<'_>, item: &Item) -> bool {
    let Some(tree) = view.tree else { return false };
    exported(view, &item.name)
        || view.bases.iter().any(|base| {
            let mut path = base.clone();
            path.extend(item.inline_modules.iter().cloned());
            (1..=path.len()).all(|n| {
                tree.modules
                    .iter()
                    .find(|m| m.path == path[..n])
                    .is_some_and(|m| m.visibility == Visibility::Public)
            })
        })
}

fn views(model: &RepoModel) -> Vec<FileView<'_>> {
    let rust = model.rust();
    let mut exports: BTreeMap<usize, Arc<BTreeSet<String>>> = BTreeMap::new();
    for (i, package) in rust.packages.iter().enumerate() {
        if package.lib().is_none() {
            continue;
        }
        let mut names = BTreeSet::new();
        for f in rust.files.values().filter(|f| f.package == Some(i)) {
            for u in f
                .items()
                .filter(|u| u.kind == ItemKind::Use && u.visibility == Visibility::Public)
            {
                names.extend(
                    u.name
                        .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '*'))
                        .filter(|w| !w.is_empty())
                        .map(String::from),
                );
            }
        }
        exports.insert(i, Arc::new(names));
    }
    let mut out = Vec::new();
    for f in rust.files.values() {
        let tree = f.package.and_then(|i| {
            let lib = rust.packages[i].lib()?;
            rust.crates.get(&(i, lib.root_file.clone()))
        });
        let items: Vec<Item> = f.items().collect();
        out.push(FileView {
            path: f.path.clone(),
            role: f.role,
            tree,
            bases: tree
                .map(|t| {
                    t.modules
                        .iter()
                        .filter(|m| m.file == f.path && !m.inline)
                        .map(|m| m.path.clone())
                        .collect()
                })
                .unwrap_or_default(),
            exports: f.package.and_then(|i| exports.get(&i).cloned()),
            internal: f.package.is_some_and(|i| rust.packages[i].unpublished),
            python_or_ts: false,
            off_surface: None,
            trait_impls: items
                .iter()
                .filter(|i| {
                    i.kind == ItemKind::Trait
                        || (i.kind == ItemKind::Impl
                            && (i.trait_name.is_some() || i.attrs.iter().any(|a| registers(a))))
                })
                .map(|i| (i.span.start_line, i.span.end_line))
                .collect(),
            items,
        });
    }
    let python = model.python();
    let mut imported: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    for edge in &python.imports.edges {
        let name = match &edge.name {
            Some(name) => name.clone(),
            None if star_import_at(python, &edge.from, edge.line) => "*".to_string(),
            None => continue,
        };
        let target = edge.origin.as_deref().unwrap_or(&edge.to);
        imported.entry(target).or_default().insert(name.clone());
        imported.entry(&edge.to).or_default().insert(name);
    }
    for f in python.files.values() {
        let private = f
            .module
            .parts
            .iter()
            .any(|p| p.starts_with('_') && !(p.starts_with("__") && p.ends_with("__")));
        out.push(FileView {
            path: f.path.clone(),
            role: f.role,
            tree: None,
            bases: Vec::new(),
            exports: None,
            internal: false,
            python_or_ts: true,
            off_surface: private
                .then(|| imported.get(f.path.as_str()).cloned().unwrap_or_default()),
            items: f.items().collect(),
            trait_impls: Vec::new(),
        });
    }
    let ts = model.typescript();
    let surface = ts_surface(ts);
    for f in ts.files.values() {
        let narrowed = f.package.is_some_and(|i| surface.contains_key(&i));
        let on_surface = f
            .package
            .and_then(|i| surface.get(&i))
            .is_some_and(|files| files.contains(f.path.as_str()));
        out.push(FileView {
            path: f.path.clone(),
            role: f.role,
            tree: None,
            bases: Vec::new(),
            exports: None,
            internal: false,
            python_or_ts: true,
            off_surface: (narrowed && !on_surface).then(BTreeSet::new),
            items: f.items().collect(),
            trait_impls: Vec::new(),
        });
    }
    out
}

/// For each npm package whose public API is known, the files it consists of: the files its
/// entry points resolve to, and every file those re-export from (`export … from`), followed
/// transitively. A package that declares no entry point, resolves none, or has a wildcard
/// subpath is left out.
fn ts_surface(
    ts: &bonsai_arch_lang::typescript::TypeScriptProject,
) -> BTreeMap<usize, BTreeSet<&str>> {
    use bonsai_arch_lang::typescript::imports::ImportForm;
    let mut reexports: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for e in &ts.imports.edges {
        if e.form == ImportForm::ReExport {
            reexports
                .entry(e.from.as_str())
                .or_default()
                .push(e.to.as_str());
        }
    }
    let mut out = BTreeMap::new();
    for (i, package) in ts.packages.iter().enumerate() {
        // The `src/index.*` fallback fills `entry_files` for a package that declares nothing;
        // a guess is not a declared API, so only declared entry points narrow.
        if package.entries.is_empty()
            || package.entry_files.is_empty()
            || package
                .entries
                .iter()
                .any(|e| e.subpath.contains('*') || e.target.contains('*'))
        {
            continue;
        }
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        let mut stack: Vec<&str> = package.entry_files.iter().map(String::as_str).collect();
        while let Some(file) = stack.pop() {
            if seen.insert(file) {
                stack.extend(reexports.get(file).into_iter().flatten().copied());
            }
        }
        out.insert(i, seen);
    }
    out
}

/// `file` has a `from … import *` statement on `line`.
fn star_import_at(python: &bonsai_arch_lang::python::PythonProject, file: &str, line: u32) -> bool {
    python.files.get(file).is_some_and(|f| {
        f.parsed.imports.iter().any(|i| {
            i.line == line
                && matches!(
                    i.kind,
                    bonsai_arch_lang::python::imports::ImportKind::From { star: true, .. }
                )
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RepoModel, Semantic};

    fn model(files: &[(&str, &str)], symbols: &[(&str, &str, &str, u32)]) -> RepoModel {
        let dir = tempfile::tempdir().unwrap();
        for (path, text) in files {
            let p = dir.path().join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        let mut m = RepoModel::load(dir.path()).unwrap();
        // The views load lazily from disk, and the directory goes when this returns.
        let _ = (m.rust(), m.python(), m.typescript());
        let mut index = bonsai_arch_scip::SemanticIndex::default();
        for (id, name, file, line) in symbols {
            index.documents.insert(file.to_string());
            index.symbols.insert(
                id.to_string(),
                Symbol {
                    display_name: name.to_string(),
                    kind: 17,
                    file: file.to_string(),
                    line: *line,
                    is_implementation: false,
                },
            );
        }
        m.semantic = Some(Semantic {
            indexes: Vec::new(),
            index,
        });
        m
    }

    #[test]
    fn library_api_is_a_root_and_binaries_and_private_modules_are_not() {
        let m = model(
            &[
                ("Cargo.toml", "[package]\nname = \"p\"\n"),
                (
                    "src/lib.rs",
                    "pub mod open;\nmod hidden;\npub use hidden::exported;\n",
                ),
                ("src/open.rs", "pub fn api() {}\nfn unused_private() {}\n"),
                (
                    "src/hidden.rs",
                    "pub fn exported() {}\npub fn shadow() {}\n",
                ),
                ("src/main.rs", "fn main() {}\npub fn orphan() {}\n"),
            ],
            &[
                ("e#api", "api", "src/open.rs", 1),
                ("e#unused", "unused_private", "src/open.rs", 2),
                ("e#exported", "exported", "src/hidden.rs", 1),
                ("e#shadow", "shadow", "src/hidden.rs", 2),
                ("e#main", "main", "src/main.rs", 1),
                ("e#orphan", "orphan", "src/main.rs", 2),
            ],
        );
        let coverage = crate::coverage::coverage(&m);
        assert_eq!((coverage.measured(), coverage.total()), (1, 1));
        let dead = dead_code(&m, &coverage).unwrap();
        let names: Vec<_> = dead.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["shadow", "orphan", "unused_private"]);
    }

    /// An internal library (`publish = false`) used by a binary in the same repository: its
    /// public items are judged by use once every Rust package is indexed.
    fn internal_api(publish: &str, index_app: bool) -> Vec<String> {
        let app_main = ("e#main", "main", "app/src/main.rs", 1);
        let mut symbols = vec![
            ("e#used", "used", "core/src/lib.rs", 1),
            ("e#unused", "unused", "core/src/lib.rs", 2),
        ];
        if index_app {
            symbols.push(app_main);
        }
        let mut m = model(
            &[
                (
                    "core/Cargo.toml",
                    &format!("[package]\nname = \"core\"\n{publish}"),
                ),
                ("core/src/lib.rs", "pub fn used() {}\npub fn unused() {}\n"),
                (
                    "app/Cargo.toml",
                    "[package]\nname = \"app\"\npublish = false\n",
                ),
                ("app/src/main.rs", "fn main() {\n    core::used();\n}\n"),
            ],
            &symbols,
        );
        let index = &mut m.semantic.as_mut().unwrap().index;
        index
            .refs
            .entry("e#main".to_string())
            .or_default()
            .insert("e#used".to_string());
        let coverage = crate::coverage::coverage(&m);
        dead_code(&m, &coverage)
            .unwrap()
            .into_iter()
            .map(|d| d.name)
            .collect()
    }

    #[test]
    fn unused_public_items_of_an_internal_crate_are_dead() {
        assert_eq!(internal_api("publish = false\n", true), ["unused"]);
    }

    #[test]
    fn a_published_crate_keeps_its_whole_api() {
        assert!(internal_api("", true).is_empty());
    }

    #[test]
    fn an_unindexed_package_keeps_internal_api_alive() {
        // `app` is unindexed, so it could be the user of anything in `core`.
        assert!(internal_api("publish = false\n", false).is_empty());
    }

    #[test]
    fn methods_of_a_re_exported_type_are_public_api() {
        let m = model(
            &[
                ("Cargo.toml", "[package]\nname = \"p\"\n"),
                ("src/lib.rs", "mod model;\npub use model::Realm;\n"),
                (
                    "src/model.rs",
                    "pub struct Realm;\n\nimpl Realm {\n    pub const KNOWN: u32 = 1;\n    pub fn is_known(&self) -> bool {\n        true\n    }\n    fn helper(&self) {}\n}\n\npub struct Hidden;\n\nimpl Hidden {\n    pub fn lost(&self) {}\n}\n",
                ),
            ],
            &[
                ("e#realm", "Realm", "src/model.rs", 1),
                ("e#known", "KNOWN", "src/model.rs", 4),
                ("e#is_known", "is_known", "src/model.rs", 5),
                ("e#helper", "helper", "src/model.rs", 8),
                ("e#hidden", "Hidden", "src/model.rs", 11),
                ("e#lost", "lost", "src/model.rs", 14),
            ],
        );
        let coverage = crate::coverage::coverage(&m);
        let dead = dead_code(&m, &coverage).unwrap();
        let names: Vec<_> = dead.iter().map(|d| d.name.as_str()).collect();
        // `Hidden` lives in a private module and nothing re-exports it.
        assert_eq!(names, ["helper", "Hidden", "lost"]);
    }

    fn python_dead(init: &str) -> Vec<String> {
        let m = model(
            &[
                ("pyproject.toml", "[project]\nname = \"pkg\"\n"),
                ("pkg/__init__.py", init),
                (
                    "pkg/_impl.py",
                    "def api():\n    pass\n\ndef stray():\n    pass\n",
                ),
                ("pkg/open.py", "def free():\n    pass\n"),
                ("pkg/_x/deep.py", "def buried():\n    pass\n"),
            ],
            &[
                ("p#api", "api", "pkg/_impl.py", 1),
                ("p#stray", "stray", "pkg/_impl.py", 4),
                ("p#free", "free", "pkg/open.py", 1),
                ("p#buried", "buried", "pkg/_x/deep.py", 1),
                ("p#init", "__init__", "pkg/__init__.py", 1),
            ],
        );
        let coverage = crate::coverage::coverage(&m);
        dead_code(&m, &coverage)
            .unwrap()
            .into_iter()
            .map(|d| d.name)
            .collect()
    }

    #[test]
    fn public_names_of_a_private_python_module_must_be_reached() {
        // `api` is re-exported by name; `free` is in a public module; `stray` and
        // `buried` are public names only a private module can see.
        assert_eq!(python_dead("from ._impl import api\n"), ["stray", "buried"]);
    }

    fn names(m: &RepoModel) -> Vec<String> {
        let coverage = crate::coverage::coverage(m);
        dead_code(m, &coverage)
            .unwrap()
            .into_iter()
            .map(|d| d.name)
            .collect()
    }

    /// PyO3 calls `#[pymethods]` members from Python; no Rust code references them.
    #[test]
    fn members_of_an_attribute_registered_impl_are_roots() {
        let m = model(
            &[
                ("Cargo.toml", "[package]\nname = \"p\"\n"),
                (
                    "src/main.rs",
                    "fn main() {}\nstruct S;\n#[pymethods]\nimpl S {\n    fn exposed(&self) {}\n}\nfn stray() {}\n",
                ),
            ],
            &[
                ("e#main", "main", "src/main.rs", 1),
                ("e#exposed", "exposed", "src/main.rs", 5),
                ("e#stray", "stray", "src/main.rs", 7),
            ],
        );
        assert_eq!(names(&m), ["stray"]);
    }

    #[test]
    fn serde_with_modules_keep_their_serialize_and_deserialize() {
        let m = model(
            &[
                ("Cargo.toml", "[package]\nname = \"p\"\n"),
                (
                    "src/main.rs",
                    "fn main() {}\n#[derive(serde::Deserialize)]\nstruct C {\n    #[serde(with = \"hex\")]\n    id: u32,\n}\nmod hex {\n    pub fn serialize() {}\n    pub fn deserialize() {}\n    pub fn other() {}\n}\n",
                ),
            ],
            &[
                ("e#main", "main", "src/main.rs", 1),
                ("e#ser", "serialize", "src/main.rs", 8),
                ("e#de", "deserialize", "src/main.rs", 9),
                ("e#other", "other", "src/main.rs", 10),
            ],
        );
        assert_eq!(names(&m), ["other"]);
    }

    /// `x._hook()` on an untyped `x`, and an import through `sys.path`: scip-python resolves
    /// neither, so the names count as used.
    #[test]
    fn python_attribute_and_import_names_count_as_uses() {
        let m = model(
            &[
                ("pyproject.toml", "[project]\nname = \"pkg\"\n"),
                ("pkg/__init__.py", ""),
                (
                    "pkg/_impl.py",
                    "class A:\n    def _hook(self):\n        pass\n\n    def _unused(self):\n        pass\n\ndef helper():\n    pass\n",
                ),
                (
                    "pkg/run.py",
                    "from elsewhere import helper\n\ndef run(x):\n    x._hook()\n",
                ),
            ],
            &[
                ("p#hook", "_hook", "pkg/_impl.py", 2),
                ("p#unused", "_unused", "pkg/_impl.py", 5),
                ("p#helper", "helper", "pkg/_impl.py", 8),
                ("p#run", "run", "pkg/run.py", 3),
            ],
        );
        assert_eq!(names(&m), ["_unused"]);
    }

    #[test]
    fn a_star_import_keeps_every_public_name_of_a_private_python_module() {
        assert_eq!(python_dead("from ._impl import *\n"), ["buried"]);
    }

    fn ts_dead(manifest: &str) -> Vec<String> {
        let m = model(
            &[
                ("package.json", manifest),
                ("src/index.ts", "export * from './api';\n"),
                ("src/api.ts", "export function api() {}\n"),
                ("src/internal.ts", "export function hidden() {}\n"),
            ],
            &[
                ("t#api", "api", "src/api.ts", 1),
                ("t#hidden", "hidden", "src/internal.ts", 1),
            ],
        );
        let coverage = crate::coverage::coverage(&m);
        dead_code(&m, &coverage)
            .unwrap()
            .into_iter()
            .map(|d| d.name)
            .collect()
    }

    #[test]
    fn exports_no_entry_point_reaches_must_be_reached() {
        let manifest = r#"{"name":"lib","main":"dist/index.js"}"#;
        assert_eq!(ts_dead(manifest), ["hidden"]);
    }

    #[test]
    fn a_package_without_known_entry_points_keeps_every_export() {
        assert!(ts_dead(r#"{"name":"app"}"#).is_empty());
        let wildcard = r#"{"name":"lib","exports":{".":"./dist/index.js","./*":"./dist/*.js"}}"#;
        assert!(ts_dead(wildcard).is_empty());
    }

    #[test]
    fn python_references_without_enclosing_ranges_are_attributed_by_syntax() {
        let mut m = model(
            &[
                ("pyproject.toml", "[project]\nname = \"pkg\"\n"),
                ("pkg/__init__.py", "from ._impl import api\n"),
                (
                    "pkg/_impl.py",
                    "def api():\n    return _helper()\n\ndef _helper():\n    return 1\n\ndef _at_import():\n    return 2\n\nVALUE = _at_import()\n\ndef _unused():\n    return 3\n",
                ),
            ],
            &[
                ("p#api", "api", "pkg/_impl.py", 1),
                ("p#helper", "_helper", "pkg/_impl.py", 4),
                ("p#at_import", "_at_import", "pkg/_impl.py", 7),
                ("p#value", "VALUE", "pkg/_impl.py", 10),
                ("p#unused", "_unused", "pkg/_impl.py", 12),
            ],
        );
        let index = &mut m.semantic.as_mut().unwrap().index;
        for (file, line, target) in [
            ("pkg/_impl.py", 2, "p#helper"), // inside `api`: used when `api` is
            ("pkg/_impl.py", 10, "p#at_import"), // an assignment: runs at import
            ("pkg/__init__.py", 1, "p#api"),
        ] {
            index.loose_refs.push(bonsai_arch_scip::LooseRef {
                file: file.into(),
                line,
                target: target.into(),
            });
        }
        let coverage = crate::coverage::coverage(&m);
        let names: Vec<String> = dead_code(&m, &coverage)
            .unwrap()
            .into_iter()
            .map(|d| d.name)
            .collect();
        assert_eq!(names, ["VALUE", "_unused"]);
    }

    #[test]
    fn no_covered_package_means_not_measured() {
        let m = model(
            &[
                ("Cargo.toml", "[package]\nname = \"p\"\n"),
                ("src/lib.rs", "fn x() {}\n"),
            ],
            &[],
        );
        let coverage = crate::coverage::coverage(&m);
        assert_eq!(coverage.measured(), 0);
        assert!(dead_code(&m, &coverage).is_none());
    }
}
