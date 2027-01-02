use github_gateway_test_support::fake_github::{Answer, FakeGithub, Route};
use serde_json::{Value, json};

use super::{HEAD, checks, command, pulls, report};

async fn assert_incomplete(api: &FakeGithub, list: &str, total: &str) {
    let out = command(api)
        .args(["--repo", "o/r", "--format", "json"])
        .output()
        .await
        .unwrap();
    let digest: Value = serde_json::from_slice(&out.stdout).unwrap();
    let repo = &digest["repositories"][0];
    assert_eq!(out.status.code(), Some(1), "{repo}");
    assert_eq!(repo["pulls"], json!([]));
    let error = repo["errors"][0].as_str().unwrap();
    for part in ["PR #1", list, total] {
        assert!(error.contains(part), "{error}");
    }
}

#[tokio::test]
async fn truncated_check_runs_report_a_pr_error_instead_of_partial_counts() {
    let api = FakeGithub::start().await;
    pulls(&api, &[HEAD]);
    checks(&api, HEAD, &(json!([]), json!([])));
    api.on(
        Route::get(&format!("/repos/o/r/commits/{HEAD}/check-runs")),
        Answer::ok(&json!({"total_count":1500,"check_runs":[
            {"name":"lint","status":"completed","conclusion":"success"}
        ]})),
    );

    assert_incomplete(&api, "check_runs", "1500").await;
}

async fn paged_statuses(total: u64) -> FakeGithub {
    let api = FakeGithub::start().await;
    pulls(&api, &[HEAD]);
    let last = json!([{"context":"lint","state":"pending"}]);
    checks(&api, HEAD, &(json!([]), last));
    let first: Vec<_> = (0..100)
        .map(|i| json!({"context":format!("test-{i}"),"state":"success"}))
        .collect();
    api.on(
        Route::get(&format!("/repos/o/r/commits/{HEAD}/status")).with_param("page", "1"),
        Answer::ok(&json!({"total_count":total,"statuses":first})),
    );
    api
}

#[tokio::test]
async fn missing_statuses_are_detected_even_if_the_last_page_omits_the_total() {
    let api = paged_statuses(102).await;
    assert_incomplete(&api, "statuses", "102").await;
}

#[tokio::test]
async fn a_short_final_page_is_accepted_when_the_combined_count_matches() {
    let api = paged_statuses(101).await;
    let data = report(&api).await;
    let checks = &data["pulls"][0]["checks"];
    assert_eq!(checks["passed"], 100);
    assert_eq!(checks["pending"], 1);
}
