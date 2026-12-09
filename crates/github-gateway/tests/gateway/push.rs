//! `git.push`: what a push does when it is allowed.

use serde_json::json;

use crate::support::fake_github::{Answer, Route};
use crate::support::harness::{APP, Harness, REPO, Reply, TOKEN};
use crate::support::scenario::{BRANCH, absent, at, feature_commit, push_request, with_repository};

#[tokio::test]
async fn a_new_branch_is_pushed_from_a_bundle_with_an_absent_lease() {
    let (harness, work) = with_repository().await;
    let prepared = feature_commit(&work, "src/lib.rs", "pub fn answer() -> u8 { 42 }\n");

    let reply = harness
        .send(&push_request(&prepared, BRANCH, &absent()))
        .await;

    assert!(reply.is_ok(), "{}", reply.json);
    assert_eq!(reply.op(), "git.push");
    assert_eq!(reply.result()["branch"], BRANCH);
    assert_eq!(reply.result()["new_oid"], prepared.new_oid);
    assert!(reply.result().get("old_oid").is_none());
    assert_eq!(harness.remotes.tip(REPO, BRANCH), Some(prepared.new_oid));
}

#[tokio::test]
async fn a_branch_the_gateway_pushed_is_updated_with_a_lease_on_its_tip() {
    let (harness, work) = with_repository().await;
    let first = feature_commit(&work, "a.txt", "one\n");
    harness.send(&push_request(&first, BRANCH, &absent())).await;
    work.commit("b.txt", "two\n");
    let second = work.prepare(&format!("{}..{BRANCH}", first.new_oid), BRANCH);

    let reply = harness
        .send(&push_request(&second, BRANCH, &at(&first.new_oid)))
        .await;

    assert!(reply.is_ok(), "{}", reply.json);
    assert_eq!(reply.result()["old_oid"], first.new_oid);
    assert_eq!(reply.result()["new_oid"], second.new_oid);
    assert_eq!(harness.remotes.tip(REPO, BRANCH), Some(second.new_oid));
}

#[tokio::test]
async fn a_history_rewrite_is_pushed_when_no_rule_forbids_it() {
    let (harness, work) = with_repository().await;
    let first = feature_commit(&work, "a.txt", "one\n");
    harness.send(&push_request(&first, BRANCH, &absent())).await;
    work.git(&["reset", "--quiet", "--hard", "main"]);
    work.commit("c.txt", "rewritten\n");
    let rewritten = work.prepare(&format!("main..{BRANCH}"), BRANCH);

    let reply = harness
        .send(&push_request(&rewritten, BRANCH, &at(&first.new_oid)))
        .await;

    assert!(reply.is_ok(), "{}", reply.json);
    assert_eq!(harness.remotes.tip(REPO, BRANCH), Some(rewritten.new_oid));
}

#[tokio::test]
async fn a_branch_pushed_by_the_app_according_to_github_is_updated_without_the_ledger() {
    let (harness, work) = with_repository().await;
    let first = feature_commit(&work, "a.txt", "one\n");
    work.push_directly(BRANCH);
    let activity = json!([{ "actor": { "login": APP }, "after": first.new_oid }]);
    harness.github.on(
        Route::get(&format!("/repos/{REPO}/activity")),
        Answer::ok(&activity),
    );
    work.commit("b.txt", "two\n");
    let second = work.prepare(&format!("{}..{BRANCH}", first.new_oid), BRANCH);

    let reply = harness
        .send(&push_request(&second, BRANCH, &at(&first.new_oid)))
        .await;

    assert!(reply.is_ok(), "{}", reply.json);
    let queries = harness
        .github
        .calls_to(&Route::get(&format!("/repos/{REPO}/activity")));
    assert!(
        !queries[0].query.contains("activity_type"),
        "{}",
        queries[0].query
    );
    assert!(
        queries[0].query.contains("ref=feat%2Fwork") || queries[0].query.contains("ref=feat/work")
    );
}

#[tokio::test]
async fn the_ledger_survives_a_restart_of_the_gateway_state() {
    let (harness, work) = with_repository().await;
    let first = feature_commit(&work, "a.txt", "one\n");
    harness.send(&push_request(&first, BRANCH, &absent())).await;

    let ledger =
        std::fs::read_to_string(harness.dir.path().join("state/push_ledger.jsonl")).unwrap();

    assert!(
        ledger.contains(BRANCH) && ledger.contains(&first.new_oid),
        "{ledger}"
    );
}

#[tokio::test]
async fn github_receives_the_write_token_and_the_token_is_read_again_for_each_request() {
    let (harness, work) = with_repository().await;
    let first = feature_commit(&work, "a.txt", "one\n");
    harness.send(&push_request(&first, BRANCH, &absent())).await;
    std::fs::write(harness.token_path(), "ghs_the_rotated_token\n").unwrap();
    work.commit("b.txt", "two\n");
    let second = work.prepare(&format!("{}..{BRANCH}", first.new_oid), BRANCH);

    harness
        .send(&push_request(&second, BRANCH, &at(&first.new_oid)))
        .await;

    let calls = harness
        .github
        .calls_to(&Route::get(&format!("/repos/{REPO}")));
    assert_eq!(
        calls[0].authorization.as_deref(),
        Some(format!("Bearer {TOKEN}").as_str())
    );
    assert_eq!(
        calls.last().unwrap().authorization.as_deref(),
        Some("Bearer ghs_the_rotated_token")
    );
}

#[tokio::test]
async fn a_repository_with_very_many_branches_is_pushed_to_like_any_other() {
    let (harness, work) = with_repository().await;
    harness.remotes.add_branches(REPO, 30_000);
    let prepared = feature_commit(&work, "a.txt", "one\n");

    let reply = harness
        .send(&push_request(&prepared, BRANCH, &absent()))
        .await;

    assert!(reply.is_ok(), "{}", reply.json);
}

/// Pushes a new commit with a lease on the branch's tip while its owner pushes the same commit
/// first, so git finds the branch already there and reports the push up to date.
async fn push_onto_a_branch_already_at_its_commit() -> (Harness, Reply, String) {
    let (harness, work) = with_repository().await;
    let first = feature_commit(&work, "a.txt", "one\n");
    work.push_directly(BRANCH);
    work.commit("b.txt", "two\n");
    let second = work.prepare(&format!("{}..{BRANCH}", first.new_oid), BRANCH);
    let owner = harness.remotes.clone_of(REPO);
    owner.git(&["fetch", "--quiet", work.dir().to_str().unwrap(), BRANCH]);
    owner.git(&["checkout", "--quiet", "-B", BRANCH, "FETCH_HEAD"]);
    let activity = json!([{ "actor": { "login": APP }, "after": first.new_oid }]);
    let owner_pushes_the_same_commit = move || owner.push_directly(BRANCH);
    harness.github.on(
        Route::get(&format!("/repos/{REPO}/activity")),
        Answer::ok(&activity).then(owner_pushes_the_same_commit),
    );

    let reply = harness
        .send(&push_request(&second, BRANCH, &at(&first.new_oid)))
        .await;
    (harness, reply, second.new_oid)
}

#[tokio::test]
async fn a_push_that_finds_the_branch_already_at_its_commit_reports_that_nothing_moved() {
    let (harness, reply, new_oid) = push_onto_a_branch_already_at_its_commit().await;

    assert!(reply.is_ok(), "{}", reply.json);
    assert_eq!(reply.result()["old_oid"], new_oid);
    assert_eq!(reply.result()["new_oid"], new_oid);
    assert_eq!(harness.remotes.tip(REPO, BRANCH), Some(new_oid));
}

#[tokio::test]
async fn a_push_that_finds_the_branch_already_at_its_commit_is_not_recorded_as_the_apps() {
    let (harness, reply, new_oid) = push_onto_a_branch_already_at_its_commit().await;

    assert!(reply.is_ok(), "{}", reply.json);
    let ledger = std::fs::read_to_string(harness.dir.path().join("state/push_ledger.jsonl"))
        .unwrap_or_default();
    assert!(!ledger.contains(&new_oid), "{ledger}");
}
