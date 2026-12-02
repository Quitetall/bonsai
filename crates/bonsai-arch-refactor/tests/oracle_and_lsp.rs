//! `place` and `tidy` share one oracle; the language-server path degrades cleanly.

mod common;

use bonsai_arch_model::RepoModel;
use bonsai_arch_refactor::edits::lsp::{rename_edits, LspConfig, LspError};
use bonsai_arch_refactor::place::{movable, place};
use bonsai_arch_refactor::tidy::{tidy, tidy_write};
use bonsai_arch_refactor::{
    apply, EditSource, LspMode, MoveOp, PlanOptions, Precondition, RefactorError,
};
use common::{engine_files, options, Repo};
use std::time::{Duration, Instant};

fn crowded() -> Vec<(&'static str, &'static str)> {
    vec![
        ("agree/Cargo.toml", "[package]\nname = \"agree\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
        ("agree/src/lib.rs", "pub mod cli;\npub(crate) mod runs;\n\npub fn go() -> u32 {\n    cli::a::fa()\n}\n"),
        ("agree/src/runs.rs", "use crate::cli::a::fa;\nuse crate::cli::b::fb;\n\npub(crate) fn r() -> u32 {\n    fa() + fb()\n}\n"),
        ("agree/src/cli/mod.rs", "pub mod a;\npub mod b;\n"),
        ("agree/src/cli/a.rs", "pub fn fa() -> u32 {\n    1\n}\n"),
        ("agree/src/cli/b.rs", "pub fn fb() -> u32 {\n    2\n}\n\npub fn use_r() -> u32 {\n    crate::runs::r()\n}\n"),
    ]
}

#[test]
fn blut_9_place_and_tidy_agree_on_every_file() {
    let repo = Repo::new(&crowded());
    let model = RepoModel::load(repo.root()).unwrap();
    let report = tidy(&model, &PlanOptions::default());
    assert_eq!(report.proposals.len(), 1, "{report:?}");
    assert_eq!(
        report.proposals[0].op,
        MoveOp {
            from: "agree/src/runs.rs".into(),
            to: "agree/src/cli/runs.rs".into()
        }
    );
    for file in movable(&model) {
        let placed = place(&model, &file, &PlanOptions::default()).unwrap();
        let from_tidy = report
            .proposals
            .iter()
            .chain(&report.refusals)
            .find(|p| p.op.from == file)
            .map(|p| p.op.clone());
        assert_eq!(placed.proposal.map(|p| p.op), from_tidy, "{file}");
    }
    // The file the legacy `place` called "already in its coupled home" is not.
    let runs = place(&model, "agree/src/runs.rs", &PlanOptions::default()).unwrap();
    assert_eq!(runs.advice.proposal.as_deref(), Some("agree/src/cli"));
}

#[test]
fn tidy_refusals_are_listed_not_applied() {
    // `b.rs` would pull `runs.rs` into `cli`, but there it already has a file of that name.
    let mut files = crowded();
    files.push((
        "agree/src/cli/runs.rs",
        "pub fn other() -> u32 {\n    9\n}\n",
    ));
    files[3] = (
        "agree/src/cli/mod.rs",
        "pub mod a;\npub mod b;\npub mod runs;\n",
    );
    let repo = Repo::new(&files);
    let model = RepoModel::load(repo.root()).unwrap();
    let report = tidy(&model, &PlanOptions::default());
    assert!(report.proposals.is_empty());
    assert!(matches!(
        report.refusals[0].verdict,
        Err(Precondition::DestinationExists(_))
    ));
}

#[test]
fn tidy_write_applies_one_transaction_at_a_time() {
    let repo = Repo::new(&crowded());
    let o = options();
    let done = tidy_write(repo.root(), &PlanOptions::default(), &mut |op| {
        apply(repo.root(), &op.from, &op.to, &o, false).map(|_| ())
    })
    .unwrap_or_else(|(_, e)| panic!("{e}"));
    assert_eq!(done.len(), 1);
    assert!(repo.exists("agree/src/cli/runs.rs") && !repo.exists("agree/src/runs.rs"));
    assert!(repo
        .read("agree/src/cli/b.rs")
        .contains("crate::cli::runs::r()"));
    // It stops at the first failure and the failing transaction is rolled back.
    let repo = Repo::new(&crowded());
    let before = repo.hashes();
    let failing = common::options_verifying("exit 9");
    let err = tidy_write(repo.root(), &PlanOptions::default(), &mut |op| {
        apply(repo.root(), &op.from, &op.to, &failing, false).map(|_| ())
    })
    .unwrap_err();
    assert!(err.0.is_empty() && matches!(err.1, RefactorError::VerifyFailed { .. }));
    assert_eq!(repo.hashes(), before);
}

fn fake(command: &[&str]) -> LspConfig {
    LspConfig {
        command: command.iter().map(|s| s.to_string()).collect(),
        ready_timeout: Duration::from_secs(2),
        request_timeout: Duration::from_secs(2),
    }
}

#[test]
fn an_unresponsive_or_dying_language_server_fails_cleanly_within_the_timeout() {
    let repo = Repo::new(&engine_files());
    let op = MoveOp {
        from: "engine/src/sla.rs".into(),
        to: "engine/src/s2.rs".into(),
    };
    let started = Instant::now();
    let e = rename_edits(&fake(&["sleep", "60"]), repo.root(), &op).unwrap_err();
    assert!(matches!(e, LspError::Timeout("initialize")), "{e}");
    assert!(started.elapsed() < Duration::from_secs(8));
    let e = rename_edits(&fake(&["true"]), repo.root(), &op).unwrap_err();
    assert!(matches!(e, LspError::Io(_)), "{e}");
    let e = rename_edits(&fake(&["no-such-language-server"]), repo.root(), &op).unwrap_err();
    assert!(matches!(e, LspError::NotInstalled(_)), "{e}");
}

#[test]
fn a_hung_server_falls_back_to_the_rewriter_unless_required() {
    let mut files = engine_files();
    files.push(("bonsai.toml", "[refactor]\nlsp.rust = \"sleep 60\"\n"));
    let repo = Repo::new(&files);
    let mut o = options();
    o.lsp = LspMode::Auto;
    o.lsp_ready_timeout = Duration::from_secs(2);
    let started = Instant::now();
    let report = apply(
        repo.root(),
        "engine/src/trust.rs",
        "engine/src/core/trust.rs",
        &o,
        true,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    assert!(started.elapsed() < Duration::from_secs(30));
    assert_eq!(report.edit.source, EditSource::Syntax);
    assert!(report.notes[0].contains("timed out"), "{:?}", report.notes);
    // With the server required, the same failure is an error, and nothing is touched.
    let repo = Repo::new(&files);
    let before = repo.hashes();
    o.lsp = LspMode::Require;
    let e = apply(
        repo.root(),
        "engine/src/trust.rs",
        "engine/src/core/trust.rs",
        &o,
        true,
    )
    .unwrap_err();
    assert!(
        matches!(e, RefactorError::Edit(ref m) if m.contains("BONSAI_REQUIRE_LSP")),
        "{e}"
    );
    assert_eq!(repo.hashes(), before);
}

#[test]
fn rust_analyzer_answers_a_same_directory_rename() {
    let required = std::env::var("BONSAI_REQUIRE_LSP").is_ok_and(|v| v == "1");
    let installed = std::process::Command::new("rust-analyzer")
        .arg("--version")
        .output()
        // A rustup proxy without the component installed exists but exits non-zero.
        .is_ok_and(|out| out.status.success());
    if !installed {
        assert!(
            !required,
            "BONSAI_REQUIRE_LSP=1 but rust-analyzer is not installed"
        );
        eprintln!("SKIPPED: rust-analyzer is not installed");
        return;
    }
    let repo = Repo::new(&engine_files());
    let mut o = options();
    o.lsp = if required {
        LspMode::Require
    } else {
        LspMode::Auto
    };
    o.lsp_ready_timeout = Duration::from_secs(120);
    let report = apply(
        repo.root(),
        "engine/src/sla.rs",
        "engine/src/service.rs",
        &o,
        true,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    assert!(
        matches!(report.edit.source, EditSource::Lsp(_)),
        "{:?} {:?}",
        report.edit.source,
        report.notes
    );
    let lib = repo.read("engine/src/lib.rs");
    assert!(
        lib.contains("mod service;") && lib.contains("crate::service::sla()"),
        "{lib}"
    );
    assert!(repo.exists("engine/src/service.rs"));
}
