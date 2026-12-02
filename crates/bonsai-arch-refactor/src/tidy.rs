//! `tidy`: proposals for every misplaced file, from the same oracle as `place`, each checked
//! against the preconditions; `--write` applies them one transaction at a time.

use crate::coupling;
use crate::error::RefactorError;
use crate::place::{movable, propose, Proposal};
use crate::plan::PlanOptions;
use bonsai_arch_model::RepoModel;

/// What `tidy` found.
#[derive(Debug, Clone)]
pub struct TidyReport {
    /// Moves every precondition allows.
    pub proposals: Vec<Proposal>,
    /// Moves the coupling suggests but a precondition forbids.
    pub refusals: Vec<Proposal>,
    /// Files considered.
    pub considered: usize,
    /// What the dependency graph was built from.
    pub sources: Vec<&'static str>,
}

/// Proposals for every movable file of `model`.
pub fn tidy(model: &RepoModel, options: &PlanOptions) -> TidyReport {
    let (edges, sources) = coupling::edges(model);
    let files = movable(model);
    let mut proposals = Vec::new();
    let mut refusals = Vec::new();
    for file in &files {
        if let Some((_, Some(p))) = propose(model, &edges, file, options) {
            if p.verdict.is_ok() {
                proposals.push(p);
            } else {
                refusals.push(p);
            }
        }
    }
    TidyReport {
        proposals,
        refusals,
        considered: files.len(),
        sources,
    }
}

/// Applies proposals one transaction at a time, reloading the model after each, and stops
/// at the first failure. Returns the moves that were applied.
pub fn tidy_write(
    root: &std::path::Path,
    options: &PlanOptions,
    apply: &mut dyn FnMut(&crate::plan::MoveOp) -> Result<(), RefactorError>,
) -> Result<Vec<crate::plan::MoveOp>, (Vec<crate::plan::MoveOp>, RefactorError)> {
    let mut applied = Vec::new();
    let first = RepoModel::load(root)
        .map(|m| tidy(&m, options).proposals.len())
        .map_err(|e| (Vec::new(), RefactorError::Io(e.to_string())))?;
    for _ in 0..first {
        let model = RepoModel::load(root)
            .map_err(|e| (applied.clone(), RefactorError::Io(e.to_string())))?;
        let Some(next) = tidy(&model, options).proposals.into_iter().next() else {
            break;
        };
        match apply(&next.op) {
            Ok(()) => applied.push(next.op),
            Err(e) => return Err((applied, e)),
        }
    }
    Ok(applied)
}
