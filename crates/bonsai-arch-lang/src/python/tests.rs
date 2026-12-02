//! Adapter-level tests: layouts, import forms, roles, items.

use super::modules::UnresolvedKind;
use super::*;
use crate::item::{DocState, ItemKind, Visibility};

fn project(files: &[(&str, &str)]) -> PythonProject {
    let list: Vec<String> = files.iter().map(|(p, _)| p.to_string()).collect();
    let map: BTreeMap<String, String> = files
        .iter()
        .map(|(p, t)| (p.to_string(), t.to_string()))
        .collect();
    PythonProject::load_with(&list, &|p| map.get(p).cloned())
}

const PROJ: &str = "[project]\nname = \"p\"\n";

fn edges(p: &PythonProject, from: &str) -> Vec<String> {
    p.imports
        .edges
        .iter()
        .filter(|e| e.from == from)
        .map(|e| e.to.clone())
        .collect()
}

fn unresolved(p: &PythonProject, from: &str) -> Vec<(String, UnresolvedKind)> {
    p.imports
        .unresolved
        .iter()
        .filter(|u| u.file == from)
        .map(|u| (u.spec.clone(), u.kind))
        .collect()
}

fn find<'a>(items: &'a [Item], name: &str) -> &'a Item {
    items.iter().find(|i| i.name == name).unwrap()
}

#[test]
fn module_names_in_src_flat_and_namespace_layouts() {
    let src = project(&[
        ("pyproject.toml", PROJ),
        ("src/p/__init__.py", ""),
        ("src/p/a/b.py", ""),
    ]);
    assert_eq!(src.files["src/p/__init__.py"].module_path(), "p");
    assert_eq!(src.files["src/p/a/b.py"].module_path(), "p.a.b");
    assert_eq!(src.files["src/p/a/b.py"].role, FileRole::Source);

    let flat = project(&[
        ("pyproject.toml", PROJ),
        ("p/__init__.py", ""),
        ("p/m.py", ""),
    ]);
    assert_eq!(flat.files["p/m.py"].module_path(), "p.m");
}

#[test]
fn maturin_mixed_and_multiple_projects() {
    let p = project(&[
        (
            "sdk/pyproject.toml",
            "[project]\nname = \"sdk\"\n[tool.maturin]\npython-source = \"python\"\nmodule-name = \"sdk._native\"\n",
        ),
        ("sdk/python/sdk/__init__.py", "from ._native import f\nimport sdk._native\n"),
        ("sdk/python/sdk/util.py", ""),
        ("app/pyproject.toml", "[project]\nname = \"app\"\n"),
        ("app/app/__init__.py", "import sdk.util\nimport sdk\n"),
    ]);
    assert_eq!(p.projects.len(), 2);
    assert_eq!(p.files["sdk/python/sdk/util.py"].module_path(), "sdk.util");
    assert_eq!(p.files["sdk/python/sdk/util.py"].project, Some(1));
    // The native extension is external, not missing; another project's package resolves.
    assert_eq!(
        unresolved(&p, "sdk/python/sdk/__init__.py"),
        [
            ("._native".to_string(), UnresolvedKind::External),
            ("sdk._native".to_string(), UnresolvedKind::External)
        ]
    );
    assert_eq!(
        edges(&p, "app/app/__init__.py"),
        ["sdk/python/sdk/util.py", "sdk/python/sdk/__init__.py"]
    );
}

#[test]
fn every_absolute_import_form() {
    let p = project(&[
        ("pyproject.toml", PROJ),
        ("p/__init__.py", ""),
        ("p/a/__init__.py", ""),
        ("p/a/b.py", ""),
        ("p/a/c.py", "X = 1\n"),
        (
            "p/main.py",
            "import p.a.b\nimport p.a.c as c\nfrom p.a import b\nfrom p.a import X\nfrom p import a\nimport os\nimport p.a.nope\nfrom p.a import nope\n",
        ),
    ]);
    assert_eq!(
        edges(&p, "p/main.py"),
        [
            "p/a/b.py",
            "p/a/c.py",
            "p/a/b.py",
            "p/a/__init__.py",
            "p/a/__init__.py",
            "p/a/__init__.py"
        ]
    );
    // `from p.a import nope`: p.a is a real file, so `nope` is a name (an edge), not a module.
    assert_eq!(
        unresolved(&p, "p/main.py"),
        [
            ("os".to_string(), UnresolvedKind::External),
            ("p.a.nope".to_string(), UnresolvedKind::Missing)
        ]
    );
    assert_eq!(p.imports.graph["p/main.py"].len(), 3);
}

#[test]
fn relative_imports_and_their_limits() {
    let p = project(&[
        ("pyproject.toml", PROJ),
        ("p/__init__.py", ""),
        ("p/x.py", ""),
        (
            "p/sub/__init__.py",
            "from . import leaf\nfrom .. import x\nfrom ..x import nothing\n",
        ),
        (
            "p/sub/leaf.py",
            "from ... import toofar\nfrom .. import x\nfrom . import missing\n",
        ),
        ("top.py", "from . import x\n"),
    ]);
    assert_eq!(
        edges(&p, "p/sub/__init__.py"),
        ["p/sub/leaf.py", "p/x.py", "p/x.py"]
    );
    // From p/sub/leaf.py (package p.sub) `...` leaves the top-level package `p`; a name
    // that is not a module (`from . import missing`) is an attribute, not a failure.
    assert_eq!(
        unresolved(&p, "p/sub/leaf.py"),
        [("...".to_string(), UnresolvedKind::BeyondTopLevel)]
    );
    assert_eq!(
        unresolved(&p, "top.py"),
        [(".".to_string(), UnresolvedKind::BeyondTopLevel)]
    );
}

#[test]
fn init_reexports_give_an_origin() {
    let p = project(&[
        ("pyproject.toml", PROJ),
        (
            "p/__init__.py",
            "from .impl import Thing\nfrom .more import *\n",
        ),
        ("p/impl.py", "class Thing: pass\n"),
        ("p/more.py", "def helper(): pass\n"),
        ("p/use.py", "from p import Thing, helper\n"),
    ]);
    let e: Vec<_> = p
        .imports
        .edges
        .iter()
        .filter(|e| e.from == "p/use.py")
        .collect();
    assert_eq!(e.len(), 2);
    assert_eq!(e[0].to, "p/__init__.py");
    assert_eq!(e[0].origin.as_deref(), Some("p/impl.py"));
    assert_eq!(e[1].origin.as_deref(), Some("p/more.py"));
}

#[test]
fn missing_versus_external_and_namespace_packages() {
    let p = project(&[
        ("pyproject.toml", PROJ),
        ("p/ns/mod.py", ""),
        ("p/user.py", "import p.ns.mod\nfrom p.ns import mod, ghost\nimport numpy\nimport p.absent\nimport p\n"),
    ]);
    assert_eq!(edges(&p, "p/user.py"), ["p/ns/mod.py", "p/ns/mod.py"]);
    assert_eq!(
        unresolved(&p, "p/user.py"),
        [
            ("p.ns.ghost".to_string(), UnresolvedKind::Missing),
            ("numpy".to_string(), UnresolvedKind::External),
            ("p.absent".to_string(), UnresolvedKind::Missing),
        ]
    );
}

#[test]
fn scripts_and_tests_resolve_against_their_own_directory() {
    let p = project(&[
        ("tools/helper.py", "def h(): pass\n"),
        (
            "tools/run.py",
            "import helper\nif __name__ == \"__main__\":\n    helper.h()\n",
        ),
    ]);
    assert_eq!(edges(&p, "tools/run.py"), ["tools/helper.py"]);
    assert_eq!(p.files["tools/run.py"].role, FileRole::Source);
    assert_eq!(p.files["tools/helper.py"].role, FileRole::Unwired);
}

#[test]
fn file_roles() {
    let p = project(&[
        ("pyproject.toml", PROJ),
        ("setup.py", ""),
        ("noxfile.py", ""),
        ("src/p/__init__.py", ""),
        ("src/p/build.py", ""),
        ("src/p/test_like.py", ""),
        ("src/p/m_test.py", ""),
        ("conftest.py", ""),
        ("tests/helpers.py", ""),
        ("test/x.py", ""),
        ("scripts/run.py", "if __name__ == '__main__':\n    pass\n"),
        ("scripts/lib.py", ""),
    ]);
    let r = |f: &str| p.files[f].role;
    assert_eq!(r("setup.py"), FileRole::Build);
    assert_eq!(r("noxfile.py"), FileRole::Build);
    assert_eq!(r("src/p/build.py"), FileRole::Source);
    assert_eq!(r("src/p/__init__.py"), FileRole::Source);
    assert_eq!(r("src/p/test_like.py"), FileRole::Test);
    assert_eq!(r("src/p/m_test.py"), FileRole::Test);
    assert_eq!(r("conftest.py"), FileRole::Test);
    assert_eq!(r("tests/helpers.py"), FileRole::Test);
    assert_eq!(r("test/x.py"), FileRole::Test);
    assert_eq!(r("scripts/run.py"), FileRole::Source);
    assert_eq!(r("scripts/lib.py"), FileRole::Unwired);
}

fn items(text: &str) -> Vec<Item> {
    syntax::parse(text, false).items
}

#[test]
fn items_kinds_visibility_and_docs() {
    let text = "\"\"\"Module doc.\"\"\"\nimport os\nfrom . import x\nMAX_SIZE = 3\n\"\"\"Attribute doc.\"\"\"\nlower = 1\n_PRIVATE_LIMIT: int = 2\n\ndef public():\n    \"\"\"Doc.\"\"\"\n\ndef _hidden(): pass\n\nclass Thing(Base, abc.ABC, metaclass=Meta):\n    \"\"\"Doc.\"\"\"\n    def __init__(self): pass\n    def method(self): pass\n    def _secret(self): pass\n    def __mangled(self): pass\n    class Inner: pass\n";
    let parsed = syntax::parse(text, false);
    assert!(parsed.inner_doc);
    assert!(!parsed.has_errors);
    let i = &parsed.items;
    let kinds = |n: &str| (find(i, n).kind, find(i, n).visibility, find(i, n).doc);
    assert_eq!(
        kinds("MAX_SIZE"),
        (ItemKind::Const, Visibility::Public, DocState::Outer)
    );
    assert_eq!(
        kinds("_PRIVATE_LIMIT"),
        (ItemKind::Const, Visibility::Private, DocState::Missing)
    );
    assert!(i.iter().all(|x| x.name != "lower"));
    assert_eq!(
        kinds("public"),
        (ItemKind::Function, Visibility::Public, DocState::Outer)
    );
    assert_eq!(
        kinds("_hidden"),
        (ItemKind::Function, Visibility::Private, DocState::Missing)
    );
    let thing = find(i, "Thing");
    assert_eq!((thing.kind, thing.doc), (ItemKind::Class, DocState::Outer));
    assert_eq!(thing.bases, ["Base", "abc.ABC"]);
    assert_eq!(find(i, "__init__").kind, ItemKind::Method);
    assert_eq!(find(i, "__init__").visibility, Visibility::Public);
    assert_eq!(find(i, "__init__").inline_modules, ["Thing"]);
    assert_eq!(find(i, "_secret").visibility, Visibility::Private);
    assert_eq!(find(i, "__mangled").visibility, Visibility::Private);
    assert_eq!(find(i, "Inner").kind, ItemKind::Class);
    let uses: Vec<_> = i
        .iter()
        .filter(|x| x.kind == ItemKind::Use)
        .map(|x| x.name.as_str())
        .collect();
    assert_eq!(uses, ["os", "."]);
    assert!(i.iter().all(|x| x.string_refs.is_empty()));
    assert!(!syntax::parse("def f(): pass\n", false).inner_doc);
}

#[test]
fn dunder_all_decides_visibility() {
    let text = "__all__ = ['api', 'Shown']\n__all__ += ('LIMIT',)\ndef api(): pass\ndef other(): pass\nclass Shown:\n    def _m(self): pass\nLIMIT = 1\nHIDDEN = 2\n";
    let parsed = syntax::parse(text, false);
    assert_eq!(
        parsed.all_names.as_deref(),
        Some(&["api", "Shown", "LIMIT"].map(String::from)[..])
    );
    let i = &parsed.items;
    let vis = |n: &str| find(i, n).visibility;
    assert_eq!(vis("api"), Visibility::Public);
    assert_eq!(vis("Shown"), Visibility::Public);
    assert_eq!(vis("LIMIT"), Visibility::Public);
    assert_eq!(vis("other"), Visibility::Private);
    assert_eq!(vis("HIDDEN"), Visibility::Private);
    // Members still follow the underscore rule.
    assert_eq!(vis("_m"), Visibility::Private);
}

#[test]
fn decorators_are_attrs_and_the_span_excludes_them() {
    let text = "@a.b\n@c(1)\ndef f(): pass\n\n@dataclass\nclass K: pass\n";
    let i = items(text);
    assert_eq!(find(&i, "f").attrs, ["@a.b", "@c(1)"]);
    assert_eq!(find(&i, "f").span.start_line, 3);
    assert_eq!(find(&i, "K").attrs, ["@dataclass"]);
}

#[test]
fn pytest_conventions_mark_test_items() {
    let text = "def test_a(): pass\ndef helper(): pass\nclass TestX:\n    def check(self): pass\nclass Case(unittest.TestCase):\n    def run_it(self): pass\nclass Plain:\n    def m(self): pass\n";
    let i = items(text);
    let t = |n: &str| find(&i, n).in_test;
    assert!(t("test_a") && t("TestX") && t("check") && t("Case") && t("run_it"));
    assert!(!t("helper") && !t("Plain") && !t("m"));
    // A test-role file marks everything.
    let p = project(&[("tests/test_a.py", "def helper(): pass\n")]);
    assert!(p.files["tests/test_a.py"].items().all(|i| i.in_test));
}

#[test]
fn items_inside_if_and_try_blocks_are_found() {
    let i = items("try:\n    import fast\nexcept ImportError:\n    def slow(): pass\nif True:\n    def fast(): pass\ndef outer():\n    def nested(): pass\n");
    let names: Vec<_> = i.iter().map(|x| x.name.as_str()).collect();
    assert_eq!(names, ["fast", "slow", "fast", "outer"]);
}

#[test]
fn syntax_errors_are_flagged_and_items_best_effort() {
    let parsed = syntax::parse(
        "def good(): pass\ndef broken(:\n    pass\nclass Fine: pass\n",
        false,
    );
    assert!(parsed.has_errors);
    assert!(parsed.items.iter().any(|i| i.name == "good"));
    assert!(parsed.items.iter().any(|i| i.name == "Fine"));
    let p = project(&[
        ("pyproject.toml", PROJ),
        ("p/bad.py", "import (\nfrom p import\n"),
    ]);
    assert!(p.files["p/bad.py"].parsed.has_errors);
}

#[test]
fn guarded_imports_and_import_forms_are_recorded() {
    let parsed = syntax::parse(
        "import a, b.c as d\nfrom .x import (y as z, w)\nfrom m import *\ntry:\n    import opt\nexcept ImportError:\n    pass\nif TYPE_CHECKING:\n    import typed\ndef f():\n    import lazy\n",
        false,
    );
    let specs: Vec<_> = parsed
        .imports
        .iter()
        .map(|i| (i.spec(), i.guarded))
        .collect();
    assert_eq!(
        specs,
        [
            ("a".into(), false),
            ("b.c".into(), false),
            (".x".into(), false),
            ("m".into(), false),
            ("opt".into(), true),
            ("typed".into(), true),
            ("lazy".into(), true)
        ]
    );
}
