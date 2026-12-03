//! The TypeScript and JavaScript adapter: npm packages, tsconfig options, import resolution,
//! file roles and items for a repository.
//!
//! Files read: `.ts .tsx .mts .cts .d.ts .js .jsx .mjs .cjs`. Not parsed, though they may be
//! import targets: `.vue`, `.svelte`, `.json`, styles and assets.
//!
//! What the adapter skips itself: any path with a `node_modules`, `dist`, `build` or `.next`
//! directory component is dropped before anything is read, whatever the caller's file list
//! holds (the walker's skip list normally removes them already, and `.gitignore` usually
//! covers the rest). Build output cannot be both ignored and a source of truth: an entry
//! point that names `dist/index.js` is mapped back to source instead.
//!
//! File roles ([`FileRole`]), first match wins:
//! - `Build`: `*.config.{js,ts,mjs,cjs,mts,cts}` and `.<tool>rc.{js,cjs}` sitting directly in
//!   a package directory or the repository root (vite, vitest, eslint, jest, …).
//! - `Test`: `*.test.*`, `*.spec.*`, or anything under `__tests__/`, `test/`, `tests/`.
//! - `Source`: any `.d.ts`; any file inside a package directory; any file reachable by
//!   imports from a package entry point (this is what makes code outside every package,
//!   such as a root `src/` imported from a package, live).
//! - `Unwired`: everything else. `Bench` and `Example` are not assigned.

mod exports;
/// Module references in source files.
pub mod imports;
/// Import resolution.
pub mod modules;
/// npm packages.
pub mod packages;
/// Syntax facts from one file.
pub mod syntax;
/// tsconfig options.
pub mod tsconfig;

#[cfg(test)]
mod syntax_tests;
#[cfg(test)]
mod tests;

use crate::item::{FileRole, Item};
use modules::{ImportGraph, Index, Resolver};
use packages::{TsPackage, Workspace};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;
use std::sync::Arc;
use syntax::{Dialect, ParsedFile};
use tsconfig::TsConfig;

/// Directory names the adapter never reads from.
const SKIPPED_DIRS: &[&str] = &["node_modules", "dist", "build", ".next"];

/// One source file and what is known about it.
#[derive(Debug, Clone)]
pub struct TsFile {
    /// Repository-relative path.
    pub path: String,
    /// Index into [`TypeScriptProject::packages`] of the deepest package containing it.
    pub package: Option<usize>,
    /// Path of the nearest `tsconfig.json` (or `jsconfig.json`) above it.
    pub tsconfig: Option<String>,
    /// Why the file exists.
    pub role: FileRole,
    /// The file's text.
    pub text: Arc<str>,
    /// Its syntax facts.
    pub parsed: Arc<ParsedFile>,
}

impl TsFile {
    /// Items with `in_test` also reflecting the file's role.
    pub fn items(&self) -> impl Iterator<Item = Item> + '_ {
        let test_file = self.role == FileRole::Test;
        self.parsed.items.iter().cloned().map(move |mut item| {
            item.in_test |= test_file;
            item
        })
    }
}

/// The TypeScript view of a repository.
#[derive(Debug, Clone, Default)]
pub struct TypeScriptProject {
    /// Every package, sorted by directory.
    pub packages: Vec<TsPackage>,
    /// Workspace declarations (informational; every named `package.json` is a package).
    pub workspaces: Vec<Workspace>,
    /// Every readable `tsconfig.json` / `jsconfig.json` by path, `extends` folded in.
    pub configs: BTreeMap<String, TsConfig>,
    /// Every source file by repository-relative path.
    pub files: BTreeMap<String, TsFile>,
    /// Resolved and unresolved imports.
    pub imports: ImportGraph,
}

impl TypeScriptProject {
    /// Analyzes the source files and manifests among `files` (repository-relative), reading
    /// them under `root`.
    pub fn load(root: &Path, files: &[String]) -> Self {
        let read = |rel: &str| std::fs::read_to_string(root.join(rel)).ok();
        Self::load_with(files, &read)
    }

    /// As [`TypeScriptProject::load`], with file contents from `read`.
    pub fn load_with(files: &[String], read: &dyn Fn(&str) -> Option<String>) -> Self {
        let files: Vec<String> = files.iter().filter(|f| !skipped(f)).cloned().collect();
        let (mut packages, workspaces) = packages::discover(&files, read);
        let package_dir = |name: &str| {
            packages
                .iter()
                .filter(|p| p.name == name)
                .min_by_key(|p| p.root.len())
                .map(|p| p.root.clone())
        };
        let configs: BTreeMap<String, TsConfig> = files
            .iter()
            .filter(|f| is_config(f))
            .filter_map(|f| Some((f.clone(), tsconfig::load(f, read, &package_dir)?)))
            .collect();
        let config_dirs: BTreeSet<&str> = configs.keys().map(String::as_str).collect();
        let config_of = |file: &str| nearest_config(&config_dirs, file);
        for pkg in &mut packages {
            pkg.tsconfig = config_of(&format!("{}/x", pkg.root));
        }
        let texts: BTreeMap<String, Arc<str>> = files
            .iter()
            .filter(|f| Dialect::of(f).is_some())
            .filter_map(|f| Some((f.clone(), Arc::<str>::from(read(f)?))))
            .collect();
        let parsed = parse_all(&texts);
        let index = Index::new(&files);
        let resolver = Resolver::new(&index, &packages, &configs);
        let imports = modules::resolve_all(&resolver, &parsed, &config_of);
        let entry_files: Vec<Vec<String>> =
            packages.iter().map(|p| resolver.entry_files(p)).collect();
        for (pkg, found) in packages.iter_mut().zip(entry_files) {
            pkg.entry_files = found;
        }
        let reachable = reachable(&packages, &imports, &texts);
        let out_files = texts
            .into_iter()
            .map(|(path, text)| {
                let package = packages::owner(&packages, &path).map(|(i, _)| i);
                let role = role(&path, package.map(|i| &packages[i]), &reachable);
                let file = TsFile {
                    package,
                    tsconfig: config_of(&path),
                    role,
                    parsed: parsed[&path].clone(),
                    text,
                    path: path.clone(),
                };
                (path, file)
            })
            .collect();
        TypeScriptProject {
            packages,
            workspaces,
            configs,
            files: out_files,
            imports,
        }
    }
}

impl TypeScriptProject {
    /// The `tsconfig.json` (else `jsconfig.json`) that would own a file at `path`: the one
    /// in the closest directory above it.
    pub fn config_for(&self, path: &str) -> Option<String> {
        let dirs: BTreeSet<&str> = self.configs.keys().map(String::as_str).collect();
        nearest_config(&dirs, path)
    }

    /// The role a file at `path` would have by its name and place alone: `Build`, `Test`, or
    /// `Source` inside a package (`Unwired` outside every package, since reachability is
    /// not known for a path that holds no file).
    pub fn role_at(&self, path: &str) -> FileRole {
        let package = packages::owner(&self.packages, path).map(|(_, p)| p);
        role(path, package, &BTreeSet::new())
    }
}

/// Whether the adapter never reads `path` (a `node_modules`, `dist`, `build` or `.next`
/// directory component).
pub fn skipped(path: &str) -> bool {
    path.split('/').any(|c| SKIPPED_DIRS.contains(&c))
}

fn is_config(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    name == "tsconfig.json" || name == "jsconfig.json"
}

/// The `tsconfig.json` (else `jsconfig.json`) in the closest directory above `file`.
fn nearest_config(configs: &BTreeSet<&str>, file: &str) -> Option<String> {
    let mut dir = file.rsplit_once('/').map_or("", |(d, _)| d);
    loop {
        for name in ["tsconfig.json", "jsconfig.json"] {
            let candidate = if dir.is_empty() {
                name.to_string()
            } else {
                format!("{dir}/{name}")
            };
            if configs.contains(candidate.as_str()) {
                return Some(candidate);
            }
        }
        if dir.is_empty() {
            return None;
        }
        dir = dir.rsplit_once('/').map_or("", |(d, _)| d);
    }
}

/// Files reachable through imports from a package entry point, never through a test file.
fn reachable(
    packages: &[TsPackage],
    imports: &ImportGraph,
    texts: &BTreeMap<String, Arc<str>>,
) -> BTreeSet<String> {
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut queue: VecDeque<&String> = packages
        .iter()
        .flat_map(|p| &p.entry_files)
        .filter(|f| texts.contains_key(*f))
        .collect();
    while let Some(file) = queue.pop_front() {
        if !seen.insert(file.clone()) || is_test_path(file) {
            continue;
        }
        queue.extend(imports.graph.get(file).into_iter().flatten());
    }
    seen
}

fn is_test_path(path: &str) -> bool {
    let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
    let stem = name.split('.').collect::<Vec<_>>();
    dir.split('/')
        .any(|d| matches!(d, "__tests__" | "test" | "tests"))
        || stem.iter().skip(1).any(|p| matches!(*p, "test" | "spec"))
}

fn is_build_name(name: &str) -> bool {
    let parts: Vec<&str> = name.split('.').collect();
    let js_ext = |e: &str| matches!(e, "js" | "ts" | "mjs" | "cjs" | "mts" | "cts");
    match parts.as_slice() {
        [stem, "config", ext] => !stem.is_empty() && js_ext(ext),
        // vite.config.dev.ts, jest.config.base.js
        [stem, "config", _, ext] => !stem.is_empty() && js_ext(ext),
        ["", rc, ext] => rc.ends_with("rc") && matches!(*ext, "js" | "cjs"),
        _ => false,
    }
}

fn role(path: &str, package: Option<&TsPackage>, reachable: &BTreeSet<String>) -> FileRole {
    let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
    if is_build_name(name) && package.map_or(dir.is_empty(), |p| p.root == dir) {
        return FileRole::Build;
    }
    if is_test_path(path) {
        return FileRole::Test;
    }
    if name.ends_with(".d.ts") || package.is_some() || reachable.contains(path) {
        FileRole::Source
    } else {
        FileRole::Unwired
    }
}

/// Parses every file across the available cores; parsing dominates load time.
fn parse_all(texts: &BTreeMap<String, Arc<str>>) -> BTreeMap<String, Arc<ParsedFile>> {
    let entries: Vec<(&String, &Arc<str>)> = texts.iter().collect();
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let chunk = entries.len().div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        let workers: Vec<_> = entries
            .chunks(chunk)
            .map(|part| {
                scope.spawn(move || {
                    part.iter()
                        .filter_map(|(path, text)| {
                            let dialect = Dialect::of(path)?;
                            let parsed = syntax::parse(text, dialect, false);
                            Some(((*path).clone(), Arc::new(parsed)))
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|w| w.join().expect("parser thread panicked"))
            .collect()
    })
}
