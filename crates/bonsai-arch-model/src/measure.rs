//! One measurement of a repository: every leanness and health signal, computed once. `lean`
//! prints it and the `check` ratchet judges it, so the two cannot disagree.

use crate::clones::{function_clones, redundant_copies, CloneGroup};
use crate::coverage::{coverage, Coverage};
use crate::dead::{dead_code, DeadItem};
use crate::forgotten::{undocumented, unwired, Undocumented, Unwired};
use crate::lean::{self, LeanReport};
use crate::scan::Scan;
use crate::structure::{misplaced, structure_cycles};
use crate::RepoModel;
use bonsai_arch_scip::Misplacement;

/// Everything `lean` knows about a repository except near duplicates.
#[derive(Debug, Clone)]
pub struct Measurement {
    /// The ratchet's numbers.
    pub report: LeanReport,
    /// The content scan, for the near-duplicate pass.
    pub scan: Scan,
    /// Function clone groups.
    pub clones: Vec<CloneGroup>,
    /// Dead items; `None` when no package is covered by an index.
    pub dead: Option<Vec<DeadItem>>,
    /// Which packages an index covers.
    pub coverage: Coverage,
    /// Misplaced files; `None` without an index.
    pub misplaced: Option<Vec<Misplacement>>,
    /// Reportable dependency cycles; `None` without any dependency graph.
    pub cycles: Option<Vec<Vec<String>>>,
    /// Source files no build target reaches.
    pub unwired: Vec<Unwired>,
    /// Public items without documentation.
    pub undocumented: Vec<Undocumented>,
}

impl Measurement {
    /// Measures `model`.
    pub fn run(model: &RepoModel) -> Measurement {
        let scan = model.scan();
        let allow = model
            .config
            .health
            .as_ref()
            .map_or(&[][..], |h| h.allow_duplicates.as_slice());
        let tree = model.capability_tree();
        let mut report = lean::analyze(&tree, &scan, allow);
        let clones = function_clones(model);
        report.clone_copies = redundant_copies(&clones);
        let coverage = coverage(model);
        let dead = dead_code(model, &coverage);
        let misplaced = misplaced(model);
        report.dead_code = dead.as_ref().map(Vec::len);
        report.misplaced = misplaced.as_ref().map(Vec::len);
        Measurement {
            cycles: structure_cycles(model),
            unwired: unwired(model),
            undocumented: undocumented(model),
            report,
            scan,
            clones,
            dead,
            coverage,
            misplaced,
        }
    }
}

impl Measurement {
    /// Near-duplicate file pairs, leaving out files matched by `[health] allow_duplicates`.
    pub fn near_duplicates(&self, model: &RepoModel) -> Vec<crate::near::NearDup> {
        let allow = model
            .config
            .health
            .as_ref()
            .map_or(&[][..], |h| h.allow_duplicates.as_slice());
        crate::near::near_duplicates(&model.root, &self.scan, &|f| {
            crate::lean::is_allowed(allow, f)
        })
    }
}
