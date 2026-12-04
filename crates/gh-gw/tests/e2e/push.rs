//! `gh-gw git push`: a local branch reaches GitHub as a bundle, guarded by a lease.

use crate::support::harness::{BRANCH, REPO, secret, with_repository};

const PUSH: [&str; 6] = ["git", "push", "--repo", REPO, "--branch", BRANCH];

#[tokio::test]
async fn a_new_branch_is_pushed_and_its_remote_tracking_ref_follows() {
    let (harness, work) = with_repository().await;
    work.branch_from(BRANCH, "main");
    let tip = work.commit("a.txt", "one\n");

    let run = harness.gh_gw(work.dir(), &PUSH).await;

    assert!(run.is_success(), "{run:?}");
    assert_eq!(harness.remotes.tip(REPO, BRANCH), Some(tip.clone()));
    assert_eq!(
        work.git(&["rev-parse", "refs/remotes/origin/feat/work"]),
        tip
    );
    assert!(
        run.stdout.contains(BRANCH) && run.stdout.contains(&tip),
        "{run:?}"
    );
}

#[tokio::test]
async fn a_second_push_takes_its_lease_from_the_remote_tracking_ref_the_first_left() {
    let (harness, work) = with_repository().await;
    work.branch_from(BRANCH, "main");
    let first = work.commit("a.txt", "one\n");
    let created = harness.gh_gw(work.dir(), &PUSH).await;
    let second = work.commit("b.txt", "two\n");

    let updated = harness.gh_gw(work.dir(), &PUSH).await;

    assert!(created.is_success(), "{created:?}");
    assert!(updated.is_success(), "{updated:?}");
    assert!(updated.stdout.contains(&first), "{updated:?}");
    assert_eq!(harness.remotes.tip(REPO, BRANCH), Some(second));
}

#[tokio::test]
async fn a_lease_the_remote_branch_does_not_match_is_refused_as_lease_mismatch() {
    let (harness, work) = with_repository().await;
    work.branch_from(BRANCH, "main");
    let first = work.commit("a.txt", "one\n");
    harness.gh_gw(work.dir(), &PUSH).await;
    work.commit("b.txt", "two\n");
    let mut args = PUSH.to_vec();
    args.extend(["--lease", "absent"]);

    let run = harness.gh_gw(work.dir(), &args).await;

    assert_eq!(run.code, 1, "{run:?}");
    assert!(run.stderr.contains("lease_mismatch"), "{run:?}");
    assert_eq!(harness.remotes.tip(REPO, BRANCH), Some(first));
}

#[tokio::test]
async fn a_branch_someone_else_pushed_last_is_refused_as_ref_not_allowed() {
    let (harness, work) = with_repository().await;
    work.branch_from(BRANCH, "main");
    let theirs = work.commit("a.txt", "one\n");
    work.push_directly(BRANCH);
    harness.stub_last_push("kaito", &theirs);
    work.commit("b.txt", "two\n");

    let run = harness.gh_gw(work.dir(), &PUSH).await;

    assert_eq!(run.code, 1, "{run:?}");
    assert!(run.stderr.contains("ref_not_allowed"), "{run:?}");
    assert_eq!(harness.remotes.tip(REPO, BRANCH), Some(theirs));
}

#[tokio::test]
async fn a_pushed_file_holding_a_secret_is_refused_without_echoing_the_secret() {
    let (harness, work) = with_repository().await;
    work.branch_from(BRANCH, "main");
    work.commit("config.txt", &format!("token = {}\n", secret()));

    let run = harness.gh_gw(work.dir(), &PUSH).await;

    assert_eq!(run.code, 1, "{run:?}");
    assert!(run.stderr.contains("secret_detected"), "{run:?}");
    assert!(!run.stderr.contains(&secret()), "{run:?}");
    assert_eq!(harness.remotes.tip(REPO, BRANCH), None);
}

#[tokio::test]
async fn a_branch_that_does_not_exist_locally_fails_before_anything_is_sent() {
    let (harness, work) = with_repository().await;

    let run = harness.gh_gw(work.dir(), &PUSH).await;

    assert_eq!(run.code, 3, "{run:?}");
    assert!(run.stderr.contains(BRANCH), "{run:?}");
    assert!(harness.audit().is_empty());
}

#[tokio::test]
async fn a_new_branch_at_a_commit_github_already_has_is_pushed() {
    let (harness, work) = with_repository().await;
    work.branch_from(BRANCH, "main");
    let main = work.git(&["rev-parse", "main"]);

    let run = harness.gh_gw(work.dir(), &PUSH).await;

    assert!(run.is_success(), "{run:?}");
    assert_eq!(harness.remotes.tip(REPO, BRANCH), Some(main));
}

#[tokio::test]
async fn repeating_a_push_that_succeeded_succeeds_again() {
    let (harness, work) = with_repository().await;
    work.branch_from(BRANCH, "main");
    let tip = work.commit("a.txt", "one\n");
    let first = harness.gh_gw(work.dir(), &PUSH).await;

    let again = harness.gh_gw(work.dir(), &PUSH).await;

    assert!(first.is_success(), "{first:?}");
    assert!(again.is_success(), "{again:?}");
    assert_eq!(harness.remotes.tip(REPO, BRANCH), Some(tip));
}
