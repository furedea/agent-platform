//! `pr.create`, `pr.edit`, and `pr.read`.

use github_gateway_protocol::{
    Body, BranchName, PrChangesFields, PrCreateParams, PrEditParams, PrReadParams, PrReadPart,
    PrReadResult, PullRequestRef, Repository, Title,
};
use serde_json::{Map, Value, json};

use super::{
    Operations, from_github, has_members, number_at, refuse_secret, refuse_secret_in,
    require_app_author, text_at, without_nulls,
};
use crate::error::Outcome;
use crate::github_client::repo_path;

/// The media type that makes GitHub answer with a pull request's unified diff.
const DIFF_MEDIA_TYPE: &str = "application/vnd.github.diff";
/// Asks GitHub for the most items on one page.
const PAGE: [(&str, &str); 1] = [("per_page", "100")];
/// What GitHub needs to list a pull request's threads with their comments.
const REVIEW_THREADS_QUERY: &str = "query($owner: String!, $name: String!, $number: Int!) { \
    repository(owner: $owner, name: $name) { pullRequest(number: $number) { \
    reviewThreads(first: 100) { nodes { id comments(first: 100) { nodes { databaseId \
    author { login } path line body createdAt } } } } } } }";
/// The mutation that turns a pull request into a draft.
const CONVERT_TO_DRAFT: &str = "mutation($id: ID!) { convertPullRequestToDraft(input: \
    {pullRequestId: $id}) { pullRequest { id } } }";
/// The mutation that marks a draft pull request ready for review.
const MARK_READY: &str = "mutation($id: ID!) { markPullRequestReadyForReview(input: \
    {pullRequestId: $id}) { pullRequest { id } } }";

/// A pull request being read.
struct PullTarget<'a> {
    repository: &'a Repository,
    number: u64,
    pull: Value,
}

pub(super) async fn create(ops: &Operations, params: &PrCreateParams) -> Outcome<PullRequestRef> {
    refuse_secret("title", params.title.as_str())?;
    refuse_secret("body", params.body.as_str())?;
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
    pull_request_ref(&created)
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
    set_draft(ops, &pull, changes.draft).await?;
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
    for part in params.include.as_slice() {
        let (name, value) = read_part(ops, *part, &target).await?;
        result.insert(name.to_owned(), value);
    }
    from_github(Value::Object(result))
}

fn refuse_secrets_in_changes(changes: &PrChangesFields) -> Outcome<()> {
    refuse_secret_in("title", changes.title.as_ref().map(Title::as_str))?;
    refuse_secret_in("body", changes.body.as_ref().map(Body::as_str))
}

/// The fields of a pull request that a `PATCH` changes.
fn pr_edits(changes: &PrChangesFields) -> Value {
    without_nulls(json!({
        "title": changes.title.as_ref().map(Title::as_str),
        "body": changes.body.as_ref().map(Body::as_str),
        "base": changes.base.as_ref().map(BranchName::as_str),
    }))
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
            .get_text(&base, DIFF_MEDIA_TYPE)
            .await
            .map(|diff| ("diff", Value::String(diff))),
        PrReadPart::Files => list_of(ops, &format!("{base}/files"), pr_file)
            .await
            .map(|files| ("files", files)),
        PrReadPart::Reviews => list_of(ops, &format!("{base}/reviews"), review)
            .await
            .map(|reviews| ("reviews", reviews)),
        PrReadPart::ReviewComments => review_comments(ops, target)
            .await
            .map(|comments| ("review_comments", comments)),
        PrReadPart::Checks => checks(ops, target).await.map(|checks| ("checks", checks)),
    }
}

/// A page of a list GitHub serves, with each item converted.
async fn list_of(ops: &Operations, path: &str, convert: fn(&Value) -> Value) -> Outcome<Value> {
    let items = ops.github.get_with_query(path, &PAGE).await?;
    Ok(map_array(&items, convert))
}

/// The review comments of a pull request, with the thread each belongs to.
async fn review_comments(ops: &Operations, target: &PullTarget<'_>) -> Outcome<Value> {
    let (owner, name) = target
        .repository
        .as_str()
        .split_once('/')
        .unwrap_or_default();
    let variables = json!({ "owner": owner, "name": name, "number": target.number });
    let data = ops.github.graphql(REVIEW_THREADS_QUERY, &variables).await?;
    let threads = data
        .pointer("/repository/pullRequest/reviewThreads/nodes")
        .and_then(Value::as_array);
    let comments = threads.into_iter().flatten().flat_map(comments_of_thread);
    Ok(Value::Array(comments.collect()))
}

/// The comments of one review thread, each with the thread's ID.
fn comments_of_thread(thread: &Value) -> Vec<Value> {
    let thread_id = thread.get("id").cloned().unwrap_or(Value::Null);
    let nodes = thread.pointer("/comments/nodes").and_then(Value::as_array);
    nodes
        .into_iter()
        .flatten()
        .map(|comment| review_comment(comment, &thread_id))
        .collect()
}

/// The check runs of the head commit of a pull request.
async fn checks(ops: &Operations, target: &PullTarget<'_>) -> Outcome<Value> {
    let sha = text_at(&target.pull, "/head/sha")?;
    let path = repo_path(target.repository, &format!("/commits/{sha}/check-runs"));
    let runs = ops.github.get_with_query(&path, &PAGE).await?;
    Ok(map_array(
        runs.get("check_runs").unwrap_or(&Value::Null),
        check,
    ))
}

/// A pull request as the protocol names it.
fn pull_request_ref(pull: &Value) -> Outcome<PullRequestRef> {
    from_github(json!({
        "number": number_at(pull, "/number")?,
        "url": text_at(pull, "/html_url")?,
    }))
}

/// Converts each item of a JSON array.
fn map_array(items: &Value, convert: fn(&Value) -> Value) -> Value {
    let items = items.as_array().map_or(&[][..], Vec::as_slice);
    Value::Array(items.iter().map(convert).collect())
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

fn review_comment(comment: &Value, thread_id: &Value) -> Value {
    let line = comment
        .get("line")
        .filter(|line| line.as_u64().is_some_and(|line| line > 0));
    without_nulls(json!({
        "id": comment.get("databaseId"),
        "thread_id": thread_id,
        "author": comment.pointer("/author/login"),
        "path": comment.get("path"),
        "line": line,
        "body": comment.get("body"),
        "created_at": comment.get("createdAt"),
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
