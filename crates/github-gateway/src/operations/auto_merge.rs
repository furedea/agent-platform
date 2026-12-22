//! Shared inspection and execution for trusted CI and the serialised Gateway operation.

use github_gateway_protocol::{
    AutoMergeOutcome, ErrorCode, ObjectId, PendingState, PrAutoMergeParams,
};
use serde_json::Value;

use super::{Operations, number_at, text_at};

use crate::AutoMergeConfig;
use crate::automerge::Verdict;
use crate::automerge::{self, CheckRun, CommitStatus, EvaluationInput, PullRequestFacts};
use crate::error::{Outcome, Refusal};
use crate::github_client::{GithubClient, repo_path};

#[path = "auto_merge_ci.rs"]
mod ci;
pub use ci::{AutoMergeAction, AutoMergeRequest, run_auto_merge};

/// The largest pull request diff the Gateway evaluates; larger diffs fail closed.
const MAX_DIFF_BYTES: usize = 4 * 1024 * 1024;
#[path = "auto_merge_github.rs"]
mod github;
#[path = "auto_merge_merge.rs"]
mod merge;

use github::{
    fetch_cargo_manifests, fetch_checks, fetch_files, fetch_rules, fetch_statuses,
    fetch_unresolved_threads, parse_required_checks, validate_diff_complete,
};

/// The parsed pull request metadata the evaluation and audit need.
struct ParsedPull {
    labels: Vec<String>,
    state: String,
    draft: bool,
    title: String,
    body: String,
    author_login: Option<String>,
    author_type: Option<String>,
    base_ref: String,
    base_sha: String,
    url: Option<String>,
    head_oid: ObjectId,
    mergeable: Option<bool>,
    mergeable_state: Option<String>,
    changed_files: u64,
}

struct Runner<'a> {
    github: &'a GithubClient,
    audit: Option<&'a Operations>,
    policy: &'a AutoMergeConfig,
    max_bytes: usize,
}

struct MergeTarget<'a> {
    runner: &'a Runner<'a>,
    params: &'a PrAutoMergeParams,
    pull: &'a ParsedPull,
}

impl ParsedPull {
    fn facts(&self) -> PullRequestFacts<'_> {
        PullRequestFacts {
            state: &self.state,
            draft: self.draft,
            title: &self.title,
            body: &self.body,
            author_login: self.author_login.as_deref(),
            author_type: self.author_type.as_deref(),
            base_ref: &self.base_ref,
            base_sha: &self.base_sha,
            head_sha: self.head_oid.as_str(),
            mergeable: self.mergeable,
            mergeable_state: self.mergeable_state.as_deref(),
            changed_files: self.changed_files,
        }
    }
}

pub(super) async fn auto_merge(
    ops: &Operations,
    params: &PrAutoMergeParams,
) -> Outcome<AutoMergeOutcome> {
    let Some(policy) = ops.auto_merge.as_ref().filter(|p| p.enabled()) else {
        return Err(Refusal::gateway(
            ErrorCode::AutoMergeDisabled,
            "pr.auto_merge is disabled in the Gateway configuration",
        ));
    };
    let runner = Runner {
        github: &ops.github,
        audit: Some(ops),
        policy,
        max_bytes: ops.max_payload_bytes.min(MAX_DIFF_BYTES),
    };
    let lock = ops.try_lock_auto_merge(&params.repository);
    let pull = fetch_pull(&runner, params).await?;
    let Some(_lock) = lock else {
        return Ok(merge::finish_pending(
            &MergeTarget {
                runner: &runner,
                params,
                pull: &pull,
            },
            PendingState::Busy,
            15,
        ));
    };
    execute(&runner, params, pull)
        .await
        .map(|(outcome, _)| outcome)
}

fn pull_path(params: &PrAutoMergeParams) -> String {
    repo_path(
        &params.repository,
        &format!("/pulls/{}", params.number.get()),
    )
}

async fn fetch_pull(runner: &Runner<'_>, params: &PrAutoMergeParams) -> Outcome<ParsedPull> {
    parse_pull(
        &runner.github.get(&pull_path(params)).await?,
        params.number.get().get(),
    )
}

async fn execute(
    runner: &Runner<'_>,
    params: &PrAutoMergeParams,
    pull: ParsedPull,
) -> Outcome<(AutoMergeOutcome, ParsedPull)> {
    let target = MergeTarget {
        runner,
        params,
        pull: &pull,
    };
    let verdict = inspect(&target, Inspection::Full).await?;
    let refreshed = fetch_pull(runner, params).await?;
    if moved(&target, &refreshed)
        || pull.mergeable != refreshed.mergeable
        || pull.mergeable_state != refreshed.mergeable_state
    {
        let updated_target = MergeTarget {
            runner,
            params,
            pull: &refreshed,
        };
        let state = movement_state(&pull, &refreshed);
        return Ok((merge::finish_pending(&updated_target, state, 60), refreshed));
    }
    let result = merge::finish(&target, verdict).await?;
    Ok((result, pull))
}

#[derive(PartialEq, Eq)]
enum Inspection {
    Static,
    Full,
}

async fn inspect(target: &MergeTarget<'_>, scope: Inspection) -> Outcome<Verdict> {
    let MergeTarget {
        runner,
        params,
        pull,
    } = *target;
    let path = pull_path(params);
    let files = fetch_files(runner.github, &path, pull).await?;
    let diff = runner.github.get_diff(&path, runner.max_bytes).await?;
    validate_diff_complete(&diff, &files)?;
    let cargo_manifests = fetch_cargo_manifests(target, &files).await?;
    let empty = automerge::RequiredChecks::default();
    let input = EvaluationInput {
        policy: runner.policy,
        repository: params.repository.as_str(),
        labels: &pull.labels,
        pull: pull.facts(),
        files: &files,
        diff: &diff,
        cargo_manifests: &cargo_manifests,
        checks: &[],
        statuses: &[],
        required_checks: &empty,
        unresolved_threads: 0,
    };
    let preliminary = automerge::evaluate::evaluate_static(&input);
    if scope == Inspection::Static || matches!(preliminary, automerge::Verdict::Blocked { .. }) {
        return Ok(preliminary);
    }
    full_evaluation(target, &input).await
}

async fn full_evaluation(
    target: &MergeTarget<'_>,
    input: &EvaluationInput<'_>,
) -> Outcome<Verdict> {
    let MergeTarget {
        runner,
        params,
        pull,
    } = *target;
    let github = runner.github;
    let owned_checks = fetch_checks(github, &params.repository, pull).await?;
    let owned_statuses = fetch_statuses(github, &params.repository, pull).await?;
    let rules = fetch_rules(github, &params.repository, &pull.base_ref).await?;
    let required_checks = parse_required_checks(&rules)?;
    let unresolved_threads =
        fetch_unresolved_threads(github, &params.repository, params.number.get().get()).await?;
    let checks: Vec<CheckRun<'_>> = owned_checks
        .iter()
        .map(|check| CheckRun {
            name: &check.name,
            app_id: check.app_id,
            status: &check.status,
            conclusion: check.conclusion.as_deref(),
        })
        .collect();
    let statuses: Vec<CommitStatus<'_>> = owned_statuses
        .iter()
        .map(|status| CommitStatus {
            context: &status.context,
            state: &status.state,
        })
        .collect();
    let verdict = automerge::evaluate(&EvaluationInput {
        checks: &checks,
        statuses: &statuses,
        required_checks: &required_checks,
        unresolved_threads,
        ..*input
    });
    Ok(verdict)
}

fn tips_changed(previous: &ParsedPull, refreshed: &ParsedPull) -> bool {
    previous.head_oid != refreshed.head_oid || previous.base_sha != refreshed.base_sha
}

fn movement_state(previous: &ParsedPull, refreshed: &ParsedPull) -> PendingState {
    if tips_changed(previous, refreshed) {
        PendingState::BranchUpdated
    } else {
        PendingState::PullChanged
    }
}

fn moved(target: &MergeTarget<'_>, refreshed: &ParsedPull) -> bool {
    tips_changed(target.pull, refreshed)
        || refreshed.base_ref != target.pull.base_ref
        || refreshed.labels != target.pull.labels
        || refreshed.state != target.pull.state
        || refreshed.draft != target.pull.draft
        || refreshed.title != target.pull.title
        || refreshed.body != target.pull.body
        || refreshed.author_login != target.pull.author_login
        || refreshed.author_type != target.pull.author_type
}

fn parse_pull(value: &Value, expected_number: u64) -> Outcome<ParsedPull> {
    let number = number_at(value, "/number")?;
    if number != expected_number {
        return Err(Refusal::internal(format!(
            "GitHub answered pull request #{expected_number} with number {number}"
        )));
    }
    let state = nonempty_string_at(value, "/state")?;
    let draft = value
        .get("draft")
        .and_then(Value::as_bool)
        .ok_or_else(|| Refusal::internal("GitHub's pull request has no boolean draft"))?;
    let title = nonempty_string_at(value, "/title")?;
    let body = optional_string_at(value, "/body")?.unwrap_or_default();
    let (author_login, author_type) = parse_author(value)?;
    let base_ref = nonempty_string_at(value, "/base/ref")?;
    let base_sha = nonempty_string_at(value, "/base/sha")?;
    let url = optional_string_at(value, "/html_url")?;
    let head_sha = nonempty_string_at(value, "/head/sha")?;
    let base_oid = parse_object_id(&base_sha, "base")?;
    let head_oid = parse_object_id(&head_sha, "head")?;
    let mergeable = parse_mergeable(value)?;
    let mergeable_state = optional_string_at(value, "/mergeable_state")?;
    let changed_files = number_at(value, "/changed_files")?;
    let _additions = number_at(value, "/additions")?;
    let _deletions = number_at(value, "/deletions")?;
    let labels = value
        .get("labels")
        .and_then(Value::as_array)
        .ok_or_else(|| Refusal::internal("GitHub did not report pull request labels"))?
        .iter()
        .map(|label| nonempty_string_at(label, "/name"))
        .collect::<Outcome<_>>()?;
    Ok(ParsedPull {
        labels,
        state,
        draft,
        title,
        body,
        author_login,
        author_type,
        base_ref,
        base_sha: base_oid.as_str().to_owned(),
        url,
        head_oid,
        mergeable,
        mergeable_state,
        changed_files,
    })
}

fn parse_author(value: &Value) -> Outcome<(Option<String>, Option<String>)> {
    match value.get("user") {
        None | Some(Value::Null) => Ok((None, None)),
        Some(Value::Object(_)) => Ok((
            optional_string_at(value, "/user/login")?,
            optional_string_at(value, "/user/type")?,
        )),
        Some(_) => Err(Refusal::internal(
            "GitHub's pull request author is not an object",
        )),
    }
}

fn parse_mergeable(value: &Value) -> Outcome<Option<bool>> {
    match value.get("mergeable") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(mergeable)) => Ok(Some(*mergeable)),
        Some(_) => Err(Refusal::internal(
            "GitHub's pull request mergeable is not a boolean",
        )),
    }
}

fn parse_object_id(text: &str, which: &str) -> Outcome<ObjectId> {
    ObjectId::try_from(text.to_owned()).map_err(|_| {
        Refusal::internal(format!(
            "GitHub's pull request {which} commit is not a full object ID"
        ))
    })
}

fn nonempty_string_at(value: &Value, pointer: &str) -> Outcome<String> {
    let text = text_at(value, pointer)?;
    if text.is_empty() {
        Err(Refusal::internal(format!(
            "GitHub's answer has empty text at {pointer}"
        )))
    } else {
        Ok(text.to_owned())
    }
}

fn optional_string_at(value: &Value, pointer: &str) -> Outcome<Option<String>> {
    match value.pointer(pointer) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(Refusal::internal(format!(
            "GitHub's answer at {pointer} is not a string"
        ))),
    }
}
