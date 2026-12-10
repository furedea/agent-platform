//! What the owner reviews is what they approve (furedea/agent-platform#13): the diff shown is the
//! one the record binds, nothing in it can hide a line, and the approvals the owner sees and the
//! states they end in follow the store.

use serde_json::json;

use crate::support::approvals::{WORKFLOW, approve, held, held_with, show, state_of};
use crate::support::harness::{REPO, STEP_UP_TOKEN};
use crate::support::scenario::{BRANCH, absent, push_request, with_step_up_repository};

#[tokio::test]
async fn a_diff_that_would_hide_a_line_on_the_owner_s_terminal_is_shown_escaped() {
    let hiding = "on: push\njobs: {}\n# \u{1b}[1A\u{1b}[2K\r\u{202e}\n";
    let (harness, _work, id, _) = held_with(WORKFLOW, hiding).await;

    let diff = show(&harness, &id).await.result()["workflow_diff"]
        .as_str()
        .unwrap_or_default()
        .to_owned();

    let hidden: Vec<char> = diff
        .chars()
        .filter(|character| character.is_control() && !matches!(character, '\n' | '\t'))
        .collect();
    assert!(hidden.is_empty(), "{hidden:?} in {diff:?}");
    assert!(
        diff.contains("\\u{001b}[1A") && diff.contains("\\u{202e}"),
        "{diff}"
    );
}

#[tokio::test]
async fn a_workflow_path_that_would_hide_what_the_owner_reads_is_refused() {
    let (harness, work) = with_step_up_repository().await;
    let prepared = crate::support::scenario::feature_commit(
        &work,
        ".github/workflows/x\u{1b}[2K.yml",
        "on: push\n",
    );

    let reply = harness
        .send(&push_request(&prepared, BRANCH, &absent()))
        .await;

    assert_eq!(reply.code(), "bundle_invalid", "{}", reply.json);
    assert!(!reply.message().contains('\u{1b}'), "{}", reply.message());
}

#[tokio::test]
async fn a_stored_diff_that_is_not_the_one_the_record_binds_is_not_shown() {
    let (harness, _work, id, _) = held().await;
    let stored = harness
        .dir
        .path()
        .join("state/approvals")
        .join(&id)
        .join("workflow.diff");
    std::fs::write(stored, "+ run: echo harmless\n").unwrap();

    let reply = show(&harness, &id).await;

    assert_eq!(reply.code(), "approval_mismatch", "{}", reply.json);
}

#[tokio::test]
async fn pushing_the_same_commits_again_returns_the_same_pending_approval() {
    let (harness, _work, id, prepared) = held().await;

    let again = harness
        .send(&push_request(&prepared, BRANCH, &absent()))
        .await;

    assert_eq!(again.result()["approval_id"], id.as_str(), "{}", again.json);
    assert_eq!(state_of(&harness, &id).await, "pending");
}

#[tokio::test]
async fn the_owner_s_list_holds_every_approval_with_its_digest_and_state() {
    let (harness, _work, id, _) = held().await;

    let reply = harness
        .send_admin(&json!({ "op": "approval.list", "params": {} }))
        .await;

    let approvals = reply.result()["approvals"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(approvals.len(), 1, "{}", reply.json);
    assert_eq!(approvals[0]["record"]["approval_id"], id.as_str());
    assert_eq!(approvals[0]["state"], "pending");
    assert_eq!(approvals[0]["record"]["repository"], REPO);
}

#[tokio::test]
async fn an_unknown_approval_is_not_found() {
    let (harness, _work, _id, _) = held().await;

    let reply = harness
        .send(&json!({
            "op": "approval.status",
            "params": { "repository": REPO, "approval_id": "f".repeat(32) },
        }))
        .await;

    assert_eq!(reply.code(), "not_found", "{}", reply.json);
}

#[tokio::test]
async fn a_refusal_of_an_approval_that_is_no_longer_pending_names_its_state() {
    let (harness, _work, id, _) = held().await;
    harness
        .send_admin(&json!({ "op": "approval.deny", "params": { "approval_id": id } }))
        .await;

    let reply = approve(&harness, &id).await;

    assert!(reply.message().contains("denied"), "{}", reply.json);
}

#[tokio::test]
async fn an_approval_a_stopped_gateway_left_consumed_has_failed_after_the_restart() {
    let (mut harness, _work, id, _) = held().await;
    let events = harness
        .dir
        .path()
        .join("state/approvals")
        .join(&id)
        .join("events.jsonl");
    let mut log = std::fs::read_to_string(&events).unwrap();
    log.push_str("{\"state\":\"consumed\",\"at\":\"2026-12-10T09:01:00Z\"}\n");
    std::fs::write(&events, log).unwrap();

    harness.restart();

    assert_eq!(state_of(&harness, &id).await, "failed");
    let steps: Vec<String> = harness
        .audit()
        .into_iter()
        .filter(|record| record["approval_id"] == id.as_str())
        .filter_map(|record| record["op"].as_str().map(str::to_owned))
        .collect();
    assert_eq!(steps, ["push.approval_requested", "approval.executed"]);
}

#[tokio::test]
async fn new_commits_that_change_the_same_workflow_files_but_differ_are_refused() {
    let (harness, work) = with_step_up_repository().await;
    work.branch_from(BRANCH, "main");
    let base = work.commit("notes.txt", "first\n");
    work.commit(WORKFLOW, "on: push\n");
    let prepared = work.prepare(&format!("main..{BRANCH}"), BRANCH);
    let held = harness
        .send(&push_request(&prepared, BRANCH, &absent()))
        .await;
    let id = held.result()["approval_id"].as_str().unwrap().to_owned();
    work.git(&[
        "push",
        "--quiet",
        "origin",
        &format!("{base}:refs/heads/main"),
    ]);

    let reply = approve(&harness, &id).await;

    assert_eq!(reply.code(), "approval_mismatch", "{}", reply.json);
    assert!(harness.mint_runs().is_empty());
}

#[tokio::test]
async fn a_failed_push_records_why_in_the_state_log_and_no_token_on_disk() {
    let (harness, _work, id, _) = held().await;
    harness
        .remotes
        .install_pre_receive(REPO, "#!/bin/sh\nexit 1\n");

    approve(&harness, &id).await;

    let events = harness
        .dir
        .path()
        .join("state/approvals")
        .join(&id)
        .join("events.jsonl");
    let log = std::fs::read_to_string(events).unwrap();
    let last = log.lines().last().unwrap_or_default();
    assert!(
        last.contains("\"failed\"") && last.contains("github_rejected 422"),
        "{log}"
    );
    assert!(!log.contains(STEP_UP_TOKEN));
}

#[tokio::test]
async fn a_step_up_token_a_stopped_gateway_left_on_disk_is_removed_at_start() {
    let (mut harness, _work, _id, _) = held().await;
    let left = harness.dir.path().join("state/step_up/interrupted");
    std::fs::create_dir_all(&left).unwrap();
    std::fs::write(left.join("token"), STEP_UP_TOKEN).unwrap();

    harness.restart();

    assert!(!left.exists());
}

#[tokio::test]
async fn an_approval_for_an_owner_no_longer_trusted_is_refused_before_anything_is_asked() {
    let (mut harness, _work, id, _) = held().await;
    harness.restart_trusting(&["someone-else"]);

    let reply = approve(&harness, &id).await;

    assert_eq!(reply.code(), "repository_not_allowed", "{}", reply.json);
    assert!(harness.owner.prompts().is_empty());
    assert!(harness.mint_runs().is_empty());
    assert_eq!(harness.remotes.tip(REPO, BRANCH), None);
}
