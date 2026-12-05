//! The C and C++ adapter: build units, include resolution, file roles and items for a
//! repository.
//!
//! Files read: `.c .h .cc .cpp .cxx .hpp .hh .hxx .ipp .inl`. `.c` is parsed as C, everything
//! else as C++, and a `.h` that does not parse cleanly as C++ is retried as C (see [`syntax`]).
//! The adapter reads no other file than the build descriptions below.
//!
//! Build units ([`units`]): every `compile_commands.json` (per-file flags), every
//! `CMakeLists.txt` directory (target names and literal include directories, nothing
//! evaluated), and, when the repository has neither, one plain unit per directory.
//!
//! Includes ([`includes`]): `"x"` is looked up beside the including file, then in `-iquote`,
//! `-I` and `-isystem` directories; `<x>` in `-I` then `-isystem`; then, flagged `heuristic`,
//! a unique hit among the `PUBLIC`/`INTERFACE` include directories any CMake target declares, then a unique path-suffix match
//! anywhere in the repository.
//!
//! File roles ([`FileRole`]), first match wins:
//! - `Test`: under a `test/` or `tests/` directory, named `*_test.*` or `test_*.*`, or
//!   including a test framework (`gtest`, `gmock`, `catch2`, `doctest`, `boost/test`, …).
//! - `Source`: compiled by a `compile_commands.json` entry, inside a CMake unit's directory,
//!   inside a plain-directory unit, or reachable by includes from such a file (never through
//!   a test file; this is how a header outside every unit stays live).
//! - `Unwired`: everything else. `Build`, `Bench` and `Example` are not assigned.

/// Three-valued preprocessor expressions.
pub mod cond_expr;
/// Dead-branch removal for `#if` chains.
pub mod conditionals;
mod decls;
mod docs;
/// Include resolution.
pub mod includes;
/// The platform a compilation-database entry builds for.
pub mod platform;
/// Syntax facts from one file.
pub mod syntax;
/// Build units: compilation databases and CMake.
pub mod units;

#[cfg(test)]
mod conditionals_tests;
#[cfg(test)]
mod syntax_tests;
#[cfg(test)]
mod tests;

use crate::item::{FileRole, Item};
use cond_expr::MacroEnv;
use includes::{IncludeEdge, IncludeForm, IncludeGraph, Outcome, Resolver, UnresolvedInclude};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;
use std::sync::Arc;
use syntax::{Dialect, ParsedFile};
use units::{BuildUnit, CmakeFiles, Flags, Rel, UnitKind};

/// One source file and what is known about it.
#[derive(Debug, Clone)]
pub struct CppFile {
    /// Repository-relative path.
    pub path: String,
    /// Index into [`CppProject::units`] of the unit that builds it.
    pub unit: Option<usize>,
    /// The search paths its includes resolve against.
    pub flags: Flags,
    /// Why the file exists.
    pub role: FileRole,
    /// The file's text.
    pub text: Arc<str>,
    /// Its syntax facts.
    pub parsed: Arc<ParsedFile>,
}

impl CppFile {
    /// Items with `in_test` reflecting the file's role.
    pub fn items(&self) -> impl Iterator<Item = Item> + '_ {
        let test_file = self.role == FileRole::Test;
        self.parsed.items.iter().cloned().map(move |mut item| {
            item.in_test |= test_file;
            item
        })
    }
}

/// The C/C++ view of a repository.
#[derive(Debug, Clone, Default)]
pub struct CppProject {
    /// Build units, sorted by kind then directory.
    pub units: Vec<BuildUnit>,
    /// Every source file by repository-relative path.
    pub files: BTreeMap<String, CppFile>,
    /// Resolved and unresolved includes.
    pub includes: IncludeGraph,
}

impl CppProject {
    /// Analyzes the source files and build descriptions among `files` (repository-relative),
    /// reading them under `root`.
    pub fn load(root: &Path, files: &[String]) -> Self {
        let read = |rel: &str| std::fs::read_to_string(root.join(rel)).ok();
        Self::load_with(root, files, &read)
    }

    /// As [`CppProject::load`], with file contents from `read`. `root` is only used to turn
    /// the absolute paths in a `compile_commands.json` into repository-relative ones.
    pub fn load_with(root: &Path, files: &[String], read: &dyn Fn(&str) -> Option<String>) -> Self {
        let rel = Rel::new(root);
        let name_of = |f: &str| f.rsplit('/').next().unwrap_or(f).to_string();
        let mut units: Vec<BuildUnit> = Vec::new();
        let mut compiled: BTreeMap<String, Flags> = BTreeMap::new();
        let mut cmake_sources = Vec::new();
        for f in files {
            match name_of(f).as_str() {
                "compile_commands.json" => {
                    if let Some((unit, per_file)) =
                        read(f).and_then(|t| units::compile_commands(f, &t, &rel))
                    {
                        units.push(unit);
                        for (file, flags) in per_file {
                            compiled.entry(file).or_insert(flags);
                        }
                    }
                }
                "CMakeLists.txt" => cmake_sources.push((f.clone(), read(f).unwrap_or_default())),
                _ => {}
            }
        }
        let cmake = CmakeFiles::parse(cmake_sources);
        units.extend(cmake.units(&cmake.vars(), &rel));
        units.sort_by(|a, b| (a.kind, &a.dir).cmp(&(b.kind, &b.dir)));
        let build_system = !units.is_empty();

        let texts: BTreeMap<String, Arc<str>> = files
            .iter()
            .filter(|f| Dialect::of(f).is_some())
            .filter_map(|f| Some((f.clone(), Arc::<str>::from(read(f)?))))
            .collect();
        let envs: BTreeMap<&String, MacroEnv> = compiled
            .iter()
            .map(|(path, flags)| (path, env_of(flags)))
            .collect();
        let parsed = parse_all(&texts, &envs);

        let mut assigned: BTreeMap<String, (Option<usize>, Flags)> = BTreeMap::new();
        for path in texts.keys() {
            let unit = unit_of(&units, path, &compiled);
            let flags = flags_of(&units, path, &compiled);
            assigned.insert(path.clone(), (unit, flags));
        }
        // Plain directories become units now, so each is created once.
        if !build_system {
            let mut by_dir: BTreeMap<String, usize> = BTreeMap::new();
            for path in texts.keys() {
                let dir = path.rsplit_once('/').map_or("", |(d, _)| d).to_string();
                let idx = *by_dir.entry(dir.clone()).or_insert_with(|| {
                    units.push(BuildUnit {
                        kind: UnitKind::Directory,
                        name: dir.rsplit('/').next().unwrap_or("").to_string(),
                        dir: dir.clone(),
                        manifest: None,
                        targets: Vec::new(),
                        include_dirs: Vec::new(),
                        files: Vec::new(),
                    });
                    units.len() - 1
                });
                if let Some(entry) = assigned.get_mut(path) {
                    entry.0 = Some(idx);
                }
            }
        }

        let mut global_dirs: Vec<String> = units
            .iter()
            .flat_map(|u| {
                u.include_dirs
                    .iter()
                    .filter(|i| i.exported)
                    .map(|i| i.dir.clone())
            })
            .collect();
        global_dirs.sort();
        global_dirs.dedup();
        let resolver = Resolver::new(files, global_dirs);
        let includes = resolve_all(&resolver, &parsed, &assigned);
        let reachable = reachable(&assigned, &parsed, &includes);
        let out_files = texts
            .into_iter()
            .map(|(path, text)| {
                let (unit, flags) = assigned.remove(&path).unwrap_or_default();
                let p = parsed[&path].clone();
                let role = role(&path, &p, unit.is_some() || reachable.contains(&path));
                let file = CppFile {
                    path: path.clone(),
                    unit,
                    flags,
                    role,
                    text,
                    parsed: p,
                };
                (path, file)
            })
            .collect();
        CppProject {
            units,
            files: out_files,
            includes,
        }
    }
}

/// The unit building `path`: a compilation database that lists it, else the deepest CMake
/// unit above it. `None` when the repository has a build system that does not reach it (a
/// repository with no build system gets plain-directory units afterwards).
fn unit_of(units: &[BuildUnit], path: &str, compiled: &BTreeMap<String, Flags>) -> Option<usize> {
    if compiled.contains_key(path) {
        return units.iter().position(|u| {
            u.kind == UnitKind::CompileCommands && u.files.iter().any(|f| f == path)
        });
    }
    units
        .iter()
        .enumerate()
        .filter(|(_, u)| u.kind == UnitKind::CMake && within(&u.dir, path))
        .max_by_key(|(_, u)| u.dir.len())
        .map(|(i, _)| i)
}

fn within(dir: &str, path: &str) -> bool {
    dir.is_empty() || path.starts_with(&format!("{dir}/"))
}

/// The flags for `path`: its own compilation-database entry; else the include directories of
/// the CMake units above it (nearest first) plus the flags of the compiled files nearest to it.
fn flags_of(units: &[BuildUnit], path: &str, compiled: &BTreeMap<String, Flags>) -> Flags {
    if let Some(own) = compiled.get(path) {
        return own.clone();
    }
    let mut flags = Flags::default();
    let mut chain: Vec<&BuildUnit> = units
        .iter()
        .filter(|u| u.kind == UnitKind::CMake && within(&u.dir, path))
        .collect();
    chain.sort_by_key(|u| std::cmp::Reverse(u.dir.len()));
    for unit in chain {
        for inc in &unit.include_dirs {
            let slot = if inc.system {
                &mut flags.system
            } else {
                &mut flags.include
            };
            if !slot.contains(&inc.dir) {
                slot.push(inc.dir.clone());
            }
        }
    }
    // A header has no entry of its own: borrow from the compiled files closest to it.
    let mut dir = path.rsplit_once('/').map_or("", |(d, _)| d);
    loop {
        let prefix = if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/")
        };
        let mut near = compiled
            .range(prefix.clone()..)
            .take_while(|(f, _)| f.starts_with(&prefix))
            .peekable();
        if near.peek().is_some() {
            for (_, f) in near {
                for (dst, src) in [
                    (&mut flags.iquote, &f.iquote),
                    (&mut flags.include, &f.include),
                    (&mut flags.system, &f.system),
                ] {
                    for d in src {
                        if !dst.contains(d) {
                            dst.push(d.clone());
                        }
                    }
                }
            }
            break;
        }
        if dir.is_empty() {
            break;
        }
        dir = dir.rsplit_once('/').map_or("", |(d, _)| d);
    }
    flags
}

fn resolve_all(
    resolver: &Resolver,
    parsed: &BTreeMap<String, Arc<ParsedFile>>,
    assigned: &BTreeMap<String, (Option<usize>, Flags)>,
) -> IncludeGraph {
    let mut graph = IncludeGraph::default();
    for (path, p) in parsed {
        let flags = &assigned[path].1;
        for stmt in &p.includes {
            match resolver.resolve(path, stmt, flags) {
                Outcome::Hit { to, heuristic } => {
                    if &to != path {
                        graph
                            .graph
                            .entry(path.clone())
                            .or_default()
                            .insert(to.clone());
                    }
                    graph.edges.push(IncludeEdge {
                        from: path.clone(),
                        to,
                        line: stmt.line,
                        spec: stmt.spec.clone(),
                        form: stmt.form,
                        heuristic,
                    });
                }
                Outcome::Miss(kind) => graph.unresolved.push(UnresolvedInclude {
                    file: path.clone(),
                    line: stmt.line,
                    spec: stmt.spec.clone(),
                    kind,
                    form: stmt.form,
                }),
            }
        }
    }
    graph
}

/// Files reachable by includes from a file some unit builds, never through a test file.
fn reachable(
    assigned: &BTreeMap<String, (Option<usize>, Flags)>,
    parsed: &BTreeMap<String, Arc<ParsedFile>>,
    includes: &IncludeGraph,
) -> BTreeSet<String> {
    let mut seen = BTreeSet::new();
    let mut queue: VecDeque<&String> = assigned
        .iter()
        .filter(|(_, (unit, _))| unit.is_some())
        .map(|(p, _)| p)
        .collect();
    while let Some(file) = queue.pop_front() {
        if !seen.insert(file.clone()) || is_test(file, &parsed[file]) {
            continue;
        }
        queue.extend(includes.graph.get(file).into_iter().flatten());
    }
    seen
}

/// Test frameworks, as include-path prefixes.
const TEST_INCLUDES: &[&str] = &[
    "gtest/",
    "gmock/",
    "catch2/",
    "catch/",
    "catch.hpp",
    "doctest/",
    "doctest.h",
    "boost/test/",
    "CppUTest/",
    "unity.h",
    "cmocka.h",
];

fn is_test(path: &str, parsed: &ParsedFile) -> bool {
    let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
    let stem = name.split('.').next().unwrap_or(name);
    dir.split('/').any(|d| matches!(d, "test" | "tests"))
        || stem.ends_with("_test")
        || stem.starts_with("test_")
        || parsed.includes.iter().any(|i| {
            i.form != IncludeForm::Computed && TEST_INCLUDES.iter().any(|t| i.spec.starts_with(t))
        })
}

fn role(path: &str, parsed: &ParsedFile, wired: bool) -> FileRole {
    if is_test(path, parsed) {
        FileRole::Test
    } else if wired {
        FileRole::Source
    } else {
        FileRole::Unwired
    }
}

/// What a compilation-database entry settles about the preprocessor: the predefined macros of
/// its platform, then its `-D` flags.
fn env_of(flags: &Flags) -> MacroEnv {
    let mut env = MacroEnv::new();
    if let Some(platform) = &flags.platform {
        platform.apply(&mut env);
    }
    for define in &flags.defines {
        env.define_flag(define);
    }
    env
}

/// Parses every file across the available cores; parsing dominates load time.
fn parse_all(
    texts: &BTreeMap<String, Arc<str>>,
    envs: &BTreeMap<&String, MacroEnv>,
) -> BTreeMap<String, Arc<ParsedFile>> {
    let empty = &MacroEnv::new();
    let entries: Vec<(&String, &Arc<str>)> = texts.iter().collect();
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let chunk = entries.len().div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        let workers: Vec<_> = entries
            .chunks(chunk)
            .map(|part| {
                // Deeply nested conditionals recurse; give the parser room.
                std::thread::Builder::new()
                    .stack_size(32 << 20)
                    .spawn_scoped(scope, move || {
                        part.iter()
                            .filter_map(|(path, text)| {
                                let dialect = Dialect::of(path)?;
                                let env = envs.get(*path).unwrap_or(empty);
                                let (active, _) = conditionals::active_text(text, env);
                                Some(((*path).clone(), Arc::new(syntax::parse(&active, dialect))))
                            })
                            .collect::<Vec<_>>()
                    })
                    .expect("spawn parser thread")
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|w| w.join().expect("parser thread panicked"))
            .collect()
    })
}
