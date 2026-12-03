//! `pr.create`, `pr.edit`, and `pr.read`.

use github_gateway_protocol::{
    Body, BranchName, ErrorCode, ObjectId, PrChangesFields, PrCreateParams, PrEditParams,
    PrReadParams, PrReadPart, PrReadResult, PullRequestRef, Repository, Title,
};
use serde_json::{Map, Value, json};

use super::review_comments::review_comments;
use super::workflow_run::branch_tip;
use super::{
    Operations, from_github, has_members, number_at, refuse_secret, refuse_secret_in,
    require_app_author, text_at, without_nulls,
};
use crate::error::{Outcome, Refusal};
use crate::github_client::{get_pages, refuse_over, repo_path};
use crate::push_ledger::BranchAddress;

/// The mutation that turns a pull request into a draft.
const CONVERT_TO_DRAFT: &str = "mutation($id: ID!) { convertPullRequestToDraft(input: \
    {pullRequestId: $id}) { pullRequest { id } } }";
/// The mutation that marks a draft pull request ready for review.
const MARK_READY: &str = "mutation($id: ID!) { markPullRequestReadyForReview(input: \
    {pullRequestId: $id}) { pullRequest { id } } }";

/// What a failed step of `pr.edit` says about the step before it.
const PARTLY_APPLIED: &str =
    "the other changes of this request are already applied and are not rolled back";

/// A pull request being read.
struct PullTarget<'a> {
    repository: &'a Repository,
    number: u64,
    pull: Value,
}

pub(super) async fn create(ops: &Operations, params: &PrCreateParams) -> Outcome<PullRequestRef> {
    refuse_secret("title", params.title.as_str())?;
    refuse_secret("body", params.body.as_str())?;
    refuse_secret("head branch name", params.head.as_str())?;
    refuse_secret("base branch name", params.base.as_str())?;
    let tip = require_app_branch(ops, &params.repository, params.head.as_str()).await?;
    let body = json!({
        "title": params.title.as_str(),
        "body": params.body.as_str(),
        "head": params.head.as_str(),
        "base": params.base.as_str(),
        "draft": params.draft,
    });
    let created = ops
        .github
        .post(&repo_path(&params.repository, "/pulls"), &body)
        .await?;
    require_opened_from(&created, &tip)?;
    pull_request_ref(&created)
}

/// Refuses, and names the pull request, when it was opened from a commit other than the one that
/// was checked: the branch moved between the check and the request.
fn require_opened_from(created: &Value, tip: &ObjectId) -> Outcome<()> {
    let head = created.pointer("/head/sha").and_then(Value::as_str);
    if head.is_none_or(|head| head == tip.as_str()) {
        Ok(())
    } else {
        let number = created
            .get("number")
            .and_then(Value::as_u64)
            .unwrap_or_default();
        Err(Refusal::gateway(
            ErrorCode::RefNotAllowed,
            format!(
                "pull request #{number} was opened from a commit that was not checked: the branch moved"
            ),
        ))
    }
}

/// Refuses a head branch the App did not push last: a pull request the App opens counts as the
/// App's own work, so it must not be opened from someone else's branch.
async fn require_app_branch(
    ops: &Operations,
    repository: &Repository,
    branch: &str,
) -> Outcome<ObjectId> {
    let address = BranchAddress { repository, branch };
    let tip = branch_tip(ops, address).await?;
    if ops.ownership.is_pushed_by_app(address, &tip).await {
        Ok(tip)
    } else {
        Err(Refusal::gateway(
            ErrorCode::RefNotAllowed,
            format!("{branch} was not last pushed by the GitHub App"),
        ))
    }
}

pub(super) async fn edit(ops: &Operations, params: &PrEditParams) -> Outcome<PullRequestRef> {
    let number = params.number.get();
    let path = repo_path(&params.repository, &format!("/pulls/{number}"));
    let pull = ops.github.get(&path).await?;
    let author = pull.pointer("/user/login").and_then(Value::as_str);
    require_app_author(&ops.app, &format!("pull request #{number}"), author)?;
    let changes = params.changes.fields();
    refuse_secrets_in_changes(changes)?;
    let edits = pr_edits(changes);
    let current = if has_members(&edits) {
        ops.github.patch(&path, &edits).await?
    } else {
        pull.clone()
    };
    let drafted = set_draft(ops, &pull, changes.draft).await;
    drafted.map_err(|refusal| note_if(has_members(&edits), refusal))?;
    pull_request_ref(&current)
}

pub(super) async fn read(ops: &Operations, params: &PrReadParams) -> Outcome<PrReadResult> {
    let number = params.number.get();
    let path = repo_path(&params.repository, &format!("/pulls/{number}"));
    let target = PullTarget {
        repository: &params.repository,
        number: number.get(),
        pull: ops.github.get(&path).await?,
    };
    let mut result = Map::new();
    result.insert("number".to_owned(), json!(number));
    let mut bytes = 0;
    for part in params.include.as_slice() {
        let (name, value) = read_part(ops, *part, &target).await?;
        bytes += value.to_string().len();
        refuse_over(ops.max_payload_bytes, bytes)?;
        result.insert(name.to_owned(), value);
    }
    from_github(Value::Object(result))
}

fn refuse_secrets_in_changes(changes: &PrChangesFields) -> Outcome<()> {
    refuse_secret_in("title", changes.title.as_ref().map(Title::as_str))?;
    refuse_secret_in("body", changes.body.as_ref().map(Body::as_str))?;
    refuse_secret_in(
        "base branch name",
        changes.base.as_ref().map(BranchName::as_str),
    )
}

/// The fields of a pull request that a `PATCH` changes.
fn pr_edits(changes: &PrChangesFields) -> Value {
    without_nulls(json!({
        "title": changes.title.as_ref().map(Title::as_str),
        "body": changes.body.as_ref().map(Body::as_str),
        "base": changes.base.as_ref().map(BranchName::as_str),
    }))
}

/// `refusal`, with a note that the edits before the failed step are not rolled back, if any.
fn note_if(edited: bool, refusal: Refusal) -> Refusal {
    if edited {
        refusal.with_note(PARTLY_APPLIED)
    } else {
        refusal
    }
}

/// Turns a pull request into a draft, or marks it ready, if it is not already as asked.
async fn set_draft(ops: &Operations, pull: &Value, draft: Option<bool>) -> Outcome<()> {
    let is_draft = pull.get("draft").and_then(Value::as_bool).unwrap_or(false);
    let Some(draft) = draft.filter(|draft| *draft != is_draft) else {
        return Ok(());
    };
    let mutation = if draft { CONVERT_TO_DRAFT } else { MARK_READY };
    let variables = json!({ "id": text_at(pull, "/node_id")? });
    ops.github.graphql(mutation, &variables).await.map(|_| ())
}

/// One part of `pr.read`, as the name of its member in the result and its value.
async fn read_part(
    ops: &Operations,
    part: PrReadPart,
    target: &PullTarget<'_>,
) -> Outcome<(&'static str, Value)> {
    let base = repo_path(target.repository, &format!("/pulls/{}", target.number));
    match part {
        PrReadPart::Diff => ops
            .github
            .get_diff(&base, ops.max_payload_bytes)
            .await
            .map(|diff| ("diff", Value::String(diff))),
        PrReadPart::Files => files(ops, &format!("{base}/files"), &target.pull)
            .await
            .map(|files| ("files", files)),
        PrReadPart::Reviews => list_of(ops, &format!("{base}/reviews"), review)
            .await
            .map(|reviews| ("reviews", reviews)),
        PrReadPart::ReviewComments => review_comments(ops, target.repository, target.number)
            .await
            .map(|comments| ("review_comments", Value::Array(comments))),
        PrReadPart::Checks => checks(ops, target).await.map(|checks| ("checks", checks)),
    }
}

/// The changed files of a pull request. GitHub lists at most 3,000 of them and reports no error
/// beyond that, so a list shorter than the pull request's own count is refused.
async fn files(ops: &Operations, path: &str, pull: &Value) -> Outcome<Value> {
    let files = list_of(ops, path, pr_file).await?;
    let listed = files.as_array().map_or(0, Vec::len);
    let expected = pull.get("changed_files").and_then(Value::as_u64);
    if expected.is_some_and(|expected| u64::try_from(listed).unwrap_or(u64::MAX) < expected) {
        Err(Refusal::unavailable(
            "GitHub lists only some of the changed files of this pull request",
        ))
    } else {
        Ok(files)
    }
}

/// Every item of a list GitHub serves, with each item converted.
async fn list_of(ops: &Operations, path: &str, convert: fn(&Value) -> Value) -> Outcome<Value> {
    let items = get_pages(&ops.github, path, None).await?;
    Ok(Value::Array(items.iter().map(convert).collect()))
}

/// The check runs of the head commit of a pull request.
async fn checks(ops: &Operations, target: &PullTarget<'_>) -> Outcome<Value> {
    let sha = text_at(&target.pull, "/head/sha")?;
    let path = repo_path(target.repository, &format!("/commits/{sha}/check-runs"));
    let runs = get_pages(&ops.github, &path, Some("check_runs")).await?;
    Ok(Value::Array(runs.iter().map(check).collect()))
}

/// A pull request as the protocol names it.
fn pull_request_ref(pull: &Value) -> Outcome<PullRequestRef> {
    from_github(json!({
        "number": number_at(pull, "/number")?,
        "url": text_at(pull, "/html_url")?,
    }))
}

fn pr_file(file: &Value) -> Value {
    without_nulls(json!({
        "path": file.get("filename"),
        "previous_path": file.get("previous_filename"),
        "status": file.get("status"),
        "additions": file.get("additions"),
        "deletions": file.get("deletions"),
    }))
}

fn review(review: &Value) -> Value {
    without_nulls(json!({
        "id": review.get("id"),
        "author": review.pointer("/user/login"),
        "state": review.get("state"),
        "body": review.get("body").filter(|body| !body.is_null()).cloned().unwrap_or_else(|| json!("")),
        "submitted_at": review.get("submitted_at"),
    }))
}

fn check(run: &Value) -> Value {
    without_nulls(json!({
        "name": run.get("name"),
        "status": run.get("status"),
        "conclusion": run.get("conclusion"),
        "url": run.get("html_url"),
    }))
}
