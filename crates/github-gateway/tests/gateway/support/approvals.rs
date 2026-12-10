//! What the step-up approval tests share: a held push and the owner's requests about it.

use serde_json::json;

use super::fake_github::Route;
use super::harness::{Harness, REPO, Reply};
use super::scenario::{BRANCH, absent, feature_commit, push_request, with_step_up_repository};
use github_gateway_test_support::git_fixture::{Prepared, Work};

pub(crate) const WORKFLOW: &str = ".github/workflows/ci.yml";

/// A Gateway holding a push that adds a workflow file: the approval ID and the push.
pub(crate) async fn held() -> (Harness, Work, String, Prepared) {
    held_with(WORKFLOW, "on: push\njobs: {}\n").await
}

/// A Gateway holding a push that writes `content` to the workflow file `path`.
pub(crate) async fn held_with(path: &str, content: &str) -> (Harness, Work, String, Prepared) {
    let (harness, work) = with_step_up_repository().await;
    let prepared = feature_commit(&work, path, content);
    let reply = harness
        .send(&push_request(&prepared, BRANCH, &absent()))
        .await;
    assert_eq!(
        reply.result()["outcome"],
        "approval_required",
        "{}",
        reply.json
    );
    let id = reply.result()["approval_id"].as_str().unwrap().to_owned();
    (harness, work, id, prepared)
}

/// The owner's view of an approval.
pub(crate) async fn show(harness: &Harness, id: &str) -> Reply {
    harness
        .send_admin(&json!({ "op": "approval.show", "params": { "approval_id": id } }))
        .await
}

pub(crate) async fn digest_of(harness: &Harness, id: &str) -> String {
    let shown = show(harness, id).await;
    shown.result()["record_digest"].as_str().unwrap().to_owned()
}

pub(crate) async fn approve_with(harness: &Harness, id: &str, digest: &str) -> Reply {
    let request = json!({
        "op": "approval.approve",
        "params": { "approval_id": id, "record_digest": digest },
    });
    harness.send_admin(&request).await
}

pub(crate) async fn approve(harness: &Harness, id: &str) -> Reply {
    let digest = digest_of(harness, id).await;
    approve_with(harness, id, &digest).await
}

pub(crate) async fn state_of(harness: &Harness, id: &str) -> String {
    let request = json!({
        "op": "approval.status",
        "params": { "repository": REPO, "approval_id": id },
    });
    let reply = harness.send(&request).await;
    reply.result()["state"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

pub(crate) fn revocations(harness: &Harness) -> Vec<Option<String>> {
    harness
        .github
        .calls_to(&Route::delete("/installation/token"))
        .into_iter()
        .map(|call| call.authorization)
        .collect()
}

pub(crate) fn ops_in_audit(harness: &Harness) -> Vec<String> {
    harness
        .audit()
        .iter()
        .filter_map(|record| record["op"].as_str().map(str::to_owned))
        .collect()
}
