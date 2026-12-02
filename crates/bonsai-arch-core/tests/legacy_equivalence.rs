//! The renderers must print exactly what Bonsai 0.1 printed for the same findings.

use bonsai::finding as legacy;
use bonsai_arch_core::{Category, Finding, Location, Report, RuleMeta, Scope, Severity};

macro_rules! rule {
    ($name:ident, $id:literal, $summary:literal) => {
        static $name: RuleMeta = RuleMeta {
            id: $id,
            summary: $summary,
            category: Category::Leanness,
            default_severity: Severity::Warning,
            scope: Scope::File,
        };
    };
}

// Bonsai 0.1's SARIF rule list, restated as metadata.
rule!(
    DUPLICATE,
    "duplicate",
    "Byte-identical files within one repository (redundant copies)."
);
rule!(
    NEAR_DUPLICATE,
    "near-duplicate",
    "Highly similar (but not identical) files — likely divergent copies."
);
rule!(
    CLONE_FUNCTION,
    "clone-function",
    "A function body copy-pasted across files (Type-1/2 clone)."
);
rule!(
    EMPTY_DIR,
    "empty-dir",
    "A directory with no tracked files (dead structure)."
);
rule!(
    DEAD_CODE,
    "dead-code",
    "A symbol unreachable from the public API, `main`, tests, or a trait impl."
);
rule!(
    MISPLACED,
    "misplaced",
    "A file used exclusively from one other directory — belongs there."
);
rule!(
    STRUCTURE_CYCLE,
    "structure-cycle",
    "A dependency cycle in the real code graph (mutually-entangled modules)."
);
rule!(
    TREE_INVARIANT,
    "tree-invariant",
    "A structural invariant of the capability tree is violated."
);
rule!(
    LEANNESS_RATCHET,
    "leanness-ratchet",
    "A leanness metric regressed past its committed baseline."
);

static REGISTRY: [&RuleMeta; 9] = [
    &DUPLICATE,
    &NEAR_DUPLICATE,
    &CLONE_FUNCTION,
    &EMPTY_DIR,
    &DEAD_CODE,
    &MISPLACED,
    &STRUCTURE_CYCLE,
    &TREE_INVARIANT,
    &LEANNESS_RATCHET,
];

#[test]
fn registry_restates_legacy_rules() {
    let ours: Vec<_> = REGISTRY.iter().map(|r| (r.id, r.summary)).collect();
    assert_eq!(ours, legacy::RULES);
}

/// One finding, built both ways.
struct Case {
    rule: &'static RuleMeta,
    severity: Severity,
    message: &'static str,
    file: &'static str,
    line: Option<u32>,
    related: &'static [&'static str],
    fix: Option<&'static str>,
}

const CASES: &[Case] = &[
    Case {
        rule: &DUPLICATE,
        severity: Severity::Warning,
        message: "2 identical copies",
        file: "a/x.rs",
        line: None,
        related: &["b/x.rs", "c/x.rs"],
        fix: Some("keep one, replace the rest with a reference"),
    },
    Case {
        rule: &DEAD_CODE,
        severity: Severity::Error,
        message: "fn unused is never called",
        file: "src/lib.rs",
        line: Some(42),
        related: &[],
        fix: None,
    },
    Case {
        rule: &EMPTY_DIR,
        severity: Severity::Info,
        message: "quoted \"text\", a tab\t, ünïcødé — and a backslash \\",
        file: "dir with space/",
        line: Some(0),
        related: &[],
        fix: Some("delete it"),
    },
];

fn ours(cases: &[Case]) -> Report {
    let findings = cases
        .iter()
        .map(|c| {
            let location = match c.line {
                Some(l) => Location::at(c.file, l),
                None => Location::file(c.file),
            };
            let mut f = Finding::new(c.rule, c.message, location)
                .with_severity(c.severity)
                .with_related(c.related.iter().map(|r| Location::file(*r)).collect());
            if let Some(fix) = c.fix {
                f = f.with_fix(fix);
            }
            f
        })
        .collect();
    Report::new(env!("CARGO_PKG_VERSION"), findings)
}

fn theirs(cases: &[Case]) -> legacy::Report {
    let findings = cases
        .iter()
        .map(|c| {
            let severity = match c.severity {
                Severity::Error => legacy::Severity::Error,
                Severity::Warning => legacy::Severity::Warning,
                Severity::Info => legacy::Severity::Info,
            };
            let location = match c.line {
                Some(l) => legacy::Location::at(c.file, l),
                None => legacy::Location::file(c.file),
            };
            let mut f = legacy::Finding::new(c.rule.id, severity, c.message, location)
                .with_related(
                    c.related
                        .iter()
                        .map(|r| legacy::Location::file(*r))
                        .collect(),
                );
            if let Some(fix) = c.fix {
                f = f.with_fix(fix);
            }
            f
        })
        .collect();
    let mut report = legacy::Report::new(findings);
    // Legacy stamps its own crate version; compare layouts, not version numbers.
    report.tool_version = env!("CARGO_PKG_VERSION").to_string();
    report
}

#[test]
fn json_is_byte_identical() {
    for n in 0..=CASES.len() {
        assert_eq!(
            ours(&CASES[..n]).to_json(),
            theirs(&CASES[..n]).to_json(),
            "{n} findings"
        );
    }
}

#[test]
fn sarif_is_byte_identical() {
    for n in 0..=CASES.len() {
        assert_eq!(
            ours(&CASES[..n]).to_sarif(&REGISTRY),
            theirs(&CASES[..n]).to_sarif(),
            "{n} findings"
        );
    }
}

#[test]
fn text_is_byte_identical() {
    for n in 0..=CASES.len() {
        assert_eq!(
            ours(&CASES[..n]).to_text(),
            theirs(&CASES[..n]).to_text(),
            "{n} findings"
        );
    }
}

#[test]
fn error_and_count_semantics_match() {
    let (a, b) = (ours(CASES), theirs(CASES));
    assert_eq!(a.has_errors(), b.has_errors());
    assert_eq!(a.counts(), b.counts());
}
