//! `gh-gw review-thread reply` and `review-thread resolve`.

use serde_json::json;

use crate::support::harness::{Harness, REPO};

/// Makes GitHub say thread `PRRT_1` is on pull request 7 of [`REPO`], opened by the App, and
/// answer the reply and resolve mutations.
fn stub_thread(harness: &Harness) {
    let pull = json!({ "number": 7, "author": { "login": "furedea-agent", "__typename": "Bot" },
        "repository": { "nameWithOwner": REPO } });
    let node =
        json!({ "__typename": "PullRequestReviewThread", "id": "PRRT_1", "pullRequest": pull });
    harness
        .github
        .on_graphql("__typename", &json!({ "data": { "node": node } }));
    harness.github.on_graphql("addPullRequestReviewThreadReply", &json!({ "data": {
        "addPullRequestReviewThreadReply": { "comment": { "databaseId": 555, "url": "https://x/c555" } },
    } }));
    harness.github.on_graphql(
        "resolveReviewThread",
        &json!({ "data": {
        "resolveReviewThread": { "thread": { "id": "PRRT_1" } },
    } }),
    );
}

/// The arguments that name thread `PRRT_1` on pull request 7.
const THREAD: [&str; 6] = ["--repo", REPO, "--number", "7", "--thread-id", "PRRT_1"];

#[tokio::test]
async fn a_review_thread_is_answered_and_the_reply_url_printed() {
    let harness = Harness::start().await;
    stub_thread(&harness);
    let args = [
        &["review-thread", "reply"][..],
        &THREAD,
        &["--body", "Fixed"],
    ]
    .concat();

    let reply = harness.gh_gw(harness.dir.path(), &args).await;

    assert!(reply.is_success(), "{reply:?}");
    assert_eq!(reply.stdout.trim(), "https://x/c555");
    let sent = &harness
        .github
        .graphql_calls("addPullRequestReviewThreadReply")[0]
        .body;
    assert_eq!(
        sent["variables"],
        json!({ "id": "PRRT_1", "body": "Fixed" })
    );
}

#[tokio::test]
async fn a_review_thread_is_resolved() {
    let harness = Harness::start().await;
    stub_thread(&harness);
    let args = [&["review-thread", "resolve"][..], &THREAD].concat();

    let resolve = harness.gh_gw(harness.dir.path(), &args).await;

    assert!(resolve.is_success(), "{resolve:?}");
    assert!(resolve.stdout.contains("PRRT_1"), "{resolve:?}");
    assert_eq!(harness.github.graphql_calls("resolveReviewThread").len(), 1);
}

#[tokio::test]
async fn a_thread_that_does_not_exist_is_refused_as_not_found() {
    let harness = Harness::start().await;
    harness
        .github
        .on_graphql("__typename", &json!({ "data": { "node": null } }));

    let run = harness
        .gh_gw(
            harness.dir.path(),
            &[
                "review-thread",
                "resolve",
                "--repo",
                REPO,
                "--number",
                "7",
                "--thread-id",
                "PRRT_9",
            ],
        )
        .await;

    assert_eq!(run.code, 1, "{run:?}");
    assert!(run.stderr.contains("not_found"), "{run:?}");
}
