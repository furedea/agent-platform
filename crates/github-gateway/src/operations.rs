//! The operations of the protocol: each checks its request against the Gateway's configuration
//! and GitHub's state, then carries it out.

pub(crate) mod approval;
mod approved_push;
mod auto_merge;
mod comment;
mod fetch;
mod issue;
mod pull_request;
mod push;
mod review_comments;
mod review_thread;
mod workflow_run;

use std::collections::HashSet;
use std::sync::{Arc, Mutex, PoisonError};

use github_gateway_protocol::{ErrorCode, Repository, Request, Response};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::approval::{ApprovalStore, Clock};
use crate::audit::{ApprovalStep, AuditLog, AutoMergeAudit};
use crate::branch_ownership::BranchOwnership;
use crate::config::{
    AppLogin, AutoMergeConfig, GatewayConfig, StepUpConfig, StepUpMode, TrustedOwners,
};
use crate::error::{Outcome, Refusal};
use crate::github_client::GithubClient;
use crate::mirror::Mirrors;
use crate::owner_verification::OwnerVerifier;
use crate::push_ledger::PushLedger;
use crate::request_summary::RequestSummary;
use crate::secrets::find_secret;
use crate::step_up::{MintCommandIssuer, StepUpIssuer};
use crate::token::TokenFile;

/// The directory in the state directory where step-up tokens are written, each for a moment.
const STEP_UP_DIR: &str = "step_up";

/// Why the Gateway cannot start.
#[derive(Debug, thiserror::Error)]
pub enum StartupError {
    /// A file or directory the Gateway keeps state in cannot be used.
    #[error("cannot prepare {what}: {source}")]
    State {
        /// What the Gateway was preparing.
        what: &'static str,
        /// What went wrong.
        source: std::io::Error,
    },
    /// Another Gateway is running with the same state directory.
    #[error("another Gateway is already using {0}")]
    AlreadyRunning(std::path::PathBuf),
    /// The HTTP client for GitHub cannot be built.
    #[error("cannot build the GitHub client: {0}")]
    HttpClient(#[from] reqwest::Error),
}

/// Everything an operation needs.
#[derive(Debug)]
pub(crate) struct Operations {
    github: GithubClient,
    app: AppLogin,
    trusted_owners: TrustedOwners,
    ownership: BranchOwnership,
    mirrors: Mirrors,
    max_bundle_bytes: usize,
    max_payload_bytes: usize,
    approvals: ApprovalStore,
    /// Present when pushes that change workflow files wait for the owner's approval.
    step_up: Option<Box<dyn StepUpIssuer>>,
    /// Present when `pr.auto_merge` is enabled in Gateway configuration.
    auto_merge: Option<AutoMergeConfig>,
    /// Repository names with an in-flight `pr.auto_merge` request in this process.
    auto_merge_locks: Arc<Mutex<HashSet<String>>>,
    /// How the owner approves a held push when step-up is configured.
    step_up_mode: Option<StepUpMode>,
    /// Asks the owner before an approval is used.
    verifier: Arc<dyn OwnerVerifier>,
    audit: Arc<AuditLog>,
}

impl Operations {
    /// The operations configured by `config`, auditing to `audit`, asking the owner with
    /// `verifier`.
    pub(crate) fn new(
        config: &GatewayConfig,
        audit: Arc<AuditLog>,
        verifier: Arc<dyn OwnerVerifier>,
    ) -> Result<Self, StartupError> {
        let token = TokenFile::at(config.token_path.clone());
        let github = GithubClient::new(config.api_url(), token)?;
        let ledger = PushLedger::open(&config.state_dir).map_err(|source| StartupError::State {
            what: "the push ledger",
            source,
        })?;
        let approvals =
            ApprovalStore::open(&config.state_dir, Clock::system()).map_err(approvals_unusable)?;
        remove_step_up_tokens(&config.state_dir.join(STEP_UP_DIR))?;
        let step_up = config
            .step_up
            .as_ref()
            .map(|step_up| issuer_for(step_up, config, &github));
        let step_up_mode = config.step_up.as_ref().map(|step_up| step_up.mode);
        Ok(Self {
            approvals,
            step_up,
            auto_merge: config.auto_merge.clone(),
            auto_merge_locks: Arc::new(Mutex::new(HashSet::new())),
            step_up_mode,
            verifier,
            audit,
            ownership: BranchOwnership::new(ledger, github.clone(), config.app_login.clone()),
            mirrors: Mirrors::new(
                config.mirrors_dir.clone(),
                config.git_remote_template.clone(),
            ),
            max_bundle_bytes: config.max_bundle_bytes(),
            max_payload_bytes: config.max_payload_bytes,
            app: config.app_login.clone(),
            trusted_owners: config.trusted_owners.clone(),
            github,
        })
    }

    /// Carries out `request`, which has parsed, if the repository is trusted.
    pub(crate) async fn execute(
        &self,
        request: &Request,
        summary: &RequestSummary,
    ) -> Outcome<Response> {
        require_trusted(&self.trusted_owners, summary.repository())?;
        dispatch(self, request).await
    }

    /// Records a step an approval took in the audit log.
    pub(crate) fn audit_step(&self, step: &ApprovalStep<'_>) {
        self.audit.record_approval(step);
    }

    /// Records one auto-merge evaluation in the audit log.
    pub(crate) fn audit_auto_merge(&self, evaluation: &AutoMergeAudit<'_>) {
        self.audit.record_auto_merge(evaluation);
    }

    /// Takes the per-repository `pr.auto_merge` lock without waiting, or returns `None` when
    /// another request for the same repository still holds it.
    pub(crate) fn try_lock_auto_merge(&self, repository: &Repository) -> Option<AutoMergeLock> {
        let key = repository.as_str().to_ascii_lowercase();
        let mut held = lock_unpoisoned(&self.auto_merge_locks);
        held.insert(key.clone()).then(|| AutoMergeLock {
            held: Arc::clone(&self.auto_merge_locks),
            key,
        })
    }
}

/// The in-process per-repository serialization lock of one `pr.auto_merge` request. Dropping it
/// releases the repository for the next request.
pub(crate) struct AutoMergeLock {
    held: Arc<Mutex<HashSet<String>>>,
    key: String,
}

impl Drop for AutoMergeLock {
    fn drop(&mut self) {
        lock_unpoisoned(&self.held).remove(&self.key);
    }
}

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Removes the step-up token directories a stopped Gateway may have left, so no token outlives
/// the process that minted it on disk.
fn remove_step_up_tokens(dir: &std::path::Path) -> Result<(), StartupError> {
    match std::fs::remove_dir_all(dir) {
        Err(source) if source.kind() != std::io::ErrorKind::NotFound => Err(StartupError::State {
            what: "the step-up token directory",
            source,
        }),
        Err(_) | Ok(()) => Ok(()),
    }
}

fn approvals_unusable(source: std::io::Error) -> StartupError {
    StartupError::State {
        what: "the approval store",
        source,
    }
}

/// The issuer of step-up tokens `step_up` configures, with token directories in the state
/// directory.
fn issuer_for(
    step_up: &StepUpConfig,
    config: &GatewayConfig,
    github: &GithubClient,
) -> Box<dyn StepUpIssuer> {
    let issuer = MintCommandIssuer::new(
        step_up.mint_command.clone(),
        config.state_dir.join(STEP_UP_DIR),
        github.clone(),
    );
    Box::new(issuer)
}

/// Refuses a repository whose owner is not trusted.
fn require_trusted(owners: &TrustedOwners, repository: &Repository) -> Outcome<()> {
    if owners.allows(repository) {
        Ok(())
    } else {
        Err(Refusal::gateway(
            ErrorCode::RepositoryNotAllowed,
            format!("{} is not owned by a trusted account", repository.as_str()),
        ))
    }
}

#[expect(
    clippy::cognitive_complexity,
    reason = "a flat table with one arm per operation of the closed protocol list"
)]
async fn dispatch(ops: &Operations, request: &Request) -> Outcome<Response> {
    match request {
        Request::GitPush(p) => push::git_push(ops, p).await.map(Response::GitPush),
        Request::PrCreate(p) => pull_request::create(ops, p).await.map(Response::PrCreate),
        Request::PrEdit(p) => pull_request::edit(ops, p).await.map(Response::PrEdit),
        Request::PrComment(p) => comment::comment_on(ops, p).await.map(Response::PrComment),
        Request::IssueComment(p) => comment::comment_on(ops, p)
            .await
            .map(Response::IssueComment),
        Request::CommentEdit(p) => comment::edit(ops, p).await.map(Response::CommentEdit),
        Request::IssueCreate(p) => issue::create(ops, p).await.map(Response::IssueCreate),
        Request::IssueEdit(p) => issue::edit(ops, p).await.map(Response::IssueEdit),
        Request::ReviewThreadReply(p) => review_thread::reply(ops, p)
            .await
            .map(Response::ReviewThreadReply),
        Request::ReviewThreadResolve(p) => review_thread::resolve(ops, p)
            .await
            .map(Response::ReviewThreadResolve),
        Request::PrRead(p) => pull_request::read(ops, p).await.map(Response::PrRead),
        Request::RunList(p) => workflow_run::list(ops, p).await.map(Response::RunList),
        Request::RunView(p) => workflow_run::view(ops, p).await.map(Response::RunView),
        Request::RunLogs(p) => workflow_run::logs(ops, p).await.map(Response::RunLogs),
        Request::RunRerunFailed(p) => workflow_run::rerun_failed(ops, p)
            .await
            .map(Response::RunRerunFailed),
        Request::RepoFetch(p) => fetch::repo_fetch(ops, p).await.map(Response::RepoFetch),
        Request::ApprovalStatus(p) => approval::status(ops, p).map(Response::ApprovalStatus),
        Request::PrAutoMerge(p) => auto_merge::auto_merge(ops, p)
            .await
            .map(Response::PrAutoMerge),
    }
}

/// Refuses unless `login`, an author GitHub reported, is the App.
fn require_app_author(app: &AppLogin, what: &str, login: Option<&str>) -> Outcome<()> {
    if login.is_some_and(|login| app.matches(login)) {
        Ok(())
    } else {
        Err(Refusal::gateway(
            ErrorCode::NotAppAuthored,
            format!("{what} was not written by the GitHub App"),
        ))
    }
}

/// Refuses text that holds a credential. `field` names the text for the agent.
fn refuse_secret(field: &str, text: &str) -> Outcome<()> {
    match find_secret(text.as_bytes()) {
        Some(kind) => Err(Refusal::gateway(
            ErrorCode::SecretDetected,
            format!("the {field} contains {}", kind.description()),
        )),
        None => Ok(()),
    }
}

/// Refuses an optional text that holds a credential.
fn refuse_secret_in(field: &str, text: Option<&str>) -> Outcome<()> {
    text.map_or(Ok(()), |text| refuse_secret(field, text))
}

/// Builds a protocol value from JSON assembled out of GitHub's answer.
fn from_github<T: DeserializeOwned>(value: Value) -> Outcome<T> {
    serde_json::from_value(value).map_err(|error| {
        Refusal::internal(format!("GitHub's data does not fit the protocol: {error}"))
    })
}

/// The text at `pointer` in GitHub's answer.
fn text_at<'a>(value: &'a Value, pointer: &str) -> Outcome<&'a str> {
    value
        .pointer(pointer)
        .and_then(Value::as_str)
        .ok_or_else(|| Refusal::internal(format!("GitHub's answer has no text at {pointer}")))
}

/// The number at `pointer` in GitHub's answer.
fn number_at(value: &Value, pointer: &str) -> Outcome<u64> {
    value
        .pointer(pointer)
        .and_then(Value::as_u64)
        .ok_or_else(|| Refusal::internal(format!("GitHub's answer has no number at {pointer}")))
}

/// `value` without its `null` members, because the protocol writes an absent value as no member.
fn without_nulls(value: Value) -> Value {
    if let Value::Object(members) = value {
        Value::Object(
            members
                .into_iter()
                .filter(|(_, member)| !member.is_null())
                .collect(),
        )
    } else {
        value
    }
}

/// Whether `value` is an object with at least one member.
fn has_members(value: &Value) -> bool {
    value.as_object().is_some_and(|members| !members.is_empty())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn null_members_are_dropped_and_other_values_are_kept() {
        let cleaned = without_nulls(json!({"a": 1, "b": null, "c": "x"}));

        assert_eq!(cleaned, json!({"a": 1, "c": "x"}));
        assert!(has_members(&cleaned));
        assert!(!has_members(&json!({})));
    }

    #[test]
    fn a_secret_in_a_text_is_refused_with_the_field_but_not_the_value() {
        let token = format!("{}{}", "ghp_", "a".repeat(36));

        let refusal = refuse_secret("body", &format!("see {token}")).unwrap_err();
        let message = refusal.into_response().unwrap().message;

        assert!(message.as_str().contains("body"));
        assert!(!message.as_str().contains(&token));
    }

    #[test]
    fn the_repository_lock_is_non_blocking_normalized_and_released_on_drop() {
        let held = Arc::new(Mutex::new(HashSet::new()));
        let first = Repository::try_from("Furedea/Platform".to_owned()).unwrap();
        let same = Repository::try_from("furedea/platform".to_owned()).unwrap();
        let other = Repository::try_from("furedea/other".to_owned()).unwrap();
        lock_unpoisoned(&held).insert(first.as_str().to_ascii_lowercase());
        let guard = AutoMergeLock {
            held: Arc::clone(&held),
            key: first.as_str().to_ascii_lowercase(),
        };

        assert!(lock_unpoisoned(&held).contains(same.as_str()));
        assert!(!lock_unpoisoned(&held).contains(other.as_str()));

        drop(guard);
        assert!(lock_unpoisoned(&held).is_empty());
    }

    #[test]
    fn only_the_app_is_an_app_author() {
        let app = AppLogin::new("furedea-agent[bot]");

        assert!(require_app_author(&app, "x", Some("furedea-agent[bot]")).is_ok());
        assert!(require_app_author(&app, "x", Some("kaito")).is_err());
        assert!(require_app_author(&app, "x", None).is_err());
    }
}
