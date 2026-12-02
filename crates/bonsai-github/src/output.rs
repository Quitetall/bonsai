//! Rendering: the text and JSON forms of a compliance report, and the plan's reconciliation
//! steps. Everything goes to stdout.

use crate::report::{ComplianceReport, Verdict};
use clap::ValueEnum;
use std::io::Write;

/// Output format for a compliance report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Format {
    /// Human-readable lines.
    Text,
    /// The report as pretty-printed JSON.
    Json,
}

/// Renders `report` in `format`.
pub fn render_report(report: &ComplianceReport, format: Format) -> String {
    match format {
        Format::Json => {
            let mut text = serde_json::to_string_pretty(report).unwrap_or_else(|_| "{}".into());
            text.push('\n');
            text
        }
        Format::Text => {
            let mut text = format!(
                "GitHub compliance {} for {} ({})\n",
                match report.verdict {
                    Verdict::Pass => "PASS",
                    Verdict::Fail => "FAIL",
                    Verdict::Unknown => "UNKNOWN",
                },
                report.repository,
                report.profile
            );
            if report.rules.is_empty() {
                text.push_str("  all standard-v1 controls observed\n");
            }
            for rule in &report.rules {
                text.push_str(&format!("  · {rule}\n"));
            }
            text
        }
    }
}

/// Prints `report` to stdout in `format`.
pub fn print_report(report: &ComplianceReport, format: Format) {
    let _ = std::io::stdout().write_all(render_report(report, format).as_bytes());
}

/// The `plan:` lines for every rule that `apply` would reconcile.
pub fn reconciliation_steps(report: &ComplianceReport) -> Vec<String> {
    let mut lines = Vec::new();
    for rule in &report.rules {
        let step = match rule.as_str() {
            "github-standard-ruleset" => Some("create Bonsai-owned standard ruleset"),
            "github-actions-enabled" | "github-actions-sha-pinning" => {
                Some("enable Actions and require SHA-pinned actions")
            }
            "github-dependabot-security-updates" => Some("enable Dependabot security updates"),
            "github-secret-scanning" => Some("enable secret scanning"),
            "github-push-protection" => Some("enable secret-scanning push protection"),
            rule if rule.starts_with("github-") && !rule.ends_with("-unknown") => {
                Some("update Bonsai-owned standard ruleset after safe replacement preflight")
            }
            _ => None,
        };
        if let Some(step) = step {
            lines.push(format!("  plan: {step} ({rule})"));
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::GithubPolicy;
    use crate::report::{finalize_report, unknown_report};

    fn report(rules: &[&str]) -> ComplianceReport {
        let mut report = unknown_report(&GithubPolicy::standard("a/b".into()), "x");
        report.rules = rules.iter().map(|r| r.to_string()).collect();
        finalize_report(&mut report);
        report
    }

    #[test]
    fn text_lists_rules_or_says_all_observed() {
        assert_eq!(
            render_report(&report(&[]), Format::Text),
            "GitHub compliance PASS for a/b (standard-v1)\n  all standard-v1 controls observed\n"
        );
        assert_eq!(
            render_report(&report(&["github-no-bypass"]), Format::Text),
            "GitHub compliance FAIL for a/b (standard-v1)\n  · github-no-bypass\n"
        );
    }

    #[test]
    fn json_is_the_report_schema() {
        let text = render_report(&report(&["x-unknown"]), Format::Json);
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["schema"], "oh.bonsai/github-compliance/v1");
        assert_eq!(value["verdict"], "unknown");
    }

    #[test]
    fn steps_skip_unknown_and_non_github_rules() {
        let steps = reconciliation_steps(&report(&[
            "github-secret-scanning",
            "github-no-bypass",
            "github-secret-scanning-unknown",
            "local-note",
        ]));
        assert_eq!(steps.len(), 2);
        assert!(steps[0].contains("update Bonsai-owned standard ruleset"));
        assert_eq!(
            steps[1],
            "  plan: enable secret scanning (github-secret-scanning)"
        );
    }
}
