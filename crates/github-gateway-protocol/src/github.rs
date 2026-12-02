//! Identifiers GitHub assigns.

use std::num::NonZeroU64;

use serde::{Deserialize, Serialize};

use crate::text::{BoundedText, TextLengthError};

/// The longest review thread node ID the Gateway accepts.
const REVIEW_THREAD_ID_MAX: usize = 128;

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
