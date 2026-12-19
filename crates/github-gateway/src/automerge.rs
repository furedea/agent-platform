//! Pure policy, path-classification, size-limit, suppression-scan, version-bump, and decision
//! core for `pr.auto_merge` (Phase 2-2 PR 2: read-only evaluation; no merge capability is wired
//! yet).

pub(crate) mod classify;
pub(crate) mod diff_scan;
pub(crate) mod evaluate;
pub(crate) mod floors;
pub(crate) mod glob;
pub(crate) mod limits;
pub(crate) mod policy;
pub(crate) mod version_bump;

pub(crate) use evaluate::{
    CheckRun, CommitStatus, EvaluationInput, PullRequestFacts, RequiredChecks, Verdict, evaluate,
};
