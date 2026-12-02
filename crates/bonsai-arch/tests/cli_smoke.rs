//! The binary starts and reports its version. Also makes `cargo test --workspace` build
//! `bonsai-next`, which the compatibility harness runs.

use std::process::Command;

#[test]
fn version_is_printed() {
    let out = Command::new(env!("CARGO_BIN_EXE_bonsai-next"))
        .arg("--version")
        .output()
        .expect("run bonsai-next");
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(text.trim(), format!("bonsai {}", env!("CARGO_PKG_VERSION")));
}

#[test]
fn unknown_command_is_a_usage_error() {
    let out = Command::new(env!("CARGO_BIN_EXE_bonsai-next"))
        .arg("no-such-command")
        .output()
        .expect("run bonsai-next");
    assert_eq!(out.status.code(), Some(2));
}
