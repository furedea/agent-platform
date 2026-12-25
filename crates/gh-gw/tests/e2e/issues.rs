//! `gh-gw issue create`, `issue edit`, `issue comment`, and `comment edit`.

use serde_json::json;

use crate::support::fake_github::{Answer, Route};
use crate::support::harness::{APP, Harness, REPO};

fn issue(number: u64) -> String {
    format!("/repos/{REPO}/issues/{number}")
}

/// Makes GitHub report Issue `number` with database ID `id`.
fn stub_issue(harness: &Harness, number: u64, id: u64) {
    let body = json!({ "number": number, "id": id,
        "html_url": format!("https://github.com/{REPO}/issues/{number}") });
    harness
        .github
        .on(Route::get(&issue(number)), Answer::ok(&body));
    harness
        .github
        .on(Route::patch(&issue(number)), Answer::ok(&body));
}

#[tokio::test]
async fn an_issue_is_opened_with_labels_under_its_parent() {
    let harness = Harness::start().await;
    let created = json!({ "number": 30, "id": 5001,
        "html_url": "https://github.com/furedea/platform/issues/30" });
    let issues = Route::post(&format!("/repos/{REPO}/issues"));
    harness
        .github
        .on(issues.clone(), Answer::status(201, &created));
    let link = Route::post(&format!("{}/sub_issues", issue(3)));
    harness
        .github
        .on(link.clone(), Answer::status(201, &json!({})));
    let args = [
        "issue",
        "create",
        "--repo",
        REPO,
        "--title",
        "新機能の追加",
        "--body",
        "詳細です",
        "--label",
        "bug",
        "--label",
        "agent",
        "--parent",
        "3",
    ];

    let run = harness.gh_gw(harness.dir.path(), &args).await;

    assert!(run.is_success(), "{run:?}");
    assert_eq!(
        run.stdout.trim(),
        "https://github.com/furedea/platform/issues/30"
    );
    let sent = &harness.github.calls_to(&issues)[0].body;
    assert_eq!(sent["title"], "新機能の追加");
    assert_eq!(sent["labels"], json!(["bug", "agent"]));
    assert_eq!(
        harness.github.calls_to(&link)[0].body,
        json!({ "sub_issue_id": 5001 })
    );
}

#[tokio::test]
async fn an_issue_can_be_renamed_in_japanese() {
    let harness = Harness::start().await;
    stub_issue(&harness, 4, 4004);
    let args = [
        "issue",
        "edit",
        "--repo",
        REPO,
        "--number",
        "4",
        "--title",
        "新しい題名",
    ];

    let run = harness.gh_gw(harness.dir.path(), &args).await;

    assert!(run.is_success(), "{run:?}");
    let patched = &harness.github.calls_to(&Route::patch(&issue(4)))[0].body;
    assert_eq!(patched, &json!({ "title": "新しい題名" }));
}

#[tokio::test]
async fn an_issue_is_edited_in_only_the_given_fields() {
    let harness = Harness::start().await;
    stub_issue(&harness, 4, 4004);
    let add = Route::post(&format!("{}/labels", issue(4)));
    harness.github.on(add.clone(), Answer::ok(&json!([])));
    let remove = Route::delete(&format!("{}/labels/old", issue(4)));
    harness.github.on(remove.clone(), Answer::ok(&json!([])));
    let args = [
        "issue",
        "edit",
        "--repo",
        REPO,
        "--number",
        "4",
        "--body",
        "新しい本文です",
        "--add-label",
        "bug",
        "--remove-label",
        "old",
    ];

    let run = harness.gh_gw(harness.dir.path(), &args).await;

    assert!(run.is_success(), "{run:?}");
    let patched = &harness.github.calls_to(&Route::patch(&issue(4)))[0].body;
    assert_eq!(patched, &json!({ "body": "新しい本文です" }));
    assert_eq!(
        harness.github.calls_to(&add)[0].body,
        json!({ "labels": ["bug"] })
    );
    assert_eq!(harness.github.calls_to(&remove).len(), 1);
}

#[tokio::test]
async fn a_pull_request_number_is_refused_by_issue_edit_as_not_found() {
    let harness = Harness::start().await;
    let pull = json!({ "number": 4, "id": 1, "pull_request": { "url": "https://x" },
        "html_url": "https://x" });
    harness.github.on(Route::get(&issue(4)), Answer::ok(&pull));

    let run = harness
        .gh_gw(
            harness.dir.path(),
            &[
                "issue", "edit", "--repo", REPO, "--number", "4", "--title", "t",
            ],
        )
        .await;

    assert_eq!(run.code, 1, "{run:?}");
    assert!(run.stderr.contains("not_found"), "{run:?}");
}

#[tokio::test]
async fn an_issue_is_commented_on_with_a_body_from_a_file() {
    let harness = Harness::start().await;
    harness
        .github
        .on(Route::get(&issue(5)), Answer::ok(&json!({ "number": 5 })));
    let created =
        json!({ "id": 902, "html_url": "https://github.com/furedea/platform/issues/5#c902" });
    let comments = Route::post(&format!("{}/comments", issue(5)));
    harness
        .github
        .on(comments.clone(), Answer::status(201, &created));
    std::fs::write(harness.dir.path().join("plan.md"), "Plan updated").unwrap();
    let args = [
        "issue",
        "comment",
        "--repo",
        REPO,
        "--number",
        "5",
        "--body-file",
        "plan.md",
    ];

    let run = harness.gh_gw(harness.dir.path(), &args).await;

    assert!(run.is_success(), "{run:?}");
    assert_eq!(
        harness.github.calls_to(&comments)[0].body,
        json!({ "body": "Plan updated" })
    );
}

#[tokio::test]
async fn a_comment_the_app_wrote_is_edited() {
    let harness = Harness::start().await;
    let path = format!("/repos/{REPO}/issues/comments/901");
    let comment = json!({ "id": 901, "user": { "login": APP },
        "html_url": "https://github.com/furedea/platform/issues/5#c901" });
    harness.github.on(Route::get(&path), Answer::ok(&comment));
    harness.github.on(Route::patch(&path), Answer::ok(&comment));

    let run = harness
        .gh_gw(
            harness.dir.path(),
            &[
                "comment",
                "edit",
                "--repo",
                REPO,
                "--comment-id",
                "901",
                "--body",
                "Corrected",
            ],
        )
        .await;

    assert!(run.is_success(), "{run:?}");
    assert!(run.stdout.contains("#c901"), "{run:?}");
    assert_eq!(
        harness.github.calls_to(&Route::patch(&path))[0].body,
        json!({ "body": "Corrected" })
    );
}

#[tokio::test]
async fn an_issue_body_may_have_more_than_forty_visible_lines() {
    let harness = Harness::start().await;
    let created = json!({ "number": 31, "id": 5002,
        "html_url": format!("https://github.com/{REPO}/issues/31") });
    let issues = Route::post(&format!("/repos/{REPO}/issues"));
    harness.github.on(issues, Answer::status(201, &created));
    let body = "行です\n".repeat(50);
    let args = [
        "issue",
        "create",
        "--repo",
        REPO,
        "--title",
        "feat: long issue",
        "--body",
        &body,
    ];

    let run = harness.gh_gw(harness.dir.path(), &args).await;

    assert!(run.is_success(), "{run:?}");
}

#[tokio::test]
async fn without_owner_verification_the_issue_survives_a_refused_dispatch() {
    let harness = Harness::start().await;
    let url = format!("https://github.com/{REPO}/issues/4");
    let create = Route::post(&format!("/repos/{REPO}/issues"));
    harness.github.on(
        create.clone(),
        Answer::status(201, &json!({"number":4,"html_url":url})),
    );
    stub_issue(&harness, 4, 4004);
    let args = [
        "issue",
        "create",
        "--repo",
        REPO,
        "--title",
        "work",
        "--body",
        "詳細です",
        "--json",
    ];
    let dir = harness.dir.path();
    let mut forbidden = args.to_vec();
    forbidden.extend(["--label", " Agent:Run "]);
    let refused = harness.gh_gw(dir, &forbidden).await;
    assert_eq!(refused.code, 1, "{refused:?}");
    assert!(
        refused.stdout.contains("agent_run_on_create"),
        "{refused:?}"
    );
    let opened = harness.gh_gw(dir, &args).await;
    assert!(opened.is_success(), "{opened:?}");
    let reply: serde_json::Value = serde_json::from_str(&opened.stdout).unwrap();
    assert_eq!(reply["result"], json!({"number":4,"url":url}));
    let mixed = [
        "issue",
        "edit",
        "--repo",
        REPO,
        "--number",
        "4",
        "--add-label",
        "agent:run",
        "--title",
        "changed",
    ];
    let mixed_refused = harness.gh_gw(dir, &mixed).await;
    assert_eq!(mixed_refused.code, 1, "{mixed_refused:?}");
    assert!(
        mixed_refused.stderr.contains("invalid_request"),
        "{mixed_refused:?}"
    );
    let label_only = [
        "issue",
        "edit",
        "--repo",
        REPO,
        "--number",
        "4",
        "--add-label",
        "agent:run",
    ];
    let denied = harness.gh_gw(dir, &label_only).await;
    assert_eq!(denied.code, 1, "{denied:?}");
    assert!(denied.stderr.contains("owner_not_verified"), "{denied:?}");
    assert_eq!(harness.github.calls_to(&create).len(), 1);
    assert_eq!(
        harness
            .github
            .calls()
            .iter()
            .filter(|call| call.method != "GET")
            .count(),
        1
    );
}
