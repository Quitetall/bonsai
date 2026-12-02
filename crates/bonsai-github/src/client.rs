//! The GitHub REST adapter. This is the only module that uses the HTTP library.
//!
//! `observe` is read-only. `apply` is the only mutation: it refuses without a token, refuses
//! while any required control is unknown, and refuses to replace a stronger or extended
//! `bonsai-standard-v1` ruleset.

use crate::checks::evaluate;
use crate::observation::Observation;
use crate::parse::{parse_ruleset, security_status};
use crate::profile::{GithubPolicy, RULESET_NAME};
use crate::standard_ruleset::{safe_to_replace_ruleset, standard_ruleset_payload};
use anyhow::{Context, Result};
use reqwest::blocking::Client;
use reqwest::header::{ACCEPT, AUTHORIZATION, USER_AGENT};
use serde_json::{json, Value};
use std::time::Duration;

/// A blocking GitHub API client.
pub struct GithubClient {
    client: Client,
    base: String,
    token: Option<String>,
}

impl GithubClient {
    /// Builds a client from `BONSAI_GITHUB_API_URL` (default `https://api.github.com`) and the
    /// token in `BONSAI_GITHUB_TOKEN` or `GITHUB_TOKEN`.
    pub fn from_env() -> Result<Self> {
        let token = std::env::var("BONSAI_GITHUB_TOKEN")
            .ok()
            .or_else(|| std::env::var("GITHUB_TOKEN").ok());
        Self::new(
            std::env::var("BONSAI_GITHUB_API_URL")
                .unwrap_or_else(|_| "https://api.github.com".into()),
            token,
        )
    }

    /// Builds a client for `base` with an optional bearer `token`.
    pub fn new(base: String, token: Option<String>) -> Result<Self> {
        Ok(Self {
            client: Client::builder().timeout(Duration::from_secs(20)).build()?,
            base: base.trim_end_matches('/').into(),
            token,
        })
    }

    /// Whether a credential was found; without one, `apply` refuses.
    pub fn has_token(&self) -> bool {
        self.token.is_some()
    }

    fn request(&self, method: reqwest::Method, path: &str) -> reqwest::blocking::RequestBuilder {
        let request = self
            .client
            .request(method, format!("{}{}", self.base, path))
            .header(ACCEPT, "application/vnd.github+json")
            .header(
                USER_AGENT,
                format!("bonsai-github/{}", env!("CARGO_PKG_VERSION")),
            );
        match &self.token {
            Some(token) => request.header(AUTHORIZATION, format!("Bearer {token}")),
            None => request,
        }
    }

    fn json(&self, method: reqwest::Method, path: &str, body: Option<Value>) -> Result<Value> {
        let request = self.request(method, path);
        let request = if let Some(body) = body {
            request.json(&body)
        } else {
            request
        };
        let response = request
            .send()
            .with_context(|| format!("calling GitHub {path}"))?;
        let status = response.status();
        let text = response.text().unwrap_or_default();
        anyhow::ensure!(
            status.is_success(),
            "GitHub {path} returned {status}: {text}"
        );
        serde_json::from_str(&text).with_context(|| format!("parsing GitHub response from {path}"))
    }

    /// Reads the repository, Actions permissions and rulesets into an [`Observation`]. Read-only.
    pub fn observe(&self, policy: &GithubPolicy) -> Result<Observation> {
        policy.validate()?;
        let repo = self.json(
            reqwest::Method::GET,
            &format!("/repos/{}", policy.repository),
            None,
        )?;
        let default_branch = repo
            .get("default_branch")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        anyhow::ensure!(
            !default_branch.is_empty(),
            "GitHub did not return a default branch for {}",
            policy.repository
        );
        let actions = self.json(
            reqwest::Method::GET,
            &format!("/repos/{}/actions/permissions", policy.repository),
            None,
        )?;
        let list = self.json(
            reqwest::Method::GET,
            &format!("/repos/{}/rulesets", policy.repository),
            None,
        )?;
        let mut rulesets = Vec::new();
        let mut ruleset_visibility_complete = true;
        for entry in list.as_array().cloned().unwrap_or_default() {
            let Some(id) = entry.get("id").and_then(Value::as_i64) else {
                continue;
            };
            let detail = self.json(
                reqwest::Method::GET,
                &format!("/repos/{}/rulesets/{id}", policy.repository),
                None,
            )?;
            if detail.get("bypass_actors").is_none() {
                ruleset_visibility_complete = false;
            }
            rulesets.push(parse_ruleset(&detail, &default_branch));
        }
        let security = repo.get("security_and_analysis");
        Ok(Observation {
            repository: policy.repository.clone(),
            default_branch,
            actions_enabled: actions
                .get("enabled")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            sha_pinning_required: actions
                .get("sha_pinning_required")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            dependabot_security_updates: security_status(security, "dependabot_security_updates"),
            secret_scanning: security_status(security, "secret_scanning"),
            push_protection: security_status(security, "secret_scanning_push_protection"),
            ruleset_visibility_complete,
            rulesets,
        })
    }

    /// Reconciles the Bonsai-owned standard settings. The only mutating call in this crate.
    pub fn apply(&self, policy: &GithubPolicy) -> Result<()> {
        anyhow::ensure!(
            self.has_token(),
            "refusing GitHub mutation without BONSAI_GITHUB_TOKEN or GITHUB_TOKEN"
        );
        let observation = self.observe(policy)?;
        let preflight = evaluate(policy, &observation);
        anyhow::ensure!(
            !preflight.is_unknown(),
            "refusing GitHub mutation while required controls are unknown: {}",
            preflight.rules.join(", ")
        );
        let list = self.json(
            reqwest::Method::GET,
            &format!("/repos/{}/rulesets", policy.repository),
            None,
        )?;
        let existing = list
            .as_array()
            .and_then(|items| {
                items
                    .iter()
                    .find(|item| item.get("name").and_then(Value::as_str) == Some(RULESET_NAME))
            })
            .and_then(|item| item.get("id").and_then(Value::as_i64));
        let payload = standard_ruleset_payload();
        match existing {
            Some(id) => {
                let current = self.json(
                    reqwest::Method::GET,
                    &format!("/repos/{}/rulesets/{id}", policy.repository),
                    None,
                )?;
                anyhow::ensure!(
                    safe_to_replace_ruleset(&current),
                    "refusing to replace a stronger or extended {RULESET_NAME} ruleset; preserve its controls manually before applying standard-v1"
                );
                self.json(
                    reqwest::Method::PUT,
                    &format!("/repos/{}/rulesets/{id}", policy.repository),
                    Some(payload),
                )?;
            }
            None => {
                self.json(
                    reqwest::Method::POST,
                    &format!("/repos/{}/rulesets", policy.repository),
                    Some(payload),
                )?;
            }
        }
        if !observation.actions_enabled || !observation.sha_pinning_required {
            let allowed = self
                .json(
                    reqwest::Method::GET,
                    &format!("/repos/{}/actions/permissions", policy.repository),
                    None,
                )?
                .get("allowed_actions")
                .and_then(Value::as_str)
                .unwrap_or("all")
                .to_string();
            self.json(reqwest::Method::PUT, &format!("/repos/{}/actions/permissions", policy.repository), Some(json!({"enabled": true, "allowed_actions": allowed, "sha_pinning_required": true})))?;
        }
        self.json(reqwest::Method::PATCH, &format!("/repos/{}", policy.repository), Some(json!({"security_and_analysis": {"dependabot_security_updates": {"status": "enabled"}, "secret_scanning": {"status": "enabled"}, "secret_scanning_push_protection": {"status": "enabled"}}})))?;
        Ok(())
    }
}
