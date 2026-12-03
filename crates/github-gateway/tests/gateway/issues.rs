//! `issue.create` and `issue.edit`.

use serde_json::{Value, json};

use crate::support::fake_github::{Answer, Route};
use crate::support::harness::{Harness, REPO};

fn issues() -> Route {
    Route::post(&format!("/repos/{REPO}/issues"))
}

fn issue(number: u64) -> String {
    format!("/repos/{REPO}/issues/{number}")
}

fn token() -> String {
    format!("{}{}", "ghp_", "a1B2c3D4".repeat(5))
}

fn create_request(extra: &Value) -> Value {
    let mut params = json!({ "repository": REPO, "title": "feat: new work", "body": "Details" });
    params
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    json!({ "op": "issue.create", "params": params })
}

fn edit_request(changes: &Value) -> Value {
    json!({ "op": "issue.edit", "params": { "repository": REPO, "number": 4, "changes": changes } })
}

fn stub_issue(harness: &Harness, number: u64, id: u64) {
    let body = json!({ "number": number, "id": id, "html_url": format!("https://github.com/{REPO}/issues/{number}") });
    harness
        .github
        .on(Route::get(&issue(number)), Answer::ok(&body));
    harness
        .github
        .on(Route::patch(&issue(number)), Answer::ok(&body));
}

#[tokio::test]
async fn an_issue_is_created_with_labels_and_linked_under_its_parent() {
    let harness = Harness::start().await;
    let created = json!({ "number": 30, "id": 5001, "html_url": "https://github.com/furedea/platform/issues/30" });
    harness.github.on(issues(), Answer::status(201, &created));
    let link = Route::post(&format!("{}/sub_issues", issue(3)));
    harness
        .github
        .on(link.clone(), Answer::status(201, &json!({})));

    let reply = harness
        .send(&create_request(
            &json!({ "labels": ["bug", "agent"], "parent": 3 }),
        ))
        .await;

    assert!(reply.is_ok(), "{}", reply.json);
    assert_eq!(reply.result()["number"], 30);
    let sent = &harness.github.calls_to(&issues())[0].body;
    assert_eq!(sent["labels"], json!(["bug", "agent"]));
    assert_eq!(
        harness.github.calls_to(&link)[0].body,
        json!({ "sub_issue_id": 5001 })
    );
}

#[tokio::test]
async fn an_issue_is_created_without_labels_or_parent() {
    let harness = Harness::start().await;
    let created = json!({ "number": 31, "id": 5002, "html_url": "https://github.com/furedea/platform/issues/31" });
    harness.github.on(issues(), Answer::status(201, &created));

    let reply = harness.send(&create_request(&json!({}))).await;

    assert!(reply.is_ok(), "{}", reply.json);
    assert!(
        harness.github.calls_to(&issues())[0]
            .body
            .get("labels")
            .is_none()
    );
    assert_eq!(harness.github.calls().len(), 1);
}

#[tokio::test]
async fn a_failed_link_to_the_parent_says_the_issue_exists_and_keeps_github_s_status() {
    let harness = Harness::start().await;
    let created = json!({ "number": 32, "id": 5003, "html_url": "https://github.com/furedea/platform/issues/32" });
    harness.github.on(issues(), Answer::status(201, &created));
    harness.github.on(
        Route::post(&format!("{}/sub_issues", issue(3))),
        Answer::status(422, &json!({})),
    );

    let reply = harness.send(&create_request(&json!({ "parent": 3 }))).await;

    assert_eq!(reply.code(), "github_rejected", "{}", reply.json);
    assert_eq!(reply.github_status(), Some(422));
    assert!(reply.message().contains("#32"));
}

#[tokio::test]
async fn a_secret_in_a_new_issue_is_refused_before_any_call() {
    let harness = Harness::start().await;

    let in_body = harness
        .send(&create_request(&json!({ "body": token() })))
        .await;
    let in_title = harness
        .send(&create_request(&json!({ "title": token() })))
        .await;

    assert_eq!(in_body.code(), "secret_detected");
    assert_eq!(in_title.code(), "secret_detected");
    assert!(harness.github.calls().is_empty());
}

#[tokio::test]
async fn an_issue_is_edited_in_its_title_body_labels_and_sub_issues() {
    let harness = Harness::start().await;
    stub_issue(&harness, 4, 4004);
    stub_issue(&harness, 9, 7007);
    harness.github.on(
        Route::post(&format!("{}/labels", issue(4))),
        Answer::ok(&json!([])),
    );
    harness.github.on(
        Route::delete(&format!("{}/labels/old%20label", issue(4))),
        Answer::ok(&json!([])),
    );
    harness.github.on(
        Route::delete(&format!("{}/labels/gone", issue(4))),
        Answer::status(404, &json!({})),
    );
    let link = Route::post(&format!("{}/sub_issues", issue(4)));
    harness
        .github
        .on(link.clone(), Answer::status(201, &json!({})));
    let changes = json!({
        "title": "feat: renamed", "body": "new body",
        "add_labels": ["bug"], "remove_labels": ["old label", "gone"], "add_sub_issues": [9],
    });

    let reply = harness.send(&edit_request(&changes)).await;

    assert!(reply.is_ok(), "{}", reply.json);
    assert_eq!(reply.result()["number"], 4);
    let patched = &harness.github.calls_to(&Route::patch(&issue(4)))[0].body;
    assert_eq!(
        patched,
        &json!({ "title": "feat: renamed", "body": "new body" })
    );
    let added = &harness
        .github
        .calls_to(&Route::post(&format!("{}/labels", issue(4))))[0]
        .body;
    assert_eq!(added, &json!({ "labels": ["bug"] }));
    assert_eq!(
        harness.github.calls_to(&link)[0].body,
        json!({ "sub_issue_id": 7007 })
    );
}

#[tokio::test]
async fn only_the_requested_changes_are_sent() {
    let harness = Harness::start().await;
    stub_issue(&harness, 4, 4004);
    harness.github.on(
        Route::post(&format!("{}/labels", issue(4))),
        Answer::ok(&json!([])),
    );

    let reply = harness
        .send(&edit_request(&json!({ "add_labels": ["bug"] })))
        .await;

    assert!(reply.is_ok(), "{}", reply.json);
    assert!(harness.github.calls_to(&Route::patch(&issue(4))).is_empty());
}

#[tokio::test]
async fn a_pull_request_number_is_not_edited_as_an_issue() {
    let harness = Harness::start().await;
    let pull = json!({ "number": 4, "id": 1, "pull_request": { "url": "https://x" }, "html_url": "https://x" });
    harness.github.on(Route::get(&issue(4)), Answer::ok(&pull));

    let reply = harness.send(&edit_request(&json!({ "title": "t" }))).await;

    assert_eq!(reply.code(), "not_found", "{}", reply.json);
    assert!(reply.message().contains("pr.edit"));
    assert!(harness.github.calls_to(&Route::patch(&issue(4))).is_empty());
}

#[tokio::test]
async fn an_issue_that_does_not_exist_is_not_found() {
    let harness = Harness::start().await;
    harness.github.on(
        Route::get(&issue(4)),
        Answer::status(404, &json!({ "message": "Not Found" })),
    );

    let reply = harness.send(&edit_request(&json!({ "title": "t" }))).await;

    assert_eq!(reply.code(), "not_found", "{}", reply.json);
}

#[tokio::test]
async fn a_secret_in_an_edited_issue_is_refused_without_changing_anything() {
    let harness = Harness::start().await;
    stub_issue(&harness, 4, 4004);

    let in_body = harness
        .send(&edit_request(&json!({ "body": token() })))
        .await;
    let in_title = harness
        .send(&edit_request(&json!({ "title": token() })))
        .await;

    assert_eq!(in_body.code(), "secret_detected");
    assert_eq!(in_title.code(), "secret_detected");
    assert!(harness.github.calls_to(&Route::patch(&issue(4))).is_empty());
}

#[tokio::test]
async fn a_failed_later_step_of_an_edit_says_earlier_changes_may_be_applied() {
    let harness = Harness::start().await;
    stub_issue(&harness, 4, 4004);
    let labels = Route::post(&format!("{}/labels", issue(4)));
    harness.github.on(
        labels,
        Answer::status(422, &json!({ "message": "Validation Failed" })),
    );

    let reply = harness
        .send(&edit_request(
            &json!({ "title": "feat: renamed", "add_labels": ["bug"] }),
        ))
        .await;

    assert_eq!(reply.code(), "github_rejected", "{}", reply.json);
    assert_eq!(reply.github_status(), Some(422));
    assert!(
        reply.message().contains("not rolled back"),
        "{}",
        reply.message()
    );
    assert_eq!(harness.github.calls_to(&Route::patch(&issue(4))).len(), 1);
}

#[tokio::test]
async fn a_label_that_holds_a_credential_is_refused_before_any_call() {
    let harness = Harness::start().await;
    stub_issue(&harness, 4, 4004);

    let on_create = harness
        .send(&create_request(&json!({ "labels": [token()] })))
        .await;
    let on_edit = harness
        .send(&edit_request(&json!({ "add_labels": [token()] })))
        .await;

    assert_eq!(on_create.code(), "secret_detected", "{}", on_create.json);
    assert_eq!(on_edit.code(), "secret_detected", "{}", on_edit.json);
    assert!(harness.github.calls_to(&issues()).is_empty());
}
