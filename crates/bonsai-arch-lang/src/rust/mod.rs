//! The Rust adapter: packages, crates, modules, file roles and items for a repository.

/// Module resolution from crate roots.
pub mod modules;
/// Cargo packages and build targets.
pub mod packages;
/// Syntax facts from one file.
pub mod syntax;

use crate::item::{FileRole, Item};
use modules::ModuleTree;
use packages::{Package, TargetKind};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;
use syntax::ParsedFile;

/// One `.rs` file and what is known about it.
#[derive(Debug, Clone)]
pub struct RustFile {
    pub path: String,
    /// Index into [`RustProject::packages`].
    pub package: Option<usize>,
    pub role: FileRole,
    /// Every module path (from its crate root) that this file defines. A file shared by
    /// several targets (a `tests/common/mod.rs`) has one path per target.
    pub module_paths: Vec<Vec<String>>,
    pub text: Arc<str>,
    pub parsed: Arc<ParsedFile>,
}

impl RustFile {
    /// Items with `in_test` also reflecting the file's role.
    pub fn items(&self) -> impl Iterator<Item = Item> + '_ {
        let test_file = self.role == FileRole::Test;
        self.parsed.items.iter().cloned().map(move |mut item| {
            item.in_test |= test_file;
            item
        })
    }
}

/// The Rust view of a repository.
#[derive(Debug, Clone, Default)]
pub struct RustProject {
    pub packages: Vec<Package>,
    /// Module tree per (package index, target root file).
    pub crates: BTreeMap<(usize, String), ModuleTree>,
    pub files: BTreeMap<String, RustFile>,
}

impl RustProject {
    /// Analyzes the `.rs` files and `Cargo.toml`s among `files` (repository-relative),
    /// reading them under `root`.
    pub fn load(root: &Path, files: &[String]) -> Self {
        let read = |rel: &str| std::fs::read_to_string(root.join(rel)).ok();
        Self::load_with(files, &read)
    }

    /// As [`RustProject::load`], with file contents from `read`.
    pub fn load_with(files: &[String], read: &dyn Fn(&str) -> Option<String>) -> Self {
        let packages = packages::discover(files, read);
        let set: BTreeSet<String> = files.iter().cloned().collect();
        let texts: BTreeMap<String, Arc<str>> = files
            .iter()
            .filter(|f| f.ends_with(".rs"))
            .filter_map(|f| Some((f.clone(), Arc::<str>::from(read(f)?))))
            .collect();
        let mut cache = parse_all(&texts);
        let mut parsed = |rel: &str| {
            cache
                .entry(rel.to_string())
                .or_insert_with(|| {
                    texts
                        .get(rel)
                        .map(|text| Arc::new(syntax::parse(text, false)))
                })
                .clone()
        };

        let mut crates = BTreeMap::new();
        let mut roles: BTreeMap<String, FileRole> = BTreeMap::new();
        let mut paths: BTreeMap<String, Vec<Vec<String>>> = BTreeMap::new();
        for (index, package) in packages.iter().enumerate() {
            for target in &package.targets {
                let target_role = match target.kind {
                    TargetKind::Lib | TargetKind::Bin => FileRole::Source,
                    TargetKind::Test => FileRole::Test,
                    TargetKind::Bench => FileRole::Bench,
                    TargetKind::Example => FileRole::Example,
                    TargetKind::Build => FileRole::Build,
                };
                let tree = modules::resolve(
                    &target.root_file,
                    target.kind == TargetKind::Test,
                    &set,
                    &mut parsed,
                );
                for module in tree.modules.iter().filter(|m| !m.inline) {
                    let role = if module.in_test {
                        FileRole::Test
                    } else {
                        target_role
                    };
                    roles
                        .entry(module.file.clone())
                        .and_modify(|r| *r = stronger(*r, role))
                        .or_insert(role);
                    paths
                        .entry(module.file.clone())
                        .or_default()
                        .push(module.path.clone());
                }
                crates.insert((index, target.root_file.clone()), tree);
            }
        }

        let mut out_files = BTreeMap::new();
        for rel in files.iter().filter(|f| f.ends_with(".rs")) {
            let role = roles.get(rel).copied().unwrap_or(FileRole::Unwired);
            let Some(parsed_file) = parsed(rel) else {
                continue;
            };
            let text = texts[rel].clone();
            let package = packages
                .iter()
                .enumerate()
                .filter(|(_, p)| p.contains(rel))
                .max_by_key(|(_, p)| p.root.len())
                .map(|(i, _)| i);
            out_files.insert(
                rel.clone(),
                RustFile {
                    path: rel.clone(),
                    package,
                    role,
                    module_paths: paths.remove(rel).unwrap_or_default(),
                    text,
                    parsed: parsed_file,
                },
            );
        }
        RustProject {
            packages,
            crates,
            files: out_files,
        }
    }

    /// The file defining `crate::<path>` in `package`'s library crate.
    pub fn lib_module_file(&self, package: &str, path: &[&str]) -> Option<&str> {
        let (index, pkg) = self
            .packages
            .iter()
            .enumerate()
            .find(|(_, p)| p.name == package)?;
        let lib = pkg.lib()?;
        self.crates
            .get(&(index, lib.root_file.clone()))?
            .file_of(path)
    }
}

/// Parses every file across the available cores; parsing dominates load time.
fn parse_all(texts: &BTreeMap<String, Arc<str>>) -> BTreeMap<String, Option<Arc<ParsedFile>>> {
    let entries: Vec<(&String, &Arc<str>)> = texts.iter().collect();
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let chunk = entries.len().div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        let workers: Vec<_> = entries
            .chunks(chunk)
            .map(|part| {
                scope.spawn(move || {
                    part.iter()
                        .map(|(path, text)| {
                            ((*path).clone(), Some(Arc::new(syntax::parse(text, false))))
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

/// When several targets reach a file, production use wins over test-only use.
fn stronger(a: FileRole, b: FileRole) -> FileRole {
    let rank = |r: FileRole| match r {
        FileRole::Source => 0,
        FileRole::Build => 1,
        FileRole::Example => 2,
        FileRole::Bench => 3,
        FileRole::Test => 4,
        FileRole::Unwired => 5,
    };
    if rank(a) <= rank(b) {
        a
    } else {
        b
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(files: &[(&str, &str)]) -> RustProject {
        let list: Vec<String> = files.iter().map(|(p, _)| p.to_string()).collect();
        let map: BTreeMap<String, String> = files
            .iter()
            .map(|(p, t)| (p.to_string(), t.to_string()))
            .collect();
        RustProject::load_with(&list, &|p| map.get(p).cloned())
    }

    #[test]
    fn roles_follow_targets_not_names() {
        let p = project(&[
            ("Cargo.toml", "[package]\nname = \"p\"\n"),
            ("src/lib.rs", "pub mod a;\n#[cfg(test)]\nmod a_tests;\n"),
            ("src/a.rs", "pub fn f() {}\n"),
            ("src/a_tests.rs", "#[test] fn t() {}\n"),
            ("src/orphan.rs", "pub fn lost() {}\n"),
            ("tests/it.rs", "mod common;\n#[test] fn t() {}\n"),
            ("tests/common/mod.rs", "pub fn helper() {}\n"),
            ("benches/b.rs", "fn main() {}\n"),
        ]);
        let role = |f: &str| p.files[f].role;
        assert_eq!(role("src/lib.rs"), FileRole::Source);
        assert_eq!(role("src/a.rs"), FileRole::Source);
        assert_eq!(role("src/a_tests.rs"), FileRole::Test);
        assert_eq!(role("src/orphan.rs"), FileRole::Unwired);
        assert_eq!(role("tests/it.rs"), FileRole::Test);
        assert_eq!(role("tests/common/mod.rs"), FileRole::Test);
        assert_eq!(role("benches/b.rs"), FileRole::Bench);
        assert!(p.files["tests/common/mod.rs"].items().all(|i| i.in_test));
        assert!(p.files["src/a.rs"].items().all(|i| !i.in_test));
    }

    #[test]
    fn crate_paths_resolve_through_the_module_tree() {
        // BLUT #8: `crate::framework` is src/framework/mod.rs, not a same-named bench file.
        let p = project(&[
            ("Cargo.toml", "[package]\nname = \"engine\"\n"),
            ("src/lib.rs", "pub mod framework;\n"),
            ("src/framework/mod.rs", ""),
            ("benches/framework.rs", "fn main() {}\n"),
        ]);
        assert_eq!(
            p.lib_module_file("engine", &["framework"]),
            Some("src/framework/mod.rs")
        );
    }
}
