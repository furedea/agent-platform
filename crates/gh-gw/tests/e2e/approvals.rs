//! Workflow pushes fail closed without a way to verify the owner.

use crate::support::harness::{BRANCH, REPO, with_repository_and};

const PUSH: [&str; 6] = ["git", "push", "--repo", REPO, "--branch", BRANCH];
const WORKFLOW: &str = ".github/workflows/ci.yml";

#[tokio::test]
async fn an_unverified_workflow_push_fails_and_leaves_the_tracking_ref_alone() {
    let (harness, work) = with_repository_and(true).await;
    work.branch_from(BRANCH, "main");
    work.commit(WORKFLOW, "on: push\njobs: {}\n");

    let run = harness.gh_gw(work.dir(), &PUSH).await;

    assert_eq!(run.code, 1, "{run:?}");
    assert!(run.stderr.contains("owner_not_verified"), "{run:?}");
    assert_eq!(harness.remotes.tip(REPO, BRANCH), None);
    let tracked = crate::support::git_fixture::git_succeeds(
        work.dir(),
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            "refs/remotes/origin/feat/work",
        ],
    );
    assert!(
        !tracked,
        "the tracking ref moved for a push that did not happen"
    );
}

#[tokio::test]
async fn the_retired_approval_command_is_rejected_locally() {
    let harness = crate::support::harness::Harness::start().await;
    let run = harness
        .gh_gw(
            harness.dir.path(),
            &[
                "approval",
                "status",
                "--repo",
                REPO,
                "0123456789abcdef0123456789abcdef",
            ],
        )
        .await;
    assert_eq!(run.code, 2, "{run:?}");
    assert!(harness.audit().is_empty());
}
