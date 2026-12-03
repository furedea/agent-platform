//! `git.push`: every way a push is refused, and that a refused push changes nothing.

use serde_json::{Value, json};

use crate::support::fake_github::{Answer, FakeGithub, Route};
use crate::support::git_fixture::Work;
use crate::support::harness::{APP, Harness, REPO, Reply};
use crate::support::scenario::{
    BRANCH, BRANCH_IN_URL, absent, at, feature_commit, push_request, with_repository,
};

fn activity_route() -> Route {
    Route::get(&format!("/repos/{REPO}/activity"))
}

/// Makes GitHub's activity record say `login` pushed `tip` last.
fn stub_last_push(harness: &Harness, login: &str, tip: &str) {
    let activity = json!([{ "actor": { "login": login }, "after": tip }]);
    harness.github.on(activity_route(), Answer::ok(&activity));
}

/// A branch someone other than the Gateway pushed: on the remote, absent from the ledger.
fn branch_pushed_directly(work: &Work) -> String {
    let prepared = feature_commit(work, "a.txt", "one\n");
    work.push_directly(BRANCH);
    prepared.new_oid
}

async fn push_new_commit_over(harness: &Harness, work: &Work, tip: &str) -> Reply {
    work.commit("b.txt", "two\n");
    let next = work.prepare(&format!("{tip}..{BRANCH}"), BRANCH);
    harness.send(&push_request(&next, BRANCH, &at(tip))).await
}

#[tokio::test]
async fn the_default_branch_is_refused_whatever_its_name() {
    let (harness, work) = with_repository().await;
    harness.stub_repository(REPO, BRANCH);
    let prepared = feature_commit(&work, "a.txt", "one\n");

    let reply = harness
        .send(&push_request(&prepared, BRANCH, &absent()))
        .await;

    assert_eq!(reply.code(), "ref_not_allowed", "{}", reply.json);
    assert_eq!(harness.remotes.tip(REPO, BRANCH), None);
}

#[tokio::test]
async fn main_and_tags_cannot_even_be_expressed() {
    let (harness, work) = with_repository().await;
    let prepared = feature_commit(&work, "a.txt", "one\n");

    let to_main = harness
        .send(&push_request(&prepared, "main", &absent()))
        .await;
    let to_tag = harness
        .send(&push_request(&prepared, "refs/tags/v1.0.0", &absent()))
        .await;

    assert_eq!(to_main.code(), "invalid_request");
    assert_eq!(to_tag.code(), "invalid_request");
    assert!(harness.remotes.tip(REPO, "main").is_some());
}

async fn push_with_rules(rules: &Value) -> (Reply, Harness) {
    let (harness, work) = with_repository().await;
    harness.stub_rules(BRANCH_IN_URL, rules);
    let prepared = feature_commit(&work, "a.txt", "one\n");
    let reply = harness
        .send(&push_request(&prepared, BRANCH, &absent()))
        .await;
    (reply, harness)
}

#[tokio::test]
async fn a_pull_request_rule_on_the_branch_refuses_the_push() {
    let (reply, harness) = push_with_rules(&json!([{ "type": "pull_request" }])).await;

    assert_eq!(reply.code(), "ref_not_allowed", "{}", reply.json);
    assert_eq!(harness.remotes.tip(REPO, BRANCH), None);
}

#[tokio::test]
async fn an_update_rule_refuses_the_push() {
    let (reply, _harness) = push_with_rules(&json!([{ "type": "update" }])).await;

    assert_eq!(reply.code(), "ref_not_allowed", "{}", reply.json);
}

#[tokio::test]
async fn a_creation_rule_refuses_a_new_branch() {
    let (reply, harness) = push_with_rules(&json!([{ "type": "creation" }])).await;

    assert_eq!(reply.code(), "ref_not_allowed", "{}", reply.json);
    assert_eq!(harness.remotes.tip(REPO, BRANCH), None);
}

#[tokio::test]
async fn a_non_fast_forward_rule_refuses_only_a_history_rewrite() {
    let (harness, work) = with_repository().await;
    let first = feature_commit(&work, "a.txt", "one\n");
    harness.send(&push_request(&first, BRANCH, &absent())).await;
    harness.stub_rules(BRANCH_IN_URL, &json!([{ "type": "non_fast_forward" }]));

    let forward = push_new_commit_over(&harness, &work, &first.new_oid).await;
    work.git(&["reset", "--quiet", "--hard", "main"]);
    work.commit("c.txt", "rewritten\n");
    let rewrite = work.prepare(&format!("main..{BRANCH}"), BRANCH);
    let tip = harness.remotes.tip(REPO, BRANCH).unwrap();
    let rewritten = harness
        .send(&push_request(&rewrite, BRANCH, &at(&tip)))
        .await;

    assert!(forward.is_ok(), "{}", forward.json);
    assert_eq!(rewritten.code(), "ref_not_allowed", "{}", rewritten.json);
    assert_eq!(harness.remotes.tip(REPO, BRANCH), Some(tip));
}

#[tokio::test]
async fn an_absent_lease_is_refused_when_the_branch_exists() {
    let (harness, work) = with_repository().await;
    let tip = branch_pushed_directly(&work);
    work.commit("b.txt", "two\n");
    let next = work.prepare(&format!("{tip}..{BRANCH}"), BRANCH);

    let reply = harness.send(&push_request(&next, BRANCH, &absent())).await;

    assert_eq!(reply.code(), "lease_mismatch", "{}", reply.json);
    assert_eq!(harness.remotes.tip(REPO, BRANCH), Some(tip));
}

#[tokio::test]
async fn a_lease_on_another_commit_is_refused() {
    let (harness, work) = with_repository().await;
    let tip = branch_pushed_directly(&work);
    work.commit("b.txt", "two\n");
    let next = work.prepare(&format!("{tip}..{BRANCH}"), BRANCH);
    let stale = "1".repeat(40);

    let reply = harness
        .send(&push_request(&next, BRANCH, &at(&stale)))
        .await;

    assert_eq!(reply.code(), "lease_mismatch", "{}", reply.json);
    assert_eq!(harness.remotes.tip(REPO, BRANCH), Some(tip));
}

#[tokio::test]
async fn a_lease_on_a_branch_that_does_not_exist_is_refused() {
    let (harness, work) = with_repository().await;
    let prepared = feature_commit(&work, "a.txt", "one\n");

    let reply = harness
        .send(&push_request(&prepared, BRANCH, &at(&"1".repeat(40))))
        .await;

    assert_eq!(reply.code(), "lease_mismatch", "{}", reply.json);
    assert_eq!(harness.remotes.tip(REPO, BRANCH), None);
}

#[tokio::test]
async fn a_branch_someone_else_pushed_last_is_refused() {
    let (harness, work) = with_repository().await;
    let tip = branch_pushed_directly(&work);
    stub_last_push(&harness, "kaito", &tip);

    let reply = push_new_commit_over(&harness, &work, &tip).await;

    assert_eq!(reply.code(), "ref_not_allowed", "{}", reply.json);
    assert_eq!(harness.remotes.tip(REPO, BRANCH), Some(tip));
}

#[tokio::test]
async fn a_branch_the_app_pushed_earlier_than_the_latest_push_is_refused() {
    let (harness, work) = with_repository().await;
    let tip = branch_pushed_directly(&work);
    stub_last_push(&harness, APP, &"2".repeat(40));

    let reply = push_new_commit_over(&harness, &work, &tip).await;

    assert_eq!(reply.code(), "ref_not_allowed", "{}", reply.json);
}

#[tokio::test]
async fn an_unavailable_activity_record_fails_closed() {
    let (harness, work) = with_repository().await;
    let tip = branch_pushed_directly(&work);
    harness.github.on(
        activity_route(),
        Answer::status(500, &json!({ "message": "down" })),
    );

    let unavailable = push_new_commit_over(&harness, &work, &tip).await;
    harness.github.on(
        activity_route(),
        Answer::status(404, &json!({ "message": "Not Found" })),
    );
    let missing = push_new_commit_over(&harness, &work, &tip).await;

    assert_eq!(
        unavailable.code(),
        "ref_not_allowed",
        "{}",
        unavailable.json
    );
    assert_eq!(missing.code(), "ref_not_allowed", "{}", missing.json);
    assert_eq!(harness.remotes.tip(REPO, BRANCH), Some(tip));
}

#[tokio::test]
async fn a_branch_that_moves_while_the_push_is_under_way_is_not_overwritten() {
    let (harness, work) = with_repository().await;
    let tip = branch_pushed_directly(&work);
    let racer = harness.remotes.clone_of(REPO);
    racer.git(&[
        "checkout",
        "--quiet",
        "-B",
        BRANCH,
        &format!("origin/{BRANCH}"),
    ]);
    racer.commit("racing.txt", "someone else\n");
    let racing_tip = racer.git(&["rev-parse", "HEAD"]);
    let activity = json!([{ "actor": { "login": APP }, "after": tip }]);
    let race = move || racer.push_directly(BRANCH);
    harness
        .github
        .on(activity_route(), Answer::ok(&activity).then(race));

    let reply = push_new_commit_over(&harness, &work, &tip).await;

    assert_eq!(reply.code(), "lease_mismatch", "{}", reply.json);
    assert_eq!(harness.remotes.tip(REPO, BRANCH), Some(racing_tip));
}

#[tokio::test]
async fn a_remote_that_declines_the_push_is_reported_as_rejected_by_github() {
    let (harness, work) = with_repository().await;
    harness
        .remotes
        .install_pre_receive(REPO, "#!/bin/sh\necho 'declined by policy' >&2\nexit 1\n");
    let prepared = feature_commit(&work, "a.txt", "one\n");

    let reply = harness
        .send(&push_request(&prepared, BRANCH, &absent()))
        .await;

    assert_eq!(reply.code(), "github_rejected", "{}", reply.json);
    assert_eq!(reply.github_status(), Some(422));
    assert_eq!(harness.remotes.tip(REPO, BRANCH), None);
}

#[tokio::test]
async fn an_unreachable_or_missing_repository_is_reported_as_such() {
    let (harness, work) = with_repository().await;
    let prepared = feature_commit(&work, "a.txt", "one\n");
    harness.github.on(
        Route::get(&format!("/repos/{REPO}")),
        Answer::status(503, &json!({})),
    );
    let unavailable = harness
        .send(&push_request(&prepared, BRANCH, &absent()))
        .await;
    harness.github.on(
        Route::get(&format!("/repos/{REPO}")),
        Answer::status(404, &json!({})),
    );
    let missing = harness
        .send(&push_request(&prepared, BRANCH, &absent()))
        .await;

    assert_eq!(
        unavailable.code(),
        "github_unavailable",
        "{}",
        unavailable.json
    );
    assert_eq!(missing.code(), "not_found", "{}", missing.json);
}

#[tokio::test]
async fn a_ledger_entry_does_not_hide_that_someone_else_pushed_the_same_commit_since() {
    let (harness, work) = with_repository().await;
    let first = feature_commit(&work, "a.txt", "one\n");
    harness.send(&push_request(&first, BRANCH, &absent())).await;
    stub_last_push(&harness, "kaito", &first.new_oid);

    let reply = push_new_commit_over(&harness, &work, &first.new_oid).await;

    assert_eq!(reply.code(), "ref_not_allowed", "{}", reply.json);
    assert_eq!(harness.remotes.tip(REPO, BRANCH), Some(first.new_oid));
}

#[tokio::test]
async fn a_ledger_entry_stands_when_github_shows_the_app_or_says_nothing() {
    let (harness, work) = with_repository().await;
    let first = feature_commit(&work, "a.txt", "one\n");
    harness.send(&push_request(&first, BRANCH, &absent())).await;
    stub_last_push(&harness, APP, &first.new_oid);

    let reply = push_new_commit_over(&harness, &work, &first.new_oid).await;

    assert!(reply.is_ok(), "{}", reply.json);
}

#[tokio::test]
async fn rules_beyond_the_first_page_are_seen() {
    let (harness, work) = with_repository().await;
    let filler = |index: usize| json!({ "type": "required_signatures", "ruleset_id": index });
    let path = format!("/repos/{REPO}/rules/branches/{BRANCH_IN_URL}");
    let first_page: Vec<Value> = (0..100).map(filler).collect();
    harness.github.on(
        Route::get(&path).with_param("page", "1"),
        Answer::ok(&json!(first_page)),
    );
    harness.github.on(
        Route::get(&path).with_param("page", "2"),
        Answer::ok(&json!([{ "type": "pull_request" }])),
    );
    let prepared = feature_commit(&work, "a.txt", "one\n");

    let reply = harness
        .send(&push_request(&prepared, BRANCH, &absent()))
        .await;

    assert_eq!(reply.code(), "ref_not_allowed", "{}", reply.json);
}

#[tokio::test]
async fn a_repository_that_github_redirects_is_not_followed() {
    let (harness, work) = with_repository().await;
    let prepared = feature_commit(&work, "a.txt", "one\n");
    let moved = Answer::moved_to("/repositories/1234");
    harness
        .github
        .on(Route::get(&format!("/repos/{REPO}")), moved);

    let reply = harness
        .send(&push_request(&prepared, BRANCH, &absent()))
        .await;

    assert_eq!(reply.code(), "github_rejected", "{}", reply.json);
    assert_eq!(reply.github_status(), Some(301));
    assert_eq!(harness.remotes.tip(REPO, BRANCH), None);
}

/// A callback that makes GitHub report `BRANCH` as the default branch from then on.
fn make_default(github: FakeGithub) -> impl Fn() + Send + Sync + 'static {
    move || switch_default(&github)
}

fn switch_default(github: &FakeGithub) {
    let route = Route::get(&format!("/repos/{REPO}"));
    github.on(route, Answer::ok(&json!({ "default_branch": BRANCH })));
}

#[tokio::test]
async fn a_branch_that_becomes_the_default_during_the_checks_is_not_pushed() {
    let (harness, work) = with_repository().await;
    let prepared = feature_commit(&work, "a.txt", "one\n");
    let first =
        Answer::ok(&json!({ "default_branch": "main" })).then(make_default(harness.github.clone()));
    harness
        .github
        .on(Route::get(&format!("/repos/{REPO}")), first);

    let reply = harness
        .send(&push_request(&prepared, BRANCH, &absent()))
        .await;

    assert_eq!(reply.code(), "ref_not_allowed", "{}", reply.json);
    assert_eq!(harness.remotes.tip(REPO, BRANCH), None);
}

/// A callback that makes GitHub's activity record say `kaito` pushed `tip` from then on.
fn someone_else_pushes(github: FakeGithub, tip: String) -> impl Fn() + Send + Sync + 'static {
    move || {
        let activity = json!([{ "actor": { "login": "kaito" }, "after": tip }]);
        github.on(activity_route(), Answer::ok(&activity));
    }
}

#[tokio::test]
async fn a_branch_someone_else_moved_and_restored_during_the_checks_is_not_pushed() {
    let (harness, work) = with_repository().await;
    let tip = branch_pushed_directly(&work);
    let activity = json!([{ "actor": { "login": APP }, "after": tip }]);
    let switch = someone_else_pushes(harness.github.clone(), tip.clone());
    harness
        .github
        .on(activity_route(), Answer::ok(&activity).then(switch));

    let reply = push_new_commit_over(&harness, &work, &tip).await;

    assert_eq!(reply.code(), "ref_not_allowed", "{}", reply.json);
    assert_eq!(harness.remotes.tip(REPO, BRANCH), Some(tip));
}

/// A callback that makes GitHub report a `pull_request` rule on `BRANCH` from then on.
fn add_pull_request_rule(github: FakeGithub) -> impl Fn() + Send + Sync + 'static {
    move || {
        let path = format!("/repos/{REPO}/rules/branches/{BRANCH_IN_URL}");
        github.on(
            Route::get(&path),
            Answer::ok(&json!([{ "type": "pull_request" }])),
        );
    }
}

#[tokio::test]
async fn a_rule_added_during_the_checks_is_applied_before_the_push() {
    let (harness, work) = with_repository().await;
    let prepared = feature_commit(&work, "a.txt", "one\n");
    let path = format!("/repos/{REPO}/rules/branches/{BRANCH_IN_URL}");
    let none = Answer::ok(&json!([])).then(add_pull_request_rule(harness.github.clone()));
    harness.github.on(Route::get(&path), none);

    let reply = harness
        .send(&push_request(&prepared, BRANCH, &absent()))
        .await;

    assert_eq!(reply.code(), "ref_not_allowed", "{}", reply.json);
    assert_eq!(harness.remotes.tip(REPO, BRANCH), None);
}
