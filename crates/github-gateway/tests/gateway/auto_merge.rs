//! Read-only Gateway evaluation for `pr.auto_merge` (Phase 2-2 PR 2).

#[path = "auto_merge_support.rs"]
pub(super) mod support;

use serde_json::json;
use support::*;

use crate::support::fake_github::{Answer, Route};
use crate::support::harness::{Harness, Options, REPO};

#[tokio::test]
async fn policy_is_read_strictly_from_the_base_commit_and_missing_policy_blocks() {
    let harness = auto_merge_harness().await;
    let files = files_list(&[("docs/guide.md", "modified", "", 1, 0)]);
    let diff = "diff --git a/docs/guide.md b/docs/guide.md\n--- a/docs/guide.md\n+++ b/docs/guide.md\n@@ -1 +1 @@\n+hello\n";
    stub_scenario(&harness, "docs: update", "", &files, diff, "clean");
    harness.github.on(
        Route::get(&contents_path()).with_param("ref", BASE_SHA),
        Answer::status(404, &json!({ "message": "Not Found" })),
    );

    let reply = harness.send(&request()).await;

    assert_eq!(reply_outcome(&reply), "blocked", "{}", reply.json);
    assert_eq!(reply.result()["reasons"][0]["category"], "eligibility");
    assert!(
        reply.result()["reasons"][0]["detail"]
            .as_str()
            .unwrap_or("")
            .contains("missing"),
        "{}",
        reply.json
    );
    let contents_calls = harness
        .github
        .calls_to(&Route::get(&contents_path()).with_param("ref", BASE_SHA));
    assert_eq!(contents_calls.len(), 1);
    assert!(
        contents_calls[0].query.contains(&format!("ref={BASE_SHA}")),
        "{}",
        contents_calls[0].query
    );
    assert!(!contents_calls[0].query.contains(HEAD_SHA));
    assert_no_merge_call(&harness);
    let audit = evaluation_audit(&harness);
    assert_eq!(audit["repository"], REPO);
    assert_eq!(audit["number"], 7);
    assert_eq!(audit["head_sha"], HEAD_SHA);
    assert_eq!(audit["verdict"], "blocked");
    assert!(!audit["reasons"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn malformed_policy_at_the_base_commit_blocks() {
    let harness = auto_merge_harness().await;
    let files = files_list(&[("docs/guide.md", "modified", "", 1, 0)]);
    let diff = "diff --git a/docs/guide.md b/docs/guide.md\n--- a/docs/guide.md\n+++ b/docs/guide.md\n@@ -1 +1 @@\n+hello\n";
    stub_scenario(&harness, "docs: update", "", &files, diff, "clean");
    stub_policy(
        &harness,
        "{\"schema\":\"agent-platform/auto-merge-policy/v1\",\"level\":\"L1\",\"limits\":{\"changed_lines\":9999}}",
    );

    let reply = harness.send(&request()).await;

    assert_eq!(reply_outcome(&reply), "blocked", "{}", reply.json);
    assert!(
        reply.result()["reasons"][0]["detail"]
            .as_str()
            .unwrap_or("")
            .contains("invalid"),
        "{}",
        reply.json
    );
    assert_no_merge_call(&harness);
}

#[tokio::test]
async fn a_workflow_change_is_blocked_by_the_permission_floor() {
    let harness = auto_merge_harness().await;
    let files = files_list(&[(".github/workflows/ci.yml", "modified", "", 1, 0)]);
    let diff = "diff --git a/.github/workflows/ci.yml b/.github/workflows/ci.yml\n--- a/.github/workflows/ci.yml\n+++ b/.github/workflows/ci.yml\n@@ -1 +1 @@\n+run: echo\n";
    stub_scenario(&harness, "docs: update", "", &files, diff, "clean");

    let reply = harness.send(&request()).await;

    assert_eq!(reply_outcome(&reply), "blocked", "{}", reply.json);
    let reasons = reply.result()["reasons"].as_array().unwrap();
    assert!(
        reason_matches(reasons, "permission", ".github/workflows/ci.yml"),
        "{}",
        reply.json
    );
    assert_no_merge_call(&harness);
    assert_eq!(evaluation_audit(&harness)["verdict"], "blocked");
}

#[tokio::test]
async fn an_added_suppression_directive_is_blocked_by_test_integrity() {
    let harness = auto_merge_harness().await;
    let files = files_list(&[("src/check.py", "modified", "", 1, 0)]);
    let diff = "diff --git a/src/check.py b/src/check.py\n--- a/src/check.py\n+++ b/src/check.py\n@@ -1 +1 @@\n+x = 1  # noqa\n";
    stub_scenario(&harness, "refactor: tidy check", "", &files, diff, "clean");

    let reply = harness.send(&request()).await;

    assert_eq!(reply_outcome(&reply), "blocked", "{}", reply.json);
    let reasons = reply.result()["reasons"].as_array().unwrap();
    assert!(
        reason_matches(reasons, "test_integrity", "src/check.py"),
        "{}",
        reply.json
    );
    assert_no_merge_call(&harness);
}

#[tokio::test]
async fn a_breaking_change_footer_blocks_an_otherwise_allowed_change() {
    let harness = auto_merge_harness().await;
    let files = files_list(&[("docs/guide.md", "modified", "", 1, 0)]);
    let diff = "diff --git a/docs/guide.md b/docs/guide.md\n--- a/docs/guide.md\n+++ b/docs/guide.md\n@@ -1 +1 @@\n+hello\n";
    stub_scenario(
        &harness,
        "docs: update",
        "BREAKING-CHANGE: rewrite the guide",
        &files,
        diff,
        "clean",
    );

    let reply = harness.send(&request()).await;

    assert_eq!(reply_outcome(&reply), "blocked", "{}", reply.json);
    let reasons = reply.result()["reasons"].as_array().unwrap();
    assert!(
        reasons
            .iter()
            .any(|reason| reason["category"] == "eligibility"),
        "{}",
        reply.json
    );
    assert_no_merge_call(&harness);
}

#[tokio::test]
async fn running_required_checks_return_pending() {
    let harness = auto_merge_harness().await;
    let files = files_list(&[("docs/guide.md", "modified", "", 1, 0)]);
    let diff = "diff --git a/docs/guide.md b/docs/guide.md\n--- a/docs/guide.md\n+++ b/docs/guide.md\n@@ -1 +1 @@\n+hello\n";
    stub_scenario(&harness, "docs: update", "", &files, diff, "clean");
    harness.github.on(
        Route::get(&check_runs_path()),
        Answer::ok(&json!({
            "total_count": 1,
            "check_runs": [
                { "name": "ci", "status": "in_progress", "conclusion": null }
            ],
        })),
    );

    let reply = harness.send(&request()).await;

    assert_eq!(reply_outcome(&reply), "pending", "{}", reply.json);
    assert_eq!(reply.result()["state"], "checks_running");
    assert_eq!(reply.result()["head_sha"], HEAD_SHA);
    assert_no_merge_call(&harness);
    assert_eq!(evaluation_audit(&harness)["verdict"], "pending");
}

#[tokio::test]
async fn a_branch_behind_base_is_updated_with_the_expected_head_sha_and_returns_pending() {
    let harness = auto_merge_harness().await;
    let files = files_list(&[("docs/guide.md", "modified", "", 1, 0)]);
    let diff = "diff --git a/docs/guide.md b/docs/guide.md\n--- a/docs/guide.md\n+++ b/docs/guide.md\n@@ -1 +1 @@\n+hello\n";
    stub_scenario(&harness, "docs: update", "", &files, diff, "behind");
    stub_update_branch_success(&harness);

    let reply = harness.send(&request()).await;

    assert_eq!(reply_outcome(&reply), "pending", "{}", reply.json);
    assert_eq!(reply.result()["state"], "branch_updated");
    assert_eq!(reply.result()["head_sha"], HEAD_SHA);
    assert_no_merge_call(&harness);
    let calls = harness.github.calls_to(&Route::put(&update_branch_path()));
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].body, json!({ "expected_head_sha": HEAD_SHA }));
    let audit = evaluation_audit(&harness);
    assert_eq!(audit["verdict"], "pending");
    assert_eq!(audit["state"], "branch_updated");
}

#[tokio::test]
async fn an_unresolved_review_thread_returns_pending() {
    let harness = auto_merge_harness().await;
    let files = files_list(&[("docs/guide.md", "modified", "", 1, 0)]);
    let diff = "diff --git a/docs/guide.md b/docs/guide.md\n--- a/docs/guide.md\n+++ b/docs/guide.md\n@@ -1 +1 @@\n+hello\n";
    stub_scenario(&harness, "docs: update", "", &files, diff, "clean");
    stub_threads(
        &harness,
        &json!([{ "isResolved": false }, { "isResolved": true }]),
    );

    let reply = harness.send(&request()).await;

    assert_eq!(reply_outcome(&reply), "pending", "{}", reply.json);
    assert_eq!(reply.result()["state"], "review_threads_unresolved");
    assert_no_merge_call(&harness);
}

const MERGE_SHA: &str = "5555555555555555555555555555555555555555";

#[tokio::test]
async fn an_eligible_pull_request_is_squash_merged_with_the_head_pinned() {
    let harness = auto_merge_harness().await;
    let files = files_list(&[("docs/guide.md", "modified", "", 1, 0)]);
    let diff = "diff --git a/docs/guide.md b/docs/guide.md\n--- a/docs/guide.md\n+++ b/docs/guide.md\n@@ -1 +1 @@\n+hello\n";
    stub_scenario(&harness, "docs: fix typo", "", &files, diff, "clean");
    stub_merge_success(&harness, MERGE_SHA);

    let reply = harness.send(&request()).await;

    assert_eq!(reply_outcome(&reply), "merged", "{}", reply.json);
    assert_eq!(reply.result()["number"], 7);
    assert_eq!(
        reply.result()["url"],
        "https://github.com/furedea/platform/pull/7"
    );
    assert_eq!(reply.result()["head_sha"], HEAD_SHA);
    assert_eq!(reply.result()["merge_sha"], MERGE_SHA);
    assert_eq!(reply.result()["level"], "L1");
    let calls = harness.github.calls_to(&Route::put(&merge_path()));
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].body,
        json!({ "sha": HEAD_SHA, "merge_method": "squash" })
    );
    let audit = evaluation_audit(&harness);
    assert_eq!(audit["repository"], REPO);
    assert_eq!(audit["number"], 7);
    assert_eq!(audit["head_sha"], HEAD_SHA);
    assert_eq!(audit["verdict"], "merged");
    assert_eq!(audit["level"], "L1");
}

#[tokio::test]
async fn an_eligible_l0_policy_is_capped_by_the_gateway_level() {
    let harness = auto_merge_harness().await;
    let files = files_list(&[("docs/guide.md", "modified", "", 1, 0)]);
    let diff = "diff --git a/docs/guide.md b/docs/guide.md\n--- a/docs/guide.md\n+++ b/docs/guide.md\n@@ -1 +1 @@\n+hello\n";
    stub_scenario(&harness, "docs: fix typo", "", &files, diff, "clean");
    stub_policy(
        &harness,
        r#"{"schema":"agent-platform/auto-merge-policy/v1","level":"L0"}"#,
    );
    stub_merge_success(&harness, MERGE_SHA);

    let reply = harness.send(&request()).await;

    assert_eq!(reply_outcome(&reply), "merged", "{}", reply.json);
    assert_eq!(reply.result()["level"], "L0");
    assert_eq!(evaluation_audit(&harness)["level"], "L0");
    assert_eq!(evaluation_audit(&harness)["verdict"], "merged");
}

#[tokio::test]
async fn a_github_api_error_fails_closed_without_merging() {
    let harness = auto_merge_harness().await;
    let files = files_list(&[("docs/guide.md", "modified", "", 1, 0)]);
    let diff = "diff --git a/docs/guide.md b/docs/guide.md\n--- a/docs/guide.md\n+++ b/docs/guide.md\n@@ -1 +1 @@\n+hello\n";
    stub_scenario(&harness, "docs: update", "", &files, diff, "clean");
    harness.github.on(
        Route::get(&check_runs_path()),
        Answer::status(502, &json!({ "message": "Bad Gateway" })),
    );

    let reply = harness.send(&request()).await;

    assert_eq!(reply.code(), "github_unavailable", "{}", reply.json);
    assert_no_merge_call(&harness);
}

#[tokio::test]
async fn an_oversized_diff_fails_closed_without_merging() {
    let harness = Harness::start_with(&Options {
        max_payload_bytes: 1024,
        auto_merge_max_level: Some("L1"),
        ..Options::default()
    })
    .await;
    let files = files_list(&[("docs/guide.md", "modified", "", 1, 0)]);
    let huge = format!(
        "diff --git a/docs/guide.md b/docs/guide.md\n--- a/docs/guide.md\n+++ b/docs/guide.md\n@@ -1 +1 @@\n+{}\n",
        "x".repeat(2048)
    );
    stub_scenario(&harness, "docs: update", "", &files, &huge, "clean");

    let reply = harness.send(&request()).await;

    assert_eq!(reply.code(), "payload_too_large", "{}", reply.json);
    assert_no_merge_call(&harness);
}

#[tokio::test]
async fn an_incomplete_diff_fails_closed_without_merging() {
    let harness = auto_merge_harness().await;
    let files = files_list(&[("docs/guide.md", "modified", "", 1, 0)]);
    let truncated = "--- a/docs/guide.md\n+++ b/docs/guide.md\n@@ -1 +1 @@\n+hello\n";
    stub_scenario(&harness, "docs: update", "", &files, truncated, "clean");

    let reply = harness.send(&request()).await;

    assert_eq!(reply.code(), "github_unavailable", "{}", reply.json);
    assert_no_merge_call(&harness);
}

#[tokio::test]
async fn running_required_checks_with_blocked_mergeable_state_return_pending() {
    let harness = auto_merge_harness().await;
    let files = files_list(&[("docs/guide.md", "modified", "", 1, 0)]);
    let diff = "diff --git a/docs/guide.md b/docs/guide.md\n--- a/docs/guide.md\n+++ b/docs/guide.md\n@@ -1 +1 @@\n+hello\n";
    stub_scenario(&harness, "docs: update", "", &files, diff, "blocked");
    harness.github.on(
        Route::get(&check_runs_path()),
        Answer::ok(&json!({
            "total_count": 1,
            "check_runs": [
                { "name": "ci", "status": "in_progress", "conclusion": null }
            ],
        })),
    );

    let reply = harness.send(&request()).await;

    assert_eq!(reply_outcome(&reply), "pending", "{}", reply.json);
    assert_eq!(reply.result()["state"], "checks_running");
    assert_eq!(reply.result()["head_sha"], HEAD_SHA);
    assert_no_merge_call(&harness);
    assert_eq!(evaluation_audit(&harness)["verdict"], "pending");
}

fn stub_pull_movement(harness: &Harness, diff: &str, (base_sha, head_sha): (&str, &str)) {
    let github = harness.github.clone();
    let updated_pull = json!({
        "number": 7,
        "state": "open",
        "draft": false,
        "title": "docs: fix typo",
        "body": "",
        "user": { "login": "kaito", "type": "User" },
        "base": { "ref": "main", "sha": base_sha },
        "head": { "sha": head_sha },
        "mergeable": true,
        "mergeable_state": "clean",
        "additions": 1,
        "deletions": 0,
        "changed_files": 1,
    });
    let answer = Answer::text(diff).then(move || {
        github.on(Route::get(&pull_path()), Answer::ok(&updated_pull));
    });
    harness
        .github
        .on(Route::get(&pull_path()).accepting("diff"), answer);
}

#[tokio::test]
async fn a_head_change_during_fetch_returns_pending_without_evaluating_stale_diff() {
    let harness = auto_merge_harness().await;
    let files = files_list(&[("docs/guide.md", "modified", "", 1, 0)]);
    let diff = "diff --git a/docs/guide.md b/docs/guide.md\n--- a/docs/guide.md\n+++ b/docs/guide.md\n@@ -1 +1 @@\n+hello\n";
    stub_scenario(&harness, "docs: fix typo", "", &files, diff, "clean");
    let updated_head = "3333333333333333333333333333333333333333";
    stub_pull_movement(&harness, diff, (BASE_SHA, updated_head));

    let reply = harness.send(&request()).await;

    assert_eq!(reply_outcome(&reply), "pending", "{}", reply.json);
    assert_eq!(reply.result()["state"], "branch_updated");
    assert_eq!(reply.result()["head_sha"], updated_head);
    assert_no_merge_call(&harness);
    let audit = evaluation_audit(&harness);
    assert_eq!(audit["verdict"], "pending");
    assert_eq!(audit["head_sha"], updated_head);
}

#[tokio::test]
async fn a_base_change_during_fetch_returns_pending_without_evaluating_stale_policy() {
    let harness = auto_merge_harness().await;
    let files = files_list(&[("docs/guide.md", "modified", "", 1, 0)]);
    let diff = "diff --git a/docs/guide.md b/docs/guide.md\n--- a/docs/guide.md\n+++ b/docs/guide.md\n@@ -1 +1 @@\n+hello\n";
    stub_scenario(&harness, "docs: fix typo", "", &files, diff, "clean");
    let updated_base = "4444444444444444444444444444444444444444";
    stub_pull_movement(&harness, diff, (updated_base, HEAD_SHA));

    let reply = harness.send(&request()).await;

    assert_eq!(reply_outcome(&reply), "pending", "{}", reply.json);
    assert_eq!(reply.result()["state"], "branch_updated");
    assert_no_merge_call(&harness);
    assert_eq!(evaluation_audit(&harness)["verdict"], "pending");
}

#[tokio::test]
async fn paginated_commit_statuses_find_required_context_on_second_page() {
    let harness = auto_merge_harness().await;
    let files = files_list(&[("docs/guide.md", "modified", "", 1, 0)]);
    let diff = "diff --git a/docs/guide.md b/docs/guide.md\n--- a/docs/guide.md\n+++ b/docs/guide.md\n@@ -1 +1 @@\n+hello\n";
    stub_scenario(&harness, "docs: fix typo", "", &files, diff, "clean");
    harness.github.on(
        Route::get(&check_runs_path()),
        Answer::ok(&json!({ "total_count": 0, "check_runs": [] })),
    );
    let page1: Vec<_> = (0..100)
        .map(|i| json!({ "context": format!("other-{i}"), "state": "success" }))
        .collect();
    harness.github.on(
        Route::get(&status_path()).with_param("page", "1"),
        Answer::ok(&json!({ "state": "success", "total_count": 101, "statuses": page1 })),
    );
    harness.github.on(
        Route::get(&status_path()).with_param("page", "2"),
        Answer::ok(&json!({
            "state": "success",
            "total_count": 101,
            "statuses": [{ "context": "ci", "state": "success" }],
        })),
    );
    stub_merge_success(&harness, MERGE_SHA);

    let reply = harness.send(&request()).await;

    assert_eq!(reply_outcome(&reply), "merged", "{}", reply.json);
    assert_eq!(reply.result()["head_sha"], HEAD_SHA);
    assert_eq!(reply.result()["merge_sha"], MERGE_SHA);
}
