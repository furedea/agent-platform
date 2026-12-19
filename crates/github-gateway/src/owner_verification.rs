//! Inline owner confirmation for sensitive actions. The Gateway uses a verifier supplied at
//! startup, so the operation is independent of the owner's device and session.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use github_gateway_protocol::ErrorCode;
use tokio::sync::Semaphore;

use crate::error::{Outcome, Refusal};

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

/// Why an owner confirmation did not succeed.
#[derive(Debug)]
pub(crate) enum VerificationFailure {
    /// Another confirmation prompt is already open.
    Busy(Refusal),
    /// The owner denied, timed out, or could not be asked.
    Denied(Refusal),
}

#[cfg(test)]
impl VerificationFailure {
    pub(crate) fn into_refusal(self) -> Refusal {
        match self {
            Self::Busy(refusal) | Self::Denied(refusal) => refusal,
        }
    }
}

/// Serializes owner confirmation prompts so at most one prompt is in flight at a time.
///
/// Holding the single permit inside the blocking prompt task prevents concurrent or
/// disconnect-and-retry requests from stacking system dialogs or exhausting connection permits.
#[derive(Debug)]
pub(crate) struct OwnerGate {
    verifier: Arc<dyn OwnerVerifier>,
    in_flight: Arc<Semaphore>,
}

impl OwnerGate {
    pub(crate) fn new(verifier: Arc<dyn OwnerVerifier>) -> Self {
        Self {
            verifier,
            in_flight: Arc::new(Semaphore::new(1)),
        }
    }

    /// Asks the owner, on a thread that may block until they answer, or refuses immediately when
    /// another prompt is already open.
    pub(crate) async fn verify(&self, reason: String) -> Result<(), VerificationFailure> {
        let permit = acquire_prompt_permit(&self.in_flight).map_err(VerificationFailure::Busy)?;
        run_blocking_prompt(Arc::clone(&self.verifier), permit, reason)
            .await
            .map_err(VerificationFailure::Denied)
    }
}

fn acquire_prompt_permit(in_flight: &Arc<Semaphore>) -> Outcome<tokio::sync::OwnedSemaphorePermit> {
    Arc::clone(in_flight).try_acquire_owned().map_err(|_| {
        Refusal::gateway(
            ErrorCode::OwnerNotVerified,
            "another owner confirmation is already in progress",
        )
    })
}

async fn run_blocking_prompt(
    verifier: Arc<dyn OwnerVerifier>,
    permit: tokio::sync::OwnedSemaphorePermit,
    reason: String,
) -> Outcome<()> {
    let answer =
        tokio::task::spawn_blocking(move || verify_with_permit(&*verifier, permit, &reason))
            .await
            .map_err(|_| prompt_stopped())?;
    answer.map_err(|why| Refusal::gateway(ErrorCode::OwnerNotVerified, why.to_string()))
}

fn verify_with_permit(
    verifier: &dyn OwnerVerifier,
    _permit: tokio::sync::OwnedSemaphorePermit,
    reason: &str,
) -> Result<(), OwnerNotVerified> {
    verifier.verify(reason)
}

fn prompt_stopped() -> Refusal {
    Refusal::internal("cannot ask the owner: the prompt stopped without an answer")
}

#[cfg(test)]
#[path = "owner_verification_tests.rs"]
mod tests;
