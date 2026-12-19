//! Merge, branch-update, and per-repository serialization behaviour of `pr.auto_merge`.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

use crate::auto_merge::support::*;
use crate::support::fake_github::{Answer, Route};
use crate::support::harness::Harness;
use github_gateway::Caller;

const MERGE_SHA: &str = "5555555555555555555555555555555555555555";
const OTHER_REPO: &str = "furedea/other";
const OTHER_BASE_SHA: &str = "6666666666666666666666666666666666666666";
const OTHER_HEAD_SHA: &str = "7777777777777777777777777777777777777777";

async fn eligible_harness() -> Harness {
    let harness = auto_merge_harness().await;
    let files = files_list(&[("docs/guide.md", "modified", "", 1, 0)]);
    let diff = "diff --git a/docs/guide.md b/docs/guide.md\n--- a/docs/guide.md\n+++ b/docs/guide.md\n@@ -1 +1 @@\n+hello\n";
    stub_scenario(&harness, "docs: fix typo", "", &files, diff, "clean");
    harness
}

fn blocked_detail(reply: &crate::support::harness::Reply) -> &str {
    reply.result()["reasons"][0]["detail"]
        .as_str()
        .unwrap_or("")
}

#[tokio::test]
async fn a_merge_conflict_409_fails_closed_without_retrying() {
    let harness = eligible_harness().await;
    harness.github.on(
        Route::put(&merge_path()),
        Answer::status(409, &json!({ "message": "Head branch was modified" })),
    );

    let reply = harness.send(&request()).await;

    assert_eq!(reply_outcome(&reply), "blocked", "{}", reply.json);
    assert_eq!(reply.result()["reasons"][0]["category"], "eligibility");
    assert!(blocked_detail(&reply).contains("409"), "{}", reply.json);
    assert_eq!(harness.github.calls_to(&Route::put(&merge_path())).len(), 1);
    let audit = evaluation_audit(&harness);
    assert_eq!(audit["verdict"], "blocked");
    assert_eq!(audit["head_sha"], HEAD_SHA);
}

#[tokio::test]
async fn a_merge_rejected_as_unmergeable_405_fails_closed() {
    let harness = eligible_harness().await;
    harness.github.on(
        Route::put(&merge_path()),
        Answer::status(405, &json!({ "message": "Pull Request is not mergeable" })),
    );

    let reply = harness.send(&request()).await;

    assert_eq!(reply_outcome(&reply), "blocked", "{}", reply.json);
    assert!(blocked_detail(&reply).contains("405"), "{}", reply.json);
    assert_eq!(harness.github.calls_to(&Route::put(&merge_path())).len(), 1);
    assert_eq!(evaluation_audit(&harness)["verdict"], "blocked");
}

#[tokio::test]
async fn a_merge_answer_without_a_valid_sha_is_not_reported_as_merged() {
    let harness = eligible_harness().await;
    harness.github.on(
        Route::put(&merge_path()),
        Answer::ok(&json!({ "merged": true })),
    );

    let reply = harness.send(&request()).await;

    assert_eq!(reply_outcome(&reply), "blocked", "{}", reply.json);
    assert!(blocked_detail(&reply).contains("SHA"), "{}", reply.json);
    assert_eq!(evaluation_audit(&harness)["verdict"], "blocked");
}

async fn assert_behind_update_refusal_blocks(status: u16) {
    let harness = auto_merge_harness().await;
    let files = files_list(&[("docs/guide.md", "modified", "", 1, 0)]);
    let diff = "diff --git a/docs/guide.md b/docs/guide.md\n--- a/docs/guide.md\n+++ b/docs/guide.md\n@@ -1 +1 @@\n+hello\n";
    stub_scenario(&harness, "docs: update", "", &files, diff, "behind");
    harness.github.on(
        Route::put(&update_branch_path()),
        Answer::status(status, &json!({ "message": "Validation Failed" })),
    );

    let reply = harness.send(&request()).await;

    assert_eq!(reply_outcome(&reply), "blocked", "{}", reply.json);
    assert!(blocked_detail(&reply).contains(&status.to_string()));
    assert_no_merge_call(&harness);
    assert_eq!(
        harness
            .github
            .calls_to(&Route::put(&update_branch_path()))
            .len(),
        1
    );
    assert_eq!(evaluation_audit(&harness)["verdict"], "blocked");
}

#[tokio::test]
async fn a_behind_branch_update_409_or_422_refusal_blocks_without_merging() {
    assert_behind_update_refusal_blocks(409).await;
    assert_behind_update_refusal_blocks(422).await;
}

#[tokio::test]
async fn policy_with_update_branch_false_blocks_behind_without_calling_update_branch() {
    let harness = auto_merge_harness().await;
    let files = files_list(&[("docs/guide.md", "modified", "", 1, 0)]);
    let diff = "diff --git a/docs/guide.md b/docs/guide.md\n--- a/docs/guide.md\n+++ b/docs/guide.md\n@@ -1 +1 @@\n+hello\n";
    stub_scenario(&harness, "docs: update", "", &files, diff, "behind");
    stub_policy(
        &harness,
        r#"{"schema":"agent-platform/auto-merge-policy/v1","level":"L1","update_branch":false}"#,
    );

    let reply = harness.send(&request()).await;

    assert_eq!(reply_outcome(&reply), "blocked", "{}", reply.json);
    assert!(blocked_detail(&reply).contains("behind"), "{}", reply.json);
    assert_no_update_branch_call(&harness);
    assert_no_merge_call(&harness);
    assert_eq!(evaluation_audit(&harness)["verdict"], "blocked");
}

fn stub_other_repo(harness: &Harness) {
    let pull = json!({
        "number": 8,
        "html_url": "https://github.com/furedea/other/pull/8",
        "state": "open",
        "draft": false,
        "title": "docs: other",
        "body": "",
        "user": { "login": "kaito", "type": "User" },
        "base": { "ref": "main", "sha": OTHER_BASE_SHA },
        "head": { "sha": OTHER_HEAD_SHA },
        "mergeable": true,
        "mergeable_state": "clean",
        "additions": 1,
        "deletions": 0,
        "changed_files": 1,
    });
    harness.github.on(
        Route::get(&format!("/repos/{OTHER_REPO}/pulls/8")),
        Answer::ok(&pull),
    );
    harness.github.on(
        Route::get(&format!(
            "/repos/{OTHER_REPO}/contents/.github/auto-merge.json"
        ))
        .with_param("ref", OTHER_BASE_SHA),
        Answer::status(404, &json!({ "message": "Not Found" })),
    );
}

fn gated_files_stub(
    harness: &Harness,
    files: &Value,
) -> (
    tokio::sync::oneshot::Receiver<()>,
    Arc<tokio::sync::Semaphore>,
) {
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let started_tx = Mutex::new(Some(started_tx));
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    harness.github.on(
        Route::get(&files_path()),
        Answer::ok(files)
            .gated(Arc::clone(&gate))
            .then(move || signal_started(&started_tx)),
    );
    (started_rx, gate)
}

fn signal_started(started_tx: &Mutex<Option<tokio::sync::oneshot::Sender<()>>>) {
    if let Some(tx) = started_tx.lock().unwrap().take() {
        let _ = tx.send(());
    }
}

fn spawn_request(harness: &Harness, request: &Value) -> tokio::task::JoinHandle<Value> {
    let gateway = Arc::clone(&harness.gateway);
    let payload = request.to_string().into_bytes();
    tokio::spawn(async move {
        let response = gateway.handle(&payload, Caller::unknown()).await;
        serde_json::from_slice(&response).unwrap()
    })
}

#[tokio::test]
async fn the_same_repository_is_busy_and_another_repository_is_not_blocked() {
    let harness = auto_merge_harness().await;
    let files = files_list(&[("docs/guide.md", "modified", "", 1, 0)]);
    let diff = "diff --git a/docs/guide.md b/docs/guide.md\n--- a/docs/guide.md\n+++ b/docs/guide.md\n@@ -1 +1 @@\n+hello\n";
    stub_scenario(&harness, "docs: fix typo", "", &files, diff, "clean");
    stub_merge_success(&harness, MERGE_SHA);
    stub_other_repo(&harness);
    let (started_rx, gate) = gated_files_stub(&harness, &files);

    let first = spawn_request(&harness, &request());
    tokio::time::timeout(Duration::from_secs(5), started_rx)
        .await
        .expect("the first request did not reach the files call")
        .unwrap();
    let busy = harness.send(&request()).await;
    let other = harness
        .send(&json!({
            "op": "pr.auto_merge",
            "params": { "repository": OTHER_REPO, "number": 8 }
        }))
        .await;
    gate.add_permits(1);
    let merged = tokio::time::timeout(Duration::from_secs(5), first)
        .await
        .expect("the first request did not finish")
        .unwrap();

    assert_eq!(busy.result()["outcome"], "pending", "{}", busy.json);
    assert_eq!(busy.result()["state"], "busy", "{}", busy.json);
    assert_eq!(busy.result()["retry_after_seconds"], 15);
    assert_eq!(busy.result()["head_sha"], HEAD_SHA);
    assert_eq!(other.result()["outcome"], "blocked", "{}", other.json);
    assert_eq!(merged["result"]["outcome"], "merged", "{merged}");
    assert_eq!(merged["result"]["merge_sha"], MERGE_SHA);
    let audits = harness.audit();
    assert!(audits.iter().any(is_busy_audit), "{audits:?}");
    assert!(audits.iter().any(is_merged_audit), "{audits:?}");
}

fn is_busy_audit(record: &Value) -> bool {
    record["op"] == "pr.auto_merge.evaluation"
        && record["verdict"] == "pending"
        && record["state"] == "busy"
}

fn is_merged_audit(record: &Value) -> bool {
    record["op"] == "pr.auto_merge.evaluation" && record["verdict"] == "merged"
}
