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

#[tokio::test]
async fn a_review_thread_is_answered_then_resolved() {
    let harness = Harness::start().await;
    stub_thread(&harness);
    let thread = ["--repo", REPO, "--number", "7", "--thread-id", "PRRT_1"];
    let reply_args = [
        &["review-thread", "reply"][..],
        &thread,
        &["--body", "Fixed"],
    ]
    .concat();
    let resolve_args = [&["review-thread", "resolve"][..], &thread].concat();

    let reply = harness.gh_gw(harness.dir.path(), &reply_args).await;
    let resolve = harness.gh_gw(harness.dir.path(), &resolve_args).await;

    assert!(reply.is_success(), "{reply:?}");
    assert_eq!(reply.stdout.trim(), "https://x/c555");
    assert!(resolve.is_success(), "{resolve:?}");
    assert!(resolve.stdout.contains("PRRT_1"), "{resolve:?}");
    let sent = &harness
        .github
        .graphql_calls("addPullRequestReviewThreadReply")[0]
        .body;
    assert_eq!(
        sent["variables"],
        json!({ "id": "PRRT_1", "body": "Fixed" })
    );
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
