//! The graph must match Bonsai 0.x's on the same index. Set `BONSAI_COMPAT_SCIP=<index>` to
//! also compare a real repository's index.

use std::path::{Path, PathBuf};

fn compare(path: &Path) {
    let ours = bonsai_arch_scip::load(&[path.to_path_buf()]).unwrap();
    let theirs = bonsai::scip::CodeGraph::from_file(path).unwrap();
    assert_eq!(ours.file_deps, theirs.file_deps, "file graph");
    assert_eq!(ours.refs, theirs.refs, "symbol references");
    assert_eq!(ours.cycles(), theirs.dependency_cycles(), "cycles");
    let ours: Vec<_> = ours
        .misplacements()
        .into_iter()
        .map(|m| (m.file, m.current_dir, m.suggested_dir, m.dependents))
        .collect();
    let theirs: Vec<_> = theirs
        .misplacements()
        .into_iter()
        .map(|m| (m.file, m.current_dir, m.suggested_dir, m.dependents))
        .collect();
    assert_eq!(ours, theirs, "misplacements");
}

#[test]
fn layered_fixture_matches() {
    compare(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/compat/fixtures/layered/index.scip"),
    );
}

#[test]
fn real_index_matches() {
    let Some(path) = std::env::var_os("BONSAI_COMPAT_SCIP").map(PathBuf::from) else {
        eprintln!("BONSAI_COMPAT_SCIP unset: skipping a real index");
        return;
    };
    compare(&path);
}

#[test]
fn corrupt_index_is_an_error() {
    let dir = std::env::temp_dir().join(format!("bonsai-scip-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let bad = dir.join("bad.scip");
    std::fs::write(&bad, b"\xff\xff not protobuf").unwrap();
    let err = bonsai_arch_scip::load(std::slice::from_ref(&bad)).unwrap_err();
    assert_eq!(err.path, bad);
    std::fs::remove_dir_all(dir).unwrap();
}
