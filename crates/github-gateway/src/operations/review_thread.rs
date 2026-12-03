//! `review_thread.reply` and `review_thread.resolve`.

use github_gateway_protocol::{
    CommentRef, IssueNumber, Repository, ReviewThreadId, ReviewThreadRef, ReviewThreadReplyParams,
    ReviewThreadResolveResult,
};
use serde_json::{Value, json};

use super::{Operations, from_github, number_at, refuse_secret, require_app_author, text_at};
use crate::config::rest_login;
use crate::error::{Outcome, Refusal};

/// What GitHub needs to say which pull request a thread belongs to.
const THREAD_QUERY: &str = "query($id: ID!) { node(id: $id) { __typename \
    ... on PullRequestReviewThread { id pullRequest { number author { login __typename } \
    repository { nameWithOwner } } } } }";
const REPLY_MUTATION: &str = "mutation($id: ID!, $body: String!) { \
    addPullRequestReviewThreadReply(input: {pullRequestReviewThreadId: $id, body: $body}) { \
    comment { databaseId url } } }";
const RESOLVE_MUTATION: &str = "mutation($id: ID!) { resolveReviewThread(input: {threadId: $id}) \
    { thread { id } } }";

/// A review thread, and the pull request it is claimed to be on.
struct ThreadAddress<'a> {
    repository: &'a Repository,
    number: IssueNumber,
    thread_id: &'a ReviewThreadId,
}

pub(super) async fn reply(
    ops: &Operations,
    params: &ReviewThreadReplyParams,
) -> Outcome<CommentRef> {
    refuse_secret("body", params.body.as_str())?;
    let thread = ThreadAddress {
        repository: &params.repository,
        number: params.number,
        thread_id: &params.thread_id,
    };
    require_app_thread(ops, &thread).await?;
    let variables = json!({ "id": params.thread_id.as_str(), "body": params.body.as_str() });
    let data = ops.github.graphql(REPLY_MUTATION, &variables).await?;
    let comment = data
        .pointer("/addPullRequestReviewThreadReply/comment")
        .ok_or_else(|| Refusal::internal("GitHub's answer has no reply"))?;
    from_github(json!({
        "comment_id": number_at(comment, "/databaseId")?,
        "url": text_at(comment, "/url")?,
    }))
}

pub(super) async fn resolve(
    ops: &Operations,
    params: &ReviewThreadRef,
) -> Outcome<ReviewThreadResolveResult> {
    let thread = ThreadAddress {
        repository: &params.repository,
        number: params.number,
        thread_id: &params.thread_id,
    };
    require_app_thread(ops, &thread).await?;
    let variables = json!({ "id": params.thread_id.as_str() });
    ops.github.graphql(RESOLVE_MUTATION, &variables).await?;
    from_github(json!({ "thread_id": params.thread_id.as_str() }))
}

/// Refuses unless the thread is on the pull request it is claimed to be on, and the App opened
/// that pull request.
async fn require_app_thread(ops: &Operations, thread: &ThreadAddress<'_>) -> Outcome<()> {
    let variables = json!({ "id": thread.thread_id.as_str() });
    let data = ops.github.graphql(THREAD_QUERY, &variables).await?;
    let pull = pull_of_thread(&data)?;
    require_pull_request(pull, thread)?;
    let number = thread.number.get();
    let login = pull.pointer("/author/login").and_then(Value::as_str);
    let type_name = pull.pointer("/author/__typename").and_then(Value::as_str);
    let author = login.map(|login| rest_login(login, type_name));
    require_app_author(
        &ops.app,
        &format!("pull request #{number}"),
        author.as_deref(),
    )
}

/// The pull request a thread is on, from the answer to [`THREAD_QUERY`].
fn pull_of_thread(data: &Value) -> Outcome<&Value> {
    let node = data.get("node").filter(|node| !node.is_null());
    let is_thread = node.is_some_and(|node| {
        node.get("__typename").and_then(Value::as_str) == Some("PullRequestReviewThread")
    });
    node.filter(|_| is_thread)
        .and_then(|thread| thread.get("pullRequest"))
        .ok_or_else(|| Refusal::not_found("the review thread does not exist"))
}

/// Refuses unless `pull` is the pull request the thread is claimed to be on.
fn require_pull_request(pull: &Value, thread: &ThreadAddress<'_>) -> Outcome<()> {
    let number = thread.number.get();
    let same_number = pull.get("number").and_then(Value::as_u64) == Some(number.get());
    let same_repository = pull
        .pointer("/repository/nameWithOwner")
        .and_then(Value::as_str)
        .is_some_and(|name| name.eq_ignore_ascii_case(thread.repository.as_str()));
    if same_number && same_repository {
        Ok(())
    } else {
        Err(Refusal::not_found(format!(
            "the review thread is not on pull request #{number}"
        )))
    }
}
