use github_gateway_test_support::fake_github::{Answer, FakeGithub, Route};
use serde_json::json;

use super::{OTHER, PULL, checks, invoke, policy, pull, stub};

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
async fn update_next_behind_stops_after_a_failed_update_write() {
    let github = FakeGithub::start().await;
    stub(&github, &pull("docs: tidy"), "docs/a.md");
    checks(&github, None);
    github.on(
        Route::put(&format!("{PULL}/merge")),
        Answer::ok(&json!({"merged":true,"sha":OTHER})),
    );
    let mut first = pull("docs: first");
    first["number"] = json!(40);
    first["mergeable_state"] = json!("behind");
    first["head"]["sha"] = json!(OTHER);
    let mut second = pull("docs: second");
    second["number"] = json!(41);
    second["mergeable_state"] = json!("behind");
    second["head"]["sha"] = json!(OTHER);
    stub(&github, &first, "docs/b.md");
    stub(&github, &second, "docs/c.md");
    github.on(
        Route::get("/repos/org/repo/pulls")
            .with_param("base", "main")
            .with_param("state", "open"),
        Answer::ok(&json!([first, second])),
    );
    github.on(
        Route::put("/repos/org/repo/pulls/40/update-branch"),
        Answer::status(500, &json!({"message":"server error"})),
    );
    let second_update = Route::put("/repos/org/repo/pulls/41/update-branch");
    github.on(second_update.clone(), Answer::status(202, &json!({})));

    let (code, out) = invoke(&github, policy(), &["merge", "--update-next-behind"]).await;
    assert_eq!(code, 0, "{out}");
    assert_eq!(out["outcome"], "merged");
    assert_eq!(out["next_update"]["outcome"], "error");
    assert_eq!(out["next_update"]["number"], 40);
    assert!(github.calls_to(&second_update).is_empty());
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
