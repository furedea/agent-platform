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

fn create_with_label(label: &str) -> Value {
    create_request(&json!({"labels": ["bug", label, "help wanted"], "parent": 3}))
}

#[tokio::test]
async fn create_refuses_agent_run_before_creating_an_issue_or_prompting() {
    let harness = Harness::start().await;
    let requests = ["agent:run", " Agent:Run ", "\u{3000}AGENT:RUN\t"].map(create_with_label);
    let replies = crate::support::harness::send_all(&harness, &requests).await;
    crate::support::harness::assert_all_refused(&replies, "agent_run_on_create");
    assert!(
        replies
            .iter()
            .all(|reply| reply.message().contains("issue.edit"))
    );
    assert!(harness.github.calls().is_empty());
    assert!(harness.owner.prompts().is_empty());
    let events = harness
        .audit()
        .into_iter()
        .filter(|r| r["op"] == "issue.agent_run.refused")
        .collect::<Vec<_>>();
    assert_eq!(events.len(), 3);
    assert!(
        events
            .iter()
            .all(|r| r["repository"] == REPO && r["outcome"] == "agent_run_on_create")
    );
}

#[tokio::test]
async fn adding_agent_run_refuses_combined_content_edits_before_prompting() {
    let harness = Harness::start().await;
    stub_issue(&harness, 4, 4004);
    let requests = [
        edit_request(&json!({"title": "new", "add_labels": ["agent:run"]})),
        edit_request(&json!({"body": "private details", "add_labels": [" Agent:RUN "]})),
        edit_request(&json!({"add_sub_issues": [9], "add_labels": ["agent:run"]})),
    ];
    let replies = crate::support::harness::send_all(&harness, &requests).await;
    crate::support::harness::assert_all_refused(&replies, "invalid_request");
    assert!(replies.iter().all(|r| r.message().contains("separately")));
    assert!(harness.github.calls().is_empty());
    assert!(harness.owner.prompts().is_empty());
    let audit = harness.audit();
    let denied = audit
        .iter()
        .filter(|r| is_invalid_dispatch_denial(r, 4))
        .count();
    assert_eq!(denied, 3);
    assert!(
        !serde_json::to_string(&audit)
            .unwrap()
            .contains("private details")
    );
}

fn is_invalid_dispatch_denial(record: &Value, number: u64) -> bool {
    record["op"] == "issue.agent_run.denied"
        && record["repository"] == REPO
        && record["target"]["number"] == number
        && record["outcome"] == "invalid_request"
}

#[tokio::test]
async fn refusing_agent_run_prevents_every_label_write_in_a_label_edit() {
    let harness = Harness::start().await;
    stub_issue(&harness, 4, 4004);
    harness.owner.refuse();
    let changes = json!({
        "add_labels": ["bug", " Agent:RUN "],
        "remove_labels": ["old"]
    });
    let reply = harness.send(&edit_request(&changes)).await;
    assert_eq!(reply.code(), "owner_not_verified", "{}", reply.json);
    assert!(
        harness
            .github
            .calls()
            .iter()
            .all(|call| call.method == "GET")
    );
    assert_eq!(harness.owner.prompts().len(), 1);
    let audit = harness.audit();
    assert!(audit.iter().any(|r| r["op"] == "issue.agent_run.denied"
        && r["repository"] == REPO
        && r["target"]["number"] == 4
        && r["outcome"] == "owner_not_verified"));
}

#[tokio::test]
async fn adding_agent_run_asks_once_for_the_named_issue_before_dispatch() {
    let harness = Harness::start().await;
    stub_issue(&harness, 4, 4004);
    let route = Route::post(&format!("{}/labels", issue(4)));
    harness.github.on(route.clone(), Answer::ok(&json!([])));
    let changes = json!({"add_labels":["agent:run", "bug"]});
    let reply = harness.send(&edit_request(&changes)).await;
    assert!(reply.is_ok(), "{}", reply.json);
    let prompts = harness.owner.prompts();
    assert_eq!(prompts.len(), 1);
    assert!(prompts[0].contains("agent:run"));
    assert!(prompts[0].contains(&format!("{REPO}#4")));
    let calls = harness.github.calls_to(&route);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].body["labels"], changes["add_labels"]);
    assert!(
        harness
            .audit()
            .iter()
            .any(|r| r["op"] == "issue.agent_run.approved"
                && r["repository"] == REPO
                && r["target"]["number"] == 4
                && r["outcome"] == "ok")
    );
}

#[tokio::test]
async fn removing_agent_run_and_editing_other_fields_do_not_ask_the_owner() {
    let harness = Harness::start().await;
    stub_issue(&harness, 4, 4004);
    harness.owner.refuse();
    harness.github.on(
        Route::post(&format!("{}/labels", issue(4))),
        Answer::ok(&json!([])),
    );
    harness.github.on(
        Route::delete(&format!("{}/labels/agent%3Arun", issue(4))),
        Answer::ok(&json!({})),
    );
    let changes = json!({"title":"agent:run", "body":"agent:run", "add_labels":["agent:runner"], "remove_labels":["agent:run"]});
    let reply = harness.send(&edit_request(&changes)).await;
    assert!(reply.is_ok(), "{}", reply.json);
    assert!(harness.owner.prompts().is_empty());
}

#[tokio::test]
async fn a_timed_out_dispatch_is_denied_and_audited_before_any_write() {
    let harness = Harness::start().await;
    stub_issue(&harness, 4, 4004);
    harness.owner.time_out();
    let changes = json!({"add_labels": ["AGENT:RUN"]});
    let reply = harness.send(&edit_request(&changes)).await;

    assert_eq!(reply.code(), "owner_not_verified", "{}", reply.json);
    assert!(
        harness
            .github
            .calls()
            .iter()
            .all(|call| call.method == "GET")
    );
    assert!(
        harness
            .audit()
            .iter()
            .any(|r| r["op"] == "issue.agent_run.denied")
    );
}

#[tokio::test]
async fn an_issue_edited_while_confirmation_is_open_is_not_dispatched() {
    let harness = Harness::start().await;
    let url = format!("https://github.com/{REPO}/issues/4");
    let before = json!({
        "number": 4, "id": 4004, "html_url": url,
        "title": "safe", "body": "reviewed", "state": "open", "updated_at": "2026-12-20T00:00:00Z"
    });
    let after = json!({
        "number": 4, "id": 4004, "html_url": url,
        "title": "safe", "body": "rewritten", "state": "open", "updated_at": "2026-12-20T00:00:05Z"
    });
    harness
        .github
        .on(Route::get(&issue(4)), Answer::ok(&before));
    let labels_route = Route::post(&format!("{}/labels", issue(4)));
    harness
        .github
        .on(labels_route.clone(), Answer::ok(&json!([])));
    let (shown, resume) = harness.owner.pause_next_prompt();

    let request = edit_request(&json!({"add_labels": ["agent:run"]}));
    let pending = harness.send(&request);
    tokio::pin!(pending);
    tokio::select! {
        reply = &mut pending => panic!("no prompt: {}", reply.json),
        result = shown => result.unwrap(),
    }
    harness.github.on(Route::get(&issue(4)), Answer::ok(&after));
    resume.send(()).unwrap();

    let reply = pending.await;
    assert_eq!(reply.code(), "approval_mismatch", "{}", reply.json);
    assert!(harness.github.calls_to(&labels_route).is_empty());
    assert!(
        harness
            .audit()
            .iter()
            .any(|r| r["op"] == "issue.agent_run.denied" && r["outcome"] == "approval_mismatch")
    );
}
