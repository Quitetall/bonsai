//! Security features: Dependabot security updates, secret scanning, push protection.
//! A feature GitHub did not report is `-unknown`, never a pass.

use crate::observation::Observation;
use std::collections::BTreeSet;

/// Adds one rule per disabled feature, or `<rule>-unknown` per unreported one.
pub fn check(observation: &Observation, rules: &mut BTreeSet<String>) {
    flag(
        rules,
        "github-dependabot-security-updates",
        observation.dependabot_security_updates,
    );
    flag(rules, "github-secret-scanning", observation.secret_scanning);
    flag(rules, "github-push-protection", observation.push_protection);
}

fn flag(rules: &mut BTreeSet<String>, rule: &str, value: Option<bool>) {
    match value {
        Some(true) => {}
        Some(false) => {
            rules.insert(rule.into());
        }
        None => {
            rules.insert(format!("{rule}-unknown"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::tests_support::compliant;

    #[test]
    fn disabled_is_a_failure_and_unreported_is_unknown() {
        let mut observation = compliant();
        observation.secret_scanning = Some(false);
        observation.push_protection = None;
        let mut rules = BTreeSet::new();
        check(&observation, &mut rules);
        assert_eq!(
            rules.into_iter().collect::<Vec<_>>(),
            ["github-push-protection-unknown", "github-secret-scanning"]
        );
    }
}
