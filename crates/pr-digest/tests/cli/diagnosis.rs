use github_gateway_test_support::fake_github::{Answer, FakeGithub, Route};
use serde_json::{Value, json};

use super::{HEAD, OTHER, assert_read_only, checks, command, pulls, report, success};

async fn failed_check(name: &str, summary: &str, log: &str) -> (String, Value) {
    let api = FakeGithub::start().await;
    pulls(&api, &[HEAD]);
    checks(
        &api,
        HEAD,
        &(
            json!([{
                "name":name,"status":"completed","conclusion":"failure","id":80,
                "output":{"summary":summary}
            }]),
            json!([]),
        ),
    );
    api.on(
        Route::get("/repos/o/r/actions/jobs/80/logs"),
        Answer::text(log),
    );
    let data = report(&api).await;
    let diagnosis = data["pulls"][0]["checks"]["failures"][0]["diagnosis"]
        .as_str()
        .unwrap();
    (diagnosis.to_owned(), data["advisories"].clone())
}

#[tokio::test]
async fn workflow_audit_keeps_the_failure_summary() {
    let (diagnosis, ids) = failed_check(
        "gha-audit / zizmor",
        "workflow error",
        "invalid permissions",
    )
    .await;
    assert!(diagnosis.contains("workflow error"), "{diagnosis}");
    assert_eq!(ids, json!({}));
}

#[tokio::test]
async fn successful_pnpm_audit_does_not_hide_a_later_test_failure() {
    let log = "Run pnpm audit\nNo known vulnerabilities found\nRun pnpm test\nassertion failed";
    let (diagnosis, ids) = failed_check("test", "unit tests failed", log).await;
    assert!(diagnosis.contains("unit tests failed"), "{diagnosis}");
    assert_eq!(ids, json!({}));
}

#[tokio::test]
async fn incidental_advisories_in_build_logs_stay_out_of_the_index() {
    let log = "Run pnpm audit\n0 vulnerabilities found\nRun build\nfixture: GHSA-aaaa-bbbb-cccc";
    let (diagnosis, ids) = failed_check("build", "build failed", log).await;
    assert_eq!(ids, json!({}));
    assert!(diagnosis.contains("build failed"), "{diagnosis}");
}

#[tokio::test]
async fn audit_without_findings_keeps_the_failure_summary() {
    let (diagnosis, ids) = failed_check("audit", "registry unavailable", "Run pnpm audit").await;
    assert!(diagnosis.contains("registry unavailable"), "{diagnosis}");
    assert_eq!(ids, json!({}));
}

#[tokio::test]
async fn audit_indexes_valid_advisories_even_without_a_count() {
    let log = "Run pnpm audit\nPackage: widget\nGHSA-aaaa-bbbb-cccc\nGHSA-invalid";
    let (diagnosis, ids) = failed_check("audit", "audit failed", log).await;
    assert!(diagnosis.contains("widget"), "{diagnosis}");
    assert_eq!(ids, json!({"GHSA-aaaa-bbbb-cccc":[1]}));
}

#[tokio::test]
async fn audit_from_log_and_summary_shares_advisories_only_within_the_repo() {
    let api = FakeGithub::start().await;
    pulls(&api, &[HEAD, OTHER]);
    checks(
        &api,
        HEAD,
        &(
            json!([{
                "name":"pnpm audit","status":"completed","conclusion":"failure","id":7,
                "details_url":"https://github.com/o/r/actions/runs/22/job/80"
            }]),
            json!([]),
        ),
    );
    let log = "│ Package │ @org/widget │\n│ More info │ https://github.com/advisories/GHSA-aaaa-bbbb-cccc │\n2 vulnerabilities found\n";
    let extra = "GHSA-xxxx-yyyy-zzzz";
    api.on(
        Route::get("/repos/o/r/actions/jobs/80/logs"),
        Answer::text(&format!("{log}{}{extra}", " ".repeat(300_000))),
    );
    checks(
        &api,
        OTHER,
        &(
            json!([{
                "name":"ci / audit","status":"completed","conclusion":"failure",
                "output":{"summary":"Package: lodash\nGHSA-aaaa-bbbb-cccc\n1 high severity vulnerability"}
            }]),
            json!([]),
        ),
    );
    api.on_graphql_pages(
        "reviewThreads",
        &[
            super::reviews(HEAD),
            super::reviews(OTHER),
            super::reviews(HEAD),
            super::reviews(OTHER),
        ],
    );
    let data = report(&api).await;
    assert_eq!(data["advisories"]["GHSA-aaaa-bbbb-cccc"], json!([1, 2]));
    assert_eq!(data["pulls"][0]["action"], "CI失敗対応が必要");
    assert_eq!(data["pulls"][0]["checks"]["failed"], 1);
    assert!(
        data["pulls"][0]["checks"]["failures"][0]["diagnosis"]
            .as_str()
            .unwrap()
            .contains("2 件")
    );
    let md = success(command(&api).args(["--repo", "o/r"])).await;
    assert!(md.contains("@org/widget") && md.contains("lodash"), "{md}");
    assert_eq!(md.matches("GHSA-aaaa-bbbb-cccc").count(), 1);
    assert!(!md.contains(extra));
    assert_read_only(&api);
}

async fn with_now(api: &FakeGithub, now: &str) -> Value {
    let data =
        success(command(api).args(["--repo", "o/r", "--now", now, "--format", "json"])).await;
    serde_json::from_str::<Value>(&data).unwrap()["repositories"][0]["pulls"][0].clone()
}

#[tokio::test]
async fn only_renovate_comments_supply_release_times_and_the_latest_one_controls_unlock() {
    let api = FakeGithub::start().await;
    pulls(&api, &[HEAD]);
    checks(
        &api,
        HEAD,
        &(
            json!([]),
            json!([{"context":"renovate/artifacts","state":"failure","description":"lockfile error"}]),
        ),
    );
    api.on(Route::get("/repos/o/r/issues/1/comments"),Answer::ok(&json!([
        {"user":{"login":"renovate[bot]"},"body":"minimumReleaseAge\nfoo@1.2.3 was published at 2026-12-23T18:55:00Z\nbar@2.0.0 was published at 2026-12-26T17:12:00.000Z, within the minimumReleaseAge cutoff (2026-12-19T00:00:00Z)"},
        {"user":{"login":"other"},"body":"minimumReleaseAge published at 2031-01-01T00:00:00Z"}
    ])));
    let waiting = with_now(&api, "2027-01-02T17:11:59Z").await;
    assert_eq!(waiting["action"], "7日待機中");
    assert!(
        waiting["checks"]["failures"][0]["diagnosis"]
            .as_str()
            .unwrap()
            .contains("2027-01-03 02:12 JST")
    );
    assert_eq!(
        with_now(&api, "2027-01-03T02:12:00+09:00").await["action"],
        "CI失敗対応が必要"
    );
    assert_read_only(&api);
}

#[tokio::test]
async fn actions_line_prefixes_do_not_extend_an_expired_cooldown() {
    let api = FakeGithub::start().await;
    pulls(&api, &[HEAD]);
    checks(
        &api,
        HEAD,
        &(
            json!([{
                "name":"install","status":"completed","conclusion":"failure","id":80,
                "output":{"summary":"widget@2 was published at\t2026-12-23T18:55:00Z"}
            }]),
            json!([]),
        ),
    );
    api.on(
        Route::get("/repos/o/r/actions/jobs/80/logs"),
        Answer::text(
            "2027-01-02T09:20:00.0000000Z Run pnpm publish\r\n\
             2027-01-02T09:20:01.0000000Z ERR_PNPM_NO_MATURE_MATCHING_VERSION",
        ),
    );
    let pull = with_now(&api, "2027-01-02T09:21:00Z").await;
    assert_eq!(pull["action"], "CI失敗対応が必要");
    assert!(
        pull["checks"]["failures"][0]["diagnosis"]
            .as_str()
            .unwrap()
            .contains("2026-12-31 03:55 JST")
    );
}

#[tokio::test]
async fn independent_failure_is_not_hidden_by_a_cooldown() {
    let api = FakeGithub::start().await;
    pulls(&api, &[HEAD]);
    checks(
        &api,
        HEAD,
        &(
            json!([
                {"name":"install","status":"completed","conclusion":"failure","output":{
                    "text":"2027-01-02T09:20:01Z foo@2 was published at 2026-12-30T19:02:30Z, within the minimumReleaseAge cutoff (2026-12-24T12:00:00Z)"}},
                {"name":"test","status":"completed","conclusion":"failure","output":{"summary":"oops\n```\n[link](bad)"}}
            ]),
            json!([]),
        ),
    );
    let pull = with_now(&api, "2027-01-02T00:00:00Z").await;
    assert_eq!(pull["action"], "CI失敗対応が必要");
    assert!(pull.to_string().contains("2027-01-07 04:02:30 JST"));
    assert!(!pull.to_string().contains("```"));
    assert_eq!(pull["checks"]["failed"], 2);
}

#[tokio::test]
async fn renovate_can_report_release_timestamps_without_a_pnpm_error_code() {
    let api = FakeGithub::start().await;
    pulls(&api, &[HEAD]);
    checks(
        &api,
        HEAD,
        &(
            json!([]),
            json!([{"context":"renovate/artifacts","state":"failure"}]),
        ),
    );
    api.on(Route::get("/repos/o/r/issues/1/comments"),Answer::ok(&json!([
        {"user":{"login":"renovate[bot]"},"body":"Waiting for widget@2.0.0 (released 2026-12-31T09:20:00Z)"}
    ])));
    assert_eq!(
        with_now(&api, "2027-01-01T00:00:00Z").await["action"],
        "7日待機中"
    );
}
