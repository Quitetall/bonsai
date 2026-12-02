//! `bonsai check --quiet`: silent on a pass (exempted findings included), only the violations
//! on a failure, with the same exit codes as the plain text output.

use std::path::Path;
use std::process::Command;

/// Two files in `src/` against a one-file ceiling: a `conformance-size` violation, or with
/// `allow`, an exempted finding that is reported but passes.
fn repo(allow: bool) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let allow = if allow {
        "allow = [\"conformance-size\"]\n"
    } else {
        ""
    };
    let files = [
        (
            "bonsai.toml",
            format!("[rules]\nmax_files_per_dir = 1\n{allow}"),
        ),
        ("src/a.txt", "a\n".to_string()),
        ("src/b.txt", "b\n".to_string()),
    ];
    for (path, text) in files {
        let p = dir.path().join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    dir
}

fn check(root: &Path, extra: &[&str]) -> (String, String, i32) {
    let out = Command::new(env!("CARGO_BIN_EXE_bonsai"))
        .arg("check")
        .args(extra)
        .arg("--root")
        .arg(root)
        .output()
        .unwrap();
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
        out.status.code().unwrap(),
    )
}

#[test]
fn a_pass_prints_nothing() {
    let dir = repo(true);
    let (out, err, code) = check(dir.path(), &[]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(
        out.contains("exempted [conformance-size]") && out.contains("bonsai check: OK"),
        "{out}"
    );
    assert_eq!(
        check(dir.path(), &["--quiet"]),
        (String::new(), String::new(), 0)
    );
}

#[test]
fn a_failure_prints_only_the_violations() {
    let dir = repo(false);
    let (out, err, code) = check(dir.path(), &["--quiet"]);
    assert_eq!(code, 1);
    assert_eq!(out, "", "the summary stays silent");
    assert!(
        err.starts_with("Error: bonsai check: 1 violation(s)"),
        "{err}"
    );
    assert!(err.contains("[conformance-size]"), "{err}");
    let (_, plain_err, plain_code) = check(dir.path(), &[]);
    assert_eq!((plain_err, plain_code), (err, code));
}
