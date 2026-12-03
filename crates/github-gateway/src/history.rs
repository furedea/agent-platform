//! Questions about how a pushed commit relates to the history the remote already has.

use github_gateway_protocol::ObjectId;

use crate::error::{Outcome, Refusal};
use crate::mirror::Mirror;

/// Whether `new_oid` shares history with the remote: some commit of it is one the remote holds, or
/// the remote holds nothing yet. The branches are never put on a command line, so a repository
/// with any number of them is checked the same way.
pub(crate) async fn connects_to_remote(mirror: &Mirror, new_oid: &ObjectId) -> Outcome<bool> {
    if !has_branches(mirror).await? {
        return Ok(true);
    }
    let all = count_commits(mirror, &[new_oid.as_str()]).await?;
    let new = count_commits(mirror, &[new_oid.as_str(), "--not", "--branches"]).await?;
    Ok(new < all)
}

/// Whether the mirror has a branch.
async fn has_branches(mirror: &Mirror) -> Outcome<bool> {
    let args = [
        "for-each-ref",
        "--count=1",
        "--format=%(objectname)",
        "refs/heads/",
    ];
    let listed = mirror.git().run(&args).await.map_err(|failure| {
        Refusal::internal(format!("cannot list the mirror: {}", failure.stderr))
    })?;
    Ok(!listed.is_empty())
}

/// The number of commits `git rev-list` finds for `revisions`.
async fn count_commits(mirror: &Mirror, revisions: &[&str]) -> Outcome<u64> {
    let mut args = vec!["rev-list", "--count"];
    args.extend_from_slice(revisions);
    let counted = mirror.git().run(&args).await.map_err(|failure| {
        Refusal::internal(format!("cannot compare histories: {}", failure.stderr))
    })?;
    String::from_utf8_lossy(&counted)
        .trim()
        .parse()
        .map_err(|_| Refusal::internal("git printed something that is not a count"))
}

/// Whether `ancestor` is `descendant` or one of its ancestors, so moving a branch from `ancestor`
/// to `descendant` is a fast-forward.
pub(crate) async fn is_ancestor(
    mirror: &Mirror,
    ancestor: &ObjectId,
    descendant: &ObjectId,
) -> Outcome<bool> {
    let args = [
        "merge-base",
        "--is-ancestor",
        ancestor.as_str(),
        descendant.as_str(),
    ];
    exit_is_zero(mirror, &args).await
}

/// Runs a git question that answers by exit status: 0 is yes, 1 is no, anything else is a failure
/// of the Gateway.
async fn exit_is_zero(mirror: &Mirror, args: &[&str]) -> Outcome<bool> {
    match mirror.git().run(args).await {
        Ok(_) => Ok(true),
        Err(failure) if failure.code == Some(1) => Ok(false),
        Err(failure) => Err(Refusal::internal(format!(
            "cannot compare histories: {}",
            failure.stderr
        ))),
    }
}
