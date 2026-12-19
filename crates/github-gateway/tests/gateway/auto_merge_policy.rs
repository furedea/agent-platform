//! Gateway integration for trusted local policy.

use crate::auto_merge::support::*;
use crate::support::harness::{Harness, Options};

fn refactor_scenario(harness: &Harness) {
    let files = files_list(&[("src/lib.rs", "modified", "", 1, 0)]);
    let diff = "diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1 +1 @@\n+fn tidy() {}\n";
    stub_scenario(harness, "refactor: tidy helper", "", &files, diff, "clean");
}

#[tokio::test]
async fn a_docs_only_gateway_blocks_refactors() {
    let harness = Harness::start_with(&Options {
        auto_merge_allow: Some(&["docs"]),
        ..Options::default()
    })
    .await;
    refactor_scenario(&harness);
    let reply = harness.send(&request()).await;

    assert_eq!(reply_outcome(&reply), "blocked", "{}", reply.json);
    assert_eq!(evaluation_audit(&harness)["verdict"], "blocked");
    assert_no_merge_call(&harness);
    assert_no_update_branch_call(&harness);
    let reasons = reply.result()["reasons"].as_array().unwrap();
    assert!(
        reasons.iter().any(|reason| reason["detail"]
            .as_str()
            .unwrap_or("")
            .contains("not allowed")),
        "{}",
        reply.json
    );
}

#[tokio::test]
async fn a_namesake_run_or_status_cannot_replace_a_pinned_integration() {
    use crate::support::fake_github::{Answer, Route};
    use serde_json::json;
    let harness = auto_merge_harness().await;
    refactor_scenario(&harness);
    stub_merge_success(&harness, HEAD_SHA);
    harness.github.on(Route::get(&rules_path()), Answer::ok(&json!([{
        "type":"required_status_checks","parameters":{"required_status_checks":[{"context":"ci","integration_id":7}]}
    }])));
    harness.github.on(
        Route::get(&status_path()),
        Answer::ok(&json!({"statuses":[{"context":"ci","state":"success"}]})),
    );
    assert_eq!(run_outcome(&harness, 8, HEAD_SHA).await, "blocked");
    assert_eq!(run_outcome(&harness, 7, BASE_SHA).await, "blocked");
    assert_eq!(run_outcome(&harness, 7, HEAD_SHA).await, "merged");
    assert_eq!(harness.github.calls_to(&Route::put(&merge_path())).len(), 1);
}

async fn run_outcome(harness: &Harness, app: u64, sha: &str) -> String {
    use crate::support::fake_github::{Answer, Route};
    use serde_json::json;
    harness.github.on(Route::get(&check_runs_path()),Answer::ok(&json!({"check_runs":[
        {"name":"ci","head_sha":sha,"app":{"id":app},"status":"completed","conclusion":"success"}
    ]})));
    reply_outcome(&harness.send(&request()).await).to_owned()
}
