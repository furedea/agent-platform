//! A Gateway wired to a fake GitHub and local remotes, and what a test needs to talk to it.

use std::path::PathBuf;
use std::sync::Arc;

use github_gateway::{Caller, Gateway, GatewayConfig};
use serde_json::{Value, json};
use tempfile::TempDir;

use super::fake_github::{Answer, FakeGithub, Route};
use super::git_fixture::Remotes;

/// The token the Gateway holds in these tests.
pub(crate) const TOKEN: &str = "ghs_this_is_a_test_token_that_must_never_leak";
/// The repository most tests act on.
pub(crate) const REPO: &str = "furedea/platform";
/// Where [`Harness::stub_branch`] puts a branch.
pub(crate) const BRANCH_TIP: &str = "9999999999999999999999999999999999999999";
/// The App's login as GitHub's REST API writes it.
pub(crate) const APP: &str = "furedea-agent[bot]";

/// What the Gateway is started with.
pub(crate) struct Options {
    pub(crate) max_payload_bytes: usize,
}

pub(crate) struct Harness {
    pub(crate) github: FakeGithub,
    pub(crate) remotes: Remotes,
    pub(crate) dir: TempDir,
    pub(crate) gateway: Arc<Gateway>,
}

/// The Gateway's answer, as JSON.
pub(crate) struct Reply {
    pub(crate) json: Value,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            max_payload_bytes: 8 * 1024 * 1024,
        }
    }
}

impl Harness {
    pub(crate) async fn start() -> Self {
        Self::start_with(&Options::default()).await
    }

    pub(crate) async fn start_with(options: &Options) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let github = FakeGithub::start().await;
        let remotes = Remotes::new(dir.path().join("remotes"));
        std::fs::write(dir.path().join("token"), format!("{TOKEN}\n")).unwrap();
        let wiring = Wiring {
            api_url: github.url(),
            remote_template: remotes.template(),
            root: dir.path().to_path_buf(),
        };
        let config = config(&wiring, options);
        let gateway = Arc::new(Gateway::new(&config).unwrap());
        Self {
            github,
            remotes,
            dir,
            gateway,
        }
    }

    /// Sends a request as an unidentified caller.
    pub(crate) async fn send(&self, request: &Value) -> Reply {
        self.send_raw(request.to_string().as_bytes()).await
    }

    /// Sends raw bytes as an unidentified caller.
    pub(crate) async fn send_raw(&self, bytes: &[u8]) -> Reply {
        let response = self.gateway.handle(bytes, Caller::unknown()).await;
        Reply {
            json: serde_json::from_slice(&response).unwrap(),
        }
    }

    /// The path of the audit log.
    pub(crate) fn audit_path(&self) -> PathBuf {
        self.dir.path().join("state").join("audit.jsonl")
    }

    /// The records of the audit log, oldest first.
    pub(crate) fn audit(&self) -> Vec<Value> {
        let text = std::fs::read_to_string(self.audit_path()).unwrap();
        text.lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    /// The path of the file holding the write token.
    pub(crate) fn token_path(&self) -> PathBuf {
        self.dir.path().join("token")
    }

    /// Makes GitHub report `default_branch` as the default of the repository.
    pub(crate) fn stub_repository(&self, repository: &str, default_branch: &str) {
        let answer = Answer::ok(&json!({ "default_branch": default_branch }));
        self.github
            .on(Route::get(&format!("/repos/{repository}")), answer);
    }

    /// Makes GitHub report `branch` of [`REPO`] as at [`BRANCH_TIP`], last pushed by `pusher` (a
    /// login).
    pub(crate) fn stub_branch(&self, branch: &str, pusher: &str) {
        let tip = BRANCH_TIP;
        let reference = Answer::ok(&json!({ "object": { "sha": tip } }));
        self.github.on(
            Route::get(&format!("/repos/{REPO}/git/ref/heads/{branch}")),
            reference,
        );
        let activity = json!([{ "actor": { "login": pusher }, "after": tip }]);
        self.github.on(
            Route::get(&format!("/repos/{REPO}/activity")),
            Answer::ok(&activity),
        );
    }

    /// Makes GitHub report `rules` as the rules of a branch of [`REPO`]; `branch_path` is the
    /// branch name as it appears in the URL.
    pub(crate) fn stub_rules(&self, branch_path: &str, rules: &Value) {
        let path = format!("/repos/{REPO}/rules/branches/{branch_path}");
        self.github.on(Route::get(&path), Answer::ok(rules));
    }
}

impl Reply {
    pub(crate) fn is_ok(&self) -> bool {
        self.json.get("code").is_none()
    }

    /// The error code of a refusal.
    pub(crate) fn code(&self) -> &str {
        self.json["code"].as_str().unwrap_or("")
    }

    pub(crate) fn message(&self) -> &str {
        self.json["message"].as_str().unwrap_or("")
    }

    pub(crate) fn github_status(&self) -> Option<u64> {
        self.json["github_status"].as_u64()
    }

    /// The operation of a success.
    pub(crate) fn op(&self) -> &str {
        self.json["op"].as_str().unwrap_or("")
    }

    /// The result of a success.
    pub(crate) fn result(&self) -> &Value {
        &self.json["result"]
    }
}

/// Sends every request, in order.
pub(crate) async fn send_all(harness: &Harness, requests: &[Value]) -> Vec<Reply> {
    let mut replies = Vec::new();
    for request in requests {
        replies.push(harness.send(request).await);
    }
    replies
}

/// Asserts that every reply is a refusal with `code`.
pub(crate) fn assert_all_refused(replies: &[Reply], code: &str) {
    for reply in replies {
        assert_eq!(reply.code(), code, "{}", reply.json);
    }
}

/// Asserts that every reply is a success.
pub(crate) fn assert_all_ok(replies: &[&Reply]) {
    for reply in replies {
        assert!(reply.is_ok(), "{}", reply.json);
    }
}

/// What the Gateway's configuration points at.
struct Wiring {
    api_url: String,
    remote_template: String,
    root: std::path::PathBuf,
}

fn config(wiring: &Wiring, options: &Options) -> GatewayConfig {
    let root = &wiring.root;
    serde_json::from_value(json!({
        "token_path": root.join("token"),
        "state_dir": root.join("state"),
        "mirrors_dir": root.join("mirrors"),
        "audit_log_path": root.join("state").join("audit.jsonl"),
        "trusted_owners": ["furedea"],
        "app_login": APP,
        "github_api_url": wiring.api_url,
        "git_remote_template": wiring.remote_template,
        "max_payload_bytes": options.max_payload_bytes,
    }))
    .unwrap()
}
