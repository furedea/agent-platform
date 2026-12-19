//! A Gateway serving a socket, wired to a fake GitHub and local remotes.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use github_gateway::{Gateway, GatewayConfig, NoOwnerVerifier, serve};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::net::UnixListener;

use super::fake_github::{Answer, FakeGithub, Route};
use super::git_fixture::{Remotes, Work};

/// The token the Gateway holds in these tests.
pub(crate) const TOKEN: &str = "ghs_this_is_a_test_token_that_must_never_leak";
/// The repository the tests act on.
pub(crate) const REPO: &str = "furedea/platform";
/// The App's login as GitHub's REST API writes it.
pub(crate) const APP: &str = "furedea-agent[bot]";
/// The branch the agent works on, and its name as it appears in a URL.
pub(crate) const BRANCH: &str = "feat/work";
pub(crate) const BRANCH_IN_URL: &str = "feat%2Fwork";
/// Where [`Harness::stub_branch`] puts a branch.
pub(crate) const BRANCH_TIP: &str = "9999999999999999999999999999999999999999";

/// How gh-gw reaches the Gateway in this environment.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    /// The gh-gw binary connects to the Gateway's Unix domain socket.
    Binary,
    /// gh-gw runs in this process and reaches the Gateway over a socket pair.
    InProcess,
}

pub(crate) struct Harness {
    pub(crate) github: FakeGithub,
    pub(crate) remotes: Remotes,
    pub(crate) dir: TempDir,
    pub(crate) gateway: Arc<Gateway>,
    pub(crate) socket: PathBuf,
    pub(crate) mode: Mode,
}

impl Harness {
    pub(crate) async fn start() -> Self {
        Self::start_with(false).await
    }

    /// Starts a Gateway; with `step_up`, pushes that change workflow files wait for the owner.
    pub(crate) async fn start_with(step_up: bool) -> Self {
        Self::start_inner(step_up, None).await
    }

    /// Starts a Gateway with `pr.auto_merge` enabled for every kind.
    pub(crate) async fn start_auto_merge() -> Self {
        Self::start_inner(false, Some(&["docs", "test", "refactor", "renovate"])).await
    }

    async fn start_inner(step_up: bool, auto_merge_allow: Option<&[&str]>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let github = FakeGithub::start().await;
        let remotes = Remotes::new(dir.path().join("remotes"));
        std::fs::write(dir.path().join("token"), format!("{TOKEN}\n")).unwrap();
        let mut config = config(dir.path(), &github.url(), &remotes.template());
        config["step_up"] = json!(step_up.then(failing_mint));
        enable_auto_merge(&mut config, auto_merge_allow);
        let config: GatewayConfig = serde_json::from_value(config).unwrap();
        let gateway = Arc::new(Gateway::new(&config, Arc::new(NoOwnerVerifier)).unwrap());
        let socket = dir.path().join("gateway.sock");
        let mode = listen(&socket, &gateway);
        Self {
            github,
            remotes,
            dir,
            gateway,
            socket,
            mode,
        }
    }

    /// The records of the audit log, oldest first; none when nothing reached the Gateway.
    pub(crate) fn audit(&self) -> Vec<Value> {
        let path = self.dir.path().join("state").join("audit.jsonl");
        let text = std::fs::read_to_string(path).unwrap_or_default();
        text.lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    /// Makes GitHub report `default_branch` as the default of [`REPO`].
    pub(crate) fn stub_repository(&self, default_branch: &str) {
        let answer = Answer::ok(&json!({ "default_branch": default_branch }));
        self.github
            .on(Route::get(&format!("/repos/{REPO}")), answer);
    }

    /// Makes GitHub report `branch` of [`REPO`] as at [`BRANCH_TIP`], last pushed by `pusher`.
    pub(crate) fn stub_branch(&self, branch: &str, pusher: &str) {
        let reference = Answer::ok(&json!({ "object": { "sha": BRANCH_TIP } }));
        let path = format!("/repos/{REPO}/git/ref/heads/{branch}");
        self.github.on(Route::get(&path), reference);
        self.stub_last_push(pusher, BRANCH_TIP);
    }

    /// Makes GitHub report the newest activity on a branch of [`REPO`] as a push by `pusher`
    /// ending at `tip`.
    pub(crate) fn stub_last_push(&self, pusher: &str, tip: &str) {
        let activity = json!([{ "actor": { "login": pusher }, "after": tip }]);
        self.github.on(
            Route::get(&format!("/repos/{REPO}/activity")),
            Answer::ok(&activity),
        );
    }
}

/// A Gateway whose repository exists on GitHub (default branch `main`, no rules on [`BRANCH`])
/// and as a remote, and an agent's working copy of it.
pub(crate) async fn with_repository() -> (Harness, Work) {
    with_repository_and(false).await
}

/// Like [`with_repository`]; with `step_up`, pushes that change workflow files wait for the owner.
pub(crate) async fn with_repository_and(step_up: bool) -> (Harness, Work) {
    let harness = Harness::start_with(step_up).await;
    let work = harness.remotes.create(REPO);
    harness.stub_repository("main");
    let rules = format!("/repos/{REPO}/rules/branches/{BRANCH_IN_URL}");
    harness
        .github
        .on(Route::get(&rules), Answer::ok(&json!([])));
    (harness, work)
}

/// A secret the Gateway's scanner recognizes, built at run time so the source holds none.
pub(crate) fn secret() -> String {
    format!("{}{}", "ghp_", "a1B2c3D4".repeat(5))
}

/// Serves the Gateway on a Unix domain socket at `socket`, or reports that this environment
/// forbids creating one, as an agent's sandbox does.
fn listen(socket: &Path, gateway: &Arc<Gateway>) -> Mode {
    match UnixListener::bind(socket) {
        Ok(listener) => {
            tokio::spawn(serve(listener, Arc::clone(gateway)));
            Mode::Binary
        }
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => Mode::InProcess,
        Err(error) => panic!("cannot listen on {}: {error}", socket.display()),
    }
}

/// Step-up approval with a mint command that never succeeds, since these tests never get as far
/// as the owner's approval.
fn enable_auto_merge(config: &mut Value, allow: Option<&[&str]>) {
    if let Some(allow) = allow {
        config["auto_merge"] = json!({ "allow": allow });
    }
}

fn failing_mint() -> Value {
    json!({ "mint_command": ["/bin/sh", "-c", "exit 1", "mint", "{repository}", "{token_dir}"] })
}

fn config(root: &Path, api_url: &str, remote_template: &str) -> Value {
    json!({
        "token_path": root.join("token"),
        "state_dir": root.join("state"),
        "mirrors_dir": root.join("mirrors"),
        "audit_log_path": root.join("state").join("audit.jsonl"),
        "trusted_owners": ["furedea"],
        "app_login": APP,
        "github_api_url": api_url,
        "git_remote_template": remote_template,
        "max_payload_bytes": 8 * 1024 * 1024,
    })
}
