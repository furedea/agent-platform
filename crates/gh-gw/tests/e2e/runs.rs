//! `gh-gw run list`, `run view`, `run logs`, and `run rerun-failed`.

use serde_json::{Value, json};

use crate::support::fake_github::{Answer, Route};
use crate::support::harness::{APP, BRANCH, Harness, REPO};

fn runs_path() -> String {
    format!("/repos/{REPO}/actions/runs")
}

fn run_path(id: u64) -> String {
    format!("{}/{id}", runs_path())
}

fn run_json(id: u64, head: &str) -> Value {
    json!({
        "id": id, "name": "CI", "head_branch": BRANCH, "head_sha": head,
        "event": "pull_request", "status": "completed", "conclusion": "failure",
        "html_url": format!("https://github.com/{REPO}/actions/runs/{id}"),
        "created_at": "2026-12-02T00:00:00Z", "head_repository": { "full_name": REPO },
    })
}

/// Makes GitHub report run 77 with a failed `lint` job and a successful `test` job.
fn stub_run(harness: &Harness, head: &str) {
    harness
        .github
        .on(Route::get(&run_path(77)), Answer::ok(&run_json(77, head)));
    let jobs = json!({ "jobs": [
        { "id": 1, "name": "lint", "status": "completed", "conclusion": "failure" },
        { "id": 2, "name": "test", "status": "completed", "conclusion": "success" },
    ] });
    let jobs_path = format!("{}/jobs", run_path(77));
    harness.github.on(Route::get(&jobs_path), Answer::ok(&jobs));
}

fn run_args(subcommand: &'static str) -> [&'static str; 6] {
    ["run", subcommand, "--repo", REPO, "--run-id", "77"]
}

#[tokio::test]
async fn runs_are_listed_with_the_given_filters() {
    let harness = Harness::start().await;
    let listed = json!({ "workflow_runs": [run_json(77, &"c".repeat(40))] });
    harness
        .github
        .on(Route::get(&runs_path()), Answer::ok(&listed));
    let args = [
        "run", "list", "--repo", REPO, "--branch", BRANCH, "--limit", "5",
    ];

    let run = harness.gh_gw(harness.dir.path(), &args).await;

    assert!(run.is_success(), "{run:?}");
    let printed: Value = serde_json::from_str(&run.stdout).unwrap();
    assert_eq!(printed["runs"][0]["id"], 77);
    let query = &harness.github.calls_to(&Route::get(&runs_path()))[0].query;
    assert!(
        query.contains("per_page=5") && query.contains("branch=feat"),
        "{query}"
    );
}

#[tokio::test]
async fn a_run_is_viewed_with_its_jobs() {
    let harness = Harness::start().await;
    stub_run(&harness, &"c".repeat(40));

    let run = harness.gh_gw(harness.dir.path(), &run_args("view")).await;

    assert!(run.is_success(), "{run:?}");
    let printed: Value = serde_json::from_str(&run.stdout).unwrap();
    assert_eq!(printed["run"]["conclusion"], "failure");
    assert_eq!(printed["jobs"][0]["name"], "lint");
}

#[tokio::test]
async fn the_logs_of_failed_jobs_are_printed_as_text() {
    let harness = Harness::start().await;
    stub_run(&harness, &"c".repeat(40));
    let log = format!("/repos/{REPO}/actions/jobs/1/logs");
    harness
        .github
        .on(Route::get(&log), Answer::text("error: lint failed\n"));

    let run = harness.gh_gw(harness.dir.path(), &run_args("logs")).await;

    assert!(run.is_success(), "{run:?}");
    assert!(run.stdout.contains("lint"), "{run:?}");
    assert!(run.stdout.contains("error: lint failed\n"), "{run:?}");
    assert!(!run.stdout.contains("\"log\""), "{run:?}");
}

#[tokio::test]
async fn failed_jobs_are_rerun_on_a_branch_the_app_pushed() {
    let harness = Harness::start().await;
    let tip = "d".repeat(40);
    stub_run(&harness, &tip);
    harness.stub_repository("main");
    let reference = json!({ "object": { "sha": tip } });
    let branch = format!("/repos/{REPO}/git/ref/heads/{BRANCH}");
    harness
        .github
        .on(Route::get(&branch), Answer::ok(&reference));
    harness.stub_last_push(APP, &tip);
    let rerun = Route::post(&format!("{}/rerun-failed-jobs", run_path(77)));
    harness
        .github
        .on(rerun.clone(), Answer::status(201, &json!({})));

    let run = harness
        .gh_gw(harness.dir.path(), &run_args("rerun-failed"))
        .await;

    assert!(run.is_success(), "{run:?}");
    assert!(run.stdout.contains("77"), "{run:?}");
    assert_eq!(harness.github.calls_to(&rerun).len(), 1);
}

#[tokio::test]
async fn a_run_of_a_branch_the_app_did_not_push_is_refused_as_not_app_authored() {
    let harness = Harness::start().await;
    let tip = "d".repeat(40);
    stub_run(&harness, &tip);
    harness.stub_repository("main");
    let reference = json!({ "object": { "sha": tip } });
    let branch = format!("/repos/{REPO}/git/ref/heads/{BRANCH}");
    harness
        .github
        .on(Route::get(&branch), Answer::ok(&reference));
    harness.stub_last_push("kaito", &tip);

    let run = harness
        .gh_gw(harness.dir.path(), &run_args("rerun-failed"))
        .await;

    assert_eq!(run.code, 1, "{run:?}");
    assert!(run.stderr.contains("not_app_authored"), "{run:?}");
}
