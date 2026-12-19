//! A Gateway wired to a fake GitHub and local remotes, and what a test needs to talk to it.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use github_gateway::{Caller, Gateway, GatewayConfig, OwnerNotVerified, OwnerVerifier};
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
/// The repository-scoped token the step-up mint command writes in these tests.
pub(crate) const STEP_UP_TOKEN: &str = "ghs_step_up_token_that_must_never_leak_either";

/// What the Gateway is started with.
pub(crate) struct Options {
    pub(crate) max_payload_bytes: usize,
    /// Whether pushes that change workflow files wait for the owner's approval.
    pub(crate) step_up: bool,
    /// The approval mode when step-up is configured; absent keeps the default, `admin`.
    pub(crate) step_up_mode: Option<&'static str>,
    /// Enables `pr.auto_merge` with this `max_level` when present.
    pub(crate) auto_merge_max_level: Option<&'static str>,
}

pub(crate) struct Harness {
    pub(crate) github: FakeGithub,
    pub(crate) remotes: Remotes,
    pub(crate) dir: TempDir,
    pub(crate) gateway: Arc<Gateway>,
    pub(crate) owner: Arc<FakeOwner>,
    config: GatewayConfig,
}

/// The owner at the device: confirms or refuses each prompt, and remembers what it was shown.
#[derive(Debug, Default)]
pub(crate) struct FakeOwner {
    refuses: Mutex<bool>,
    prompts: Mutex<Vec<String>>,
}

/// The Gateway's answer, as JSON.
pub(crate) struct Reply {
    pub(crate) json: Value,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            max_payload_bytes: 8 * 1024 * 1024,
            step_up: false,
            step_up_mode: None,
            auto_merge_max_level: None,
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
        stub_step_up_token(&github);
        let owner = Arc::new(FakeOwner::default());
        let gateway = start_gateway(&config, &owner);
        Self {
            github,
            remotes,
            dir,
            gateway,
            owner,
            config,
        }
    }

    /// Stops the Gateway and starts a new one on the same directories, as a restart would.
    pub(crate) fn restart(&mut self) {
        let placeholder = tempfile::tempdir().unwrap();
        let stopped = std::mem::replace(
            &mut self.gateway,
            Arc::new(
                Gateway::new(&scratch_config(placeholder.path()), self.owner.clone()).unwrap(),
            ),
        );
        drop(stopped);
        self.gateway = restart_gateway(&self.config, &self.owner);
    }

    /// Restarts the Gateway trusting only `owners`, as after a change of its configuration.
    pub(crate) fn restart_trusting(&mut self, owners: &[&str]) {
        let owners: Vec<String> = owners.iter().map(|owner| (*owner).to_owned()).collect();
        self.config.trusted_owners = github_gateway::TrustedOwners::try_from(owners).unwrap();
        self.restart();
    }

    /// Sends a request on the admin socket's handler as the owner.
    pub(crate) async fn send_admin(&self, request: &Value) -> Reply {
        let response = self
            .gateway
            .handle_admin(request.to_string().as_bytes(), Caller::unknown())
            .await;
        Reply {
            json: serde_json::from_slice(&response).unwrap(),
        }
    }

    /// The arguments each run of the step-up mint command got, one run per line.
    pub(crate) fn mint_runs(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.path().join("mint.log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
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

impl FakeOwner {
    /// Makes the owner refuse every prompt from now on.
    pub(crate) fn refuse(&self) {
        *self.refuses.lock().unwrap() = true;
    }

    /// What each prompt said, oldest first.
    pub(crate) fn prompts(&self) -> Vec<String> {
        self.prompts.lock().unwrap().clone()
    }
}

impl OwnerVerifier for FakeOwner {
    fn verify(&self, reason: &str) -> Result<(), OwnerNotVerified> {
        self.prompts.lock().unwrap().push(reason.to_owned());
        let refuses = *self.refuses.lock().unwrap();
        refuses
            .then(|| OwnerNotVerified::new("the owner cancelled"))
            .map_or(Ok(()), Err)
    }
}

fn start_gateway(config: &GatewayConfig, owner: &Arc<FakeOwner>) -> Arc<Gateway> {
    let verifier: Arc<dyn OwnerVerifier> = owner.clone();
    Arc::new(Gateway::new(config, verifier).unwrap())
}

/// Starts a Gateway on the directories of one that was just dropped. Another test of this process
/// may have forked a child that holds a copy of the dropped instance lock until it execs, so a
/// refusal as already running is retried for a moment; a real restart is a new process.
fn restart_gateway(config: &GatewayConfig, owner: &Arc<FakeOwner>) -> Arc<Gateway> {
    let started = (0..RESTART_ATTEMPTS)
        .find_map(|_| try_start(config, owner))
        .expect("the restarted Gateway found its directories still locked");
    Arc::new(started)
}

/// A Gateway, or nothing after a pause when its directories are still locked.
fn try_start(config: &GatewayConfig, owner: &Arc<FakeOwner>) -> Option<Gateway> {
    let verifier: Arc<dyn OwnerVerifier> = owner.clone();
    match Gateway::new(config, verifier) {
        Err(github_gateway::StartupError::AlreadyRunning(_)) => {
            std::thread::sleep(std::time::Duration::from_millis(20));
            None
        }
        started => Some(started.unwrap()),
    }
}

/// How often [`restart_gateway`] tries.
const RESTART_ATTEMPTS: usize = 100;

/// A configuration on directories of its own, for the Gateway that stands in during a restart.
fn scratch_config(root: &std::path::Path) -> GatewayConfig {
    let wiring = Wiring {
        api_url: "http://127.0.0.1:9".to_owned(),
        remote_template: "/nowhere/{repository}.git".to_owned(),
        root: root.to_path_buf(),
    };
    config(&wiring, &Options::default())
}

/// Makes GitHub accept the step-up token: scoped to [`REPO`] alone, and revocable.
fn stub_step_up_token(github: &FakeGithub) {
    let repositories = json!({ "total_count": 1, "repositories": [{ "full_name": REPO }] });
    github.on(
        Route::get("/installation/repositories"),
        Answer::ok(&repositories),
    );
    github.on(
        Route::delete("/installation/token"),
        Answer::status(204, &Value::Null),
    );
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
    let mut config = json!({
        "token_path": root.join("token"),
        "state_dir": root.join("state"),
        "mirrors_dir": root.join("mirrors"),
        "audit_log_path": root.join("state").join("audit.jsonl"),
        "trusted_owners": ["furedea"],
        "app_login": APP,
        "github_api_url": wiring.api_url,
        "git_remote_template": wiring.remote_template,
        "max_payload_bytes": options.max_payload_bytes,
    });
    if options.step_up {
        config["step_up"] = step_up_config(root, options.step_up_mode);
    }
    if let Some(max_level) = options.auto_merge_max_level {
        config["auto_merge"] = json!({ "max_level": max_level });
    }
    serde_json::from_value(config).unwrap()
}

/// The `step_up` configuration, with `mode` when it is named.
fn step_up_config(root: &std::path::Path, mode: Option<&str>) -> Value {
    let mut step_up = json!({ "mint_command": mint_command(root) });
    if let Some(mode) = mode {
        step_up["mode"] = json!(mode);
    }
    step_up
}

/// A mint command that logs its arguments and writes [`STEP_UP_TOKEN`] where it is told to, as
/// the mint script of dotfiles does with `--format raw`.
fn mint_command(root: &std::path::Path) -> Value {
    let log = root.join("mint.log");
    let script = format!(
        "echo \"$*\" >> '{}'; printf '%s\\n' '{STEP_UP_TOKEN}' > \"$3/token\"",
        log.display()
    );
    json!([
        "/bin/sh",
        "-c",
        script,
        "mint",
        "--repository",
        "{repository}",
        "{token_dir}"
    ])
}
