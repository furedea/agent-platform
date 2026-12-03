//! The review comments of a pull request, read through every page of threads and comments.

use github_gateway_protocol::{ErrorCode, Repository};
use serde_json::{Value, json};

use super::{Operations, without_nulls};
use crate::config::rest_login;
use crate::error::{Outcome, Refusal};
use crate::github_client::MAX_PAGES;

/// What each comment counts for besides its text, for its other fields and its place in the JSON,
/// so that many short comments are bounded too.
const COMMENT_OVERHEAD_BYTES: usize = 512;
/// The most bytes of comment text one `pr.read` returns.
const COMMENTS_BUDGET_BYTES: usize = 16 * 1024 * 1024;

/// What GitHub needs to list a pull request's threads, a page at a time.
const THREADS_QUERY: &str = "query($owner: String!, $name: String!, $number: Int!, $after: String) { \
    repository(owner: $owner, name: $name) { pullRequest(number: $number) { \
    reviewThreads(first: 10, after: $after) { pageInfo { hasNextPage endCursor } nodes { id \
    comments(first: 10) { pageInfo { hasNextPage endCursor } nodes { databaseId \
    author { login __typename } path line body createdAt } } } } } } }";
/// What GitHub needs to list the comments of a thread beyond the first page.
const THREAD_COMMENTS_QUERY: &str = "query($id: ID!, $after: String) { node(id: $id) { \
    ... on PullRequestReviewThread { comments(first: 10, after: $after) { \
    pageInfo { hasNextPage endCursor } nodes { databaseId author { login __typename } path line \
    body createdAt } } } } }";

/// The review comments of a pull request, each with the thread it belongs to.
pub(super) async fn review_comments(
    ops: &Operations,
    repository: &Repository,
    number: u64,
) -> Outcome<Vec<Value>> {
    let (owner, name) = repository.as_str().split_once('/').unwrap_or_default();
    let mut comments = Vec::new();
    let mut cursor = Value::Null;
    let mut more = true;
    let mut pages = 0;
    while more && pages < MAX_PAGES {
        let variables = json!({ "owner": owner, "name": name, "number": number, "after": cursor });
        let data = ops.github.graphql(THREADS_QUERY, &variables).await?;
        let threads = data
            .pointer("/repository/pullRequest/reviewThreads")
            .unwrap_or(&Value::Null);
        comments.extend(comments_of_threads(ops, threads, bytes_of(&comments)).await?);
        refuse_over_budget(bytes_of(&comments))?;
        more = has_next_page(threads);
        cursor = end_cursor(threads);
        pages += 1;
    }
    if more { Err(too_long()) } else { Ok(comments) }
}

/// The comments of the threads on one page of threads, when `spent` bytes of comment text are
/// already gathered.
async fn comments_of_threads(
    ops: &Operations,
    threads: &Value,
    spent: usize,
) -> Outcome<Vec<Value>> {
    let mut comments = Vec::new();
    for thread in nodes_of(threads) {
        let gathered = comments_of_thread(ops, thread, spent + bytes_of(&comments)).await?;
        comments.extend(gathered);
    }
    Ok(comments)
}

/// Every comment of one thread, following its pages, when `spent` bytes of comment text are
/// already gathered.
async fn comments_of_thread(ops: &Operations, thread: &Value, spent: usize) -> Outcome<Vec<Value>> {
    let thread_id = thread.get("id").cloned().unwrap_or(Value::Null);
    let first = thread.get("comments").unwrap_or(&Value::Null);
    let mut nodes: Vec<Value> = nodes_of(first).to_vec();
    let mut cursor = end_cursor(first);
    let mut more = has_next_page(first);
    let mut pages = 1;
    while more && pages < MAX_PAGES {
        let variables = json!({ "id": thread_id, "after": cursor });
        let data = ops
            .github
            .graphql(THREAD_COMMENTS_QUERY, &variables)
            .await?;
        let page = data.pointer("/node/comments").unwrap_or(&Value::Null);
        nodes.extend_from_slice(nodes_of(page));
        refuse_over_budget(spent + bytes_of(&nodes))?;
        more = has_next_page(page);
        cursor = end_cursor(page);
        pages += 1;
    }
    if more {
        return Err(too_long());
    }
    Ok(nodes
        .iter()
        .map(|comment| review_comment(comment, &thread_id))
        .collect())
}

/// A review comment as the protocol names it.
fn review_comment(comment: &Value, thread_id: &Value) -> Value {
    let line = comment
        .get("line")
        .filter(|line| line.as_u64().is_some_and(|line| line > 0));
    without_nulls(json!({
        "id": comment.get("databaseId"),
        "thread_id": thread_id,
        "author": author_login(comment),
        "path": comment.get("path"),
        "line": line,
        "body": comment.get("body"),
        "created_at": comment.get("createdAt"),
    }))
}

/// The comment's author as REST writes the login, so it matches the `author` of a review.
fn author_login(comment: &Value) -> Option<String> {
    let login = comment.pointer("/author/login").and_then(Value::as_str)?;
    let type_name = comment
        .pointer("/author/__typename")
        .and_then(Value::as_str);
    Some(rest_login(login, type_name))
}

fn nodes_of(connection: &Value) -> &[Value] {
    connection
        .get("nodes")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice)
}

fn has_next_page(connection: &Value) -> bool {
    connection
        .pointer("/pageInfo/hasNextPage")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn end_cursor(connection: &Value) -> Value {
    connection
        .pointer("/pageInfo/endCursor")
        .cloned()
        .unwrap_or(Value::Null)
}

/// The bytes of text in `comments`, with an allowance for each comment's other fields.
fn bytes_of(comments: &[Value]) -> usize {
    comments
        .iter()
        .map(|comment| {
            let body = comment.get("body").and_then(Value::as_str);
            body.map_or(0, str::len) + COMMENT_OVERHEAD_BYTES
        })
        .sum()
}

/// Refuses when the comments gathered so far hold more text than a response may.
fn refuse_over_budget(bytes: usize) -> Outcome<()> {
    if bytes > COMMENTS_BUDGET_BYTES {
        Err(Refusal::gateway(
            ErrorCode::PayloadTooLarge,
            "the review comments hold more text than the Gateway returns",
        ))
    } else {
        Ok(())
    }
}

fn too_long() -> Refusal {
    Refusal::unavailable("the review comments are too many for the Gateway to read")
}
