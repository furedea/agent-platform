//! Free text with a length bound.

use serde::{Deserialize, Serialize};

/// A pull request or Issue title (GitHub's limit is 256 characters).
pub type Title = BoundedText<256>;
/// A pull request, Issue, or comment body (GitHub's limit is 65536 characters).
pub type Body = BoundedText<65_536>;
/// The human-readable message of an error response.
pub type ErrorMessage = BoundedText<4096>;
/// Text that must not be empty but has no upper bound of its own.
pub type NonEmptyText = BoundedText<{ usize::MAX }>;

/// An Issue or pull request label name of 1 to 50 characters (GitHub's limit). GitHub matches
/// label names regardless of case, so labels that differ only in case are equal.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(transparent)]
pub struct Label(BoundedText<50>);

/// Text of 1 to `MAX` characters (Unicode scalar values, as GitHub counts them).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "String")]
pub struct BoundedText<const MAX: usize>(String);

/// Why a string is not a [`BoundedText`].
#[derive(Debug, thiserror::Error)]
pub enum TextLengthError {
    /// The text is empty.
    #[error("text must not be empty")]
    Empty,
    /// The text is longer than the bound.
    #[error("text has {length} characters, more than the limit of {max}")]
    TooLong {
        /// The bound.
        max: usize,
        /// The text's length in characters.
        length: usize,
    },
}

impl<const MAX: usize> BoundedText<MAX> {
    /// The text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<const MAX: usize> TryFrom<String> for BoundedText<MAX> {
    type Error = TextLengthError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        check_length(&value, MAX).map(|()| Self(value))
    }
}

impl Label {
    /// The label name as given.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl PartialEq for Label {
    fn eq(&self, other: &Self) -> bool {
        self.as_str().to_lowercase() == other.as_str().to_lowercase()
    }
}

impl Eq for Label {}

impl TryFrom<String> for Label {
    type Error = TextLengthError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        BoundedText::try_from(value).map(Self)
    }
}

/// Checks that `text` has 1 to `max` characters.
fn check_length(text: &str, max: usize) -> Result<(), TextLengthError> {
    let length = text.chars().count();
    if length == 0 {
        return Err(TextLengthError::Empty);
    }
    if length > max {
        return Err(TextLengthError::TooLong { max, length });
    }
    Ok(())
}
