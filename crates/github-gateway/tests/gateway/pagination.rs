//! Lists longer than a page are read in full, and lists too long to read are refused instead of
//! being silently cut short.

use serde_json::{Value, json};

use crate::support::fake_github::{Answer, Route};
use crate::support::harness::{Harness, REPO};

fn pull() -> String {
    format!("/repos/{REPO}/pulls/7")
}

fn read_request(part: &str) -> Value {
    json!({ "op": "pr.read", "params": { "repository": REPO, "number": 7, "include": [part] } })
}

/// A page of `count` files named after `start`.
fn files(start: usize, count: usize) -> Value {
    let file = |index: usize| json!({ "filename": format!("f{index}.rs"), "status": "added", "additions": 1, "deletions": 0 });
    Value::Array((start..start + count).map(file).collect())
}

/// The route of one page of a list.
fn paged(path: &str, page: &str) -> Route {
    Route::get(path).with_param("page", page)
}

#[tokio::test]
async fn files_beyond_the_first_page_are_read() {
    let harness = Harness::start().await;
    harness
        .github
        .on(Route::get(&pull()), Answer::ok(&json!({ "number": 7 })));
    let path = format!("{}/files", pull());
    harness
        .github
        .on(paged(&path, "1"), Answer::ok(&files(0, 100)));
    harness
        .github
        .on(paged(&path, "2"), Answer::ok(&files(100, 1)));

    let reply = harness.send(&read_request("files")).await;

    assert!(reply.is_ok(), "{}", reply.json);
    assert_eq!(reply.result()["files"].as_array().unwrap().len(), 101);
    assert_eq!(reply.result()["files"][100]["path"], "f100.rs");
}

#[tokio::test]
async fn a_list_that_never_ends_is_refused_instead_of_cut_short() {
    let harness = Harness::start().await;
    harness
        .github
        .on(Route::get(&pull()), Answer::ok(&json!({ "number": 7 })));
    harness.github.on(
        Route::get(&format!("{}/files", pull())),
        Answer::ok(&files(0, 100)),
    );

    let reply = harness.send(&read_request("files")).await;

    assert_eq!(reply.code(), "github_unavailable", "{}", reply.json);
}

fn jobs(start: usize, count: usize, conclusion: &str) -> Value {
    let job = |index: usize| json!({ "id": index + 1, "name": format!("job{index}"), "status": "completed", "conclusion": conclusion });
    json!({ "jobs": (start..start + count).map(job).collect::<Vec<_>>() })
}

#[tokio::test]
async fn failed_jobs_beyond_the_first_page_have_their_logs_read() {
    let harness = Harness::start().await;
    let run = format!("/repos/{REPO}/actions/runs/77");
    harness
        .github
        .on(Route::get(&run), Answer::ok(&json!({ "id": 77 })));
    let listing = format!("{run}/jobs");
    let first = Answer::ok(&jobs(0, 100, "success"));
    let second = Answer::ok(&jobs(100, 1, "failure"));
    harness.github.on(paged(&listing, "1"), first);
    harness.github.on(paged(&listing, "2"), second);
    let log = format!("/repos/{REPO}/actions/jobs/101/logs");
    harness
        .github
        .on(Route::get(&log), Answer::text("late failure\n"));

    let reply = harness
        .send(&json!({ "op": "run.logs", "params": { "repository": REPO, "run_id": 77 } }))
        .await;

    assert!(reply.is_ok(), "{}", reply.json);
    assert_eq!(reply.result()["logs"][0]["job_name"], "job100");
}

fn thread(id: &str, comments: &[u64], has_more: bool) -> Value {
    let comment = |id: &u64| {
        json!({ "databaseId": id, "author": { "login": "kaito" }, "path": "a.rs", "line": 1,
                "body": "b", "createdAt": "2026-12-02T00:00:00Z" })
    };
    json!({ "id": id, "comments": {
        "pageInfo": { "hasNextPage": has_more, "endCursor": "c1" },
        "nodes": comments.iter().map(comment).collect::<Vec<_>>() } })
}

fn threads_page(nodes: &[Value], has_more: bool) -> Value {
    json!({ "data": { "repository": { "pullRequest": { "reviewThreads": {
        "pageInfo": { "hasNextPage": has_more, "endCursor": "t1" }, "nodes": nodes } } } } })
}

#[tokio::test]
async fn review_threads_and_comments_beyond_the_first_page_are_read() {
    let harness = Harness::start().await;
    harness
        .github
        .on(Route::get(&pull()), Answer::ok(&json!({ "number": 7 })));
    harness.github.on_graphql_pages(
        "reviewThreads",
        &[
            threads_page(&[thread("T1", &[1], true)], true),
            threads_page(&[thread("T2", &[3], false)], false),
        ],
    );
    let more = json!({ "data": { "node": { "comments": {
        "pageInfo": { "hasNextPage": false, "endCursor": null },
        "nodes": [thread("T1", &[2], false)["comments"]["nodes"][0].clone()] } } } });
    harness
        .github
        .on_graphql("comments(first: 10, after: $after)", &more);

    let reply = harness.send(&read_request("review_comments")).await;

    assert!(reply.is_ok(), "{}", reply.json);
    let thread_pages = harness.github.graphql_calls("reviewThreads");
    let comment_pages = harness
        .github
        .graphql_calls("comments(first: 10, after: $after)");
    assert_eq!(thread_pages[1].body["variables"]["after"], "t1");
    assert_eq!(comment_pages[0].body["variables"]["after"], "c1");
    let comments = reply.result()["review_comments"].as_array().unwrap();
    let ids: Vec<u64> = comments
        .iter()
        .map(|comment| comment["id"].as_u64().unwrap())
        .collect();
    let threads: Vec<&str> = comments
        .iter()
        .map(|c| c["thread_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec![1, 2, 3]);
    assert_eq!(threads, vec!["T1", "T1", "T2"]);
}

fn thread_with_comments(comments: &[Value]) -> Value {
    json!({ "id": "T1", "comments": {
        "pageInfo": { "hasNextPage": false, "endCursor": null }, "nodes": comments } })
}

#[tokio::test]
async fn a_bot_author_of_a_review_comment_is_written_as_rest_writes_it() {
    let harness = Harness::start().await;
    harness
        .github
        .on(Route::get(&pull()), Answer::ok(&json!({ "number": 7 })));
    let comment = json!({ "databaseId": 1, "author": { "login": "furedea-agent", "__typename": "Bot" },
        "path": "a.rs", "line": 1, "body": "b", "createdAt": "2026-12-02T00:00:00Z" });
    let page = threads_page(&[thread_with_comments(&[comment])], false);
    harness.github.on_graphql("reviewThreads", &page);

    let reply = harness.send(&read_request("review_comments")).await;

    assert_eq!(
        reply.result()["review_comments"][0]["author"],
        "furedea-agent[bot]"
    );
}

/// A review comment with a body of 1 MiB.
fn big_comment(id: u64) -> Value {
    json!({ "databaseId": id, "author": null, "path": "a.rs", "line": 1,
        "body": "x".repeat(1024 * 1024), "createdAt": "2026-12-02T00:00:00Z" })
}

#[tokio::test]
async fn review_comments_holding_more_text_than_a_response_may_are_refused() {
    let harness = Harness::start().await;
    harness
        .github
        .on(Route::get(&pull()), Answer::ok(&json!({ "number": 7 })));
    let comments: Vec<Value> = (1..=20).map(big_comment).collect();
    let page = threads_page(&[thread_with_comments(&comments)], false);
    harness.github.on_graphql("reviewThreads", &page);

    let reply = harness.send(&read_request("review_comments")).await;

    assert_eq!(reply.code(), "payload_too_large", "{}", reply.json);
}

#[tokio::test]
async fn a_bot_author_on_a_later_page_of_a_thread_is_written_as_rest_writes_it() {
    let harness = Harness::start().await;
    harness
        .github
        .on(Route::get(&pull()), Answer::ok(&json!({ "number": 7 })));
    let first = json!({ "databaseId": 1, "author": { "login": "kaito", "__typename": "User" },
        "path": "a.rs", "line": 1, "body": "b", "createdAt": "2026-12-02T00:00:00Z" });
    let mut paged = thread_with_comments(&[first]);
    paged["comments"]["pageInfo"] = json!({ "hasNextPage": true, "endCursor": "c1" });
    harness
        .github
        .on_graphql("reviewThreads", &threads_page(&[paged], false));
    let reply_by_the_app = json!({ "databaseId": 2, "author": { "login": "furedea-agent", "__typename": "Bot" },
        "path": "a.rs", "line": 1, "body": "b", "createdAt": "2026-12-02T00:00:00Z" });
    let more = json!({ "data": { "node": { "comments": {
        "pageInfo": { "hasNextPage": false, "endCursor": null }, "nodes": [reply_by_the_app] } } } });
    harness
        .github
        .on_graphql("comments(first: 10, after: $after)", &more);

    let reply = harness.send(&read_request("review_comments")).await;

    assert_eq!(
        reply.result()["review_comments"][1]["author"],
        "furedea-agent[bot]"
    );
}

/// Pad a full page with patch text. The Gateway counts it against the list limit,
/// but omits it from the reply, so the final response limit cannot mask a mistake.
fn file_page_of_size(bytes: usize) -> Answer {
    let mut page = files(0, 100);
    page[0]["patch"] = json!("");
    let used: usize = page
        .as_array()
        .unwrap()
        .iter()
        .map(|file| file.to_string().len())
        .sum();
    page[0]["patch"] = Value::String("x".repeat(bytes - used));
    Answer::ok(&page)
}

#[tokio::test]
async fn a_list_at_the_byte_limit_is_complete_but_one_byte_more_stops_pagination() {
    const LIMIT: usize = 32 * 1024 * 1024;
    let harness = Harness::start().await;
    harness
        .github
        .on(Route::get(&pull()), Answer::ok(&json!({"number": 7})));
    let path = format!("{}/files", pull());
    let next = paged(&path, "2");
    harness.github.on(next.clone(), Answer::ok(&json!([])));
    harness
        .github
        .on(paged(&path, "1"), file_page_of_size(LIMIT));

    let full = harness.send(&read_request("files")).await;
    assert!(full.is_ok(), "{}", full.json);
    assert_eq!(full.result()["files"].as_array().unwrap().len(), 100);
    assert_eq!(harness.github.calls_to(&next).len(), 1);

    harness
        .github
        .on(paged(&path, "1"), file_page_of_size(LIMIT + 1));
    let over = harness.send(&read_request("files")).await;
    assert_eq!(over.code(), "payload_too_large", "{}", over.json);
    assert_eq!(harness.github.calls_to(&next).len(), 1);
}

#[tokio::test]
async fn a_file_list_shorter_than_the_pull_request_s_own_count_is_refused() {
    let harness = Harness::start().await;
    let pull_json = json!({ "number": 7, "changed_files": 3001 });
    harness
        .github
        .on(Route::get(&pull()), Answer::ok(&pull_json));
    harness.github.on(
        Route::get(&format!("{}/files", pull())),
        Answer::ok(&files(0, 1)),
    );

    let reply = harness.send(&read_request("files")).await;

    assert_eq!(reply.code(), "github_unavailable", "{}", reply.json);
}

#[tokio::test]
async fn a_list_of_exactly_fifty_full_pages_is_read_in_full() {
    let harness = Harness::start().await;
    harness
        .github
        .on(Route::get(&pull()), Answer::ok(&json!({ "number": 7 })));
    let path = format!("{}/files", pull());
    harness
        .github
        .on(Route::get(&path), Answer::ok(&files(0, 100)));
    harness
        .github
        .on(paged(&path, "51"), Answer::ok(&json!([])));

    let reply = harness.send(&read_request("files")).await;

    assert!(reply.is_ok(), "{}", reply.json);
    assert_eq!(reply.result()["files"].as_array().unwrap().len(), 5000);
}

#[tokio::test]
async fn check_runs_that_github_counts_but_does_not_list_are_refused() {
    let harness = Harness::start().await;
    let head = json!({ "number": 7, "head": { "sha": "a".repeat(40) } });
    harness.github.on(Route::get(&pull()), Answer::ok(&head));
    let runs = json!({ "total_count": 1500, "check_runs": [
        { "name": "lint", "status": "completed", "conclusion": "success" }] });
    let path = format!("/repos/{REPO}/commits/{}/check-runs", "a".repeat(40));
    harness.github.on(Route::get(&path), Answer::ok(&runs));

    let reply = harness.send(&read_request("checks")).await;

    assert_eq!(reply.code(), "github_unavailable", "{}", reply.json);
}

#[tokio::test]
async fn review_threads_are_refused_before_the_101st_call() {
    let harness = Harness::start().await;
    harness
        .github
        .on(Route::get(&pull()), Answer::ok(&json!({ "number": 7 })));
    let mut pages = vec![threads_page(&[thread("T", &[1], false)], true); 100];
    // A missing call limit must finish with the wrong result instead of paging forever.
    pages.push(threads_page(&[], false));
    harness.github.on_graphql_pages("reviewThreads", &pages);

    let reply = harness.send(&read_request("review_comments")).await;

    assert_eq!(reply.code(), "github_unavailable", "{}", reply.json);
    assert_eq!(harness.github.graphql_calls("reviewThreads").len(), 100);
}

#[tokio::test]
async fn logs_of_a_run_with_very_many_failed_jobs_cost_a_bounded_number_of_calls() {
    let harness = Harness::start().await;
    let run = format!("/repos/{REPO}/actions/runs/77");
    harness
        .github
        .on(Route::get(&run), Answer::ok(&json!({ "id": 77 })));
    let listing = format!("{run}/jobs");
    harness
        .github
        .on(paged(&listing, "1"), Answer::ok(&jobs(0, 100, "failure")));
    harness
        .github
        .on(paged(&listing, "2"), Answer::ok(&jobs(100, 20, "failure")));
    let log_route = |id: u64| Route::get(&format!("/repos/{REPO}/actions/jobs/{id}/logs"));
    (1..=120).for_each(|id| harness.github.on(log_route(id), Answer::text("x")));

    let reply = harness
        .send(&json!({ "op": "run.logs", "params": { "repository": REPO, "run_id": 77 } }))
        .await;

    assert_eq!(reply.result()["logs"].as_array().unwrap().len(), 120);
    let fetched = harness
        .github
        .calls()
        .iter()
        .filter(|call| call.path.ends_with("/logs"))
        .count();
    assert!(fetched <= 100, "{fetched}");
}
