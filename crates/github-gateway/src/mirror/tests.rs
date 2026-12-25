use github_gateway_protocol::{ErrorCause, ErrorCode};

use super::*;

#[tokio::test]
async fn quarantine_cleanup_ignores_only_a_missing_directory() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(QUARANTINE_DIR);
    std::fs::create_dir(&path).unwrap();
    std::fs::write(path.join("object"), b"content").unwrap();

    remove_directory(&path).await.unwrap();
    assert!(!path.try_exists().unwrap());
    remove_directory(&path).await.unwrap();

    std::fs::write(&path, b"keep").unwrap();
    let failure = remove_directory(&path).await.unwrap_err();
    assert_eq!(failure.cause(), ErrorCause::Gateway(ErrorCode::Internal));
    assert_eq!(std::fs::read(&path).unwrap(), b"keep");
}

#[test]
fn only_requests_for_the_same_mirror_contend_for_a_lock() {
    let locks = Mutex::default();
    let first = lock_for(&locks, "owner/repo");
    let held = first.try_lock().unwrap();

    let second = lock_for(&locks, "owner/repo");
    assert!(second.try_lock().is_err());
    assert!(lock_for(&locks, "owner/other").try_lock().is_ok());

    drop(held);
    assert!(second.try_lock().is_ok());
}

#[test]
fn only_a_silent_exit_one_means_the_branch_is_missing() {
    let failure = |code, stderr: &str| GitFailure {
        code,
        stdout: String::new(),
        stderr: stderr.to_owned(),
    };

    assert_eq!(tip_from(Err(failure(Some(1), ""))).unwrap(), None);
    for error in [
        failure(Some(1), "cannot read ref"),
        failure(Some(128), ""),
        failure(None, ""),
    ] {
        let refusal = tip_from(Err(error)).unwrap_err();
        assert_eq!(refusal.cause(), ErrorCause::Gateway(ErrorCode::Internal));
    }
}
