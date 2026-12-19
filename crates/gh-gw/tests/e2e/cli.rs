//! What gh-gw promises as a command: where it finds the socket, how it reports a refusal, and
//! that it sends nothing the protocol would refuse.

use serde_json::{Value, json};

use crate::support::fake_github::{Answer, Route};
use crate::support::harness::{Harness, REPO};

const NOT_FOUND_RUN: [&str; 6] = ["run", "view", "--repo", REPO, "--run-id", "77"];

/// The exit code of each command line, run in order.
async fn exit_codes(harness: &Harness, cases: &[&[&str]]) -> Vec<i32> {
    let mut codes = Vec::new();
    for args in cases {
        codes.push(harness.gh_gw(harness.dir.path(), args).await.code);
    }
    codes
}

#[tokio::test]
async fn input_the_protocol_refuses_is_rejected_locally_and_never_sent() {
    let harness = Harness::start().await;
    let no_change: &[&str] = &["issue", "edit", "--repo", REPO, "--number", "4"];
    let bad_repository: &[&str] = &[
        "pr", "comment", "--repo", "x", "--number", "1", "--body", "x",
    ];
    let default_branch_push: &[&str] = &["git", "push", "--repo", REPO, "--branch", "main"];
    let merge: &[&str] = &["pr", "merge", "--repo", REPO, "--number", "1"];
    let enable_auto_merge: &[&str] = &["pr", "enable-auto-merge", "--repo", REPO, "--number", "1"];
    let repeated_branch: &[&str] = &[
        "repo", "fetch", "--repo", REPO, "--branch", "main", "--branch", "main",
    ];

    let codes = exit_codes(
        &harness,
        &[
            no_change,
            bad_repository,
            default_branch_push,
            merge,
            enable_auto_merge,
            repeated_branch,
        ],
    )
    .await;

    assert_eq!(codes, [2, 2, 2, 2, 2, 2]);
    assert!(harness.audit().is_empty(), "{:?}", harness.audit());
}

#[tokio::test]
async fn a_refusal_exits_1_and_names_its_code_and_message() {
    let harness = Harness::start().await;
    let run_path = format!("/repos/{REPO}/actions/runs/77");
    let missing = Answer::status(404, &json!({ "message": "Not Found" }));
    harness.github.on(Route::get(&run_path), missing);

    let run = harness.gh_gw(harness.dir.path(), &NOT_FOUND_RUN).await;

    assert_eq!(run.code, 1, "{run:?}");
    assert!(run.stderr.contains("not_found"), "{run:?}");
    assert!(run.stdout.is_empty(), "{run:?}");
}

#[tokio::test]
async fn with_json_a_refusal_is_printed_as_the_gateway_s_error_response() {
    let harness = Harness::start().await;
    let args = [&["--json"][..], &["run", "list", "--repo", "mallory/x"]].concat();

    let run = harness.gh_gw(harness.dir.path(), &args).await;

    assert_eq!(run.code, 1, "{run:?}");
    let printed: Value = serde_json::from_str(&run.stdout).unwrap();
    assert_eq!(printed["code"], "repository_not_allowed");
    assert!(printed["message"].is_string());
}

#[tokio::test]
async fn the_socket_is_found_through_the_environment_when_no_flag_names_it() {
    let harness = Harness::start().await;

    let run = harness
        .gh_gw_by_environment(harness.dir.path(), &["run", "list", "--repo", "mallory/x"])
        .await;

    assert_eq!(run.code, 1, "{run:?}");
    assert!(run.stderr.contains("repository_not_allowed"), "{run:?}");
}

#[tokio::test]
async fn a_gateway_that_cannot_be_reached_exits_3_and_names_the_socket() {
    let harness = Harness::start().await;
    let missing = harness.dir.path().join("missing.sock");

    let run = harness.gh_gw_binary_at(&missing, &NOT_FOUND_RUN).await;

    assert_eq!(run.code, 3, "{run:?}");
    assert!(run.stderr.contains("missing.sock"), "{run:?}");
}

#[tokio::test]
async fn a_body_file_that_cannot_be_read_is_a_local_failure_and_never_sent() {
    let harness = Harness::start().await;
    let args = [
        "issue",
        "comment",
        "--repo",
        REPO,
        "--number",
        "5",
        "--body-file",
        "missing.md",
    ];

    let run = harness.gh_gw(harness.dir.path(), &args).await;

    assert_eq!(run.code, 3, "{run:?}");
    assert!(run.stderr.contains("missing.md"), "{run:?}");
    assert!(harness.audit().is_empty(), "{:?}", harness.audit());
}
