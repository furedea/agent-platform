//! `gh-gw pr auto-merge`: head-pinned squash merge, blocked, and pending summaries.

use serde_json::{Value, json};

use crate::support::fake_github::{Answer, Route};
use crate::support::harness::{Harness, REPO};

const BASE_SHA: &str = "1111111111111111111111111111111111111111";
const HEAD_SHA: &str = "2222222222222222222222222222222222222222";
const MERGE_SHA: &str = "5555555555555555555555555555555555555555";
fn pull_path() -> String {
    format!("/repos/{REPO}/pulls/7")
}

fn pull_metadata(title: &str) -> Value {
    json!({
        "number": 7,
        "html_url": "https://github.com/furedea/platform/pull/7",
        "state": "open",
        "draft": false, "labels": [],
        "title": title,
        "body": "",
        "user": { "login": "kaito", "type": "User" },
        "base": { "ref": "main", "sha": BASE_SHA },
        "head": { "sha": HEAD_SHA },
        "mergeable": true,
        "mergeable_state": "clean",
        "additions": 1,
        "deletions": 0,
        "changed_files": 1,
    })
}

fn stub_files_and_diff(harness: &Harness) {
    harness.github.on(
        Route::get(&format!("{}/files", pull_path())),
        Answer::ok(&json!([{
            "filename": "docs/guide.md",
            "status": "modified",
            "additions": 1,
            "deletions": 0,
        }])),
    );
    harness.github.on(
        Route::get(&pull_path()).accepting("diff"),
        Answer::text(
            "diff --git a/docs/guide.md b/docs/guide.md\n--- a/docs/guide.md\n+++ b/docs/guide.md\n@@ -1 +1 @@\n+hello\n",
        ),
    );
}

fn stub_checks_and_rules(harness: &Harness, check_status: &str, conclusion: Option<&str>) {
    harness.github.on(
        Route::get(&format!("/repos/{REPO}/commits/{HEAD_SHA}/check-runs")),
        Answer::ok(&json!({
            "total_count": 1,
            "check_runs": [{
                "name": "ci",
                "status": check_status,
                "conclusion": conclusion,
            }],
        })),
    );
    harness.github.on(
        Route::get(&format!("/repos/{REPO}/commits/{HEAD_SHA}/status")),
        Answer::ok(&json!({ "state": "success", "statuses": [] })),
    );
    harness.github.on(
        Route::get(&format!("/repos/{REPO}/rules/branches/main")),
        Answer::ok(&json!([{
            "type": "required_status_checks",
            "parameters": {
                "required_status_checks": [{ "context": "ci" }]
            }
        }])),
    );
    harness.github.on_graphql(
        "reviewThreads",
        &json!({
            "data": {
                "repository": {
                    "pullRequest": {
                        "reviewThreads": {
                            "pageInfo": { "hasNextPage": false, "endCursor": null },
                            "nodes": [],
                        }
                    }
                }
            }
        }),
    );
}

async fn scenario(title: &str, check_status: &str, conclusion: Option<&str>) -> Harness {
    let harness = Harness::start_auto_merge().await;
    harness
        .github
        .on(Route::get(&pull_path()), Answer::ok(&pull_metadata(title)));
    stub_files_and_diff(&harness);
    stub_checks_and_rules(&harness, check_status, conclusion);
    harness
}

fn merge_route() -> Route {
    Route::put(&format!("{}/merge", pull_path()))
}

#[tokio::test]
async fn an_eligible_pull_request_is_merged_and_its_merge_commit_reported() {
    let harness = scenario("docs: fix typo", "completed", Some("success")).await;
    harness.github.on(
        merge_route(),
        Answer::ok(&json!({ "sha": MERGE_SHA, "merged": true })),
    );

    let run = harness
        .gh_gw(
            harness.dir.path(),
            &["pr", "auto-merge", "--repo", REPO, "--number", "7"],
        )
        .await;

    assert!(run.is_success(), "{run:?}");
    assert!(run.stdout.contains("merged"), "{run:?}");
    assert!(run.stdout.contains("as docs"), "{run:?}");
    assert!(run.stdout.contains(MERGE_SHA), "{run:?}");
    assert!(run.stdout.contains(HEAD_SHA), "{run:?}");
    assert!(run.stderr.is_empty(), "{run:?}");
    let calls = harness.github.calls_to(&merge_route());
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].body,
        json!({ "sha": HEAD_SHA, "merge_method": "squash" })
    );
    let audits = harness.audit();
    assert!(audits.iter().any(is_merged_audit), "{audits:?}");
}

fn is_merged_audit(record: &Value) -> bool {
    record["op"] == "pr.auto_merge.evaluation" && record["verdict"] == "merged"
}

#[tokio::test]
async fn with_json_the_auto_merge_outcome_is_printed_as_the_protocol_response() {
    let harness = scenario("docs: fix typo", "completed", Some("success")).await;
    harness.github.on(
        merge_route(),
        Answer::ok(&json!({ "sha": MERGE_SHA, "merged": true })),
    );

    let run = harness
        .gh_gw(
            harness.dir.path(),
            &[
                "--json",
                "pr",
                "auto-merge",
                "--repo",
                REPO,
                "--number",
                "7",
            ],
        )
        .await;

    assert!(run.is_success(), "{run:?}");
    let printed: Value = serde_json::from_str(&run.stdout).unwrap();
    assert_eq!(printed["op"], "pr.auto_merge");
    assert_eq!(printed["result"]["outcome"], "merged");
    assert_eq!(printed["result"]["head_sha"], HEAD_SHA);
    assert_eq!(printed["result"]["merge_sha"], MERGE_SHA);
    assert_eq!(printed["result"]["kind"], "docs");
    let audit = harness
        .audit()
        .into_iter()
        .find(|record| record["op"] == "pr.auto_merge.evaluation")
        .unwrap();
    assert_eq!(audit["kind"], "docs");
}

#[tokio::test]
async fn a_blocked_pull_request_is_summarised_with_its_reasons_and_not_merged() {
    let harness = scenario("fix: not allowed", "completed", Some("success")).await;

    let run = harness
        .gh_gw(
            harness.dir.path(),
            &["pr", "auto-merge", "--repo", REPO, "--number", "7"],
        )
        .await;

    assert!(run.is_success(), "{run:?}");
    assert!(run.stdout.contains("blocked"), "{run:?}");
    assert!(run.stdout.contains("eligibility"), "{run:?}");
    assert!(run.stderr.is_empty(), "{run:?}");
    assert!(harness.github.calls_to(&merge_route()).is_empty());
}

#[tokio::test]
async fn a_pending_checks_running_pull_request_is_summarised_and_not_merged() {
    let harness = scenario("docs: fix typo", "in_progress", None).await;

    let run = harness
        .gh_gw(
            harness.dir.path(),
            &["pr", "auto-merge", "--repo", REPO, "--number", "7"],
        )
        .await;

    assert!(run.is_success(), "{run:?}");
    assert!(run.stdout.contains("pending"), "{run:?}");
    assert!(run.stdout.contains("checks_running"), "{run:?}");
    assert!(run.stdout.contains("retry after 30s"), "{run:?}");
    assert!(harness.github.calls_to(&merge_route()).is_empty());
}

#[tokio::test]
async fn a_docs_only_policy_blocks_a_refactor_pr() {
    let harness = Harness::start_inner(false, Some(&["docs"])).await;
    harness.github.on(
        Route::get(&pull_path()),
        Answer::ok(&pull_metadata("refactor: tidy helper")),
    );
    stub_files_and_diff(&harness);
    stub_checks_and_rules(&harness, "completed", Some("success"));

    let run = harness
        .gh_gw(
            harness.dir.path(),
            &["pr", "auto-merge", "--repo", REPO, "--number", "7"],
        )
        .await;

    assert!(run.is_success(), "{run:?}");
    assert!(run.stdout.contains("blocked"), "{run:?}");
    assert!(run.stdout.contains("eligibility"), "{run:?}");
    assert!(harness.github.calls_to(&merge_route()).is_empty());
}

#[tokio::test]
async fn dry_run_reports_eligibility_without_merging() {
    let harness = scenario("docs: typo", "completed", Some("success")).await;
    let run = harness
        .gh_gw(
            harness.dir.path(),
            &[
                "pr",
                "auto-merge",
                "--repo",
                REPO,
                "--number",
                "7",
                "--dry-run",
                "--json",
            ],
        )
        .await;
    assert!(run.is_success(), "{run:?}");
    let printed: Value = serde_json::from_str(&run.stdout).unwrap();
    assert_eq!(printed["result"]["outcome"], "eligible");
    assert_eq!(printed["result"]["head_sha"], HEAD_SHA);
    assert!(
        harness
            .github
            .calls()
            .iter()
            .all(|call| call.method != "PUT")
    );
}
