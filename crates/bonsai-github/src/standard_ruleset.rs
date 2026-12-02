//! The Bonsai-owned `bonsai-standard-v1` ruleset: the payload `apply` sends, and the test
//! for whether an existing ruleset of that name may be replaced without weakening it.

use crate::profile::{REQUIRED_CHECK, RULESET_NAME};
use serde_json::{json, Value};
use std::collections::BTreeSet;

/// `apply` may repair a Bonsai-owned ruleset only when replacement cannot erase a stronger
/// requirement. Extra rule types are an administrator decision, not automation input.
pub fn safe_to_replace_ruleset(value: &Value) -> bool {
    let rules = value
        .get("rules")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let known = [
        "deletion",
        "non_fast_forward",
        "pull_request",
        "required_status_checks",
    ];
    if rules.iter().any(|rule| {
        !rule
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|kind| known.contains(&kind))
    }) {
        return false;
    }
    let conditions_safe = value
        .pointer("/conditions/ref_name")
        .is_some_and(|conditions| {
            conditions.get("include").and_then(Value::as_array)
                == Some(&vec![Value::String("~DEFAULT_BRANCH".into())])
                && conditions
                    .get("exclude")
                    .and_then(Value::as_array)
                    .is_some_and(Vec::is_empty)
        });
    if !conditions_safe {
        return false;
    }
    let pr = rules
        .iter()
        .find(|rule| rule.get("type").and_then(Value::as_str) == Some("pull_request"))
        .and_then(|rule| rule.get("parameters"));
    if let Some(parameters) = pr {
        let known_parameters = [
            "dismiss_stale_reviews_on_push",
            "require_code_owner_review",
            "require_extra_approval_for_unattributed_changes",
            "require_last_push_approval",
            "required_approving_review_count",
            "required_review_thread_resolution",
            "required_reviewers",
            "allowed_merge_methods",
        ];
        if parameters.as_object().is_none_or(|object| {
            object
                .keys()
                .any(|key| !known_parameters.contains(&key.as_str()))
        }) || parameters
            .get("required_reviewers")
            .and_then(Value::as_array)
            .is_some_and(|reviewers| !reviewers.is_empty())
        {
            return false;
        }
        if parameters
            .get("required_approving_review_count")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            > 1
            || parameters
                .get("require_code_owner_review")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            || parameters
                .get("require_last_push_approval")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        {
            return false;
        }
        let allowed: BTreeSet<_> = parameters
            .get("allowed_merge_methods")
            .and_then(Value::as_array)
            .map(|methods| methods.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        if !allowed.is_empty() && allowed != BTreeSet::from(["merge", "rebase", "squash"]) {
            return false;
        }
    }
    let checks = rules
        .iter()
        .find(|rule| rule.get("type").and_then(Value::as_str) == Some("required_status_checks"))
        .and_then(|rule| rule.get("parameters"));
    if let Some(parameters) = checks {
        let known_parameters = [
            "do_not_enforce_on_create",
            "strict_required_status_checks_policy",
            "required_status_checks",
        ];
        if parameters.as_object().is_none_or(|object| {
            object
                .keys()
                .any(|key| !known_parameters.contains(&key.as_str()))
        }) {
            return false;
        }
        let contexts: BTreeSet<_> = parameters
            .get("required_status_checks")
            .and_then(Value::as_array)
            .map(|checks| {
                checks
                    .iter()
                    .filter_map(|check| check.get("context").and_then(Value::as_str))
                    .collect()
            })
            .unwrap_or_default();
        if !contexts.is_empty() && contexts != BTreeSet::from([REQUIRED_CHECK]) {
            return false;
        }
        let bindings_safe = parameters
            .get("required_status_checks")
            .and_then(Value::as_array)
            .is_none_or(|checks| {
                checks.iter().all(|check| {
                    check.as_object().is_some_and(|object| {
                        object.keys().all(|key| key == "context")
                            && object.get("context").and_then(Value::as_str).is_some()
                    })
                })
            });
        if !bindings_safe {
            return false;
        }
    }
    true
}

/// The ruleset body `apply` creates or replaces: no bypass actors, deletion and force-push
/// blocked, one approval, stale-review dismissal, resolved threads, strict required checks.
pub fn standard_ruleset_payload() -> Value {
    json!({
        "name": RULESET_NAME, "target": "branch", "enforcement": "active", "bypass_actors": [],
        "conditions": {"ref_name": {"include": ["~DEFAULT_BRANCH"], "exclude": []}},
        "rules": [
            {"type": "deletion"}, {"type": "non_fast_forward"},
            {"type": "pull_request", "parameters": {"dismiss_stale_reviews_on_push": true, "require_code_owner_review": false, "require_extra_approval_for_unattributed_changes": true, "require_last_push_approval": false, "required_approving_review_count": 1, "required_review_thread_resolution": true, "required_reviewers": [], "allowed_merge_methods": ["squash", "merge", "rebase"]}},
            {"type": "required_status_checks", "parameters": {"do_not_enforce_on_create": false, "strict_required_status_checks_policy": true, "required_status_checks": [{"context": REQUIRED_CHECK}]}}
        ]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_ruleset_payload_has_only_safe_baseline_controls() {
        let payload = standard_ruleset_payload();
        assert_eq!(payload["name"], RULESET_NAME);
        assert_eq!(payload["bypass_actors"], json!([]));
        assert_eq!(
            payload["rules"][2]["parameters"]["required_approving_review_count"],
            1
        );
        assert_eq!(
            payload["rules"][3]["parameters"]["required_status_checks"][0]["context"],
            REQUIRED_CHECK
        );
    }

    #[test]
    fn apply_refuses_to_replace_stronger_or_extended_ruleset() {
        let stronger = json!({"rules": [{"type": "pull_request", "parameters": {"required_approving_review_count": 2}}]});
        let extended = json!({"rules": [{"type": "required_signatures"}]});
        let scoped_reviewers = json!({"rules": [{"type": "pull_request", "parameters": {"required_reviewers": [{"reviewer": "@org/team"}]}}]});
        let check_binding = json!({"rules": [{"type": "required_status_checks", "parameters": {"required_status_checks": [{"context": REQUIRED_CHECK, "integration_id": 42}]}}]});
        let all_branches = json!({"rules": [], "conditions": {}});
        assert!(!safe_to_replace_ruleset(&stronger));
        assert!(!safe_to_replace_ruleset(&extended));
        assert!(!safe_to_replace_ruleset(&scoped_reviewers));
        assert!(!safe_to_replace_ruleset(&check_binding));
        assert!(!safe_to_replace_ruleset(&all_branches));
        assert!(safe_to_replace_ruleset(
            &json!({"conditions": {"ref_name": {"include": ["~DEFAULT_BRANCH"], "exclude": []}}, "rules": [{"type": "pull_request", "parameters": {"required_approving_review_count": 0}}]})
        ));
    }
}
