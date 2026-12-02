//! The Gateway core: bytes of a request in, bytes of a response out, with no knowledge of the
//! transport that carried them.

use github_gateway_protocol::{ErrorCode, Request, Response};

use crate::audit::{AuditEvent, AuditLog, AuditOutcome};
use crate::caller::Caller;
use crate::config::GatewayConfig;
use crate::error::{Outcome, Refusal};
use crate::operations::{Operations, StartupError};
use crate::request_summary::RequestSummary;

/// What the agent receives when even the error response cannot be built.
const FALLBACK_RESPONSE: &[u8] = br#"{"code":"internal","message":"the Gateway failed"}"#;

/// The GitHub Gateway.
#[derive(Debug)]
pub struct Gateway {
    operations: Operations,
    audit: AuditLog,
    max_payload_bytes: usize,
}

/// A request that has been decided: what it was about, if it parsed, and what became of it.
type Decided = (Option<RequestSummary>, Outcome<Response>);

impl Gateway {
    /// Starts a Gateway with the given configuration, preparing its state directory, push
    /// ledger, and audit log.
    ///
    /// # Errors
    ///
    /// Returns an error when a file or directory the Gateway keeps state in cannot be used, or
    /// when the HTTP client cannot be built.
    pub fn new(config: &GatewayConfig) -> Result<Self, StartupError> {
        let audit =
            AuditLog::open(&config.audit_log_path).map_err(|source| StartupError::State {
                what: "the audit log",
                source,
            })?;
        Ok(Self {
            operations: Operations::new(config)?,
            audit,
            max_payload_bytes: config.max_payload_bytes,
        })
    }

    /// Handles one request, given as the bytes the agent sent without framing, and returns the
    /// bytes of the response, a JSON object, also without framing. Every request, carried out or
    /// refused, leaves a record in the audit log.
    pub async fn handle(&self, raw_request: &[u8], caller: Caller) -> Vec<u8> {
        let (summary, outcome) = self.decide(raw_request).await;
        self.audit.record(&AuditEvent {
            caller,
            raw_request,
            summary: summary.as_ref(),
            outcome: audited(&outcome),
        });
        encode(outcome)
    }

    /// The largest request the Gateway accepts, in bytes.
    pub(crate) fn max_payload_bytes(&self) -> usize {
        self.max_payload_bytes
    }

    /// Parses and carries out a request.
    async fn decide(&self, raw_request: &[u8]) -> Decided {
        match parse(raw_request, self.max_payload_bytes) {
            Ok(request) => carry_out(&self.operations, &request).await,
            Err(refusal) => (None, Err(refusal)),
        }
    }
}

/// Carries out a request that parsed.
async fn carry_out(operations: &Operations, request: &Request) -> Decided {
    let summary = RequestSummary::of(request);
    let outcome = operations.execute(request, &summary).await;
    (Some(summary), outcome)
}

/// The request in `raw_request`, if it is small enough and valid. The size is checked before the
/// bytes are parsed.
fn parse(raw_request: &[u8], max_payload_bytes: usize) -> Outcome<Request> {
    if raw_request.len() > max_payload_bytes {
        return Err(Refusal::gateway(
            ErrorCode::PayloadTooLarge,
            format!("the request is larger than {max_payload_bytes} bytes"),
        ));
    }
    serde_json::from_slice(raw_request).map_err(|error| {
        Refusal::gateway(
            ErrorCode::InvalidRequest,
            format!("the request is not valid: {error}"),
        )
    })
}

fn audited(outcome: &Outcome<Response>) -> AuditOutcome {
    match outcome {
        Ok(_) => AuditOutcome::Done,
        Err(refusal) => AuditOutcome::Refused(refusal.cause()),
    }
}

/// The response bytes for an outcome.
fn encode(outcome: Outcome<Response>) -> Vec<u8> {
    let encoded = match outcome {
        Ok(response) => serde_json::to_vec(&response).ok(),
        Err(refusal) => refusal
            .into_response()
            .ok()
            .and_then(|response| serde_json::to_vec(&response).ok()),
    };
    encoded.unwrap_or_else(|| FALLBACK_RESPONSE.to_vec())
}

#[cfg(test)]
mod tests {
    use github_gateway_protocol::ErrorResponse;

    use super::*;

    #[test]
    fn the_fallback_response_is_a_valid_error_response() {
        let parsed: ErrorResponse = serde_json::from_slice(FALLBACK_RESPONSE).unwrap();

        assert_eq!(serde_json::to_vec(&parsed).unwrap(), FALLBACK_RESPONSE);
    }

    #[test]
    fn a_request_over_the_limit_is_refused_by_its_size_before_it_is_parsed() {
        let refusal = parse(b"not even json", 3).unwrap_err();

        assert_eq!(
            refusal.cause(),
            github_gateway_protocol::ErrorCause::Gateway(ErrorCode::PayloadTooLarge)
        );
    }

    #[test]
    fn a_request_within_the_limit_that_does_not_parse_is_invalid() {
        let refusal = parse(b"not even json", 100).unwrap_err();

        assert_eq!(
            refusal.cause(),
            github_gateway_protocol::ErrorCause::Gateway(ErrorCode::InvalidRequest)
        );
    }
}
