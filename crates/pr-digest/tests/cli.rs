//! Stateful CLI tests against the local GitHub server.
#![cfg(test)]

use std::fs;
use std::path::Path;
use std::process::Output;

use github_gateway_test_support::fake_github::{Answer, FakeGithub, Route};
use serde_json::{Value, json};
use tokio::process::Command;

fn command(api: &FakeGithub) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pr-digest"));
    cmd.env_clear()
        .env("PR_DIGEST_API_BASE", api.url())
        .env("GH_TOKEN", " fake-secret\n")
        .env("GITHUB_TOKEN", "fallback");
    cmd
}

async fn success(cmd: &mut Command) -> String {
    let out = cmd.output().await.unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        out.status.success(),
        "{text} {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!text.contains("fake-secret"));
    text
}

fn stub_empty(api: &FakeGithub, name: &str) {
    for resource in ["pulls", "issues"] {
        api.on(
            Route::get(&format!("/repos/{name}/{resource}")).with_param("state", "open"),
            Answer::ok(&json!([])),
        );
    }
    api.on(
        Route::get(&format!(
            "/repos/{name}/actions/workflows/mutation.yml/runs"
        )),
        Answer::status(404, &json!({})),
    );
}

#[tokio::test]
async fn empty_state_counts_distinct_repositories_and_only_reads() {
    let api = FakeGithub::start().await;
    stub_empty(&api, "o/a");
    stub_empty(&api, "o/b");
    let text =
        success(command(&api).args(["--repo", "o/a", "--repo", "o/b", "--repo", "O/A"])).await;
    assert_eq!(text.trim(), "全 2 リポジトリで要対応 PR はありません．");
    assert_eq!(api.calls().len(), 6);
    assert!(
        api.calls()
            .iter()
            .all(|c| c.method == "GET" && c.authorization.as_deref() == Some("Bearer fake-secret"))
    );
}

fn config(path: &Path, repo: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        path,
        json!({"repositories":[{"repository":repo}]}).to_string(),
    )
    .unwrap();
}

#[tokio::test]
async fn zero_arguments_follow_config_precedence_and_explicit_inputs_override_it() {
    let api = FakeGithub::start().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t3.json");
    config(&path, "o/t3");
    let mut cmd = command(&api);
    cmd.env("HOME", dir.path());
    let Output { status, stderr, .. } = cmd.output().await.unwrap();
    assert!(!status.success());
    assert!(String::from_utf8_lossy(&stderr).contains("--repo"));
    assert!(api.calls().is_empty());
    cmd.env("T3_ISSUE_TO_PR", r#"{"repositories":["o/inline"]}"#);
    stub_empty(&api, "o/inline");
    success(&mut cmd).await;
    cmd.env("T3_ISSUE_TO_PR", &path);
    stub_empty(&api, "o/t3");
    success(&mut cmd).await;
    let home = dir.path().join(".config/agent-platform/pr_digest.json");
    config(&home, "o/home");
    stub_empty(&api, "o/home");
    success(&mut cmd).await;
    cmd.env("XDG_CONFIG_HOME", dir.path());
    config(&dir.path().join("agent-platform/pr_digest.json"), "o/xdg");
    stub_empty(&api, "o/xdg");
    success(&mut cmd).await;
    cmd.env("PR_DIGEST_CONFIG", &path);
    success(&mut cmd).await;
    success(cmd.arg("--config").arg(&home)).await;
    let paths: Vec<_> = api
        .calls()
        .into_iter()
        .filter(|c| c.path.ends_with("/pulls"))
        .map(|c| c.path)
        .collect();
    assert_eq!(
        paths,
        ["inline", "t3", "home", "xdg", "t3", "home"].map(|r| format!("/repos/o/{r}/pulls"))
    );
}

#[tokio::test]
async fn weekly_issues_and_latest_run_survive_another_repositories_failure() {
    let api = FakeGithub::start().await;
    stub_empty(&api, "org/ok");
    api.on(
        Route::get("/repos/org/ok/issues"),
        Answer::ok(&json!([
            {"number":49,"title":"Surviving mutants: rust","updated_at":"2026-12-29T11:32:00Z"},
            {"number":50,"title":"Surviving mutants: pull","pull_request":{}},
            {"number":51,"title":"Other issue"}
        ])),
    );
    api.on(Route::get("/repos/org/ok/actions/workflows/mutation.yml/runs").with_param("per_page","1"),
        Answer::ok(&json!({"workflow_runs":[{"conclusion":"failure","created_at":"2026-12-28T18:00:00Z"}]})));
    api.on(
        Route::get("/repos/org/error/pulls"),
        Answer::status(403, &json!({"message":"fake-secret"})),
    );
    let mut cmd = command(&api);
    cmd.args(["--repo", "org/ok", "--repo", "org/error"]);
    let text = success(&mut cmd).await;
    assert_weekly(&text);
    let out: Value = serde_json::from_str(&success(cmd.args(["--format", "json"])).await).unwrap();
    assert_eq!(
        out["repositories"][0]["mutation"]["issues"][0]["number"],
        49
    );
    assert_eq!(
        out["repositories"][0]["mutation"]["run"]["conclusion"],
        "failure"
    );
    assert!(
        !out["repositories"][1]["errors"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

fn assert_weekly(text: &str) {
    for part in [
        "org/ok",
        "#49",
        "2026-12-29",
        "failure",
        "2026-12-28",
        "org/error",
        "403",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }
    for part in ["#50", "#51", "要対応 PR はありません"] {
        assert!(!text.contains(part));
    }
}
const HEAD: &str = "1111111111111111111111111111111111111111";
const OTHER: &str = "2222222222222222222222222222222222222222";

fn pulls(api: &FakeGithub, shas: &[&str]) {
    stub_empty(api, "o/r");
    let rows:Vec<_>=shas.iter().enumerate().map(|(i,sha)|json!({
        "number":i+1,"user":{"login":"dev\n`[bad]"},"title":"Fix\r\n\u{1b}[31m **[link](x)** ``` <b>","draft":false,
        "head":{"sha":sha},"html_url":"javascript:bad"
    })).collect();
    api.on(Route::get("/repos/o/r/pulls"), Answer::ok(&json!(rows)));
    api.on_graphql_pages(
        "reviewThreads",
        &shas.iter().map(|sha| reviews(sha)).collect::<Vec<_>>(),
    );
}

fn reviews(sha: &str) -> Value {
    json!({"data":{"repository":{"pullRequest":{
        "headRefOid":sha,"mergeable":"MERGEABLE","mergeStateStatus":"CLEAN","reviewDecision":"APPROVED",
        "reviewThreads":{"nodes":[{"isResolved":true}],"pageInfo":{"hasNextPage":false}},
        "reviews":{"nodes":[
            {"author":{"login":"github-actions"},"state":"COMMENTED","commit":{"oid":sha}},
            {"author":{"login":"chatgpt-codex-connector"},"state":"COMMENTED","commit":{"oid":OTHER}}
        ],"pageInfo":{"hasNextPage":false}}
    }}}})
}

fn checks(api: &FakeGithub, sha: &str, data: &(Value, Value)) {
    let prefix = format!("/repos/o/r/commits/{sha}");
    api.on(
        Route::get(&format!("{prefix}/check-runs")),
        Answer::ok(&json!({"check_runs":data.0})),
    );
    api.on(
        Route::get(&format!("{prefix}/status")),
        Answer::ok(&json!({"statuses":data.1})),
    );
}

async fn report(api: &FakeGithub) -> Value {
    let raw = success(command(api).args(["--repo", "o/r", "--format", "json"])).await;
    let data: Value = serde_json::from_str(&raw).unwrap();
    data["repositories"][0].clone()
}

fn assert_safe(pull: &Value) {
    for key in ["title", "author"] {
        assert!(
            !pull[key]
                .as_str()
                .unwrap()
                .contains(['\r', '\n', '\u{1b}', '`', '[', '*', '<'])
        );
    }
}
fn assert_read_only(api: &FakeGithub) {
    for call in api.calls().into_iter().filter(|c| c.method != "GET") {
        assert_eq!(call.method, "POST");
        assert_eq!(call.path, "/graphql");
        let q = call.body["query"].as_str().unwrap();
        assert!(q.trim_start().starts_with("query") && !q.contains("mutation"));
    }
}

#[tokio::test]
async fn ready_requires_clean_head_and_reports_only_current_reviews_and_safe_text() {
    let api = FakeGithub::start().await;
    pulls(&api, &[HEAD]);
    checks(
        &api,
        HEAD,
        &(
            json!([{"name":"test","status":"completed","conclusion":"success"}]),
            json!([{"context":"lint","state":"success"}]),
        ),
    );
    let data = report(&api).await;
    let pull = &data["pulls"][0];
    assert_eq!(pull["action"], "マージ可能");
    assert_eq!(pull["url"], "https://github.com/o/r/pull/1");
    assert_eq!(pull["checks"]["passed"], 2);
    assert_eq!(pull["reviews"]["claude"], true);
    assert_eq!(pull["reviews"]["codex"], false);
    assert_eq!(pull["reviews"]["unresolved"], 0);
    assert_eq!(pull["head_sha"], HEAD);
    assert!(pull["title"].as_str().unwrap().starts_with("Fix "));
    assert_safe(pull);
    let text = success(command(&api).args(["--repo", "o/r"])).await;
    assert!(text.contains("マージ可能") && text.contains("gh pr view 1 --repo o/r"));
    assert!(!text.contains("javascript:") && !text.contains("```"));
    assert_read_only(&api);
}

#[tokio::test]
async fn gate_blocks_do_not_count_as_ci_failures_and_threads_span_pages() {
    let api = FakeGithub::start().await;
    pulls(&api, &[HEAD, OTHER]);
    let mut page = reviews(OTHER);
    page["data"]["repository"]["pullRequest"]["reviewThreads"]["pageInfo"] =
        json!({"hasNextPage":true,"endCursor":"next"});
    let mut last = reviews(OTHER);
    last["data"]["repository"]["pullRequest"]["reviewThreads"]["nodes"] =
        json!([{"isResolved":false}]);
    api.on_graphql_pages("reviewThreads", &[reviews(HEAD), page, last]);
    checks(
        &api,
        HEAD,
        &(
            json!([
        {"status":"completed","name":"review-gate / review-gate","conclusion":"failure"},
        {"status":"in_progress","name":"test"}]),
            json!([
                {"context":"auto-merge / reason","state":"failure","description":"Blocked\n`approval`"}
            ]),
        ),
    );
    checks(&api, OTHER, &(json!([]), json!([])));
    let data = report(&api).await;
    let first = &data["pulls"][0];
    assert_eq!(first["checks"]["pending"], 1);
    assert_eq!(first["checks"]["failed"], 0);
    assert!(
        first["checks"]["reason"]
            .as_str()
            .unwrap()
            .contains("Blocked")
    );
    assert!(
        !first["checks"]["reason"]
            .as_str()
            .unwrap()
            .contains(['\n', '`'])
    );
    assert_ne!(first["action"], "マージ可能");
    assert_eq!(data["pulls"][1]["reviews"]["unresolved"], 1);
    assert_eq!(data["pulls"][1]["reviews"]["codex"], true);
    assert_eq!(data["pulls"][1]["action"], "レビュー指摘対応が必要");
    assert_eq!(
        api.graphql_calls("reviewThreads")[2].body["variables"]["after"],
        "next"
    );
    assert_read_only(&api);
}

#[path = "cli/diagnosis.rs"]
mod diagnosis;

#[path = "cli/pagination.rs"]
mod pagination;

#[tokio::test]
async fn successful_head_review_jobs_also_cover_comment_only_bot_reviews() {
    let api = FakeGithub::start().await;
    pulls(&api, &[HEAD]);
    let mut page = reviews(HEAD);
    page["data"]["repository"]["pullRequest"]["reviews"]["nodes"] = json!([]);
    api.on_graphql("reviewThreads", &page);
    checks(
        &api,
        HEAD,
        &(
            json!([
                {"head_sha":HEAD,"name":"claude-review / Claude review","status":"completed","conclusion":"success"},
                {"head_sha":HEAD,"name":"codex-review / Codex review","status":"completed","conclusion":"success"}
            ]),
            json!([]),
        ),
    );
    let row = report(&api).await;
    assert_eq!(row["pulls"][0]["reviews"]["claude"], true);
    assert_eq!(row["pulls"][0]["reviews"]["codex"], true);
    checks(
        &api,
        HEAD,
        &(
            json!([
                {"head_sha":HEAD,"name":"claude-review / Decide whether to review","status":"completed","conclusion":"success"},
                {"head_sha":HEAD,"name":"claude-review / Claude review","status":"completed","conclusion":"skipped"},
                {"head_sha":OTHER,"name":"codex-review / Codex review","status":"completed","conclusion":"success"}
            ]),
            json!([]),
        ),
    );
    let row = report(&api).await;
    assert_eq!(row["pulls"][0]["reviews"]["claude"], false);
    assert_eq!(row["pulls"][0]["reviews"]["codex"], false);
}

#[cfg(unix)]
#[path = "cli/auth.rs"]
mod auth;
