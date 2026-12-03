//! `git.push`: bundles that do not verify, and secrets in what a push adds.

use serde_json::Value;

use crate::support::git_fixture::Prepared;
use crate::support::harness::{REPO, Reply};
use crate::support::scenario::{BRANCH, absent, feature_commit, push_request, with_repository};

/// A GitHub token as it would appear in a file, assembled so this file holds none.
fn token() -> String {
    format!("{}{}", "ghp_", "a1B2c3D4".repeat(5))
}

fn bundle_invalid(reply: &Reply, remote_tip: Option<&str>) {
    assert_eq!(reply.code(), "bundle_invalid", "{}", reply.json);
    assert_eq!(remote_tip, None);
}

fn secret_detected(reply: &Reply, remote_tip: Option<&str>) -> Value {
    assert_eq!(reply.code(), "secret_detected", "{}", reply.json);
    assert!(!reply.message().contains(&token()));
    assert_eq!(remote_tip, None);
    reply.json.clone()
}

#[tokio::test]
async fn text_that_is_base64_but_not_a_bundle_is_invalid() {
    let (harness, work) = with_repository().await;
    let real = feature_commit(&work, "a.txt", "one\n");
    let garbage = Prepared {
        bundle: "AAAAAAAA".to_owned(),
        new_oid: real.new_oid,
    };

    let reply = harness
        .send(&push_request(&garbage, BRANCH, &absent()))
        .await;

    bundle_invalid(&reply, harness.remotes.tip(REPO, BRANCH).as_deref());
}

#[tokio::test]
async fn a_bundle_that_lacks_the_new_commit_is_invalid() {
    let (harness, work) = with_repository().await;
    let real = feature_commit(&work, "a.txt", "one\n");
    let wrong = Prepared {
        bundle: real.bundle,
        new_oid: "3".repeat(40),
    };

    let reply = harness.send(&push_request(&wrong, BRANCH, &absent())).await;

    bundle_invalid(&reply, harness.remotes.tip(REPO, BRANCH).as_deref());
}

#[tokio::test]
async fn a_bundle_whose_history_is_unrelated_to_the_repository_is_invalid() {
    let (harness, work) = with_repository().await;
    work.orphan_commit(BRANCH);
    let orphan = work.prepare(BRANCH, BRANCH);

    let reply = harness
        .send(&push_request(&orphan, BRANCH, &absent()))
        .await;

    bundle_invalid(&reply, harness.remotes.tip(REPO, BRANCH).as_deref());
}

#[tokio::test]
async fn a_bundle_that_needs_a_commit_the_remote_lacks_is_invalid() {
    let (harness, work) = with_repository().await;
    work.branch_from(BRANCH, "main");
    let unpushed = work.commit("a.txt", "one\n");
    work.commit("b.txt", "two\n");
    let thin = work.prepare(&format!("{unpushed}..{BRANCH}"), BRANCH);

    let reply = harness.send(&push_request(&thin, BRANCH, &absent())).await;

    bundle_invalid(&reply, harness.remotes.tip(REPO, BRANCH).as_deref());
}

#[tokio::test]
async fn a_bundle_holding_an_object_that_fails_git_s_strict_checks_is_invalid() {
    let (harness, work) = with_repository().await;
    let main = work.git(&["rev-parse", "main"]);
    let malformed = work.malformed_commit(&main);
    work.git(&["branch", "--force", BRANCH, &malformed]);
    let prepared = work.prepare(&format!("main..{BRANCH}"), BRANCH);

    let reply = harness
        .send(&push_request(&prepared, BRANCH, &absent()))
        .await;

    bundle_invalid(&reply, harness.remotes.tip(REPO, BRANCH).as_deref());
    assert!(
        reply.message().contains("objects are rejected"),
        "{}",
        reply.message()
    );
}

#[tokio::test]
async fn a_token_in_a_pushed_file_is_refused_and_not_echoed() {
    let (harness, work) = with_repository().await;
    let prepared = feature_commit(&work, "config/deploy.env", &format!("TOKEN={}\n", token()));

    let reply = harness
        .send(&push_request(&prepared, BRANCH, &absent()))
        .await;

    let json = secret_detected(&reply, harness.remotes.tip(REPO, BRANCH).as_deref());
    assert!(
        json["message"]
            .as_str()
            .unwrap()
            .contains("config/deploy.env")
    );
}

#[tokio::test]
async fn a_token_in_a_commit_message_is_refused() {
    let (harness, work) = with_repository().await;
    work.branch_from(BRANCH, "main");
    work.write("a.txt", "one\n");
    work.commit_staged(&format!("feat: add a file\n\nthe token is {}", token()));
    let prepared = work.prepare(&format!("main..{BRANCH}"), BRANCH);

    let reply = harness
        .send(&push_request(&prepared, BRANCH, &absent()))
        .await;

    secret_detected(&reply, harness.remotes.tip(REPO, BRANCH).as_deref());
}

#[tokio::test]
async fn a_private_key_added_and_removed_within_the_push_is_still_refused() {
    let (harness, work) = with_repository().await;
    let header = format!("-----BEGIN {}PRIVATE{}", "OPENSSH ", " KEY-----");
    work.branch_from(BRANCH, "main");
    work.commit("id_ed25519", &format!("{header}\nAAAA\n"));
    work.git(&["rm", "--quiet", "id_ed25519"]);
    work.git(&["commit", "--quiet", "--message", "fix: remove the key"]);
    let prepared = work.prepare(&format!("main..{BRANCH}"), BRANCH);

    let reply = harness
        .send(&push_request(&prepared, BRANCH, &absent()))
        .await;

    assert_eq!(reply.code(), "secret_detected", "{}", reply.json);
    assert_eq!(harness.remotes.tip(REPO, BRANCH), None);
}

#[tokio::test]
async fn content_the_remote_already_holds_is_not_scanned_again() {
    let (harness, work) = with_repository().await;
    work.git(&["checkout", "--quiet", "main"]);
    work.commit("legacy.env", &format!("TOKEN={}\n", token()));
    work.git(&["push", "--quiet", "origin", "main"]);
    let prepared = feature_commit(&work, "clean.txt", "nothing secret\n");

    let reply = harness
        .send(&push_request(&prepared, BRANCH, &absent()))
        .await;

    assert!(reply.is_ok(), "{}", reply.json);
}

#[tokio::test]
async fn a_token_that_appears_only_in_a_file_name_is_refused_and_not_echoed() {
    let (harness, work) = with_repository().await;
    let prepared = feature_commit(&work, &format!("docs/{}.txt", token()), "harmless\n");

    let reply = harness
        .send(&push_request(&prepared, BRANCH, &absent()))
        .await;

    secret_detected(&reply, harness.remotes.tip(REPO, BRANCH).as_deref());
    assert!(reply.message().contains("name"));
}

#[tokio::test]
async fn a_token_in_the_name_of_a_copy_of_a_file_the_remote_already_holds_is_refused() {
    let (harness, work) = with_repository().await;
    let prepared = feature_commit(&work, &format!("docs/{}.md", token()), "# project\n");

    let reply = harness
        .send(&push_request(&prepared, BRANCH, &absent()))
        .await;

    secret_detected(&reply, harness.remotes.tip(REPO, BRANCH).as_deref());
}
