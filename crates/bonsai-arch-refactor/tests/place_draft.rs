//! `place --draft`: where a file that does not exist yet belongs, judged by what its intended
//! contents import.

mod common;

use bonsai_arch_model::RepoModel;
use bonsai_arch_refactor::place::place_draft;
use bonsai_arch_refactor::Precondition;
use common::Repo;

fn rust_repo() -> Repo {
    Repo::new(&[
        (
            "agree/Cargo.toml",
            "[package]\nname = \"agree\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        ("agree/src/lib.rs", "pub mod cli;\n"),
        ("agree/src/cli/mod.rs", "pub mod a;\npub mod b;\n"),
        ("agree/src/cli/a.rs", "pub fn fa() -> u32 {\n    1\n}\n"),
        ("agree/src/cli/b.rs", "pub fn fb() -> u32 {\n    2\n}\n"),
    ])
}

const USES_CLI: &str =
    "use crate::cli::a::fa;\nuse crate::cli::{b::fb};\n\npub fn r() -> u32 {\n    fa() + fb()\n}\n";

#[test]
fn a_draft_away_from_what_it_uses_is_pointed_there() {
    let repo = rust_repo();
    let model = RepoModel::load(repo.root()).unwrap();
    let r = place_draft(&model, "agree/src/helper.rs", USES_CLI).unwrap();
    assert!(r.draft);
    assert_eq!(r.advice.current_score, 0);
    assert_eq!(r.advice.ranking, [("agree/src/cli".to_string(), 2)]);
    assert_eq!(r.advice.proposal.as_deref(), Some("agree/src/cli"));
    assert!(r.proposal.is_none(), "a draft is advice, never a move");
}

#[test]
fn a_draft_beside_what_it_uses_fits() {
    let repo = rust_repo();
    let model = RepoModel::load(repo.root()).unwrap();
    let r = place_draft(&model, "agree/src/cli/helper.rs", USES_CLI).unwrap();
    assert_eq!(r.advice.current_score, 2);
    assert_eq!(r.advice.proposal, None);
    assert_eq!(r.advice.unmeasured, None);
    // `super::` resolves from the module the new file would be: `cli::helper`.
    let relative = "use super::a::fa;\nuse super::b::fb;\n";
    let r = place_draft(&model, "agree/src/cli/helper.rs", relative).unwrap();
    assert_eq!(r.advice.current_score, 2);
}

#[test]
fn a_draft_that_uses_nothing_is_unmeasured_not_misplaced() {
    let repo = rust_repo();
    let model = RepoModel::load(repo.root()).unwrap();
    let r = place_draft(&model, "agree/src/helper.rs", "pub fn x() {}\n").unwrap();
    assert_eq!(r.advice.proposal, None);
    assert!(r.advice.unmeasured.is_some());
}

#[test]
fn drafts_are_refused_where_they_cannot_be_judged() {
    let repo = rust_repo();
    let model = RepoModel::load(repo.root()).unwrap();
    assert!(matches!(
        place_draft(&model, "agree/src/cli/a.rs", USES_CLI),
        Err(Precondition::DestinationExists(_))
    ));
    assert!(matches!(
        place_draft(&model, "loose/helper.rs", USES_CLI),
        Err(Precondition::NoPackage(_))
    ));
    assert!(matches!(
        place_draft(&model, "agree/src/helper.go", USES_CLI),
        Err(Precondition::UnsupportedLanguage(_))
    ));
    // A script outside every npm package.
    assert!(matches!(
        place_draft(&model, "agree/src/helper.ts", USES_CLI),
        Err(Precondition::NoPackage(_))
    ));
}

#[test]
fn a_typescript_draft_is_judged_by_its_imports() {
    let repo = Repo::new(&[
        ("package.json", "{ \"name\": \"web\" }\n"),
        ("src/a/one.ts", "export const one = 1;\n"),
        ("src/a/two.ts", "export const two = 2;\n"),
    ]);
    let model = RepoModel::load(repo.root()).unwrap();
    let draft = "import { one } from './a/one';\nimport { two } from './a/two.js';\n";
    let r = place_draft(&model, "src/both.ts", draft).unwrap();
    assert_eq!(r.sources, ["typescript-imports"]);
    assert_eq!(r.advice.ranking, [("src/a".to_string(), 2)]);
    assert_eq!(r.advice.proposal.as_deref(), Some("src/a"));
}

#[test]
fn a_python_draft_is_judged_by_its_imports() {
    let repo = Repo::new(&[
        (
            "pyproject.toml",
            "[project]\nname = \"app\"\nversion = \"0.1.0\"\n",
        ),
        ("app/__init__.py", ""),
        ("app/a/__init__.py", ""),
        ("app/a/one.py", "def one():\n    return 1\n"),
        ("app/a/two.py", "def two():\n    return 2\n"),
    ]);
    let model = RepoModel::load(repo.root()).unwrap();
    let draft = "from app.a.one import one\nfrom .a import two\n";
    let r = place_draft(&model, "app/both.py", draft).unwrap();
    assert_eq!(r.advice.ranking, [("app/a".to_string(), 2)]);
    assert_eq!(r.advice.proposal.as_deref(), Some("app/a"));
    let r = place_draft(&model, "app/a/both.py", "from . import one, two\n").unwrap();
    assert_eq!((r.advice.current_score, r.advice.proposal), (2, None));
}
