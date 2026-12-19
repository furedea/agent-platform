//! Gateway operation for `pr.auto_merge` (Phase 2-2 PR 3).
//!
//! Every decision input comes from GitHub and is evaluated by the pure `automerge::evaluate`
//! core. Requests are serialized per repository, an eligible pull request is squash-merged with
//! its inspected head commit pinned as the merge `sha`, and a behind branch is updated with its
//! inspected head pinned as `expected_head_sha`.

use github_gateway_protocol::{
    AutoMergeOutcome, ErrorCode, ObjectId, PendingState, PrAutoMergeParams,
};
use serde_json::Value;

use super::{Operations, number_at, text_at};

use crate::automerge::{self, CheckRun, CommitStatus, EvaluationInput, PullRequestFacts};
use crate::error::{Outcome, Refusal};
use crate::github_client::repo_path;

/// The largest pull request diff the Gateway evaluates; larger diffs fail closed.
const MAX_DIFF_BYTES: usize = 4 * 1024 * 1024;
#[path = "auto_merge_github.rs"]
mod github;
#[path = "auto_merge_merge.rs"]
mod merge;

use github::{
    fetch_checks, fetch_files, fetch_rules, fetch_statuses, fetch_unresolved_threads,
    parse_required_checks, validate_diff_complete,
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

struct MergeTarget<'a> {
    ops: &'a Operations,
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
    let number = params.number.get();
    let path = repo_path(&params.repository, &format!("/pulls/{number}"));
    let raw_pull = ops.github.get(&path).await?;
    let pull = parse_pull(&raw_pull, number.get())?;
    let Some(_lock) = ops.try_lock_auto_merge(&params.repository) else {
        let busy_target = MergeTarget {
            ops,
            params,
            pull: &pull,
        };
        return Ok(merge::finish_pending(&busy_target, PendingState::Busy, 15));
    };

    let target = MergeTarget {
        ops,
        params,
        pull: &pull,
    };
    let files = fetch_files(ops, &path, &pull).await?;
    let diff = ops
        .github
        .get_diff(&path, ops.max_payload_bytes.min(MAX_DIFF_BYTES))
        .await?;
    if let Some(updated_pull) = detect_pull_movement(&target, &path).await? {
        let updated_target = MergeTarget {
            ops,
            params,
            pull: &updated_pull,
        };
        return Ok(merge::finish_pending(
            &updated_target,
            PendingState::BranchUpdated,
            60,
        ));
    }
    validate_diff_complete(&diff, &files)?;
    let empty = automerge::RequiredChecks::default();
    let input = EvaluationInput {
        policy,
        repository: params.repository.as_str(),
        labels: &pull.labels,
        pull: pull.facts(),
        files: &files,
        diff: &diff,
        checks: &[],
        statuses: &[],
        required_checks: &empty,
        unresolved_threads: 0,
    };
    let preliminary = automerge::evaluate::evaluate_static(&input);
    if matches!(preliminary, automerge::Verdict::Blocked { .. }) {
        return merge::finish(&target, preliminary).await;
    }
    let owned_checks = fetch_checks(ops, &params.repository, &pull).await?;
    let owned_statuses = fetch_statuses(ops, &params.repository, &pull).await?;
    let rules = fetch_rules(ops, &params.repository, &pull.base_ref).await?;
    let required_checks = parse_required_checks(&rules)?;
    let unresolved_threads =
        fetch_unresolved_threads(ops, &params.repository, number.get()).await?;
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
        ..input
    });
    merge::finish(&target, verdict).await
}

async fn detect_pull_movement(target: &MergeTarget<'_>, path: &str) -> Outcome<Option<ParsedPull>> {
    let number = target.params.number.get().get();
    let refreshed = parse_pull(&target.ops.github.get(path).await?, number)?;
    let moved = refreshed.head_oid != target.pull.head_oid
        || refreshed.base_sha != target.pull.base_sha
        || refreshed.base_ref != target.pull.base_ref
        || refreshed.labels != target.pull.labels
        || refreshed.state != target.pull.state
        || refreshed.draft != target.pull.draft
        || refreshed.title != target.pull.title
        || refreshed.body != target.pull.body;
    if moved { Ok(Some(refreshed)) } else { Ok(None) }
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
