//! GitHub repositories.

use serde::{Deserialize, Serialize};

/// The longest account name GitHub allows.
const ACCOUNT_NAME_MAX: usize = 39;
/// The longest repository name GitHub allows.
const REPOSITORY_NAME_MAX: usize = 100;

/// A repository in `owner/name` form.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "String")]
pub struct Repository(String);

/// Why a string is not a [`Repository`].
#[derive(Debug, thiserror::Error)]
pub enum RepositoryError {
    /// The string has no `/` between owner and name.
    #[error("{0:?} is not in owner/name form")]
    NotOwnerAndName(String),
    /// The owner is not a GitHub account name.
    #[error("{0:?} is not a GitHub account name")]
    Owner(String),
    /// The name is not a GitHub repository name.
    #[error("{0:?} is not a GitHub repository name")]
    Name(String),
}

impl Repository {
    /// The repository in `owner/name` form.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Repository {
    type Error = RepositoryError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        check_repository(&value).map(|()| Self(value))
    }
}

/// Checks that `repository` is `owner/name` with a valid owner and name.
fn check_repository(repository: &str) -> Result<(), RepositoryError> {
    let Some((owner, name)) = repository.split_once('/') else {
        return Err(RepositoryError::NotOwnerAndName(repository.to_owned()));
    };
    if !is_account_name(owner) {
        return Err(RepositoryError::Owner(owner.to_owned()));
    }
    if !is_repository_name(name) {
        return Err(RepositoryError::Name(name.to_owned()));
    }
    Ok(())
}

/// An account name as GitHub has ever allowed it: 1 to 39 ASCII letters, digits, or hyphens,
/// starting with a letter or digit. Legacy accounts may have consecutive or trailing hyphens.
fn is_account_name(name: &str) -> bool {
    (1..=ACCOUNT_NAME_MAX).contains(&name.len())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        && !name.starts_with('-')
}

/// A repository name: 1 to 100 ASCII letters, digits, `.`, `_`, or `-`, other than `.` and `..`.
fn is_repository_name(name: &str) -> bool {
    (1..=REPOSITORY_NAME_MAX).contains(&name.len())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
        && name != "."
        && name != ".."
}
