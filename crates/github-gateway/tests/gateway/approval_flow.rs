//! A workflow push is checked again after confirmation. The scoped token is revoked on
//! both success and failure.

use std::path::{Path, PathBuf};

use serde_json::json;

use crate::support::approvals::{WORKFLOW, revocations};
use crate::support::fake_github::{Answer, Route};
use crate::support::harness::{Harness, REPO, STEP_UP_TOKEN};
use crate::support::scenario::{
    BRANCH, BRANCH_IN_URL, absent, feature_commit, push_request, with_step_up_repository,
};
use github_gateway_test_support::git_fixture::Work;

#[tokio::test]
async fn an_approved_push_checks_the_scoped_token_and_leaves_no_token_on_disk() {
    let (harness, work) = with_step_up_repository().await;
    let prepared = feature_commit(&work, WORKFLOW, "on: push\n");
    let reply = harness
        .send(&push_request(&prepared, BRANCH, &absent()))
        .await;
    assert!(reply.is_ok(), "{}", reply.json);
    assert_no_token_on_disk(&harness);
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
}

/// Change the remote while the owner is confirming, before a step-up token can be minted.
async fn assert_rechecked(change: impl FnOnce(&Harness, &Work), code: &str) {
    let (harness, work) = with_step_up_repository().await;
    let prepared = feature_commit(&work, WORKFLOW, "on: push\n");
    let request = push_request(&prepared, BRANCH, &absent());
    let (shown, resume) = harness.owner.pause_next_prompt();
    let push = harness.send(&request);
    tokio::pin!(push);
    tokio::select! {
        reply = &mut push => panic!("no prompt: {}", reply.json),
        result = shown => result.unwrap(),
    }
    change(&harness, &work);
    resume.send(()).unwrap();
    let reply = push.await;

    assert_eq!(reply.code(), code, "{}", reply.json);
    assert_ne!(
        harness.remotes.tip(REPO, BRANCH).as_deref(),
        Some(work.git(&["rev-parse", BRANCH]).as_str())
    );
    assert!(harness.mint_runs().is_empty());
    assert_no_token_on_disk(&harness);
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
async fn the_token_is_revoked_even_when_the_push_fails() {
    let (harness, work) = with_step_up_repository().await;
    let prepared = feature_commit(&work, WORKFLOW, "on: push\n");
    harness
        .remotes
        .install_pre_receive(REPO, "#!/bin/sh\necho 'declined' >&2\nexit 1\n");

    let reply = harness
        .send(&push_request(&prepared, BRANCH, &absent()))
        .await;

    assert_eq!(reply.code(), "github_rejected", "{}", reply.json);
    assert_eq!(revocations(&harness).len(), 1);
    assert_eq!(harness.remotes.tip(REPO, BRANCH), None);
    assert_no_token_on_disk(&harness);
}

#[tokio::test]
async fn a_token_that_reaches_more_than_the_repository_is_revoked_and_never_used() {
    let (harness, work) = with_step_up_repository().await;
    let prepared = feature_commit(&work, WORKFLOW, "on: push\n");
    let wide = json!({ "total_count": 2, "repositories": [
        { "full_name": REPO }, { "full_name": "furedea/other" }
    ]});
    harness
        .github
        .on(Route::get("/installation/repositories"), Answer::ok(&wide));

    let reply = harness
        .send(&push_request(&prepared, BRANCH, &absent()))
        .await;

    assert_eq!(reply.code(), "internal", "{}", reply.json);
    assert_eq!(revocations(&harness).len(), 1);
    assert_eq!(harness.remotes.tip(REPO, BRANCH), None);
    assert_no_token_on_disk(&harness);
}

fn assert_no_token_on_disk(harness: &Harness) {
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
async fn a_step_up_token_a_stopped_gateway_left_on_disk_is_removed_at_start() {
    let (mut harness, _work) = with_step_up_repository().await;
    let left = harness.dir.path().join("state/step_up/interrupted");
    std::fs::create_dir_all(&left).unwrap();
    std::fs::write(left.join("token"), STEP_UP_TOKEN).unwrap();

    harness.restart();

    assert!(!left.exists());
}
