//! GitHub account logins and repositories.

use serde::{Deserialize, Serialize};

/// The longest account name GitHub allows.
const ACCOUNT_NAME_MAX: usize = 39;
/// The longest repository name GitHub allows.
const REPOSITORY_NAME_MAX: usize = 100;
/// The longest short code of an Enterprise Managed User login (`<name>_<code>`).
const ENTERPRISE_CODE_MAX: usize = 8;
/// The suffix GitHub gives App and bot logins.
const BOT_SUFFIX: &str = "[bot]";

/// A user, organization, or bot login as GitHub reports it.
///
/// Accepts legacy logins with consecutive or trailing hyphens, Enterprise Managed User logins
/// (`<name>_<code>`), and the `[bot]` suffix.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "String")]
pub struct Login(String);

/// A repository in `owner/name` form.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "String")]
pub struct Repository(String);

/// Why a string is not a [`Login`].
#[derive(Debug, thiserror::Error)]
#[error("{0:?} is not a GitHub login")]
pub struct LoginError(String);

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

impl Login {
    /// The login.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Login {
    type Error = LoginError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        check_login(&value).map(|()| Self(value))
    }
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

/// Checks that `value` is a login.
fn check_login(value: &str) -> Result<(), LoginError> {
    if is_login(value) {
        Ok(())
    } else {
        Err(LoginError(value.to_owned()))
    }
}

/// A login: an account name, optionally an Enterprise Managed User code after `_`, optionally
/// the `[bot]` suffix.
fn is_login(login: &str) -> bool {
    let account = login.strip_suffix(BOT_SUFFIX).unwrap_or(login);
    match account.split_once('_') {
        Some((name, code)) => is_account_name(name) && is_enterprise_code(code),
        None => is_account_name(account),
    }
}

/// The short code of an Enterprise Managed User login: 1 to 8 ASCII letters or digits.
fn is_enterprise_code(code: &str) -> bool {
    (1..=ENTERPRISE_CODE_MAX).contains(&code.len())
        && code.bytes().all(|byte| byte.is_ascii_alphanumeric())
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
