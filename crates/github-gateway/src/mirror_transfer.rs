//! Moving commits between a mirror and its remote, and out to an agent.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use github_gateway_protocol::{ErrorCode, ObjectId};

use crate::error::{Outcome, Refusal};
use crate::git::GitFailure;
use crate::mirror::{Mirror, internal};

/// The scratch file a bundle for an agent is built in, inside the mirror.
const OUTGOING_FILE: &str = "outgoing.bundle";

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

/// A bundle of the mirror's `branches`, in base64. The bundle is built in a file, so a bundle
/// of more than `max_bytes` is refused without being held in memory.
pub(crate) async fn bundle_of(
    mirror: &Mirror,
    branches: &[&str],
    max_bytes: usize,
) -> Outcome<String> {
    let file = mirror.git().dir().join(OUTGOING_FILE);
    let created = create_bundle(mirror, branches, &file).await;
    let read = match created {
        Ok(()) => read_bundle(&file, max_bytes).await,
        Err(refusal) => Err(refusal),
    };
    // The scratch file is rewritten for every bundle, so a failure to remove it is harmless.
    let _ = tokio::fs::remove_file(&file).await;
    read.map(|bytes| STANDARD.encode(bytes))
}

async fn create_bundle(mirror: &Mirror, branches: &[&str], file: &std::path::Path) -> Outcome<()> {
    let refs: Vec<String> = branches
        .iter()
        .map(|branch| format!("refs/heads/{branch}"))
        .collect();
    let target = file.to_string_lossy();
    let mut args = vec!["bundle", "create", "--quiet", target.as_ref()];
    args.extend(refs.iter().map(String::as_str));
    let created = mirror.git().run(&args).await;
    created
        .map(|_| ())
        .map_err(|failure| internal("cannot create the bundle", &failure))
}

/// The bytes of a bundle file, if there are at most `max_bytes` of them.
async fn read_bundle(file: &std::path::Path, max_bytes: usize) -> Outcome<Vec<u8>> {
    let length = tokio::fs::metadata(file)
        .await
        .map_err(|error| Refusal::internal(format!("cannot read the bundle: {error}")))?
        .len();
    if length > u64::try_from(max_bytes).unwrap_or(u64::MAX) {
        return Err(Refusal::gateway(
            ErrorCode::PayloadTooLarge,
            format!("the bundle is larger than the {max_bytes} bytes the Gateway returns"),
        ));
    }
    tokio::fs::read(file)
        .await
        .map_err(|error| Refusal::internal(format!("cannot read the bundle: {error}")))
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
