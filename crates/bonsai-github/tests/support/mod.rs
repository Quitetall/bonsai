//! A fake GitHub REST server on 127.0.0.1 for tests. It never leaves the machine: tests point
//! `BONSAI_GITHUB_API_URL` at it, so no test can reach api.github.com.
#![allow(dead_code)]

use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

/// Canned responses by path, plus a log of `METHOD path` for every request received.
pub struct FakeGithub {
    /// Base URL to hand to `BONSAI_GITHUB_API_URL`.
    pub url: String,
    requests: Arc<Mutex<Vec<String>>>,
}

impl FakeGithub {
    /// Starts a server answering `routes` (path to JSON body, any method) with 200 and every
    /// other path with 404. The accept thread lives until the test process exits.
    pub fn start(routes: HashMap<String, Value>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&requests);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    continue;
                }
                let mut parts = line.split_whitespace();
                let method = parts.next().unwrap_or("").to_string();
                let path = parts.next().unwrap_or("").to_string();
                let mut length = 0usize;
                loop {
                    let mut header = String::new();
                    reader.read_line(&mut header).unwrap();
                    if header.trim().is_empty() {
                        break;
                    }
                    if let Some(value) = header.to_ascii_lowercase().strip_prefix("content-length:")
                    {
                        length = value.trim().parse().unwrap_or(0);
                    }
                }
                let mut body = vec![0u8; length];
                reader.read_exact(&mut body).unwrap();
                log.lock().unwrap().push(format!("{method} {path}"));
                let (status, text) = match routes.get(&path) {
                    Some(value) => ("200 OK", value.to_string()),
                    None => ("404 Not Found", "{\"message\":\"Not Found\"}".to_string()),
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
                    text.len()
                );
            }
        });
        FakeGithub { url, requests }
    }

    /// `METHOD path` for every request so far, in order.
    pub fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

/// The ruleset `apply` writes, as GitHub would return it.
pub fn standard_ruleset_detail() -> Value {
    json!({
        "id": 7, "name": "bonsai-standard-v1", "enforcement": "active", "bypass_actors": [],
        "conditions": {"ref_name": {"include": ["~DEFAULT_BRANCH"], "exclude": []}},
        "rules": [
            {"type": "deletion"}, {"type": "non_fast_forward"},
            {"type": "pull_request", "parameters": {
                "dismiss_stale_reviews_on_push": true, "require_code_owner_review": false,
                "require_extra_approval_for_unattributed_changes": true,
                "require_last_push_approval": false, "required_approving_review_count": 1,
                "required_review_thread_resolution": true, "required_reviewers": [],
                "allowed_merge_methods": ["squash", "merge", "rebase"]}},
            {"type": "required_status_checks", "parameters": {
                "do_not_enforce_on_create": false, "strict_required_status_checks_policy": true,
                "required_status_checks": [{"context": "bonsai compliance"}]}}
        ]
    })
}

/// Routes for `example/widget` where every standard-v1 control holds.
pub fn compliant_routes() -> HashMap<String, Value> {
    let mut routes = HashMap::new();
    routes.insert(
        "/repos/example/widget".into(),
        json!({"default_branch": "main", "security_and_analysis": {
            "dependabot_security_updates": {"status": "enabled"},
            "secret_scanning": {"status": "enabled"},
            "secret_scanning_push_protection": {"status": "enabled"}}}),
    );
    routes.insert(
        "/repos/example/widget/actions/permissions".into(),
        json!({"enabled": true, "allowed_actions": "all", "sha_pinning_required": true}),
    );
    routes.insert(
        "/repos/example/widget/rulesets".into(),
        json!([{"id": 7, "name": "bonsai-standard-v1"}]),
    );
    routes.insert(
        "/repos/example/widget/rulesets/7".into(),
        standard_ruleset_detail(),
    );
    routes
}

/// Routes with several controls broken: a bypass actor, secret scanning off, push protection
/// unreported, and Actions without SHA pinning.
pub fn drifted_routes() -> HashMap<String, Value> {
    let mut routes = compliant_routes();
    routes.insert(
        "/repos/example/widget".into(),
        json!({"default_branch": "main", "security_and_analysis": {
            "dependabot_security_updates": {"status": "enabled"},
            "secret_scanning": {"status": "disabled"}}}),
    );
    routes.insert(
        "/repos/example/widget/actions/permissions".into(),
        json!({"enabled": true, "allowed_actions": "all"}),
    );
    let mut detail = standard_ruleset_detail();
    detail["bypass_actors"] = json!([{"actor_id": 1, "actor_type": "RepositoryRole"}]);
    routes.insert("/repos/example/widget/rulesets/7".into(), detail);
    routes
}
