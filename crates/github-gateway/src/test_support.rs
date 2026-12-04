//! Helpers for the unit tests of this crate.

use std::future::Future;

/// Runs a future to completion on a fresh single-threaded runtime.
pub(crate) fn block_on<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}
