//! Rust moves on throwaway repositories: the BLUT regressions and the transaction guarantees.

mod common;

use bonsai_arch_refactor::{apply, prepare, EditSource, Precondition, RefactorError};
use common::{engine_files, options, options_verifying, Repo};
use std::sync::atomic::Ordering;
use std::time::Duration;

fn refused(e: RefactorError) -> Precondition {
    match e {
        RefactorError::Precondition(p) => p,
        other => panic!("expected a precondition, got: {other}"),
    }
}

#[test]
fn cross_directory_move_rewrites_paths_and_passes_cargo_check() {
    let repo = Repo::new(&engine_files());
    let types_before = repo.read("types/src/lib.rs");
    let types_trust_before = repo.read("types/src/trust.rs");
    let report = apply(
        repo.root(),
        "engine/src/trust.rs",
        "engine/src/core/trust.rs",
        &options(),
        true,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(report.edit.source, EditSource::Syntax);
    assert_eq!(
        report.applied.unwrap().verified_by,
        "cargo check --all-targets"
    );
    assert!(!repo.exists("engine/src/trust.rs"));
    assert!(repo
        .read("engine/src/core/trust.rs")
        .contains("crate::core::base()"));
    let lib = repo.read("engine/src/lib.rs");
    assert!(!lib.contains("mod trust;"), "{lib}");
    assert!(lib.contains("use crate::core::trust::score;"), "{lib}");
    assert!(repo
        .read("engine/src/core/mod.rs")
        .contains("pub(crate) mod trust;"));
    // The grouped `use crate::{core::base, trust::score}` was respelled leaf by leaf.
    let sla = repo.read("engine/src/sla.rs");
    assert!(
        sla.contains("use crate::core::base;") && sla.contains("use crate::core::trust::score;"),
        "{sla}"
    );
    // BLUT #2: the other crate's own `crate::trust` paths are untouched.
    assert_eq!(repo.read("types/src/lib.rs"), types_before);
    assert_eq!(repo.read("types/src/trust.rs"), types_trust_before);
    // Changes are left unstaged for review.
    assert!(
        repo.status().lines().all(|l| !l.starts_with("A ")),
        "{}",
        repo.status()
    );
}

#[test]
fn blut_1_existing_destination_is_refused_and_nothing_changes() {
    let repo = Repo::new(&engine_files());
    let before = repo.hashes();
    let e = apply(
        repo.root(),
        "engine/src/trust.rs",
        "engine/src/sla.rs",
        &options(),
        true,
    )
    .unwrap_err();
    assert!(matches!(refused(e), Precondition::DestinationExists(_)));
    assert_eq!(repo.hashes(), before);
    assert_eq!(repo.status(), "");
}

#[test]
fn destination_created_after_planning_is_never_overwritten() {
    let repo = Repo::new(&engine_files());
    let report = prepare(
        repo.root(),
        "engine/src/trust.rs",
        "engine/src/core/trust.rs",
        &options(),
        true,
    )
    .unwrap();
    // Somebody creates the destination between the plan and the write.
    repo.write("engine/src/core/trust.rs", "// precious\n");
    let before = repo.hashes();
    let status = repo.status();
    let e = bonsai_arch_refactor::txn::execute(
        repo.root(),
        &report.plan,
        &report.edit,
        &Default::default(),
    )
    .unwrap_err();
    assert!(matches!(refused(e), Precondition::DestinationExists(_)));
    assert_eq!(repo.hashes(), before);
    assert_eq!(repo.status(), status);
    assert_eq!(repo.read("engine/src/core/trust.rs"), "// precious\n");
}

#[test]
fn blut_3_no_cross_crate_no_tests_and_pub_stays_pub() {
    let mut files = engine_files();
    files.extend([
        (
            "app/Cargo.toml",
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        (
            "app/src/main.rs",
            "mod io;\nmod net;\n\nfn main() {\n    println!(\"{}\", net::open() + io::buf());\n}\n",
        ),
        (
            "app/src/net/mod.rs",
            "pub mod conn;\n\npub fn open() -> u32 {\n    conn::open()\n}\n",
        ),
        ("app/src/net/conn.rs", "pub fn open() -> u32 {\n    3\n}\n"),
        ("app/src/io/mod.rs", "pub fn buf() -> u32 {\n    4\n}\n"),
    ]);
    let repo = Repo::new(&files);
    let before = repo.hashes();
    // Across crates.
    let e = apply(
        repo.root(),
        "engine/src/trust.rs",
        "types/src/trust2.rs",
        &options(),
        true,
    )
    .unwrap_err();
    assert!(matches!(refused(e), Precondition::CrossPackage { .. }));
    // Production code into tests/.
    let e = apply(
        repo.root(),
        "engine/src/sla.rs",
        "engine/tests/sla.rs",
        &options(),
        true,
    )
    .unwrap_err();
    assert!(matches!(refused(e), Precondition::RoleChange { .. }));
    let e = apply(
        repo.root(),
        "engine/src/sla.rs",
        "engine/src/benches/sla.rs",
        &options(),
        true,
    )
    .unwrap_err();
    assert!(matches!(
        refused(e),
        Precondition::RoleChange { .. } | Precondition::ParentModuleMissing(_)
    ));
    assert_eq!(repo.hashes(), before);
    // A `pub mod` stays `pub`, and the bare `conn::open()` in the old parent is respelled.
    apply(
        repo.root(),
        "app/src/net/conn.rs",
        "app/src/io/conn.rs",
        &options(),
        true,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    assert!(repo.read("app/src/io/mod.rs").contains("pub mod conn;"));
    assert!(!repo.read("app/src/net/mod.rs").contains("mod conn;"));
    assert!(repo
        .read("app/src/net/mod.rs")
        .contains("crate::io::conn::open()"));
}

#[test]
fn blut_4_mod_rs_destinations_are_refused() {
    let repo = Repo::new(&engine_files());
    let before = repo.hashes();
    let e = apply(
        repo.root(),
        "engine/src/trust.rs",
        "engine/src/core/mod.rs",
        &options(),
        true,
    )
    .unwrap_err();
    assert!(matches!(refused(e), Precondition::DestinationExists(_)));
    let e = apply(
        repo.root(),
        "engine/src/trust.rs",
        "engine/src/fresh/mod.rs",
        &options(),
        true,
    )
    .unwrap_err();
    assert!(matches!(refused(e), Precondition::DestinationModRs(_)));
    let e = apply(
        repo.root(),
        "engine/src/core/mod.rs",
        "engine/src/other.rs",
        &options(),
        true,
    )
    .unwrap_err();
    assert!(matches!(refused(e), Precondition::UnsupportedModule(_)));
    assert_eq!(repo.hashes(), before);
}

#[test]
fn parent_module_is_never_created() {
    let repo = Repo::new(&engine_files());
    let e = apply(
        repo.root(),
        "engine/src/trust.rs",
        "engine/src/nowhere/trust.rs",
        &options(),
        true,
    )
    .unwrap_err();
    assert!(matches!(refused(e), Precondition::ParentModuleMissing(_)));
    assert!(!repo.exists("engine/src/nowhere"));
}

#[test]
fn dirty_tree_is_refused() {
    let repo = Repo::new(&engine_files());
    repo.write("engine/NOTES.txt", "untracked\n");
    let before = repo.hashes();
    let e = apply(
        repo.root(),
        "engine/src/trust.rs",
        "engine/src/core/trust.rs",
        &options(),
        true,
    )
    .unwrap_err();
    assert!(matches!(refused(e), Precondition::DirtyTree(_)));
    assert_eq!(repo.hashes(), before);
}

#[test]
fn public_api_needs_allow_api_change_and_then_rewrites_other_targets() {
    let repo = Repo::new(&[
        (
            "pubby/Cargo.toml",
            "[package]\nname = \"pubby\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        ("pubby/src/lib.rs", "pub mod a;\npub mod b;\n"),
        (
            "pubby/src/a/mod.rs",
            "pub mod x;\n\npub fn ax() -> u32 {\n    x::f()\n}\n",
        ),
        ("pubby/src/a/x.rs", "pub fn f() -> u32 {\n    1\n}\n"),
        ("pubby/src/b/mod.rs", "pub fn bb() -> u32 {\n    2\n}\n"),
        (
            "pubby/tests/api.rs",
            "#[test]\nfn t() {\n    let v = pubby::a::x::f();\n    assert_eq!(v, 1);\n}\n",
        ),
    ]);
    let before = repo.hashes();
    let e = apply(
        repo.root(),
        "pubby/src/a/x.rs",
        "pubby/src/b/x.rs",
        &options(),
        true,
    )
    .unwrap_err();
    let Precondition::PublicApi(path) = refused(e) else {
        panic!()
    };
    assert_eq!(path, "pubby::a::x");
    assert_eq!(repo.hashes(), before);
    let mut o = options();
    o.plan.allow_api_change = true;
    let report = apply(
        repo.root(),
        "pubby/src/a/x.rs",
        "pubby/src/b/x.rs",
        &o,
        true,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    assert!(report.plan.warnings[0].contains("pubby::b::x"));
    assert!(repo.read("pubby/tests/api.rs").contains("pubby::b::x::f()"));
    assert!(repo.read("pubby/src/a/mod.rs").contains("crate::b::x::f()"));
}

#[test]
fn same_directory_rename_works_without_a_language_server() {
    let repo = Repo::new(&engine_files());
    apply(
        repo.root(),
        "engine/src/sla.rs",
        "engine/src/service.rs",
        &options(),
        true,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let lib = repo.read("engine/src/lib.rs");
    assert!(
        lib.contains("mod service;") && !lib.contains("mod sla;"),
        "{lib}"
    );
    assert!(lib.contains("crate::service::sla()"), "{lib}");
}

#[test]
fn hidden_reference_fails_verify_and_rolls_back_to_an_identical_tree() {
    let mut files = engine_files();
    // A path inside a macro body is a token tree: the rewriter cannot see it.
    files[1] = (
        "engine/src/lib.rs",
        "pub mod core;\npub(crate) mod sla;\npub(crate) mod trust;\n\nuse self::trust::score;\n\npub fn run() -> u32 {\n    assert!(crate::trust::score() > 0);\n    score() + crate::sla::sla() + core::base()\n}\n",
    );
    let repo = Repo::new(&files);
    let before = repo.hashes();
    let status = repo.status();
    let e = apply(
        repo.root(),
        "engine/src/trust.rs",
        "engine/src/core/trust.rs",
        &options(),
        true,
    )
    .unwrap_err();
    let RefactorError::VerifyFailed { command, output } = e else {
        panic!("{e}")
    };
    assert_eq!(command, "cargo check --all-targets");
    assert!(output.contains("trust"), "{output}");
    assert_eq!(repo.hashes(), before, "every file is byte-identical");
    assert_eq!(repo.status(), status, "git status is identical");
    assert!(!repo.exists("engine/src/core/trust.rs"));
    assert!(repo.exists("engine/src/trust.rs"));
}

#[test]
fn a_signal_during_verify_rolls_back() {
    let repo = Repo::new(&engine_files());
    let before = repo.hashes();
    let o = options_verifying("sleep 30");
    let abort = o.txn.abort.clone();
    let t = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(800));
        abort.store(true, Ordering::SeqCst);
    });
    let started = std::time::Instant::now();
    let e = apply(
        repo.root(),
        "engine/src/trust.rs",
        "engine/src/core/trust.rs",
        &o,
        true,
    )
    .unwrap_err();
    t.join().unwrap();
    assert!(matches!(e, RefactorError::Interrupted), "{e}");
    assert!(started.elapsed() < Duration::from_secs(10));
    assert_eq!(repo.hashes(), before);
    assert_eq!(repo.status(), "");
}

#[test]
fn a_failing_verify_command_from_config_or_flag_rolls_back() {
    let repo = Repo::new(&engine_files());
    let before = repo.hashes();
    let e = apply(
        repo.root(),
        "engine/src/trust.rs",
        "engine/src/core/trust.rs",
        &options_verifying("echo nope >&2; exit 3"),
        true,
    )
    .unwrap_err();
    let RefactorError::VerifyFailed { output, .. } = e else {
        panic!("{e}")
    };
    assert!(output.contains("nope"));
    assert_eq!(repo.hashes(), before);
}

#[test]
fn edits_outside_the_package_or_stale_are_rejected() {
    let repo = Repo::new(&engine_files());
    let mut report = prepare(
        repo.root(),
        "engine/src/trust.rs",
        "engine/src/core/trust.rs",
        &options(),
        true,
    )
    .unwrap();
    let before = repo.hashes();
    // An edit in another package.
    let mut outside = report.edit.clone();
    outside.files.push(bonsai_arch_refactor::FileEdit {
        file: "types/src/lib.rs".into(),
        before_hash: String::new(),
        edits: vec![],
    });
    let e = bonsai_arch_refactor::txn::execute(
        repo.root(),
        &report.plan,
        &outside,
        &Default::default(),
    )
    .unwrap_err();
    assert!(
        matches!(e, RefactorError::Edit(ref m) if m.contains("outside package")),
        "{e}"
    );
    // A stale hash.
    report.edit.files[0].before_hash = "00".into();
    let e = bonsai_arch_refactor::txn::execute(
        repo.root(),
        &report.plan,
        &report.edit,
        &Default::default(),
    )
    .unwrap_err();
    assert!(
        matches!(e, RefactorError::Edit(ref m) if m.contains("changed since")),
        "{e}"
    );
    // Overlapping edits.
    let mut report = prepare(
        repo.root(),
        "engine/src/trust.rs",
        "engine/src/core/trust.rs",
        &options(),
        true,
    )
    .unwrap();
    let f = report
        .edit
        .files
        .iter_mut()
        .find(|f| f.file == "engine/src/lib.rs")
        .unwrap();
    let first = f.edits[0].clone();
    f.edits.push(bonsai_arch_refactor::TextEdit {
        start: first.start,
        end: first.end + 1,
        new_text: "x".into(),
    });
    let e = bonsai_arch_refactor::txn::execute(
        repo.root(),
        &report.plan,
        &report.edit,
        &Default::default(),
    )
    .unwrap_err();
    assert!(
        matches!(e, RefactorError::Edit(ref m) if m.contains("overlap")),
        "{e}"
    );
    assert_eq!(repo.hashes(), before);
}
