//! Code that exists but was forgotten: source files no build target reaches, and public items
//! shipped without a word of documentation.

use crate::RepoModel;
use bonsai_arch_lang::rust::packages::owner;
use bonsai_arch_lang::{DocState, FileRole, ItemKind, Visibility};
use std::collections::BTreeSet;

/// A source file under a package's `src/` that no build target reaches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unwired {
    /// Repository-relative file.
    pub file: String,
    /// Its package.
    pub package: String,
}

/// A public item with no documentation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Undocumented {
    /// Repository-relative file.
    pub file: String,
    /// 1-based line.
    pub line: u32,
    /// The item's name.
    pub name: String,
    /// What it is.
    pub kind: ItemKind,
}

/// Rust files under a package's `src/` whose role is [`FileRole::Unwired`]: the module tree
/// follows `mod`, `#[path]` and `mod.rs` from every build target, so a file mounted with
/// `#[path = "x_tests.rs"] mod tests;` is wired (BLUT #10).
pub fn unwired(model: &RepoModel) -> Vec<Unwired> {
    let rust = model.rust();
    let mut out: Vec<Unwired> = rust
        .files
        .values()
        .filter(|f| f.role == FileRole::Unwired)
        .filter_map(|f| {
            let package = owner(&rust.packages, &f.path)?;
            let src = format!("{}/", package.path("src"));
            f.path.starts_with(&src).then(|| Unwired {
                file: f.path.clone(),
                package: package.name.clone(),
            })
        })
        .collect();
    out.sort_by(|a, b| a.file.cmp(&b.file));
    out
}

/// Public Rust items and modules with [`DocState::Missing`]. A module counts as documented
/// when `//!` docs sit inside it, however far down its file they start (BLUT #11), and a plain
/// `//` comment between a `///` doc and its item does not detach the doc.
pub fn undocumented(model: &RepoModel) -> Vec<Undocumented> {
    let rust = model.rust();
    let mut out = Vec::new();
    let mut seen: BTreeSet<(String, u32)> = BTreeSet::new();
    for f in rust.files.values().filter(|f| f.role == FileRole::Source) {
        for item in f.items().filter(|i| {
            !i.in_test
                && i.visibility == Visibility::Public
                && inline_modules_public(rust, &f.path, i)
                && i.doc == DocState::Missing
                && i.trait_name.is_none()
                && matches!(
                    i.kind,
                    ItemKind::Function
                        | ItemKind::Struct
                        | ItemKind::Enum
                        | ItemKind::Union
                        | ItemKind::Trait
                        | ItemKind::TypeAlias
                        | ItemKind::Const
                        | ItemKind::Static
                )
        }) {
            if seen.insert((f.path.clone(), item.span.start_line)) {
                out.push(Undocumented {
                    file: f.path.clone(),
                    line: item.span.start_line,
                    name: item.name,
                    kind: item.kind,
                });
            }
        }
    }
    for tree in rust.crates.values() {
        for module in tree.modules.iter().filter(|m| {
            !m.in_test && m.visibility == Visibility::Public && m.doc == DocState::Missing
        }) {
            let Some((file, line)) = &module.decl else {
                continue;
            };
            if seen.insert((file.clone(), *line)) {
                out.push(Undocumented {
                    file: file.clone(),
                    line: *line,
                    name: module.path.last().cloned().unwrap_or_default(),
                    kind: ItemKind::Module,
                });
            }
        }
    }
    out.sort_by(|a, b| (&a.file, a.line).cmp(&(&b.file, b.line)));
    out
}

/// Whether every inline `mod` an item sits in is `pub`: a `pub fn` inside a private inline
/// module is not part of any API.
fn inline_modules_public(
    rust: &bonsai_arch_lang::rust::RustProject,
    file: &str,
    item: &bonsai_arch_lang::Item,
) -> bool {
    let inline = &item.inline_modules;
    inline.is_empty()
        || rust.crates.values().any(|tree| {
            tree.modules
                .iter()
                .filter(|m| m.file == file && !m.inline)
                .any(|base| {
                    (1..=inline.len()).all(|n| {
                        let mut path = base.path.clone();
                        path.extend(inline[..n].iter().cloned());
                        tree.modules.iter().any(|m| {
                            m.inline
                                && m.file == file
                                && m.path == path
                                && m.visibility == Visibility::Public
                        })
                    })
                })
        })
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
        let _ = m.rust();
        (dir, m)
    }

    #[test]
    fn path_mounted_files_are_wired_and_orphans_are_not() {
        let (_d, m) = model(&[
            ("Cargo.toml", "[package]\nname = \"p\"\n"),
            (
                "src/lib.rs",
                "//! Docs.\n#[cfg(test)]\n#[path = \"x_tests.rs\"]\nmod tests;\n",
            ),
            ("src/x_tests.rs", "#[test] fn t() {}\n"),
            ("src/orphan.rs", "/// d\npub fn lost() {}\n"),
        ]);
        let un: Vec<_> = unwired(&m).into_iter().map(|u| u.file).collect();
        assert_eq!(un, ["src/orphan.rs"]);
    }

    #[test]
    fn inner_docs_and_interrupting_comments_count() {
        let (_d, m) = model(&[
            ("Cargo.toml", "[package]\nname = \"p\"\n"),
            (
                "src/lib.rs",
                "//! Crate.\npub mod a;\npub mod b;\n/// Doc.\n// note\npub fn f() {}\npub fn g() {}\n",
            ),
            ("src/a.rs", "#![forbid(unsafe_code)]\n//! About a.\n"),
            ("src/b.rs", "pub fn x() {}\nmod hidden {\n    pub fn y() {}\n}\npub mod shown {\n    pub fn z() {}\n}\n"),
        ]);
        let names: Vec<_> = undocumented(&m).into_iter().map(|u| u.name).collect();
        assert_eq!(
            names,
            ["x", "shown", "z", "b", "g"],
            "sorted by file, then line"
        );
    }
}
