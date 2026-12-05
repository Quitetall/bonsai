#![cfg(unix)]
//! The `init`, `tree`, `stat`, `docs`, `ffi`, `index`, `hook`, `diff` and `apply` commands of
//! the 1.0 CLI on small fixture repositories: exit codes, key output lines and the files they
//! write. "Bonsai could not run" is exit 2.

use bonsai_compat::{next_bin, Repo, Run};

fn next(repo: &Repo, args: &[&str]) -> Run {
    repo.run_bin(&next_bin(), args)
}

/// Runs `args` in a repository prepared by `setup`, asserts exit 0, and returns stdout.
fn ok(setup: impl Fn(&Repo), args: &[&str]) -> String {
    let repo = Repo::new();
    setup(&repo);
    let run = next(&repo, args);
    assert_eq!(run.code, Some(0), "{args:?}\n{run:?}");
    run.stdout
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
fn tree_prints_a_derived_tree() {
    for args in [
        vec!["tree"],
        vec!["tree", "--files"],
        vec!["tree", "--depth", "1"],
        vec!["tree", "--files", "--depth", "2"],
    ] {
        let out = ok(layout, &args);
        assert!(out.contains("▸ src"), "{args:?}: {out}");
    }
    let deep = ok(layout, &["tree", "--files"]);
    assert!(deep.contains("main.rs"), "{deep}");
    let shallow = ok(layout, &["tree", "--depth", "1"]);
    assert!(!shallow.contains("guide"), "{shallow}");
}

#[test]
fn stat_prints_a_derived_tree() {
    let out = ok(layout, &["stat"]);
    assert!(out.contains("cplx%"), "{out}");
    ok(layout, &["stat", "--top", "2"]);
}

#[test]
fn init_writes_bonsai_toml() {
    for args in [
        vec!["init"],
        vec!["init", "--skip", "data", "--skip", "tools"],
    ] {
        let repo = Repo::new();
        layout(&repo);
        let run = next(&repo, &args);
        assert_eq!(run.code, Some(0), "{args:?}\n{run:?}");
        let text = std::fs::read_to_string(repo.path().join("bonsai.toml")).unwrap();
        assert!(text.contains("id = \"docs/guide\""), "{args:?}: {text}");
        assert!(text.contains("root = \".\""), "{text}");
        assert!(!text.contains("graphify-out"), "{text}");
        if args.len() > 1 {
            assert!(
                text.contains("\"data\"") && text.contains("\"tools\""),
                "{text}"
            );
        }
    }
}

#[test]
fn init_refuses_to_overwrite_without_force() {
    let repo = Repo::new();
    layout(&repo);
    next(&repo, &["init"]);
    let before = std::fs::read(repo.path().join("bonsai.toml")).unwrap();
    let again = next(&repo, &["init"]);
    assert_eq!(again.code, Some(2), "Bonsai could not run");
    assert!(again
        .stderr
        .contains("already exists (pass --force to overwrite)"));
    assert_eq!(
        std::fs::read(repo.path().join("bonsai.toml")).unwrap(),
        before
    );
    assert_eq!(next(&repo, &["init", "--force"]).code, Some(0));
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
fn tree_and_stat_on_a_configured_tree() {
    let setup = |repo: &Repo| {
        layout(repo);
        repo.write(
            "bonsai.toml",
            "[bonsai]\nroot = \".\"\n\n[[node]]\nid = \"src\"\nkind = \"composite\"\nparent = \".\"\n[node.facets]\nlanguage = \"rust\"\n\n[[node]]\nid = \"docs\"\nplane = \"docs\"\nparent = \".\"\n",
        );
    };
    let tree = ok(setup, &["tree", "--files"]);
    assert!(tree.contains("▸ src"), "{tree}");
    assert!(tree.contains("▸ docs"), "{tree}");
    assert!(ok(setup, &["stat"]).contains("cplx%"));
}

#[test]
fn tree_and_stat_after_init() {
    let setup = |repo: &Repo| {
        layout(repo);
        let init = next(repo, &["init"]);
        assert_eq!(init.code, Some(0));
    };
    let tree = ok(setup, &["tree", "--files"]);
    assert!(tree.contains("▸ guide"), "{tree}");
    assert!(ok(setup, &["stat"]).contains("cplx%"));
}

#[test]
fn docs_runs_the_configured_command() {
    let setup = |repo: &Repo| {
        repo.write("bonsai.toml", "[docs]\ncompose = \"echo composed\"\n");
    };
    let out = ok(setup, &["docs"]);
    assert_eq!(out, "bonsai docs: echo composed\ncomposed\n");
}

#[test]
fn docs_without_a_compose_command_is_an_error() {
    let repo = Repo::new();
    let run = next(&repo, &["docs"]);
    assert_eq!(run.code, Some(2));
    assert!(run
        .stderr
        .contains("no [docs] compose command in bonsai.toml"));
    repo.write("bonsai.toml", "[docs]\ncompose = \"false\"\n");
    assert_eq!(next(&repo, &["docs"]).code, Some(2));
}

#[test]
fn ffi_prints_the_stitched_edges() {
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
    let out = ok(setup, &["ffi"]);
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
    let out = ok(layout, &["ffi"]);
    assert!(out.contains("(no FFI boundary found"), "{out}");
}

#[test]
fn index_prints_statistics() {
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
    let out = ok(setup, &["index"]);
    assert!(out.contains("symbols across"), "{out}");
    assert!(out.contains("top fan-in symbols:"), "{out}");
    ok(setup, &["index", "--scip", "index.scip"]);
}

#[test]
fn index_without_an_index_is_an_error() {
    let repo = Repo::new();
    let run = next(&repo, &["index"]);
    assert_eq!(run.code, Some(2));
    assert!(run.stderr.contains("no *.scip index under"));
}

fn hook_path(repo: &Repo) -> std::path::PathBuf {
    repo.path().join(".git/hooks/pre-commit")
}

/// The hook the pre-1.0 binary installed: today's block without `--quiet`.
const OLD_BLOCK: &str = "\n# bonsai-managed pre-commit hook\n# Blocks a commit that regresses structure, leanness, or a level contract.\n# --staged scopes file-level findings to the addition; repo-wide gates still apply.\nif command -v bonsai >/dev/null 2>&1; then\n    bonsai check --staged --root \"$(git rev-parse --show-toplevel)\" || exit 1\nfi\n";

#[test]
fn hook_installs_into_an_empty_hooks_dir() {
    let repo = Repo::new();
    let run = next(&repo, &["hook", "install"]);
    assert_eq!(run.code, Some(0));
    let text = std::fs::read_to_string(hook_path(&repo)).unwrap();
    assert!(text.starts_with("#!/bin/sh\n"));
    assert!(text.contains("# bonsai-managed pre-commit hook"));
    assert!(
        text.contains("bonsai check --staged --quiet --root \"$(git rev-parse --show-toplevel)\"")
    );
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        std::fs::metadata(hook_path(&repo))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o755
    );
    // the default action is install, and it is idempotent
    let again = next(&repo, &["hook"]);
    assert!(again.stdout.contains("already installed"));
    assert_eq!(std::fs::read_to_string(hook_path(&repo)).unwrap(), text);
}

#[test]
fn a_hook_the_pre_1_0_binary_installed_is_recognised_and_removed() {
    let original = "#!/bin/sh\necho mine\n";
    let repo = Repo::new();
    repo.write(".git/hooks/pre-commit", format!("{original}{OLD_BLOCK}"));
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
        let repo = Repo::new();
        repo.write(".git/hooks/pre-commit", original);
        let new = next(&repo, &["hook", "install"]);
        assert!(
            new.stdout.contains("appended the gate to your existing"),
            "{new:?}"
        );
        let composed = std::fs::read_to_string(hook_path(&repo)).unwrap();
        // the existing hook, a newline if it lacked one, then the managed block
        let mut want = original.to_string();
        if !want.ends_with('\n') {
            want.push('\n');
        }
        want.push_str(&OLD_BLOCK.replace("check --staged --root", "check --staged --quiet --root"));
        assert_eq!(composed, want);
        let status = next(&repo, &["hook", "status"]);
        assert!(
            status.stdout.starts_with("bonsai hook: INSTALLED at"),
            "{status:?}"
        );

        let removed = next(&repo, &["hook", "uninstall"]);
        assert!(
            removed.stdout.contains("removed the bonsai block from"),
            "{removed:?}"
        );
        let restored = std::fs::read(hook_path(&repo)).unwrap();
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
fn hook_status_in_every_state() {
    for state in [None, Some("#!/bin/sh\necho mine\n"), Some("ours")] {
        let repo = Repo::new();
        match state {
            Some("ours") => {
                next(&repo, &["hook", "install"]);
            }
            Some(text) => {
                repo.write(".git/hooks/pre-commit", text);
            }
            None => {}
        }
        let run = next(&repo, &["hook", "status"]);
        assert_eq!(run.code, Some(0), "{state:?}");
        let out = run
            .stdout
            .replace(&repo.path().display().to_string(), "<repo>");
        let want = match state {
            None => "bonsai hook: not installed — run `bonsai hook install`\n",
            Some("ours") => "bonsai hook: INSTALLED at ./.git/hooks/pre-commit\n",
            Some(_) => {
                "bonsai hook: a NON-bonsai pre-commit hook is present at ./.git/hooks/pre-commit\n"
            }
        };
        assert_eq!(out, want, "{state:?}");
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
