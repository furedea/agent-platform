//! Pure decision engine for `pr.auto_merge`: combines the hard-coded floors, trusted policy,
//! diff scan, change limits, required checks, mergeability, and review-thread state into one
//! fail-closed verdict.

use std::collections::BTreeMap;

use github_gateway_protocol::{
    AutoMergeCategory, AutoMergeDetail, AutoMergeKind, AutoMergeReason, PendingState, PrFile,
};

use super::floors::AllowedCommitType;
use super::limits::LimitViolation;
use super::manifest_parser::TomlManifestPair;
use super::policy::Policy;

mod checks;
mod decisions;

/// The longest detail in characters before protocol construction clips it.
const DETAIL_MAX_CHARS: usize = 500;
/// The most reasons a blocked verdict carries.
const REASONS_MAX: usize = 64;

/// One check run reported for the inspected head commit.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CheckRun<'a> {
    pub(crate) app_id: Option<u64>,
    /// The check name.
    pub(crate) name: &'a str,
    /// GitHub's check-run status (`completed`, `in_progress`, `queued`, ...).
    pub(crate) status: &'a str,
    /// GitHub's conclusion, absent until the check completes.
    pub(crate) conclusion: Option<&'a str>,
}

/// One commit status reported for the inspected head commit.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CommitStatus<'a> {
    /// The status context name.
    pub(crate) context: &'a str,
    /// GitHub's status state (`success`, `pending`, `failure`, `error`).
    pub(crate) state: &'a str,
}

/// Required status-check contexts declared by the base branch's rulesets.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct RequiredChecks {
    /// Required context names; an empty list is blocked as missing rules.
    pub(crate) contexts: Vec<String>,
    pub(crate) integrations: Vec<(String, u64)>,
}

/// Pull request facts read from GitHub's pull request metadata.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PullRequestFacts<'a> {
    /// GitHub's pull request state (`open` or `closed`).
    pub(crate) state: &'a str,
    /// Whether the pull request is a draft.
    pub(crate) draft: bool,
    /// The pull request title.
    pub(crate) title: &'a str,
    /// The pull request body, empty when absent.
    pub(crate) body: &'a str,
    /// The author's REST login, if present.
    pub(crate) author_login: Option<&'a str>,
    /// The author's account type (`User`, `Bot`, ...), if present.
    pub(crate) author_type: Option<&'a str>,
    /// The base branch name.
    pub(crate) base_ref: &'a str,
    /// The base commit SHA at the start of inspection.
    pub(crate) base_sha: &'a str,
    /// The inspected head commit SHA.
    pub(crate) head_sha: &'a str,
    /// GitHub's mergeability computation (`None` while unknown).
    pub(crate) mergeable: Option<bool>,
    /// GitHub's detailed mergeable state (`clean`, `behind`, `dirty`, ...).
    pub(crate) mergeable_state: Option<&'a str>,
    /// The number of files GitHub reports changed.
    pub(crate) changed_files: u64,
}

impl PullRequestFacts<'_> {
    pub(crate) fn is_renovate(self) -> bool {
        self.author_type == Some("Bot")
            && self
                .author_login
                .is_some_and(|login| login.eq_ignore_ascii_case("renovate[bot]"))
    }
}

/// Every input `evaluate` needs.
#[derive(Debug)]
pub(crate) struct EvaluationInput<'a> {
    /// Trusted local policy.
    pub(crate) policy: &'a Policy,
    pub(crate) repository: &'a str,
    pub(crate) labels: &'a [String],
    /// Pull request metadata.
    pub(crate) pull: PullRequestFacts<'a>,
    /// Changed files from GitHub's paginated files endpoint.
    pub(crate) files: &'a [PrFile],
    /// The pull request's unified diff.
    pub(crate) diff: &'a str,
    /// Full base/head contents of modified TOML manifests (`Cargo.toml`, `pyproject.toml`) for
    /// exact TOML table resolution.
    pub(crate) toml_manifests: &'a BTreeMap<String, TomlManifestPair>,
    /// Check runs for the inspected head commit.
    pub(crate) checks: &'a [CheckRun<'a>],
    /// Combined commit statuses for the inspected head commit.
    pub(crate) statuses: &'a [CommitStatus<'a>],
    /// Required checks declared by the base branch's rulesets.
    pub(crate) required_checks: &'a RequiredChecks,
    /// Number of unresolved review threads on the pull request.
    pub(crate) unresolved_threads: usize,
}

/// The pure evaluation verdict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// Hard blocks prevent auto-merge until a human reviews or fixes the pull request.
    Blocked {
        /// Distinct blocking reasons, in discovery order.
        reasons: Vec<AutoMergeReason>,
    },
    /// The pull request may become eligible after the wait named by `state`.
    Pending {
        /// Why the pull request is not ready yet.
        state: PendingState,
        /// Suggested delay in seconds before asking again.
        retry_after_seconds: u64,
    },
    /// All checks passed and the pull request is eligible for auto-merge as `kind`.
    Eligible {
        /// The kind under which it is eligible.
        kind: AutoMergeKind,
    },
}

struct Analysis<'i, 'a> {
    input: &'i EvaluationInput<'a>,
    policy: &'i Policy,
    kind: Option<AutoMergeKind>,
    commit_type: Option<AllowedCommitType>,
    renovate_ok: bool,
    reasons: Reasons,
    pending: Vec<PendingState>,
}

/// Evaluates one pull request using only its fetched facts and the pure policy core.
pub(crate) fn evaluate(input: &EvaluationInput<'_>) -> Verdict {
    analyze(input, true)
}

pub(crate) fn evaluate_static(input: &EvaluationInput<'_>) -> Verdict {
    analyze(input, false)
}

fn analyze(input: &EvaluationInput<'_>, full: bool) -> Verdict {
    let policy = input.policy;
    if let Some(reason) = policy.exclusion(input.repository, input.labels) {
        return blocked_one(AutoMergeCategory::Eligibility, reason);
    }
    let mut analysis = Analysis {
        input,
        policy,
        kind: None,
        commit_type: None,
        renovate_ok: false,
        reasons: Reasons::default(),
        pending: Vec::new(),
    };

    decisions::evaluate_pull_state(&mut analysis);
    decisions::analyze_commit_type(&mut analysis);
    decisions::analyze_renovate(&mut analysis);
    decisions::analyze_paths(&mut analysis);
    decisions::analyze_diff_and_limits(&mut analysis);
    if full {
        checks::analyze_checks(&mut analysis);
        checks::analyze_mergeability(&mut analysis);
        checks::analyze_waiting(&mut analysis);
    }
    finish_analysis(analysis)
}

fn finish_analysis(analysis: Analysis<'_, '_>) -> Verdict {
    if !is_empty(&analysis.reasons) {
        return Verdict::Blocked {
            reasons: finish_reasons(analysis.reasons),
        };
    }
    match choose_pending(&analysis.pending) {
        Some(state) => Verdict::Pending {
            state,
            retry_after_seconds: retry_after(state),
        },
        None => match analysis.kind {
            Some(kind) => Verdict::Eligible { kind },
            None => blocked_one(
                AutoMergeCategory::Eligibility,
                "pull request has no eligible auto-merge kind",
            ),
        },
    }
}

fn blocked_one(category: AutoMergeCategory, detail: impl AsRef<str>) -> Verdict {
    let mut reasons = Reasons::default();
    push_reason(&mut reasons, category, detail);
    Verdict::Blocked {
        reasons: finish_reasons(reasons),
    }
}

#[cfg(test)]
mod tests;
fn choose_pending(pending: &[PendingState]) -> Option<PendingState> {
    const ORDER: [PendingState; 4] = [
        PendingState::Behind,
        PendingState::MergeabilityUnknown,
        PendingState::ChecksRunning,
        PendingState::ReviewThreadsUnresolved,
    ];
    ORDER
        .into_iter()
        .find(|candidate| pending.contains(candidate))
}

fn retry_after(state: PendingState) -> u64 {
    match state {
        PendingState::Behind
        | PendingState::PullChanged
        | PendingState::BranchUpdated
        | PendingState::ReviewThreadsUnresolved => 60,
        PendingState::ChecksRunning => 30,
        PendingState::MergeabilityUnknown => 10,
        PendingState::Busy => 15,
    }
}

fn kind_enabled(analysis: &Analysis<'_, '_>, kind: AutoMergeKind) -> bool {
    analysis.policy.allows(kind)
}

fn category_label(category: AutoMergeCategory) -> &'static str {
    match category {
        AutoMergeCategory::Permission => "A",
        AutoMergeCategory::Behavior => "B",
        AutoMergeCategory::Dependency => "C",
        AutoMergeCategory::TestIntegrity => "D",
        AutoMergeCategory::Eligibility => "E",
    }
}

fn commit_label(commit_type: AllowedCommitType) -> &'static str {
    match commit_type {
        AllowedCommitType::Docs => "docs",
        AllowedCommitType::Test => "test",
        AllowedCommitType::Chore => "chore",
        AllowedCommitType::Refactor => "refactor",
    }
}

#[derive(Default)]
struct Reasons {
    items: Vec<AutoMergeReason>,
}

fn push_reason(reasons: &mut Reasons, category: AutoMergeCategory, detail: impl AsRef<str>) {
    if reasons.items.len() >= REASONS_MAX {
        return;
    }
    let Some(detail) = bounded_detail(detail.as_ref()) else {
        return;
    };
    let reason = AutoMergeReason { category, detail };
    if reasons.items.contains(&reason) {
        return;
    }
    reasons.items.push(reason);
}

fn is_empty(reasons: &Reasons) -> bool {
    reasons.items.is_empty()
}

fn finish_reasons(mut reasons: Reasons) -> Vec<AutoMergeReason> {
    if !reasons.items.is_empty() {
        return reasons.items;
    }
    if let Some(detail) = bounded_detail("auto-merge is blocked") {
        reasons.items.push(AutoMergeReason {
            category: AutoMergeCategory::Eligibility,
            detail,
        });
    }
    reasons.items
}

fn bounded_detail(raw: &str) -> Option<AutoMergeDetail> {
    let cleaned: String = raw
        .chars()
        .map(|ch| if is_unprintable(ch) { '?' } else { ch })
        .take(DETAIL_MAX_CHARS)
        .collect();
    let text = if cleaned.is_empty() {
        String::from("auto-merge is blocked")
    } else {
        cleaned
    };
    AutoMergeDetail::try_from(text).ok()
}

fn is_unprintable(ch: char) -> bool {
    ch.is_control()
        || matches!(
            ch,
            '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}' | '\u{061C}'
        )
}
