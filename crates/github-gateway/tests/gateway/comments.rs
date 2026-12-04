//! `pr.comment`, `issue.comment`, and `comment.edit`.

use serde_json::{Value, json};

use crate::support::fake_github::{Answer, Route};
use crate::support::harness::{APP, Harness, REPO};

fn issue(number: u64) -> String {
    format!("/repos/{REPO}/issues/{number}")
}

fn comment_path(id: u64) -> String {
    format!("/repos/{REPO}/issues/comments/{id}")
}

fn token() -> String {
    format!("{}{}", "ghp_", "a1B2c3D4".repeat(5))
}

fn comment_on(op: &str, body: &str) -> Value {
    json!({ "op": op, "params": { "repository": REPO, "number": 5, "body": body } })
}

fn edit_comment(body: &str) -> Value {
    json!({ "op": "comment.edit", "params": { "repository": REPO, "comment_id": 901, "body": body } })
}

fn stub_target(harness: &Harness) {
    harness
        .github
        .on(Route::get(&issue(5)), Answer::ok(&json!({ "number": 5 })));
    let created =
        json!({ "id": 901, "html_url": "https://github.com/furedea/platform/issues/5#c901" });
    harness.github.on(
        Route::post(&format!("{}/comments", issue(5))),
        Answer::status(201, &created),
    );
}

fn stub_comment(harness: &Harness, author: &str) {
    let body = json!({ "id": 901, "user": { "login": author },
        "html_url": "https://github.com/furedea/platform/issues/5#c901" });
    harness
        .github
        .on(Route::get(&comment_path(901)), Answer::ok(&body));
    harness
        .github
        .on(Route::patch(&comment_path(901)), Answer::ok(&body));
}

#[tokio::test]
async fn a_comment_is_posted_on_a_pull_request_or_an_issue() {
    let harness = Harness::start().await;
    stub_target(&harness);

    let on_pull_request = harness.send(&comment_on("pr.comment", "Looks good")).await;
    let on_issue = harness
        .send(&comment_on("issue.comment", "Plan updated"))
        .await;

    assert!(on_pull_request.is_ok(), "{}", on_pull_request.json);
    assert_eq!(on_pull_request.op(), "pr.comment");
    assert_eq!(on_pull_request.result()["comment_id"], 901);
    assert_eq!(on_issue.op(), "issue.comment");
    let posted = harness
        .github
        .calls_to(&Route::post(&format!("{}/comments", issue(5))));
    assert_eq!(posted[0].body, json!({ "body": "Looks good" }));
    assert_eq!(posted.len(), 2);
}

#[tokio::test]
async fn commenting_on_something_that_does_not_exist_is_not_found() {
    let harness = Harness::start().await;
    harness.github.on(
        Route::get(&issue(5)),
        Answer::status(404, &json!({ "message": "Not Found" })),
    );

    let reply = harness.send(&comment_on("issue.comment", "hello")).await;

    assert_eq!(reply.code(), "not_found", "{}", reply.json);
    assert!(
        harness
            .github
            .calls_to(&Route::post(&format!("{}/comments", issue(5))))
            .is_empty()
    );
}

#[tokio::test]
async fn a_secret_in_a_new_comment_is_refused_before_any_call() {
    let harness = Harness::start().await;

    let reply = harness.send(&comment_on("pr.comment", &token())).await;

    assert_eq!(reply.code(), "secret_detected", "{}", reply.json);
    assert!(harness.github.calls().is_empty());
}

#[tokio::test]
async fn a_secret_in_an_edited_comment_is_refused_without_changing_it() {
    let harness = Harness::start().await;
    stub_comment(&harness, APP);

    let reply = harness.send(&edit_comment(&token())).await;

    assert_eq!(reply.code(), "secret_detected", "{}", reply.json);
    assert!(!reply.message().contains(&token()));
    assert!(
        harness
            .github
            .calls_to(&Route::patch(&comment_path(901)))
            .is_empty()
    );
}

#[tokio::test]
async fn a_comment_the_app_wrote_is_edited() {
    let harness = Harness::start().await;
    stub_comment(&harness, APP);

    let reply = harness.send(&edit_comment("Plan v2")).await;

    assert!(reply.is_ok(), "{}", reply.json);
    assert_eq!(reply.op(), "comment.edit");
    assert_eq!(reply.result()["comment_id"], 901);
    let patched = &harness.github.calls_to(&Route::patch(&comment_path(901)))[0].body;
    assert_eq!(patched, &json!({ "body": "Plan v2" }));
}

#[tokio::test]
async fn a_user_whose_login_is_the_apps_slug_did_not_write_as_the_app() {
    let harness = Harness::start().await;
    stub_comment(&harness, "furedea-agent");

    let reply = harness.send(&edit_comment("Plan v2")).await;

    assert_eq!(reply.code(), "not_app_authored", "{}", reply.json);
}

#[tokio::test]
async fn a_review_comment_the_app_wrote_is_edited_through_the_review_comment_endpoint() {
    let harness = Harness::start().await;
    let missing = Route::get(&comment_path(901));
    harness.github.on(
        missing,
        Answer::status(404, &json!({ "message": "Not Found" })),
    );
    let review = format!("/repos/{REPO}/pulls/comments/901");
    let body = json!({ "id": 901, "user": { "login": APP }, "html_url": "https://x/review#901" });
    harness.github.on(Route::get(&review), Answer::ok(&body));
    harness.github.on(Route::patch(&review), Answer::ok(&body));

    let reply = harness
        .send(&edit_comment("Fixed, see the next push"))
        .await;

    assert!(reply.is_ok(), "{}", reply.json);
    assert_eq!(reply.result()["comment_id"], 901);
    let patched = &harness.github.calls_to(&Route::patch(&review))[0].body;
    assert_eq!(patched, &json!({ "body": "Fixed, see the next push" }));
}

#[tokio::test]
async fn a_review_comment_someone_else_wrote_is_not_edited() {
    let harness = Harness::start().await;
    let missing = Route::get(&comment_path(901));
    harness.github.on(
        missing,
        Answer::status(404, &json!({ "message": "Not Found" })),
    );
    let review = format!("/repos/{REPO}/pulls/comments/901");
    let body =
        json!({ "id": 901, "user": { "login": "kaito" }, "html_url": "https://x/review#901" });
    harness.github.on(Route::get(&review), Answer::ok(&body));

    let reply = harness.send(&edit_comment("hello")).await;

    assert_eq!(reply.code(), "not_app_authored", "{}", reply.json);
    assert!(harness.github.calls_to(&Route::patch(&review)).is_empty());
}

#[tokio::test]
async fn a_comment_that_does_not_exist_is_not_found() {
    let harness = Harness::start().await;
    harness.github.on(
        Route::get(&comment_path(901)),
        Answer::status(404, &json!({})),
    );
    harness.github.on(
        Route::get(&format!("/repos/{REPO}/pulls/comments/901")),
        Answer::status(404, &json!({})),
    );

    let reply = harness.send(&edit_comment("Plan v2")).await;

    assert_eq!(reply.code(), "not_found", "{}", reply.json);
}

#[tokio::test]
async fn a_comment_someone_else_wrote_is_not_edited() {
    let harness = Harness::start().await;
    stub_comment(&harness, "kaito");

    let reply = harness.send(&edit_comment("Plan v2")).await;

    assert_eq!(reply.code(), "not_app_authored", "{}", reply.json);
    assert!(
        harness
            .github
            .calls_to(&Route::patch(&comment_path(901)))
            .is_empty()
    );
}
