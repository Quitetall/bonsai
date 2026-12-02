//! Regressions from the 2026-12-02 evaluation of Bonsai on BLUT (FINDINGS.md, numbered as
//! there). Each test shows legacy getting the case wrong and this crate getting it right, so
//! a test that stops failing on legacy is a sign the fixture no longer exercises the bug.

use bonsai_arch_lang::rust::RustProject;
use bonsai_arch_lang::{walk, DocState, FileRole, ItemKind};
use std::path::Path;

fn repo(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (path, text) in files {
        let p = dir.path().join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    dir
}

fn project(root: &Path) -> RustProject {
    RustProject::load(root, &walk::files(root, &[]))
}

const MANIFEST: &str = "[package]\nname = \"engine\"\nversion = \"0.0.0\"\nedition = \"2021\"\n";

/// #6: a `#[cfg(test)] use` near the top of a file hid every later function from clone
/// detection (87 production functions in BLUT).
#[test]
fn blut_06_cfg_test_import_hides_later_functions() {
    let body = "pub fn decode_hex(s: &str) -> Vec<u8> {\n    let mut out = Vec::new();\n    for pair in s.as_bytes().chunks(2) {\n        let hi = (pair[0] as char).to_digit(16).unwrap();\n        let lo = (pair[1] as char).to_digit(16).unwrap();\n        out.push((hi * 16 + lo) as u8);\n    }\n    out\n}\n";
    let a = format!("#[cfg(test)]\nuse std::fmt;\n\n{body}");
    let b = format!("#[cfg(test)]\nuse std::fmt;\n\n{body}");
    let dir = repo(&[
        ("Cargo.toml", MANIFEST),
        ("src/lib.rs", "pub mod a;\npub mod b;\n"),
        ("src/a.rs", &a),
        ("src/b.rs", &b),
    ]);

    let ws = bonsai::Workspace::from_dir_ext(dir.path(), &["rs"]).unwrap();
    assert!(
        bonsai::clones::function_clones(&ws, 3).is_empty(),
        "legacy now sees past the cfg(test) import: this fixture no longer shows #6"
    );

    let p = project(dir.path());
    for file in ["src/a.rs", "src/b.rs"] {
        let f = p.files[file]
            .items()
            .find(|i| i.name == "decode_hex")
            .unwrap();
        assert_eq!(f.kind, ItemKind::Function);
        assert!(!f.in_test, "{file}: decode_hex is production code");
        assert!(f.body.unwrap().lines() >= 7);
    }
}

/// #8: module names were mapped to directories by file stem, first match wins, so
/// `crate::framework` (src/framework/mod.rs) resolved to benches/framework.rs.
#[test]
fn blut_08_module_resolution_by_stem() {
    let dir = repo(&[
        ("Cargo.toml", MANIFEST),
        ("src/lib.rs", "pub mod framework;\n"),
        ("src/framework/mod.rs", "pub fn run() {}\n"),
        ("benches/framework.rs", "fn main() {}\n"),
    ]);
    let rs: Vec<String> = walk::files(dir.path(), &[])
        .into_iter()
        .filter(|f| f.ends_with(".rs"))
        .collect();
    let legacy = bonsai::place::module_dir_map(&rs);
    assert_eq!(
        legacy.get("framework").map(String::as_str),
        Some("benches"),
        "legacy now resolves framework correctly: this fixture no longer shows #8"
    );

    let p = project(dir.path());
    assert_eq!(
        p.lib_module_file("engine", &["framework"]),
        Some("src/framework/mod.rs")
    );
}

/// #10: files mounted with `#[path = "x_tests.rs"] mod tests;` were reported unwired.
#[test]
fn blut_10_path_attribute_wiring() {
    let dir = repo(&[
        ("Cargo.toml", MANIFEST),
        ("src/lib.rs", "//! Engine.\n\n/// Work.\npub mod work;\n"),
        (
            "src/work.rs",
            "//! Work.\n\n/// Does work.\npub fn work() {}\n\n#[cfg(test)]\n#[path = \"work_tests.rs\"]\nmod tests;\n",
        ),
        ("src/work_tests.rs", "#[test]\nfn works() {}\n"),
    ]);
    let ws = bonsai::Workspace::from_dir_ext(dir.path(), &["rs"]).unwrap();
    let unwired: Vec<_> = bonsai::forgotten::evaluate(&ws)
        .into_iter()
        .filter(|f| f.rule == "forgotten-unwired")
        .map(|f| f.location.file)
        .collect();
    assert_eq!(
        unwired,
        ["src/work_tests.rs"],
        "legacy no longer misreports the #[path] module: this fixture no longer shows #10"
    );

    let p = project(dir.path());
    assert_eq!(p.files["src/work_tests.rs"].role, FileRole::Test);
}

/// #11: `pub mod x;` was reported undocumented when x's file has `//!` docs, including
/// below a `#![...]` attribute.
#[test]
fn blut_11_inner_module_docs() {
    let dir = repo(&[
        ("Cargo.toml", MANIFEST),
        ("src/lib.rs", "//! Engine.\n\npub mod sla;\n"),
        (
            "src/sla.rs",
            "#![forbid(unsafe_code)]\n//! Service-level agreements.\n\n/// A deadline.\npub struct Deadline;\n",
        ),
    ]);
    let ws = bonsai::Workspace::from_dir_ext(dir.path(), &["rs"]).unwrap();
    let undoc: Vec<_> = bonsai::forgotten::evaluate(&ws)
        .into_iter()
        .filter(|f| f.rule == "forgotten-undoc")
        .map(|f| f.message)
        .collect();
    assert!(
        undoc.iter().any(|m| m.contains("mod")),
        "legacy now sees inner module docs: this fixture no longer shows #11 ({undoc:?})"
    );

    let p = project(dir.path());
    let tree = p.crates.values().next().unwrap();
    let sla = tree.modules.iter().find(|m| m.path == ["sla"]).unwrap();
    assert_eq!(sla.doc, DocState::Inner);
}

/// #13: hidden directories (all of `.github/`) were skipped by every pass.
#[test]
fn blut_13_dotfiles_are_walked() {
    let dir = repo(&[
        (".github/workflows/ci.yml", "on: push\n"),
        ("src/lib.rs", ""),
    ]);
    let legacy: Vec<String> = bonsai::walk::walk(dir.path(), &[])
        .into_iter()
        .filter(|e| !e.is_dir)
        .map(|e| e.rel.to_string_lossy().replace('\\', "/"))
        .collect();
    assert!(
        !legacy.iter().any(|f| f.starts_with(".github/")),
        "legacy now walks dotfiles: this fixture no longer shows #13"
    );

    assert!(walk::files(dir.path(), &[]).contains(&".github/workflows/ci.yml".to_string()));
}
