//! A Python move with absolute and relative imports, proven by compileall and by running the
//! program before and after.

mod common;

use bonsai_arch_refactor::{apply, Precondition, RefactorError};
use common::{options, Repo};
use std::process::Command;

fn files() -> Vec<(&'static str, &'static str)> {
    vec![
        ("pyproject.toml", "[project]\nname = \"app\"\nversion = \"0.1.0\"\n"),
        ("app/__init__.py", ""),
        ("app/util.py", "def helper():\n    return 10\n"),
        ("app/a/__init__.py", "def helper2():\n    return 2\n"),
        ("app/a/sibling.py", "def s():\n    return 5\n"),
        (
            "app/a/x.py",
            "from . import sibling\nfrom .. import util\nfrom ..util import helper\n\n\ndef f():\n    return helper() + sibling.s() + util.helper()\n",
        ),
        ("app/b/__init__.py", ""),
        (
            "app/main.py",
            "import app.a.x\nfrom app.a import x\nfrom app.a.x import f\nfrom app.a import x as xx, helper2\nfrom .a import x as xr\n\n\ndef run():\n    return [app.a.x.f(), x.f(), f(), xx.f(), helper2(), xr.f()]\n",
        ),
    ]
}

fn run_program(repo: &Repo) -> String {
    let out = Command::new("python3")
        .args(["-B", "-c", "import app.main; print(app.main.run())"])
        .current_dir(repo.root())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn absolute_and_relative_imports_follow_the_move() {
    let repo = Repo::new(&files());
    let before = run_program(&repo);
    let report = apply(repo.root(), "app/a/x.py", "app/b/x.py", &options(), true)
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(report
        .applied
        .unwrap()
        .verified_by
        .starts_with("python3 -m compileall"));
    assert_eq!(run_program(&repo), before, "the program behaves the same");
    let main = repo.read("app/main.py");
    assert!(main.contains("import app.b.x\n"), "{main}");
    assert!(main.contains("app.b.x.f()"), "{main}");
    assert!(main.contains("from app.b import x\n"), "{main}");
    assert!(main.contains("from app.b.x import f\n"), "{main}");
    assert!(
        main.contains("from app.a import helper2\nfrom app.b import x as xx"),
        "{main}"
    );
    assert!(main.contains("from .b import x as xr"), "{main}");
    let moved = repo.read("app/b/x.py");
    assert!(moved.contains("from ..a import sibling"), "{moved}");
    assert!(!repo.exists("app/a/x.py"));
}

#[test]
fn python_preconditions() {
    let repo = Repo::new(&files());
    let before = repo.hashes();
    let refuse = |from: &str, to: &str| match apply(repo.root(), from, to, &options(), true) {
        Err(RefactorError::Precondition(p)) => p,
        other => panic!("expected a refusal, got {other:?}"),
    };
    assert!(matches!(
        refuse("app/a/x.py", "app/a/sibling.py"),
        Precondition::DestinationExists(_)
    ));
    assert!(matches!(
        refuse("app/a/x.py", "app/tests/x.py"),
        Precondition::RoleChange { .. }
    ));
    assert!(matches!(
        refuse("app/a/x.py", "app/c/x.py"),
        Precondition::ParentModuleMissing(_)
    ));
    assert!(matches!(
        refuse("app/a/__init__.py", "app/b/y.py"),
        Precondition::UnsupportedModule(_)
    ));
    assert_eq!(repo.hashes(), before);
}
