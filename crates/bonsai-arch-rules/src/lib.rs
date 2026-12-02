//! Bonsai's rules. [`registry`] lists every rule id; each other module evaluates one family
//! of rules over a [`RepoModel`](bonsai_arch_model::RepoModel).

/// Blueprint locks, contracts and evolution.
pub mod blueprints;
/// `[rules]` conformance.
pub mod conformance;
/// `[[contract]]` rules.
pub mod contracts;
/// The findings of `lean`.
pub mod health;
/// `tree-invariant` and `leanness-ratchet`.
pub mod leanness;
/// `lean migrate`.
pub mod migrate;
/// Every registered rule.
pub mod registry;

pub use registry::{lookup, REGISTRY};

use bonsai_arch_core::Finding;
use bonsai_arch_model::RepoModel;

/// Every finding the `check` gate considers, before allow-lists and diff scoping. Fails
/// when `bonsai.lean.json` exists but cannot be read: a ratchet that cannot be read must not
/// pass silently.
pub fn gate(model: &RepoModel) -> Result<Vec<Finding>, bonsai_arch_config::Error> {
    let mut out = leanness::tree_invariant(model);
    out.extend(leanness::leanness_ratchet(model)?);
    out.extend(contracts::evaluate(model));
    out.extend(conformance::evaluate(model));
    out.extend(blueprints::evaluate(model));
    Ok(out)
}
