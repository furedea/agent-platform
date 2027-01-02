use std::fs;
use std::os::unix::fs::PermissionsExt;

use github_gateway_test_support::fake_github::{Answer, FakeGithub, Route};
use serde_json::json;

use super::{command, stub_empty, success};

#[tokio::test]
async fn blank_token_falls_through_to_github_token_then_trimmed_gh_output() {
    let api = FakeGithub::start().await;
    stub_empty(&api, "o/r");
    let dir = tempfile::tempdir().unwrap();
    let gh = dir.path().join("gh");
    fs::write(
        &gh,
        "#!/bin/sh\n[ \"$*\" = 'auth token' ] || exit 1\nprintf '  gh-secret  \\n'\n",
    )
    .unwrap();
    fs::set_permissions(&gh, fs::Permissions::from_mode(0o700)).unwrap();
    let mut cmd = command(&api);
    cmd.args(["--repo", "o/r"])
        .env("PATH", dir.path())
        .env("GH_TOKEN", " ");
    success(&mut cmd).await;
    assert!(
        api.calls()
            .iter()
            .all(|c| c.authorization.as_deref() == Some("Bearer fallback"))
    );
    let output = success(cmd.env_remove("GITHUB_TOKEN")).await;
    assert!(!output.contains("gh-secret"));
    assert_eq!(
        api.calls().last().unwrap().authorization.as_deref(),
        Some("Bearer gh-secret")
    );
    fs::write(gh, "#!/bin/sh\necho gh-secret\nexit 1\n").unwrap();
    let out = cmd.output().await.unwrap();
    assert!(!out.status.success());
    assert!(!String::from_utf8_lossy(&out.stderr).contains("gh-secret"));
}

#[tokio::test]
async fn redirects_cannot_receive_the_token_or_turn_total_failure_into_an_empty_digest() {
    let api = FakeGithub::start().await;
    let other = FakeGithub::start().await;
    stub_empty(&api, "o/r");
    api.on(
        Route::get("/repos/o/r/pulls"),
        Answer::moved_to(&other.url()),
    );
    let mut cmd = command(&api);
    cmd.args(["--repo", "o/r", "--api-base", &api.url()])
        .env("PR_DIGEST_API_BASE", other.url());
    let out = cmd.output().await.unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stdout).contains("301"));
    assert!(!String::from_utf8_lossy(&out.stdout).contains("要対応 PR はありません"));
    assert!(other.calls().is_empty());
    api.on(Route::get("/repos/o/r/pulls"), Answer::ok(&json!([])));
    cmd.arg("--repo").arg("o/../evil");
    assert!(!cmd.output().await.unwrap().status.success());
    assert_eq!(api.calls_to(&Route::get("/repos/o/r/pulls")).len(), 1);
}
