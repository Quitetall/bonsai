//! Import resolution, after TypeScript's `moduleResolution: bundler` / `node16`.
//!
//! A specifier is looked at in this order:
//! 1. Relative (`./x`, `../x`, `.`): joined to the importing file's directory and probed.
//! 2. `node:` and absolute paths: external.
//! 3. `paths` aliases of the nearest `tsconfig.json` (longest matching prefix wins). A matching
//!    alias whose targets all fail is missing, not external.
//! 4. `#name` subpath imports of the owning package's `imports` map.
//! 5. `baseUrl`-relative: `baseUrl/spec`, when it exists. Failing is not an error; the
//!    specifier may still name a package.
//! 6. A repository package, by name (the first one or two segments): its `exports` targets
//!    (types first), then `types`/`module`/`main`, then `src/index.*` and `index.*`. A
//!    subpath tries `exports` patterns, then `src/<sub>` and `<sub>`. Targets that point at
//!    build output (`dist/index.js`, `outDir`) are mapped back to source. Failing is missing.
//! 7. Anything else is external: an installed package or a Node builtin.
//!
//! *Probing* a path: a `.js`-family extension is first rewritten to its TypeScript sibling
//! (`.js`→`.ts`/`.tsx`/`.d.ts`, `.mjs`→`.mts`, `.cjs`→`.cts`, `.jsx`→`.tsx`), then the exact file,
//! then the path with each extension appended (`.ts .tsx .d.ts .js .jsx .mjs .cjs .mts .cts
//! .json`), then `/index` with the same extensions. `?query` and `#hash` suffixes (bundler
//! asset imports) are dropped first. Resolution never leaves the file list, so a specifier
//! that needs a file the walker skipped or ignored (generated code, `dist/`) is missing.
//!
//! Re-exports are edges like any import; they are not followed to the defining file.

use super::imports::{ImportForm, ImportStmt};
use super::packages::{join_path, EntryPoint, TsPackage};
use super::syntax::ParsedFile;
use super::tsconfig::TsConfig;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

/// An import that resolved to a repository file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportEdge {
    /// The importing file.
    pub from: String,
    /// The file the specifier names.
    pub to: String,
    /// 1-based line.
    pub line: u32,
    /// The specifier as written.
    pub spec: String,
    /// How it was written.
    pub form: ImportForm,
    /// Erased at run time (`import type`).
    pub type_only: bool,
}

/// Why an import did not resolve to a repository file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum UnresolvedKind {
    /// It names something that belongs to this repository (a relative path, a `paths` alias, a
    /// repository package) yet no file is there: a genuine hole or a resolution gap.
    Missing,
    /// An installed package or a Node builtin.
    External,
}

/// An import that did not resolve to a repository file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnresolvedImport {
    /// The importing file.
    pub file: String,
    /// 1-based line.
    pub line: u32,
    /// The specifier as written.
    pub spec: String,
    /// Why.
    pub kind: UnresolvedKind,
    /// How it was written.
    pub form: ImportForm,
    /// Erased at run time (`import type`).
    pub type_only: bool,
}

/// The result of resolving every import of a repository.
#[derive(Debug, Clone, Default)]
pub struct ImportGraph {
    /// Every resolved import, in file then source order.
    pub edges: Vec<ImportEdge>,
    /// File to the files it imports (type-only edges included), self-imports left out.
    pub graph: BTreeMap<String, BTreeSet<String>>,
    /// Imports that reached no repository file.
    pub unresolved: Vec<UnresolvedImport>,
}

/// Extensions tried when probing, in order.
const EXTS: &[&str] = &[
    ".ts", ".tsx", ".d.ts", ".js", ".jsx", ".mjs", ".cjs", ".mts", ".cts", ".json",
];

/// Output directory names mapped back to source when an entry point targets build output.
const OUT_DIRS: &[&str] = &["dist", "build", "lib", "out", "esm", "cjs", "types"];

/// The files of the repository, for existence checks.
pub struct Index {
    files: HashSet<String>,
}

impl Index {
    /// Indexes `files`.
    pub fn new(files: &[String]) -> Self {
        Index {
            files: files.iter().cloned().collect(),
        }
    }

    /// Whether `path` is a file of the repository.
    pub fn has(&self, path: &str) -> bool {
        self.files.contains(path)
    }

    /// The file `path` names, probing extensions and `index` files (module docs, "Probing").
    pub fn probe(&self, path: &str) -> Option<String> {
        // Longest first, so `x.d.ts` is read as `x` + `.d.ts`, not `x.d` + `.ts`.
        const KNOWN: &[(&str, &[&str])] = &[
            (".d.mts", &[".mts"]),
            (".d.cts", &[".cts"]),
            (".d.ts", &[".ts", ".tsx"]),
            (".tsx", &[]),
            (".ts", &[]),
            (".mts", &[]),
            (".cts", &[]),
            (".jsx", &[".tsx", ".d.ts"]),
            (".js", &[".ts", ".tsx", ".d.ts"]),
            (".mjs", &[".mts", ".d.mts"]),
            (".cjs", &[".cts", ".d.cts"]),
        ];
        if let Some((stem, ext, siblings)) = KNOWN
            .iter()
            .find_map(|(e, s)| path.strip_suffix(e).map(|stem| (stem, *e, *s)))
        {
            // A `.js` specifier names its TypeScript source; declarations name theirs too,
            // but only after the declaration file itself.
            let js = !ext.starts_with(".d.") && !matches!(ext, ".ts" | ".tsx" | ".mts" | ".cts");
            let sibling = |this: &Self| siblings.iter().find_map(|e| this.has_owned(stem, e));
            if js {
                if let Some(hit) = sibling(self) {
                    return Some(hit);
                }
            }
            if self.has(path) {
                return Some(path.to_string());
            }
            return if js { None } else { sibling(self) };
        }
        if self.has(path) {
            return Some(path.to_string());
        }
        if let Some(hit) = EXTS.iter().find_map(|e| self.has_owned(path, e)) {
            return Some(hit);
        }
        let dir = path.trim_end_matches('/');
        let prefix = if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/")
        };
        EXTS.iter()
            .find_map(|e| self.has_owned(&format!("{prefix}index"), e))
    }

    fn has_owned(&self, stem: &str, ext: &str) -> Option<String> {
        let candidate = format!("{stem}{ext}");
        self.has(&candidate).then_some(candidate)
    }
}

enum Outcome {
    Resolved(String),
    Missing,
    External,
}

/// What resolution needs to know about the repository.
pub struct Resolver<'a> {
    index: &'a Index,
    packages: &'a [TsPackage],
    by_name: HashMap<&'a str, usize>,
    configs: &'a BTreeMap<String, TsConfig>,
}

impl<'a> Resolver<'a> {
    /// A resolver over `packages` and the loaded tsconfigs (by path).
    pub fn new(
        index: &'a Index,
        packages: &'a [TsPackage],
        configs: &'a BTreeMap<String, TsConfig>,
    ) -> Self {
        let mut by_name: HashMap<&str, usize> = HashMap::new();
        for (i, p) in packages.iter().enumerate() {
            let slot = by_name.entry(p.name.as_str()).or_insert(i);
            if packages[*slot].root.len() > p.root.len() {
                *slot = i;
            }
        }
        Resolver {
            index,
            packages,
            by_name,
            configs,
        }
    }

    /// The repository files the entry points of `pkg` resolve to.
    pub fn entry_files(&self, pkg: &TsPackage) -> Vec<String> {
        let mut out: Vec<String> = pkg
            .entries
            .iter()
            .filter(|e| !e.subpath.contains('*'))
            .filter_map(|e| self.probe_target(pkg, &e.target))
            .collect();
        if out.is_empty() {
            out.extend(self.fallback(pkg, ""));
        }
        out.sort();
        out.dedup();
        out
    }

    /// The repository file `spec`, written in `from` under tsconfig `cfg`, names; else why
    /// it names none.
    pub fn resolve_file(
        &self,
        spec: &str,
        from: &str,
        cfg: Option<&TsConfig>,
    ) -> Result<String, UnresolvedKind> {
        match self.resolve(spec, from, cfg) {
            Outcome::Resolved(file) => Ok(file),
            Outcome::Missing => Err(UnresolvedKind::Missing),
            Outcome::External => Err(UnresolvedKind::External),
        }
    }

    fn resolve(&self, spec: &str, from: &str, cfg: Option<&TsConfig>) -> Outcome {
        // A leading `#` starts a subpath import; elsewhere `?query` and `#hash` are bundler suffixes.
        let spec = match spec.starts_with('#') {
            true => spec.split('?').next().unwrap_or(spec),
            false => spec.split(['?', '#']).next().unwrap_or(spec),
        };
        let dir = from.rsplit_once('/').map_or("", |(d, _)| d);
        if spec == "." || spec == ".." || spec.starts_with("./") || spec.starts_with("../") {
            return join_path(dir, spec)
                .and_then(|p| self.index.probe(&p))
                .map_or(Outcome::Missing, Outcome::Resolved);
        }
        if spec.starts_with("node:") || spec.starts_with('/') {
            return Outcome::External;
        }
        if let Some(cfg) = cfg {
            if let Some(found) = self.alias(spec, cfg) {
                return found;
            }
        }
        if spec.starts_with('#') {
            return self.subpath_import(spec, from);
        }
        if let Some(base) = cfg.and_then(|c| c.base_url.as_deref()) {
            if let Some(hit) = join_path(base, spec).and_then(|p| self.index.probe(&p)) {
                return Outcome::Resolved(hit);
            }
        }
        let (name, sub) = split_package(spec);
        match self.by_name.get(name) {
            Some(&i) => self
                .package(&self.packages[i], sub)
                .map_or(Outcome::Missing, Outcome::Resolved),
            None => Outcome::External,
        }
    }

    /// `paths` aliases: `None` when no pattern matches.
    fn alias(&self, spec: &str, cfg: &TsConfig) -> Option<Outcome> {
        let (alias, captured) = cfg
            .paths
            .iter()
            .filter_map(|a| match a.pattern.split_once('*') {
                Some((pre, post)) => {
                    let rest = spec.strip_prefix(pre)?.strip_suffix(post)?;
                    (spec.len() >= pre.len() + post.len()).then_some((a, (pre.len(), rest)))
                }
                None => (a.pattern == spec).then_some((a, (usize::MAX, ""))),
            })
            .max_by_key(|(_, (weight, _))| *weight)
            .map(|(a, (_, rest))| (a, rest))?;
        let hit = alias.targets.iter().find_map(|t| {
            let target = t.replacen('*', captured, 1);
            self.index.probe(&target)
        });
        Some(hit.map_or(Outcome::Missing, Outcome::Resolved))
    }

    fn subpath_import(&self, spec: &str, from: &str) -> Outcome {
        let Some((_, pkg)) = super::packages::owner(self.packages, from) else {
            return Outcome::Missing;
        };
        self.match_entries(pkg, &pkg.imports, spec)
            .into_iter()
            .find_map(|t| self.probe_target(pkg, &t))
            .map_or(Outcome::Missing, Outcome::Resolved)
    }

    /// Targets of `entries` serving `subpath`, exact entries and `*` patterns, types first.
    fn match_entries(
        &self,
        _pkg: &TsPackage,
        entries: &[EntryPoint],
        subpath: &str,
    ) -> Vec<String> {
        let mut hits: Vec<(&EntryPoint, String)> = entries
            .iter()
            .filter_map(|e| match e.subpath.split_once('*') {
                Some((pre, post)) => {
                    let rest = subpath.strip_prefix(pre)?.strip_suffix(post)?;
                    Some((e, e.target.replacen('*', rest, 1)))
                }
                None => (e.subpath == subpath).then(|| (e, e.target.clone())),
            })
            .collect();
        let rank = |e: &EntryPoint| {
            let has = |c: &str| e.conditions.iter().any(|x| x == c);
            if has("types") {
                0
            } else if has("import") || has("module") {
                1
            } else if has("require") || has("main") {
                3
            } else {
                2
            }
        };
        hits.sort_by_key(|(e, _)| rank(e));
        hits.into_iter().map(|(_, t)| t).collect()
    }

    /// A repository package's file for `sub` (`None` is the package root).
    fn package(&self, pkg: &TsPackage, sub: Option<&str>) -> Option<String> {
        let subpath = sub.map_or_else(|| ".".to_string(), |s| format!("./{s}"));
        self.match_entries(pkg, &pkg.entries, &subpath)
            .into_iter()
            .find_map(|t| self.probe_target(pkg, &t))
            .or_else(|| self.fallback(pkg, sub.unwrap_or("")))
    }

    /// `src/<sub>` and `<sub>` under the package (`src/index`, `index` for the root).
    fn fallback(&self, pkg: &TsPackage, sub: &str) -> Option<String> {
        let tail = if sub.is_empty() { "index" } else { sub };
        ["src", ""].iter().find_map(|d| {
            let rel = if d.is_empty() {
                tail.to_string()
            } else {
                format!("{d}/{tail}")
            };
            join_path(&pkg.root, &rel).and_then(|p| self.index.probe(&p))
        })
    }

    /// A manifest target, or the source it was built from.
    fn probe_target(&self, pkg: &TsPackage, target: &str) -> Option<String> {
        if let Some(hit) = self.index.probe(target) {
            return Some(hit);
        }
        let cfg = pkg.tsconfig.as_ref().and_then(|p| self.configs.get(p));
        let mut mapped = Vec::new();
        if let Some((out, src)) = cfg.and_then(|c| Some((c.out_dir.as_deref()?, c))) {
            if let Some(rest) = strip_dir(target, out) {
                let root = src.root_dir.clone().unwrap_or_else(|| pkg.root.clone());
                mapped.extend(join_path(&root, rest));
                mapped.extend(join_path(&pkg.root, &format!("src/{rest}")));
            }
        }
        let rel = if pkg.root.is_empty() {
            Some(target)
        } else {
            strip_dir(target, &pkg.root)
        };
        if let Some((first, rest)) = rel.and_then(|r| r.split_once('/')) {
            if OUT_DIRS.contains(&first) {
                mapped.extend(join_path(&pkg.root, &format!("src/{rest}")));
                mapped.extend(join_path(&pkg.root, rest));
            }
        }
        mapped.iter().find_map(|p| self.index.probe(p))
    }
}

fn strip_dir<'t>(path: &'t str, dir: &str) -> Option<&'t str> {
    if dir.is_empty() {
        return Some(path);
    }
    path.strip_prefix(dir)?.strip_prefix('/')
}

/// `@scope/name/sub/path` into (`@scope/name`, `sub/path`).
fn split_package(spec: &str) -> (&str, Option<&str>) {
    let skip = if spec.starts_with('@') {
        spec.find('/').map_or(0, |i| i + 1)
    } else {
        0
    };
    match spec[skip..].find('/') {
        Some(i) => (
            &spec[..skip + i],
            Some(&spec[skip + i + 1..]).filter(|s| !s.is_empty()),
        ),
        None => (spec, None),
    }
}

/// Resolves every import in `parsed`. `config_of` names the nearest tsconfig of a file.
pub fn resolve_all(
    resolver: &Resolver<'_>,
    parsed: &BTreeMap<String, Arc<ParsedFile>>,
    config_of: &dyn Fn(&str) -> Option<String>,
) -> ImportGraph {
    let mut out = ImportGraph::default();
    for (file, pf) in parsed {
        let cfg = config_of(file).and_then(|p| resolver.configs.get(&p));
        for stmt in &pf.imports {
            record(
                &mut out,
                file,
                stmt,
                resolver.resolve(&stmt.spec, file, cfg),
            );
        }
    }
    out
}

fn record(out: &mut ImportGraph, file: &str, stmt: &ImportStmt, outcome: Outcome) {
    match outcome {
        Outcome::Resolved(to) => {
            if to != file {
                out.graph
                    .entry(file.to_string())
                    .or_default()
                    .insert(to.clone());
            }
            out.edges.push(ImportEdge {
                from: file.to_string(),
                to,
                line: stmt.line,
                spec: stmt.spec.clone(),
                form: stmt.form,
                type_only: stmt.type_only,
            });
        }
        Outcome::Missing | Outcome::External => out.unresolved.push(UnresolvedImport {
            file: file.to_string(),
            line: stmt.line,
            spec: stmt.spec.clone(),
            kind: if matches!(outcome, Outcome::Missing) {
                UnresolvedKind::Missing
            } else {
                UnresolvedKind::External
            },
            form: stmt.form,
            type_only: stmt.type_only,
        }),
    }
}
