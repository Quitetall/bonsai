//! Bonsai's rules. [`registry`] lists every rule id; each other module evaluates one family
//! of rules over a [`RepoModel`](bonsai_arch_model::RepoModel).

/// Blueprint locks, contracts and evolution.
pub mod blueprints;
/// `[rules]` conformance.
pub mod conformance;
/// `[[contract]]` rules.
pub mod contracts;
/// Every registered rule.
pub mod registry;

pub use registry::{lookup, REGISTRY};

use bonsai_arch_core::Finding;
use bonsai_arch_model::RepoModel;

/// Every finding the `check` gate considers, before allow-lists and diff scoping.
pub fn gate(model: &RepoModel) -> Vec<Finding> {
    let mut out = contracts::evaluate(model);
    out.extend(conformance::evaluate(model));
    out.extend(blueprints::evaluate(model));
    out
}
