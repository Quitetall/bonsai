//! One analysis pipeline for every command: run the rules over a
//! [`RepoModel`](bonsai_arch_model::RepoModel), then apply the repository's exemptions and
//! the requested diff scope.
//!
//! Order matters and matches Bonsai 0.x: `[rules] allow` exemptions, then inline
//! `bonsai:allow` comments, then diff scoping.

mod scope;
mod suppress;

pub use scope::{changed_files, DiffScope, ScopeError};

use bonsai_arch_core::{Finding, Scope};
use bonsai_arch_model::RepoModel;

/// The result of a `check`.
#[derive(Debug, Clone, Default)]
pub struct Analysis {
    /// Findings that count.
    pub findings: Vec<Finding>,
    /// Findings matched by a `[rules] allow` entry: reported, never gating.
    pub exempted: Vec<Finding>,
    /// Findings silenced by an inline `bonsai:allow` comment.
    pub suppressed: usize,
}

impl Analysis {
    pub fn has_errors(&self) -> bool {
        self.findings
            .iter()
            .any(|f| f.severity == bonsai_arch_core::Severity::Error)
    }
}

/// Why a `check` could not run.
#[derive(Debug)]
pub enum CheckError {
    /// The diff scope could not be resolved.
    Scope(ScopeError),
    /// A file a rule needs (`bonsai.lean.json`) could not be read.
    Rules(bonsai_arch_config::Error),
}

impl std::fmt::Display for CheckError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CheckError::Scope(e) => std::fmt::Display::fmt(e, f),
            CheckError::Rules(e) => std::fmt::Display::fmt(e, f),
        }
    }
}

impl std::error::Error for CheckError {}

impl From<ScopeError> for CheckError {
    fn from(e: ScopeError) -> Self {
        CheckError::Scope(e)
    }
}

/// Runs the gate rules and applies exemptions and `scope`.
pub fn check(model: &RepoModel, scope: &DiffScope) -> Result<Analysis, CheckError> {
    // Resolve the scope first: a bad ref must fail before any work is reported.
    let changed = changed_files(&model.root, scope)?;
    let mut findings = bonsai_arch_rules::gate(model).map_err(CheckError::Rules)?;

    let allow = model
        .config
        .rules
        .as_ref()
        .map(|r| r.allow.as_slice())
        .unwrap_or_default();
    let (kept, exempted): (Vec<_>, Vec<_>) = findings
        .drain(..)
        .partition(|f| !allow.iter().any(|entry| suppress::matches_allow(f, entry)));

    let (kept, suppressed) = suppress::inline(&model.root, kept);

    let findings = match &changed {
        None => kept,
        Some(changed) => kept
            .into_iter()
            .filter(|f| f.rule.scope == Scope::Repo || changed.contains(&f.location.file))
            .collect(),
    };
    Ok(Analysis {
        findings,
        exempted,
        suppressed,
    })
}
