//! Why the Gateway did not carry out a request.

use github_gateway_protocol::{
    ErrorCause, ErrorCode, ErrorMessage, ErrorResponse, HttpStatus, TextLengthError,
};

/// The most characters an error message may hold, as the protocol bounds it.
const MESSAGE_MAX_CHARS: usize = 4096;
/// The message used when a refusal has none.
const EMPTY_MESSAGE: &str = "the request was refused";
/// The status reported when GitHub's git endpoint declines a push, which carries no HTTP status of
/// its own: 422 Unprocessable Content.
const PUSH_DECLINED_STATUS: u16 = 422;

/// What every step of a request returns: its value, or the refusal to report to the agent.
pub(crate) type Outcome<T> = Result<T, Refusal>;

/// A refusal: the cause the agent sees, and a message that never holds a secret.
#[derive(Debug, Clone)]
pub(crate) struct Refusal {
    cause: ErrorCause,
    message: String,
}

impl Refusal {
    /// The Gateway refused the request for `code`.
    pub(crate) fn gateway(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            cause: ErrorCause::Gateway(code),
            message: message.into(),
        }
    }

    /// GitHub answered the call with an HTTP error `status`.
    pub(crate) fn github_rejected(status: u16, message: impl Into<String>) -> Self {
        let cause = HttpStatus::try_from(status).map_or(
            ErrorCause::Gateway(ErrorCode::Internal),
            ErrorCause::GithubRejected,
        );
        Self {
            cause,
            message: message.into(),
        }
    }

    /// GitHub's git endpoint declined a push.
    pub(crate) fn push_declined(message: impl Into<String>) -> Self {
        Self::github_rejected(PUSH_DECLINED_STATUS, message)
    }

    /// The target of the request does not exist.
    pub(crate) fn not_found(message: impl Into<String>) -> Self {
        Self::gateway(ErrorCode::NotFound, message)
    }

    /// The Gateway failed for a reason unrelated to the request.
    pub(crate) fn internal(message: impl Into<String>) -> Self {
        Self::gateway(ErrorCode::Internal, message)
    }

    /// GitHub could not be reached or is rate limiting the Gateway.
    pub(crate) fn unavailable(message: impl Into<String>) -> Self {
        Self::gateway(ErrorCode::GithubUnavailable, message)
    }

    /// The same refusal with another message.
    pub(crate) fn with_message(&self, message: impl Into<String>) -> Self {
        Self {
            cause: self.cause,
            message: message.into(),
        }
    }

    /// The same refusal with `note` added to its message.
    pub(crate) fn with_note(&self, note: &str) -> Self {
        self.with_message(format!("{}; {note}", self.message))
    }

    /// The cause of the refusal.
    pub(crate) fn cause(&self) -> ErrorCause {
        self.cause
    }

    /// The refusal as the protocol's error response; the message is cut to the protocol's bound.
    pub(crate) fn into_response(self) -> Result<ErrorResponse, TextLengthError> {
        Ok(ErrorResponse {
            cause: self.cause,
            message: ErrorMessage::try_from(bounded(&self.message))?,
        })
    }
}

/// `message` cut to the protocol's bound, and never empty.
fn bounded(message: &str) -> String {
    let text: String = message.chars().take(MESSAGE_MAX_CHARS).collect();
    if text.is_empty() {
        EMPTY_MESSAGE.to_owned()
    } else {
        text
    }
}
