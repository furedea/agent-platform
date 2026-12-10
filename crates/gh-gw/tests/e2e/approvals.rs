//! `gh-gw` and step-up approval (furedea/agent-platform#13): a push the Gateway holds for the
//! owner is reported as held, not pushed, and `gh-gw approval status` reads how it stands.

use serde_json::Value;

use crate::support::harness::{BRANCH, REPO, with_repository_and};

const PUSH: [&str; 6] = ["git", "push", "--repo", REPO, "--branch", BRANCH];
const WORKFLOW: &str = ".github/workflows/ci.yml";

#[tokio::test]
async fn a_held_push_exits_4_names_the_approval_and_leaves_the_tracking_ref_alone() {
    let (harness, work) = with_repository_and(true).await;
    work.branch_from(BRANCH, "main");
    let tip = work.commit(WORKFLOW, "on: push\njobs: {}\n");

    let run = harness.gh_gw(work.dir(), &PUSH).await;

    assert_eq!(run.code, 4, "{run:?}");
    assert!(run.stdout.contains("approval"), "{run:?}");
    assert!(run.stdout.contains(WORKFLOW), "{run:?}");
    assert!(run.stdout.contains(&tip), "{run:?}");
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
async fn approval_status_prints_where_a_held_push_stands() {
    let (harness, work) = with_repository_and(true).await;
    work.branch_from(BRANCH, "main");
    work.commit(WORKFLOW, "on: push\njobs: {}\n");
    let mut json_push = PUSH.to_vec();
    json_push.push("--json");
    let held = harness.gh_gw(work.dir(), &json_push).await;
    let answer: Value = serde_json::from_str(held.stdout.trim()).unwrap();
    let id = answer["result"]["approval_id"].as_str().unwrap().to_owned();

    let run = harness
        .gh_gw(work.dir(), &["approval", "status", "--repo", REPO, &id])
        .await;

    assert_eq!(answer["result"]["outcome"], "approval_required", "{held:?}");
    assert!(run.is_success(), "{run:?}");
    assert!(run.stdout.contains("pending"), "{run:?}");
}

#[tokio::test]
async fn approval_status_refuses_an_id_that_is_not_one_before_sending() {
    let (harness, work) = with_repository_and(true).await;

    let run = harness
        .gh_gw(work.dir(), &["approval", "status", "--repo", REPO, "123"])
        .await;

    assert_eq!(run.code, 2, "{run:?}");
    assert!(harness.audit().is_empty());
}
