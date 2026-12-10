//! `repo.fetch`: branches of a repository, returned as a git bundle.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

use crate::support::fake_github::{Answer, Route};
use crate::support::git_fixture::git;
use crate::support::harness::{Harness, Options, REPO};
use crate::support::scenario::{BRANCH, feature_commit, with_repository};

fn fetch_request(branches: Option<&Value>) -> Value {
    let mut params = json!({ "repository": REPO });
    if let Some(branches) = branches {
        params["branches"] = branches.clone();
    }
    json!({ "op": "repo.fetch", "params": params })
}

/// The `refs/heads` listing of the bundle in a reply, as `<oid> <ref>` lines.
fn bundle_heads(harness: &Harness, bundle: &str) -> String {
    let file = harness.dir.path().join("fetched.bundle");
    std::fs::write(&file, STANDARD.decode(bundle).unwrap()).unwrap();
    git(
        harness.dir.path(),
        &["bundle", "list-heads", &file.to_string_lossy()],
    )
}

#[tokio::test]
async fn the_default_branch_is_fetched_when_no_branch_is_named() {
    let (harness, work) = with_repository().await;
    let main = work.git(&["rev-parse", "main"]);

    let reply = harness.send(&fetch_request(None)).await;

    assert!(reply.is_ok(), "{}", reply.json);
    assert_eq!(reply.op(), "repo.fetch");
    assert_eq!(
        reply.result()["refs"],
        json!([{ "branch": "main", "oid": main }])
    );
    let heads = bundle_heads(&harness, reply.result()["bundle"].as_str().unwrap());
    assert!(
        heads.contains(&format!("{main} refs/heads/main")),
        "{heads}"
    );
}

#[tokio::test]
async fn the_named_branches_are_fetched_and_the_default_branch_is_not_asked_for() {
    let (harness, work) = with_repository().await;
    let prepared = feature_commit(&work, "a.txt", "one\n");
    work.push_directly(BRANCH);

    let reply = harness
        .send(&fetch_request(Some(&json!(["main", BRANCH]))))
        .await;

    assert!(reply.is_ok(), "{}", reply.json);
    let refs = reply.result()["refs"].as_array().unwrap();
    assert_eq!(
        refs[1],
        json!({ "branch": BRANCH, "oid": prepared.new_oid })
    );
    let heads = bundle_heads(&harness, reply.result()["bundle"].as_str().unwrap());
    assert!(
        heads.contains(&format!("{} refs/heads/{BRANCH}", prepared.new_oid)),
        "{heads}"
    );
    assert_eq!(harness.github.calls().len(), 1, "only the existence check");
}

#[tokio::test]
async fn a_branch_that_does_not_exist_is_not_found() {
    let (harness, _work) = with_repository().await;

    let reply = harness
        .send(&fetch_request(Some(&json!(["feat/ghost"]))))
        .await;

    assert_eq!(reply.code(), "not_found", "{}", reply.json);
}

#[tokio::test]
async fn a_repository_that_does_not_exist_is_not_found_and_leaves_no_mirror() {
    let harness = Harness::start().await;
    let missing = Route::get("/repos/furedea/ghost");
    harness.github.on(
        missing,
        Answer::status(404, &json!({ "message": "Not Found" })),
    );

    let reply = harness
        .send(&json!({ "op": "repo.fetch", "params": { "repository": "furedea/ghost", "branches": ["main"] } }))
        .await;

    assert_eq!(reply.code(), "not_found", "{}", reply.json);
    assert!(!harness.dir.path().join("mirrors/furedea").exists());
}

#[tokio::test]
async fn the_fetched_bundle_can_be_cloned_by_the_agent() {
    let (harness, _work) = with_repository().await;
    let reply = harness.send(&fetch_request(Some(&json!(["main"])))).await;
    let file = harness.dir.path().join("clone.bundle");
    std::fs::write(
        &file,
        STANDARD
            .decode(reply.result()["bundle"].as_str().unwrap())
            .unwrap(),
    )
    .unwrap();
    let clone = harness.dir.path().join("clone");
    let source = file.to_string_lossy().into_owned();
    let target = clone.to_string_lossy().into_owned();

    git(
        harness.dir.path(),
        &["clone", "--quiet", "--branch", "main", &source, &target],
    );

    let readme = std::fs::read_to_string(clone.join("README.md")).unwrap();
    assert_eq!(readme, "# project\n");
}

/// Text that does not compress much.
fn noise(length: usize) -> String {
    let mut state: u64 = 0x2545_f491_4f6c_dd1d;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        char::from(b'!' + u8::try_from(state % 90).unwrap())
    };
    (0..length).map(|_| next()).collect()
}

#[tokio::test]
async fn a_bundle_too_large_to_return_is_refused_by_size() {
    let harness = Harness::start_with(&Options {
        max_payload_bytes: 4096,
        ..Options::default()
    })
    .await;
    let work = harness.remotes.create(REPO);
    harness.stub_repository(REPO, "main");
    work.commit("big.bin", &noise(200_000));
    work.git(&["push", "--quiet", "origin", "main"]);

    let reply = harness.send(&fetch_request(Some(&json!(["main"])))).await;

    assert_eq!(reply.code(), "payload_too_large", "{}", reply.json);
}

#[tokio::test]
async fn objects_on_github_that_fail_the_strict_checks_do_not_stop_the_mirror() {
    let (harness, work) = with_repository().await;
    let main = work.git(&["rev-parse", "main"]);
    let legacy = work.malformed_commit(&main);
    work.git(&[
        "push",
        "--quiet",
        "origin",
        &format!("{legacy}:refs/heads/chore/legacy"),
    ]);

    let reply = harness
        .send(&fetch_request(Some(&json!(["chore/legacy"]))))
        .await;

    assert!(reply.is_ok(), "{}", reply.json);
    assert_eq!(reply.result()["refs"][0]["oid"], legacy);
}
