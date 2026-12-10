//! Moving commits between a mirror and its remote, and out to an agent.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use github_gateway_protocol::{ErrorCode, ObjectId};

use crate::error::{Outcome, Refusal};
use crate::git::{GitFailure, Remote};
use crate::mirror::Mirror;
use crate::token::Token;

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
    push_branch_to(mirror, mirror.remote(), update).await
}

/// Like [`push_branch`], with `token` in place of the write token: the step-up token of an
/// approved push.
pub(crate) async fn push_branch_with(
    mirror: &Mirror,
    token: Token,
    update: &BranchUpdate<'_>,
) -> Outcome<PushEffect> {
    let remote = Remote::new(mirror.remote().url().to_owned(), token);
    push_branch_to(mirror, &remote, update).await
}

async fn push_branch_to(
    mirror: &Mirror,
    remote: &Remote,
    update: &BranchUpdate<'_>,
) -> Outcome<PushEffect> {
    let branch = update.branch;
    let expected = update.expected.map_or("", ObjectId::as_str);
    let lease = format!("--force-with-lease=refs/heads/{branch}:{expected}");
    let refspec = format!("{}:refs/heads/{branch}", update.new_oid.as_str());
    let args = [
        "push",
        "--porcelain",
        "--no-verify",
        &lease,
        remote.url(),
        &refspec,
    ];
    let pushed = mirror.git().run_remote(remote, &args).await;
    pushed
        .map(|report| effect_of(&report))
        .map_err(|failure| push_refusal(&failure))
}

/// What git's porcelain report says a push did: it flags a ref that was already up to date `=`.
fn effect_of(report: &[u8]) -> PushEffect {
    let report = String::from_utf8_lossy(report);
    if ref_statuses(&report).any(|(flag, _)| flag == "=") {
        PushEffect::AlreadyThere
    } else {
        PushEffect::Moved
    }
}

/// The ref status lines of git's porcelain push report, as flag and summary. Each reads
/// `<flag>\t<from>:<to>\t<summary>`, and a ref name holds no tab, so lines such as `To <url>`
/// are left out.
fn ref_statuses(report: &str) -> impl Iterator<Item = (&str, &str)> {
    report.lines().filter_map(|line| {
        let mut fields = line.splitn(3, '\t');
        let flag = fields.next()?;
        let _refs = fields.next()?;
        Some((flag, fields.next()?))
    })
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

/// The refusal for a push that did not go through. Git reports why on its output stream, as the
/// summary of the rejected ref (`!`) in the porcelain report, and what the remote said on its
/// error stream. The rest of the report names the repository and branch, which say nothing.
fn push_refusal(failure: &GitFailure) -> Refusal {
    let rejection = ref_statuses(&failure.stdout)
        .find(|(flag, _)| *flag == "!")
        .map_or("", |(_, summary)| summary);
    let says = |text| rejection.contains(text) || failure.mentions(text);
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

#[cfg(test)]
mod tests {
    use github_gateway_protocol::ErrorCause;

    use super::*;

    #[test]
    fn a_push_failure_is_classified_by_the_rejected_refs_summary_not_by_the_names_in_the_report() {
        let failure = GitFailure {
            stderr: "error: failed to push some refs".to_owned(),
            stdout: "To https://github.com/o/rejected-denied.git\n\
                     !\tabc:refs/heads/feat/rejected-denied\t[remote failure] (remote failed to report status)\n"
                .to_owned(),
            code: Some(1),
        };

        assert_eq!(
            push_refusal(&failure).cause(),
            ErrorCause::Gateway(ErrorCode::GithubUnavailable)
        );
    }
}
