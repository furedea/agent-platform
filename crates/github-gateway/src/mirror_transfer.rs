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

/// What a push did to the remote's branch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PushEffect {
    /// The branch moved to the new commit.
    Moved,
    /// The branch was already at the new commit. Git changed nothing and did not check the lease.
    AlreadyThere,
}

/// Points the remote's branch at the new commit, only if it is still at the expected one, so a
/// push never overwrites work it has not seen.
pub(crate) async fn push_branch(mirror: &Mirror, update: &BranchUpdate<'_>) -> Outcome<PushEffect> {
    let branch = update.branch;
    let expected = update.expected.map_or("", ObjectId::as_str);
    let lease = format!("--force-with-lease=refs/heads/{branch}:{expected}");
    let refspec = format!("{}:refs/heads/{branch}", update.new_oid.as_str());
    let args = [
        "push",
        "--porcelain",
        "--no-verify",
        &lease,
        mirror.remote().url(),
        &refspec,
    ];
    let pushed = mirror.git().run_remote(mirror.remote(), &args).await;
    pushed
        .map(|report| effect_of(&report))
        .map_err(|failure| push_refusal(&failure))
}

/// What git's porcelain report says a push did: it flags a ref that was already up to date `=`.
fn effect_of(report: &[u8]) -> PushEffect {
    let up_to_date = String::from_utf8_lossy(report)
        .lines()
        .any(|line| line.starts_with("=\t"));
    if up_to_date {
        PushEffect::AlreadyThere
    } else {
        PushEffect::Moved
    }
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

/// The refusal for a push that did not go through. Git reports why on its output stream, in the
/// porcelain report, and what the remote said on its error stream.
fn push_refusal(failure: &GitFailure) -> Refusal {
    let says = |text| failure.mentions(text) || failure.stdout.contains(text);
    if says("stale info") {
        Refusal::gateway(
            ErrorCode::LeaseMismatch,
            "the branch changed on GitHub while the push was under way",
        )
    } else if says("rejected") || says("denied") {
        Refusal::push_declined(format!("GitHub declined the push: {}", failure.stderr))
    } else {
        Refusal::unavailable(format!("cannot push to GitHub: {}", failure.stderr))
    }
}
