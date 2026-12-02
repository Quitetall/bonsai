//! Repository identity: the observed repository and default branch are the ones the policy names.

use crate::observation::Observation;
use crate::profile::GithubPolicy;
use std::collections::BTreeSet;

/// Adds `github-repository-identity` and `github-default-branch` when they do not match.
pub fn check(policy: &GithubPolicy, observation: &Observation, rules: &mut BTreeSet<String>) {
    if policy.repository != observation.repository {
        rules.insert("github-repository-identity".into());
    }
    if let Some(expected) = &policy.default_branch {
        if expected != &observation.default_branch {
            rules.insert("github-default-branch".into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::tests_support::compliant;

    #[test]
    fn identity_and_branch_mismatches_are_flagged() {
        let mut policy = GithubPolicy::standard("example/widget".into());
        policy.default_branch = Some("trunk".into());
        let mut rules = BTreeSet::new();
        check(&policy, &compliant(), &mut rules);
        assert_eq!(
            rules.into_iter().collect::<Vec<_>>(),
            ["github-default-branch"]
        );

        let mut observation = compliant();
        observation.repository = "other/repo".into();
        let mut rules = BTreeSet::new();
        check(&policy, &observation, &mut rules);
        assert!(rules.contains("github-repository-identity"));
    }

    #[test]
    fn unpinned_branch_is_not_checked() {
        let mut rules = BTreeSet::new();
        check(
            &GithubPolicy::standard("example/widget".into()),
            &compliant(),
            &mut rules,
        );
        assert!(rules.is_empty());
    }
}
