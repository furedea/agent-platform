//! Executes the `pr.auto_merge` verdict: head-pinned branch update, head-pinned squash merge, and
//! fail-closed handling of GitHub refusals.

use github_gateway_protocol::{
    AutoMergeBlocked, AutoMergeCategory, AutoMergeDetail, AutoMergeKind, AutoMergeMerged,
    AutoMergeOutcome, AutoMergePending, AutoMergeReason, ErrorCause, ObjectId, PendingState,
    UniqueList,
};
use serde_json::{Value, json};

use super::MergeTarget;
use crate::audit::{AutoMergeAudit, AutoMergeVerdict};
use crate::automerge::Verdict;
use crate::error::{Outcome, Refusal};
use crate::github_client::repo_path;

/// The retry delay after a branch update while CI re-runs.
const BRANCH_UPDATED_RETRY_SECONDS: u64 = 60;

#[derive(Clone, Copy)]
struct AuditDetails<'a> {
    verdict: AutoMergeVerdict,
    kind: Option<AutoMergeKind>,
    state: Option<&'static str>,
    reasons: &'a [String],
}

/// Carries out `verdict` for the inspected pull request.
pub(super) async fn finish(
    target: &MergeTarget<'_>,
    verdict: Verdict,
) -> Outcome<AutoMergeOutcome> {
    match verdict {
        Verdict::Blocked { reasons } => finish_blocked(target, reasons),
        Verdict::Pending {
            state,
            retry_after_seconds,
        } => {
            let pending = PendingDecision {
                state,
                retry_after_seconds,
            };
            finish_pending_verdict(target, pending).await
        }
        Verdict::Eligible { kind } if target.params.dry_run => {
            record_audit(
                target,
                AuditDetails {
                    verdict: AutoMergeVerdict::Eligible,
                    kind: Some(kind),
                    state: None,
                    reasons: &[],
                },
            );
            Ok(AutoMergeOutcome::Eligible {
                number: target.params.number,
                head_sha: target.pull.head_oid.clone(),
                kind,
            })
        }
        Verdict::Eligible { kind } => put_merge(target, kind).await,
    }
}

struct PendingDecision {
    state: PendingState,
    retry_after_seconds: u64,
}

async fn finish_pending_verdict(
    target: &MergeTarget<'_>,
    pending: PendingDecision,
) -> Outcome<AutoMergeOutcome> {
    if !needs_branch_update(target, pending.state) {
        return Ok(finish_pending(
            target,
            pending.state,
            pending.retry_after_seconds,
        ));
    }
    put_update_branch(target).await
}

fn needs_branch_update(target: &MergeTarget<'_>, state: PendingState) -> bool {
    state == PendingState::Behind && !target.params.dry_run && !target.pull.facts().is_renovate()
}

/// Updates a behind branch with the inspected head pinned as `expected_head_sha`.
pub(super) async fn put_update_branch(target: &MergeTarget<'_>) -> Outcome<AutoMergeOutcome> {
    let number = target.params.number.get();
    let path = repo_path(
        &target.params.repository,
        &format!("/pulls/{}/update-branch", number.get()),
    );
    let body = json!({ "expected_head_sha": target.pull.head_oid.as_str() });
    match target.runner.github.put(&path, &body).await {
        Ok(_) => Ok(finish_pending(
            target,
            PendingState::BranchUpdated,
            BRANCH_UPDATED_RETRY_SECONDS,
        )),
        Err(refusal) => refuse_or_block(
            target,
            &refusal,
            &[
                (
                    409,
                    "GitHub refused to update the pull request branch with HTTP 409 because the head changed concurrently",
                ),
                (
                    422,
                    "GitHub refused to update the pull request branch with HTTP 422 because the pull request cannot be updated",
                ),
            ],
        ),
    }
}

/// Squash-merges the pull request with the inspected head pinned as `sha`.
async fn put_merge(target: &MergeTarget<'_>, kind: AutoMergeKind) -> Outcome<AutoMergeOutcome> {
    let number = target.params.number.get();
    let path = repo_path(
        &target.params.repository,
        &format!("/pulls/{}/merge", number.get()),
    );
    let body = json!({
        "sha": target.pull.head_oid.as_str(),
        "merge_method": "squash",
    });
    match target.runner.github.put(&path, &body).await {
        Ok(answer) => finish_merge_answer(target, kind, &answer),
        Err(refusal) => refuse_or_block(
            target,
            &refusal,
            &[
                (
                    409,
                    "GitHub refused the merge with HTTP 409 because the pull request head changed concurrently; the pull request was not merged",
                ),
                (
                    405,
                    "GitHub refused the merge with HTTP 405 because the pull request is no longer mergeable",
                ),
            ],
        ),
    }
}

fn refuse_or_block(
    target: &MergeTarget<'_>,
    refusal: &Refusal,
    cases: &[(u16, &'static str)],
) -> Outcome<AutoMergeOutcome> {
    let Some(status) = github_status(refusal) else {
        return Err(refusal.clone());
    };
    let Some((_, detail)) = cases.iter().find(|(case, _)| *case == status) else {
        return Err(refusal.clone());
    };
    finish_blocked_one(target, detail)
}

fn github_status(refusal: &Refusal) -> Option<u16> {
    match refusal.cause() {
        ErrorCause::GithubRejected(status) => Some(status.get()),
        ErrorCause::Gateway(_) => None,
    }
}

fn finish_merge_answer(
    target: &MergeTarget<'_>,
    kind: AutoMergeKind,
    answer: &Value,
) -> Outcome<AutoMergeOutcome> {
    if answer.get("merged") != Some(&Value::Bool(true)) {
        return finish_blocked_one(target, "GitHub did not confirm the merge");
    }
    let Some(merge_sha) = answer
        .get("sha")
        .and_then(Value::as_str)
        .and_then(|sha| ObjectId::try_from(sha.to_owned()).ok())
    else {
        return finish_blocked_one(
            target,
            "GitHub's merge answer has no valid merge commit SHA; the merge result could not be verified",
        );
    };
    let audit_reasons = vec![format!("merged as {}", kind.as_str())];
    record_audit(
        target,
        AuditDetails {
            verdict: AutoMergeVerdict::Merged,
            kind: Some(kind),
            state: None,
            reasons: &audit_reasons,
        },
    );
    let number = target.params.number;
    Ok(AutoMergeOutcome::Merged(AutoMergeMerged {
        number,
        url: pull_url(target),
        head_sha: target.pull.head_oid.clone(),
        merge_sha,
        kind,
    }))
}

fn pull_url(target: &MergeTarget<'_>) -> String {
    target.pull.url.clone().unwrap_or_else(|| {
        format!(
            "https://github.com/{}/pull/{}",
            target.params.repository.as_str(),
            target.params.number.get().get()
        )
    })
}

fn finish_blocked_one(target: &MergeTarget<'_>, detail: &str) -> Outcome<AutoMergeOutcome> {
    let detail = AutoMergeDetail::try_from(detail.to_owned())
        .map_err(|_| Refusal::internal("auto-merge block reason is invalid"))?;
    let reason = AutoMergeReason {
        category: AutoMergeCategory::Eligibility,
        detail,
    };
    finish_blocked(target, vec![reason])
}

pub(super) fn finish_blocked(
    target: &MergeTarget<'_>,
    reasons: Vec<AutoMergeReason>,
) -> Outcome<AutoMergeOutcome> {
    let audit_reasons: Vec<String> = reasons.iter().map(audit_reason).collect();
    record_audit(
        target,
        AuditDetails {
            verdict: AutoMergeVerdict::Blocked,
            kind: None,
            state: None,
            reasons: &audit_reasons,
        },
    );
    let unique = UniqueList::try_from(reasons)
        .map_err(|_| Refusal::internal("auto-merge evaluation produced an invalid reason list"))?;
    Ok(AutoMergeOutcome::Blocked(AutoMergeBlocked {
        number: target.params.number,
        head_sha: target.pull.head_oid.clone(),
        reasons: unique,
    }))
}

pub(super) fn finish_pending(
    target: &MergeTarget<'_>,
    state: PendingState,
    retry_after_seconds: u64,
) -> AutoMergeOutcome {
    let state_name = pending_state_name(state);
    let audit_reasons = vec![format!("pending: {state_name}")];
    record_audit(
        target,
        AuditDetails {
            verdict: AutoMergeVerdict::Pending,
            kind: None,
            state: Some(state_name),
            reasons: &audit_reasons,
        },
    );
    AutoMergeOutcome::Pending(AutoMergePending {
        number: target.params.number,
        head_sha: target.pull.head_oid.clone(),
        state,
        retry_after_seconds,
    })
}

fn audit_reason(reason: &AutoMergeReason) -> String {
    format!(
        "{}: {}",
        category_wire(reason.category),
        reason.detail.as_str()
    )
}

fn record_audit(target: &MergeTarget<'_>, details: AuditDetails<'_>) {
    let Some(ops) = target.runner.audit else {
        return;
    };
    ops.audit_auto_merge(&AutoMergeAudit {
        repository: target.params.repository.as_str(),
        number: target.params.number.get().get(),
        head_sha: target.pull.head_oid.as_str(),
        verdict: details.verdict,
        kind: details.kind,
        state: details.state,
        reasons: details.reasons,
    });
}

fn category_wire(category: AutoMergeCategory) -> &'static str {
    match category {
        AutoMergeCategory::Permission => "permission",
        AutoMergeCategory::Behavior => "behavior",
        AutoMergeCategory::Dependency => "dependency",
        AutoMergeCategory::TestIntegrity => "test_integrity",
        AutoMergeCategory::Eligibility => "eligibility",
    }
}

fn pending_state_name(state: PendingState) -> &'static str {
    match state {
        PendingState::Behind => "behind",
        PendingState::BranchUpdated => "branch_updated",
        PendingState::PullChanged => "pull_changed",
        PendingState::ChecksRunning => "checks_running",
        PendingState::MergeabilityUnknown => "mergeability_unknown",
        PendingState::ReviewThreadsUnresolved => "review_threads_unresolved",
        PendingState::Busy => "busy",
    }
}
