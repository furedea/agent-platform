//! The Gateway core: bytes of a request in, bytes of a response out, with no knowledge of the
//! transport that carried them.

use std::fs::File;
use std::path::Path;
use std::sync::Arc;

use github_gateway_protocol::{AdminRequest, AdminResponse, ErrorCode, Request, Response};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::audit::{AdminAuditEvent, AuditEvent, AuditLog, AuditOutcome};
use crate::caller::Caller;
use crate::config::GatewayConfig;
use crate::error::{Outcome, Refusal};
use crate::operations::{Operations, StartupError, approval};
use crate::owner_verification::OwnerVerifier;
use crate::request_summary::RequestSummary;

/// The file in the state directory that the running Gateway locks.
const STATE_LOCK_FILE: &str = "gateway.lock";
/// The file in the mirror directory that the running Gateway locks; a different name, so the two
/// directories may be the same one.
const MIRRORS_LOCK_FILE: &str = "mirrors.lock";
/// What the agent receives when even the error response cannot be built.
const FALLBACK_RESPONSE: &[u8] = br#"{"code":"internal","message":"the Gateway failed"}"#;

/// The GitHub Gateway.
#[derive(Debug)]
pub struct Gateway {
    /// Held for as long as the Gateway runs: one process at a time uses the state and mirror
    /// directories.
    _instance: [File; 2],
    operations: Operations,
    audit: Arc<AuditLog>,
    max_payload_bytes: usize,
}

/// Takes the lock that keeps a second Gateway from using the same directory, whose mirrors and
/// quarantine are not shared between processes.
fn lock_instance(directory: &Path, name: &str) -> Result<File, StartupError> {
    let state = |source| StartupError::State {
        what: "the instance lock",
        source,
    };
    std::fs::create_dir_all(directory).map_err(state)?;
    let file = File::create(directory.join(name)).map_err(state)?;
    file.try_lock()
        .map_err(|_| StartupError::AlreadyRunning(directory.to_owned()))?;
    Ok(file)
}

/// A request that has been decided: what it was about, if it parsed, and what became of it.
type Decided = (Option<RequestSummary>, Outcome<Response>);
/// An admin request that has been decided: its operation and approval, if it parsed, and what
/// became of it.
type AdminDecided = (Option<(&'static str, String)>, Outcome<AdminResponse>);

impl Gateway {
    /// Starts a Gateway with the given configuration, preparing its state directory, push
    /// ledger, approvals, and audit log. `verifier` asks the owner before an approval is used.
    /// Approvals a previous run left under way are ended, and those whose time is up expire.
    ///
    /// # Errors
    ///
    /// Returns an error when a file or directory the Gateway keeps state in cannot be used, or
    /// when the HTTP client cannot be built.
    pub fn new(
        config: &GatewayConfig,
        verifier: Arc<dyn OwnerVerifier>,
    ) -> Result<Self, StartupError> {
        let audit = Arc::new(AuditLog::open(&config.audit_log_path).map_err(audit_unusable)?);
        let instance = [
            lock_instance(&config.state_dir, STATE_LOCK_FILE)?,
            lock_instance(&config.mirrors_dir, MIRRORS_LOCK_FILE)?,
        ];
        let operations = Operations::new(config, Arc::clone(&audit), verifier)?;
        approval::recover(&operations).map_err(|error| approvals_unusable(&error))?;
        Ok(Self {
            _instance: instance,
            operations,
            audit,
            max_payload_bytes: config.max_payload_bytes,
        })
    }

    /// Handles one request, given as the bytes the agent sent without framing, and returns the
    /// bytes of the response, a JSON object, also without framing. Every request, carried out or
    /// refused, leaves a record in the audit log.
    pub async fn handle(&self, raw_request: &[u8], caller: Caller) -> Vec<u8> {
        let (summary, outcome) = self.decide(raw_request).await;
        let (audited, response) = encode_within(outcome, self.max_payload_bytes);
        self.audit.record(&AuditEvent {
            caller,
            raw_request,
            summary: summary.as_ref(),
            outcome: audited,
        });
        response
    }

    /// Handles one request from the owner's admin socket, as [`Gateway::handle`] does for an
    /// agent's. Only an [`AdminRequest`] parses here, and only here.
    pub async fn handle_admin(&self, raw_request: &[u8], caller: Caller) -> Vec<u8> {
        let (subject, outcome) = self.decide_admin(raw_request, caller).await;
        let (audited, response) = encode_within(outcome, self.max_payload_bytes);
        self.audit.record_admin(&AdminAuditEvent {
            caller,
            raw_request,
            subject,
            outcome: audited,
        });
        response
    }

    /// The largest request the Gateway accepts, in bytes.
    pub(crate) fn max_payload_bytes(&self) -> usize {
        self.max_payload_bytes
    }

    /// Parses and carries out a request.
    async fn decide(&self, raw_request: &[u8]) -> Decided {
        match parse::<Request>(raw_request, self.max_payload_bytes) {
            Ok(request) => carry_out(&self.operations, &request).await,
            Err(refusal) => (None, Err(refusal)),
        }
    }
}

impl Gateway {
    async fn decide_admin(&self, raw_request: &[u8], caller: Caller) -> AdminDecided {
        match parse::<AdminRequest>(raw_request, self.max_payload_bytes) {
            Ok(request) => carry_out_admin(&self.operations, request, caller).await,
            Err(refusal) => (None, Err(refusal)),
        }
    }
}

/// Carries out an admin request that parsed.
async fn carry_out_admin(ops: &Operations, request: AdminRequest, caller: Caller) -> AdminDecided {
    let subject = admin_subject(&request);
    let outcome = match request {
        AdminRequest::ApprovalList(_) => approval::list(ops).map(AdminResponse::ApprovalList),
        AdminRequest::ApprovalShow(selector) => approval::show(ops, &selector.approval_id)
            .map(|detail| AdminResponse::ApprovalShow(Box::new(detail))),
        AdminRequest::ApprovalApprove(decision) => approval::approve(ops, &decision, caller)
            .await
            .map(AdminResponse::ApprovalApprove),
        AdminRequest::ApprovalDeny(selector) => approval::deny(ops, &selector.approval_id, caller)
            .map(|()| AdminResponse::ApprovalDeny(selector)),
    };
    (Some(subject), outcome)
}

fn audit_unusable(source: std::io::Error) -> StartupError {
    StartupError::State {
        what: "the audit log",
        source,
    }
}

fn approvals_unusable(error: &crate::approval::StoreError) -> StartupError {
    StartupError::State {
        what: "the approvals",
        source: std::io::Error::other(error.to_string()),
    }
}

/// The operation of an admin request and the approval it names, for the audit log.
fn admin_subject(request: &AdminRequest) -> (&'static str, String) {
    match request {
        AdminRequest::ApprovalList(_) => ("approval.list", String::new()),
        AdminRequest::ApprovalShow(selector) => {
            ("approval.show", selector.approval_id.as_str().to_owned())
        }
        AdminRequest::ApprovalApprove(decision) => {
            ("approval.approve", decision.approval_id.as_str().to_owned())
        }
        AdminRequest::ApprovalDeny(selector) => {
            ("approval.deny", selector.approval_id.as_str().to_owned())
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
fn parse<T: DeserializeOwned>(raw_request: &[u8], max_payload_bytes: usize) -> Outcome<T> {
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

/// The response bytes for an outcome, and how the audit log records it. A response larger than
/// `max_bytes`, the envelope around a bundle included, is refused in place of being sent.
fn encode_within<T: Serialize>(outcome: Outcome<T>, max_bytes: usize) -> (AuditOutcome, Vec<u8>) {
    let (audited, bytes) = encode(outcome);
    if bytes.len() <= max_bytes {
        return (audited, bytes);
    }
    let too_large = Refusal::gateway(
        ErrorCode::PayloadTooLarge,
        format!("the response is larger than {max_bytes} bytes"),
    );
    encode::<T>(Err(too_large))
}

/// The response bytes for an outcome, and how the audit log records it.
fn encode<T: Serialize>(outcome: Outcome<T>) -> (AuditOutcome, Vec<u8>) {
    match outcome {
        Ok(response) => (AuditOutcome::Done, bytes_of(&response)),
        Err(refusal) => (
            AuditOutcome::Refused(refusal.cause()),
            refusal_bytes(refusal),
        ),
    }
}

fn bytes_of<T: serde::Serialize>(value: &T) -> Vec<u8> {
    serde_json::to_vec(value).unwrap_or_else(|_| FALLBACK_RESPONSE.to_vec())
}

fn refusal_bytes(refusal: Refusal) -> Vec<u8> {
    refusal.into_response().map_or_else(
        |_| FALLBACK_RESPONSE.to_vec(),
        |response| bytes_of(&response),
    )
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
    fn a_response_over_the_limit_is_replaced_by_a_refusal_the_audit_log_records() {
        let response = Response::RunRerunFailed(serde_json::from_str(r#"{"run_id":77}"#).unwrap());

        let (audited, bytes) = encode_within(Ok(response), 5);

        assert!(matches!(
            audited,
            AuditOutcome::Refused(github_gateway_protocol::ErrorCause::Gateway(
                ErrorCode::PayloadTooLarge
            ))
        ));
        assert!(
            String::from_utf8(bytes)
                .unwrap()
                .contains("payload_too_large")
        );
    }

    #[test]
    fn a_request_over_the_limit_is_refused_by_its_size_before_it_is_parsed() {
        let refusal = parse::<Request>(b"not even json", 3).unwrap_err();

        assert_eq!(
            refusal.cause(),
            github_gateway_protocol::ErrorCause::Gateway(ErrorCode::PayloadTooLarge)
        );
    }

    #[test]
    fn a_request_within_the_limit_that_does_not_parse_is_invalid() {
        let refusal = parse::<Request>(b"not even json", 100).unwrap_err();

        assert_eq!(
            refusal.cause(),
            github_gateway_protocol::ErrorCause::Gateway(ErrorCode::InvalidRequest)
        );
    }
}
