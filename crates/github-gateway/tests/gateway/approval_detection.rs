//! Which pushes wait for the owner's step-up approval (furedea/agent-platform#13, plan point 1):
//! every new commit that adds, changes, deletes, renames, or changes the mode or type of a path
//! under `.github/workflows/`, and nothing else.

use serde_json::{Value, json};

use crate::support::harness::{REPO, Reply};
use crate::support::scenario::{
    BRANCH, absent, at, feature_commit, push_request, with_repository, with_step_up_repository,
};

const WORKFLOW: &str = ".github/workflows/ci.yml";
const CI: &str = "on: push\njobs: {}\n";

fn changes_of(reply: &Reply) -> Vec<Value> {
    reply.result()["workflow_changes"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

fn change(commit: &str, path: &str, kind: &str) -> Value {
    json!({ "commit": commit, "path": path, "change": kind })
}

#[tokio::test]
async fn a_push_that_adds_a_workflow_file_is_held_for_the_owner_and_not_pushed() {
    let (harness, work) = with_step_up_repository().await;
    let prepared = feature_commit(&work, WORKFLOW, CI);

    let reply = harness
        .send(&push_request(&prepared, BRANCH, &absent()))
        .await;

    assert!(reply.is_ok(), "{}", reply.json);
    assert_eq!(reply.result()["outcome"], "approval_required");
    assert_eq!(reply.result()["new_oid"], prepared.new_oid);
    assert_eq!(
        changes_of(&reply),
        vec![change(&prepared.new_oid, WORKFLOW, "added")]
    );
    assert_eq!(harness.remotes.tip(REPO, BRANCH), None);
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
}

#[tokio::test]
async fn without_step_up_a_workflow_push_goes_to_github_as_before() {
    let (harness, work) = with_repository().await;
    let prepared = feature_commit(&work, WORKFLOW, CI);

    let reply = harness
        .send(&push_request(&prepared, BRANCH, &absent()))
        .await;

    assert_eq!(reply.result()["outcome"], "pushed", "{}", reply.json);
}

#[tokio::test]
async fn a_workflow_change_that_a_later_commit_reverts_still_needs_the_owner() {
    let (harness, work) = with_step_up_repository().await;
    let added = feature_commit(&work, WORKFLOW, CI);
    work.git(&["rm", "--quiet", WORKFLOW]);
    let removed = work.commit_staged("revert");
    let prepared = work.prepare(&format!("main..{BRANCH}"), BRANCH);

    let reply = harness
        .send(&push_request(&prepared, BRANCH, &absent()))
        .await;

    assert_eq!(
        changes_of(&reply),
        vec![
            change(&added.new_oid, WORKFLOW, "added"),
            change(&removed, WORKFLOW, "deleted"),
        ]
    );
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
    let prepared = work.prepare(&format!("{base}..{BRANCH}"), BRANCH);
    harness
        .send(&push_request(&prepared, BRANCH, &at(base)))
        .await
}

#[tokio::test]
async fn renaming_a_workflow_file_is_a_deletion_and_an_addition() {
    let (harness, work) = with_step_up_repository().await;
    let base = branch_over_a_workflow(&harness, &work).await;
    work.git(&["mv", WORKFLOW, ".github/workflows/build.yml"]);
    let renamed = work.commit_staged("rename");

    let reply = push_on_top(&harness, &work, &base).await;

    let mut changes = changes_of(&reply);
    changes.sort_by_key(ToString::to_string);
    assert_eq!(
        changes,
        vec![
            change(&renamed, ".github/workflows/build.yml", "added"),
            change(&renamed, WORKFLOW, "deleted"),
        ]
    );
}

#[tokio::test]
async fn changing_only_the_mode_of_a_workflow_file_needs_the_owner() {
    let (harness, work) = with_step_up_repository().await;
    let base = branch_over_a_workflow(&harness, &work).await;
    work.git(&["update-index", "--chmod=+x", WORKFLOW]);
    let chmod = work.commit_staged("chmod");

    let reply = push_on_top(&harness, &work, &base).await;

    assert_eq!(
        changes_of(&reply),
        vec![change(&chmod, WORKFLOW, "mode_changed")]
    );
}

#[tokio::test]
async fn editing_a_workflow_file_needs_the_owner() {
    let (harness, work) = with_step_up_repository().await;
    let base = branch_over_a_workflow(&harness, &work).await;
    let edited = work.commit(WORKFLOW, "on: pull_request\njobs: {}\n");

    let reply = push_on_top(&harness, &work, &base).await;

    assert_eq!(
        changes_of(&reply),
        vec![change(&edited, WORKFLOW, "modified")]
    );
}

#[tokio::test]
async fn replacing_the_workflows_directory_with_a_symbolic_link_needs_the_owner() {
    let (harness, work) = with_step_up_repository().await;
    let base = feature_commit(&work, "notes.txt", "base\n");
    harness.send(&push_request(&base, BRANCH, &absent())).await;
    std::os::unix::fs::symlink("elsewhere", work.dir().join(".github")).unwrap();
    work.git(&["add", ".github"]);
    let linked = work.commit_staged("link");

    let reply = push_on_top(&harness, &work, &base.new_oid).await;

    assert_eq!(
        changes_of(&reply),
        vec![change(&linked, ".github", "added")]
    );
}

#[tokio::test]
async fn a_merge_that_brings_in_a_workflow_change_needs_the_owner() {
    let (harness, work) = with_step_up_repository().await;
    let base = branch_over_a_workflow(&harness, &work).await;
    work.git(&["checkout", "--quiet", "-b", "side", "main"]);
    let side = work.commit(".github/workflows/side.yml", CI);
    work.git(&["checkout", "--quiet", BRANCH]);
    work.git(&["merge", "--quiet", "--no-edit", "--no-ff", "side"]);
    let merge = work.git(&["rev-parse", "HEAD"]);

    let reply = push_on_top(&harness, &work, &base).await;

    let changes = changes_of(&reply);
    assert!(
        changes.contains(&change(&side, ".github/workflows/side.yml", "added")),
        "{changes:?}"
    );
    assert!(
        changes.contains(&change(&merge, ".github/workflows/side.yml", "added")),
        "{changes:?}"
    );
}
