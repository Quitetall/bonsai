//! Throwaway git repositories for the refactor tests. Nothing here touches a real checkout.

#![allow(dead_code)]

use bonsai_arch_refactor::{LspMode, MoveOptions, VerifySpec};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Once;

static INIT: Once = Once::new();

/// Where fixture repositories and their shared build directory live: `BONSAI_TEST_SCRATCH`,
/// else a directory under the system temp dir.
pub fn scratch() -> PathBuf {
    std::env::var_os("BONSAI_TEST_SCRATCH")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("bonsai-refactor-tests"))
}

/// Shares one cargo target directory between every fixture so each does not recompile std shims.
pub fn init() {
    INIT.call_once(|| {
        if std::env::var_os("CARGO_TARGET_DIR").is_none() {
            std::env::set_var("CARGO_TARGET_DIR", scratch().join("fixture-target"));
        }
        // The fixtures must build with whatever flags the outer build exports, but their own
        // warnings are not under test.
        std::env::set_var("RUSTFLAGS", "");
        std::env::set_var("CARGO_ENCODED_RUSTFLAGS", "");
    });
}

/// A temporary git repository with one commit.
pub struct Repo {
    pub dir: tempfile::TempDir,
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

impl Repo {
    pub fn new(files: &[(&str, &str)]) -> Repo {
        init();
        let base = scratch();
        std::fs::create_dir_all(&base).unwrap();
        let dir = tempfile::Builder::new()
            .prefix("repo-")
            .tempdir_in(&base)
            .unwrap();
        let repo = Repo { dir };
        repo.write(".gitignore", "target/\nCargo.lock\n__pycache__/\n");
        for (path, text) in files {
            repo.write(path, text);
        }
        git(repo.root(), &["init", "-q", "-b", "main"]);
        git(repo.root(), &["add", "-A"]);
        git(repo.root(), &["commit", "-q", "-m", "fixture"]);
        repo
    }

    pub fn root(&self) -> &Path {
        self.dir.path()
    }

    pub fn write(&self, rel: &str, text: &str) {
        let path = self.root().join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    pub fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.root().join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
    }

    pub fn exists(&self, rel: &str) -> bool {
        self.root().join(rel).exists()
    }

    pub fn status(&self) -> String {
        git(
            self.root(),
            &["status", "--porcelain", "--untracked-files=all"],
        )
    }

    /// BLAKE3 of every file outside `.git` and build output.
    pub fn hashes(&self) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        let mut stack = vec![self.root().to_path_buf()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap() {
                let p = e.unwrap().path();
                let name = p.file_name().unwrap().to_string_lossy().into_owned();
                if matches!(
                    name.as_str(),
                    ".git" | "target" | "__pycache__" | "Cargo.lock"
                ) {
                    continue;
                }
                if p.is_dir() {
                    stack.push(p);
                } else {
                    let rel = p
                        .strip_prefix(self.root())
                        .unwrap()
                        .to_string_lossy()
                        .into_owned();
                    out.insert(
                        rel,
                        blake3::hash(&std::fs::read(&p).unwrap())
                            .to_hex()
                            .to_string(),
                    );
                }
            }
        }
        out
    }
}

/// Options for fixtures: no language server unless a test asks for one.
pub fn options() -> MoveOptions {
    init();
    MoveOptions {
        lsp: LspMode::Off,
        ..MoveOptions::default()
    }
}

/// As [`options`], with the default verify replaced by a shell command.
pub fn options_verifying(cmd: &str) -> MoveOptions {
    let mut o = options();
    o.txn.verify = VerifySpec::Shell(cmd.to_string());
    o
}

/// A Rust package `engine` with a private-to-crate `trust` module, plus a second package
/// `types` whose own `crate::trust` paths must never change.
pub fn engine_files() -> Vec<(&'static str, &'static str)> {
    vec![
        ("engine/Cargo.toml", "[package]\nname = \"engine\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
        (
            "engine/src/lib.rs",
            "pub mod core;\npub(crate) mod sla;\npub(crate) mod trust;\n\nuse self::trust::score;\n\npub fn run() -> u32 {\n    score() + crate::sla::sla() + core::base()\n}\n",
        ),
        (
            "engine/src/trust.rs",
            "//! Trust.\npub(crate) fn score() -> u32 {\n    super::core::base() + 1\n}\n",
        ),
        (
            "engine/src/sla.rs",
            "use crate::{core::base, trust::score};\n\npub(crate) fn sla() -> u32 {\n    score() + base()\n}\n",
        ),
        ("engine/src/core/mod.rs", "pub fn base() -> u32 {\n    1\n}\n"),
        (
            "types/Cargo.toml",
            "[package]\nname = \"types\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        (
            "types/src/lib.rs",
            "pub mod trust;\n\npub fn f() -> u32 {\n    crate::trust::g()\n}\n",
        ),
        ("types/src/trust.rs", "pub fn g() -> u32 {\n    7\n}\n"),
    ]
}
