//! The compliance checks, one module per family, and the evaluator that runs them all.
//!
//! Every family contributes rule ids to one set; the verdict is derived from the set by
//! [`finalize_report`]. A rule ending in `-unknown` means the control could not be observed
//! and is never treated as compliance.

/// Actions permissions and pinning checks.
pub mod actions;
/// Managed-file and policy drift checks.
pub mod local;
/// Repository settings checks.
pub mod repository;
/// Branch ruleset checks.
pub mod rulesets;
/// Secret scanning and push protection checks.
pub mod security;

use crate::observation::Observation;
use crate::profile::GithubPolicy;
use crate::report::{finalize_report, ComplianceReport, Verdict, REPORT_SCHEMA};
use std::collections::BTreeSet;

/// Evaluates `observation` against `policy` and returns the finalized report.
pub fn evaluate(policy: &GithubPolicy, observation: &Observation) -> ComplianceReport {
    let mut rules = BTreeSet::new();
    repository::check(policy, observation, &mut rules);
    actions::check(observation, &mut rules);
    security::check(observation, &mut rules);
    rulesets::check(observation, &mut rules);
    let mut report = ComplianceReport {
        schema: REPORT_SCHEMA.into(),
        profile: policy.profile.as_str().into(),
        repository: observation.repository.clone(),
        default_branch: observation.default_branch.clone(),
        verdict: Verdict::Fail,
        rules: rules.into_iter().collect(),
    };
    finalize_report(&mut report);
    report
}

#[cfg(test)]
pub(crate) mod tests_support {
    use crate::observation::{Observation, RulesetObservation};

    /// An observation that satisfies every standard-v1 control.
    pub fn compliant() -> Observation {
        Observation {
            repository: "example/widget".into(),
            default_branch: "main".into(),
            actions_enabled: true,
            sha_pinning_required: true,
            dependabot_security_updates: Some(true),
            secret_scanning: Some(true),
            push_protection: Some(true),
            ruleset_visibility_complete: true,
            rulesets: vec![RulesetObservation {
                name: "bonsai-standard-v1".into(),
                enforcement: "active".into(),
                targets_default_branch: true,
                bypass_actors: 0,
                blocks_deletion: true,
                blocks_non_fast_forward: true,
                pull_request_required: true,
                approvals: 1,
                dismisses_stale_reviews: true,
                resolves_threads: true,
                extra_approval_for_unattributed_changes: true,
                strict_required_checks: true,
                required_checks: vec!["bonsai compliance".into()],
            }],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::tests_support::compliant;
    use super::*;

    #[test]
    fn complete_effective_protection_passes() {
        let report = evaluate(
            &GithubPolicy::standard("example/widget".into()),
            &compliant(),
        );
        assert!(report.is_pass(), "{report:?}");
    }

    #[test]
    fn bypass_and_missing_required_check_are_named() {
        let mut observation = compliant();
        observation.rulesets[0].bypass_actors = 1;
        observation.rulesets[0].required_checks.clear();
        let report = evaluate(
            &GithubPolicy::standard("example/widget".into()),
            &observation,
        );
        assert!(report.rules.iter().any(|rule| rule == "github-no-bypass"));
        assert!(report
            .rules
            .iter()
            .any(|rule| rule == "github-required-check"));
        assert_eq!(report.verdict, Verdict::Fail);
    }

    #[test]
    fn unknown_security_observation_never_claims_compliance() {
        let mut observation = compliant();
        observation.secret_scanning = None;
        let report = evaluate(
            &GithubPolicy::standard("example/widget".into()),
            &observation,
        );
        assert!(report.is_unknown());
    }

    #[test]
    fn incomplete_ruleset_visibility_never_claims_compliance() {
        let mut observation = compliant();
        observation.ruleset_visibility_complete = false;
        let report = evaluate(
            &GithubPolicy::standard("example/widget".into()),
            &observation,
        );
        assert!(report.is_unknown());
    }
}
