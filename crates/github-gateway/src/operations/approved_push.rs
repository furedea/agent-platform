//! Carrying out the push of a consumed approval (furedea/agent-platform#13, D3 and D4).
//!
//! Nothing the approval was checked against is trusted to hold still: the stored bundle must be
//! the one the record binds, every check of an agent's push is made again, and the new commits
//! must change exactly the workflow files the owner approved. Only then is a step-up token
//! minted, the approval marked dispatched, and the branch pushed with that token, which is
//! revoked afterwards whatever the push did.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use github_gateway_protocol::{
    ApprovalState, Bundle, ErrorCause, ErrorCode, GitPushParams, GitPushResult,
};

use super::Operations;
use super::approval::store_refusal;
use super::push::{
    PushSession, close_session, final_checks, finish, open_session, verify_new_history,
};
use crate::approval::{Change, StoredApproval, sha256_digest};
use crate::audit::{ApprovalEvent, ApprovalStep, AuditOutcome};
use crate::caller::Caller;
use crate::error::{Outcome, Refusal};
use crate::mirror_transfer::push_branch_with;
use crate::step_up::{StepUpIssuer, report_revoke_failure};
use crate::workflow_changes::{review_new_commits, workflow_diff};

/// A consumed approval whose push is being carried out.
pub(super) struct ApprovedPush<'a> {
    pub(super) ops: &'a Operations,
    pub(super) issuer: &'a dyn StepUpIssuer,
    pub(super) approval: &'a StoredApproval,
}

/// How far an approved push got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reached {
    /// It stopped before the push: nothing reached GitHub.
    Checks,
    /// It was dispatched: the push may have reached GitHub.
    Push,
}

/// Carries out the push and records how it ended, in the store and the audit log.
pub(super) async fn execute(approved: &ApprovedPush<'_>, caller: Caller) -> Outcome<GitPushResult> {
    let result = push_approved(approved).await;
    let (to, outcome) = end_of(&result, reached(approved));
    let reason = reason_of(outcome);
    let change = Change {
        from: &[ApprovalState::Consumed, ApprovalState::Dispatched],
        to,
        reason: reason.as_deref(),
    };
    let ops = approved.ops;
    let ended = ops
        .approvals
        .advance(&approved.approval.record.approval_id, change);
    let audited = ended.as_ref().unwrap_or(approved.approval);
    let step = ApprovalStep::new(ApprovalEvent::Executed, audited)
        .by(caller)
        .ended(outcome);
    ops.audit_step(&step);
    ended.map_err(store_refusal)?;
    result
}

async fn push_approved(approved: &ApprovedPush<'_>) -> Outcome<GitPushResult> {
    let params = params_of(approved.ops, approved.approval)?;
    let mut session = open_session(approved.ops, &params).await?;
    let result = push_in_session(approved, &session).await;
    close_session(&mut session).await;
    result
}

async fn push_in_session(
    approved: &ApprovedPush<'_>,
    session: &PushSession<'_>,
) -> Outcome<GitPushResult> {
    let ops = approved.ops;
    let fast_forward = verify_new_history(&session.mirror, &session.plan).await?;
    require_same_workflow_changes(session, approved.approval).await?;
    final_checks(ops, &session.plan, fast_forward).await?;
    let record = &approved.approval.record;
    let token = approved
        .issuer
        .mint(&record.repository, &record.approval_id)
        .await?;
    if let Err(refusal) = mark_dispatched(ops, approved.approval) {
        report_revoke_failure(approved.issuer.revoke(&token).await);
        return Err(refusal);
    }
    let pushed = push_branch_with(&session.mirror, token.clone(), &session.plan.update()).await;
    report_revoke_failure(approved.issuer.revoke(&token).await);
    finish(ops, &session.plan, pushed?)
}

/// How far the push got, as the store recorded it; when the store cannot tell, the push may
/// have been dispatched.
fn reached(approved: &ApprovedPush<'_>) -> Reached {
    let state = approved
        .ops
        .approvals
        .load(&approved.approval.record.approval_id)
        .map(|approval| approval.state);
    if matches!(state, Ok(ApprovalState::Consumed)) {
        Reached::Checks
    } else {
        Reached::Push
    }
}

/// The push the record binds, with the stored bundle, which must be the one it binds.
fn params_of(ops: &Operations, approval: &StoredApproval) -> Outcome<GitPushParams> {
    let record = &approval.record;
    let bytes = ops
        .approvals
        .bundle(&record.approval_id)
        .map_err(store_refusal)?;
    if sha256_digest(&bytes) != record.bundle_sha256 {
        return Err(mismatch(
            "the stored bundle is not the one the approval binds",
        ));
    }
    let bundle = Bundle::try_from(STANDARD.encode(bytes))
        .map_err(|_| Refusal::internal("the stored bundle cannot be encoded"))?;
    Ok(GitPushParams {
        repository: record.repository.clone(),
        branch: record.branch.clone(),
        bundle,
        new_oid: record.new_oid.clone(),
        lease: record.lease.clone(),
    })
}

/// Refuses a push whose new commits, now, are not the ones the owner approved, or change workflow
/// files otherwise: the remote's branches may have moved since.
async fn require_same_workflow_changes(
    session: &PushSession<'_>,
    approval: &StoredApproval,
) -> Outcome<()> {
    let record = &approval.record;
    let review = review_new_commits(&session.mirror, &record.new_oid).await?;
    if review.commits != record.commits || review.changes != record.workflow_changes {
        return Err(mismatch(
            "the push's new commits are not the ones that were approved",
        ));
    }
    let diff = workflow_diff(&session.mirror, &review.commits).await?;
    if sha256_digest(&diff) != record.workflow_diff_sha256 {
        return Err(mismatch(
            "the workflow changes are not the ones that were approved",
        ));
    }
    Ok(())
}

fn mark_dispatched(ops: &Operations, approval: &StoredApproval) -> Outcome<()> {
    let change = Change {
        from: &[ApprovalState::Consumed],
        to: ApprovalState::Dispatched,
        reason: None,
    };
    ops.approvals
        .advance(&approval.record.approval_id, change)
        .map(|_| ())
        .map_err(store_refusal)
}

/// The final state of an approved push, and how the audit log records it. A push that failed
/// after it was dispatched without GitHub's answer may have reached GitHub, so it is unknown.
fn end_of(result: &Outcome<GitPushResult>, reached: Reached) -> (ApprovalState, AuditOutcome) {
    match (result, reached) {
        (Ok(_), _) => (ApprovalState::Pushed, AuditOutcome::Done),
        (Err(refusal), Reached::Checks) => (
            ApprovalState::Failed,
            AuditOutcome::Refused(refusal.cause()),
        ),
        (Err(refusal), Reached::Push) => (
            state_after_dispatch(refusal.cause()),
            AuditOutcome::Refused(refusal.cause()),
        ),
    }
}

/// The final state of a dispatched push that failed for `cause`: without GitHub's answer, it may
/// have reached GitHub.
fn state_after_dispatch(cause: ErrorCause) -> ApprovalState {
    match cause {
        ErrorCause::Gateway(ErrorCode::GithubUnavailable | ErrorCode::Internal) => {
            ApprovalState::Unknown
        }
        ErrorCause::Gateway(_) | ErrorCause::GithubRejected(_) => ApprovalState::Failed,
    }
}

/// The reason a failed approval's log records: the wire code, never a message.
fn reason_of(outcome: AuditOutcome) -> Option<String> {
    match outcome {
        AuditOutcome::Done => None,
        AuditOutcome::Refused(ErrorCause::GithubRejected(status)) => {
            Some(format!("github_rejected {}", status.get()))
        }
        AuditOutcome::Refused(ErrorCause::Gateway(code)) => serde_json::to_value(code)
            .ok()
            .and_then(|value| value.as_str().map(str::to_owned)),
    }
}

fn mismatch(message: &str) -> Refusal {
    Refusal::gateway(ErrorCode::ApprovalMismatch, message)
}
