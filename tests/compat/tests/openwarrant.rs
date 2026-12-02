//! The OpenWarrant contract (`war bonsai check`).
//!
//! OpenWarrant runs `bonsai --version`, then
//! `bonsai check --root <repo> --no-cache --format json --since <base>`, parses all of stdout as
//! one JSON report, validates every finding, and requires exit 1 exactly when an error finding
//! exists. Its architecture rules are the ids listed in `OPENWARRANT_RULES`.

use bonsai_compat::{assert_openwarrant_report, bonsai_version, target, Repo, Target};

/// `ARCHITECTURE_RULES` in `openwarrant-cli/src/bonsai.rs`.
const OPENWARRANT_RULES: &[&str] = &[
    "contract-anchor",
    "contract-forbid",
    "contract-seal",
    "conformance-layering",
    "conformance-cycle",
    "conformance-placement",
    "blueprint-contract",
];

fn check(repo: &Repo, since: Option<&str>) -> bonsai_compat::Run {
    let root = repo.path().to_str().expect("UTF-8 temp path");
    let mut args = vec!["check", "--root", root, "--no-cache", "--format", "json"];
    if let Some(base) = since {
        args.extend(["--since", base]);
    }
    repo.bonsai(&args)
}

const CONTRACT: &str = r#"[[contract]]
path = "src/core"
level = "core"
when_defines = "MAGIC"
must_impl = "Codec"
forbid = ["unsafe "]
sealed = "Codec"
"#;

/// A repository that satisfies `CONTRACT`: the seal has two implementers.
fn contract_repo() -> Repo {
    let repo = Repo::new();
    repo.write("bonsai.toml", CONTRACT)
        .write(
            "src/core/codec.rs",
            "pub trait Codec {}\npub struct A;\nimpl Codec for A {}\n",
        )
        .write("src/core/b.rs", "pub struct B;\nimpl Codec for B {}\n")
        .write("src/app/main.rs", "pub fn main() {}\n");
    repo.commit("base");
    repo
}

#[test]
fn version_line_is_bonsai_semver() {
    let version = bonsai_version();
    let core = version.split(['-', '+']).next().unwrap();
    let parts: Vec<_> = core.split('.').collect();
    assert_eq!(parts.len(), 3, "version {version:?} is not X.Y.Z");
    assert!(
        parts.iter().all(|p| p.parse::<u64>().is_ok()),
        "{version:?}"
    );
}

#[test]
fn clean_repository_prints_an_empty_report_and_exits_zero() {
    let repo = contract_repo();
    let run = check(&repo, None);
    run.expect_code(0);
    assert_openwarrant_report(&run);
    assert_eq!(
        run.stdout,
        format!(
            "{{\n  \"tool\": \"bonsai\",\n  \"version\": \"{}\",\n  \"findings\": []\n}}\n",
            bonsai_version()
        )
    );
}

#[test]
fn contract_violations_are_errors_with_openwarrant_rule_ids() {
    let repo = contract_repo();
    repo.write(
        "src/core/new.rs",
        "pub const MAGIC: u32 = 1;\npub fn f() { unsafe {} }\n",
    );
    repo.commit("add a level member that breaks the contract");
    let run = check(&repo, None);
    assert_openwarrant_report(&run);
    run.expect_code(1);
    let report = run.json();
    let findings = report["findings"].as_array().unwrap();
    let anchor = findings
        .iter()
        .find(|f| f["rule"] == "contract-anchor")
        .expect("contract-anchor finding");
    assert_eq!(anchor["severity"], "error");
    assert_eq!(anchor["location"]["file"], "src/core/new.rs");
    let forbid = findings
        .iter()
        .find(|f| f["rule"] == "contract-forbid")
        .expect("contract-forbid finding");
    assert_eq!(forbid["location"]["file"], "src/core/new.rs");
    assert_eq!(forbid["location"]["line"], 2);
}

#[test]
fn removing_a_sealed_trait_is_a_contract_seal_error() {
    let repo = contract_repo();
    repo.write(
        "src/core/codec.rs",
        "pub trait Kodec {}\npub struct A;\nimpl Kodec for A {}\n",
    );
    repo.commit("rename the seal");
    let run = check(&repo, None);
    assert_openwarrant_report(&run);
    assert!(run.rules().contains(&"contract-seal".to_string()));
}

/// Legacy bug #17 (FINDINGS.md): under `--since`, the seal finding is located on the
/// contract's directory, which is never a changed file, so the diff scope drops it.
#[test]
fn seal_breach_survives_since_scoping() {
    let repo = contract_repo();
    let base = repo.git(&["rev-parse", "HEAD"]).trim().to_string();
    repo.write(
        "src/core/codec.rs",
        "pub trait Kodec {}\npub struct A;\nimpl Kodec for A {}\n",
    );
    repo.commit("rename the seal");
    let run = check(&repo, Some(&base));
    assert_openwarrant_report(&run);
    let reported = run.rules().contains(&"contract-seal".to_string());
    match target() {
        Target::Legacy => assert!(!reported, "legacy bug #17 is fixed: update this test"),
        Target::Next => assert!(reported, "contract-seal must survive --since"),
    }
}

#[test]
fn since_keeps_findings_on_changed_files_only() {
    let repo = contract_repo();
    repo.write("src/core/old.rs", "pub fn f() { unsafe {} }\n");
    let base = repo.commit("pre-existing debt");
    repo.write("src/core/fresh.rs", "pub fn g() { unsafe {} }\n");
    repo.commit("new debt");
    let run = check(&repo, Some(&base));
    assert_openwarrant_report(&run);
    let report = run.json();
    let files: Vec<_> = report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["rule"] == "contract-forbid")
        .map(|f| f["location"]["file"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(files, ["src/core/fresh.rs"]);
}

const LAYERED_RULES: &str = r#"[rules]
layers = ["core", "app"]
enforce_placement = true
forbid_cycles = true

[[node]]
id = "src/core"
facets = { layer = "core" }

[[node]]
id = "src/app"
facets = { layer = "app" }
"#;

fn layered_repo() -> Repo {
    let repo = Repo::from_fixture("layered");
    repo.write("bonsai.toml", LAYERED_RULES)
        .touch_newest("index.scip");
    repo.commit("layered fixture");
    repo
}

#[test]
fn upward_dependency_is_a_conformance_layering_error() {
    let run = check(&layered_repo(), None);
    assert_openwarrant_report(&run);
    let report = run.json();
    let layering = report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["rule"] == "conformance-layering")
        .expect("conformance-layering finding");
    assert_eq!(layering["severity"], "error");
    assert_eq!(layering["location"]["file"], "src/core/mod.rs");
}

#[test]
fn file_used_from_one_other_directory_is_a_conformance_placement_error() {
    let run = check(&layered_repo(), None);
    assert_openwarrant_report(&run);
    let report = run.json();
    let placed: Vec<_> = report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["rule"] == "conformance-placement")
        .map(|f| f["location"]["file"].as_str().unwrap().to_string())
        .collect();
    assert!(
        placed.contains(&"src/core/helper.rs".to_string()),
        "{placed:?}"
    );
}

/// Known legacy gap: a forbidden cycle is reported as `structure-cycle`, an id OpenWarrant
/// does not read, so its `conformance-cycle` rule can never fire.
#[test]
fn forbidden_cycle_is_reported_as_conformance_cycle() {
    let run = check(&layered_repo(), None);
    assert_openwarrant_report(&run);
    let rules = run.rules();
    match target() {
        Target::Legacy => {
            assert!(rules.contains(&"structure-cycle".to_string()), "{rules:?}");
            assert!(
                !rules.contains(&"conformance-cycle".to_string()),
                "gap closed: update"
            );
        }
        Target::Next => assert!(
            rules.contains(&"conformance-cycle".to_string()),
            "{rules:?}"
        ),
    }
}

/// Every OpenWarrant id that this harness plants must come back with exactly that id. The
/// two ids legacy never emits are covered by their own tests above (`conformance-cycle`) and
/// by the 1.0 rule registry (`blueprint-contract`, pinned in M4).
#[test]
fn planted_ids_cover_the_openwarrant_rule_list() {
    let planted = [
        "contract-anchor",
        "contract-forbid",
        "contract-seal",
        "conformance-layering",
        "conformance-placement",
        "conformance-cycle",
    ];
    for id in planted {
        assert!(
            OPENWARRANT_RULES.contains(&id),
            "{id} is not an OpenWarrant rule"
        );
    }
    let unplanted: Vec<_> = OPENWARRANT_RULES
        .iter()
        .filter(|id| !planted.contains(id))
        .collect();
    assert_eq!(unplanted, [&"blueprint-contract"]);
}
