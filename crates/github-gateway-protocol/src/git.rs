//! Git branch names, object IDs, and bundles.

use serde::{Deserialize, Serialize};

/// The longest branch name the Gateway accepts.
const BRANCH_NAME_MAX: usize = 1024;
/// The longest agent branch name the Gateway accepts.
const AGENT_BRANCH_NAME_MAX: usize = 255;
/// The branch types of the Conventional Commits convention the agents follow.
const AGENT_BRANCH_TYPES: [&str; 11] = [
    "feat", "fix", "refactor", "perf", "docs", "test", "build", "ci", "chore", "style", "revert",
];
/// Characters `git check-ref-format` forbids anywhere in a ref name, besides controls and space.
const FORBIDDEN_REF_CHARACTERS: [char; 7] = ['~', '^', ':', '?', '*', '[', '\\'];

/// A branch name that `git check-ref-format --branch` accepts, so never an option, a refspec, a
/// reflog expression, or a glob.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "String")]
pub struct BranchName(String);

/// A branch an agent may push or open a pull request from: `<type>/<kebab-subject>`, such as
/// `feat/foundation`, so never `main` or a tag.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "String")]
pub struct AgentBranchName(String);

/// A full git object ID: 40 (SHA-1) or 64 (SHA-256) lowercase hexadecimal digits.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "String")]
pub struct ObjectId(String);

/// A git bundle encoded as padded standard base64.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "String")]
pub struct Bundle(String);

/// Why a string is not a [`BranchName`].
#[derive(Debug, thiserror::Error)]
pub enum BranchNameError {
    /// The name is empty or longer than the Gateway accepts.
    #[error("branch name has {0} characters, outside 1 to {BRANCH_NAME_MAX}")]
    Length(usize),
    /// The name is `HEAD` or starts with `-` or `+`, so git would read it as HEAD, an option, or
    /// a forced refspec.
    #[error("{0:?} names HEAD, an option, or a forced refspec")]
    Reserved(String),
    /// The name breaks a rule of `git check-ref-format --branch`.
    #[error("{0:?} is not a valid branch name for git check-ref-format --branch")]
    RefFormat(String),
}

/// Why a string is not an [`AgentBranchName`].
#[derive(Debug, thiserror::Error)]
#[error("{0:?} is not <type>/<kebab-subject> with a Conventional Commits type")]
pub struct AgentBranchNameError(String);

/// Why a string is not an [`ObjectId`].
#[derive(Debug, thiserror::Error)]
#[error("{0:?} is not 40 or 64 lowercase hexadecimal digits")]
pub struct ObjectIdError(String);

/// Why a string is not a [`Bundle`].
#[derive(Debug, thiserror::Error)]
#[error("bundle is not non-empty padded standard base64")]
pub struct BundleError;

impl BranchName {
    /// The branch name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for BranchName {
    type Error = BranchNameError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        check_branch_name(&value).map(|()| Self(value))
    }
}

impl AgentBranchName {
    /// The branch name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for AgentBranchName {
    type Error = AgentBranchNameError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        check_agent_branch_name(&value).map(|()| Self(value))
    }
}

impl ObjectId {
    /// The object ID in hexadecimal.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ObjectId {
    type Error = ObjectIdError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        check_object_id(&value).map(|()| Self(value))
    }
}

impl Bundle {
    /// The bundle in base64.
    #[must_use]
    pub fn as_base64(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Bundle {
    type Error = BundleError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        check_padded_base64(&value).map(|()| Self(value))
    }
}

/// Checks `name` against the rules of `git check-ref-format --branch`.
fn check_branch_name(name: &str) -> Result<(), BranchNameError> {
    let length = name.chars().count();
    if !(1..=BRANCH_NAME_MAX).contains(&length) {
        return Err(BranchNameError::Length(length));
    }
    if name == "HEAD" || name.starts_with(['-', '+']) {
        return Err(BranchNameError::Reserved(name.to_owned()));
    }
    let is_ref_format = name.split('/').all(is_ref_component)
        && !name.contains("..")
        && !name.contains("@{")
        && !name.ends_with('.');
    if !is_ref_format {
        return Err(BranchNameError::RefFormat(name.to_owned()));
    }
    Ok(())
}

/// One `/`-separated component of a ref name: non-empty, not starting with `.`, not ending with
/// `.lock`, and free of control characters, space, and the characters git reserves.
#[expect(
    clippy::case_sensitive_file_extension_comparisons,
    reason = "git compares the .lock suffix of ref components case-sensitively"
)]
fn is_ref_component(component: &str) -> bool {
    !component.is_empty()
        && !component.starts_with('.')
        && !component.ends_with(".lock")
        && !component.chars().any(is_forbidden_ref_character)
}

/// A control character, space, or a character git reserves in ref names.
fn is_forbidden_ref_character(character: char) -> bool {
    character <= ' ' || character == '\x7f' || FORBIDDEN_REF_CHARACTERS.contains(&character)
}

/// Checks that `value` is an agent branch name.
fn check_agent_branch_name(value: &str) -> Result<(), AgentBranchNameError> {
    if is_agent_branch_name(value) {
        Ok(())
    } else {
        Err(AgentBranchNameError(value.to_owned()))
    }
}

/// `<type>/<kebab-subject>` with a Conventional Commits type, at most 255 bytes.
fn is_agent_branch_name(name: &str) -> bool {
    name.len() <= AGENT_BRANCH_NAME_MAX
        && name.split_once('/').is_some_and(|(branch_type, subject)| {
            AGENT_BRANCH_TYPES.contains(&branch_type) && is_kebab_case(subject)
        })
}

/// Checks that `value` is a full object ID.
fn check_object_id(value: &str) -> Result<(), ObjectIdError> {
    if is_object_id(value) {
        Ok(())
    } else {
        Err(ObjectIdError(value.to_owned()))
    }
}

/// 40 or 64 lowercase hexadecimal digits.
fn is_object_id(oid: &str) -> bool {
    matches!(oid.len(), 40 | 64)
        && oid
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Lowercase ASCII words of letters and digits joined by single hyphens.
fn is_kebab_case(text: &str) -> bool {
    text.split('-').all(is_lowercase_word)
}

/// A non-empty run of lowercase ASCII letters and digits.
fn is_lowercase_word(word: &str) -> bool {
    !word.is_empty()
        && word
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
}

/// Checks that `value` is padded base64.
fn check_padded_base64(value: &str) -> Result<(), BundleError> {
    if is_padded_base64(value) {
        Ok(())
    } else {
        Err(BundleError)
    }
}

/// Non-empty standard base64 whose length is a multiple of 4, with `=` only as final padding.
fn is_padded_base64(text: &str) -> bool {
    let data = text.trim_end_matches('=');
    let padding = text.len() - data.len();
    !text.is_empty()
        && text.len().is_multiple_of(4)
        && padding <= 2
        && data
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/'))
}
