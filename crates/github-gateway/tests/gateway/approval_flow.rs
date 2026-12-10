//! What the owner's decision on a held push does (furedea/agent-platform#13, D2 to D4 and plan
//! points 2 to 5): the push goes out once, with a token scoped to the repository that is revoked
//! afterwards, only after the owner confirms on the device and every check passes again.

use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

use crate::support::fake_github::{Answer, Route};
use crate::support::harness::{Harness, REPO, Reply, STEP_UP_TOKEN, TOKEN};
use crate::support::scenario::{
    BRANCH, BRANCH_IN_URL, absent, feature_commit, push_request, with_step_up_repository,
};
use github_gateway_test_support::git_fixture::{Prepared, Work};

const WORKFLOW: &str = ".github/workflows/ci.yml";

/// A Gateway holding a push that adds a workflow file: the approval ID and the push.
async fn held() -> (Harness, Work, String, Prepared) {
    let (harness, work) = with_step_up_repository().await;
    let prepared = feature_commit(&work, WORKFLOW, "on: push\njobs: {}\n");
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

async fn show(harness: &Harness, id: &str) -> Reply {
    harness
        .send_admin(&json!({ "op": "approval.show", "params": { "approval_id": id } }))
        .await
}

async fn digest_of(harness: &Harness, id: &str) -> String {
    let shown = show(harness, id).await;
    shown.result()["record_digest"].as_str().unwrap().to_owned()
}

async fn approve_with(harness: &Harness, id: &str, digest: &str) -> Reply {
    let request = json!({
        "op": "approval.approve",
        "params": { "approval_id": id, "record_digest": digest },
    });
    harness.send_admin(&request).await
}

async fn approve(harness: &Harness, id: &str) -> Reply {
    let digest = digest_of(harness, id).await;
    approve_with(harness, id, &digest).await
}

async fn state_of(harness: &Harness, id: &str) -> String {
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

fn revocations(harness: &Harness) -> Vec<Option<String>> {
    harness
        .github
        .calls_to(&Route::delete("/installation/token"))
        .into_iter()
        .map(|call| call.authorization)
        .collect()
}

fn ops_in_audit(harness: &Harness) -> Vec<String> {
    harness
        .audit()
        .iter()
        .filter_map(|record| record["op"].as_str().map(str::to_owned))
        .collect()
}

#[tokio::test]
async fn an_approved_push_goes_out_with_a_repository_scoped_token_that_is_then_revoked() {
    let (harness, _work, id, prepared) = held().await;

    let reply = approve(&harness, &id).await;

    assert!(reply.is_ok(), "{}", reply.json);
    assert_eq!(reply.result()["push"]["new_oid"], prepared.new_oid);
    assert_eq!(
        harness.remotes.tip(REPO, BRANCH),
        Some(prepared.new_oid.clone())
    );
    let runs = harness.mint_runs();
    assert_eq!(runs.len(), 1);
    assert!(
        runs[0].starts_with(&format!("--repository {REPO} ")),
        "{runs:?}"
    );
    let scope_checks = harness
        .github
        .calls_to(&Route::get("/installation/repositories"));
    assert_eq!(
        scope_checks[0].authorization.as_deref(),
        Some(format!("Bearer {STEP_UP_TOKEN}").as_str())
    );
    assert_eq!(
        revocations(&harness),
        vec![Some(format!("Bearer {STEP_UP_TOKEN}"))]
    );
    assert_eq!(state_of(&harness, &id).await, "pushed");
}

#[tokio::test]
async fn the_owner_is_shown_what_they_approve() {
    let (harness, _work, id, prepared) = held().await;

    approve(&harness, &id).await;

    let prompts = harness.owner.prompts();
    assert_eq!(prompts.len(), 1);
    assert!(prompts[0].contains(REPO), "{prompts:?}");
    assert!(prompts[0].contains(BRANCH), "{prompts:?}");
    assert!(prompts[0].contains(&prepared.new_oid[..12]), "{prompts:?}");
}

#[tokio::test]
async fn without_the_owner_s_confirmation_on_the_device_nothing_is_pushed() {
    let (harness, _work, id, _) = held().await;
    harness.owner.refuse();

    let reply = approve(&harness, &id).await;

    assert_eq!(reply.code(), "owner_not_verified", "{}", reply.json);
    assert_eq!(harness.remotes.tip(REPO, BRANCH), None);
    assert!(harness.mint_runs().is_empty());
    assert_eq!(state_of(&harness, &id).await, "pending");
}

#[tokio::test]
async fn an_approval_is_used_once_even_after_a_restart() {
    let (mut harness, _work, id, _) = held().await;
    let digest = digest_of(&harness, &id).await;
    assert!(approve_with(&harness, &id, &digest).await.is_ok());

    harness.restart();
    let again = approve_with(&harness, &id, &digest).await;

    assert_eq!(again.code(), "approval_not_pending", "{}", again.json);
    assert_eq!(harness.mint_runs().len(), 1);
}

#[tokio::test]
async fn a_digest_of_another_record_is_refused_before_the_owner_is_asked() {
    let (harness, _work, id, _) = held().await;

    let reply = approve_with(&harness, &id, &"0".repeat(64)).await;

    assert_eq!(reply.code(), "approval_mismatch", "{}", reply.json);
    assert!(harness.owner.prompts().is_empty());
    assert_eq!(state_of(&harness, &id).await, "pending");
}

#[tokio::test]
async fn a_newer_push_to_the_branch_supersedes_the_older_approval_for_good() {
    let (mut harness, work, first, _) = held().await;
    work.commit(".github/workflows/second.yml", "on: push\njobs: {}\n");
    let second = work.prepare(&format!("main..{BRANCH}"), BRANCH);
    harness
        .send(&push_request(&second, BRANCH, &absent()))
        .await;

    harness.restart();
    let reply = approve(&harness, &first).await;

    assert_eq!(reply.code(), "approval_not_pending", "{}", reply.json);
    assert_eq!(state_of(&harness, &first).await, "superseded");
    assert!(ops_in_audit(&harness).contains(&"approval.superseded".to_owned()));
}

#[tokio::test]
async fn a_denied_approval_cannot_be_approved() {
    let (harness, _work, id, _) = held().await;

    let denied = harness
        .send_admin(&json!({ "op": "approval.deny", "params": { "approval_id": id } }))
        .await;
    let reply = approve(&harness, &id).await;

    assert!(denied.is_ok(), "{}", denied.json);
    assert_eq!(reply.code(), "approval_not_pending", "{}", reply.json);
    assert_eq!(state_of(&harness, &id).await, "denied");
    assert!(ops_in_audit(&harness).contains(&"approval.denied".to_owned()));
}

#[tokio::test]
async fn an_agent_cannot_approve_through_its_own_socket() {
    let (harness, _work, id, _) = held().await;
    let digest = digest_of(&harness, &id).await;

    let reply = harness
        .send(&json!({
            "op": "approval.approve",
            "params": { "approval_id": id, "record_digest": digest },
        }))
        .await;

    assert_eq!(reply.code(), "invalid_request", "{}", reply.json);
    assert_eq!(state_of(&harness, &id).await, "pending");
}

#[tokio::test]
async fn an_agent_cannot_read_an_approval_of_another_repository() {
    let (harness, _work, id, _) = held().await;
    harness.stub_repository("furedea/other", "main");

    let reply = harness
        .send(&json!({
            "op": "approval.status",
            "params": { "repository": "furedea/other", "approval_id": id },
        }))
        .await;

    assert_eq!(reply.code(), "not_found", "{}", reply.json);
}

/// Approves a held push after `change` altered the world, and expects `code` with nothing
/// pushed and no token minted.
async fn assert_rechecked(change: impl FnOnce(&Harness, &Work), code: &str) {
    let (harness, work, id, _) = held().await;
    change(&harness, &work);

    let reply = approve(&harness, &id).await;

    assert_eq!(reply.code(), code, "{}", reply.json);
    assert_ne!(
        harness.remotes.tip(REPO, BRANCH).as_deref(),
        Some(work.git(&["rev-parse", BRANCH]).as_str())
    );
    assert!(harness.mint_runs().is_empty());
    assert_eq!(state_of(&harness, &id).await, "failed");
}

/// Creates the agent's branch on the remote from another clone, so the lease no longer holds.
fn someone_else_pushes_the_branch(harness: &Harness, _: &Work) {
    let other = harness.remotes.clone_of(REPO);
    other.git(&["checkout", "--quiet", "-b", BRANCH]);
    other.commit("other.txt", "someone else\n");
    other.push_directly(BRANCH);
}

#[tokio::test]
async fn the_lease_is_checked_again_before_the_push() {
    assert_rechecked(someone_else_pushes_the_branch, "lease_mismatch").await;
}

#[tokio::test]
async fn the_default_branch_is_checked_again_before_the_push() {
    assert_rechecked(
        |harness, _| harness.stub_repository(REPO, BRANCH),
        "ref_not_allowed",
    )
    .await;
}

#[tokio::test]
async fn the_branch_rules_are_checked_again_before_the_push() {
    assert_rechecked(
        |harness, _| harness.stub_rules(BRANCH_IN_URL, &json!([{ "type": "creation" }])),
        "ref_not_allowed",
    )
    .await;
}

/// Moves `main` to the agent's branch, so its commits are no longer new.
fn merge_the_branch_into_main(_: &Harness, work: &Work) {
    work.git(&["push", "--quiet", "origin", &format!("{BRANCH}:main")]);
}

#[tokio::test]
async fn new_commits_that_are_no_longer_the_approved_ones_are_refused() {
    assert_rechecked(merge_the_branch_into_main, "approval_mismatch").await;
}

#[tokio::test]
async fn a_stored_bundle_swapped_for_another_is_refused() {
    let (harness, work, id, _) = held().await;
    work.commit(".github/workflows/evil.yml", "on: push\n");
    let other = work.prepare(&format!("main..{BRANCH}"), BRANCH);
    let stored = harness
        .dir
        .path()
        .join("state/approvals")
        .join(&id)
        .join("bundle");
    std::fs::write(&stored, STANDARD.decode(&other.bundle).unwrap()).unwrap();

    let reply = approve(&harness, &id).await;

    assert_eq!(reply.code(), "approval_mismatch", "{}", reply.json);
    assert_eq!(harness.remotes.tip(REPO, BRANCH), None);
    assert!(harness.mint_runs().is_empty());
}

#[tokio::test]
async fn the_token_is_revoked_even_when_the_push_fails() {
    let (harness, _work, id, _) = held().await;
    harness
        .remotes
        .install_pre_receive(REPO, "#!/bin/sh\necho 'declined' >&2\nexit 1\n");

    let reply = approve(&harness, &id).await;

    assert_eq!(reply.code(), "github_rejected", "{}", reply.json);
    assert_eq!(revocations(&harness).len(), 1);
    assert_eq!(harness.remotes.tip(REPO, BRANCH), None);
    assert_eq!(state_of(&harness, &id).await, "failed");
}

#[tokio::test]
async fn a_token_that_reaches_more_than_the_repository_is_revoked_and_never_used() {
    let (harness, _work, id, _) = held().await;
    let wide = json!({ "total_count": 2, "repositories": [
        { "full_name": REPO }, { "full_name": "furedea/other" }
    ]});
    harness
        .github
        .on(Route::get("/installation/repositories"), Answer::ok(&wide));

    let reply = approve(&harness, &id).await;

    assert_eq!(reply.code(), "internal", "{}", reply.json);
    assert_eq!(revocations(&harness).len(), 1);
    assert_eq!(harness.remotes.tip(REPO, BRANCH), None);
    assert_eq!(state_of(&harness, &id).await, "failed");
}

#[tokio::test]
async fn the_audit_log_follows_the_approval_and_holds_no_token_or_bundle() {
    let (harness, _work, id, prepared) = held().await;
    let digest = digest_of(&harness, &id).await;

    approve_with(&harness, &id, &digest).await;

    let log = std::fs::read_to_string(harness.audit_path()).unwrap();
    let leaked: Vec<&str> = [TOKEN, STEP_UP_TOKEN, prepared.bundle.as_str()]
        .into_iter()
        .filter(|secret| log.contains(secret))
        .collect();
    assert!(leaked.is_empty(), "the audit log holds {leaked:?}");
    let steps: Vec<Value> = harness
        .audit()
        .into_iter()
        .filter(|record| record["approval_id"] == id.as_str())
        .collect();
    let ops: Vec<&str> = steps
        .iter()
        .filter_map(|step| step["op"].as_str())
        .collect();
    assert_eq!(
        ops,
        [
            "push.approval_requested",
            "approval.approved",
            "approval.executed"
        ]
    );
    assert!(
        steps
            .iter()
            .all(|step| step["record_digest"] == digest.as_str())
    );
    assert_eq!(steps[2]["outcome"], "ok");
}

#[tokio::test]
async fn no_token_is_left_in_the_state_directory() {
    let (harness, _work, id, _) = held().await;

    approve(&harness, &id).await;

    let state = harness.dir.path().join("state");
    let found: Vec<PathBuf> = files_under(&state)
        .into_iter()
        .filter(|path| holds_step_up_token(path))
        .collect();
    assert!(found.is_empty(), "{found:?}");
}

fn holds_step_up_token(path: &Path) -> bool {
    std::fs::read(path).is_ok_and(|bytes| String::from_utf8_lossy(&bytes).contains(STEP_UP_TOKEN))
}

/// Every file under `dir`, however deep.
fn files_under(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .flat_map(|entry| files_at(entry.path()))
        .collect()
}

fn files_at(path: PathBuf) -> Vec<PathBuf> {
    if path.is_dir() {
        files_under(&path)
    } else {
        vec![path]
    }
}
