//! `pr.create`, `pr.edit`, and `pr.read`.

use serde_json::{Value, json};

use crate::support::fake_github::{Answer, Route};
use crate::support::harness::{APP, BRANCH_TIP, Harness, Options, REPO, assert_all_ok};

fn pulls() -> Route {
    Route::post(&format!("/repos/{REPO}/pulls"))
}

fn pull(number: u64) -> String {
    format!("/repos/{REPO}/pulls/{number}")
}

fn create_request(title: &str, body: &str) -> Value {
    json!({
        "op": "pr.create",
        "params": {
            "repository": REPO, "title": title, "body": body,
            "base": "main", "head": "feat/work", "draft": true,
        },
    })
}

fn edit_request(changes: &Value) -> Value {
    json!({ "op": "pr.edit", "params": { "repository": REPO, "number": 7, "changes": changes } })
}

fn token() -> String {
    format!("{}{}", "ghp_", "a1B2c3D4".repeat(5))
}

fn stub_pull(harness: &Harness, author: &str, draft: bool) {
    let body = json!({
        "number": 7, "html_url": "https://github.com/furedea/platform/pull/7",
        "user": { "login": author }, "draft": draft, "node_id": "PR_node_7",
        "head": { "sha": "a".repeat(40) },
    });
    harness.github.on(Route::get(&pull(7)), Answer::ok(&body));
    harness.github.on(Route::patch(&pull(7)), Answer::ok(&body));
}

#[tokio::test]
async fn a_pull_request_is_created_from_the_agent_branch() {
    let harness = Harness::start().await;
    let created = json!({ "number": 12, "html_url": "https://github.com/furedea/platform/pull/12", "head": { "sha": BRANCH_TIP } });
    harness.github.on(pulls(), Answer::status(201, &created));
    harness.stub_branch("feat/work", APP);

    let reply = harness
        .send(&create_request("feat: add work", "Refs #1"))
        .await;

    assert!(reply.is_ok(), "{}", reply.json);
    assert_eq!(reply.op(), "pr.create");
    assert_eq!(reply.result()["number"], 12);
    assert_eq!(
        reply.result()["url"],
        "https://github.com/furedea/platform/pull/12"
    );
    let sent = &harness.github.calls_to(&pulls())[0].body;
    assert_eq!(sent["head"], "feat/work");
    assert_eq!(sent["base"], "main");
    assert_eq!(sent["draft"], true);
    assert_eq!(sent["title"], "feat: add work");
}

#[tokio::test]
async fn a_refusal_by_github_keeps_its_status() {
    let harness = Harness::start().await;
    let refusal = json!({ "message": "Validation Failed" });
    harness.github.on(pulls(), Answer::status(422, &refusal));
    harness.stub_branch("feat/work", APP);

    let reply = harness
        .send(&create_request("feat: add work", "body"))
        .await;

    assert_eq!(reply.code(), "github_rejected", "{}", reply.json);
    assert_eq!(reply.github_status(), Some(422));
    assert!(reply.message().contains("Validation Failed"));
}

#[tokio::test]
async fn a_pull_request_is_not_opened_from_a_branch_someone_else_pushed() {
    let harness = Harness::start().await;
    harness.stub_branch("feat/work", "kaito");

    let reply = harness
        .send(&create_request("feat: add work", "body"))
        .await;

    assert_eq!(reply.code(), "ref_not_allowed", "{}", reply.json);
    assert!(harness.github.calls_to(&pulls()).is_empty());
}

#[tokio::test]
async fn a_pull_request_opened_from_a_commit_that_was_not_checked_is_reported() {
    let harness = Harness::start().await;
    harness.stub_branch("feat/work", APP);
    let created =
        json!({ "number": 12, "html_url": "https://x/12", "head": { "sha": "e".repeat(40) } });
    harness.github.on(pulls(), Answer::status(201, &created));

    let reply = harness
        .send(&create_request("feat: add work", "body"))
        .await;

    assert_eq!(reply.code(), "ref_not_allowed", "{}", reply.json);
    assert!(reply.message().contains("#12"), "{}", reply.message());
}

#[tokio::test]
async fn a_pull_request_is_not_opened_from_a_branch_that_does_not_exist() {
    let harness = Harness::start().await;
    let missing = Route::get(&format!("/repos/{REPO}/git/ref/heads/feat/work"));
    harness.github.on(
        missing,
        Answer::status(404, &json!({ "message": "Not Found" })),
    );

    let reply = harness
        .send(&create_request("feat: add work", "body"))
        .await;

    assert_eq!(reply.code(), "not_found", "{}", reply.json);
}

#[tokio::test]
async fn a_secret_in_a_new_pull_request_s_title_or_body_is_refused_before_any_call() {
    let harness = Harness::start().await;

    let in_title = harness
        .send(&create_request(&format!("leak {}", token()), "b"))
        .await;
    let in_body = harness
        .send(&create_request("t", &format!("see {}", token())))
        .await;

    assert_eq!(in_title.code(), "secret_detected");
    assert_eq!(in_body.code(), "secret_detected");
    assert!(!in_body.message().contains(&token()));
    assert!(harness.github.calls().is_empty());
}

#[tokio::test]
async fn a_pull_request_the_app_opened_is_edited_with_only_the_changed_fields() {
    let harness = Harness::start().await;
    stub_pull(&harness, APP, false);

    let reply = harness
        .send(&edit_request(
            &json!({ "title": "feat: better title", "base": "develop" }),
        ))
        .await;

    assert!(reply.is_ok(), "{}", reply.json);
    assert_eq!(reply.result()["number"], 7);
    let patched = &harness.github.calls_to(&Route::patch(&pull(7)))[0].body;
    assert_eq!(
        patched,
        &json!({ "title": "feat: better title", "base": "develop" })
    );
}

#[tokio::test]
async fn a_pull_request_becomes_a_draft_or_ready_only_when_it_is_not_already() {
    let harness = Harness::start().await;
    let ok = json!({ "data": { "pullRequest": { "id": "PR_node_7" } } });
    harness.github.on_graphql("convertPullRequestToDraft", &ok);
    harness
        .github
        .on_graphql("markPullRequestReadyForReview", &ok);

    stub_pull(&harness, APP, false);
    let to_draft = harness.send(&edit_request(&json!({ "draft": true }))).await;
    let ready_again = harness
        .send(&edit_request(&json!({ "draft": false })))
        .await;
    stub_pull(&harness, APP, true);
    let draft_again = harness.send(&edit_request(&json!({ "draft": true }))).await;
    let to_ready = harness
        .send(&edit_request(&json!({ "draft": false })))
        .await;

    assert_all_ok(&[&to_draft, &draft_again, &to_ready, &ready_again]);
    let converted = harness.github.graphql_calls("convertPullRequestToDraft");
    assert_eq!(converted.len(), 1);
    assert_eq!(converted[0].body["variables"]["id"], "PR_node_7");
    assert_eq!(
        harness
            .github
            .graphql_calls("markPullRequestReadyForReview")
            .len(),
        1
    );
    assert!(harness.github.calls_to(&Route::patch(&pull(7))).is_empty());
}

#[tokio::test]
async fn a_failed_draft_change_says_the_other_edits_are_applied() {
    let harness = Harness::start().await;
    stub_pull(&harness, APP, false);
    harness.github.on_graphql(
        "convertPullRequestToDraft",
        &json!({ "data": null, "errors": [{ "type": "FORBIDDEN", "message": "denied" }] }),
    );

    let reply = harness
        .send(&edit_request(
            &json!({ "title": "feat: renamed", "draft": true }),
        ))
        .await;

    assert_eq!(reply.code(), "github_rejected", "{}", reply.json);
    assert!(
        reply.message().contains("not rolled back"),
        "{}",
        reply.message()
    );
    assert_eq!(harness.github.calls_to(&Route::patch(&pull(7))).len(), 1);
}

#[tokio::test]
async fn a_pull_request_that_does_not_exist_is_not_found() {
    let harness = Harness::start().await;
    harness.github.on(
        Route::get(&pull(7)),
        Answer::status(404, &json!({ "message": "Not Found" })),
    );

    let reply = harness.send(&edit_request(&json!({ "title": "t" }))).await;

    assert_eq!(reply.code(), "not_found", "{}", reply.json);
}

#[tokio::test]
async fn a_pull_request_someone_else_opened_is_not_edited() {
    let harness = Harness::start().await;
    stub_pull(&harness, "renovate[bot]", false);

    let reply = harness.send(&edit_request(&json!({ "title": "t" }))).await;

    assert_eq!(reply.code(), "not_app_authored", "{}", reply.json);
    assert!(harness.github.calls_to(&Route::patch(&pull(7))).is_empty());
}

#[tokio::test]
async fn a_secret_in_an_edited_title_or_body_is_refused_without_changing_anything() {
    let harness = Harness::start().await;
    stub_pull(&harness, APP, false);

    let in_title = harness
        .send(&edit_request(&json!({ "title": token() })))
        .await;
    let in_body = harness
        .send(&edit_request(&json!({ "body": token() })))
        .await;

    assert_eq!(in_title.code(), "secret_detected");
    assert_eq!(in_body.code(), "secret_detected");
    assert!(harness.github.calls_to(&Route::patch(&pull(7))).is_empty());
}

fn read_request(include: &Value) -> Value {
    json!({ "op": "pr.read", "params": { "repository": REPO, "number": 7, "include": include } })
}

fn stub_pr_read(harness: &Harness) {
    stub_pull(harness, "kaito", false);
    let diff = Route::get(&pull(7)).accepting("diff");
    harness
        .github
        .on(diff, Answer::text("diff --git a/x b/x\n"));
}

#[tokio::test]
async fn the_parts_of_a_pull_request_are_read() {
    let harness = Harness::start().await;
    let head = json!({ "number": 7, "head": { "sha": "a".repeat(40) } });
    harness.github.on(Route::get(&pull(7)), Answer::ok(&head));
    harness.github.on(Route::get(&format!("{}/files", pull(7))), Answer::ok(&json!([
        { "filename": "src/b.rs", "previous_filename": "src/a.rs", "status": "renamed", "additions": 1, "deletions": 2 },
        { "filename": "README.md", "status": "modified", "additions": 3, "deletions": 0 },
    ])));
    harness.github.on(Route::get(&format!("{}/reviews", pull(7))), Answer::ok(&json!([
        { "id": 31, "user": { "login": "kaito" }, "state": "CHANGES_REQUESTED", "body": "fix this",
          "submitted_at": "2026-12-02T01:02:03Z" },
        { "id": 32, "user": null, "state": "PENDING", "body": null },
    ])));
    harness.github.on(Route::get(&format!("/repos/{REPO}/commits/{}/check-runs", "a".repeat(40))), Answer::ok(&json!({
        "check_runs": [
            { "name": "lint", "status": "completed", "conclusion": "success", "html_url": "https://x/1" },
            { "name": "test", "status": "in_progress", "conclusion": null },
        ],
    })));
    let threads = json!([{ "id": "PRRT_1", "comments": { "nodes": [
        { "databaseId": 41, "author": { "login": "kaito" }, "path": "src/b.rs", "line": 10,
          "body": "why?", "createdAt": "2026-12-02T01:00:00Z" },
        { "databaseId": 42, "author": null, "path": "src/b.rs", "line": null,
          "body": "outdated", "createdAt": "2026-12-02T01:05:00Z" },
    ] } }]);
    let data =
        json!({ "repository": { "pullRequest": { "reviewThreads": { "nodes": threads } } } });
    harness
        .github
        .on_graphql("reviewThreads", &json!({ "data": data }));

    let all = ["files", "reviews", "review_comments", "checks"];
    let reply = harness.send(&read_request(&json!(all))).await;

    assert!(reply.is_ok(), "{}", reply.json);
    let result = reply.result();
    assert_eq!(result["number"], 7);
    assert_eq!(result["files"][0]["previous_path"], "src/a.rs");
    assert_eq!(result["files"][1]["status"], "modified");
    assert_eq!(result["reviews"][0]["state"], "CHANGES_REQUESTED");
    assert!(result["reviews"][1].get("author").is_none());
    assert_eq!(result["review_comments"][0]["thread_id"], "PRRT_1");
    assert_eq!(result["review_comments"][0]["author"], "kaito");
    assert_eq!(result["review_comments"][1].get("line"), None);
    assert_eq!(result["checks"][0]["conclusion"], "success");
    assert!(result["checks"][1].get("conclusion").is_none());
    assert!(result.get("diff").is_none());
}

#[tokio::test]
async fn the_diff_is_read_as_text_and_only_the_requested_parts_are_returned() {
    let harness = Harness::start().await;
    stub_pr_read(&harness);

    let reply = harness.send(&read_request(&json!(["diff"]))).await;

    assert!(reply.is_ok(), "{}", reply.json);
    assert_eq!(reply.result()["diff"], "diff --git a/x b/x\n");
    assert!(reply.result().get("files").is_none());
}

#[tokio::test]
async fn reading_a_pull_request_that_does_not_exist_is_not_found() {
    let harness = Harness::start().await;
    harness.github.on(
        Route::get(&pull(7)),
        Answer::status(404, &json!({ "message": "Not Found" })),
    );

    let reply = harness.send(&read_request(&json!(["diff"]))).await;

    assert_eq!(reply.code(), "not_found", "{}", reply.json);
}

#[tokio::test]
async fn a_diff_larger_than_a_response_may_be_is_refused() {
    let harness = Harness::start_with(&Options {
        max_payload_bytes: 4096,
        ..Options::default()
    })
    .await;
    stub_pr_read(&harness);
    let diff = Route::get(&pull(7)).accepting("diff");
    harness.github.on(diff, Answer::text(&"+x\n".repeat(5000)));

    let reply = harness.send(&read_request(&json!(["diff"]))).await;

    assert_eq!(reply.code(), "payload_too_large", "{}", reply.json);
}

fn small_file(index: usize) -> Value {
    json!({ "filename": format!("src/file{index}.rs"), "status": "added",
        "additions": 1, "deletions": 0 })
}

#[tokio::test]
async fn parts_that_fit_alone_but_not_together_are_refused() {
    let harness = Harness::start_with(&Options {
        max_payload_bytes: 6000,
        ..Options::default()
    })
    .await;
    let head = json!({ "number": 7, "head": { "sha": "a".repeat(40) } });
    harness.github.on(Route::get(&pull(7)), Answer::ok(&head));
    let diff = Route::get(&pull(7)).accepting("diff");
    harness.github.on(diff, Answer::text(&"+x\n".repeat(1300)));
    let files: Vec<Value> = (0..40).map(small_file).collect();
    harness.github.on(
        Route::get(&format!("{}/files", pull(7))),
        Answer::ok(&json!(files)),
    );

    let each = [
        harness.send(&read_request(&json!(["diff"]))).await,
        harness.send(&read_request(&json!(["files"]))).await,
    ];
    let both = harness.send(&read_request(&json!(["diff", "files"]))).await;

    assert_all_ok(&[&each[0], &each[1]]);
    assert_eq!(both.code(), "payload_too_large", "{}", both.json);
}
