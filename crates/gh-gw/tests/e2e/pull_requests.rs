//! `gh-gw pr create`, `pr edit`, `pr comment`, and `pr read`.

use serde_json::{Value, json};

use crate::support::fake_github::{Answer, Route};
use crate::support::harness::{APP, BRANCH, BRANCH_TIP, Harness, REPO};

fn pull(number: u64) -> String {
    format!("/repos/{REPO}/pulls/{number}")
}

/// Makes GitHub report pull request 7 as opened by `author`.
fn stub_pull(harness: &Harness, author: &str) {
    let body = json!({
        "number": 7, "html_url": "https://github.com/furedea/platform/pull/7",
        "user": { "login": author }, "draft": false, "node_id": "PR_node_7",
        "head": { "sha": "a".repeat(40) },
    });
    harness.github.on(Route::get(&pull(7)), Answer::ok(&body));
    harness.github.on(Route::patch(&pull(7)), Answer::ok(&body));
}

fn create_args(title: &str) -> Vec<&str> {
    vec![
        "pr",
        "create",
        "--repo",
        REPO,
        "--title",
        title,
        "--body",
        "Refs #1 の変更",
        "--base",
        "main",
        "--head",
        BRANCH,
        "--draft",
    ]
}

async fn assert_title_usage_error(harness: &Harness, args: &[&str]) {
    let run = harness.gh_gw(harness.dir.path(), args).await;

    assert_eq!(run.code, 2, "{run:?}");
    assert!(run.stderr.contains("English"), "{run:?}");
    assert!(run.stderr.contains("Conventional Commit"), "{run:?}");
    assert!(harness.audit().is_empty(), "{:?}", harness.audit());
}

#[tokio::test]
async fn japanese_pr_titles_are_rejected_before_create_reaches_the_gateway() {
    let harness = Harness::start().await;
    assert_title_usage_error(&harness, &create_args("feat: 機能を追加")).await;
}

#[tokio::test]
async fn japanese_pr_titles_are_rejected_before_edit_reaches_the_gateway() {
    let harness = Harness::start().await;
    let edit = [
        "pr",
        "edit",
        "--repo",
        REPO,
        "--number",
        "7",
        "--title",
        "fix: update テスト",
    ];

    assert_title_usage_error(&harness, &edit).await;
}

#[tokio::test]
async fn a_pull_request_is_opened_from_the_agent_branch_and_its_url_printed() {
    let harness = Harness::start().await;
    harness.stub_branch(BRANCH, APP);
    let created = json!({ "number": 12, "html_url": "https://github.com/furedea/platform/pull/12",
        "head": { "sha": BRANCH_TIP } });
    let pulls = Route::post(&format!("/repos/{REPO}/pulls"));
    harness
        .github
        .on(pulls.clone(), Answer::status(201, &created));

    let run = harness
        .gh_gw(harness.dir.path(), &create_args("feat: add work"))
        .await;

    assert!(run.is_success(), "{run:?}");
    assert_eq!(
        run.stdout.trim(),
        "https://github.com/furedea/platform/pull/12"
    );
    let sent = &harness.github.calls_to(&pulls)[0].body;
    assert_eq!(sent["title"], "feat: add work");
    assert_eq!(sent["body"], "Refs #1 の変更");
    assert_eq!(sent["head"], BRANCH);
    assert_eq!(sent["draft"], true);
}

#[tokio::test]
async fn a_refusal_by_github_reports_its_http_status() {
    let harness = Harness::start().await;
    harness.stub_branch(BRANCH, APP);
    let pulls = Route::post(&format!("/repos/{REPO}/pulls"));
    harness.github.on(
        pulls,
        Answer::status(422, &json!({ "message": "Validation Failed" })),
    );

    let run = harness
        .gh_gw(harness.dir.path(), &create_args("feat: add work"))
        .await;

    assert_eq!(run.code, 1, "{run:?}");
    assert!(
        run.stderr.contains("github_rejected") && run.stderr.contains("422"),
        "{run:?}"
    );
}

#[tokio::test]
async fn a_pull_request_is_edited_with_a_body_read_from_a_file() {
    let harness = Harness::start().await;
    stub_pull(&harness, APP);
    std::fs::write(
        harness.dir.path().join("body.md"),
        "## 概要\n\n変更しました．\n",
    )
    .unwrap();
    let args = [
        "pr",
        "edit",
        "--repo",
        REPO,
        "--number",
        "7",
        "--title",
        "feat: renamed",
        "--body-file",
        "body.md",
    ];

    let run = harness.gh_gw(harness.dir.path(), &args).await;

    assert!(run.is_success(), "{run:?}");
    let patched = &harness.github.calls_to(&Route::patch(&pull(7)))[0].body;
    assert_eq!(
        patched,
        &json!({ "title": "feat: renamed", "body": "## 概要\n\n変更しました．\n" })
    );
}

#[tokio::test]
async fn a_pull_request_someone_else_opened_is_refused_as_not_app_authored() {
    let harness = Harness::start().await;
    stub_pull(&harness, "kaito");

    let run = harness
        .gh_gw(
            harness.dir.path(),
            &[
                "pr", "edit", "--repo", REPO, "--number", "7", "--title", "t",
            ],
        )
        .await;

    assert_eq!(run.code, 1, "{run:?}");
    assert!(run.stderr.contains("not_app_authored"), "{run:?}");
    assert!(harness.github.calls_to(&Route::patch(&pull(7))).is_empty());
}

#[tokio::test]
async fn a_pull_request_is_commented_on() {
    let harness = Harness::start().await;
    let issue = format!("/repos/{REPO}/issues/7");
    harness
        .github
        .on(Route::get(&issue), Answer::ok(&json!({ "number": 7 })));
    let created =
        json!({ "id": 901, "html_url": "https://github.com/furedea/platform/pull/7#c901" });
    let comments = Route::post(&format!("{issue}/comments"));
    harness
        .github
        .on(comments.clone(), Answer::status(201, &created));

    let run = harness
        .gh_gw(
            harness.dir.path(),
            &[
                "pr",
                "comment",
                "--repo",
                REPO,
                "--number",
                "7",
                "--body",
                "完了しました",
            ],
        )
        .await;

    assert!(run.is_success(), "{run:?}");
    assert!(run.stdout.contains("#c901"), "{run:?}");
    assert_eq!(
        harness.github.calls_to(&comments)[0].body,
        json!({ "body": "完了しました" })
    );
}

#[tokio::test]
async fn the_requested_parts_of_a_pull_request_are_read() {
    let harness = Harness::start().await;
    stub_pull(&harness, "kaito");
    let diff = Route::get(&pull(7)).accepting("diff");
    harness
        .github
        .on(diff, Answer::text("diff --git a/x b/x\n"));

    let run = harness
        .gh_gw(
            harness.dir.path(),
            &[
                "--json",
                "pr",
                "read",
                "--repo",
                REPO,
                "--number",
                "7",
                "--include",
                "diff",
            ],
        )
        .await;

    assert!(run.is_success(), "{run:?}");
    let printed: Value = serde_json::from_str(&run.stdout).unwrap();
    assert_eq!(printed["result"]["diff"], "diff --git a/x b/x\n");
    assert!(printed["result"].get("files").is_none());
}

#[tokio::test]
async fn a_pull_request_edit_with_more_than_forty_visible_lines_is_a_usage_error() {
    let harness = Harness::start().await;
    stub_pull(&harness, APP);
    let body = "行です\n".repeat(41);
    let args = [
        "pr", "edit", "--repo", REPO, "--number", "7", "--body", &body,
    ];

    let run = harness.gh_gw(harness.dir.path(), &args).await;

    assert_eq!(run.code, 2, "{run:?}");
    assert!(
        run.stderr.contains("41 visible lines") && run.stderr.contains("<details>"),
        "{run:?}"
    );
    assert!(harness.github.calls_to(&Route::patch(&pull(7))).is_empty());
}

#[tokio::test]
async fn a_pull_request_edit_marked_ready_without_a_body_is_not_length_checked() {
    let harness = Harness::start().await;
    stub_pull(&harness, APP);
    let args = ["pr", "edit", "--repo", REPO, "--number", "7", "--ready"];

    let run = harness.gh_gw(harness.dir.path(), &args).await;

    assert!(run.is_success(), "{run:?}");
}
