//! What the owner may ask the Gateway on its admin socket: the decisions on step-up approvals
//! (furedea/agent-platform#13).
//!
//! `AdminRequest` is a closed list of its own, and none of its operations is a
//! [`Request`](crate::Request), so the agent socket cannot parse a decision.

use serde::{Deserialize, Serialize};

use crate::approval::{ApprovalId, ApprovalRecord, ApprovalState, Sha256Digest};
use crate::response::GitPushResult;

/// A request on the admin socket: the operation in `op` and its parameters in `params`.
#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "op", content = "params", deny_unknown_fields)]
pub enum AdminRequest {
    /// List the approvals the Gateway keeps.
    #[serde(rename = "approval.list")]
    ApprovalList(NoParams),
    /// Show one approval with the diff of its workflow files.
    #[serde(rename = "approval.show")]
    ApprovalShow(ApprovalSelector),
    /// Approve the record the owner was shown, and carry out its push.
    #[serde(rename = "approval.approve")]
    ApprovalApprove(ApprovalDecision),
    /// Refuse an approval.
    #[serde(rename = "approval.deny")]
    ApprovalDeny(ApprovalSelector),
}

/// The parameters of an operation that takes none.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct NoParams {}

/// Parameters that name one approval.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovalSelector {
    /// The approval.
    pub approval_id: ApprovalId,
}

/// Parameters of `approval.approve`: the approval and the digest of the record the owner was
/// shown, so a record that changed since is not approved.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovalDecision {
    /// The approval.
    pub approval_id: ApprovalId,
    /// `SHA256(RFC8785_JCS(record))` of the record the owner was shown.
    pub record_digest: Sha256Digest,
}

/// A successful result on the admin socket.
#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "op", content = "result", deny_unknown_fields)]
pub enum AdminResponse {
    /// The approvals the Gateway keeps.
    #[serde(rename = "approval.list")]
    ApprovalList(ApprovalList),
    /// One approval.
    #[serde(rename = "approval.show")]
    ApprovalShow(Box<ApprovalDetail>),
    /// The push an approval carried out.
    #[serde(rename = "approval.approve")]
    ApprovalApprove(ApprovalExecuted),
    /// The approval that was refused.
    #[serde(rename = "approval.deny")]
    ApprovalDeny(ApprovalSelector),
}

/// Result of `approval.list`.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovalList {
    /// Every approval, oldest first.
    pub approvals: Vec<ApprovalEntry>,
}

/// An approval and where it stands.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovalEntry {
    /// What it binds.
    pub record: ApprovalRecord,
    /// `SHA256(RFC8785_JCS(record))`.
    pub record_digest: Sha256Digest,
    /// Where it stands.
    pub state: ApprovalState,
}

/// Result of `approval.show`.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovalDetail {
    /// What it binds.
    pub record: ApprovalRecord,
    /// `SHA256(RFC8785_JCS(record))`, to send back with `approval.approve`.
    pub record_digest: Sha256Digest,
    /// Where it stands.
    pub state: ApprovalState,
    /// The full-index patch of the workflow changes, whose SHA-256 the record holds.
    pub workflow_diff: String,
}

/// Result of `approval.approve`.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovalExecuted {
    /// The approval.
    pub approval_id: ApprovalId,
    /// The push it carried out.
    pub push: GitPushResult,
}
