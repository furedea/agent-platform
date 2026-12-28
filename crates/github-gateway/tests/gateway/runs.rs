//! `run.list`, `run.view`, `run.logs`, and `run.rerun_failed`.

use serde_json::{Value, json};

use crate::support::fake_github::{Answer, Route};
use crate::support::harness::{APP, Harness, REPO, assert_all_refused, send_all};
use crate::support::scenario::{BRANCH, absent, feature_commit, push_request, with_repository};

fn runs_path() -> String {
    format!("/repos/{REPO}/actions/runs")
}

fn run_path(id: u64) -> String {
    format!("{}/{id}", runs_path())
}

fn rerun_route() -> Route {
    Route::post(&format!("{}/rerun-failed-jobs", run_path(77)))
}

fn run_json(id: u64, branch: &Value) -> Value {
    json!({
        "id": id, "name": "CI", "head_branch": branch, "head_sha": "c".repeat(40),
        "event": "pull_request", "status": "completed", "conclusion": "failure",
        "html_url": format!("https://github.com/{REPO}/actions/runs/{id}"),
        "created_at": "2026-12-02T00:00:00Z", "head_repository": { "full_name": REPO },
    })
}

fn request(op: &str) -> Value {
    json!({ "op": op, "params": { "repository": REPO, "run_id": 77 } })
}

#[tokio::test]
async fn runs_are_listed_with_the_filters_of_the_request() {
    let harness = Harness::start().await;
    let listed =
        json!({ "workflow_runs": [run_json(77, &json!("feat/work")), run_json(76, &Value::Null)] });
    harness
        .github
        .on(Route::get(&runs_path()), Answer::ok(&listed));
    let sha = "c".repeat(40);

    let reply = harness
        .send(&json!({ "op": "run.list", "params": {
        "repository": REPO, "branch": "feat/work", "head_oid": sha, "limit": 5 } }))
        .await;

    assert!(reply.is_ok(), "{}", reply.json);
    assert_eq!(reply.result()["runs"][0]["id"], 77);
    assert_eq!(reply.result()["runs"][0]["head_oid"], "c".repeat(40));
    assert!(reply.result()["runs"][1].get("head_branch").is_none());
    let query = &harness.github.calls_to(&Route::get(&runs_path()))[0].query;
    assert!(
        query.contains("per_page=5")
            && query.contains("head_sha=")
            && query.contains("branch=feat"),
        "{query}"
    );
}

#[tokio::test]
async fn a_run_is_viewed_with_its_jobs() {
    let harness = Harness::start().await;
    harness.github.on(
        Route::get(&run_path(77)),
        Answer::ok(&run_json(77, &json!("feat/work"))),
    );
    let jobs = json!({ "jobs": [
        { "id": 1, "name": "lint", "status": "completed", "conclusion": "failure" },
        { "id": 2, "name": "test", "status": "queued", "conclusion": null },
    ] });
    harness.github.on(
        Route::get(&format!("{}/jobs", run_path(77))),
        Answer::ok(&jobs),
    );

    let reply = harness.send(&request("run.view")).await;

    assert!(reply.is_ok(), "{}", reply.json);
    assert_eq!(reply.result()["run"]["conclusion"], "failure");
    assert_eq!(reply.result()["jobs"][0]["name"], "lint");
    assert!(reply.result()["jobs"][1].get("conclusion").is_none());
}

#[tokio::test]
async fn the_logs_of_failed_jobs_only_are_read() {
    let harness = Harness::start().await;
    harness.github.on(
        Route::get(&run_path(77)),
        Answer::ok(&run_json(77, &json!("feat/work"))),
    );
    let jobs = json!({ "jobs": [
        { "id": 1, "name": "lint", "status": "completed", "conclusion": "failure" },
        { "id": 2, "name": "test", "status": "completed", "conclusion": "success" },
    ] });
    harness.github.on(
        Route::get(&format!("{}/jobs", run_path(77))),
        Answer::ok(&jobs),
    );
    let log = format!("/repos/{REPO}/actions/jobs/1/logs");
    harness
        .github
        .on(Route::get(&log), Answer::text("error: lint failed\n"));

    let reply = harness.send(&request("run.logs")).await;

    assert!(reply.is_ok(), "{}", reply.json);
    assert_eq!(reply.result()["logs"].as_array().unwrap().len(), 1);
    assert_eq!(reply.result()["logs"][0]["job_name"], "lint");
    assert_eq!(reply.result()["logs"][0]["log"], "error: lint failed\n");
}

#[tokio::test]
async fn reading_a_run_that_does_not_exist_is_not_found() {
    let harness = Harness::start().await;
    harness
        .github
        .on(Route::get(&run_path(77)), Answer::status(404, &json!({})));

    let requests = ["run.view", "run.logs", "run.rerun_failed"].map(request);

    let replies = send_all(&harness, &requests).await;

    assert_all_refused(&replies, "not_found");
}

/// Makes GitHub report `run` as run 77 and `tip` as the tip of the branch. A run built by
/// `run_json` is of the tip; one given its own `head_sha` keeps it.
fn stub_run_of(harness: &Harness, run: &Value, tip: &str) {
    let mut run = run.clone();
    if run["head_sha"].as_str() == Some(&"c".repeat(40)) {
        run["head_sha"] = json!(tip);
    }
    harness
        .github
        .on(Route::get(&run_path(77)), Answer::ok(&run));
    harness.stub_repository(REPO, "main");
    let reference = json!({ "object": { "sha": tip } });
    harness.github.on(
        Route::get(&format!("/repos/{REPO}/git/ref/heads/{BRANCH}")),
        Answer::ok(&reference),
    );
    harness
        .github
        .on(rerun_route(), Answer::status(201, &json!({})));
}

#[tokio::test]
async fn failed_jobs_are_rerun_for_a_branch_the_gateway_pushed() {
    let (harness, work) = with_repository().await;
    let prepared = feature_commit(&work, "a.txt", "one\n");
    harness
        .send(&push_request(&prepared, BRANCH, &absent()))
        .await;
    stub_run_of(&harness, &run_json(77, &json!(BRANCH)), &prepared.new_oid);

    let reply = harness.send(&request("run.rerun_failed")).await;

    assert!(reply.is_ok(), "{}", reply.json);
    assert_eq!(reply.result()["run_id"], 77);
    assert_eq!(harness.github.calls_to(&rerun_route()).len(), 1);
}

#[tokio::test]
async fn failed_jobs_are_rerun_for_a_branch_github_says_the_app_pushed() {
    let harness = Harness::start().await;
    let tip = "d".repeat(40);
    stub_run_of(&harness, &run_json(77, &json!(BRANCH)), &tip);
    let activity = json!([{ "actor": { "login": APP }, "after": tip }]);
    harness.github.on(
        Route::get(&format!("/repos/{REPO}/activity")),
        Answer::ok(&activity),
    );

    let reply = harness.send(&request("run.rerun_failed")).await;

    assert!(reply.is_ok(), "{}", reply.json);
}

#[tokio::test]
async fn a_run_of_a_branch_nobody_can_show_the_app_pushed_is_not_rerun() {
    let harness = Harness::start().await;
    let tip = "d".repeat(40);
    stub_run_of(&harness, &run_json(77, &json!(BRANCH)), &tip);
    let activity = json!([{ "actor": { "login": "kaito" }, "after": tip }]);
    harness.github.on(
        Route::get(&format!("/repos/{REPO}/activity")),
        Answer::ok(&activity),
    );

    let reply = harness.send(&request("run.rerun_failed")).await;

    assert_eq!(reply.code(), "not_app_authored", "{}", reply.json);
    assert!(harness.github.calls_to(&rerun_route()).is_empty());
}

#[tokio::test]
async fn a_run_of_the_default_branch_a_tag_or_a_fork_is_not_rerun() {
    let harness = Harness::start().await;
    let tip = "d".repeat(40);
    let mut fork = run_json(77, &json!(BRANCH));
    fork["head_repository"] = json!({ "full_name": "someone/platform" });
    stub_run_of(&harness, &run_json(77, &json!("main")), &tip);
    let on_default = harness.send(&request("run.rerun_failed")).await;
    stub_run_of(&harness, &run_json(77, &Value::Null), &tip);
    let on_a_tag = harness.send(&request("run.rerun_failed")).await;
    stub_run_of(&harness, &fork, &tip);
    let from_a_fork = harness.send(&request("run.rerun_failed")).await;

    assert_all_refused(&[on_default, on_a_tag, from_a_fork], "ref_not_allowed");
    assert!(harness.github.calls_to(&rerun_route()).is_empty());
}

#[tokio::test]
async fn a_run_of_an_older_commit_of_the_branch_is_not_rerun() {
    let harness = Harness::start().await;
    let tip = "d".repeat(40);
    let mut stale = run_json(77, &json!(BRANCH));
    stale["head_sha"] = json!("e".repeat(40));
    stub_run_of(&harness, &stale, &tip);
    let activity = json!([{ "actor": { "login": APP }, "after": tip }]);
    harness.github.on(
        Route::get(&format!("/repos/{REPO}/activity")),
        Answer::ok(&activity),
    );

    let reply = harness.send(&request("run.rerun_failed")).await;

    assert_eq!(reply.code(), "not_app_authored", "{}", reply.json);
    assert!(harness.github.calls_to(&rerun_route()).is_empty());
}

fn failed_job_log(harness: &Harness) -> Route {
    harness.github.on(
        Route::get(&run_path(77)),
        Answer::ok(&run_json(77, &json!(BRANCH))),
    );
    let jobs = json!({ "jobs": [{ "id": 1, "name": "build", "status": "completed", "conclusion": "failure" }] });
    harness.github.on(
        Route::get(&format!("{}/jobs", run_path(77))),
        Answer::ok(&jobs),
    );
    Route::get(&format!("/repos/{REPO}/actions/jobs/1/logs"))
}

#[tokio::test]
async fn log_downloads_follow_five_redirects_off_the_api_host_but_never_a_sixth() {
    let harness = Harness::start().await;
    let route = failed_job_log(&harness);
    // Two host names for the same local fake, so no request leaves the machine.
    let download = harness.github.url().replace("127.0.0.1", "localhost");
    harness
        .github
        .on(route, Answer::moved_to(&format!("{download}/log/1")));
    let hop = |n| Route::get(&format!("/log/{n}"));
    let redirect = |n| Answer::moved_to(&format!("/log/{n}"));
    (1..5).for_each(|n| harness.github.on(hop(n), redirect(n + 1)));
    let fifth = hop(5);
    harness.github.on(fifth.clone(), Answer::text("failed"));

    let allowed = harness.send(&request("run.logs")).await;
    assert!(allowed.is_ok(), "{}", allowed.json);
    assert_eq!(allowed.result()["logs"][0]["log"], "failed");
    assert_eq!(harness.github.calls_to(&fifth).len(), 1);

    harness.github.on(fifth, redirect(6));
    let refused = harness.send(&request("run.logs")).await;
    assert_eq!(refused.code(), "github_rejected", "{}", refused.json);
    assert_eq!(refused.github_status(), Some(301));
    assert_eq!(harness.github.calls_to(&hop(5)).len(), 2);
    assert!(harness.github.calls_to(&hop(6)).is_empty());
}

#[tokio::test]
async fn log_tails_drop_only_the_partial_character_at_the_byte_limit() {
    let harness = Harness::start().await;
    let route = failed_job_log(&harness);
    // The last 256 KiB start with the two continuation bytes of 界.
    let end = "the real error\n";
    let suffix = format!("{}{end}", "x".repeat(256 * 1024 - 2 - end.len()));
    let log = format!("{}界{suffix}", "noise\n".repeat(400_000));
    harness.github.on(route, Answer::text(&log));

    let reply = harness.send(&request("run.logs")).await;

    assert!(reply.is_ok(), "{}", reply.json);
    assert_eq!(reply.result()["logs"][0]["log"], suffix);
}

/// Makes GitHub serve `log` as the log of jobs 1 to `count`.
fn stub_job_logs(harness: &Harness, count: u64, log: &str) {
    let route = |id: u64| Route::get(&format!("/repos/{REPO}/actions/jobs/{id}/logs"));
    (1..=count).for_each(|id| harness.github.on(route(id), Answer::text(log)));
}

#[tokio::test]
async fn logs_beyond_the_size_of_one_response_are_replaced_by_a_note() {
    let harness = Harness::start().await;
    harness.github.on(
        Route::get(&run_path(77)),
        Answer::ok(&run_json(77, &json!(BRANCH))),
    );
    let job = |id: u64| json!({ "id": id, "name": format!("job{id}"), "status": "completed", "conclusion": "failure" });
    let jobs = json!({ "jobs": (1..=20).map(job).collect::<Vec<_>>() });
    harness.github.on(
        Route::get(&format!("{}/jobs", run_path(77))),
        Answer::ok(&jobs),
    );
    let log = "x".repeat(300_000);
    stub_job_logs(&harness, 20, &log);

    let reply = harness.send(&request("run.logs")).await;

    assert!(reply.is_ok(), "{}", reply.json);
    let logs = reply.result()["logs"].as_array().unwrap();
    let total: usize = logs
        .iter()
        .map(|entry| entry["log"].as_str().unwrap().len())
        .sum();
    assert_eq!(logs.len(), 20);
    assert!(total < 5 * 1024 * 1024, "{total}");
    assert!(logs[19]["log"].as_str().unwrap().contains("log omitted"));
}

#[tokio::test]
async fn a_branch_with_a_character_that_ends_a_url_path_is_looked_up_whole() {
    let harness = Harness::start().await;
    let tip = "d".repeat(40);
    let run = run_json(77, &json!("feat/a#b"));
    stub_run_of(&harness, &run, &tip);
    let reference = json!({ "object": { "sha": tip } });
    let route = Route::get(&format!("/repos/{REPO}/git/ref/heads/feat/a%23b"));
    harness.github.on(route.clone(), Answer::ok(&reference));
    let activity = json!([{ "actor": { "login": APP }, "after": tip }]);
    harness.github.on(
        Route::get(&format!("/repos/{REPO}/activity")),
        Answer::ok(&activity),
    );

    let reply = harness.send(&request("run.rerun_failed")).await;

    assert!(reply.is_ok(), "{}", reply.json);
    assert_eq!(harness.github.calls_to(&route).len(), 1);
}
