//! Structure signals over the file dependency graph: cycles and misplaced files.

use crate::RepoModel;
use bonsai_arch_lang::rust::packages::owner;
use bonsai_arch_lang::FileRole;
use bonsai_arch_scip::Misplacement;
use std::collections::BTreeSet;

fn is_script(file: &str) -> bool {
    [".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs"]
        .iter()
        .any(|ext| file.ends_with(ext))
}

/// The package a file belongs to, as `<language>:<directory>`.
fn package_key(model: &RepoModel, file: &str) -> Option<String> {
    if file.ends_with(".rs") {
        let rust = model.rust();
        return owner(&rust.packages, file).map(|p| format!("rust:{}", p.root));
    }
    if file.ends_with(".py") {
        let python = model.python();
        return bonsai_arch_lang::python::packages::owner(&python.projects, file)
            .map(|p| format!("python:{}", p.root));
    }
    if is_script(file) {
        let ts = model.typescript();
        return bonsai_arch_lang::typescript::packages::owner(&ts.packages, file)
            .map(|(_, p)| format!("typescript:{}", p.root));
    }
    None
}

/// Dependency cycles worth reporting, each a sorted file list; `None` when the repository has
/// no dependency graph at all.
///
/// Module cycles inside one Rust crate are legal, so a cycle is reported only when it crosses
/// packages, or when it is made of Python or TypeScript files (where an import cycle is a
/// real hazard).
pub fn structure_cycles(model: &RepoModel) -> Option<Vec<Vec<String>>> {
    let graph = model.dependency_graph()?;
    let cycles = bonsai_arch_scip::cycles(&graph.edges)
        .into_iter()
        .filter(|cycle| {
            let dynamic = cycle.iter().all(|f| f.ends_with(".py") || is_script(f));
            let packages: BTreeSet<String> = cycle
                .iter()
                .map(|f| package_key(model, f).unwrap_or_default())
                .collect();
            dynamic || packages.len() > 1
        })
        .collect();
    Some(cycles)
}

/// Files used only from one other directory of their own package, where moving them is
/// possible: library and binary source files whose better home is inside the package's `src`.
/// A file used from another package, or whose users sit outside `src`, is not misplaced: it
/// is shared API (BLUT #3). `None` without a SCIP index.
pub fn misplaced(model: &RepoModel) -> Option<Vec<Misplacement>> {
    let index = &model.semantic.as_ref()?.index;
    let rust = model.rust();
    let all = index.misplacements();
    Some(
        all.into_iter()
            .filter(|m| {
                let Some(file) = rust.files.get(&m.file) else {
                    return !m.file.ends_with(".rs");
                };
                let Some(package) = owner(&rust.packages, &m.file) else {
                    return false;
                };
                let src = package.path("src");
                let inside = |dir: &str| dir == src || dir.starts_with(&format!("{src}/"));
                file.role == FileRole::Source && inside(&m.current_dir) && inside(&m.suggested_dir)
            })
            .collect(),
    )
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
        let _ = (m.rust(), m.python(), m.typescript());
        (dir, m)
    }

    #[test]
    fn python_import_cycles_are_reported() {
        let (_d, m) = model(&[
            ("pkg/__init__.py", ""),
            ("pkg/a.py", "from pkg import b\n"),
            ("pkg/b.py", "from pkg import a\n"),
        ]);
        let cycles = structure_cycles(&m).unwrap();
        assert_eq!(
            cycles,
            [vec!["pkg/a.py".to_string(), "pkg/b.py".to_string()]]
        );
    }

    #[test]
    fn an_intra_crate_rust_cycle_is_not_reported() {
        let (_d, mut m) = model(&[
            ("Cargo.toml", "[package]\nname = \"p\"\n"),
            ("src/lib.rs", ""),
            ("src/a.rs", ""),
            ("src/b.rs", ""),
        ]);
        let mut index = bonsai_arch_scip::SemanticIndex::default();
        index
            .file_deps
            .entry("src/a.rs".into())
            .or_default()
            .insert("src/b.rs".into());
        index
            .file_deps
            .entry("src/b.rs".into())
            .or_default()
            .insert("src/a.rs".into());
        m.semantic = Some(crate::Semantic {
            indexes: Vec::new(),
            index,
        });
        assert!(structure_cycles(&m).unwrap().is_empty());
    }
}
