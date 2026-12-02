//! Identifiers and values GitHub assigns.

use std::num::NonZeroU64;

use serde::{Deserialize, Serialize};

use crate::text::{BoundedText, TextLengthError};

/// The longest review thread node ID the Gateway accepts.
const REVIEW_THREAD_ID_MAX: usize = 128;
/// The layout of a UTC timestamp, `YYYY-MM-DDTHH:MM:SSZ`, with `9` for a digit.
const TIMESTAMP_LAYOUT: &[u8; 20] = b"9999-99-99T99:99:99Z";

/// The number of an Issue or pull request in its repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(transparent)]
pub struct IssueNumber(NonZeroU64);

/// The numeric database ID of a comment, review, workflow run, or job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(transparent)]
pub struct DatabaseId(NonZeroU64);

/// The GraphQL node ID of a pull request review thread. GitHub treats node IDs as opaque, and
/// legacy and current formats coexist, so only the length is checked.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(transparent)]
pub struct ReviewThreadId(BoundedText<REVIEW_THREAD_ID_MAX>);

/// An `https://` URL GitHub reports.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "String")]
pub struct Url(String);

/// A UTC timestamp in the form GitHub reports, `YYYY-MM-DDTHH:MM:SSZ`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "String")]
pub struct Timestamp(String);

/// Why a string is not a [`Url`].
#[derive(Debug, thiserror::Error)]
#[error("{0:?} is not an https URL")]
pub struct UrlError(String);

/// Why a string is not a [`Timestamp`].
#[derive(Debug, thiserror::Error)]
#[error("{0:?} is not a UTC timestamp YYYY-MM-DDTHH:MM:SSZ")]
pub struct TimestampError(String);

impl IssueNumber {
    /// The number.
    #[must_use]
    pub fn get(self) -> NonZeroU64 {
        self.0
    }
}

impl From<NonZeroU64> for IssueNumber {
    fn from(number: NonZeroU64) -> Self {
        Self(number)
    }
}

impl DatabaseId {
    /// The ID.
    #[must_use]
    pub fn get(self) -> NonZeroU64 {
        self.0
    }
}

impl From<NonZeroU64> for DatabaseId {
    fn from(id: NonZeroU64) -> Self {
        Self(id)
    }
}

impl ReviewThreadId {
    /// The node ID.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl TryFrom<String> for ReviewThreadId {
    type Error = TextLengthError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        BoundedText::try_from(value).map(Self)
    }
}

impl Url {
    /// The URL.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Url {
    type Error = UrlError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        check_https_url(&value).map(|()| Self(value))
    }
}

impl Timestamp {
    /// The timestamp.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Timestamp {
    type Error = TimestampError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        check_timestamp(&value).map(|()| Self(value))
    }
}

/// Checks that `value` is an https URL.
fn check_https_url(value: &str) -> Result<(), UrlError> {
    if is_https_url(value) {
        Ok(())
    } else {
        Err(UrlError(value.to_owned()))
    }
}

/// `https://` followed by a host, with no whitespace or control characters.
fn is_https_url(url: &str) -> bool {
    url.strip_prefix("https://").is_some_and(|rest| {
        !rest.is_empty()
            && !rest.starts_with('/')
            && !rest
                .chars()
                .any(|character| character.is_whitespace() || character.is_control())
    })
}

/// Checks that `value` is a UTC timestamp.
fn check_timestamp(value: &str) -> Result<(), TimestampError> {
    if is_timestamp(value) {
        Ok(())
    } else {
        Err(TimestampError(value.to_owned()))
    }
}

/// `YYYY-MM-DDTHH:MM:SSZ`.
fn is_timestamp(timestamp: &str) -> bool {
    timestamp.len() == TIMESTAMP_LAYOUT.len()
        && timestamp
            .bytes()
            .zip(TIMESTAMP_LAYOUT)
            .all(|(byte, &expected)| fits_layout(byte, expected))
}

/// Whether `byte` fits one position of [`TIMESTAMP_LAYOUT`]: any digit for `9`, else itself.
fn fits_layout(byte: u8, expected: u8) -> bool {
    match expected {
        b'9' => byte.is_ascii_digit(),
        literal => byte == literal,
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU64;

    use super::*;

    #[test]
    fn numeric_ids_are_built_from_non_zero_numbers() {
        let number = NonZeroU64::MIN;

        assert_eq!(IssueNumber::from(number).get(), number);
        assert_eq!(DatabaseId::from(number).get(), number);
    }

    #[test]
    fn review_thread_ids_are_built_from_non_empty_strings_of_at_most_128_characters() {
        let longest = "x".repeat(REVIEW_THREAD_ID_MAX);

        assert_eq!(
            ReviewThreadId::try_from(longest.clone())
                .map(|id| id.as_str().to_owned())
                .ok(),
            Some(longest)
        );
        assert!(ReviewThreadId::try_from(String::new()).is_err());
        assert!(ReviewThreadId::try_from("x".repeat(REVIEW_THREAD_ID_MAX + 1)).is_err());
    }
}
