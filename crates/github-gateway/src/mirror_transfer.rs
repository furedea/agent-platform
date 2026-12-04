//! Moving commits between a mirror and its remote, and out to an agent.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use github_gateway_protocol::{ErrorCode, ObjectId};

use crate::error::{Outcome, Refusal};
use crate::git::GitFailure;
use crate::mirror::Mirror;

/// A branch moving from where the remote has it to a new commit.
#[derive(Debug)]
pub(crate) struct BranchUpdate<'a> {
    /// The branch.
    pub(crate) branch: &'a str,
    /// Where the remote must have it, or `None` when it must not exist.
    pub(crate) expected: Option<&'a ObjectId>,
    /// Where it will be.
    pub(crate) new_oid: &'a ObjectId,
}

/// Points the remote's branch at the new commit, only if it is still at the expected one, so a
/// push never overwrites work it has not seen.
pub(crate) async fn push_branch(mirror: &Mirror, update: &BranchUpdate<'_>) -> Outcome<()> {
    let branch = update.branch;
    let expected = update.expected.map_or("", ObjectId::as_str);
    let lease = format!("--force-with-lease=refs/heads/{branch}:{expected}");
    let refspec = format!("{}:refs/heads/{branch}", update.new_oid.as_str());
    let args = [
        "push",
        "--quiet",
        "--no-verify",
        &lease,
        mirror.remote().url(),
        &refspec,
    ];
    let pushed = mirror.git().run_remote(mirror.remote(), &args).await;
    pushed.map(|_| ()).map_err(|failure| push_refusal(&failure))
}

/// A bundle of the mirror's `branches`, in base64. Git writes the bundle to a pipe that is read
/// up to `max_bytes`, so a larger bundle stops the command and is refused without being held in
/// memory or written to disk.
pub(crate) async fn bundle_of(
    mirror: &Mirror,
    branches: &[&str],
    max_bytes: usize,
) -> Outcome<String> {
    let refs: Vec<String> = branches
        .iter()
        .map(|branch| format!("refs/heads/{branch}"))
        .collect();
    let mut args = vec!["bundle", "create", "--quiet", "-"];
    args.extend(refs.iter().map(String::as_str));
    let created = mirror.git().run_capped(&args, max_bytes).await;
    created
        .map(|bundle| STANDARD.encode(bundle))
        .map_err(|failure| bundle_refusal(&failure, max_bytes))
}

/// The refusal for a bundle that could not be made: too large, or a failure of git.
fn bundle_refusal(failure: &GitFailure, max_bytes: usize) -> Refusal {
    if failure.is_over_limit() {
        Refusal::gateway(
            ErrorCode::PayloadTooLarge,
            format!("the bundle is larger than the {max_bytes} bytes the Gateway returns"),
        )
    } else {
        Refusal::internal(format!("cannot create the bundle: {}", failure.stderr))
    }
}

/// The refusal for a push that did not go through.
fn push_refusal(failure: &GitFailure) -> Refusal {
    if failure.mentions("stale info") {
        Refusal::gateway(
            ErrorCode::LeaseMismatch,
            "the branch changed on GitHub while the push was under way",
        )
    } else if failure.mentions("rejected") || failure.mentions("denied") {
        Refusal::push_declined(format!("GitHub declined the push: {}", failure.stderr))
    } else {
        Refusal::unavailable(format!("cannot push to GitHub: {}", failure.stderr))
    }
}
