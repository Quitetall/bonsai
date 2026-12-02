//! Which packages the SCIP indexes cover.
//!
//! Dead code and misplacement are judged from SCIP. A package none of whose source files an
//! index describes was not measured, and the output must say so instead of reporting it clean
//! (BLUT #12: `rust-analyzer scip .` indexes only the root workspace).

use crate::RepoModel;
use bonsai_arch_lang::FileRole;
use std::collections::BTreeMap;

/// One package and whether an index covers it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageCoverage {
    /// `rust`, `python` or `typescript`.
    pub lang: &'static str,
    /// The package name.
    pub name: String,
    /// Its directory, `""` at the repository root.
    pub root: String,
    /// At least one of its source files is in an index.
    pub indexed: bool,
}

/// The coverage of every package that has source files.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Coverage {
    /// Sorted by language, then directory.
    pub packages: Vec<PackageCoverage>,
}

impl Coverage {
    /// Packages an index covers.
    pub fn measured(&self) -> usize {
        self.packages.iter().filter(|p| p.indexed).count()
    }

    /// Every package.
    pub fn total(&self) -> usize {
        self.packages.len()
    }

    /// Packages no index covers.
    pub fn unindexed(&self) -> impl Iterator<Item = &PackageCoverage> {
        self.packages.iter().filter(|p| !p.indexed)
    }
}

/// Coverage of every Rust, Python and TypeScript package of `model`.
pub fn coverage(model: &RepoModel) -> Coverage {
    let documents = model.semantic.as_ref().map(|s| &s.index.documents);
    let covered = |file: &str| documents.is_some_and(|d| d.contains(file));
    let mut rows: BTreeMap<(&'static str, usize), (bool, bool)> = BTreeMap::new();
    let mut note = |lang: &'static str, package: Option<usize>, file: &str, role: FileRole| {
        if let (Some(package), true) = (package, role != FileRole::Unwired) {
            let row = rows.entry((lang, package)).or_default();
            row.0 = true;
            row.1 |= covered(file);
        }
    };
    for f in model.rust().files.values() {
        note("rust", f.package, &f.path, f.role);
    }
    for f in model.python().files.values() {
        note("python", f.project, &f.path, f.role);
    }
    for f in model.typescript().files.values() {
        note("typescript", f.package, &f.path, f.role);
    }
    let (rust, python, ts) = (model.rust(), model.python(), model.typescript());
    let mut packages: Vec<PackageCoverage> = rows
        .into_iter()
        .filter(|(_, (has_files, _))| *has_files)
        .map(|((lang, i), (_, indexed))| {
            let (name, root) = match lang {
                "rust" => (&rust.packages[i].name, &rust.packages[i].root),
                "python" => (&python.projects[i].name, &python.projects[i].root),
                _ => (&ts.packages[i].name, &ts.packages[i].root),
            };
            PackageCoverage {
                lang,
                name: name.clone(),
                root: root.clone(),
                indexed,
            }
        })
        .collect();
    packages.sort_by(|a, b| (a.lang, &a.root).cmp(&(b.lang, &b.root)));
    Coverage { packages }
}
