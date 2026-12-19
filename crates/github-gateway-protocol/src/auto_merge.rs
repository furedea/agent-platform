//! Types for `pr.auto_merge`: the Gateway's independent eligibility check and head-pinned squash
//! merge.

use serde::{Deserialize, Serialize};

use crate::account::Repository;
use crate::git::ObjectId;
use crate::github::IssueNumber;
use crate::list::UniqueList;
use crate::text::BoundedText;

/// The maximum length of one auto-merge blocking reason detail.
const DETAIL_MAX: usize = 512;
/// The maximum number of blocking reasons returned in one response.
const REASONS_MAX: usize = 64;

/// A concise, single-reason explanation of why auto-merge was blocked (1 to 512 characters).
pub type AutoMergeDetail = BoundedText<DETAIL_MAX>;

/// Parameters of `pr.auto_merge`: names only the target pull request so the Gateway owns the
/// decision, merge method, and head commit pin.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PrAutoMergeParams {
    /// Suppress both GitHub writes, including branch updates.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dry_run: bool,
    /// The repository of the pull request.
    pub repository: Repository,
    /// The pull request to evaluate and, if eligible, squash-merge.
    pub number: IssueNumber,
}

/// The kind of pull request an auto-merge policy may allow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AutoMergeKind {
    /// `docs:` documentation-only changes with the stricter size limits.
    Docs,
    /// `test:` test-only changes.
    Test,
    /// `refactor:` small non-breaking refactors.
    Refactor,
    /// Renovate `chore:` patch/minor dependency updates.
    Renovate,
}

impl AutoMergeKind {
    /// The lowercase wire name of this kind.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Docs => "docs",
            Self::Test => "test",
            Self::Refactor => "refactor",
            Self::Renovate => "renovate",
        }
    }
}

/// The five hard-block categories (A through E) that force manual review.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AutoMergeCategory {
    /// Category A: permissions, security boundaries, workflows, and auto-merge policy itself.
    Permission,
    /// Category B: AI behaviour, skills, linters, formatters, and verification rules.
    Behavior,
    /// Category C: external dependencies and infrastructure files.
    Dependency,
    /// Category D: test weakening, suppression directives, or change-size anomalies.
    TestIntegrity,
    /// Category E: disallowed commit type, missing/non-success checks, unresolved reviews, or brake.
    Eligibility,
}

/// One hard-block reason returned when auto-merge refuses to merge a pull request.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AutoMergeReason {
    /// Which hard-block category triggered.
    pub category: AutoMergeCategory,
    /// A concise human-readable description without secrets or control characters.
    pub detail: AutoMergeDetail,
}

/// The outcome of `pr.auto_merge`.
#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case", deny_unknown_fields)]
pub enum AutoMergeOutcome {
    /// A dry run found the inspected commit eligible.
    Eligible {
        /// The pull request.
        number: IssueNumber,
        /// The inspected head commit.
        head_sha: ObjectId,
        /// The eligible PR type.
        kind: AutoMergeKind,
    },
    /// The pull request was squash-merged at the inspected head commit.
    Merged(AutoMergeMerged),
    /// The pull request was not merged and requires human review or fixes.
    Blocked(AutoMergeBlocked),
    /// The pull request was not merged yet; retry the same request after `retry_after_seconds`.
    Pending(AutoMergePending),
}

/// Details of a pull request that `pr.auto_merge` squash-merged.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AutoMergeMerged {
    /// The pull request number.
    pub number: IssueNumber,
    /// The pull request URL.
    pub url: String,
    /// The inspected head commit pinned as `sha` on the merge call.
    pub head_sha: ObjectId,
    /// The resulting squash commit SHA returned by GitHub.
    pub merge_sha: ObjectId,
    /// The kind under which it was eligible and merged.
    pub kind: AutoMergeKind,
}

/// Details of a pull request that `pr.auto_merge` refused to merge.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AutoMergeBlocked {
    /// The pull request number.
    pub number: IssueNumber,
    /// The head commit that was inspected.
    pub head_sha: ObjectId,
    /// One to 64 distinct reasons why auto-merge was blocked.
    pub reasons: UniqueList<AutoMergeReason, REASONS_MAX>,
}

/// Details of a pull request that `pr.auto_merge` deferred.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AutoMergePending {
    /// The pull request number.
    pub number: IssueNumber,
    /// The head commit that was inspected.
    pub head_sha: ObjectId,
    /// Why the pull request is waiting.
    pub state: PendingState,
    /// Suggested delay in seconds before asking again.
    pub retry_after_seconds: u64,
}

/// Why `pr.auto_merge` returned [`AutoMergeOutcome::Pending`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PendingState {
    /// Behind the base branch, with no update requested.
    Behind,
    /// The branch was updated or one of the branch tips moved during inspection.
    BranchUpdated,
    /// Metadata changed while inspecting an otherwise unchanged pair of commits.
    PullChanged,
    /// One or more required checks are still running or queued.
    ChecksRunning,
    /// GitHub has not finished computing mergeability yet.
    MergeabilityUnknown,
    /// One or more review threads on the pull request are still unresolved.
    ReviewThreadsUnresolved,
    /// Another `pr.auto_merge` request holds the per-repository serialisation lock.
    Busy,
}
