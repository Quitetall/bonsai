//! Regressions from the 2026-12-02 evaluation of Bonsai on BLUT (FINDINGS.md, numbered as
//! there) for the `lean` signals. Each test shows legacy giving the wrong answer and the new
//! signal the right one, so a test whose legacy assertion starts failing means the fixture no
//! longer reproduces the bug.

use bonsai_arch_config::{BaselineFile, LeanBaseline};
use bonsai_arch_model::{Measurement, RepoModel};
use bonsai_arch_rules::leanness;
use scip::types::{symbol_information::Kind, Document, Index, Occurrence, SymbolInformation};
use std::path::Path;

const MANIFEST: &str = "[package]\nname = \"engine\"\nversion = \"0.0.0\"\nedition = \"2021\"\n";

fn repo(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (path, text) in files {
        let p = dir.path().join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    dir
}

fn measure(root: &Path) -> Measurement {
    Measurement::run(&RepoModel::load(root).unwrap())
}

fn long_fn(name: &str) -> String {
    format!(
        "pub fn {name}(s: &str) -> Vec<u8> {{\n    let mut out = Vec::new();\n    for pair in s.as_bytes().chunks(2) {{\n        let hi = (pair[0] as char).to_digit(16).unwrap();\n        let lo = (pair[1] as char).to_digit(16).unwrap();\n        out.push((hi * 16 + lo) as u8);\n    }}\n    out\n}}\n"
    )
}

fn legacy_clone_groups(root: &Path) -> usize {
    let ws = bonsai::Workspace::from_dir_ext(root, &["rs"]).unwrap();
    bonsai::clones::function_clones(&ws, 3).len()
}

/// #6: a `#[cfg(test)] use` hid every later function from legacy clone detection.
#[test]
fn blut_06_cfg_test_import_does_not_hide_clones() {
    let file = |name: &str| format!("#[cfg(test)]\nuse std::fmt;\n\n{}", long_fn(name));
    let dir = repo(&[
        ("Cargo.toml", MANIFEST),
        ("src/lib.rs", "pub mod a;\npub mod b;\n"),
        ("src/a.rs", &file("decode_hex")),
        ("src/b.rs", &file("decode_hex")),
    ]);
    assert_eq!(
        legacy_clone_groups(dir.path()),
        0,
        "legacy now sees past the cfg(test) import: this fixture no longer shows #6"
    );
    let m = measure(dir.path());
    assert_eq!(m.clones.len(), 1);
    assert_eq!(m.report.clone_copies, 1);
}

/// #7: legacy counted clones per group, so a third copy changed nothing, and its ratchet had
/// no clone ceiling at all.
#[test]
fn blut_07_clones_are_counted_per_copy_and_ratcheted() {
    let mk = |copies: usize| {
        let mut files = vec![("Cargo.toml".to_string(), MANIFEST.to_string())];
        let mods: String = (0..copies).map(|i| format!("pub mod m{i};\n")).collect();
        files.push(("src/lib.rs".into(), mods));
        for i in 0..copies {
            files.push((format!("src/m{i}.rs"), long_fn(&format!("decode{i}"))));
        }
        let refs: Vec<(&str, &str)> = files
            .iter()
            .map(|(p, t)| (p.as_str(), t.as_str()))
            .collect();
        repo(&refs)
    };
    let (two, three) = (mk(2), mk(3));
    assert_eq!(legacy_clone_groups(two.path()), 1);
    assert_eq!(
        legacy_clone_groups(three.path()),
        1,
        "legacy now counts a third copy: this fixture no longer shows #7"
    );
    let (r2, r3) = (measure(two.path()).report, measure(three.path()).report);
    assert_eq!((r2.clone_copies, r3.clone_copies), (1, 2));

    let baseline = LeanBaseline {
        min_score: 0.0,
        max_dup_files: 99,
        max_empty_dirs: 99,
        max_dead: None,
        max_misplaced: None,
        max_clone_copies: Some(r2.clone_copies),
    };
    assert!(leanness::regressions(&baseline, &r2).is_empty());
    assert_eq!(
        leanness::regressions(&baseline, &r3),
        ["redundant function copies 2 > baseline 1"]
    );
}

/// #10 and #11: files mounted with `#[path]` are wired; `pub mod x;` is documented by the
/// module's own `//!` docs, and a plain comment does not detach a `///` doc.
#[test]
fn blut_10_11_unwired_and_undocumented() {
    let dir = repo(&[
        ("Cargo.toml", MANIFEST),
        (
            "src/lib.rs",
            "//! Engine.\n\npub mod sla;\n#[cfg(test)]\n#[path = \"sla_tests.rs\"]\nmod tests;\n/// Documented.\n// a plain note\npub fn f() {}\n",
        ),
        (
            "src/sla.rs",
            "#![forbid(unsafe_code)]\n//! Service-level agreements.\n\n/// A deadline.\npub struct Deadline;\n",
        ),
        ("src/sla_tests.rs", "#[test]\nfn t() {}\n"),
    ]);
    let ws = bonsai::Workspace::from_dir_ext(dir.path(), &["rs"]).unwrap();
    let legacy: Vec<String> = bonsai::forgotten::evaluate(&ws)
        .into_iter()
        .map(|f| format!("{}:{}", f.rule, f.message))
        .collect();
    assert!(
        legacy.iter().any(|f| f.starts_with("forgotten-unwired")),
        "legacy now follows #[path]: this fixture no longer shows #10 ({legacy:?})"
    );
    assert!(
        legacy.iter().any(|f| f.starts_with("forgotten-undoc")),
        "legacy now sees inner docs: this fixture no longer shows #11 ({legacy:?})"
    );
    let m = measure(dir.path());
    assert!(m.unwired.is_empty(), "{:?}", m.unwired);
    assert!(m.undocumented.is_empty(), "{:?}", m.undocumented);
}

/// #14: by-design duplicates are allow-listed instead of counted as waste.
#[test]
fn blut_14_allow_duplicates() {
    let dir = repo(&[
        (
            "bonsai.toml",
            "[health]\nallow_duplicates = [\"**/LICENSE\"]\n",
        ),
        ("a/LICENSE", "Apache\n"),
        ("b/LICENSE", "Apache\n"),
        ("c/LICENSE", "Apache\n"),
        ("x.txt", "same\n"),
        ("y.txt", "same\n"),
    ]);
    let legacy_cfg = bonsai::Config::from_dir(dir.path()).unwrap();
    let tree = legacy_cfg.into_tree(Some(dir.path())).unwrap();
    assert_eq!(
        bonsai::analyze(&tree, dir.path()).dup_files(),
        3,
        "legacy now honors allow_duplicates: this fixture no longer shows #14"
    );
    let r = measure(dir.path()).report;
    assert_eq!((r.dup_files(), r.allowed_dup_files), (1, 2));
}

/// #18: `--save` through the typed baseline dropped every `_note` key and the final newline.
#[test]
fn blut_18_save_keeps_notes() {
    let text = "{\n  \"min_score\": 0.9,\n  \"max_dup_files\": 3,\n  \"_why\": \"explained\",\n  \"max_empty_dirs\": 0\n}\n";
    let legacy: bonsai::LeanBaseline = serde_json::from_str(text).unwrap();
    let rewritten = serde_json::to_string_pretty(&legacy).unwrap();
    assert!(
        !rewritten.contains("_why") && !rewritten.ends_with('\n'),
        "legacy now keeps notes: this fixture no longer shows #18"
    );
    let mut file = BaselineFile::parse_at(Path::new("b.json"), text).unwrap();
    file.baseline = leanness::baseline_from(&bonsai_arch_model::LeanReport::default());
    let out = file.to_text();
    assert!(out.contains("\"_why\": \"explained\""), "{out}");
    assert!(out.ends_with("}\n"));
}

// ---- SCIP fixtures: #5, #12, #15 ----

/// A SCIP definition (and its enclosing range) at 0-based `line` of a file.
fn define(doc: &mut Document, symbol: &str, name: &str, kind: Kind, line: i32, end: i32) {
    let mut occ = Occurrence::new();
    occ.range = vec![line, 4, 4 + name.len() as i32];
    occ.enclosing_range = vec![line, 0, end, 1];
    occ.symbol = symbol.into();
    occ.symbol_roles = 1;
    doc.occurrences.push(occ);
    let mut info = SymbolInformation::new();
    info.symbol = symbol.into();
    info.display_name = name.into();
    info.kind = kind.into();
    doc.symbols.push(info);
}

fn reference(doc: &mut Document, symbol: &str, line: i32) {
    let mut occ = Occurrence::new();
    occ.range = vec![line, 8, 14];
    occ.symbol = symbol.into();
    doc.occurrences.push(occ);
}

fn write_index(root: &Path, docs: Vec<Document>) {
    let mut index = Index::new();
    index.documents = docs;
    let bytes = protobuf::Message::write_to_bytes(&index).unwrap();
    std::fs::write(root.join("index.scip"), bytes).unwrap();
}

fn doc(path: &str) -> Document {
    let mut d = Document::new();
    d.relative_path = path.into();
    d
}

const LIB: &str = "pub trait Source {\n    fn poll(&self) -> u32;\n}\nfn default_n() -> u32 { 1 }\nfn used_by_test() {}\nfn really_dead() {}\n";
const CFG: &str = "#[derive(Deserialize)]\npub struct Cfg {\n    #[serde(default = \"default_n\")]\n    pub n: u32,\n}\n";

/// #5: trait declarations, `serde(default = \"f\")` targets and test-only helpers were all
/// reported dead. Only the function nothing reaches is dead now.
#[test]
fn blut_05_dead_code_is_reachability_from_roots() {
    let lib = format!("{LIB}{CFG}");
    let dir = repo(&[
        ("Cargo.toml", MANIFEST),
        ("src/lib.rs", &lib),
        ("tests/it.rs", "#[test]\nfn t() {\n    used_by_test();\n}\n"),
    ]);
    let (poll, dn, ubt, dead) = (
        "e#Source#poll().",
        "e#default_n().",
        "e#used_by_test().",
        "e#really_dead().",
    );
    let mut src = doc("src/lib.rs");
    define(&mut src, "e#Source#", "Source", Kind::Interface, 0, 2);
    define(&mut src, poll, "poll", Kind::Method, 1, 1);
    define(&mut src, dn, "default_n", Kind::Function, 3, 3);
    define(&mut src, ubt, "used_by_test", Kind::Function, 4, 4);
    define(&mut src, dead, "really_dead", Kind::Function, 5, 5);
    let mut tests = doc("tests/it.rs");
    define(&mut tests, "e#t().", "t", Kind::Function, 1, 3);
    reference(&mut tests, ubt, 2);
    write_index(dir.path(), vec![src, tests]);

    let graph = bonsai::CodeGraph::from_files(&[dir.path().join("index.scip")]).unwrap();
    let legacy: Vec<&str> = graph
        .dead_symbols(dir.path(), &[])
        .iter()
        .map(|s| s.display.as_str())
        .collect();
    assert!(
        legacy.contains(&"default_n")
            || legacy.contains(&"poll")
            || legacy.contains(&"used_by_test"),
        "legacy now roots these: this fixture no longer shows #5 ({legacy:?})"
    );

    let m = measure(dir.path());
    let dead: Vec<_> = m
        .dead
        .as_ref()
        .unwrap()
        .iter()
        .map(|d| d.name.as_str())
        .collect();
    assert_eq!(dead, ["really_dead"]);
    assert_eq!(m.report.dead_code, Some(1));
}

/// #12: legacy reported a dead-code count for a repository whose second workspace no index
/// covers, and printed "every signal measured". The package is now listed as unmeasured.
#[test]
fn blut_12_unindexed_packages_are_disclosed() {
    let dir = repo(&[
        ("Cargo.toml", MANIFEST),
        ("src/lib.rs", "pub fn api() {}\n"),
        (
            "tools/Cargo.toml",
            "[package]\nname = \"tools\"\nversion = \"0.0.0\"\n",
        ),
        ("tools/src/lib.rs", "fn lost() {}\n"),
    ]);
    let mut src = doc("src/lib.rs");
    define(&mut src, "e#api().", "api", Kind::Function, 0, 0);
    write_index(dir.path(), vec![src]);

    assert!(
        bonsai::lean::dead_code_count(dir.path()).is_some(),
        "legacy now says dead code is unmeasured here: this fixture no longer shows #12"
    );
    let m = measure(dir.path());
    assert_eq!((m.coverage.measured(), m.coverage.total()), (1, 2));
    let unindexed: Vec<_> = m.coverage.unindexed().map(|p| p.name.as_str()).collect();
    assert_eq!(unindexed, ["tools"]);
    let findings = bonsai_arch_rules::health::lean_findings(&m, &[]);
    let unmeasured: Vec<_> = findings
        .iter()
        .filter(|f| f.rule.id == "coverage-unmeasured")
        .collect();
    assert_eq!(unmeasured.len(), 1);
    assert_eq!(unmeasured[0].location.file, "tools");
}

/// #15: a module cycle inside one crate is legal Rust and is not a finding.
#[test]
fn blut_15_intra_crate_cycles_are_not_reported() {
    let dir = repo(&[
        ("Cargo.toml", MANIFEST),
        ("src/lib.rs", "pub mod a;\npub mod b;\n"),
        ("src/a.rs", "pub fn a() { crate::b::b() }\n"),
        ("src/b.rs", "pub fn b() { crate::a::a() }\n"),
    ]);
    let mut a = doc("src/a.rs");
    define(&mut a, "e#a::a().", "a", Kind::Function, 0, 0);
    reference(&mut a, "e#b::b().", 0);
    let mut b = doc("src/b.rs");
    define(&mut b, "e#b::b().", "b", Kind::Function, 0, 0);
    reference(&mut b, "e#a::a().", 0);
    write_index(dir.path(), vec![a, b]);

    let graph = bonsai::CodeGraph::from_files(&[dir.path().join("index.scip")]).unwrap();
    assert_eq!(
        graph.dependency_cycles().len(),
        1,
        "legacy no longer reports intra-crate cycles: this fixture no longer shows #15"
    );
    assert_eq!(measure(dir.path()).cycles, Some(Vec::new()));
}
