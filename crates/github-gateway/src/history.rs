//! Questions about how a pushed commit relates to the history the remote already has.

use github_gateway_protocol::ObjectId;

use crate::error::{Outcome, Refusal};
use crate::mirror::Mirror;

/// Whether `new_oid` shares history with the remote: it descends from a commit the remote holds,
/// or the remote holds nothing yet.
pub(crate) async fn connects_to_remote(mirror: &Mirror, new_oid: &ObjectId) -> Outcome<bool> {
    let tips = mirror.tips().await?;
    let mut args = vec!["merge-base", new_oid.as_str()];
    args.extend(tips.iter().map(ObjectId::as_str));
    if tips.is_empty() {
        Ok(true)
    } else {
        exit_is_zero(mirror, &args).await
    }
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
