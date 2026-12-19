//! What the Gateway refuses before it asks GitHub anything: malformed requests, oversized
//! requests, untrusted repositories, and every operation that is not on the closed list.

use std::sync::Arc;

use serde_json::{Value, json};

use crate::support::harness::{Harness, Options, assert_all_refused, send_all};

fn pr_create_in(repository: &str) -> Value {
    json!({
        "op": "pr.create",
        "params": {
            "repository": repository, "title": "t", "body": "b",
            "base": "main", "head": "feat/x", "draft": false,
        },
    })
}

#[tokio::test]
async fn an_unknown_operation_or_field_or_non_json_is_an_invalid_request() {
    let harness = Harness::start().await;
    let unknown_op = json!({ "op": "pr.frobnicate", "params": {} });
    let mut extra_field = pr_create_in("furedea/platform");
    extra_field["params"]["merge"] = json!(true);

    assert_eq!(harness.send(&unknown_op).await.code(), "invalid_request");
    assert_eq!(harness.send(&extra_field).await.code(), "invalid_request");
    assert_eq!(
        harness.send_raw(b"this is not json").await.code(),
        "invalid_request"
    );
    assert_eq!(harness.send_raw(b"").await.code(), "invalid_request");
    assert!(harness.github.calls().is_empty());
}

#[tokio::test]
async fn operations_that_are_not_offered_are_refused_without_a_call_to_github() {
    let harness = Harness::start().await;
    let repository = json!({ "repository": "furedea/platform", "number": 1 });
    let not_offered = [
        "pr.merge",
        "pr.enable_auto_merge",
        "pr.approve",
        "pr.request_changes",
        "pr.close",
        "issue.close",
        "issue.transfer",
        "issue.delete",
        "branch.delete",
        "tag.push",
        "release.create",
        "workflow.dispatch",
        "run.cancel",
        "repo.settings",
        "api.rest",
        "api.graphql",
        "gist.create",
    ];

    let requests: Vec<Value> = not_offered
        .iter()
        .map(|op| json!({ "op": op, "params": repository }))
        .collect();

    let replies = send_all(&harness, &requests).await;

    assert_all_refused(&replies, "invalid_request");
    assert!(harness.github.calls().is_empty());
}

#[tokio::test]
async fn auto_merge_is_disabled_by_default_without_calling_github() {
    let harness = Harness::start().await;
    let request = json!({
        "op": "pr.auto_merge",
        "params": { "repository": "furedea/platform", "number": 1 },
    });

    assert_eq!(harness.send(&request).await.code(), "auto_merge_disabled");
    assert!(harness.github.calls().is_empty());
}

#[tokio::test]
async fn a_request_over_the_limit_is_refused_by_its_size_before_it_is_parsed() {
    let harness = Harness::start_with(&Options {
        max_payload_bytes: 1024,
        ..Options::default()
    })
    .await;

    let not_json = harness.send_raw(&vec![b'x'; 2048]).await;
    let json_too_large = harness.send_raw(&vec![b' '; 1025]).await;
    let at_the_limit = harness.send_raw(&vec![b' '; 1024]).await;

    assert_eq!(not_json.code(), "payload_too_large", "{}", not_json.json);
    assert_eq!(json_too_large.code(), "payload_too_large");
    assert_eq!(at_the_limit.code(), "invalid_request");
}

#[tokio::test]
async fn a_repository_of_an_untrusted_owner_is_refused_for_every_operation() {
    let harness = Harness::start().await;
    let mallory = "mallory/platform";
    let requests = [
        pr_create_in(mallory),
        json!({"op": "pr.read", "params": {"repository": mallory, "number": 1, "include": ["diff"]}}),
        json!({"op": "issue.create", "params": {"repository": mallory, "title": "t", "body": "b"}}),
        json!({"op": "repo.fetch", "params": {"repository": mallory}}),
        json!({"op": "run.list", "params": {"repository": mallory}}),
        json!({"op": "run.rerun_failed", "params": {"repository": mallory, "run_id": 1}}),
        json!({"op": "review_thread.resolve", "params": {"repository": mallory, "number": 1, "thread_id": "T"}}),
        json!({"op": "comment.edit", "params": {"repository": mallory, "comment_id": 1, "body": "b"}}),
        json!({"op": "git.push", "params": {"repository": mallory, "branch": "feat/x", "bundle": "AAAA",
            "new_oid": "a".repeat(40), "lease": {"expect": "absent"}}}),
    ];

    let replies = send_all(&harness, &requests).await;

    assert_all_refused(&replies, "repository_not_allowed");
    assert!(harness.github.calls().is_empty());
    assert!(!harness.dir.path().join("mirrors").join("mallory").exists());
}

#[tokio::test]
async fn a_second_gateway_cannot_use_the_state_directory_of_a_running_one() {
    let harness = Harness::start().await;
    let config = serde_json::from_value::<github_gateway::GatewayConfig>(json!({
        "token_path": harness.token_path(),
        "state_dir": harness.dir.path().join("state"),
        "mirrors_dir": harness.dir.path().join("mirrors"),
        "audit_log_path": harness.audit_path(),
        "trusted_owners": ["furedea"],
        "app_login": "furedea-agent[bot]",
        "github_api_url": harness.github.url(),
        "git_remote_template": "/nowhere/{repository}.git",
    }))
    .unwrap();

    let second = github_gateway::Gateway::new(&config, Arc::new(github_gateway::NoOwnerVerifier));

    assert!(matches!(
        second,
        Err(github_gateway::StartupError::AlreadyRunning(_))
    ));
}

#[tokio::test]
async fn a_second_gateway_cannot_use_the_mirror_directory_of_a_running_one_either() {
    let harness = Harness::start().await;
    let other_state = harness.dir.path().join("other-state");
    let config = serde_json::from_value::<github_gateway::GatewayConfig>(json!({
        "token_path": harness.token_path(),
        "state_dir": other_state,
        "mirrors_dir": harness.dir.path().join("mirrors"),
        "audit_log_path": other_state.join("audit.jsonl"),
        "trusted_owners": ["furedea"],
        "app_login": "furedea-agent[bot]",
        "github_api_url": harness.github.url(),
        "git_remote_template": "/nowhere/{repository}.git",
    }))
    .unwrap();

    let second = github_gateway::Gateway::new(&config, Arc::new(github_gateway::NoOwnerVerifier));

    assert!(matches!(
        second,
        Err(github_gateway::StartupError::AlreadyRunning(_))
    ));
}

#[tokio::test]
async fn one_directory_may_serve_as_both_state_and_mirrors() {
    let dir = tempfile::tempdir().unwrap();
    let config = serde_json::from_value::<github_gateway::GatewayConfig>(json!({
        "token_path": dir.path().join("token"),
        "state_dir": dir.path(),
        "mirrors_dir": dir.path(),
        "audit_log_path": dir.path().join("audit.jsonl"),
        "trusted_owners": ["furedea"],
        "app_login": "furedea-agent[bot]",
        "github_api_url": "http://127.0.0.1:9",
        "git_remote_template": "/nowhere/{repository}.git",
    }))
    .unwrap();

    assert!(
        github_gateway::Gateway::new(&config, Arc::new(github_gateway::NoOwnerVerifier)).is_ok()
    );
}
