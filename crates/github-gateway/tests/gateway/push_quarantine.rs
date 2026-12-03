//! A request the Gateway refuses leaves nothing in its mirror, and a push adds no more content
//! than the Gateway can scan.

use std::path::Path;

use crate::support::harness::{Harness, REPO};
use crate::support::scenario::{BRANCH, absent, feature_commit, push_request, with_repository};

/// Every file under the mirror's `objects` directory, with its size, sorted.
fn mirror_objects(harness: &Harness) -> Vec<String> {
    let root = harness
        .dir
        .path()
        .join("mirrors")
        .join(format!("{REPO}.git"));
    let mut files = listing(&root.join("objects"));
    files.sort();
    files
}

fn listing(path: &Path) -> Vec<String> {
    if path.is_dir() {
        std::fs::read_dir(path)
            .unwrap()
            .flat_map(|entry| listing(&entry.unwrap().path()))
            .collect()
    } else {
        vec![format!(
            "{} {}",
            path.display(),
            path.metadata().unwrap().len()
        )]
    }
}

/// Brings the mirror up to date with the remote, which is what any request does first.
async fn sync_mirror(harness: &Harness) {
    let fetch = serde_json::json!({ "op": "repo.fetch", "params": { "repository": REPO, "branches": ["main"] } });
    assert!(harness.send(&fetch).await.is_ok());
}

fn quarantine_exists(harness: &Harness) -> bool {
    let mirror = harness
        .dir
        .path()
        .join("mirrors")
        .join(format!("{REPO}.git"));
    mirror.join("quarantine").exists()
}

fn token() -> String {
    format!("{}{}", "ghp_", "a1B2c3D4".repeat(5))
}

#[tokio::test]
async fn refused_pushes_leave_no_objects_in_the_mirror() {
    let (harness, work) = with_repository().await;
    let first = feature_commit(&work, "a.txt", "one\n");
    harness.send(&push_request(&first, BRANCH, &absent())).await;
    sync_mirror(&harness).await;
    let before = mirror_objects(&harness);
    work.branch_from("feat/leak", "main");
    work.commit("leak.env", &format!("TOKEN={}\n", token()));
    let leaking = work.prepare("main..feat/leak", "feat/leak");
    harness.stub_rules("feat%2Fleak", &serde_json::json!([]));

    let secret = harness
        .send(&push_request(&leaking, "feat/leak", &absent()))
        .await;
    let lease = harness
        .send(&push_request(&leaking, BRANCH, &absent()))
        .await;

    assert_eq!(secret.code(), "secret_detected", "{}", secret.json);
    assert_eq!(lease.code(), "lease_mismatch", "{}", lease.json);
    assert_eq!(mirror_objects(&harness), before);
    assert!(!quarantine_exists(&harness));
}

#[tokio::test]
async fn an_accepted_push_does_not_grow_the_mirror_either_and_leaves_no_quarantine() {
    let (harness, work) = with_repository().await;
    let first = feature_commit(&work, "a.txt", "one\n");
    harness.send(&push_request(&first, BRANCH, &absent())).await;
    sync_mirror(&harness).await;
    let before = mirror_objects(&harness);
    work.branch_from("feat/second", "main");
    work.commit("b.txt", "two\n");
    let second = work.prepare("main..feat/second", "feat/second");
    harness.stub_rules("feat%2Fsecond", &serde_json::json!([]));

    let reply = harness
        .send(&push_request(&second, "feat/second", &absent()))
        .await;

    assert!(reply.is_ok(), "{}", reply.json);
    assert_eq!(mirror_objects(&harness), before);
    assert!(!quarantine_exists(&harness));
}

#[tokio::test]
async fn a_small_bundle_that_holds_a_huge_file_is_refused_by_size() {
    let (harness, work) = with_repository().await;
    let huge = "\0".repeat(40 * 1024 * 1024);
    let prepared = feature_commit(&work, "zeros.bin", &huge);

    let reply = harness
        .send(&push_request(&prepared, BRANCH, &absent()))
        .await;

    assert!(
        prepared.bundle.len() < 1024 * 1024,
        "the bundle should be small"
    );
    assert_eq!(reply.code(), "payload_too_large", "{}", reply.json);
    assert_eq!(harness.remotes.tip(REPO, BRANCH), None);
}
