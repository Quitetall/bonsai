//! The capability tree and the leanness measurement on small fixture repositories. Each test
//! passes the file list explicitly, so only the tree, the scan and the analysis are exercised,
//! not the walker.

use bonsai_arch_config::Config;
use bonsai_arch_model::{lean, Scan, Tree};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

/// A node as observed: composite, parent, children, dependencies.
type NodeView = (bool, Option<String>, Vec<String>, Vec<String>);

/// Everything observed from one tree and scan.
#[derive(Debug, PartialEq)]
struct Observed {
    nodes: BTreeMap<String, NodeView>,
    errors: Vec<String>,
    files: usize,
    composites: usize,
    empty_dirs: Vec<String>,
    dup_groups: Vec<(Vec<String>, usize)>,
    dup_files: usize,
    mirrors: usize,
    max_depth: usize,
    score_bits: u64,
}

fn observe(root: &Path, toml: Option<&str>, universe: &[String]) -> Observed {
    let tree = match toml {
        Some(t) => Tree::build(&Config::parse(t).expect("new parses"), universe),
        None => Tree::build_derived(&Config::default(), universe),
    };
    let scan = Scan::run(root, universe);
    let report = lean::analyze(&tree, &scan, &[]);
    Observed {
        nodes: tree
            .nodes
            .values()
            .map(|n| {
                (
                    n.id.clone(),
                    (
                        n.kind == bonsai_arch_model::Kind::Composite,
                        n.parent.clone(),
                        n.children.clone(),
                        n.depends_on.clone(),
                    ),
                )
            })
            .collect(),
        errors: tree.check(),
        files: report.files,
        composites: report.composites,
        empty_dirs: report.empty_dirs.clone(),
        dup_groups: report
            .dup_groups
            .iter()
            .map(|g| (g.files.clone(), g.loc))
            .collect(),
        dup_files: report.dup_files(),
        mirrors: report.cross_repo_mirrors,
        max_depth: report.max_depth,
        score_bits: report.score().to_bits(),
    }
}

fn files(paths: &[&str]) -> Vec<String> {
    paths.iter().map(|p| p.to_string()).collect()
}

fn write(root: &Path, files: &[(&str, &[u8])]) {
    for (path, bytes) in files {
        let p = root.join(path);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, bytes).unwrap();
    }
}

#[test]
fn declared_nodes_with_authored_parents_and_empty_directories() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        &[
            ("README.md", b"# r\n"),
            ("src/a.rs", b"fn a() {}\n"),
            ("src/deep/er/b.rs", b"fn b() {}\n"),
            ("docs/x.md", b"x\n"),
        ],
    );
    fs::create_dir_all(root.join("emptydir")).unwrap();
    let toml = r#"
[[node]]
id = "src"
parent = "."

[[node]]
id = "feature"
parent = "src"
depends_on = ["src"]

[[node]]
id = "ghost-dir"
kind = "composite"

[[node]]
id = "emptydir"
kind = "composite"

[[node]]
id = "docs/x.md"
kind = "atom"
parent = "feature"
"#;
    let universe = files(&["README.md", "src/a.rs", "src/deep/er/b.rs", "docs/x.md"]);
    let obs = observe(root, Some(toml), &universe);
    assert!(obs.empty_dirs.contains(&"emptydir".to_string()));
    assert!(obs.errors.is_empty(), "{:?}", obs.errors);
}

#[test]
fn every_invariant_violation_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, &[("a/f.rs", b"fn f() {}\n")]);
    let toml = r#"
[[node]]
id = "orphan"
parent = "missing"

[[node]]
id = "x"
parent = "y"
depends_on = ["nowhere", "y"]

[[node]]
id = "y"
parent = "x"
depends_on = ["x"]
"#;
    let obs = observe(root, Some(toml), &files(&["a/f.rs"]));
    for needle in [
        "parent 'missing' missing",
        "containment cycle",
        "depends_on 'nowhere' missing",
        "dependency cycle: x -> y -> x",
    ] {
        assert!(
            obs.errors.iter().any(|e| e.contains(needle)),
            "{needle} in {:?}",
            obs.errors
        );
    }
}

#[test]
fn a_root_with_a_parent_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), &[("a.rs", b"fn a() {}\n")]);
    // Only the error list is checked: a containment cycle is not measured.
    let toml =
        "[[node]]\nid = \".\"\nparent = \"loop\"\n\n[[node]]\nid = \"loop\"\nparent = \".\"\n";
    let universe = vec!["a.rs".to_string()];
    let new = Tree::build(&Config::parse(toml).unwrap(), &universe).check();
    assert!(new.iter().any(|e| e.contains("must have no parent")));
}

#[test]
fn duplicates_within_and_across_nested_repositories() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let lic: &[u8] = b"MIT License\nline two\nline three\n";
    write(
        root,
        &[
            ("LICENSE", lic),
            ("a/LICENSE", lic),
            ("a/copy/LICENSE", lic),
            ("sub/LICENSE", lic),
            ("sub/x/LICENSE", lic),
            ("sub/inner/LICENSE", lic),
            ("sub/inner/more/LICENSE", lic),
            ("mod/LICENSE", lic),
            ("only-sub/one.rs", b"unique one\n"),
            ("only-sub/two.rs", b"unique one\n"),
        ],
    );
    fs::create_dir_all(root.join("sub/.git")).unwrap();
    fs::create_dir_all(root.join("sub/inner/.git")).unwrap();
    fs::write(root.join("mod/.git"), "gitdir: ../.git/modules/mod\n").unwrap();
    fs::create_dir_all(root.join("only-sub/.git")).unwrap();
    let toml = "[bonsai]\nroot = \".\"\n";
    let universe = files(&[
        "LICENSE",
        "a/LICENSE",
        "a/copy/LICENSE",
        "sub/LICENSE",
        "sub/x/LICENSE",
        "sub/inner/LICENSE",
        "sub/inner/more/LICENSE",
        "mod/LICENSE",
        "only-sub/one.rs",
        "only-sub/two.rs",
    ]);
    let obs = observe(root, Some(toml), &universe);
    assert!(obs.mirrors >= 1, "{obs:?}");
    assert!(obs.dup_files >= 3, "{obs:?}");
}

#[test]
fn binary_empty_oversized_unterminated_and_linked_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let big = vec![b'x'; 2_000_001];
    let big2 = big.clone();
    write(
        root,
        &[
            ("bin1", &[0u8, 159, 146, 150, 0]),
            ("bin2", &[0u8, 159, 146, 150, 0]),
            ("e1", b""),
            ("e2", b""),
            ("big1", &big),
            ("big2", &big2),
            ("t1", b"no newline"),
            ("t2", b"no newline"),
            ("nl", b"\n\n\n"),
            ("target-like/ok", b"ok\n"),
        ],
    );
    let universe = files(&[
        "bin1",
        "bin2",
        "e1",
        "e2",
        "big1",
        "big2",
        "t1",
        "t2",
        "nl",
        "target-like/ok",
    ]);
    let obs = observe(root, Some(""), &universe);
    assert_eq!(obs.dup_files, 2, "bin and t pairs only: {obs:?}");
}

#[test]
fn a_repository_without_bonsai_toml_derives_a_node_per_directory() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        &[
            ("a/b/c.rs", b"dup\n"),
            ("a/d.rs", b"dup\n"),
            ("e.rs", b"other\n"),
        ],
    );
    let universe = files(&["a/b/c.rs", "a/d.rs", "e.rs"]);
    let obs = observe(root, None, &universe);
    assert_eq!(obs.composites, 3);
}
