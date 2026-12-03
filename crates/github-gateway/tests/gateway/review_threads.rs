//! `review_thread.reply` and `review_thread.resolve`.

use serde_json::{Value, json};

use crate::support::harness::{Harness, REPO};

fn token() -> String {
    format!("{}{}", "ghp_", "a1B2c3D4".repeat(5))
}

fn reply_request(number: u64, body: &str) -> Value {
    json!({ "op": "review_thread.reply",
        "params": { "repository": REPO, "number": number, "thread_id": "PRRT_1", "body": body } })
}

fn resolve_request(number: u64) -> Value {
    json!({ "op": "review_thread.resolve",
        "params": { "repository": REPO, "number": number, "thread_id": "PRRT_1" } })
}

/// Makes GitHub say that thread `PRRT_1` is on pull request `number` of `repository`, opened by
/// `author` (GraphQL writes a bot's login without `[bot]`).
fn stub_thread(harness: &Harness, number: u64, author: &Value) {
    stub_thread_in(
        harness,
        REPO,
        &json!({ "number": number, "author": author }),
    );
}

fn stub_thread_in(harness: &Harness, repository: &str, pull: &Value) {
    let mut pull = pull.clone();
    pull["repository"] = json!({ "nameWithOwner": repository });
    let node =
        json!({ "__typename": "PullRequestReviewThread", "id": "PRRT_1", "pullRequest": pull });
    harness
        .github
        .on_graphql("__typename", &json!({ "data": { "node": node } }));
}

fn stub_mutations(harness: &Harness) {
    harness.github.on_graphql("addPullRequestReviewThreadReply", &json!({ "data": {
        "addPullRequestReviewThreadReply": { "comment": { "databaseId": 555, "url": "https://x/c555" } },
    } }));
    harness.github.on_graphql(
        "resolveReviewThread",
        &json!({ "data": {
        "resolveReviewThread": { "thread": { "id": "PRRT_1" } },
    } }),
    );
}

#[tokio::test]
async fn a_thread_on_a_pull_request_the_app_opened_is_answered_and_resolved() {
    let harness = Harness::start().await;
    stub_thread(
        &harness,
        7,
        &json!({ "login": "furedea-agent", "__typename": "Bot" }),
    );
    stub_mutations(&harness);

    let reply = harness
        .send(&reply_request(7, "Fixed in the next push"))
        .await;
    let resolve = harness.send(&resolve_request(7)).await;

    assert!(reply.is_ok(), "{}", reply.json);
    assert_eq!(reply.op(), "review_thread.reply");
    assert_eq!(reply.result()["comment_id"], 555);
    assert!(resolve.is_ok(), "{}", resolve.json);
    assert_eq!(resolve.result()["thread_id"], "PRRT_1");
    let sent = &harness
        .github
        .graphql_calls("addPullRequestReviewThreadReply")[0]
        .body;
    assert_eq!(
        sent["variables"],
        json!({ "id": "PRRT_1", "body": "Fixed in the next push" })
    );
}

#[tokio::test]
async fn a_thread_that_does_not_exist_or_is_not_a_review_thread_is_not_found() {
    let harness = Harness::start().await;
    stub_mutations(&harness);
    harness
        .github
        .on_graphql("__typename", &json!({ "data": { "node": null } }));
    let missing = harness.send(&resolve_request(7)).await;
    let other = json!({ "data": { "node": { "__typename": "Issue" } } });
    harness.github.on_graphql("__typename", &other);
    let not_a_thread = harness.send(&resolve_request(7)).await;

    assert_eq!(missing.code(), "not_found", "{}", missing.json);
    assert_eq!(not_a_thread.code(), "not_found", "{}", not_a_thread.json);
    assert!(
        harness
            .github
            .graphql_calls("resolveReviewThread")
            .is_empty()
    );
}

#[tokio::test]
async fn a_thread_on_another_pull_request_or_repository_is_not_found() {
    let harness = Harness::start().await;
    stub_mutations(&harness);
    stub_thread(
        &harness,
        8,
        &json!({ "login": "furedea-agent", "__typename": "Bot" }),
    );
    let wrong_number = harness.send(&reply_request(7, "hello")).await;
    stub_thread_in(
        &harness,
        "furedea/other",
        &json!({ "number": 7, "author": { "login": "furedea-agent" } }),
    );
    let wrong_repository = harness.send(&reply_request(7, "hello")).await;

    assert_eq!(wrong_number.code(), "not_found", "{}", wrong_number.json);
    assert_eq!(
        wrong_repository.code(),
        "not_found",
        "{}",
        wrong_repository.json
    );
    assert!(
        harness
            .github
            .graphql_calls("addPullRequestReviewThreadReply")
            .is_empty()
    );
}

#[tokio::test]
async fn a_thread_on_a_pull_request_someone_else_opened_is_not_touched() {
    let harness = Harness::start().await;
    stub_mutations(&harness);
    stub_thread(
        &harness,
        7,
        &json!({ "login": "renovate", "__typename": "Bot" }),
    );
    let reply = harness.send(&reply_request(7, "hello")).await;
    let resolve = harness.send(&resolve_request(7)).await;
    stub_thread(&harness, 7, &Value::Null);
    let deleted_author = harness.send(&resolve_request(7)).await;

    assert_eq!(reply.code(), "not_app_authored", "{}", reply.json);
    assert_eq!(resolve.code(), "not_app_authored", "{}", resolve.json);
    assert_eq!(deleted_author.code(), "not_app_authored");
    assert!(
        harness
            .github
            .graphql_calls("resolveReviewThread")
            .is_empty()
    );
    assert!(
        harness
            .github
            .graphql_calls("addPullRequestReviewThreadReply")
            .is_empty()
    );
}

#[tokio::test]
async fn a_user_whose_login_is_the_apps_slug_is_not_the_app() {
    let harness = Harness::start().await;
    stub_mutations(&harness);
    stub_thread(
        &harness,
        7,
        &json!({ "login": "furedea-agent", "__typename": "User" }),
    );

    let reply = harness.send(&resolve_request(7)).await;

    assert_eq!(reply.code(), "not_app_authored", "{}", reply.json);
    assert!(
        harness
            .github
            .graphql_calls("resolveReviewThread")
            .is_empty()
    );
}

#[tokio::test]
async fn a_secret_in_a_reply_is_refused_before_any_call() {
    let harness = Harness::start().await;

    let reply = harness
        .send(&reply_request(7, &format!("my token {}", token())))
        .await;

    assert_eq!(reply.code(), "secret_detected", "{}", reply.json);
    assert!(harness.github.calls().is_empty());
}

#[tokio::test]
async fn a_graphql_error_is_reported_as_rejected_by_github() {
    let harness = Harness::start().await;
    stub_thread(
        &harness,
        7,
        &json!({ "login": "furedea-agent", "__typename": "Bot" }),
    );
    harness.github.on_graphql(
        "resolveReviewThread",
        &json!({
            "data": null, "errors": [{ "type": "FORBIDDEN", "message": "Resource not accessible" }],
        }),
    );

    let reply = harness.send(&resolve_request(7)).await;

    assert_eq!(reply.code(), "github_rejected", "{}", reply.json);
    assert!(reply.message().contains("Resource not accessible"));
}
