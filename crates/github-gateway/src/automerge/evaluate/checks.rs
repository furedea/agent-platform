use github_gateway_protocol::{AutoMergeCategory, PendingState};

use super::{Analysis, CheckRun, CommitStatus, EvaluationInput, push_reason};

pub(super) fn analyze_checks(analysis: &mut Analysis<'_, '_>) {
    if analysis.input.required_checks.contexts.is_empty() {
        push_reason(
            &mut analysis.reasons,
            AutoMergeCategory::Eligibility,
            format!(
                "the base branch {} has no required status checks configured",
                analysis.input.pull.base_ref
            ),
        );
        return;
    }
    let pending = check_all_required(analysis);
    if pending {
        analysis.pending.push(PendingState::ChecksRunning);
    }
}

fn check_all_required(analysis: &mut Analysis<'_, '_>) -> bool {
    let mut pending = false;
    for context in &analysis.input.required_checks.contexts {
        pending |= check_required_context(analysis, context);
    }
    for (context, id) in &analysis.input.required_checks.integrations {
        require_integration(analysis, context, *id);
    }
    if analysis.renovate_ok {
        pending |= check_dependency_review(analysis);
    }
    pending
}

const DEPENDENCY_REVIEW_CONTEXTS: &[&str] = &[
    "dependency-review",
    "dependency-review / Review dependencies",
];

fn check_dependency_review(analysis: &mut Analysis<'_, '_>) -> bool {
    let mut found = false;
    let mut pending = false;
    for &context in DEPENDENCY_REVIEW_CONTEXTS {
        let is_pending = inspect_dependency_review_context(analysis, context);
        found |= is_pending.is_some();
        pending |= is_pending.unwrap_or(false);
    }
    if !found {
        record_check_outcome(analysis, "dependency-review", &ContextOutcome::Missing);
    }
    pending
}

fn inspect_dependency_review_context(
    analysis: &mut Analysis<'_, '_>,
    context: &str,
) -> Option<bool> {
    let outcome = context_outcome(analysis.input, context);
    match outcome {
        ContextOutcome::Missing => None,
        ContextOutcome::Pending => Some(true),
        ContextOutcome::Failed | ContextOutcome::Success => {
            record_check_outcome(analysis, context, &outcome);
            Some(false)
        }
    }
}

fn require_integration(analysis: &mut Analysis<'_, '_>, context: &str, id: u64) {
    if !analysis
        .input
        .checks
        .iter()
        .any(|run| run.name == context && run.app_id == Some(id))
    {
        record_check_outcome(analysis, context, &ContextOutcome::Missing);
    }
}

fn check_required_context(analysis: &mut Analysis<'_, '_>, context: &str) -> bool {
    let outcome = context_outcome(analysis.input, context);
    if matches!(outcome, ContextOutcome::Pending) {
        return true;
    }
    record_check_outcome(analysis, context, &outcome);
    false
}

fn record_check_outcome(analysis: &mut Analysis<'_, '_>, context: &str, outcome: &ContextOutcome) {
    match outcome {
        ContextOutcome::Missing => push_reason(
            &mut analysis.reasons,
            AutoMergeCategory::Eligibility,
            format!(
                "required check {context} has not reported for head commit {}",
                analysis.input.pull.head_sha
            ),
        ),
        ContextOutcome::Failed => push_reason(
            &mut analysis.reasons,
            AutoMergeCategory::Eligibility,
            format!("required check {context} did not succeed"),
        ),
        ContextOutcome::Pending | ContextOutcome::Success => {}
    }
}

enum ContextOutcome {
    Missing,
    Failed,
    Pending,
    Success,
}

fn context_outcome(input: &EvaluationInput<'_>, context: &str) -> ContextOutcome {
    let mut matched = false;
    let mut failed = false;
    let mut running = false;
    for run in input.checks.iter().filter(|run| run.name == context) {
        matched = true;
        grade_check_run(run, &mut failed, &mut running);
    }
    for status in input
        .statuses
        .iter()
        .filter(|status| status.context == context)
    {
        matched = true;
        grade_status(status, &mut failed, &mut running);
    }
    if !matched {
        ContextOutcome::Missing
    } else if failed {
        ContextOutcome::Failed
    } else if running {
        ContextOutcome::Pending
    } else {
        ContextOutcome::Success
    }
}

fn grade_check_run(run: &CheckRun<'_>, failed: &mut bool, running: &mut bool) {
    if run.status != "completed" {
        *running = true;
        return;
    }
    if run.conclusion != Some("success") {
        *failed = true;
    }
}

fn grade_status(status: &CommitStatus<'_>, failed: &mut bool, running: &mut bool) {
    if status.state == "success" {
        return;
    }
    if status.state == "pending" {
        *running = true;
        return;
    }
    *failed = true;
}

pub(super) fn analyze_mergeability(analysis: &mut Analysis<'_, '_>) {
    let merged = mergeability_pending(analysis);
    if merged {
        analysis.pending.push(PendingState::MergeabilityUnknown);
    }
}

fn mergeability_pending(analysis: &mut Analysis<'_, '_>) -> bool {
    let pull = analysis.input.pull;
    let state = pull.mergeable_state;
    if state == Some("behind") {
        return false;
    }
    if state == Some("clean") {
        return check_clean_mergeable(analysis);
    }
    if state == Some("blocked") && blocked_explained_by_pending(analysis) {
        return check_clean_mergeable(analysis);
    }
    let blocked = state.is_some_and(is_blocked_mergeable_state);
    if blocked {
        record_blocked_mergeable(analysis, state);
        return false;
    }
    if matches!(state, Some("unknown") | None) || state.is_some() {
        return check_unknown_mergeable(analysis);
    }
    false
}

fn check_clean_mergeable(analysis: &mut Analysis<'_, '_>) -> bool {
    if analysis.input.pull.mergeable == Some(false) {
        push_not_mergeable(analysis);
        return false;
    }
    analysis.input.pull.mergeable.is_none()
}

fn check_unknown_mergeable(analysis: &mut Analysis<'_, '_>) -> bool {
    if analysis.input.pull.mergeable == Some(false) {
        push_not_mergeable(analysis);
        return false;
    }
    true
}

fn push_not_mergeable(analysis: &mut Analysis<'_, '_>) {
    push_reason(
        &mut analysis.reasons,
        AutoMergeCategory::Eligibility,
        "GitHub reports the pull request as not mergeable",
    );
}

fn is_blocked_mergeable_state(state: &str) -> bool {
    matches!(state, "dirty" | "draft" | "blocked" | "unstable")
}

fn blocked_explained_by_pending(analysis: &Analysis<'_, '_>) -> bool {
    analysis.pending.contains(&PendingState::ChecksRunning) || analysis.input.unresolved_threads > 0
}

fn record_blocked_mergeable(analysis: &mut Analysis<'_, '_>, state: Option<&str>) {
    let detail = match state {
        Some("dirty") => "pull request has merge conflicts with the base branch",
        Some("draft") => "pull request is a draft",
        Some("blocked") => "GitHub reports the pull request as blocked by branch protection",
        Some("unstable") => {
            "GitHub reports the pull request as unstable because a non-required check failed"
        }
        Some(_) | None => "GitHub reports an unknown pull request mergeability state",
    };
    push_reason(
        &mut analysis.reasons,
        AutoMergeCategory::Eligibility,
        detail,
    );
}

pub(super) fn analyze_waiting(analysis: &mut Analysis<'_, '_>) {
    if analysis.input.unresolved_threads > 0 {
        analysis.pending.push(PendingState::ReviewThreadsUnresolved);
    }
    let behind = analysis.input.pull.mergeable_state == Some("behind");
    if behind {
        analysis.pending.push(PendingState::Behind);
    }
}
