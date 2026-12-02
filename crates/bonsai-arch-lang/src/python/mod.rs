//! The Python adapter: projects, import roots, modules, import resolution, file roles and
//! items for a repository.
//!
//! File roles ([`FileRole`]):
//! - `Build`: `setup.py`, `noxfile.py` or `build.py` sitting directly in a project root.
//! - `Test`: anything under a `tests/` or `test/` directory, `test_*.py`, `*_test.py`,
//!   `conftest.py`.
//! - `Source`: inside one of the owning project's import roots.
//! - `Source` (script rule): outside every import root but with a top-level
//!   `if __name__ == "__main__":` block. Such a file is an entry point somebody runs, so it
//!   is live code, not an orphan; Python has no build target to prove it, and the guard is
//!   the strongest signal there is.
//! - `Unwired`: every other `.py` file (outside the import roots, not a test, not run).
//!
//! `Bench` and `Example` are not assigned: Python has no convention for them.

/// Import statements.
pub mod imports;
/// Module naming and import resolution.
pub mod modules;
/// Projects and import roots.
pub mod packages;
/// Syntax facts from one file.
pub mod syntax;

#[cfg(test)]
mod tests;

use crate::item::{FileRole, Item};
use modules::{ImportGraph, Index, ModuleName};
use packages::PyProject;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use syntax::ParsedFile;

/// One `.py` file and what is known about it.
#[derive(Debug, Clone)]
pub struct PythonFile {
    /// Repository-relative path.
    pub path: String,
    /// Index into [`PythonProject::projects`] of the deepest project containing it.
    pub project: Option<usize>,
    /// Why the file exists.
    pub role: FileRole,
    /// Home root and dotted module name (`pkg/__init__.py` is `pkg`).
    pub module: ModuleName,
    /// The file's text.
    pub text: Arc<str>,
    /// Its syntax facts.
    pub parsed: Arc<ParsedFile>,
}

impl PythonFile {
    /// The dotted module name, `""` for a root-level `__init__.py`.
    pub fn module_path(&self) -> String {
        self.module.parts.join(".")
    }

    /// Items with `in_test` also reflecting the file's role.
    pub fn items(&self) -> impl Iterator<Item = Item> + '_ {
        let test_file = self.role == FileRole::Test;
        self.parsed.items.iter().cloned().map(move |mut item| {
            item.in_test |= test_file;
            item
        })
    }
}

/// The Python view of a repository.
#[derive(Debug, Clone, Default)]
pub struct PythonProject {
    /// Every project, sorted by directory.
    pub projects: Vec<PyProject>,
    /// Every `.py` file by repository-relative path.
    pub files: BTreeMap<String, PythonFile>,
    /// Resolved and unresolved imports.
    pub imports: ImportGraph,
}

impl PythonProject {
    /// Analyzes the `.py` files and project manifests among `files` (repository-relative),
    /// reading them under `root`.
    pub fn load(root: &Path, files: &[String]) -> Self {
        let read = |rel: &str| std::fs::read_to_string(root.join(rel)).ok();
        Self::load_with(files, &read)
    }

    /// As [`PythonProject::load`], with file contents from `read`.
    pub fn load_with(files: &[String], read: &dyn Fn(&str) -> Option<String>) -> Self {
        let projects = packages::discover(files, read);
        let index = Index::new(files);
        let texts: BTreeMap<String, Arc<str>> = files
            .iter()
            .filter(|f| f.ends_with(".py"))
            .filter_map(|f| Some((f.clone(), Arc::<str>::from(read(f)?))))
            .collect();
        let parsed = parse_all(&texts);
        let imports = modules::resolve_all(&projects, &index, &parsed);
        let out_files = texts
            .into_iter()
            .map(|(path, text)| {
                let parsed_file = parsed[&path].clone();
                let project = projects
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| p.contains(&path))
                    .max_by_key(|(_, p)| p.root.len())
                    .map(|(i, _)| i);
                let role = role(&path, project.map(|i| &projects[i]), &parsed_file);
                let module = modules::module_name(&path, &projects, &index);
                let file = PythonFile {
                    path: path.clone(),
                    project,
                    role,
                    module,
                    text,
                    parsed: parsed_file,
                };
                (path, file)
            })
            .collect();
        PythonProject {
            projects,
            files: out_files,
            imports,
        }
    }
}

fn role(path: &str, project: Option<&PyProject>, parsed: &ParsedFile) -> FileRole {
    let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
    if matches!(name, "setup.py" | "noxfile.py" | "build.py")
        && project.is_some_and(|p| p.root == dir)
    {
        return FileRole::Build;
    }
    let in_test_dir = dir.split('/').any(|d| d == "tests" || d == "test");
    if in_test_dir
        || name == "conftest.py"
        || name.starts_with("test_")
        || name.ends_with("_test.py")
    {
        return FileRole::Test;
    }
    let in_root = project.is_some_and(|p| {
        p.import_roots
            .iter()
            .any(|r| r.is_empty() || path.starts_with(&format!("{r}/")))
    });
    if in_root || parsed.has_main_guard {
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
                        .map(|(path, text)| ((*path).clone(), Arc::new(syntax::parse(text, false))))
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
