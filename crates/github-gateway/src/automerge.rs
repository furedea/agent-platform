//! Pure eligibility, policy and diff checks shared by the Gateway and standalone CI client.

pub(crate) mod classify;
pub(crate) mod diff_scan;
pub(crate) mod evaluate;
pub(crate) mod floors;
pub(crate) mod glob;
pub(crate) mod limits;
mod lockfile;
mod manifest_parser;
pub(crate) mod policy;
pub(crate) mod version_bump;

pub(crate) use evaluate::{
    CheckRun, CommitStatus, EvaluationInput, PullRequestFacts, RequiredChecks, Verdict, evaluate,
};
pub(crate) use manifest_parser::CargoManifestPair;
