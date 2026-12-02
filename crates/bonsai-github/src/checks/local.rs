//! Local drift: managed files that differ from the expected bytes, and (when the policy is
//! read from a protected base) a candidate checkout that edits the policy.

use crate::managed::{candidate_policy_drift, validate_managed_files};
use crate::profile::GithubPolicy;
use crate::report::{finalize_report, ComplianceReport};
use std::path::Path;

/// Adds managed-file drift (and, when `policy_root != root`, candidate policy drift) to
/// `report`, then re-derives its verdict.
pub fn add_local_drift(
    report: &mut ComplianceReport,
    root: &Path,
    policy_root: &Path,
    policy: &GithubPolicy,
) {
    report.rules.extend(validate_managed_files(root, policy));
    if policy_root != root {
        if let Some(drift) = candidate_policy_drift(root, policy) {
            report.rules.push(drift);
        }
    }
    finalize_report(report);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::{unknown_report, Verdict};
    use tempfile::tempdir;

    #[test]
    fn missing_managed_files_fail_a_clean_report() {
        let dir = tempdir().unwrap();
        let policy = GithubPolicy::standard("a/b".into());
        let mut report = unknown_report(&policy, "x-unknown");
        report.rules.clear();
        add_local_drift(&mut report, dir.path(), dir.path(), &policy);
        assert_eq!(report.verdict, Verdict::Fail);
        assert!(report
            .rules
            .contains(&"github-managed-file:SECURITY.md".to_string()));
    }

    #[test]
    fn candidate_policy_is_compared_only_with_a_separate_policy_root() {
        let base = tempdir().unwrap();
        let candidate = tempdir().unwrap();
        let policy = GithubPolicy::standard("a/b".into());
        let mut same = unknown_report(&policy, "x");
        add_local_drift(&mut same, base.path(), base.path(), &policy);
        assert!(!same.rules.contains(&"github-policy-drift".to_string()));
        std::fs::write(
            candidate.path().join("bonsai.toml"),
            "[github]\nprofile = \"standard-v1\"\nrepository = \"x/y\"\n",
        )
        .unwrap();
        let mut split = unknown_report(&policy, "x");
        add_local_drift(&mut split, candidate.path(), base.path(), &policy);
        assert!(split.rules.contains(&"github-policy-drift".to_string()));
    }
}
