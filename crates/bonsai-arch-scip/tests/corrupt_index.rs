//! A corrupt index is reported as an error naming the file.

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
