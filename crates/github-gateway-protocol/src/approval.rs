//! Step-up approval of a push that changes workflow files (furedea/agent-platform#13): the
//! identifiers, states, and record the Gateway, `gh-gw`, and the owner's admin client share.
//!
//! An agent can only read how an approval stands (`approval.status`); deciding one is an
//! [`AdminRequest`](crate::AdminRequest), which only the owner's admin socket parses.

use serde::{Deserialize, Serialize};

use crate::account::Repository;
use crate::git::{AgentBranchName, ObjectId};
use crate::request::PushLease;

/// The number of hexadecimal digits of an [`ApprovalId`]: 128 random bits.
const APPROVAL_ID_DIGITS: usize = 32;
/// The number of hexadecimal digits of a [`Sha256Digest`].
const SHA256_DIGITS: usize = 64;

/// The identifier the Gateway gives an approval: 32 lowercase hexadecimal digits.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(try_from = "String")]
pub struct ApprovalId(String);

/// A SHA-256 digest in lowercase hexadecimal.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "String")]
pub struct Sha256Digest(String);

/// Why a string is not an [`ApprovalId`].
#[derive(Debug, thiserror::Error)]
#[error("{0:?} is not {APPROVAL_ID_DIGITS} lowercase hexadecimal digits")]
pub struct ApprovalIdError(String);

/// Why a string is not a [`Sha256Digest`].
#[derive(Debug, thiserror::Error)]
#[error("{0:?} is not {SHA256_DIGITS} lowercase hexadecimal digits")]
pub struct Sha256DigestError(String);

/// Where an approval stands. `pending` waits for the owner; `consumed`, `dispatched`, and the
/// final states record that it was used, once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalState {
    /// Waiting for the owner's decision.
    Pending,
    /// The owner approved it; the Gateway is checking the push again.
    Consumed,
    /// The checks passed and the push is under way with the step-up token.
    Dispatched,
    /// The push was carried out.
    Pushed,
    /// The push was not carried out.
    Failed,
    /// The Gateway cannot tell whether the push reached GitHub.
    Unknown,
    /// The owner refused it.
    Denied,
    /// Nobody decided before it expired.
    Expired,
    /// A newer push to the same branch replaced it.
    Superseded,
}

/// A change to a workflow file in one new commit of a push.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowChange {
    /// The commit that makes the change.
    pub commit: ObjectId,
    /// The path, `.github/workflows/...`, or `.github` or `.github/workflows` itself.
    pub path: String,
    /// What the commit does to it.
    pub change: WorkflowChangeKind,
}

/// What a commit does to a workflow path, compared with each of its parents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowChangeKind {
    /// The path appears.
    Added,
    /// Its content changes.
    Modified,
    /// Only its file mode changes.
    ModeChanged,
    /// It becomes another kind of entry, such as a symbolic link.
    TypeChanged,
    /// The path disappears; a rename is a deletion and an addition.
    Deleted,
}

/// The schema of an [`ApprovalRecord`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
pub enum ApprovalRecordSchema {
    /// Version 1.
    #[serde(rename = "github-gateway/approval-record/v1")]
    V1,
}

/// What an approval binds: one push of one bundle, to one branch, from one lease. The Gateway
/// binds the owner's decision to `SHA256(RFC8785_JCS(record))`, so every value is a string and
/// the canonical form needs no number formatting.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovalRecord {
    /// The record's schema.
    pub schema: ApprovalRecordSchema,
    /// The approval.
    pub approval_id: ApprovalId,
    /// The repository pushed to.
    pub repository: Repository,
    /// The branch pushed to.
    pub branch: AgentBranchName,
    /// What the branch must point to before the push.
    pub lease: PushLease,
    /// The commit the branch will point to.
    pub new_oid: ObjectId,
    /// The commits the push adds to the remote, oldest first.
    pub commits: Vec<ObjectId>,
    /// The SHA-256 of the bundle's bytes, which the Gateway keeps until the approval is decided.
    pub bundle_sha256: Sha256Digest,
    /// Every change to a workflow file in `commits`.
    pub workflow_changes: Vec<WorkflowChange>,
    /// The SHA-256 of the full-index patch of those changes, commit by commit.
    pub workflow_diff_sha256: Sha256Digest,
    /// When the Gateway held the push, RFC 3339 UTC.
    pub created_at: String,
    /// When the approval expires, RFC 3339 UTC.
    pub expires_at: String,
}

/// Parameters of `approval.status`.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovalRef {
    /// The repository of the push.
    pub repository: Repository,
    /// The approval.
    pub approval_id: ApprovalId,
}

/// The result of `git.push`: the push was carried out, or the Gateway holds it for the owner.
#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum GitPushOutcome {
    /// The branch was updated.
    Pushed(crate::response::GitPushResult),
    /// The push changes workflow files, so it waits for the owner's approval; nothing was pushed.
    ApprovalRequired(ApprovalPending),
}

/// A push the Gateway holds for the owner's approval.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovalPending {
    /// The approval to ask about with `approval.status`.
    pub approval_id: ApprovalId,
    /// The branch.
    pub branch: AgentBranchName,
    /// The commit the branch will point to once the owner approves.
    pub new_oid: ObjectId,
    /// When the approval expires, RFC 3339 UTC.
    pub expires_at: String,
    /// The changes to workflow files that need the approval.
    pub workflow_changes: Vec<WorkflowChange>,
}

/// Result of `approval.status`.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovalStatusResult {
    /// The approval.
    pub approval_id: ApprovalId,
    /// The branch.
    pub branch: AgentBranchName,
    /// The commit the approval is for.
    pub new_oid: ObjectId,
    /// Where it stands.
    pub state: ApprovalState,
    /// When it expires, RFC 3339 UTC.
    pub expires_at: String,
}

impl ApprovalId {
    /// The identifier in hexadecimal.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ApprovalId {
    type Error = ApprovalIdError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        check_approval_id(&value).map(|()| Self(value))
    }
}

impl Sha256Digest {
    /// The digest in hexadecimal.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Sha256Digest {
    type Error = Sha256DigestError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        check_sha256_digest(&value).map(|()| Self(value))
    }
}

fn check_approval_id(value: &str) -> Result<(), ApprovalIdError> {
    if is_lowercase_hex(value, APPROVAL_ID_DIGITS) {
        Ok(())
    } else {
        Err(ApprovalIdError(value.to_owned()))
    }
}

fn check_sha256_digest(value: &str) -> Result<(), Sha256DigestError> {
    if is_lowercase_hex(value, SHA256_DIGITS) {
        Ok(())
    } else {
        Err(Sha256DigestError(value.to_owned()))
    }
}

/// Exactly `digits` lowercase hexadecimal digits.
fn is_lowercase_hex(text: &str, digits: usize) -> bool {
    text.len() == digits
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}
