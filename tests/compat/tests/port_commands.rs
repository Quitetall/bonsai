#![cfg(unix)]
//! The commands ported to the 1.0 CLI (`init`, `tree`, `stat`, `docs`, `ffi`, `index`, `hook`,
//! `diff`, `apply`) against the legacy binary: the same fixture repository, run through both,
//! must print the same thing and exit the same way. The 1.0 CLI reports "Bonsai could not
//! run" as exit 2 where legacy exited 1; those cases compare the failure, not the code.

use bonsai_compat::{legacy_bin, next_bin, Repo, Run};

/// Two copies of one repository: the legacy binary runs in the first, the 1.0 CLI in the
/// second.
fn pair(setup: impl Fn(&Repo)) -> (Repo, Repo) {
    let (a, b) = (Repo::new(), Repo::new());
    setup(&a);
    setup(&b);
    (a, b)
}

fn legacy(repo: &Repo, args: &[&str]) -> Run {
    repo.run_bin(&legacy_bin(), args)
}

fn next(repo: &Repo, args: &[&str]) -> Run {
    repo.run_bin(&next_bin(), args)
}

/// Runs `args` through both binaries and asserts identical stdout and exit code.
fn same(setup: impl Fn(&Repo), args: &[&str]) -> String {
    let (a, b) = pair(setup);
    let (old, new) = (legacy(&a, args), next(&b, args));
    assert_eq!(
        old.code, new.code,
        "exit code of {args:?}\n{old:?}\n{new:?}"
    );
    assert_eq!(old.stdout, new.stdout, "stdout of {args:?}");
    old.stdout
}

fn layout(repo: &Repo) {
    repo.write("README.md", "# top\n")
        .write("src/main.rs", "fn main() {}\nfn a() {}\n")
        .write("src/util/mod.rs", "pub fn u() {}\n")
        .write("src/util/more.py", "x = 1\ny = 2\n")
        .write("tools/gen.py", "print(1)\n")
        .write("docs/guide/intro.md", "intro\nmore\n")
        .write("docs/index.md", "index\n")
        .write("data/blob.txt", "a\nb\nc\nd\n");
}

#[test]
fn tree_matches_on_a_derived_tree() {
    for args in [
        vec!["tree"],
        vec!["tree", "--files"],
        vec!["tree", "--depth", "1"],
        vec!["tree", "--files", "--depth", "2"],
    ] {
        let out = same(layout, &args);
        assert!(out.contains("▸ src"), "{out}");
    }
}

#[test]
fn stat_matches_on_a_derived_tree() {
    let out = same(layout, &["stat"]);
    assert!(out.contains("cplx%"), "{out}");
    same(layout, &["stat", "--top", "2"]);
}

/// `bonsai.toml` as legacy `init` writes it, minus the one skip entry 1.0 dropped.
fn normalized(toml: &str) -> String {
    toml.lines()
        .filter(|l| l.trim() != "\"graphify-out\",")
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn init_writes_the_same_file() {
    for args in [
        vec!["init"],
        vec!["init", "--skip", "data", "--skip", "tools"],
    ] {
        let (a, b) = pair(layout);
        let (old, new) = (legacy(&a, &args), next(&b, &args));
        assert_eq!((old.code, &old.stdout), (new.code, &new.stdout), "{args:?}");
        let (old_text, new_text) = (
            std::fs::read_to_string(a.path().join("bonsai.toml")).unwrap(),
            std::fs::read_to_string(b.path().join("bonsai.toml")).unwrap(),
        );
        assert_eq!(normalized(&old_text), normalized(&new_text), "{args:?}");
        assert!(new_text.contains("id = \"docs/guide\""), "{new_text}");
    }
}

#[test]
fn init_refuses_to_overwrite_without_force() {
    let (a, b) = pair(layout);
    legacy(&a, &["init"]);
    next(&b, &["init"]);
    let before = std::fs::read(b.path().join("bonsai.toml")).unwrap();
    let (old, new) = (legacy(&a, &["init"]), next(&b, &["init"]));
    assert_eq!(old.code, Some(1));
    assert_eq!(new.code, Some(2), "1.0: Bonsai could not run");
    assert!(old
        .stderr
        .contains("already exists (pass --force to overwrite)"));
    assert!(new
        .stderr
        .contains("already exists (pass --force to overwrite)"));
    assert_eq!(std::fs::read(b.path().join("bonsai.toml")).unwrap(), before);
    assert_eq!(next(&b, &["init", "--force"]).code, Some(0));
}

#[test]
fn init_max_depth_leaves_out_deep_directories() {
    let repo = Repo::new();
    layout(&repo);
    assert_eq!(next(&repo, &["init", "--max-depth", "1"]).code, Some(0));
    let text = std::fs::read_to_string(repo.path().join("bonsai.toml")).unwrap();
    assert!(text.contains("id = \"docs\""), "{text}");
    assert!(!text.contains("id = \"docs/guide\""), "{text}");
    assert!(text.contains("max_init_depth = 1"), "{text}");
}

#[test]
fn tree_and_stat_match_on_a_configured_tree() {
    let setup = |repo: &Repo| {
        layout(repo);
        repo.write(
            "bonsai.toml",
            "[bonsai]\nroot = \".\"\n\n[[node]]\nid = \"src\"\nkind = \"composite\"\nparent = \".\"\n[node.facets]\nlanguage = \"rust\"\n\n[[node]]\nid = \"docs\"\nplane = \"docs\"\nparent = \".\"\n",
        );
    };
    same(setup, &["tree", "--files"]);
    same(setup, &["stat"]);
}

#[test]
fn tree_and_stat_match_after_init() {
    let setup = |repo: &Repo| {
        layout(repo);
        let init = legacy(repo, &["init"]);
        assert_eq!(init.code, Some(0));
    };
    same(setup, &["tree", "--files"]);
    same(setup, &["stat"]);
}

#[test]
fn docs_runs_the_configured_command() {
    let setup = |repo: &Repo| {
        repo.write("bonsai.toml", "[docs]\ncompose = \"echo composed\"\n");
    };
    let out = same(setup, &["docs"]);
    assert_eq!(out, "bonsai docs: echo composed\ncomposed\n");
}

#[test]
fn docs_without_a_compose_command_is_an_error() {
    let repo = Repo::new();
    let (old, new) = (legacy(&repo, &["docs"]), next(&repo, &["docs"]));
    assert_eq!((old.code, new.code), (Some(1), Some(2)));
    for run in [&old, &new] {
        assert!(run
            .stderr
            .contains("no [docs] compose command in bonsai.toml"));
    }
    repo.write("bonsai.toml", "[docs]\ncompose = \"false\"\n");
    let (old, new) = (legacy(&repo, &["docs"]), next(&repo, &["docs"]));
    assert_eq!((old.code, new.code), (Some(1), Some(2)));
    assert_eq!(old.stdout, new.stdout);
}

#[test]
fn ffi_prints_the_same_edges() {
    let setup = |repo: &Repo| {
        repo.write(
            "rust/lib.rs",
            "#[pyfunction]\nfn encode(x: i32) -> i32 { x }\n\n#[pyo3(name = \"decode_fast\")]\n#[pyfunction]\nfn decode(x: i32) -> i32 { x }\n\n#[pyclass]\nstruct Codec;\n\n#[pymodule]\nfn lamquant_lml(m: &PyModule) -> PyResult<()> { Ok(()) }\n",
        )
        .write(
            "py/train.py",
            "import os\nfrom lamquant_lml import encode, decode_fast\nimport lamquant_lml\n",
        )
        .write("py/eval.py", "from pkg.lamquant_lml import Codec as C\nimport numpy as np\n");
    };
    let out = same(setup, &["ffi"]);
    assert!(
        out.contains("4 PyO3 exports (1 module(s)), 5 Python imports, 3 stitched edge(s)"),
        "{out}"
    );
    assert!(
        out.contains("py/train.py:2  imports [encode, decode_fast]"),
        "{out}"
    );
}

#[test]
fn ffi_without_a_boundary_says_so() {
    let out = same(layout, &["ffi"]);
    assert!(out.contains("(no FFI boundary found"), "{out}");
}

#[test]
fn index_prints_the_same_statistics() {
    let setup = |repo: &Repo| {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/layered");
        for rel in [
            "Cargo.toml",
            "index.scip",
            "src/lib.rs",
            "src/core/helper.rs",
            "src/core/mod.rs",
            "src/app/mod.rs",
        ] {
            repo.write(rel, std::fs::read(src.join(rel)).unwrap());
        }
    };
    let out = same(setup, &["index"]);
    assert!(out.contains("symbols across"), "{out}");
    assert!(out.contains("top fan-in symbols:"), "{out}");
    same(setup, &["index", "--scip", "index.scip"]);
}

#[test]
fn index_without_an_index_is_an_error() {
    let repo = Repo::new();
    let (old, new) = (legacy(&repo, &["index"]), next(&repo, &["index"]));
    assert_eq!((old.code, new.code), (Some(1), Some(2)));
    assert!(new.stderr.contains("no *.scip index under"));
}

fn hook_path(repo: &Repo) -> std::path::PathBuf {
    repo.path().join(".git/hooks/pre-commit")
}

#[test]
fn hook_installs_into_an_empty_hooks_dir_like_legacy() {
    let (a, b) = pair(|_| {});
    let (old, new) = (legacy(&a, &["hook"]), next(&b, &["hook", "install"]));
    assert_eq!(old.code, Some(0));
    assert_eq!(new.code, Some(0));
    let text = std::fs::read_to_string(hook_path(&b)).unwrap();
    // 1.0 adds `--quiet` so a clean commit prints nothing; otherwise the hook is legacy's.
    let legacy_text = std::fs::read_to_string(hook_path(&a)).unwrap();
    assert_eq!(
        text,
        legacy_text.replace("check --staged --root", "check --staged --quiet --root")
    );
    assert_ne!(text, legacy_text);
    assert!(text.starts_with("#!/bin/sh\n"));
    assert!(
        text.contains("bonsai check --staged --quiet --root \"$(git rev-parse --show-toplevel)\"")
    );
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        std::fs::metadata(hook_path(&b))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o755
    );
    // idempotent
    let again = next(&b, &["hook", "install"]);
    assert!(again.stdout.contains("already installed"));
    assert_eq!(std::fs::read_to_string(hook_path(&b)).unwrap(), text);
}

#[test]
fn a_hook_legacy_installed_is_recognised_and_removed() {
    let original = "#!/bin/sh\necho mine\n";
    let repo = Repo::new();
    repo.write(".git/hooks/pre-commit", original);
    legacy(&repo, &["hook", "install"]);
    let status = next(&repo, &["hook", "status"]);
    assert!(
        status.stdout.starts_with("bonsai hook: INSTALLED at"),
        "{status:?}"
    );
    next(&repo, &["hook", "uninstall"]);
    assert_eq!(std::fs::read_to_string(hook_path(&repo)).unwrap(), original);
}

#[test]
fn hook_composes_into_an_existing_hook_and_uninstall_restores_it() {
    for original in [
        "#!/bin/sh\necho mine\n",
        "#!/bin/sh\necho no trailing newline",
        "#!/usr/bin/env bash\nset -e\n\nrun-tests\n",
    ] {
        let (a, b) = pair(|repo| {
            repo.write(".git/hooks/pre-commit", original);
        });
        legacy(&a, &["hook", "install"]);
        let new = next(&b, &["hook", "install"]);
        assert!(
            new.stdout.contains("appended the gate to your existing"),
            "{new:?}"
        );
        let composed = std::fs::read_to_string(hook_path(&b)).unwrap();
        assert_eq!(
            composed,
            std::fs::read_to_string(hook_path(&a))
                .unwrap()
                .replace("check --staged --root", "check --staged --quiet --root")
        );
        assert!(composed.starts_with(original.trim_end_matches('\n')));
        let status = next(&b, &["hook", "status"]);
        assert!(
            status.stdout.starts_with("bonsai hook: INSTALLED at"),
            "{status:?}"
        );

        let removed = next(&b, &["hook", "uninstall"]);
        assert!(
            removed.stdout.contains("removed the bonsai block from"),
            "{removed:?}"
        );
        legacy(&a, &["hook", "uninstall"]);
        let restored = std::fs::read(hook_path(&b)).unwrap();
        assert_eq!(restored, std::fs::read(hook_path(&a)).unwrap());
        // byte for byte, up to the one newline the composer guarantees
        let mut want = original.to_string();
        if !want.ends_with('\n') {
            want.push('\n');
        }
        assert_eq!(restored, want.as_bytes());
    }
}

#[test]
fn hook_uninstall_removes_a_hook_that_was_entirely_ours() {
    let repo = Repo::new();
    next(&repo, &["hook", "install"]);
    let out = next(&repo, &["hook", "uninstall"]);
    assert!(out.stdout.contains("bonsai hook: removed"), "{out:?}");
    assert!(!hook_path(&repo).exists());
    let again = next(&repo, &["hook", "uninstall"]);
    assert_eq!(
        again.stdout,
        "bonsai hook: nothing to remove (no bonsai-managed hook).\n"
    );
}

#[test]
fn hook_status_matches_in_every_state() {
    for state in [None, Some("#!/bin/sh\necho mine\n"), Some("ours")] {
        let setup = |repo: &Repo| match state {
            Some("ours") => {
                legacy(repo, &["hook", "install"]);
            }
            Some(text) => {
                repo.write(".git/hooks/pre-commit", text);
            }
            None => {}
        };
        let (a, b) = pair(setup);
        let (old, new) = (
            legacy(&a, &["hook", "status"]),
            next(&b, &["hook", "status"]),
        );
        assert_eq!(old.code, new.code);
        // the repositories differ only in their temporary path
        let strip = |run: &Run, repo: &Repo| {
            run.stdout
                .replace(&repo.path().display().to_string(), "<repo>")
        };
        assert_eq!(strip(&old, &a), strip(&new, &b), "{state:?}");
    }
}

#[test]
fn hook_outside_a_repository_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let out = std::process::Command::new(next_bin())
        .args(["hook", "status", "--root"])
        .arg(dir.path())
        .env("GIT_CEILING_DIRECTORIES", dir.path().parent().unwrap())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("not a git repository"));
}

#[test]
fn diff_and_apply_delegate_to_move() {
    let repo = Repo::from_fixture("layered");
    repo.commit("fixture");
    let moved = next(&repo, &["move", "src/core/helper.rs", "src/core/aid.rs"]);
    let diff = next(&repo, &["diff", "src/core/helper.rs", "src/core/aid.rs"]);
    assert_eq!(diff.code, moved.code, "{diff:?}\n{moved:?}");
    assert_eq!(diff.stdout, moved.stdout);
    assert!(
        diff.stderr
            .contains("`diff` is deprecated; use `bonsai move"),
        "{diff:?}"
    );
    let apply = next(&repo, &["apply", "src/core/helper.rs", "src/core/aid.rs"]);
    assert_eq!(apply.stdout, moved.stdout);
    assert!(apply.stderr.contains("`apply` is deprecated"), "{apply:?}");
    assert!(
        repo.path().join("src/core/helper.rs").exists(),
        "dry run moved a file"
    );
}
