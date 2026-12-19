//! Inline confirmation and one-use step-up for the immutable push request.
//! The mirror is released while waiting for the owner, so all checks run again afterwards.

use github_gateway_protocol::{ErrorCode, GitPushParams, GitPushResult};

use super::Operations;
use super::push::{
    PushSession, close_session, final_checks, finish, open_session, verify_new_history,
};
use crate::audit::{AuditOutcome, PushStep};
use crate::error::{Outcome, Refusal};
use crate::mirror_transfer::push_branch_with;
use crate::owner_verification::VerificationFailure;
use crate::step_up::{StepUpIssuer, report_revoke_failure};
use crate::workflow_changes::{WorkflowReview, review_push};

pub(super) async fn verify_and_push(
    ops: &Operations,
    params: &GitPushParams,
    review: &WorkflowReview,
) -> Outcome<GitPushResult> {
    let issuer = ops.step_up.as_deref().ok_or_else(|| {
        Refusal::gateway(
            ErrorCode::StepUpUnavailable,
            "workflow pushes require a step-up issuer",
        )
    })?;
    let reason = format!(
        "approve pushing {} ({} new commits) to {} {}, changing workflows ({})",
        params.new_oid.as_str(),
        review.commits.len(),
        params.repository.as_str(),
        params.branch.as_str(),
        review.paths(),
    );
    ops.audit.record_push_step(params, PushStep::Requested);
    if let Err(failure) = ops.owner.verify(reason).await {
        let (step, refusal) = match failure {
            VerificationFailure::Busy(refusal) => (PushStep::Busy(refusal.cause()), refusal),
            VerificationFailure::Denied(refusal) => (PushStep::Denied(refusal.cause()), refusal),
        };
        ops.audit.record_push_step(params, step);
        return Err(refusal);
    }
    ops.audit.record_push_step(params, PushStep::Approved);
    let approved = ApprovedPush {
        ops,
        issuer,
        review,
    };
    let result = approved.execute(params).await;
    let outcome = match &result {
        Ok(_) => AuditOutcome::Done,
        Err(refusal) => AuditOutcome::Refused(refusal.cause()),
    };
    ops.audit
        .record_push_step(params, PushStep::Executed(outcome));
    result
}

struct ApprovedPush<'a> {
    ops: &'a Operations,
    issuer: &'a dyn StepUpIssuer,
    review: &'a WorkflowReview,
}

impl ApprovedPush<'_> {
    async fn execute(self, params: &GitPushParams) -> Outcome<GitPushResult> {
        let mut session = open_session(self.ops, params).await?;
        let result = self.push_in_session(&session).await;
        close_session(&mut session).await;
        result
    }

    async fn push_in_session(&self, session: &PushSession<'_>) -> Outcome<GitPushResult> {
        let plan = &session.plan;
        let fast_forward = verify_new_history(&session.mirror, plan).await?;
        let current = review_push(&session.mirror, plan.params).await?;
        require_same_review(self.review, &current)?;
        final_checks(self.ops, plan, fast_forward).await?;
        let token = self.issuer.mint(&plan.params.repository).await?;
        let pushed = push_branch_with(&session.mirror, token.clone(), &plan.update()).await;
        report_revoke_failure(self.issuer.revoke(&token).await);
        finish(self.ops, plan, pushed?)
    }
}

fn require_same_review(approved: &WorkflowReview, current: &WorkflowReview) -> Outcome<()> {
    if current == approved {
        Ok(())
    } else {
        Err(Refusal::gateway(
            ErrorCode::ApprovalMismatch,
            "the new commits or workflow changes differ from those the owner confirmed",
        ))
    }
}
