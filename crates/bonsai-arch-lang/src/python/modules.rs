//! Module naming and import resolution.
//!
//! Every `.py` file has a *home root* (the import root of its project that contains it, else
//! the directory Python would put on `sys.path` for it: its first ancestor directory with no
//! `__init__.py`, the way `python script.py` and pytest's default `prepend` mode do) and a
//! dotted module name relative to that root. An import is looked up in the search roots of
//! the importing file: its project's import roots, then its own home directory, then its
//! project's directory, then the import roots of every other project (workspace members are
//! installed together), then the repository root. The last two are a working-directory
//! convention rather than packaging (`python -m tools.x` from the repository root,
//! `from tests.helpers import y` under pytest), so they come last and can only turn a
//! would-be "missing" into a resolved edge.
//!
//! `import a.b` / `from a.b import c` resolve to the file of the deepest module named: a
//! package is its `__init__.py`, a directory without one is a namespace package (resolved,
//! but no file). `from a import c` names `a/c.py` when it exists, else the file of `a`; in
//! that case [`ImportEdge::origin`] follows re-exports (`from .impl import c` in
//! `a/__init__.py`, including through `*`) to the file that defines `c`. Relative imports
//! resolve against the importing module's package and may not climb out of it.

use super::imports::{ImportKind, ImportStmt};
use super::packages::{self, PyProject};
use super::syntax::ParsedFile;
use crate::item::ItemKind;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

/// An import that resolved to a repository file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportEdge {
    /// The importing file.
    pub from: String,
    /// The file the statement names.
    pub to: String,
    /// 1-based line of the statement.
    pub line: u32,
    /// The statement's module as written (`a.b`, `..x`).
    pub spec: String,
    /// The name imported from `to` (`from a import name`), if it is a name and not a module.
    pub name: Option<String>,
    /// Where `name` is defined when `to` only re-exports it.
    pub origin: Option<String>,
}

/// Why an import did not resolve to a repository file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum UnresolvedKind {
    /// Its top-level name belongs to this repository (an import root has it, or a project
    /// is named for it) yet the module is not there: a genuine hole or a resolution gap.
    Missing,
    /// Its top-level name is not the repository's: standard library, installed package or
    /// compiled extension.
    External,
    /// A relative import that climbs above its top-level package.
    BeyondTopLevel,
}

/// An import that did not resolve to a repository file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnresolvedImport {
    /// The importing file.
    pub file: String,
    /// 1-based line of the statement.
    pub line: u32,
    /// The module as written (`a.b`, `..x`).
    pub spec: String,
    /// Why.
    pub kind: UnresolvedKind,
    /// The import is in a `try`, a function or a `TYPE_CHECKING` block.
    pub guarded: bool,
}

/// The result of resolving every import of a repository.
#[derive(Debug, Clone, Default)]
pub struct ImportGraph {
    /// Every resolved import, in file then source order.
    pub edges: Vec<ImportEdge>,
    /// File to the files it imports, self-imports left out.
    pub graph: BTreeMap<String, BTreeSet<String>>,
    /// Imports that reached no repository file.
    pub unresolved: Vec<UnresolvedImport>,
}

/// A file's home root and dotted module name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleName {
    /// The directory the name is relative to, `""` for the repository root.
    pub root: String,
    /// Module path parts; empty for a root-level `__init__.py`.
    pub parts: Vec<String>,
}

/// Which `.py` files and directories exist.
pub struct Index {
    files: HashSet<String>,
    dirs: HashSet<String>,
}

impl Index {
    /// Indexes the `.py` files of `files`.
    pub fn new(files: &[String]) -> Self {
        let files: HashSet<String> = files
            .iter()
            .filter(|f| f.ends_with(".py"))
            .cloned()
            .collect();
        let mut dirs = HashSet::new();
        for f in &files {
            let mut dir = f.as_str();
            while let Some((parent, _)) = dir.rsplit_once('/') {
                if !dirs.insert(parent.to_string()) {
                    break;
                }
                dir = parent;
            }
        }
        Index { files, dirs }
    }

    fn has_file(&self, path: &str) -> bool {
        self.files.contains(path)
    }

    /// Python's script directory for `file`: its first ancestor directory (itself included)
    /// without an `__init__.py`.
    fn base_dir(&self, file: &str) -> String {
        let mut dir = file.rsplit_once('/').map_or("", |(d, _)| d);
        while !dir.is_empty() && self.has_file(&format!("{dir}/__init__.py")) {
            dir = dir.rsplit_once('/').map_or("", |(d, _)| d);
        }
        dir.to_string()
    }

    /// What `parts` names under `root`.
    fn probe(&self, root: &str, parts: &[String]) -> Probe {
        let mut path = root.to_string();
        for p in parts {
            if !path.is_empty() {
                path.push('/');
            }
            path.push_str(p);
        }
        let prefix = if path.is_empty() {
            String::new()
        } else {
            format!("{path}/")
        };
        if self.has_file(&format!("{prefix}__init__.py")) {
            Probe::File(format!("{prefix}__init__.py"))
        } else if !parts.is_empty() && self.has_file(&format!("{path}.py")) {
            Probe::File(format!("{path}.py"))
        } else if path.is_empty() || self.dirs.contains(&path) {
            Probe::Namespace
        } else {
            Probe::None
        }
    }
}

enum Probe {
    File(String),
    Namespace,
    None,
}

/// The home root and module name of `file`.
pub fn module_name(file: &str, projects: &[PyProject], index: &Index) -> ModuleName {
    let root = packages::owner(projects, file)
        .and_then(|p| {
            p.import_roots
                .iter()
                .filter(|r| r.is_empty() || file.starts_with(&format!("{r}/")))
                .max_by_key(|r| r.len())
        })
        .cloned()
        .unwrap_or_else(|| index.base_dir(file));
    let rel = if root.is_empty() {
        file
    } else {
        &file[root.len() + 1..]
    };
    let rel = rel.strip_suffix(".py").unwrap_or(rel);
    let mut parts: Vec<String> = rel.split('/').map(str::to_string).collect();
    if parts.last().is_some_and(|p| p == "__init__") {
        parts.pop();
    }
    ModuleName { root, parts }
}

/// Resolves every import in `parsed`.
pub fn resolve_all(
    projects: &[PyProject],
    index: &Index,
    parsed: &BTreeMap<String, Arc<ParsedFile>>,
) -> ImportGraph {
    let names: HashMap<&str, ModuleName> = parsed
        .keys()
        .map(|f| (f.as_str(), module_name(f, projects, index)))
        .collect();
    let all_roots: Vec<&String> = projects.iter().flat_map(|p| &p.import_roots).collect();
    let project_names: HashSet<String> = projects.iter().map(|p| normalize(&p.name)).collect();
    let mut out = ImportGraph::default();
    let mut bindings: HashMap<String, HashMap<String, Binding>> = HashMap::new();
    let mut stars: HashMap<String, Vec<String>> = HashMap::new();

    for (file, pf) in parsed {
        let own = packages::owner(projects, file);
        let mut roots: Vec<String> = own.map(|p| p.import_roots.clone()).unwrap_or_default();
        roots.push(index.base_dir(file));
        // Tools and test runners are started from the project directory or the repository
        // root, which puts that directory on `sys.path` (`python -m x`, pytest `rootdir`).
        roots.extend(own.map(|p| p.root.clone()));
        roots.extend(all_roots.iter().map(|r| (*r).clone()));
        roots.push(String::new());
        let mut seen = HashSet::new();
        roots.retain(|r| seen.insert(r.clone()));
        let natives: Vec<&String> = projects.iter().flat_map(|p| &p.native_modules).collect();
        let cx = Cx {
            index,
            roots: &roots,
            project_names: &project_names,
            natives: &natives,
        };
        for stmt in &pf.imports {
            let mut emit = Emit {
                file,
                stmt,
                out: &mut out,
                bindings: bindings.entry(file.clone()).or_default(),
                stars: &mut stars,
            };
            resolve_stmt(&cx, &names[file.as_str()], &mut emit);
        }
    }
    for edge in &mut out.edges {
        if let Some(name) = &edge.name {
            let found = find_origin(&edge.to, name, parsed, &bindings, &stars, 0);
            edge.origin = found.filter(|o| *o != edge.to);
        }
        if edge.from != edge.to {
            out.graph
                .entry(edge.from.clone())
                .or_default()
                .insert(edge.to.clone());
        }
    }
    out
}

struct Cx<'a> {
    index: &'a Index,
    roots: &'a [String],
    project_names: &'a HashSet<String>,
    natives: &'a [&'a String],
}

struct Emit<'a> {
    file: &'a str,
    stmt: &'a ImportStmt,
    out: &'a mut ImportGraph,
    bindings: &'a mut HashMap<String, Binding>,
    stars: &'a mut HashMap<String, Vec<String>>,
}

impl Emit<'_> {
    fn edge(&mut self, to: String, name: Option<String>) {
        self.out.edges.push(ImportEdge {
            from: self.file.to_string(),
            to,
            line: self.stmt.line,
            spec: self.stmt.spec(),
            name,
            origin: None,
        });
    }

    fn unresolved(&mut self, spec: String, kind: UnresolvedKind) {
        self.out.unresolved.push(UnresolvedImport {
            file: self.file.to_string(),
            line: self.stmt.line,
            spec,
            kind,
            guarded: self.stmt.guarded,
        });
    }
}

/// What a name bound by `from m import n [as b]` points at.
struct Binding {
    file: String,
    /// The name inside `file`; `None` when the binding is a whole module.
    name: Option<String>,
}

/// A module that was found: where, and its file if it has one.
struct Found {
    root: String,
    parts: Vec<String>,
    file: Option<String>,
}

enum Lookup {
    Found(Found),
    Failed(UnresolvedKind),
}

fn resolve_stmt(cx: &Cx<'_>, me: &ModuleName, emit: &mut Emit<'_>) {
    match &emit.stmt.kind {
        ImportKind::Import { module, .. } => {
            let parts = dotted(module);
            match absolute(cx, &parts) {
                Lookup::Found(f) => {
                    if let Some(file) = f.file {
                        emit.edge(file, None);
                    }
                }
                Lookup::Failed(kind) => emit.unresolved(module.clone(), kind),
            }
        }
        ImportKind::From {
            level,
            module,
            names,
            star,
        } => {
            let spec = emit.stmt.spec();
            let lookup = if *level == 0 {
                absolute(cx, &dotted(module))
            } else {
                relative(cx, me, *level, module)
            };
            let base = match lookup {
                Lookup::Found(b) => b,
                Lookup::Failed(kind) => return emit.unresolved(spec, kind),
            };
            if *star {
                if let Some(file) = &base.file {
                    emit.stars
                        .entry(emit.file.to_string())
                        .or_default()
                        .push(file.clone());
                    emit.edge(file.clone(), None);
                }
            }
            for imported in names {
                let mut sub = base.parts.clone();
                sub.push(imported.name.clone());
                let bound = imported
                    .alias
                    .clone()
                    .unwrap_or_else(|| imported.name.clone());
                match submodule(cx, &base.root, &sub) {
                    Probe::File(file) => {
                        emit.bindings.insert(
                            bound,
                            Binding {
                                file: file.clone(),
                                name: None,
                            },
                        );
                        emit.edge(file, None);
                    }
                    Probe::Namespace => {}
                    Probe::None => match &base.file {
                        Some(file) => {
                            emit.bindings.insert(
                                bound,
                                Binding {
                                    file: file.clone(),
                                    name: Some(imported.name.clone()),
                                },
                            );
                            emit.edge(file.clone(), Some(imported.name.clone()));
                        }
                        None => emit.unresolved(
                            format!("{spec}.{}", imported.name),
                            UnresolvedKind::Missing,
                        ),
                    },
                }
            }
        }
    }
}

/// `sub` under `root`, else under any other search root: the same top-level name can exist
/// in several roots (`tools/` in two projects) and the first one found for the package
/// need not be the one holding the submodule.
fn submodule(cx: &Cx<'_>, root: &str, sub: &[String]) -> Probe {
    match cx.index.probe(root, sub) {
        Probe::None => {}
        found => return found,
    }
    cx.roots
        .iter()
        .find_map(|r| match cx.index.probe(r, sub) {
            Probe::File(f) => Some(Probe::File(f)),
            _ => None,
        })
        .unwrap_or(Probe::None)
}

fn absolute(cx: &Cx<'_>, parts: &[String]) -> Lookup {
    for root in cx.roots {
        match cx.index.probe(root, parts) {
            Probe::File(file) => {
                return Lookup::Found(Found {
                    root: root.clone(),
                    parts: parts.to_vec(),
                    file: Some(file),
                });
            }
            Probe::Namespace if !parts.is_empty() => {
                return Lookup::Found(Found {
                    root: root.clone(),
                    parts: parts.to_vec(),
                    file: None,
                });
            }
            _ => {}
        }
    }
    let native = is_native(cx, parts);
    let top = &parts[..1.min(parts.len())];
    let ours = parts
        .first()
        .is_some_and(|p| cx.project_names.contains(&normalize(p)))
        || cx
            .roots
            .iter()
            .any(|r| !matches!(cx.index.probe(r, top), Probe::None) && !top.is_empty());
    Lookup::Failed(if ours && !native {
        UnresolvedKind::Missing
    } else {
        UnresolvedKind::External
    })
}

fn relative(cx: &Cx<'_>, me: &ModuleName, level: u32, module: &str) -> Lookup {
    let level = level as usize;
    let is_package =
        me.parts.is_empty() || cx.index.has_file(&join(&me.root, &me.parts, "__init__.py"));
    let mut package = me.parts.clone();
    if !is_package {
        package.pop();
    }
    // `.` is the package itself, `..` its parent, which must still be inside the top package.
    if level > package.len() {
        return Lookup::Failed(UnresolvedKind::BeyondTopLevel);
    }
    package.truncate(package.len() - (level - 1));
    package.extend(dotted(module));
    match cx.index.probe(&me.root, &package) {
        Probe::File(file) => Lookup::Found(Found {
            root: me.root.clone(),
            parts: package,
            file: Some(file),
        }),
        Probe::Namespace => Lookup::Found(Found {
            root: me.root.clone(),
            parts: package,
            file: None,
        }),
        Probe::None => Lookup::Failed(if is_native(cx, &package) {
            UnresolvedKind::External
        } else {
            UnresolvedKind::Missing
        }),
    }
}

/// `parts` names a compiled extension module (or something inside one).
fn is_native(cx: &Cx<'_>, parts: &[String]) -> bool {
    let dotted = parts.join(".");
    cx.natives
        .iter()
        .any(|n| dotted == **n || dotted.starts_with(&format!("{n}.")))
}

/// The file defining `name` as seen from `file`, following `from x import name` bindings
/// and star imports; `None` when nothing in the chain defines it.
fn find_origin(
    file: &str,
    name: &str,
    parsed: &BTreeMap<String, Arc<ParsedFile>>,
    bindings: &HashMap<String, HashMap<String, Binding>>,
    stars: &HashMap<String, Vec<String>>,
    depth: u32,
) -> Option<String> {
    if depth > 8 {
        return None;
    }
    let defined = parsed.get(file).is_some_and(|p| {
        p.items
            .iter()
            .any(|i| i.kind != ItemKind::Use && i.inline_modules.is_empty() && i.name == name)
    });
    if defined {
        return Some(file.to_string());
    }
    if let Some(b) = bindings.get(file).and_then(|m| m.get(name)) {
        return match &b.name {
            Some(n) => Some(
                find_origin(&b.file, n, parsed, bindings, stars, depth + 1)
                    .unwrap_or_else(|| b.file.clone()),
            ),
            None => Some(b.file.clone()),
        };
    }
    stars
        .get(file)?
        .iter()
        .find_map(|t| find_origin(t, name, parsed, bindings, stars, depth + 1))
}

fn dotted(module: &str) -> Vec<String> {
    module
        .split('.')
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .collect()
}

fn join(root: &str, parts: &[String], leaf: &str) -> String {
    let mut path: Vec<&str> = root.split('/').filter(|p| !p.is_empty()).collect();
    path.extend(parts.iter().map(String::as_str));
    path.push(leaf);
    path.join("/")
}

/// PEP 503-style comparison key: case-folded, `-`/`.` as `_`.
fn normalize(name: &str) -> String {
    name.to_lowercase().replace(['-', '.'], "_")
}
