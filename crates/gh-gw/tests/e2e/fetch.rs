//! `gh-gw repo fetch`: branches arrive as a bundle and land in the remote-tracking refs.

use serde_json::Value;

use crate::support::git_fixture::git;
use crate::support::harness::{Harness, REPO, with_repository};

/// An empty repository, as an agent with no clone yet would have.
fn empty_repository(harness: &Harness) -> std::path::PathBuf {
    let dir = harness.dir.path().join("fresh");
    std::fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "--quiet"]);
    dir
}

#[tokio::test]
async fn the_default_branch_is_fetched_into_its_remote_tracking_ref() {
    let (harness, _work) = with_repository().await;
    let main = harness.remotes.tip(REPO, "main").unwrap();
    let fresh = empty_repository(&harness);

    let run = harness
        .gh_gw(&fresh, &["repo", "fetch", "--repo", REPO])
        .await;

    assert!(run.is_success(), "{run:?}");
    assert_eq!(
        git(&fresh, &["rev-parse", "refs/remotes/origin/main"]),
        main
    );
    assert!(run.stdout.contains(&main), "{run:?}");
}

#[tokio::test]
async fn named_branches_are_fetched_into_the_named_remote() {
    let (harness, work) = with_repository().await;
    work.branch_from("feat/other", "main");
    let other = work.commit("a.txt", "one\n");
    work.push_directly("feat/other");
    let fresh = empty_repository(&harness);
    let args = [
        "repo",
        "fetch",
        "--repo",
        REPO,
        "--branch",
        "main",
        "--branch",
        "feat/other",
        "--remote",
        "upstream",
    ];

    let run = harness.gh_gw(&fresh, &args).await;

    assert!(run.is_success(), "{run:?}");
    assert_eq!(
        git(&fresh, &["rev-parse", "refs/remotes/upstream/feat/other"]),
        other
    );
}

#[tokio::test]
async fn json_output_names_the_fetched_tips_without_the_bundle() {
    let (harness, _work) = with_repository().await;
    let main = harness.remotes.tip(REPO, "main").unwrap();
    let fresh = empty_repository(&harness);

    let run = harness
        .gh_gw(&fresh, &["--json", "repo", "fetch", "--repo", REPO])
        .await;

    assert!(run.is_success(), "{run:?}");
    let printed: Value = serde_json::from_str(&run.stdout).unwrap();
    assert_eq!(printed["op"], "repo.fetch");
    assert_eq!(printed["result"]["refs"][0]["branch"], "main");
    assert_eq!(printed["result"]["refs"][0]["oid"], main.as_str());
    assert!(printed["result"].get("bundle").is_none());
}

#[tokio::test]
async fn a_branch_that_does_not_exist_is_refused_as_not_found() {
    let (harness, _work) = with_repository().await;
    let fresh = empty_repository(&harness);

    let run = harness
        .gh_gw(
            &fresh,
            &["repo", "fetch", "--repo", REPO, "--branch", "feat/missing"],
        )
        .await;

    assert_eq!(run.code, 1, "{run:?}");
    assert!(run.stderr.contains("not_found"), "{run:?}");
}

#[tokio::test]
async fn a_fetch_imports_only_the_bundle_and_never_fetches_submodules() {
    let (harness, _work) = with_repository().await;
    let fresh = empty_repository(&harness);
    let library = harness.dir.path().join("library");
    std::fs::create_dir_all(&library).unwrap();
    git(&library, &["init", "--quiet"]);
    git(
        &library,
        &["commit", "--quiet", "--allow-empty", "-m", "library"],
    );
    let source = library.to_string_lossy();
    let add = [
        "-c",
        "protocol.file.allow=always",
        "submodule",
        "add",
        "--quiet",
    ];
    git(&fresh, &[&add[..], &[source.as_ref(), "library"]].concat());
    git(
        &fresh.join("library"),
        &["remote", "set-url", "origin", "/nonexistent/library.git"],
    );
    git(&fresh, &["config", "fetch.recurseSubmodules", "true"]);

    let run = harness
        .gh_gw(&fresh, &["repo", "fetch", "--repo", REPO])
        .await;

    assert!(run.is_success(), "{run:?}");
}

/// Makes git rewrite every URL under the repository's git directory, where the fetched bundle is
/// stored, to a remote that does not exist.
fn rewrite_urls_under_the_git_dir(repository: &std::path::Path) {
    let git_dir = git(repository, &["rev-parse", "--absolute-git-dir"]);
    let rewrite = "url./nonexistent/rewritten/.insteadOf";
    git(repository, &["config", rewrite, &git_dir]);
}

#[tokio::test]
async fn a_fetch_imports_the_bundle_whatever_url_rewrites_the_repository_configures() {
    let (harness, _work) = with_repository().await;
    let main = harness.remotes.tip(REPO, "main").unwrap();
    let fresh = empty_repository(&harness);
    rewrite_urls_under_the_git_dir(&fresh);

    let run = harness
        .gh_gw(&fresh, &["repo", "fetch", "--repo", REPO])
        .await;

    assert!(run.is_success(), "{run:?}");
    assert_eq!(
        git(&fresh, &["rev-parse", "refs/remotes/origin/main"]),
        main
    );
}
