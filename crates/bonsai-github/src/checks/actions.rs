//! GitHub Actions: enabled, and restricted to SHA-pinned actions.

use crate::observation::Observation;
use std::collections::BTreeSet;

/// Adds `github-actions-enabled` and `github-actions-sha-pinning` when unmet.
pub fn check(observation: &Observation, rules: &mut BTreeSet<String>) {
    if !observation.actions_enabled {
        rules.insert("github-actions-enabled".into());
    }
    if !observation.sha_pinning_required {
        rules.insert("github-actions-sha-pinning".into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::tests_support::compliant;

    #[test]
    fn disabled_actions_and_missing_pinning_are_flagged() {
        let mut observation = compliant();
        observation.actions_enabled = false;
        observation.sha_pinning_required = false;
        let mut rules = BTreeSet::new();
        check(&observation, &mut rules);
        assert_eq!(
            rules.into_iter().collect::<Vec<_>>(),
            ["github-actions-enabled", "github-actions-sha-pinning"]
        );
        let mut rules = BTreeSet::new();
        check(&compliant(), &mut rules);
        assert!(rules.is_empty());
    }
}
