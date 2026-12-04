//! Failures on the caller's side, before a request is sent or after its response arrives.

use std::fmt::Display;

/// Why gh-gw could not carry a request through, apart from a refusal by the Gateway.
#[derive(Debug)]
pub(crate) enum Failure {
    /// The input is not a request the protocol accepts, such as an edit that changes nothing.
    Usage(String),
    /// Something on this side failed: git, a file, the socket, or an unreadable response.
    Local(String),
}

impl Failure {
    pub(crate) fn usage(message: impl Display) -> Self {
        Self::Usage(message.to_string())
    }

    pub(crate) fn local(message: impl Display) -> Self {
        Self::Local(message.to_string())
    }

    /// The message for standard error.
    pub(crate) fn message(&self) -> &str {
        match self {
            Self::Usage(message) | Self::Local(message) => message,
        }
    }
}
