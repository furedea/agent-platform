//! Shared fixtures for the read-only auto-merge evaluation tests.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

use crate::support::fake_github::{Answer, Route};
use crate::support::harness::{Harness, Options, REPO};

pub(crate) const BASE_SHA: &str = "1111111111111111111111111111111111111111";
pub(crate) const HEAD_SHA: &str = "2222222222222222222222222222222222222222";
pub(crate) const DEFAULT_POLICY: &str = r#"{"schema":"agent-platform/auto-merge-policy/v1","allow":["docs","test","refactor","renovate"]}"#;
pub(crate) const ALL_KINDS: &[&str] = &["docs", "test", "refactor", "renovate"];

pub(crate) fn pull_path() -> String {
    format!("/repos/{REPO}/pulls/7")
}

pub(crate) fn files_path() -> String {
    format!("{}/files", pull_path())
}

pub(crate) fn merge_path() -> String {
    format!("{}/merge", pull_path())
}

pub(crate) fn update_branch_path() -> String {
    format!("{}/update-branch", pull_path())
}

pub(crate) fn contents_path() -> String {
    format!("/repos/{REPO}/contents/.github/auto_merge.json")
}

pub(crate) fn check_runs_path() -> String {
    format!("/repos/{REPO}/commits/{HEAD_SHA}/check-runs")
}

pub(crate) fn status_path() -> String {
    format!("/repos/{REPO}/commits/{HEAD_SHA}/status")
}

pub(crate) fn rules_path() -> String {
    format!("/repos/{REPO}/rules/branches/main")
}

pub(crate) fn policy_answer(text: &str) -> Value {
    json!({
        "type": "file",
        "encoding": "base64",
        "content": STANDARD.encode(text),
        "size": text.len(),
    })
}

pub(crate) fn request() -> Value {
    json!({ "op": "pr.auto_merge", "params": { "repository": REPO, "number": 7 } })
}

pub(crate) async fn auto_merge_harness() -> Harness {
    Harness::start_with(&Options {
        auto_merge_allow: Some(ALL_KINDS),
        ..Options::default()
    })
    .await
}

pub(crate) fn file_entry(
    (path, status, previous, additions, deletions): &(&str, &str, &str, u64, u64),
) -> Value {
    let mut file = json!({
        "filename": path,
        "status": status,
        "additions": additions,
        "deletions": deletions,
    });
    if !previous.is_empty() {
        file["previous_filename"] = json!(previous);
    }
    file
}

pub(crate) fn files_list(entries: &[(&str, &str, &str, u64, u64)]) -> Value {
    Value::Array(entries.iter().map(file_entry).collect())
}

pub(crate) fn stub_policy(harness: &Harness, policy: &str) {
    harness.github.on(
        Route::get(&contents_path()).with_param("ref", BASE_SHA),
        Answer::ok(&policy_answer(policy)),
    );
}

#[expect(
    clippy::too_many_arguments,
    reason = "the test helper names each pull request metadata field once"
)]
pub(crate) fn stub_pull_metadata(
    harness: &Harness,
    title: &str,
    body: &str,
    changed_files: u64,
    mergeable_state: &str,
) {
    let pull = json!({
        "number": 7,
        "html_url": "https://github.com/furedea/platform/pull/7",
        "state": "open",
        "draft": false,
        "title": title,
        "body": body,
        "user": { "login": "kaito", "type": "User" },
        "base": { "ref": "main", "sha": BASE_SHA },
        "head": { "sha": HEAD_SHA },
        "mergeable": true,
        "mergeable_state": mergeable_state,
        "additions": 1,
        "deletions": 0,
        "changed_files": changed_files,
    });
    harness
        .github
        .on(Route::get(&pull_path()), Answer::ok(&pull));
}

pub(crate) fn stub_checks_success(harness: &Harness) {
    harness.github.on(
        Route::get(&check_runs_path()),
        Answer::ok(&json!({
            "total_count": 1,
            "check_runs": [
                { "name": "ci", "status": "completed", "conclusion": "success" }
            ],
        })),
    );
}

pub(crate) fn stub_statuses_empty(harness: &Harness) {
    harness.github.on(
        Route::get(&status_path()),
        Answer::ok(&json!({ "state": "success", "statuses": [] })),
    );
}

pub(crate) fn stub_rules(harness: &Harness) {
    harness.github.on(
        Route::get(&rules_path()),
        Answer::ok(&json!([{
            "type": "required_status_checks",
            "parameters": {
                "required_status_checks": [{ "context": "ci" }]
            }
        }])),
    );
}

pub(crate) fn stub_threads(harness: &Harness, nodes: &Value) {
    let response = json!({
        "data": {
            "repository": {
                "pullRequest": {
                    "reviewThreads": {
                        "pageInfo": { "hasNextPage": false, "endCursor": null },
                        "nodes": nodes,
                    }
                }
            }
        }
    });
    harness.github.on_graphql("reviewThreads", &response);
}

#[expect(
    clippy::too_many_arguments,
    reason = "the test helper configures one complete auto-merge scenario"
)]
pub(crate) fn stub_scenario(
    harness: &Harness,
    title: &str,
    body: &str,
    files: &Value,
    diff: &str,
    mergeable_state: &str,
) {
    let changed_files = files.as_array().map_or(0, Vec::len) as u64;
    stub_pull_metadata(harness, title, body, changed_files, mergeable_state);
    stub_policy(harness, DEFAULT_POLICY);
    harness
        .github
        .on(Route::get(&files_path()), Answer::ok(files));
    harness.github.on(
        Route::get(&pull_path()).accepting("diff"),
        Answer::text(diff),
    );
    stub_checks_success(harness);
    stub_statuses_empty(harness);
    stub_rules(harness);
    stub_threads(harness, &json!([]));
}

pub(crate) fn stub_merge_success(harness: &Harness, merge_sha: &str) {
    harness.github.on(
        Route::put(&merge_path()),
        Answer::ok(&json!({
            "sha": merge_sha,
            "merged": true,
            "message": "Pull Request successfully merged",
        })),
    );
}

pub(crate) fn stub_update_branch_success(harness: &Harness) {
    harness.github.on(
        Route::put(&update_branch_path()),
        Answer::status(202, &json!({ "message": "Updating pull request branch." })),
    );
}

pub(crate) fn assert_no_merge_call(harness: &Harness) {
    assert!(
        harness
            .github
            .calls()
            .iter()
            .all(|call| !(call.method == "PUT" && call.path.ends_with("/merge"))),
        "a merge call was made when none was expected"
    );
}

pub(crate) fn assert_no_update_branch_call(harness: &Harness) {
    assert!(
        harness
            .github
            .calls()
            .iter()
            .all(|call| !(call.method == "PUT" && call.path.ends_with("/update-branch"))),
        "an update-branch call was made when none was expected"
    );
}

pub(crate) fn reason_matches(reasons: &[Value], category: &str, needle: &str) -> bool {
    reasons
        .iter()
        .any(|reason| reason_matches_one(reason, category, needle))
}

pub(crate) fn reason_matches_one(reason: &Value, category: &str, needle: &str) -> bool {
    if reason["category"] != category {
        return false;
    }
    reason["detail"]
        .as_str()
        .is_some_and(|detail| detail.contains(needle))
}

pub(crate) fn evaluation_audit(harness: &Harness) -> Value {
    harness
        .audit()
        .into_iter()
        .find(|record| record["op"] == "pr.auto_merge.evaluation")
        .unwrap_or_else(|| panic!("no auto-merge evaluation audit record"))
}

pub(crate) fn reply_outcome(reply: &crate::support::harness::Reply) -> &str {
    reply.result()["outcome"].as_str().unwrap_or("")
}
