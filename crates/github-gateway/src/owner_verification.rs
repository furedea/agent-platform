//! Confirming that the owner, at the device, approves one push (furedea/agent-platform#13, D2).
//!
//! The Gateway asks before it uses an approval, whoever sent the admin request, so a process that
//! reaches the admin socket still cannot approve without the owner. The prompt itself needs a
//! user session, so it sits behind [`OwnerVerifier`] and tests use a fake.

use std::fmt;
use std::time::Duration;

/// How long the owner has to answer the device prompt before it is withdrawn.
const PROMPT_TIMEOUT: Duration = Duration::from_mins(2);

/// Something that can ask the owner to confirm an action.
pub trait OwnerVerifier: Send + Sync + fmt::Debug {
    /// Shows `reason` to the owner and blocks until they confirm or the prompt ends otherwise.
    ///
    /// # Errors
    ///
    /// Returns why the owner was not verified: they cancelled, failed, or no prompt was possible.
    fn verify(&self, reason: &str) -> Result<(), OwnerNotVerified>;
}

/// Why the owner was not verified.
#[derive(Debug, Clone, thiserror::Error)]
#[error("the owner was not verified: {0}")]
pub struct OwnerNotVerified(String);

/// The system authentication prompt of the device the Gateway runs on: macOS `LocalAuthentication`,
/// with Touch ID or the account password. It needs the owner's logged-in session; elsewhere it
/// never verifies.
#[derive(Debug, Clone, Copy, Default)]
pub struct DeviceOwnerPrompt;

/// A verifier for a platform with no owner prompt: it never verifies, so no approval is used.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoOwnerVerifier;

impl OwnerNotVerified {
    /// A failure to verify the owner, for `why`.
    #[must_use]
    pub fn new(why: impl Into<String>) -> Self {
        Self(why.into())
    }
}

impl OwnerVerifier for DeviceOwnerPrompt {
    fn verify(&self, reason: &str) -> Result<(), OwnerNotVerified> {
        device_owner_auth::confirm(reason, PROMPT_TIMEOUT)
            .map_err(|error| OwnerNotVerified::new(error.to_string()))
    }
}

impl OwnerVerifier for NoOwnerVerifier {
    fn verify(&self, _reason: &str) -> Result<(), OwnerNotVerified> {
        Err(OwnerNotVerified::new(
            "this Gateway has no way to ask the owner",
        ))
    }
}
