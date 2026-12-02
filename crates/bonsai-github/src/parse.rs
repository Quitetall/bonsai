//! Pure JSON-to-observation parsing for GitHub API responses. No I/O lives here.

use crate::observation::RulesetObservation;
use serde_json::Value;

/// The `enabled`/`disabled` status of one `security_and_analysis` control, or `None` when
/// GitHub did not report it.
pub fn security_status(security: Option<&Value>, name: &str) -> Option<bool> {
    security
        .and_then(|value| value.get(name))
        .and_then(|value| value.get("status"))
        .and_then(Value::as_str)
        .map(|status| status == "enabled")
}

/// Reads one ruleset detail response into the facts the compliance checks need.
pub fn parse_ruleset(value: &Value, default_branch: &str) -> RulesetObservation {
    let rules = value
        .get("rules")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let find = |kind: &str| {
        rules
            .iter()
            .find(|rule| rule.get("type").and_then(Value::as_str) == Some(kind))
    };
    let pr = find("pull_request").and_then(|rule| rule.get("parameters"));
    let checks = find("required_status_checks").and_then(|rule| rule.get("parameters"));
    let targets = value
        .pointer("/conditions/ref_name/include")
        .and_then(Value::as_array)
        .map(|items| {
            items.iter().any(|item| {
                item.as_str() == Some("~DEFAULT_BRANCH")
                    || item.as_str() == Some(default_branch)
                    || item.as_str() == Some(&format!("refs/heads/{default_branch}"))
            })
        })
        .unwrap_or(false);
    RulesetObservation {
        name: value
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .into(),
        enforcement: value
            .get("enforcement")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .into(),
        targets_default_branch: targets,
        bypass_actors: value
            .get("bypass_actors")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or(0),
        blocks_deletion: find("deletion").is_some(),
        blocks_non_fast_forward: find("non_fast_forward").is_some(),
        pull_request_required: pr.is_some(),
        approvals: pr
            .and_then(|p| p.get("required_approving_review_count"))
            .and_then(Value::as_u64)
            .unwrap_or(0) as u32,
        dismisses_stale_reviews: pr
            .and_then(|p| p.get("dismiss_stale_reviews_on_push"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        resolves_threads: pr
            .and_then(|p| p.get("required_review_thread_resolution"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        extra_approval_for_unattributed_changes: pr
            .and_then(|p| p.get("require_extra_approval_for_unattributed_changes"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        strict_required_checks: checks
            .and_then(|p| p.get("strict_required_status_checks_policy"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        required_checks: checks
            .and_then(|p| p.get("required_status_checks"))
            .and_then(Value::as_array)
            .map(|checks| {
                checks
                    .iter()
                    .filter_map(|check| {
                        check
                            .get("context")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    })
                    .collect()
            })
            .unwrap_or_default(),
    }
}
