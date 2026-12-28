use std::io::{Error, ErrorKind};

use tokio::time::{Instant, timeout};

use super::*;

#[tokio::test(start_paused = true)]
async fn shutdown_waits_for_the_last_connection_to_finish() {
    let permits = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    let last = permits.acquire().await.unwrap();
    let draining = drain(&permits);
    tokio::pin!(draining);

    assert!(
        timeout(Duration::from_secs(1), &mut draining)
            .await
            .is_err()
    );
    drop(last);
    timeout(Duration::from_secs(1), draining).await.unwrap();
}

#[test]
fn transient_accept_errors_and_descriptor_exhaustion_are_retryable() {
    for error in [
        Error::from(ErrorKind::ConnectionAborted),
        Error::from(ErrorKind::ConnectionReset),
        Error::from(ErrorKind::Interrupted),
        Error::from(ErrorKind::WouldBlock),
        Error::from(ErrorKind::OutOfMemory),
        Error::from_raw_os_error(23),
        Error::from_raw_os_error(24),
    ] {
        assert!(passes(&error), "{error}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_transient_error_delays_the_next_attempt() {
    let start = Instant::now();
    retry_accept(ErrorKind::Interrupted.into()).await.unwrap();

    assert!(start.elapsed() >= ACCEPT_RETRY_DELAY);
}

#[tokio::test(start_paused = true)]
async fn a_permanent_accept_error_stops_the_listener_immediately() {
    let start = Instant::now();
    let error = retry_accept(ErrorKind::PermissionDenied.into())
        .await
        .unwrap_err();

    assert_eq!(error.kind(), ErrorKind::PermissionDenied);
    assert_eq!(start.elapsed(), Duration::ZERO);
}
