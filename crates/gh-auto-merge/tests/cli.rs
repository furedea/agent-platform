//! Stateful tests of both the command line and the GitHub wire contract.
#![cfg(test)]

use github_gateway_test_support::fake_github::{Answer, FakeGithub, Route};
use serde_json::{Value, json};
use tokio::process::Command;

const HEAD: &str = "1111111111111111111111111111111111111111";
const BASE: &str = "2222222222222222222222222222222222222222";
const OTHER: &str = "3333333333333333333333333333333333333333";
const PULL: &str = "/repos/org/repo/pulls/7";
const BIN: &str = env!("CARGO_BIN_EXE_gh-auto-merge");

fn policy() -> Value {
    json!({"enabled":true,"allowed_pr_types":["docs","refactor","test","renovate"]})
}

fn pull(title: &str) -> Value {
    json!({"number":7,"state":"open","draft":false,"title":title,"body":"",
        "user":{"login":"author","type":"User"},"labels":[{"name":"agent:run"}],
        "base":{"ref":"main","sha":BASE},"head":{"sha":HEAD},"mergeable":true,
        "mergeable_state":"clean","changed_files":1,"additions":1,"deletions":0})
}

fn stub(github: &FakeGithub, pr: &Value, file: &str) {
    let path = format!("/repos/org/repo/pulls/{}", pr["number"]);
    github.on(Route::get(&path), Answer::ok(pr));
    github.on(
        Route::get(&format!("{path}/files")),
        Answer::ok(&json!([{
            "filename":file,"status":"modified","additions":1,"deletions":0
        }])),
    );
    github.on(Route::get(&path).accepting("diff"),Answer::text(&format!("diff --git a/{file} b/{file}\n--- a/{file}\n+++ b/{file}\n@@ -1 +1 @@\n-\"foo\": \"1.2.2\"\n+\"foo\": \"1.2.3\"\n")));
}

async fn invoke(github: &FakeGithub, config: Value, args: &[&str]) -> (i32, Value) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("auto_merge.json");
    std::fs::write(&path, config.to_string()).unwrap();
    let out = Command::new(BIN)
        .args(args)
        .args([
            "--json",
            "--api-url",
            &github.url(),
            "--repo",
            "org/repo",
            "--number",
            "7",
            "--config",
        ])
        .arg(path)
        .env("GITHUB_TOKEN", "fake-secret")
        .env_remove("GITHUB_GATEWAY_SOCKET")
        .output()
        .await
        .unwrap();
    assert!(!String::from_utf8_lossy(&out.stdout).contains("fake-secret"));
    assert!(!String::from_utf8_lossy(&out.stderr).contains("fake-secret"));
    let value = serde_json::from_slice(&out.stdout).unwrap_or_else(|_| panic!("{out:?}"));
    (out.status.code().unwrap(), value)
}

fn review(user: &str, sha: &str, state: &str) -> Value {
    json!({"user":{"login":user},"commit_id":sha,"state":state})
}

async fn gate(github: &FakeGithub, reviews: Value, config: Value) -> (i32, Value) {
    github.on(Route::get(&format!("{PULL}/reviews")), Answer::ok(&reviews));
    invoke(github, config, &["review-gate", "--approver", "owner"]).await
}

#[tokio::test]
async fn only_a_live_current_approval_opens_the_gate_for_a_feature() {
    let github = FakeGithub::start().await;
    stub(&github, &pull("feat: change"), "docs/a.md");
    let approved = review("Owner", HEAD, "APPROVED");
    let stale = review("owner", BASE, "APPROVED");
    let other = review("other", HEAD, "APPROVED");
    assert_eq!(gate(&github, json!([stale, other]), policy()).await.0, 1);
    assert_eq!(
        gate(
            &github,
            json!([approved, review("owner", HEAD, "DISMISSED")]),
            policy()
        )
        .await
        .0,
        1
    );
    assert_eq!(
        gate(
            &github,
            json!([approved, review("owner", HEAD, "CHANGES_REQUESTED")]),
            policy()
        )
        .await
        .0,
        1
    );
    let (code, out) = gate(&github, json!([approved, other]), json!({})).await;
    assert_eq!(code, 0);
    assert_eq!(out["reason"], "human_approved");
    let (code, out) = invoke(&github, policy(), &["merge"]).await;
    assert_eq!(code, 0);
    assert_eq!(out["outcome"], "blocked");
    assert!(github.calls().iter().all(|c| c.method == "GET"));
}

#[tokio::test]
async fn the_gate_checks_policy_and_diff_but_never_waits_for_ci_or_mergeability() {
    let github = FakeGithub::start().await;
    let mut pr = pull("docs: edit");
    pr["mergeable"] = Value::Null;
    pr["mergeable_state"] = json!("behind");
    stub(&github, &pr, "docs/a.md");
    let (code, out) = gate(&github, json!([]), policy()).await;
    assert_eq!(code, 0);
    assert_eq!(out["reason"], "auto_merge_eligible");
    verify_policy_blocks(&github).await;
    assert_eq!(gate(&github, json!([]), json!({})).await.0, 1);
    stub(&github, &pull("refactor: tidy"), "tests/a.rs");
    assert_eq!(gate(&github, json!([]), policy()).await.0, 1);
    assert!(
        github
            .calls()
            .iter()
            .all(|c| c.method == "GET" && c.path.starts_with(PULL))
    );
}

fn checks(github: &FakeGithub, extra: Option<&str>) {
    let mut runs = vec![
        json!({"name":"all-green","status":"completed","conclusion":"success","head_sha":HEAD}),
    ];
    if let Some(value) = extra {
        runs.push(json!({"name":"dependency-review","status":"completed","conclusion":value,"head_sha":HEAD}));
    }
    github.on(
        Route::get(&format!("/repos/org/repo/commits/{HEAD}/check-runs")),
        Answer::ok(&json!({"check_runs":runs})),
    );
    github.on(
        Route::get(&format!("/repos/org/repo/commits/{HEAD}/status")),
        Answer::ok(&json!({"statuses":[]})),
    );
    github.on(Route::get("/repos/org/repo/rules/branches/main"),Answer::ok(&json!([{"type":"required_status_checks","parameters":{"required_status_checks":[{"context":"all-green"}]}}])));
    github.on_graphql("reviewThreads",&json!({"data":{"repository":{"pullRequest":{"reviewThreads":{"nodes":[],"pageInfo":{"hasNextPage":false}}}}}}));
}

fn renovate() -> Value {
    let mut pr = pull("chore(deps): update foo");
    pr["user"] = json!({"login":"renovate[bot]","type":"Bot"});
    pr
}

#[tokio::test]
async fn renovate_needs_success_on_head_and_rebases_itself() {
    let github = FakeGithub::start().await;
    let mut pr = renovate();
    stub(&github, &pr, "package.json");
    assert_eq!(gate(&github, json!([]), policy()).await.0, 0);
    verify_review_results(&github).await;
    pr["mergeable_state"] = json!("behind");
    stub(&github, &pr, "package.json");
    let (_, out) = invoke(&github, policy(), &["merge"]).await;
    assert_eq!(out["outcome"], "pending");
    assert_eq!(out["state"], "behind");
    assert!(github.calls().iter().all(|c| c.method != "PUT"));
}

#[tokio::test]
async fn a_behind_update_is_pinned_and_only_merge_can_attempt_it() {
    let github = FakeGithub::start().await;
    let mut pr = pull("docs: tidy");
    pr["mergeable_state"] = json!("behind");
    stub(&github, &pr, "docs/a.md");
    checks(&github, None);
    let route = Route::put(&format!("{PULL}/update-branch"));
    let (_, out) = invoke(&github, policy(), &["evaluate"]).await;
    assert_eq!(out["verdict"], "pending");
    assert!(github.calls_to(&route).is_empty());
    github.on(route.clone(), Answer::status(422, &json!({})));
    let (code, out) = invoke(&github, policy(), &["merge"]).await;
    assert_eq!(code, 0);
    assert_eq!(out["outcome"], "blocked");
    assert_eq!(
        github.calls_to(&route)[0].body,
        json!({"expected_head_sha":HEAD})
    );
}

async fn chain(status: u16) -> Value {
    let github = FakeGithub::start().await;
    stub(&github, &pull("docs: tidy"), "docs/a.md");
    checks(&github, None);
    github.on(
        Route::put(&format!("{PULL}/merge")),
        Answer::ok(&json!({"merged":true,"sha":OTHER})),
    );
    let mut retargeted = pull("docs: retargeted");
    retargeted["number"] = json!(6);
    retargeted["mergeable_state"] = json!("behind");
    let mut candidates = vec![pull("docs: tidy"), retargeted.clone()];
    retargeted["base"]["ref"] = json!("next");
    stub(&github, &retargeted, "docs/b.md");
    for n in 8..=13 {
        let mut pr = match n {
            8 => renovate(),
            9 => pull("feat: unsafe"),
            _ => pull("docs: tidy"),
        };
        pr["number"] = json!(n);
        pr["draft"] = json!(n == 10);
        pr["mergeable_state"] = json!("behind");
        pr["head"]["sha"] = json!(OTHER);
        pr["base"]["ref"] = json!(match n {
            11 => "next",
            _ => "main",
        });
        stub(&github, &pr, "docs/b.md");
        candidates.push(pr);
    }
    github.on(
        Route::get("/repos/org/repo/pulls")
            .with_param("base", "main")
            .with_param("state", "open"),
        Answer::ok(&json!(candidates)),
    );
    github.on(
        Route::put("/repos/org/repo/pulls/12/update-branch"),
        Answer::status(status, &json!({})),
    );
    let (code, out) = invoke(&github, policy(), &["merge", "--update-next-behind"]).await;
    assert_eq!(code, 0);
    assert_eq!(out["outcome"], "merged");
    verify_chain_calls(&github);
    out
}

fn verify_chain_calls(github: &FakeGithub) {
    let writes: Vec<_> = github
        .calls()
        .into_iter()
        .filter(|c| c.method == "PUT")
        .collect();
    assert_eq!(writes.len(), 2);
    for skipped in [6, 8, 10, 11, 13] {
        assert!(
            github
                .calls_to(&Route::get(&format!(
                    "/repos/org/repo/pulls/{skipped}/files"
                )))
                .is_empty()
        );
    }
    assert!(
        github
            .calls_to(&Route::get("/repos/org/repo/pulls/10"))
            .is_empty()
    );
    assert!(
        github
            .calls_to(&Route::get("/repos/org/repo/pulls/11"))
            .is_empty()
    );
    assert_eq!(writes[0].body, json!({"sha":HEAD,"merge_method":"squash"}));
    assert_eq!(writes[1].path, "/repos/org/repo/pulls/12/update-branch");
    assert_eq!(writes[1].body, json!({"expected_head_sha":OTHER}));
}

#[tokio::test]
async fn a_completed_merge_updates_at_most_one_other_eligible_branch_and_survives_a_conflict() {
    assert_eq!(chain(202).await["updated_pr"], 12);
    assert_eq!(chain(409).await["next_update"]["outcome"], "blocked");
}
async fn verify_policy_blocks(github: &FakeGithub) {
    for (key, entries) in [
        ("required_labels", json!(["needed"])),
        ("blocked_labels", json!(["AGENT:RUN"])),
        ("blocked_repositories", json!(["ORG/REPO"])),
        ("blocked_paths", json!(["docs/**"])),
    ] {
        let mut config = policy();
        config[key] = entries;
        let (code, out) = gate(github, json!([]), config).await;
        assert_eq!(code, 1, "{out}");
        assert!(!out["reasons"].as_array().unwrap().is_empty());
    }
}

async fn verify_review_results(github: &FakeGithub) {
    for (result, expected) in [
        (None, "blocked"),
        (Some("skipped"), "blocked"),
        (Some("neutral"), "blocked"),
        (Some("failure"), "blocked"),
        (Some("success"), "eligible"),
    ] {
        checks(github, result);
        let (code, out) = invoke(github, policy(), &["evaluate", "--dry-run"]).await;
        assert_eq!(code, 0);
        assert_eq!(out["kind"], "renovate");
        assert_eq!(out["head_sha"], HEAD);
        assert_eq!(out["verdict"], expected);
    }
}

#[tokio::test]
async fn a_push_during_a_human_gate_invalidates_the_approval() {
    let github = FakeGithub::start().await;
    stub(&github, &pull("feat: change"), "docs/a.md");
    let changed = github.clone();
    let mut new = pull("feat: change");
    new["head"]["sha"] = json!(OTHER);
    github.on(
        Route::get(&format!("{PULL}/reviews")),
        Answer::ok(&json!([review("owner", HEAD, "APPROVED")]))
            .then(move || stub(&changed, &new, "docs/a.md")),
    );
    let (code, out) = invoke(&github, policy(), &["review-gate", "--approver", "owner"]).await;
    assert_eq!(code, 1);
    assert_eq!(out["passed"], false);
}

#[tokio::test]
async fn a_successful_http_response_must_confirm_the_merge() {
    let github = FakeGithub::start().await;
    stub(&github, &pull("docs: tidy"), "docs/a.md");
    checks(&github, None);
    github.on(
        Route::put(&format!("{PULL}/merge")),
        Answer::ok(&json!({"merged":false,"sha":OTHER})),
    );
    let (code, out) = invoke(&github, policy(), &["merge", "--update-next-behind"]).await;
    assert_eq!(code, 0);
    assert_eq!(out["outcome"], "blocked");
    assert!(
        github
            .calls_to(&Route::get("/repos/org/repo/pulls"))
            .is_empty()
    );
}

#[tokio::test]
async fn a_change_in_any_inspected_field_stops_a_merge() {
    verify_changed_fields().await;
}

async fn verify_changed_fields() {
    for (pointer, value) in [
        ("/base/ref", json!("new-base")),
        ("/labels", json!([])),
        ("/state", json!("closed")),
        ("/draft", json!(true)),
        ("/title", json!("feat: changed")),
        ("/body", json!("BREAKING CHANGE: changed")),
        ("/user/login", json!("another")),
        ("/user/type", json!("Bot")),
        ("/mergeable", json!(false)),
        ("/mergeable_state", json!("behind")),
    ] {
        let github = FakeGithub::start().await;
        let mut pr = pull("docs: tidy");
        stub(&github, &pr, "docs/a.md");
        checks(&github, None);
        *pr.pointer_mut(pointer).unwrap() = value;
        let changed = github.clone();
        github.on(
            Route::get(&format!("{PULL}/files")),
            Answer::ok(&json!([{
                "filename":"docs/a.md","status":"modified","additions":1,"deletions":0
            }]))
            .then(move || stub(&changed, &pr, "docs/a.md")),
        );
        let (code, out) = invoke(&github, policy(), &["merge"]).await;
        assert_eq!(code, 0, "{pointer} {out}");
        assert_eq!(out["outcome"], "pending", "{pointer}");
        assert_eq!(out["state"], "pull_changed", "{pointer}");
        assert!(github.calls().iter().all(|c| c.method != "PUT"));
    }
}

#[tokio::test]
async fn a_commented_review_after_approval_keeps_the_gate_green() {
    let github = FakeGithub::start().await;
    stub(&github, &pull("feat: change"), "docs/a.md");
    let approved_then_commented = json!([
        review("owner", HEAD, "APPROVED"),
        review("owner", HEAD, "COMMENTED"),
        review("owner", HEAD, "PENDING"),
    ]);
    let (code, out) = gate(&github, approved_then_commented, policy()).await;
    assert_eq!(code, 0, "{out}");
    assert_eq!(out["reason"], "human_approved");

    let changes_requested = json!([
        review("owner", HEAD, "APPROVED"),
        review("owner", HEAD, "CHANGES_REQUESTED"),
        review("owner", HEAD, "COMMENTED"),
    ]);
    let (code, out) = gate(&github, changes_requested, policy()).await;
    assert_eq!(code, 1, "{out}");
    assert_eq!(out["passed"], false);

    let later_change_request_on_other_commit = json!([
        review("owner", HEAD, "APPROVED"),
        review("owner", OTHER, "CHANGES_REQUESTED"),
    ]);
    let (code, out) = gate(&github, later_change_request_on_other_commit, policy()).await;
    assert_eq!(code, 1, "{out}");
    assert_eq!(out["passed"], false);
}

#[tokio::test]
async fn update_next_behind_skips_uninspectable_sibling_and_updates_next_eligible() {
    let github = FakeGithub::start().await;
    stub(&github, &pull("docs: tidy"), "docs/a.md");
    checks(&github, None);
    github.on(
        Route::put(&format!("{PULL}/merge")),
        Answer::ok(&json!({"merged":true,"sha":OTHER})),
    );
    let mut oversized = pull("docs: huge");
    oversized["number"] = json!(30);
    oversized["mergeable_state"] = json!("behind");
    oversized["head"]["sha"] = json!(OTHER);
    stub(&github, &oversized, "docs/b.md");
    github.on(
        Route::get("/repos/org/repo/pulls/30/files"),
        Answer::status(406, &json!({"message":"diff too large"})),
    );
    let mut eligible = pull("docs: small");
    eligible["number"] = json!(31);
    eligible["mergeable_state"] = json!("behind");
    eligible["head"]["sha"] = json!(OTHER);
    stub(&github, &eligible, "docs/c.md");
    github.on(
        Route::get("/repos/org/repo/pulls")
            .with_param("base", "main")
            .with_param("state", "open"),
        Answer::ok(&json!([oversized, eligible])),
    );
    github.on(
        Route::put("/repos/org/repo/pulls/31/update-branch"),
        Answer::status(202, &json!({})),
    );

    let (code, out) = invoke(&github, policy(), &["merge", "--update-next-behind"]).await;
    assert_eq!(code, 0, "{out}");
    assert_eq!(out["outcome"], "merged");
    assert_eq!(out["updated_pr"], 31);
    assert_eq!(out["next_update"]["outcome"], "updated");
}

#[tokio::test]
async fn update_next_behind_handles_unknown_mergeable_state_via_base_sha() {
    let github = FakeGithub::start().await;
    stub(&github, &pull("docs: tidy"), "docs/a.md");
    checks(&github, None);
    github.on(
        Route::put(&format!("{PULL}/merge")),
        Answer::ok(&json!({"merged":true,"sha":OTHER})),
    );
    let mut dirty = pull("docs: dirty");
    dirty["number"] = json!(20);
    dirty["mergeable_state"] = json!("dirty");
    dirty["head"]["sha"] = json!(OTHER);
    let mut up_to_date = pull("docs: current");
    up_to_date["number"] = json!(21);
    up_to_date["mergeable_state"] = json!("unknown");
    up_to_date["base"]["sha"] = json!(OTHER);
    up_to_date["head"]["sha"] = json!(OTHER);
    let mut stale_unknown = pull("docs: stale");
    stale_unknown["number"] = json!(22);
    stale_unknown["mergeable"] = json!(null);
    stale_unknown["mergeable_state"] = json!("unknown");
    stale_unknown["head"]["sha"] = json!(OTHER);
    stub(&github, &dirty, "docs/b.md");
    stub(&github, &up_to_date, "docs/b.md");
    stub(&github, &stale_unknown, "docs/b.md");
    github.on(
        Route::get("/repos/org/repo/pulls")
            .with_param("base", "main")
            .with_param("state", "open"),
        Answer::ok(&json!([dirty, up_to_date, stale_unknown])),
    );
    github.on(
        Route::put("/repos/org/repo/pulls/22/update-branch"),
        Answer::status(202, &json!({})),
    );

    let (code, out) = invoke(&github, policy(), &["merge", "--update-next-behind"]).await;
    assert_eq!(code, 0, "{out}");
    assert_eq!(out["outcome"], "merged");
    assert_eq!(out["updated_pr"], 22);
    assert_eq!(out["next_update"]["outcome"], "updated");
}
