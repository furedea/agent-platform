//! Inline step-up approval during `git.push`: the owner is asked directly in the push request,
//! and an approval carries the push out once with a revoked token; a refusal pushes nothing.

use serde_json::Value;

use crate::support::approvals::{WORKFLOW, ops_in_audit, revocations, state_of};
use crate::support::harness::{REPO, STEP_UP_TOKEN};
use crate::support::scenario::{
    BRANCH, absent, feature_commit, push_request, with_inline_step_up_repository,
    with_step_up_repository,
};

#[tokio::test]
async fn an_inline_approved_push_goes_out_once_with_a_revoked_token_and_audit_steps() {
    let (harness, work) = with_inline_step_up_repository().await;
    let prepared = feature_commit(&work, WORKFLOW, "on: push\njobs: {}\n");

    let reply = harness
        .send(&push_request(&prepared, BRANCH, &absent()))
        .await;

    assert!(reply.is_ok(), "{}", reply.json);
    assert_eq!(reply.result()["outcome"], "pushed", "{}", reply.json);
    assert_eq!(reply.result()["new_oid"], prepared.new_oid);
    assert_eq!(
        harness.remotes.tip(REPO, BRANCH),
        Some(prepared.new_oid.clone())
    );
    assert_eq!(harness.mint_runs().len(), 1);
    assert_eq!(
        revocations(&harness),
        vec![Some(format!("Bearer {STEP_UP_TOKEN}"))]
    );
    let prompts = harness.owner.prompts();
    assert_eq!(prompts.len(), 1);
    let short = &prepared.new_oid[..12];
    let missing: Vec<&str> = [REPO, BRANCH, short, WORKFLOW]
        .into_iter()
        .filter(|expected| !prompts[0].contains(expected))
        .collect();
    assert!(missing.is_empty(), "{missing:?} missing from {prompts:?}");
    let ops = ops_in_audit(&harness);
    let missing: Vec<&str> = [
        "git.push",
        "push.approval_requested",
        "approval.approved",
        "approval.executed",
    ]
    .into_iter()
    .filter(|expected| !ops.contains(&(*expected).to_owned()))
    .collect();
    assert!(missing.is_empty(), "{missing:?} missing from {ops:?}");
    let audit = harness.audit();
    let executed = audit
        .iter()
        .find(|record| record["op"] == "approval.executed")
        .unwrap();
    assert_eq!(executed["outcome"], "ok");
    let id = executed["approval_id"].as_str().unwrap();
    assert_eq!(state_of(&harness, id).await, "pushed");
    let request = audit
        .iter()
        .find(|record| record["op"] == "git.push")
        .unwrap();
    assert_eq!(request["outcome"], "ok");
    let log = std::fs::read_to_string(harness.audit_path()).unwrap();
    let leaked: Vec<&str> = [STEP_UP_TOKEN, prepared.bundle.as_str()]
        .into_iter()
        .filter(|secret| log.contains(secret))
        .collect();
    assert!(leaked.is_empty(), "the audit log holds {leaked:?}");
}

#[tokio::test]
async fn an_inline_owner_cancel_pushes_nothing_and_records_the_refusal() {
    let (harness, work) = with_inline_step_up_repository().await;
    harness.owner.refuse();
    let prepared = feature_commit(&work, WORKFLOW, "on: push\njobs: {}\n");

    let reply = harness
        .send(&push_request(&prepared, BRANCH, &absent()))
        .await;

    assert_eq!(reply.code(), "owner_not_verified", "{}", reply.json);
    assert_eq!(harness.remotes.tip(REPO, BRANCH), None);
    assert!(harness.mint_runs().is_empty());
    assert!(revocations(&harness).is_empty());
    let audit = harness.audit();
    let request = audit
        .iter()
        .find(|record| record["op"] == "git.push")
        .unwrap();
    assert_eq!(request["outcome"], "owner_not_verified");
    let denied = audit
        .iter()
        .find(|record| record["op"] == "approval.denied")
        .unwrap();
    let id = denied["approval_id"].as_str().unwrap();
    assert_eq!(state_of(&harness, id).await, "denied");
}

#[tokio::test]
async fn admin_mode_keeps_the_two_step_hold_without_asking_inline() {
    let (harness, work) = with_step_up_repository().await;
    let prepared = feature_commit(&work, WORKFLOW, "on: push\njobs: {}\n");

    let reply = harness
        .send(&push_request(&prepared, BRANCH, &absent()))
        .await;

    assert!(reply.is_ok(), "{}", reply.json);
    assert_eq!(reply.result()["outcome"], "approval_required");
    assert!(harness.owner.prompts().is_empty());
    assert_eq!(harness.remotes.tip(REPO, BRANCH), None);
    assert!(harness.mint_runs().is_empty());
    assert!(matches!(reply.result()["approval_id"], Value::String(_)));
}
