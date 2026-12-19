//! Gateway integration for repository and Gateway `allow` list intersection.

use crate::auto_merge::support::*;
use crate::support::harness::{Harness, Options};

fn refactor_scenario(harness: &Harness) {
    let files = files_list(&[("src/lib.rs", "modified", "", 1, 0)]);
    let diff = "diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1 +1 @@\n+fn tidy() {}\n";
    stub_scenario(harness, "refactor: tidy helper", "", &files, diff, "clean");
}

#[tokio::test]
async fn repository_allow_docs_only_blocks_refactor() {
    let harness = auto_merge_harness().await;
    refactor_scenario(&harness);
    stub_policy(
        &harness,
        r#"{"schema":"agent-platform/auto-merge-policy/v1","allow":["docs"]}"#,
    );

    let reply = harness.send(&request()).await;

    assert_eq!(reply_outcome(&reply), "blocked", "{}", reply.json);
    assert_eq!(evaluation_audit(&harness)["verdict"], "blocked");
    assert_no_merge_call(&harness);
}

#[tokio::test]
async fn gateway_allow_and_repository_allow_intersect() {
    let harness = Harness::start_with(&Options {
        auto_merge_allow: Some(&["docs"]),
        ..Options::default()
    })
    .await;
    refactor_scenario(&harness);
    stub_policy(
        &harness,
        r#"{"schema":"agent-platform/auto-merge-policy/v1","allow":["docs","refactor"]}"#,
    );

    let reply = harness.send(&request()).await;

    assert_eq!(reply_outcome(&reply), "blocked", "{}", reply.json);
    assert_eq!(evaluation_audit(&harness)["verdict"], "blocked");
    assert_no_merge_call(&harness);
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
