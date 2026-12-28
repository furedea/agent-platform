//! Stateful tests of the standalone CI entry point against the local GitHub server.

use std::process::Command;

use github_gateway::{AutoMergeAction, AutoMergeRequest, run_auto_merge};
use serde_json::{Value, json};

use crate::auto_merge::support::*;
use crate::support::fake_github::{Answer, Route};
use crate::support::harness::{Harness, REPO, TOKEN};

const SIBLING_HEAD: &str = "3333333333333333333333333333333333333333";
const MERGE_AND_UPDATE: AutoMergeAction = AutoMergeAction::Merge {
    update_next_behind: true,
};

// Exercise the public entry point without changing the environment of parallel tests
// or sending the developer's real GITHUB_TOKEN to the fake server.
macro_rules! ci_test {
    ($name:ident, $body:block) => {
        #[tokio::test]
        async fn $name() {
            if std::env::var("GITHUB_TOKEN").as_deref() != Ok(TOKEN) {
                run_with_test_token(concat!("auto_merge_ci::", stringify!($name)));
                return;
            }
            $body
        }
    };
}

fn run_with_test_token(test: &str) {
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test])
        .env("GITHUB_TOKEN", TOKEN)
        .output()
        .unwrap();
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "{output:?}"
    );
}

fn ci_request(harness: &Harness) -> AutoMergeRequest {
    AutoMergeRequest {
        api_url: harness.github.url(),
        target: serde_json::from_value(request()["params"].clone()).unwrap(),
        policy: serde_json::from_value(json!({
            "enabled": true,
            "allowed_pr_types": ALL_KINDS,
        }))
        .unwrap(),
    }
}

fn list_route() -> Route {
    Route::get(&format!("/repos/{REPO}/pulls"))
        .with_param("base", "main")
        .with_param("state", "open")
}

ci_test!(evaluate_and_explicit_dry_run_each_suppress_writes, {
    for (action, dry_run) in [(AutoMergeAction::Evaluate, false), (MERGE_AND_UPDATE, true)] {
        let harness = docs_harness("clean").await;
        let mut request = ci_request(&harness);
        request.target.dry_run = dry_run;

        let report = run_auto_merge(&request, action).await.unwrap();

        assert_eq!(report["verdict"], "eligible");
        assert_eq!(report["head_sha"], HEAD_SHA);
        assert_eq!(report["kind"], "docs");
        assert_eq!(report["reasons"], json!([]));
        assert_no_merge_call(&harness);
        assert_no_update_branch_call(&harness);
        assert!(harness.github.calls_to(&list_route()).is_empty());
    }
});

fn sibling(number: u64, state: &str) -> Value {
    let mut pull = pull_metadata("docs: follow up", state);
    pull["number"] = json!(number);
    pull["head"]["sha"] = json!(SIBLING_HEAD);
    pull
}

fn sibling_path(number: u64) -> String {
    format!("/repos/{REPO}/pulls/{number}")
}

fn update_route(number: u64) -> Route {
    Route::put(&format!("{}/update-branch", sibling_path(number)))
}

fn stub_sibling(harness: &Harness, pull: &Value) {
    let path = sibling_path(pull["number"].as_u64().unwrap());
    harness.github.on(Route::get(&path), Answer::ok(pull));
    harness.github.on(
        Route::get(&format!("{path}/files")),
        Answer::ok(&files_list(&[("docs/guide.md", "modified", "", 1, 0)])),
    );
    harness
        .github
        .on(Route::get(&path).accepting("diff"), Answer::text(DOCS_DIFF));
}

async fn merge_and_update(harness: &Harness, candidates: &[Value]) -> Value {
    stub_merge_success(harness, MERGE_SHA);
    harness
        .github
        .on(list_route(), Answer::ok(&json!(candidates)));

    let report = run_auto_merge(&ci_request(harness), MERGE_AND_UPDATE)
        .await
        .unwrap();

    assert_eq!(report["outcome"], "merged", "{report}");
    assert_eq!(report["merge_sha"], MERGE_SHA);
    report
}

ci_test!(only_another_non_draft_on_the_merged_base_can_be_updated, {
    let harness = docs_harness("clean").await;
    let mut draft = sibling(8, "behind");
    draft["draft"] = json!(true);
    let mut other_base = sibling(9, "behind");
    other_base["base"]["ref"] = json!("release");
    let mut behind = sibling(10, "behind");
    behind["base"]["sha"] = json!(MERGE_SHA);
    stub_sibling(&harness, &behind);
    harness
        .github
        .on(update_route(10), Answer::status(202, &json!({})));

    let report = merge_and_update(
        &harness,
        &[
            sibling(7, "behind"),
            draft,
            other_base,
            behind,
            sibling(11, "behind"),
        ],
    )
    .await;

    assert_eq!(report["updated_pr"], 10);
    assert_eq!(
        report["next_update"],
        json!({
            "outcome":"updated", "updated_pr":10, "head_sha":SIBLING_HEAD
        })
    );
    let calls = harness.github.calls();
    let merged = calls
        .iter()
        .position(|call| call.path == merge_path())
        .unwrap();
    for skipped in [7, 8, 9, 11] {
        let path = sibling_path(skipped);
        assert!(
            calls[merged + 1..].iter().all(|call| call.path != path),
            "{path}"
        );
    }
    let writes = harness.github.calls_to(&update_route(10));
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].body, json!({"expected_head_sha": SIBLING_HEAD}));
});

ci_test!(skip_ineligible_siblings_before_reading_their_diffs, {
    let harness = docs_harness("clean").await;
    let mut retargeted = sibling(8, "behind");
    retargeted["base"]["ref"] = json!("other");
    let mut renovate = sibling(9, "behind");
    renovate["user"] = json!({"login":"renovate[bot]", "type":"Bot"});
    let mut current = sibling(12, "unknown");
    current["base"]["sha"] = json!(MERGE_SHA);
    let mut blocked = sibling(13, "behind");
    blocked["title"] = json!("feat: change behaviour");
    let candidates = [
        sibling(8, "behind"),
        renovate,
        sibling(10, "dirty"),
        sibling(11, "draft"),
        current,
        blocked,
        sibling(14, "unknown"),
    ];
    for pull in &candidates {
        stub_sibling(&harness, pull);
    }
    stub_sibling(&harness, &retargeted);
    harness
        .github
        .on(update_route(14), Answer::status(202, &json!({})));

    let report = merge_and_update(&harness, &candidates).await;

    assert_eq!(report["updated_pr"], 14, "{report}");
    for number in 8..=12 {
        let files = Route::get(&format!("{}/files", sibling_path(number)));
        assert!(harness.github.calls_to(&files).is_empty(), "#{number}");
    }
});

ci_test!(a_sibling_must_still_be_eligible_and_behind_on_refresh, {
    for (field, value) in [
        ("/head/sha", json!(HEAD_SHA)),
        ("/title", json!("docs: changed")),
        ("/mergeable_state", json!("dirty")),
    ] {
        let harness = docs_harness("clean").await;
        let original = sibling(8, "behind");
        stub_sibling(&harness, &original);
        let mut refreshed = original.clone();
        *refreshed.pointer_mut(field).unwrap() = value;
        let github = harness.github.clone();
        harness.github.on(
            Route::get(&sibling_path(8)).accepting("diff"),
            Answer::text(DOCS_DIFF).then(move || {
                github.on(Route::get(&sibling_path(8)), Answer::ok(&refreshed));
            }),
        );

        let report = merge_and_update(&harness, &[original]).await;

        assert_eq!(
            report["next_update"]["outcome"], "none",
            "{field}: {report}"
        );
        assert_eq!(report.get("updated_pr"), Some(&Value::Null));
        assert_no_update_branch_call(&harness);
    }
});

ci_test!(a_conflict_does_not_report_the_sibling_as_updated, {
    let harness = docs_harness("clean").await;
    let mut stale = sibling(8, "unknown");
    stale["mergeable_state"] = Value::Null;
    stub_sibling(&harness, &stale);
    harness
        .github
        .on(update_route(8), Answer::status(409, &json!({})));

    let report = merge_and_update(&harness, &[stale]).await;

    assert_eq!(harness.github.calls_to(&update_route(8)).len(), 1);
    assert_eq!(report.get("updated_pr"), Some(&Value::Null));
    assert_eq!(report["next_update"]["outcome"], "blocked");
    assert_eq!(report["next_update"]["number"], 8);
});

ci_test!(keep_the_first_read_error_when_no_sibling_can_be_updated, {
    let harness = docs_harness("clean").await;
    for (number, status) in [(8, 404), (9, 503)] {
        harness.github.on(
            Route::get(&sibling_path(number)),
            Answer::status(status, &json!({})),
        );
    }

    let report = merge_and_update(&harness, &[sibling(8, "behind"), sibling(9, "behind")]).await;

    assert_eq!(
        harness.github.calls_to(&Route::get(&sibling_path(9))).len(),
        1
    );
    assert_eq!(report.get("updated_pr"), Some(&Value::Null));
    assert_eq!(
        report["next_update"],
        json!({
            "outcome":"error", "number":8, "cause":"Gateway(NotFound)"
        })
    );
    assert_no_update_branch_call(&harness);
});

ci_test!(
    a_failed_write_supersedes_read_errors_and_stops_the_search,
    {
        let harness = docs_harness("clean").await;
        harness.github.on(
            Route::get(&sibling_path(8)),
            Answer::status(404, &json!({})),
        );
        let eligible = sibling(9, "behind");
        stub_sibling(&harness, &eligible);
        harness
            .github
            .on(update_route(9), Answer::status(503, &json!({})));

        let report = merge_and_update(
            &harness,
            &[sibling(8, "behind"), eligible, sibling(10, "behind")],
        )
        .await;

        assert_eq!(report.get("updated_pr"), Some(&Value::Null));
        assert_eq!(
            report["next_update"],
            json!({
                "outcome":"error", "number":9, "cause":"Gateway(GithubUnavailable)"
            })
        );
        assert_eq!(harness.github.calls_to(&update_route(9)).len(), 1);
        assert!(
            harness
                .github
                .calls_to(&Route::get(&sibling_path(10)))
                .is_empty()
        );
    }
);
