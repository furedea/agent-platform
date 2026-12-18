//! Step-up approvals (furedea/agent-platform#13): holding a push that changes workflow files,
//! `approval.status` for agents, and the owner's decisions from the admin socket.

use std::fmt::Write as _;
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use github_gateway_protocol::{
    ApprovalDecision, ApprovalDetail, ApprovalEntry, ApprovalExecuted, ApprovalId, ApprovalList,
    ApprovalPending, ApprovalRecord, ApprovalRecordSchema, ApprovalRef, ApprovalState,
    ApprovalStatusResult, ErrorCause, ErrorCode, GitPushResult, Sha256Digest,
};
use time::Duration;

use super::approved_push::{ApprovedPush, execute};
use super::push::PushSession;
use super::{Operations, require_trusted};
use crate::approval::{ApprovalContent, StoreError, StoredApproval, rfc3339, sha256_digest};
use crate::audit::{ApprovalEvent, ApprovalStep, AuditOutcome};
use crate::caller::Caller;
use crate::error::{Outcome, Refusal};
use crate::owner_verification::OwnerVerifier;
use crate::step_up::StepUpIssuer;
use crate::visible::visible_text;
use crate::workflow_changes::{WorkflowReview, workflow_diff};

/// How long the owner has to decide (plan point 2).
const APPROVAL_TTL: Duration = Duration::minutes(15);
/// The bytes of an approval ID: 128 random bits.
const APPROVAL_ID_BYTES: usize = 16;
/// The digits of a commit ID the owner's prompt shows.
const SHORT_OID: usize = 12;

/// Stores the push of `session` as a pending approval, superseding the branch's earlier ones.
pub(super) async fn hold(
    ops: &Operations,
    session: &PushSession<'_>,
    review: WorkflowReview,
) -> Outcome<ApprovalPending> {
    let params = session.plan.params;
    let diff = workflow_diff(&session.mirror, &review.commits).await?;
    let bundle = STANDARD.decode(params.bundle.as_base64()).map_err(|_| {
        Refusal::internal("cannot hold the push: the checked bundle is no longer base64")
    })?;
    let now = ops.approvals.now();
    let record = ApprovalRecord {
        schema: ApprovalRecordSchema::V1,
        approval_id: new_approval_id()?,
        repository: params.repository.clone(),
        branch: params.branch.clone(),
        lease: params.lease.clone(),
        new_oid: params.new_oid.clone(),
        commits: review.commits,
        bundle_sha256: sha256_digest(&bundle),
        workflow_changes: review.changes,
        workflow_diff_sha256: sha256_digest(&diff),
        created_at: rfc3339(now),
        expires_at: rfc3339(now + APPROVAL_TTL),
    };
    let content = ApprovalContent {
        record: &record,
        bundle: &bundle,
        workflow_diff: &diff,
    };
    keep_pending(ops, &content)
}

/// Stores `content` as a pending approval and audits what that did.
fn keep_pending(ops: &Operations, content: &ApprovalContent<'_>) -> Outcome<ApprovalPending> {
    let held = ops.approvals.create(content).map_err(store_refusal)?;
    if held.is_new {
        ops.audit_step(&ApprovalStep::new(ApprovalEvent::Requested, &held.approval));
    }
    audit_all(ops, ApprovalEvent::Superseded, &held.superseded);
    Ok(pending_of(held.approval.record))
}

/// `approval.status`: how an approval of a push to `params.repository` stands.
pub(super) fn status(ops: &Operations, params: &ApprovalRef) -> Outcome<ApprovalStatusResult> {
    expire_due(ops)?;
    let approval = ops
        .approvals
        .load(&params.approval_id)
        .map_err(store_refusal)?;
    let record = approval.record;
    if !record
        .repository
        .as_str()
        .eq_ignore_ascii_case(params.repository.as_str())
    {
        return Err(no_such_approval(&params.approval_id));
    }
    Ok(ApprovalStatusResult {
        approval_id: record.approval_id,
        branch: record.branch,
        new_oid: record.new_oid,
        state: approval.state,
        expires_at: record.expires_at,
    })
}

/// `approval.list`: every approval, oldest first.
pub(crate) fn list(ops: &Operations) -> Outcome<ApprovalList> {
    expire_due(ops)?;
    let approvals = ops.approvals.list().map_err(store_refusal)?;
    Ok(ApprovalList {
        approvals: approvals.into_iter().map(entry_of).collect(),
    })
}

/// `approval.show`: one approval with the diff of its workflow changes.
pub(crate) fn show(ops: &Operations, id: &ApprovalId) -> Outcome<ApprovalDetail> {
    expire_due(ops)?;
    let approval = ops.approvals.load(id).map_err(store_refusal)?;
    let diff = ops.approvals.workflow_diff(id).map_err(store_refusal)?;
    if sha256_digest(&diff) != approval.record.workflow_diff_sha256 {
        return Err(Refusal::gateway(
            ErrorCode::ApprovalMismatch,
            "cannot show the approval: its stored diff is not the one the record binds",
        ));
    }
    Ok(ApprovalDetail {
        record: approval.record,
        record_digest: approval.digest,
        state: approval.state,
        workflow_diff: visible_text(&diff),
    })
}

/// `approval.deny`: refuses a pending approval.
pub(crate) fn deny(ops: &Operations, id: &ApprovalId, caller: Caller) -> Outcome<()> {
    expire_due(ops)?;
    let denied = ops.approvals.deny(id).map_err(store_refusal)?;
    ops.audit_step(&ApprovalStep::new(ApprovalEvent::Denied, &denied).by(caller));
    Ok(())
}

/// `approval.approve`: once the owner confirms on the device, uses the approval once and carries
/// out its push, every check made again.
pub(crate) async fn approve(
    ops: &Operations,
    decision: &ApprovalDecision,
    caller: Caller,
) -> Outcome<ApprovalExecuted> {
    expire_due(ops)?;
    let id = &decision.approval_id;
    let approval = ops.approvals.load(id).map_err(store_refusal)?;
    require_decidable(&approval, decision)?;
    require_trusted(&ops.trusted_owners, &approval.record.repository)?;
    let issuer = ops
        .step_up
        .as_deref()
        .ok_or_else(|| Refusal::internal("step-up approval is not configured"))?;
    verify_owner(Arc::clone(&ops.verifier), prompt_for(&approval)).await?;
    let push = execute_consumed(&Consumption {
        ops,
        id,
        digest: &decision.record_digest,
        issuer,
        caller,
    })
    .await?;
    Ok(ApprovalExecuted {
        approval_id: id.clone(),
        push,
    })
}

/// Uses a freshly held approval at once for inline step-up: asks the owner directly on the
/// device, denies the approval if they do not confirm, and otherwise carries out its push.
pub(super) async fn approve_inline(ops: &Operations, id: &ApprovalId) -> Outcome<GitPushResult> {
    expire_due(ops)?;
    let approval = ops.approvals.load(id).map_err(store_refusal)?;
    require_trusted(&ops.trusted_owners, &approval.record.repository)?;
    let issuer = ops
        .step_up
        .as_deref()
        .ok_or_else(|| Refusal::internal("step-up approval is not configured"))?;
    if let Err(refusal) = verify_owner(Arc::clone(&ops.verifier), prompt_for(&approval)).await {
        deny_inline(ops, id);
        return Err(refusal);
    }
    execute_consumed(&Consumption {
        ops,
        id,
        digest: &approval.digest,
        issuer,
        caller: Caller::unknown(),
    })
    .await
}

/// What consuming and carrying out an approved push needs.
struct Consumption<'a> {
    ops: &'a Operations,
    id: &'a ApprovalId,
    digest: &'a Sha256Digest,
    issuer: &'a dyn StepUpIssuer,
    caller: Caller,
}

/// Consumes the approval, logs that the owner approved it, and carries out its push.
async fn execute_consumed(consumption: &Consumption<'_>) -> Outcome<GitPushResult> {
    let ops = consumption.ops;
    let consumed = ops
        .approvals
        .consume(consumption.id, consumption.digest)
        .map_err(store_refusal)?;
    ops.audit_step(&ApprovalStep::new(ApprovalEvent::Approved, &consumed).by(consumption.caller));
    let approved = ApprovedPush {
        ops,
        issuer: consumption.issuer,
        approval: &consumed,
    };
    execute(&approved, consumption.caller).await
}

/// Records that the owner did not confirm an inline approval.
fn deny_inline(ops: &Operations, id: &ApprovalId) {
    match ops.approvals.deny(id) {
        Ok(denied) => ops.audit_step(&ApprovalStep::new(ApprovalEvent::Denied, &denied)),
        Err(error) => eprintln!("github-gateway: cannot deny an inline approval: {error}"),
    }
}

/// Ends what a stopped Gateway left under way and expires what is due, for a Gateway starting up.
pub(crate) fn recover(ops: &Operations) -> Result<(), StoreError> {
    let interrupted = AuditOutcome::Refused(ErrorCause::Gateway(ErrorCode::Internal));
    for approval in &ops.approvals.recover()? {
        ops.audit_step(&ApprovalStep::new(ApprovalEvent::Executed, approval).ended(interrupted));
    }
    audit_all(ops, ApprovalEvent::Expired, &ops.approvals.expire_due()?);
    Ok(())
}

/// Marks every pending approval whose time is up expired, and audits each.
fn expire_due(ops: &Operations) -> Outcome<()> {
    let expired = ops.approvals.expire_due().map_err(store_refusal)?;
    audit_all(ops, ApprovalEvent::Expired, &expired);
    Ok(())
}

/// Audits that `event` happened to each of `approvals`.
fn audit_all(ops: &Operations, event: ApprovalEvent, approvals: &[StoredApproval]) {
    for approval in approvals {
        ops.audit_step(&ApprovalStep::new(event, approval));
    }
}

/// Refuses before the prompt what the owner cannot approve: a decided approval, or a record that
/// is not the one the owner was shown.
fn require_decidable(approval: &StoredApproval, decision: &ApprovalDecision) -> Outcome<()> {
    if approval.state != ApprovalState::Pending {
        return Err(store_refusal(StoreError::NotPending(approval.state)));
    }
    if approval.digest != decision.record_digest {
        return Err(store_refusal(StoreError::Mismatch));
    }
    Ok(())
}

/// Asks the owner, on a thread that may block until they answer.
async fn verify_owner(verifier: Arc<dyn OwnerVerifier>, reason: String) -> Outcome<()> {
    let answer = tokio::task::spawn_blocking(move || verifier.verify(&reason))
        .await
        .map_err(|_| {
            Refusal::internal("cannot ask the owner: the prompt stopped without an answer")
        })?;
    answer.map_err(|why| Refusal::gateway(ErrorCode::OwnerNotVerified, why.to_string()))
}

/// What the owner's prompt says they approve.
fn prompt_for(approval: &StoredApproval) -> String {
    let record = &approval.record;
    let files: Vec<String> = record
        .workflow_changes
        .iter()
        .map(|change| visible_text(change.path.as_bytes()))
        .collect();
    format!(
        "approve pushing {} ({} commits) to {} {}, changing {} workflow files ({}), record {}",
        record.new_oid.as_str(),
        record.commits.len(),
        record.repository.as_str(),
        record.branch.as_str(),
        record.workflow_changes.len(),
        files.join(", "),
        short(approval.digest.as_str()),
    )
}

/// The first digits of a hexadecimal digest or object ID, as the owner compares them.
fn short(hex: &str) -> &str {
    hex.get(..SHORT_OID).unwrap_or(hex)
}

fn pending_of(record: ApprovalRecord) -> ApprovalPending {
    ApprovalPending {
        approval_id: record.approval_id,
        branch: record.branch,
        new_oid: record.new_oid,
        expires_at: record.expires_at,
        workflow_changes: record.workflow_changes,
    }
}

fn entry_of(approval: StoredApproval) -> ApprovalEntry {
    ApprovalEntry {
        record: approval.record,
        record_digest: approval.digest,
        state: approval.state,
    }
}

/// A fresh approval ID from the operating system's random source.
fn new_approval_id() -> Outcome<ApprovalId> {
    let mut bytes = [0_u8; APPROVAL_ID_BYTES];
    getrandom::fill(&mut bytes)
        .map_err(|error| Refusal::internal(format!("cannot draw an approval ID: {error}")))?;
    let hex = bytes.iter().fold(String::new(), |mut hex, byte| {
        let _ = write!(hex, "{byte:02x}");
        hex
    });
    ApprovalId::try_from(hex).map_err(|_| Refusal::internal("an approval ID is not hexadecimal"))
}

fn no_such_approval(id: &ApprovalId) -> Refusal {
    Refusal::not_found(format!(
        "there is no approval {} for this repository",
        id.as_str()
    ))
}

/// The refusal for what the store did not do.
pub(super) fn store_refusal(error: StoreError) -> Refusal {
    match error {
        StoreError::NotFound(id) => Refusal::not_found(format!("there is no approval {id}")),
        StoreError::NotPending(state) => Refusal::gateway(
            ErrorCode::ApprovalNotPending,
            format!(
                "the approval is {}, so it cannot be decided or used",
                state_name(state)
            ),
        ),
        StoreError::Mismatch => Refusal::gateway(
            ErrorCode::ApprovalMismatch,
            "the approval's record is not the one that was shown",
        ),
        StoreError::Damaged { .. } | StoreError::Io(_) => Refusal::internal(error.to_string()),
    }
}

/// The wire name of a state.
fn state_name(state: ApprovalState) -> String {
    serde_json::to_value(state)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}
