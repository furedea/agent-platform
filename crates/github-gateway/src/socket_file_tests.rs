use std::os::unix::net::{UnixDatagram, UnixListener, UnixStream};

use super::{BoundSocket, remove_own_socket, remove_stale_socket};

#[tokio::test]
async fn a_stale_socket_can_be_rebound_and_removed_on_shutdown() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sock");
    drop(UnixListener::bind(&path).unwrap());

    let (bound, listener) = BoundSocket::bind(&path).unwrap();
    assert!(UnixStream::connect(&path).is_ok());
    drop(listener);
    bound.remove();

    assert!(!path.try_exists().unwrap());
}

#[tokio::test]
async fn shutdown_preserves_a_replacement_at_the_same_path() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sock");
    let (bound, _listener) = BoundSocket::bind(&path).unwrap();
    // Keep the original inode allocated while binding its replacement.
    std::fs::rename(&path, dir.path().join("old")).unwrap();
    let _replacement = UnixListener::bind(&path).unwrap();

    bound.remove();

    assert!(UnixStream::connect(&path).is_ok());
}

#[test]
fn an_unknown_identity_never_authorizes_removal() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sock");
    let _listener = UnixListener::bind(&path).unwrap();

    remove_own_socket(&path, None);

    assert!(path.exists());
}

#[test]
fn stale_socket_cleanup_preserves_regular_files() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sock");
    std::fs::write(&path, "keep").unwrap();

    assert!(remove_stale_socket(&path).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"keep");
}

#[test]
fn a_listening_socket_is_not_stale() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sock");
    let _listener = UnixListener::bind(&path).unwrap();

    assert!(remove_stale_socket(&path).is_err());
    assert!(UnixStream::connect(&path).is_ok());
}

#[test]
fn a_protocol_mismatch_is_not_evidence_of_a_stale_socket() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sock");
    let _socket = UnixDatagram::bind(&path).unwrap();

    assert!(remove_stale_socket(&path).is_err());
    assert!(path.exists());
}
