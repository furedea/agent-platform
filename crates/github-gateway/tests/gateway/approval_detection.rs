//! Which pushes wait for the owner's step-up approval (furedea/agent-platform#13, plan point 1):
//! every new commit that adds, changes, deletes, renames, or changes the mode or type of a path
//! under `.github/workflows/`, and nothing else.

use crate::support::harness::{Harness, REPO, Reply};
use crate::support::scenario::{
    BRANCH, absent, at, feature_commit, push_request, with_repository, with_step_up_repository,
};

const WORKFLOW: &str = ".github/workflows/ci.yml";
const CI: &str = "on: push\njobs: {}\n";

fn assert_prompted(harness: &Harness, reply: &Reply, paths: &[&str]) {
    assert_eq!(reply.code(), "owner_not_verified", "{}", reply.json);
    let prompts = harness.owner.prompts();
    assert_eq!(prompts.len(), 1);
    assert!(
        paths.iter().all(|path| prompts[0].contains(path)),
        "{prompts:?}"
    );
    assert!(harness.mint_runs().is_empty());
}

#[tokio::test]
async fn a_push_that_changes_no_workflow_file_is_pushed_at_once() {
    let (harness, work) = with_step_up_repository().await;
    let prepared = feature_commit(&work, ".github/dependabot.yml", "version: 2\n");

    let reply = harness
        .send(&push_request(&prepared, BRANCH, &absent()))
        .await;

    assert_eq!(reply.result()["outcome"], "pushed", "{}", reply.json);
    assert_eq!(harness.remotes.tip(REPO, BRANCH), Some(prepared.new_oid));
    assert!(harness.owner.prompts().is_empty());
    assert!(harness.mint_runs().is_empty());
}

#[tokio::test]
async fn without_a_step_up_issuer_a_workflow_push_is_refused() {
    let (harness, work) = with_repository().await;
    let prepared = feature_commit(&work, WORKFLOW, CI);

    let reply = harness
        .send(&push_request(&prepared, BRANCH, &absent()))
        .await;

    assert_eq!(reply.code(), "step_up_unavailable", "{}", reply.json);
    assert_eq!(harness.remotes.tip(REPO, BRANCH), None);
    assert!(harness.owner.prompts().is_empty());
}

#[tokio::test]
async fn a_workflow_change_that_a_later_commit_reverts_still_needs_the_owner() {
    let (harness, work) = with_step_up_repository().await;
    harness.owner.refuse();
    feature_commit(&work, WORKFLOW, CI);
    work.git(&["rm", "--quiet", WORKFLOW]);
    work.commit_staged("revert");
    let prepared = work.prepare(&format!("main..{BRANCH}"), BRANCH);

    let reply = harness
        .send(&push_request(&prepared, BRANCH, &absent()))
        .await;

    assert_prompted(&harness, &reply, &[WORKFLOW]);
}

/// A branch of a repository whose `main` already holds [`WORKFLOW`], pushed by the App.
async fn branch_over_a_workflow(
    harness: &crate::support::harness::Harness,
    work: &github_gateway_test_support::git_fixture::Work,
) -> String {
    work.commit(WORKFLOW, CI);
    work.git(&["push", "--quiet", "origin", "main"]);
    let base = feature_commit(work, "notes.txt", "base\n");
    let reply = harness.send(&push_request(&base, BRANCH, &absent())).await;
    assert_eq!(reply.result()["outcome"], "pushed", "{}", reply.json);
    base.new_oid
}

async fn push_on_top(
    harness: &crate::support::harness::Harness,
    work: &github_gateway_test_support::git_fixture::Work,
    base: &str,
) -> Reply {
    harness.owner.refuse();
    let prepared = work.prepare(&format!("{base}..{BRANCH}"), BRANCH);
    harness
        .send(&push_request(&prepared, BRANCH, &at(base)))
        .await
}

#[tokio::test]
async fn renaming_a_workflow_file_shows_both_paths() {
    let (harness, work) = with_step_up_repository().await;
    let base = branch_over_a_workflow(&harness, &work).await;
    work.git(&["mv", WORKFLOW, ".github/workflows/build.yml"]);
    work.commit_staged("rename");

    let reply = push_on_top(&harness, &work, &base).await;

    assert_prompted(&harness, &reply, &[WORKFLOW, ".github/workflows/build.yml"]);
}

#[tokio::test]
async fn changing_only_the_mode_of_a_workflow_file_needs_the_owner() {
    let (harness, work) = with_step_up_repository().await;
    let base = branch_over_a_workflow(&harness, &work).await;
    work.git(&["update-index", "--chmod=+x", WORKFLOW]);
    work.commit_staged("chmod");

    let reply = push_on_top(&harness, &work, &base).await;

    assert_prompted(&harness, &reply, &[WORKFLOW]);
}

#[tokio::test]
async fn editing_a_workflow_file_needs_the_owner() {
    let (harness, work) = with_step_up_repository().await;
    let base = branch_over_a_workflow(&harness, &work).await;
    work.commit(WORKFLOW, "on: pull_request\njobs: {}\n");

    let reply = push_on_top(&harness, &work, &base).await;

    assert_prompted(&harness, &reply, &[WORKFLOW]);
}

#[tokio::test]
async fn replacing_the_workflows_directory_with_a_symbolic_link_needs_the_owner() {
    let (harness, work) = with_step_up_repository().await;
    let base = feature_commit(&work, "notes.txt", "base\n");
    harness.send(&push_request(&base, BRANCH, &absent())).await;
    std::os::unix::fs::symlink("elsewhere", work.dir().join(".github")).unwrap();
    work.git(&["add", ".github"]);
    work.commit_staged("link");

    let reply = push_on_top(&harness, &work, &base.new_oid).await;

    assert_prompted(&harness, &reply, &[".github"]);
}

#[tokio::test]
async fn a_merge_that_brings_in_a_workflow_change_needs_the_owner() {
    let (harness, work) = with_step_up_repository().await;
    let base = branch_over_a_workflow(&harness, &work).await;
    work.git(&["checkout", "--quiet", "-b", "side", "main"]);
    work.commit(".github/workflows/side.yml", CI);
    work.git(&["checkout", "--quiet", BRANCH]);
    work.git(&["merge", "--quiet", "--no-edit", "--no-ff", "side"]);

    let reply = push_on_top(&harness, &work, &base).await;

    assert_prompted(&harness, &reply, &[".github/workflows/side.yml"]);
}

#[tokio::test]
async fn a_rewrite_that_drops_a_workflow_needs_confirmation_even_when_new_commits_only_edit_notes()
{
    let (harness, work) = with_step_up_repository().await;
    let base = branch_over_a_workflow(&harness, &work).await;
    work.branch_from(BRANCH, "main~1");
    work.commit("notes.txt", "rewritten\n");

    let reply = push_on_top(&harness, &work, &base).await;

    assert_prompted(&harness, &reply, &[WORKFLOW]);
    assert_eq!(harness.remotes.tip(REPO, BRANCH), Some(base));
}
