//! The audit log: every request leaves a record, and no record holds a secret.

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::support::fake_github::{Answer, Route};
use crate::support::harness::{APP, BRANCH_TIP, Harness, REPO, TOKEN};
use crate::support::scenario::{BRANCH, absent, feature_commit, push_request, with_repository};

fn token() -> String {
    format!("{}{}", "ghp_", "a1B2c3D4".repeat(5))
}

fn create_request(title: &str) -> Value {
    json!({ "op": "pr.create", "params": {
        "repository": REPO, "title": title, "body": "body text", "base": "main",
        "head": "feat/work", "draft": false } })
}

fn digest_of(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[tokio::test]
async fn a_carried_out_write_is_recorded_with_who_what_where_and_a_digest() {
    let harness = Harness::start().await;
    let created = json!({ "number": 12, "html_url": "https://github.com/furedea/platform/pull/12",
            "head": { "sha": BRANCH_TIP } });
    harness.github.on(
        Route::post(&format!("/repos/{REPO}/pulls")),
        Answer::status(201, &created),
    );
    harness.stub_branch("feat/work", APP);
    let raw = create_request("feat: add work").to_string();

    harness.send_raw(raw.as_bytes()).await;

    let record = &harness.audit()[0];
    assert_eq!(record["op"], "pr.create");
    assert_eq!(record["repository"], REPO);
    assert_eq!(record["target"], json!({ "ref": "feat/work" }));
    assert_eq!(record["outcome"], "ok");
    assert_eq!(record["payload_digest"], digest_of(raw.as_bytes()));
    assert!(record["caller_uid"].is_null() && record["caller_pid"].is_null());
    assert!(record.get("github_status").is_none());
    let timestamp = record["timestamp"].as_str().unwrap();
    assert!(
        OffsetDateTime::parse(timestamp, &Rfc3339).is_ok(),
        "{timestamp}"
    );
}

#[tokio::test]
async fn a_refused_write_is_recorded_with_its_error_code() {
    let harness = Harness::start().await;
    let mallory = create_request("t")
        .to_string()
        .replace("furedea", "mallory");

    harness.send_raw(mallory.as_bytes()).await;
    harness.send(&create_request(&token())).await;
    harness.send_raw(b"{\"op\":\"pr.merge\"}").await;

    let records = harness.audit();
    assert_eq!(records[0]["outcome"], "repository_not_allowed");
    assert_eq!(records[0]["repository"], "mallory/platform");
    assert_eq!(records[1]["outcome"], "secret_detected");
    assert_eq!(records[1]["op"], "pr.create");
    assert_eq!(records[2]["outcome"], "invalid_request");
    assert!(records[2]["op"].is_null());
    assert_eq!(
        records[2]["payload_digest"],
        digest_of(b"{\"op\":\"pr.merge\"}")
    );
}

#[tokio::test]
async fn the_status_github_refused_with_is_recorded() {
    let harness = Harness::start().await;
    harness.github.on(
        Route::post(&format!("/repos/{REPO}/pulls")),
        Answer::status(422, &json!({ "message": "Validation Failed" })),
    );
    harness.stub_branch("feat/work", APP);

    harness.send(&create_request("feat: add work")).await;

    let record = &harness.audit()[0];
    assert_eq!(record["outcome"], "github_rejected");
    assert_eq!(record["github_status"], 422);
}

#[tokio::test]
async fn a_push_is_recorded_by_branch_and_never_with_the_bundle_or_the_token() {
    let (harness, work) = with_repository().await;
    let prepared = feature_commit(&work, "a.txt", "one\n");
    harness
        .send(&push_request(&prepared, BRANCH, &absent()))
        .await;
    let leaking = feature_commit(&work, "b.txt", &format!("TOKEN={}\n", token()));
    harness
        .send(&push_request(&leaking, BRANCH, &absent()))
        .await;

    let log = std::fs::read_to_string(harness.audit_path()).unwrap();
    let records = harness.audit();

    assert_eq!(records[0]["op"], "git.push");
    assert_eq!(records[0]["target"], json!({ "ref": BRANCH }));
    assert_eq!(records[0]["outcome"], "ok");
    assert_eq!(records[1]["outcome"], "lease_mismatch");
    assert!(
        !log.contains(&prepared.bundle[..60]),
        "the bundle is in the audit log"
    );
    assert!(!log.contains(TOKEN), "the write token is in the audit log");
    assert!(
        !log.contains(&token()),
        "a secret from a request is in the audit log"
    );
}

#[tokio::test]
async fn reads_are_recorded_too() {
    let harness = Harness::start().await;
    harness.github.on(
        Route::get(&format!("/repos/{REPO}/actions/runs")),
        Answer::ok(&json!({ "workflow_runs": [] })),
    );

    harness
        .send(&json!({ "op": "run.list", "params": { "repository": REPO } }))
        .await;

    assert_eq!(harness.audit()[0]["op"], "run.list");
}

/// A branch name that is a valid agent branch and holds a model API key, assembled so this file
/// holds none.
fn branch_with_key() -> String {
    format!("feat/{}{}", "sk-", "proj-abcdefghijklmnopqrstuvwx")
}

#[tokio::test]
async fn a_branch_name_that_holds_a_credential_is_refused_and_never_logged() {
    let harness = Harness::start().await;
    let request = json!({ "op": "pr.create", "params": {
        "repository": REPO, "title": "t", "body": "b", "base": "main",
        "head": branch_with_key(), "draft": false } });

    let reply = harness.send(&request).await;

    assert_eq!(reply.code(), "secret_detected", "{}", reply.json);
    assert!(harness.github.calls().is_empty());
    let log = std::fs::read_to_string(harness.audit_path()).unwrap();
    assert!(!log.contains(&branch_with_key()), "{log}");
    assert_eq!(
        harness.audit()[0]["target"],
        json!({ "ref": "[redacted: credential]" })
    );
}

#[tokio::test]
async fn pushing_to_a_branch_whose_name_holds_a_credential_is_refused_before_any_call() {
    let (harness, work) = with_repository().await;
    let prepared = feature_commit(&work, "a.txt", "one\n");

    let reply = harness
        .send(&push_request(&prepared, &branch_with_key(), &absent()))
        .await;

    assert_eq!(reply.code(), "secret_detected", "{}", reply.json);
    assert!(harness.github.calls().is_empty());
}

#[tokio::test]
async fn a_repository_name_that_holds_a_credential_is_never_logged() {
    let harness = Harness::start().await;
    let name = format!("{}{}", "ghp_", "a1B2c3D4".repeat(5));
    let request =
        json!({ "op": "run.list", "params": { "repository": format!("furedea/{name}") } });
    harness.github.on(
        Route::get(&format!("/repos/furedea/{name}/actions/runs")),
        Answer::ok(&json!({ "workflow_runs": [] })),
    );

    harness.send(&request).await;

    let log = std::fs::read_to_string(harness.audit_path()).unwrap();
    assert!(!log.contains(&name), "{log}");
    assert_eq!(harness.audit()[0]["repository"], "[redacted: credential]");
}
