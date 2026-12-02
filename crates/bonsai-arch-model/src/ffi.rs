//! The Python to Rust FFI boundary: PyO3 exports on the Rust side, Python imports of the
//! extension module on the other, stitched at the `#[pymodule]` name.
//!
//! Exports come from Rust syntax items (`#[pyfunction]`, `#[pyclass]`, `#[pymodule]`, with
//! `#[pyo3(name = "...")]` overriding the exported name). Imports come from the Python
//! adapter's import statements. A `[tool.maturin] module-name` in a Python project names a
//! native extension module even when no import mentions it yet.

use crate::RepoModel;
use bonsai_arch_lang::python::imports::ImportKind;
use bonsai_arch_lang::ItemKind;
use std::collections::{BTreeMap, BTreeSet};

/// What a PyO3 attribute exports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportKind {
    /// `#[pyfunction]`.
    Function,
    /// `#[pyclass]` on a struct or enum.
    Class,
    /// `#[pymodule]`: the extension module itself.
    Module,
}

/// A PyO3 symbol exported from Rust to Python.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PyExport {
    /// The name Python sees.
    pub py_name: String,
    /// Function, class or module.
    pub kind: ExportKind,
    /// The Rust file, repository-relative.
    pub file: String,
    /// 1-based line of the item.
    pub line: usize,
}

/// A Python import statement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PyImport {
    /// The module as written (`a.b`, `..x`).
    pub module: String,
    /// Names pulled in by `from` (empty for `import m` and for a star import).
    pub names: Vec<String>,
    /// The Python file, repository-relative.
    pub file: String,
    /// 1-based line.
    pub line: usize,
}

/// A stitched edge: a Rust `#[pymodule]` and a Python site that imports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FfiEdge {
    /// The extension module's name.
    pub module: String,
    /// The Rust file that defines it.
    pub rust_file: String,
    /// The importing Python file.
    pub py_file: String,
    /// Line of the import.
    pub py_line: usize,
    /// Exported names the Python side pulls in (empty: the whole module).
    pub names: Vec<String>,
}

/// Every export, every import, and the edges joining them.
#[derive(Debug, Clone, Default)]
pub struct FfiGraph {
    /// PyO3 exports in file order.
    pub exports: Vec<PyExport>,
    /// Python imports in file order.
    pub imports: Vec<PyImport>,
    /// Imports that reach an extension module, in file order.
    pub edges: Vec<FfiEdge>,
}

impl FfiGraph {
    /// Scans the model's Rust and Python files and stitches them.
    pub fn build(model: &RepoModel) -> FfiGraph {
        let mut graph = FfiGraph::default();
        let mut module_file: BTreeMap<String, String> = BTreeMap::new();
        for (path, file) in &model.rust().files {
            for item in file.items() {
                if let Some(export) = export_of(&item, path) {
                    if export.kind == ExportKind::Module {
                        module_file
                            .entry(export.py_name.clone())
                            .or_insert_with(|| path.clone());
                    }
                    graph.exports.push(export);
                }
            }
        }
        let python = model.python();
        for (path, file) in &python.files {
            for stmt in &file.parsed.imports {
                let (module, names) = match &stmt.kind {
                    ImportKind::Import { module, .. } => (module.clone(), Vec::new()),
                    ImportKind::From { names, .. } => (
                        stmt.spec(),
                        names.iter().map(|n| n.name.clone()).collect::<Vec<_>>(),
                    ),
                };
                graph.imports.push(PyImport {
                    module,
                    names,
                    file: path.clone(),
                    line: stmt.line as usize,
                });
            }
        }
        let native: BTreeSet<&str> = python
            .projects
            .iter()
            .flat_map(|p| &p.native_modules)
            .map(|m| m.rsplit('.').next().unwrap_or(m))
            .collect();
        for import in &graph.imports {
            let last = import.module.rsplit('.').next().unwrap_or(&import.module);
            let hit = if module_file.contains_key(last) {
                Some((last, import.names.clone()))
            } else {
                // `from pkg import _native`: the extension module arrives as an imported name.
                import
                    .names
                    .iter()
                    .find(|n| module_file.contains_key(n.as_str()) && native.contains(n.as_str()))
                    .map(|n| (n.as_str(), Vec::new()))
            };
            if let Some((module, names)) = hit {
                graph.edges.push(FfiEdge {
                    module: module.to_string(),
                    rust_file: module_file[module].clone(),
                    py_file: import.file.clone(),
                    py_line: import.line,
                    names,
                });
            }
        }
        graph
    }
}

/// The export an item makes, if it carries a PyO3 attribute that applies to its kind.
fn export_of(item: &bonsai_arch_lang::Item, file: &str) -> Option<PyExport> {
    let mut kind = None;
    let mut renamed = None;
    for attr in &item.attrs {
        let (name, args) = attr_parts(attr);
        match (name, item.kind) {
            ("pyfunction", ItemKind::Function) => kind = Some(ExportKind::Function),
            ("pyclass", ItemKind::Struct | ItemKind::Enum) => kind = Some(ExportKind::Class),
            ("pymodule", ItemKind::Function | ItemKind::Module) => kind = Some(ExportKind::Module),
            _ => {}
        }
        if matches!(name, "pyo3" | "pyfunction" | "pyclass" | "pymodule") {
            if let Some(n) = string_arg(args, "name") {
                renamed = Some(n);
            }
        }
    }
    Some(PyExport {
        py_name: renamed.unwrap_or_else(|| item.name.clone()),
        kind: kind?,
        file: file.to_string(),
        line: item.span.start_line as usize,
    })
}

/// `#[pyo3::pyfunction(signature = ...)]` to (`pyfunction`, `signature = ...`).
fn attr_parts(attr: &str) -> (&str, &str) {
    let inner = attr
        .trim()
        .trim_start_matches("#[")
        .trim_end_matches(']')
        .trim();
    let (path, args) = match inner.find('(') {
        Some(i) => (&inner[..i], &inner[i..]),
        None => (inner, ""),
    };
    (path.trim().rsplit("::").next().unwrap_or(path).trim(), args)
}

/// The string literal after `key =` in an attribute's arguments.
fn string_arg(args: &str, key: &str) -> Option<String> {
    let mut rest = args;
    while let Some(i) = rest.find(key) {
        let before_ok = rest[..i]
            .chars()
            .next_back()
            .is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
        let after = rest[i + key.len()..].trim_start();
        if before_ok {
            if let Some(value) = after.strip_prefix('=') {
                let value = value.trim_start().strip_prefix('"')?;
                return Some(value[..value.find('"')?].to_string());
            }
        }
        rest = &rest[i + key.len()..];
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(files: &[(&str, &str)]) -> (tempfile::TempDir, RepoModel) {
        let dir = tempfile::tempdir().unwrap();
        for (path, text) in files {
            let p = dir.path().join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        let m = RepoModel::load(dir.path()).unwrap();
        (dir, m)
    }

    #[test]
    fn stitches_pymodule_to_python_import() {
        let (_dir, m) = model(&[
            (
                "rust/lib.rs",
                "#[pyfunction]\nfn encode(x: i32) -> i32 { x }\n\n#[pyo3(name = \"decode_fast\")]\n#[pyfunction]\nfn decode(x: i32) -> i32 { x }\n\n#[pymodule]\nfn lamquant_lml(m: &PyModule) -> PyResult<()> { Ok(()) }\n",
            ),
            (
                "py/train.py",
                "import os\nfrom lamquant_lml import encode, decode_fast\n",
            ),
        ]);
        let g = FfiGraph::build(&m);
        assert_eq!(g.exports.len(), 3);
        assert!(g.exports.iter().any(|e| e.py_name == "decode_fast"));
        assert_eq!(g.imports.len(), 2);
        assert_eq!(g.edges.len(), 1);
        assert_eq!(g.edges[0].names, ["encode", "decode_fast"]);
        assert_eq!(g.edges[0].rust_file, "rust/lib.rs");
    }

    #[test]
    fn maturin_native_module_arrives_as_an_imported_name() {
        let (_dir, m) = model(&[
            (
                "pyproject.toml",
                "[project]\nname = \"pkg\"\n[tool.maturin]\nmodule-name = \"pkg._native\"\n",
            ),
            ("src/lib.rs", "#[pymodule]\nmod _native {}\n"),
            ("pkg/__init__.py", "from pkg import _native\n"),
        ]);
        let g = FfiGraph::build(&m);
        assert_eq!(g.edges.len(), 1, "{g:?}");
        assert_eq!(g.edges[0].module, "_native");
    }

    #[test]
    fn no_edge_without_a_matching_module() {
        let (_dir, m) = model(&[
            ("a.rs", "#[pyfunction]\nfn f() {}\n"),
            ("a.py", "import numpy as np\n"),
        ]);
        assert!(FfiGraph::build(&m).edges.is_empty());
    }
}
