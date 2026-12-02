//! The capability tree and the leanness measurement must agree with Bonsai 0.1 on the same
//! file list. Both sides are fed the file list of Bonsai 0.1's walk (which leaves hidden
//! files out), so only the tree, the scan and the analysis are compared, not the walkers.
//!
//! Set `BONSAI_COMPAT_LAMQUANT=<LamQuant checkout>` to also compare on LamQuant itself.

use bonsai_arch_config::Config;
use bonsai_arch_model::{lean, Scan, Tree};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

/// A node as compared: composite, parent, children, dependencies.
type NodeView = (bool, Option<String>, Vec<String>, Vec<String>);

/// Everything compared, taken from one implementation.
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

fn legacy_observed(root: &Path, toml: Option<&str>) -> (Observed, Vec<String>) {
    let cfg = match toml {
        Some(t) => bonsai::Config::from_toml(t).expect("legacy parses"),
        None => bonsai::Config::from_dir(root).expect("legacy derives"),
    };
    let universe: Vec<String> = bonsai::walk::walk(root, &cfg.bonsai.skip)
        .into_iter()
        .filter(|e| !e.is_dir)
        .map(|e| e.rel.to_string_lossy().replace('\\', "/"))
        .collect();
    let tree = cfg.into_tree(Some(root)).expect("legacy builds");
    let scan = bonsai::Scan::run(root, &bonsai::ScanConfig::gate().skipping(&cfg.bonsai.skip));
    let report = bonsai::lean::analyze_from_scan(&tree, &scan);
    let obs = Observed {
        nodes: tree
            .nodes
            .values()
            .map(|n| {
                (
                    n.id.clone(),
                    (
                        n.kind == bonsai::Kind::Composite,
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
    };
    (obs, universe)
}

fn new_observed(root: &Path, toml: Option<&str>, universe: &[String]) -> Observed {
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

fn assert_equivalent(root: &Path, toml: Option<&str>) -> Observed {
    let (legacy, universe) = legacy_observed(root, toml);
    let new = new_observed(root, toml, &universe);
    assert_eq!(new, legacy);
    new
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
    let obs = assert_equivalent(root, Some(toml));
    assert!(obs.empty_dirs.contains(&"emptydir".to_string()));
    assert!(obs.errors.is_empty(), "{:?}", obs.errors);
}

#[test]
fn every_invariant_violation_reads_the_same() {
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
    let obs = assert_equivalent(root, Some(toml));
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
fn a_root_with_a_parent_is_reported_and_measured_the_same() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), &[("a.rs", b"fn a() {}\n")]);
    // Only the error list is compared: the containment cycle makes 0.1 recurse forever in
    // its measurement, which this port deliberately does not.
    let toml =
        "[[node]]\nid = \".\"\nparent = \"loop\"\n\n[[node]]\nid = \"loop\"\nparent = \".\"\n";
    let cfg = bonsai::Config::from_toml(toml).unwrap();
    let legacy = cfg.into_tree(None).unwrap().check();
    let universe = vec!["a.rs".to_string()];
    let new = Tree::build(&Config::parse(toml).unwrap(), &universe).check();
    assert_eq!(new, legacy);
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
    let obs = assert_equivalent(root, Some(toml));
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
    std::os::unix::fs::symlink(root.join("t1"), root.join("link-to-t1")).unwrap();
    let obs = assert_equivalent(root, Some(""));
    assert_eq!(obs.dup_files, 2, "bin and t pairs only: {obs:?}");
}

#[test]
fn skip_list_gitignore_and_hidden_paths_in_the_file_list() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        &[
            ("src/a.rs", b"same\n"),
            ("vendor/a.rs", b"same\n"),
            ("vendor/deep/b.rs", b"same\n"),
            ("gen/out.rs", b"same\n"),
            (".hidden/h.rs", b"same\n"),
            (".gitignore", b"gen/\n"),
            ("keep/k.rs", b"same\n"),
        ],
    );
    let toml = "[bonsai]\nskip = [\"vendor\"]\n";
    let obs = assert_equivalent(root, Some(toml));
    // Only src/a.rs and keep/k.rs: vendor is skipped, gen is ignored, hidden paths are
    // outside 0.1's walk.
    assert_eq!(obs.files, 2, "{obs:?}");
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
    let obs = assert_equivalent(root, None);
    assert_eq!(obs.composites, 3);
}

#[test]
fn lamquant_when_available() {
    let Ok(path) = std::env::var("BONSAI_COMPAT_LAMQUANT") else {
        eprintln!("BONSAI_COMPAT_LAMQUANT not set; skipping the LamQuant comparison");
        return;
    };
    let root = Path::new(&path);
    let toml = fs::read_to_string(root.join("bonsai.toml")).expect("LamQuant has bonsai.toml");
    let obs = assert_equivalent(root, Some(&toml));
    eprintln!(
        "LamQuant: files={} composites={} empty_dirs={} dup_files={} mirrors={} max_depth={} score={:.6} tree_errors={}",
        obs.files,
        obs.composites,
        obs.empty_dirs.len(),
        obs.dup_files,
        obs.mirrors,
        obs.max_depth,
        f64::from_bits(obs.score_bits),
        obs.errors.len()
    );
}
