//! What was observed about a repository: the input to every check.

use serde::{Deserialize, Serialize};

/// One ruleset, reduced to the facts the checks need.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RulesetObservation {
    /// The ruleset's name.
    pub name: String,
    /// `active`, `evaluate`, or `disabled`.
    pub enforcement: String,
    /// Whether the ruleset applies to the default branch.
    pub targets_default_branch: bool,
    /// How many bypass actors the ruleset lists.
    pub bypass_actors: usize,
    /// A `deletion` rule is present.
    pub blocks_deletion: bool,
    /// A `non_fast_forward` rule is present.
    pub blocks_non_fast_forward: bool,
    /// A `pull_request` rule is present.
    pub pull_request_required: bool,
    /// Required approving reviews.
    pub approvals: u32,
    /// Pushes dismiss stale approvals.
    pub dismisses_stale_reviews: bool,
    /// Review threads must be resolved before merging.
    pub resolves_threads: bool,
    /// Unattributed changes need an extra approval.
    pub extra_approval_for_unattributed_changes: bool,
    /// Branches must be up to date before merging.
    pub strict_required_checks: bool,
    /// Contexts of the required status checks.
    pub required_checks: Vec<String>,
}

/// The remote state of one repository. `None` means GitHub did not say.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Observation {
    /// `owner/repo` as GitHub reports it.
    pub repository: String,
    /// The default branch name.
    pub default_branch: String,
    /// GitHub Actions is enabled.
    pub actions_enabled: bool,
    /// Actions must be pinned to a commit SHA.
    pub sha_pinning_required: bool,
    /// Dependabot security updates.
    pub dependabot_security_updates: Option<bool>,
    /// Secret scanning.
    pub secret_scanning: Option<bool>,
    /// Secret-scanning push protection.
    pub push_protection: Option<bool>,
    /// GitHub omitted one or more ruleset details required to prove no bypass exists.
    pub ruleset_visibility_complete: bool,
    /// Every ruleset on the repository.
    pub rulesets: Vec<RulesetObservation>,
}
