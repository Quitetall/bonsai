//! The compliance report: a verdict and the rules that produced it.

use crate::profile::GithubPolicy;
use serde::{Deserialize, Serialize};

/// The schema id written into every JSON report.
pub const REPORT_SCHEMA: &str = "oh.bonsai/github-compliance/v1";

/// The outcome of a compliance evaluation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    /// Every control was observed and satisfied.
    Pass,
    /// At least one control is not satisfied.
    Fail,
    /// A required control could not be observed.
    Unknown,
}

/// A verdict with the sorted, de-duplicated rules behind it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComplianceReport {
    /// [`REPORT_SCHEMA`].
    pub schema: String,
    /// The profile evaluated.
    pub profile: String,
    /// `owner/repo`.
    pub repository: String,
    /// The default branch, or `unknown`.
    pub default_branch: String,
    /// The outcome.
    pub verdict: Verdict,
    /// Violated or unknown rules; a rule ending in `-unknown` makes the verdict `Unknown`.
    pub rules: Vec<String>,
}

impl ComplianceReport {
    /// Whether the verdict is [`Verdict::Pass`].
    pub fn is_pass(&self) -> bool {
        self.verdict == Verdict::Pass
    }
    /// Whether the verdict is [`Verdict::Unknown`].
    pub fn is_unknown(&self) -> bool {
        self.verdict == Verdict::Unknown
    }
}

/// A report that says nothing could be proven: one unknown rule, no remote facts.
pub fn unknown_report(policy: &GithubPolicy, rule: &str) -> ComplianceReport {
    ComplianceReport {
        schema: REPORT_SCHEMA.into(),
        profile: policy.profile.as_str().into(),
        repository: policy.repository.clone(),
        default_branch: policy
            .default_branch
            .clone()
            .unwrap_or_else(|| "unknown".into()),
        verdict: Verdict::Unknown,
        rules: vec![rule.into()],
    }
}

/// Sorts and de-duplicates the rules, then derives the verdict from them.
pub fn finalize_report(report: &mut ComplianceReport) {
    report.rules.sort();
    report.rules.dedup();
    report.verdict = if report.rules.iter().any(|rule| rule.ends_with("-unknown")) {
        Verdict::Unknown
    } else if report.rules.is_empty() {
        Verdict::Pass
    } else {
        Verdict::Fail
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(rules: &[&str]) -> ComplianceReport {
        let mut report = unknown_report(&GithubPolicy::standard("a/b".into()), "x");
        report.rules = rules.iter().map(|r| r.to_string()).collect();
        finalize_report(&mut report);
        report
    }

    #[test]
    fn no_rules_pass() {
        assert!(report(&[]).is_pass());
    }

    #[test]
    fn rules_sort_dedup_and_fail() {
        let r = report(&["b", "a", "b"]);
        assert_eq!(r.rules, ["a", "b"]);
        assert_eq!(r.verdict, Verdict::Fail);
    }

    #[test]
    fn unknown_suffix_dominates_failure() {
        assert!(report(&["a", "x-unknown"]).is_unknown());
    }

    #[test]
    fn unknown_report_uses_policy_identity() {
        let r = unknown_report(&GithubPolicy::standard("a/b".into()), "github-auth-unknown");
        assert_eq!(r.default_branch, "unknown");
        assert_eq!(r.repository, "a/b");
        assert!(r.is_unknown());
    }
}
