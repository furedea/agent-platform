//! Ready-made situations: a repository with a branch an agent has committed to.

use serde_json::{Value, json};

use super::git_fixture::{Prepared, Work};
use super::harness::{Harness, Options, REPO};

/// The branch the agent in these tests works on, and its name as it appears in a URL.
pub(crate) const BRANCH: &str = "feat/work";
pub(crate) const BRANCH_IN_URL: &str = "feat%2Fwork";

/// A Gateway whose repository exists on GitHub (default branch `main`, no rules) and as a remote.
pub(crate) async fn with_repository() -> (Harness, Work) {
    let harness = Harness::start().await;
    let work = harness.remotes.create(REPO);
    harness.stub_repository(REPO, "main");
    harness.stub_rules(BRANCH_IN_URL, &json!([]));
    (harness, work)
}

/// Like [`with_repository`], with pushes that change workflow files waiting for the owner.
pub(crate) async fn with_step_up_repository() -> (Harness, Work) {
    let harness = Harness::start_with(&Options {
        step_up: true,
        ..Options::default()
    })
    .await;
    let work = harness.remotes.create(REPO);
    harness.stub_repository(REPO, "main");
    harness.stub_rules(BRANCH_IN_URL, &json!([]));
    (harness, work)
}

/// Like [`with_step_up_repository`], with inline step-up approval during `git.push`.
pub(crate) async fn with_inline_step_up_repository() -> (Harness, Work) {
    let harness = Harness::start_with(&Options {
        step_up: true,
        step_up_mode: Some("inline"),
        ..Options::default()
    })
    .await;
    let work = harness.remotes.create(REPO);
    harness.stub_repository(REPO, "main");
    harness.stub_rules(BRANCH_IN_URL, &json!([]));
    (harness, work)
}

/// Commits a file on [`BRANCH`] and bundles what the remote lacks.
pub(crate) fn feature_commit(work: &Work, file: &str, content: &str) -> Prepared {
    work.branch_from(BRANCH, "main");
    work.commit(file, content);
    work.prepare(&format!("main..{BRANCH}"), BRANCH)
}

/// The request that pushes `prepared` to `branch`.
pub(crate) fn push_request(prepared: &Prepared, branch: &str, lease: &Value) -> Value {
    json!({
        "op": "git.push",
        "params": {
            "repository": REPO,
            "branch": branch,
            "bundle": prepared.bundle,
            "new_oid": prepared.new_oid,
            "lease": lease,
        },
    })
}

pub(crate) fn absent() -> Value {
    json!({ "expect": "absent" })
}

pub(crate) fn at(oid: &str) -> Value {
    json!({ "expect": "at", "oid": oid })
}
