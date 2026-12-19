//! What the Gateway returns for a request it refused.

use std::ops::RangeInclusive;

use serde::{Deserialize, Serialize};

use crate::text::ErrorMessage;

/// The HTTP status codes GitHub can answer with.
const HTTP_STATUS_RANGE: RangeInclusive<u16> = 100..=599;

/// A refusal: why the request was not carried out, and a message for the agent.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(try_from = "ErrorFields", into = "ErrorFields")]
pub struct ErrorResponse {
    /// Why the request was refused.
    pub cause: ErrorCause,
    /// What happened, for the agent to read.
    pub message: ErrorMessage,
}

/// Why a request was refused: by the Gateway, or by GitHub with an HTTP status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCause {
    /// The Gateway refused the request.
    Gateway(ErrorCode),
    /// GitHub refused the call the Gateway made.
    GithubRejected(HttpStatus),
}

/// Why the Gateway refused a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// The request does not parse as a [`Request`](crate::Request).
    InvalidRequest,
    /// The request is larger than the Gateway accepts.
    PayloadTooLarge,
    /// The repository's owner is not trusted.
    RepositoryNotAllowed,
    /// The branch is the default branch, a ruleset forbids the push, or an existing branch was
    /// not last pushed by the App.
    RefNotAllowed,
    /// The remote branch does not match the push lease.
    LeaseMismatch,
    /// The bundle does not verify, lacks the new commit, or does not connect to remote history.
    BundleInvalid,
    /// A body or pushed file contains a secret.
    SecretDetected,
    /// The comment, pull request, thread, or run to change does not belong to the App.
    NotAppAuthored,
    /// The repository or target does not exist, an `issue.edit` names a pull request, or a
    /// review thread is not on pull request `number`.
    NotFound,
    /// GitHub could not be reached or rate-limited the Gateway.
    GithubUnavailable,
    /// The step-up approval is no longer waiting for a decision: it was used, refused, expired,
    /// or replaced.
    ApprovalNotPending,
    /// The approval does not match what it binds: the record the owner was shown, the stored
    /// bundle, or the workflow changes the push makes now.
    ApprovalMismatch,
    /// An Issue must exist before the owner can authorize the agent:run label.
    AgentRunOnCreate,
    /// The owner did not confirm the requested action.
    OwnerNotVerified,
    /// `pr.auto_merge` is disabled in the Gateway's configuration.
    AutoMergeDisabled,
    /// The Gateway failed for a reason unrelated to the request.
    Internal,
}

/// An HTTP status code from 100 to 599.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "u16")]
pub struct HttpStatus(u16);

/// Why a number is not an [`HttpStatus`].
#[derive(Debug, thiserror::Error)]
#[error("{0} is not an HTTP status code")]
pub struct HttpStatusError(u16);

/// Why error fields do not form an [`ErrorResponse`].
#[derive(Debug, thiserror::Error)]
pub enum ErrorFieldsError {
    /// `github_rejected` came without the status GitHub returned.
    #[error("github_rejected requires github_status")]
    MissingGithubStatus,
    /// A Gateway refusal came with a GitHub status.
    #[error("github_status is allowed only with github_rejected")]
    UnexpectedGithubStatus,
}

/// The wire form of an [`ErrorResponse`]: `github_status` accompanies exactly `github_rejected`.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ErrorFields {
    code: WireErrorCode,
    message: ErrorMessage,
    #[serde(
        default,
        deserialize_with = "crate::optional::present",
        skip_serializing_if = "Option::is_none"
    )]
    github_status: Option<HttpStatus>,
}

/// Every `code` value on the wire.
#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum WireErrorCode {
    GithubRejected,
    #[serde(untagged)]
    Gateway(ErrorCode),
}

impl HttpStatus {
    /// The status code.
    #[must_use]
    pub fn get(self) -> u16 {
        self.0
    }
}

impl TryFrom<u16> for HttpStatus {
    type Error = HttpStatusError;

    fn try_from(value: u16) -> Result<Self, Self::Error> {
        check_http_status(value).map(|()| Self(value))
    }
}

impl TryFrom<ErrorFields> for ErrorResponse {
    type Error = ErrorFieldsError;

    fn try_from(fields: ErrorFields) -> Result<Self, Self::Error> {
        let cause = error_cause(fields.code, fields.github_status)?;
        Ok(Self {
            cause,
            message: fields.message,
        })
    }
}

impl From<ErrorResponse> for ErrorFields {
    fn from(response: ErrorResponse) -> Self {
        let (code, github_status) = match response.cause {
            ErrorCause::Gateway(code) => (WireErrorCode::Gateway(code), None),
            ErrorCause::GithubRejected(status) => (WireErrorCode::GithubRejected, Some(status)),
        };
        Self {
            code,
            message: response.message,
            github_status,
        }
    }
}

/// Checks that `status` is an HTTP status code.
fn check_http_status(status: u16) -> Result<(), HttpStatusError> {
    if HTTP_STATUS_RANGE.contains(&status) {
        Ok(())
    } else {
        Err(HttpStatusError(status))
    }
}

/// The cause a wire code and status stand for; a status accompanies exactly `github_rejected`.
fn error_cause(
    code: WireErrorCode,
    github_status: Option<HttpStatus>,
) -> Result<ErrorCause, ErrorFieldsError> {
    match (code, github_status) {
        (WireErrorCode::GithubRejected, Some(status)) => Ok(ErrorCause::GithubRejected(status)),
        (WireErrorCode::GithubRejected, None) => Err(ErrorFieldsError::MissingGithubStatus),
        (WireErrorCode::Gateway(code), None) => Ok(ErrorCause::Gateway(code)),
        (WireErrorCode::Gateway(_), Some(_)) => Err(ErrorFieldsError::UnexpectedGithubStatus),
    }
}
