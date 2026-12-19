//! Inline owner confirmation for sensitive actions. The Gateway uses a verifier supplied at
//! startup, so the operation is independent of the owner's device and session.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use github_gateway_protocol::ErrorCode;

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

/// Asks the owner, on a thread that may block until they answer.
pub(crate) async fn verify_owner(verifier: Arc<dyn OwnerVerifier>, reason: String) -> Outcome<()> {
    let answer = tokio::task::spawn_blocking(move || verifier.verify(&reason))
        .await
        .map_err(|_| {
            Refusal::internal("cannot ask the owner: the prompt stopped without an answer")
        })?;
    answer.map_err(|why| Refusal::gateway(ErrorCode::OwnerNotVerified, why.to_string()))
}
