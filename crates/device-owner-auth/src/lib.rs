//! Asks the owner at a macOS device to confirm an action, with the system's own authentication
//! prompt: `LAContext.evaluatePolicy(.deviceOwnerAuthentication)` of `LocalAuthentication`. The
//! prompt uses Touch ID where the device has it and falls back to the account password, as in a
//! clamshell setup. It needs a logged-in user session, so it cannot run in CI; the Gateway's tests
//! use a fake in its place.

use std::time::Duration;

#[cfg(target_os = "macos")]
mod macos;

/// Why the owner did not confirm.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AuthError {
    /// The system reported that the owner did not authenticate: they cancelled, failed, or the
    /// device has no way to authenticate them.
    #[error("the owner did not authenticate: {0}")]
    NotAuthenticated(String),
    /// Nobody answered the prompt in time; it was withdrawn.
    #[error("the owner did not answer the prompt in time")]
    TimedOut,
    /// This platform has no owner prompt.
    #[error("this platform cannot ask the owner")]
    Unsupported,
}

/// Shows the system authentication prompt with `reason` and blocks until the owner confirms, the
/// prompt fails, or `timeout` passes. `reason` completes the sentence "<program> is trying to".
///
/// # Errors
///
/// Returns why the owner did not confirm.
pub fn confirm(reason: &str, timeout: Duration) -> Result<(), AuthError> {
    #[cfg(target_os = "macos")]
    {
        macos::confirm(reason, timeout)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (reason, timeout);
        Err(AuthError::Unsupported)
    }
}
