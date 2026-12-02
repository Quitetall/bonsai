//! Rulesets: the Bonsai-owned standard ruleset exists, is active on the default branch, and
//! carries every required control. Hidden ruleset detail is `-unknown`.

use crate::observation::Observation;
use crate::profile::{REQUIRED_CHECK, RULESET_NAME};
use std::collections::BTreeSet;

/// Adds the `github-ruleset-visibility-unknown`, `github-standard-ruleset` and per-control
/// rules (`github-no-bypass`, `github-deletion-protection`, ...) that are unmet.
pub fn check(observation: &Observation, rules: &mut BTreeSet<String>) {
    if !observation.ruleset_visibility_complete {
        rules.insert("github-ruleset-visibility-unknown".into());
    }

    let matching: Vec<_> = observation
        .rulesets
        .iter()
        .filter(|rule| {
            rule.name == RULESET_NAME && rule.enforcement == "active" && rule.targets_default_branch
        })
        .collect();
    if matching.is_empty() {
        rules.insert("github-standard-ruleset".into());
    }
    let protected = matching.iter().any(|rule| {
        rule.bypass_actors == 0
            && rule.blocks_deletion
            && rule.blocks_non_fast_forward
            && rule.pull_request_required
            && rule.approvals >= 1
            && rule.dismisses_stale_reviews
            && rule.resolves_threads
            && rule.extra_approval_for_unattributed_changes
            && rule.strict_required_checks
            && rule
                .required_checks
                .iter()
                .any(|check| check == REQUIRED_CHECK)
    });
    if !protected && !matching.is_empty() {
        let rule = matching[0];
        if rule.bypass_actors != 0 {
            rules.insert("github-no-bypass".into());
        }
        if !rule.blocks_deletion {
            rules.insert("github-deletion-protection".into());
        }
        if !rule.blocks_non_fast_forward {
            rules.insert("github-force-push-protection".into());
        }
        if !rule.pull_request_required || rule.approvals < 1 {
            rules.insert("github-pull-request-review".into());
        }
        if !rule.dismisses_stale_reviews {
            rules.insert("github-stale-review-dismissal".into());
        }
        if !rule.resolves_threads {
            rules.insert("github-resolved-threads".into());
        }
        if !rule.extra_approval_for_unattributed_changes {
            rules.insert("github-unattributed-approval".into());
        }
        if !rule.strict_required_checks {
            rules.insert("github-strict-required-checks".into());
        }
        if !rule
            .required_checks
            .iter()
            .any(|check| check == REQUIRED_CHECK)
        {
            rules.insert("github-required-check".into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::tests_support::compliant;

    fn run(observation: &Observation) -> Vec<String> {
        let mut rules = BTreeSet::new();
        check(observation, &mut rules);
        rules.into_iter().collect()
    }

    #[test]
    fn compliant_ruleset_adds_nothing() {
        assert!(run(&compliant()).is_empty());
    }

    #[test]
    fn missing_standard_ruleset_is_one_rule() {
        let mut observation = compliant();
        observation.rulesets[0].enforcement = "evaluate".into();
        assert_eq!(run(&observation), ["github-standard-ruleset"]);
        observation.rulesets.clear();
        assert_eq!(run(&observation), ["github-standard-ruleset"]);
    }

    #[test]
    fn every_weakened_control_has_its_own_rule() {
        let mut observation = compliant();
        let r = &mut observation.rulesets[0];
        r.bypass_actors = 1;
        r.blocks_deletion = false;
        r.blocks_non_fast_forward = false;
        r.pull_request_required = false;
        r.dismisses_stale_reviews = false;
        r.resolves_threads = false;
        r.extra_approval_for_unattributed_changes = false;
        r.strict_required_checks = false;
        r.required_checks.clear();
        assert_eq!(
            run(&observation),
            [
                "github-deletion-protection",
                "github-force-push-protection",
                "github-no-bypass",
                "github-pull-request-review",
                "github-required-check",
                "github-resolved-threads",
                "github-stale-review-dismissal",
                "github-strict-required-checks",
                "github-unattributed-approval",
            ]
        );
    }

    #[test]
    fn zero_approvals_fail_the_review_rule() {
        let mut observation = compliant();
        observation.rulesets[0].approvals = 0;
        assert_eq!(run(&observation), ["github-pull-request-review"]);
    }

    #[test]
    fn hidden_ruleset_detail_is_unknown() {
        let mut observation = compliant();
        observation.ruleset_visibility_complete = false;
        assert_eq!(run(&observation), ["github-ruleset-visibility-unknown"]);
    }
}
