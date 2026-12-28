//! The review comments of a pull request, read through every page of threads and comments.

use github_gateway_protocol::{ErrorCode, Repository};
use serde_json::{Value, json};

use super::{Operations, without_nulls};
use crate::config::rest_login;
use crate::error::{Outcome, Refusal};

/// The most calls to GitHub that reading the review comments of one pull request makes.
const MAX_CALLS: usize = 100;
/// The most bytes of review comments, as JSON, that one `pr.read` returns.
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

/// What one `pr.read` of review comments may spend: bytes of comments, and calls to GitHub.
#[derive(Debug, Default)]
struct Budget {
    bytes: usize,
    calls: usize,
}

impl Budget {
    /// Counts a call to GitHub, refusing the call that goes over.
    fn charge_call(&mut self) -> Outcome<()> {
        self.calls += 1;
        check_calls(self.calls)
    }

    /// Counts `comments`, refusing when the text held so far is more than a response may hold.
    fn charge_bytes(&mut self, comments: &[Value]) -> Outcome<()> {
        self.bytes += bytes_of(comments);
        check_bytes(self.bytes)
    }
}

fn check_calls(calls: usize) -> Outcome<()> {
    if calls > MAX_CALLS {
        Err(too_long())
    } else {
        Ok(())
    }
}

fn check_bytes(bytes: usize) -> Outcome<()> {
    if bytes > COMMENTS_BUDGET_BYTES {
        Err(Refusal::gateway(
            ErrorCode::PayloadTooLarge,
            "the review comments hold more text than the Gateway returns",
        ))
    } else {
        Ok(())
    }
}

/// The review comments of a pull request, each with the thread it belongs to.
pub(super) async fn review_comments(
    ops: &Operations,
    repository: &Repository,
    number: u64,
) -> Outcome<Vec<Value>> {
    let (owner, name) = repository.as_str().split_once('/').unwrap_or_default();
    let mut budget = Budget::default();
    let mut comments = Vec::new();
    let mut cursor = Value::Null;
    let mut more = true;
    while more {
        budget.charge_call()?;
        let variables = json!({ "owner": owner, "name": name, "number": number, "after": cursor });
        let data = ops.github.graphql(THREADS_QUERY, &variables).await?;
        let threads = data
            .pointer("/repository/pullRequest/reviewThreads")
            .unwrap_or(&Value::Null);
        comments.extend(comments_of_threads(ops, threads, &mut budget).await?);
        more = has_next_page(threads);
        cursor = end_cursor(threads);
    }
    Ok(comments)
}

/// The comments of the threads on one page of threads.
async fn comments_of_threads(
    ops: &Operations,
    threads: &Value,
    budget: &mut Budget,
) -> Outcome<Vec<Value>> {
    let mut comments = Vec::new();
    for thread in nodes_of(threads) {
        comments.extend(comments_of_thread(ops, thread, budget).await?);
    }
    Ok(comments)
}

/// Every comment of one thread, following its pages.
async fn comments_of_thread(
    ops: &Operations,
    thread: &Value,
    budget: &mut Budget,
) -> Outcome<Vec<Value>> {
    let thread_id = thread.get("id").cloned().unwrap_or(Value::Null);
    let first = thread.get("comments").unwrap_or(&Value::Null);
    let mut nodes: Vec<Value> = nodes_of(first).to_vec();
    budget.charge_bytes(&nodes)?;
    let mut cursor = end_cursor(first);
    let mut more = has_next_page(first);
    while more {
        budget.charge_call()?;
        let variables = json!({ "id": thread_id, "after": cursor });
        let data = ops
            .github
            .graphql(THREAD_COMMENTS_QUERY, &variables)
            .await?;
        let page = data.pointer("/node/comments").unwrap_or(&Value::Null);
        budget.charge_bytes(nodes_of(page))?;
        nodes.extend_from_slice(nodes_of(page));
        more = has_next_page(page);
        cursor = end_cursor(page);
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

/// The bytes of `comments` as JSON, so that every field counts, the path of each included.
fn bytes_of(comments: &[Value]) -> usize {
    comments
        .iter()
        .map(|comment| comment.to_string().len())
        .sum()
}

fn too_long() -> Refusal {
    Refusal::unavailable("the review comments are too many for the Gateway to read")
}

#[cfg(test)]
mod tests {
    use github_gateway_protocol::ErrorCause;

    use super::*;

    #[test]
    fn the_hundredth_call_is_allowed_and_the_next_is_refused() {
        let mut budget = Budget::default();
        (0..100).try_for_each(|_| budget.charge_call()).unwrap();
        assert_eq!(
            budget.charge_call().unwrap_err().cause(),
            ErrorCause::Gateway(ErrorCode::GithubUnavailable)
        );
    }

    fn charge_pages(body: &str) -> Outcome<()> {
        // Leave space for two small pages, including JSON escapes and the UTF-8 path.
        let remaining = r#"{"path":"あ","body":"\n"}"#.len() + r#"{"body":"ok"}"#.len();
        let mut budget = Budget {
            bytes: COMMENTS_BUDGET_BYTES - remaining,
            ..Budget::default()
        };
        budget.charge_bytes(&[json!({"path": "あ", "body": "\n"})])?;
        budget.charge_bytes(&[json!({"body": body})])
    }

    #[test]
    fn the_byte_budget_counts_encoded_fields_across_pages() {
        assert!(charge_pages("ok").is_ok());
        assert_eq!(
            charge_pages("ok!").unwrap_err().cause(),
            ErrorCause::Gateway(ErrorCode::PayloadTooLarge)
        );
    }

    #[test]
    fn review_lines_start_at_one_and_zero_is_omitted() {
        let thread = json!("T1");
        let first = review_comment(&json!({"line": 1}), &thread);
        let unplaced = review_comment(&json!({"line": 0}), &thread);

        assert_eq!(first["line"], 1);
        assert!(unplaced.get("line").is_none());
    }
}
