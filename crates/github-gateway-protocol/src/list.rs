//! Lists whose items must be distinct.

use serde::{Deserialize, Serialize};

/// A list of 1 to `MAX` distinct items, in the order given.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "Vec<T>")]
pub struct UniqueList<T: PartialEq, const MAX: usize>(Vec<T>);

/// Why a list is not a [`UniqueList`].
#[derive(Debug, thiserror::Error)]
pub enum UniqueListError {
    /// The list is empty.
    #[error("list must not be empty")]
    Empty,
    /// The list has more items than allowed.
    #[error("list has {length} items, more than the limit of {max}")]
    TooLong {
        /// The bound.
        max: usize,
        /// The number of items.
        length: usize,
    },
    /// An item repeats an earlier one.
    #[error("list item {index} repeats an earlier item")]
    Duplicate {
        /// The position of the repeated item.
        index: usize,
    },
}

impl<T: PartialEq, const MAX: usize> UniqueList<T, MAX> {
    /// The items, in the order given.
    #[must_use]
    pub fn as_slice(&self) -> &[T] {
        &self.0
    }
}

impl<T: PartialEq, const MAX: usize> TryFrom<Vec<T>> for UniqueList<T, MAX> {
    type Error = UniqueListError;

    fn try_from(items: Vec<T>) -> Result<Self, Self::Error> {
        check_unique_list(&items, MAX).map(|()| Self(items))
    }
}

/// Checks that `items` holds 1 to `max` items and none repeats an earlier one.
fn check_unique_list<T: PartialEq>(items: &[T], max: usize) -> Result<(), UniqueListError> {
    if items.is_empty() {
        return Err(UniqueListError::Empty);
    }
    if items.len() > max {
        return Err(UniqueListError::TooLong {
            max,
            length: items.len(),
        });
    }
    match first_repeat(items, |earlier, item| earlier == item) {
        Some(index) => Err(UniqueListError::Duplicate { index }),
        None => Ok(()),
    }
}

/// The position of the first item that `same` matches with an earlier item.
pub(crate) fn first_repeat<T>(items: &[T], same: impl Fn(&T, &T) -> bool) -> Option<usize> {
    (0..items.len()).find(|&index| {
        let (earlier, rest) = items.split_at(index);
        rest.first()
            .is_some_and(|item| earlier.iter().any(|previous| same(previous, item)))
    })
}
