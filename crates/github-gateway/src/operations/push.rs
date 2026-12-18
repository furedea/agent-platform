//! `git.push`: pushing an agent's branch from a bundle, with a lease.
//!
//! The agent's worktree is never touched. Its commits arrive as bundle bytes, are checked in the
//! Gateway's own mirror, and are pushed from there with the Gateway's credential. A push whose new
//! commits change workflow files waits for the owner's approval instead, when step-up approval is
//! configured (furedea/agent-platform#13).

use github_gateway_protocol::{
    ApprovalId, ApprovalPending, ErrorCode, GitPushOutcome, GitPushParams, GitPushResult, ObjectId,
    PushLease,
};
use serde_json::{Value, json};

use super::{Operations, approval, from_github, refuse_secret, text_at, without_nulls};
use crate::bundle_import::{import_bundle, invalid};
use crate::config::StepUpMode;
use crate::error::{Outcome, Refusal};
use crate::github_client::{encode_segment, get_pages, repo_path};
use crate::history::{connects_to_remote, is_ancestor};
use crate::mirror::{Mirror, quarantine, release_quarantine};
use crate::mirror_transfer::{BranchUpdate, PushEffect, push_branch};
use crate::new_content::refuse_secrets_in_new_content;
use crate::push_ledger::BranchAddress;
use crate::workflow_changes::review_new_commits;

/// The rules that bear on a push, as GitHub reports the rules of a branch.
struct BranchRules {
    types: Vec<String>,
}

/// A push that has passed the checks that need only the remote branch's state.
pub(super) struct PlannedPush<'a> {
    pub(super) params: &'a GitPushParams,
    remote_tip: Option<ObjectId>,
    rules: BranchRules,
}

/// A planned push and the mirror it works in, quarantined until [`close_session`].
pub(super) struct PushSession<'a> {
    pub(super) mirror: Mirror,
    pub(super) plan: PlannedPush<'a>,
}

/// How an agent's push ended before the session was closed.
enum AgentOutcome {
    /// It went to GitHub with the Gateway's own credential.
    Pushed(GitPushResult),
    /// It waits for the owner's separate admin approval.
    ApprovalRequired(ApprovalPending),
    /// The owner's approval is asked for inline, after the session is closed.
    InlineApproval(ApprovalId),
}

pub(super) async fn git_push(ops: &Operations, params: &GitPushParams) -> Outcome<GitPushOutcome> {
    let mut session = open_session(ops, params).await?;
    let outcome = agent_push(ops, &session).await;
    close_session(&mut session).await;
    drop(session);
    match outcome? {
        AgentOutcome::Pushed(result) => Ok(GitPushOutcome::Pushed(result)),
        AgentOutcome::ApprovalRequired(pending) => Ok(GitPushOutcome::ApprovalRequired(pending)),
        AgentOutcome::InlineApproval(id) => approval::approve_inline(ops, &id)
            .await
            .map(GitPushOutcome::Pushed),
    }
}

/// Checks a push against the remote branch, and quarantines the mirror for it.
pub(super) async fn open_session<'a>(
    ops: &Operations,
    params: &'a GitPushParams,
) -> Outcome<PushSession<'a>> {
    refuse_secret("branch name", params.branch.as_str())?;
    refuse_default_branch(ops, params).await?;
    let rules = branch_rules(ops, params).await?;
    let token = ops.github.token().await?;
    let mut mirror = ops.mirrors.open(&params.repository, token).await?;
    mirror.sync().await?;
    let remote_tip = mirror.tip(params.branch.as_str()).await?;
    let plan = PlannedPush {
        params,
        remote_tip,
        rules,
    };
    check_remote_branch(ops, &plan).await?;
    quarantine(&mut mirror).await?;
    Ok(PushSession { mirror, plan })
}

/// Throws away what the session brought into the mirror.
pub(super) async fn close_session(session: &mut PushSession<'_>) {
    release_quarantine(&mut session.mirror).await;
}

/// An agent's push: held for the owner when it changes workflow files, else pushed now.
async fn agent_push(ops: &Operations, session: &PushSession<'_>) -> Outcome<AgentOutcome> {
    let fast_forward = verify_new_history(&session.mirror, &session.plan).await?;
    if let Some(outcome) = hold_if_workflows_change(ops, session).await? {
        return Ok(outcome);
    }
    final_checks(ops, &session.plan, fast_forward).await?;
    let effect = push_branch(&session.mirror, &session.plan.update()).await?;
    finish(ops, &session.plan, effect).map(AgentOutcome::Pushed)
}

/// Holds the push for the owner when step-up approval is configured and its new commits change
/// workflow files.
async fn hold_if_workflows_change(
    ops: &Operations,
    session: &PushSession<'_>,
) -> Outcome<Option<AgentOutcome>> {
    if ops.step_up.is_none() {
        return Ok(None);
    }
    let review = review_new_commits(&session.mirror, &session.plan.params.new_oid).await?;
    if review.changes.is_empty() {
        return Ok(None);
    }
    let pending = approval::hold(ops, session, review).await?;
    let outcome = match ops.step_up_mode {
        Some(StepUpMode::Inline) => AgentOutcome::InlineApproval(pending.approval_id),
        Some(StepUpMode::Admin) | None => AgentOutcome::ApprovalRequired(pending),
    };
    Ok(Some(outcome))
}

/// Records a push that moved the branch as the App's, and reports it.
pub(super) fn finish(
    ops: &Operations,
    plan: &PlannedPush<'_>,
    effect: PushEffect,
) -> Outcome<GitPushResult> {
    if effect == PushEffect::Moved {
        ops.ownership
            .record_push(branch_of(plan.params), &plan.params.new_oid);
    }
    from_github(pushed_json(plan.params, previous_tip(plan, effect)))
}

impl PlannedPush<'_> {
    /// The branch update the push makes.
    pub(super) fn update(&self) -> BranchUpdate<'_> {
        BranchUpdate {
            branch: self.params.branch.as_str(),
            expected: self.remote_tip.as_ref(),
            new_oid: &self.params.new_oid,
        }
    }
}

fn branch_of(params: &GitPushParams) -> BranchAddress<'_> {
    BranchAddress {
        repository: &params.repository,
        branch: params.branch.as_str(),
    }
}

/// Where the branch was before the push: where the lease found it, or the new commit when git
/// found the branch already there, so that `old_oid` equal to `new_oid` reports that nothing moved.
fn previous_tip<'a>(plan: &'a PlannedPush<'_>, effect: PushEffect) -> Option<&'a ObjectId> {
    match effect {
        PushEffect::Moved => plan.remote_tip.as_ref(),
        PushEffect::AlreadyThere => Some(&plan.params.new_oid),
    }
}

/// The result of a push, as JSON.
fn pushed_json(params: &GitPushParams, old_oid: Option<&ObjectId>) -> Value {
    without_nulls(json!({
        "branch": params.branch.as_str(),
        "old_oid": old_oid.map(ObjectId::as_str),
        "new_oid": params.new_oid.as_str(),
    }))
}

/// The checks that can change while the bundle is checked, made again as close to the push as can
/// be: the branch's rules, the default branch, and the branch's ownership.
pub(super) async fn final_checks(
    ops: &Operations,
    plan: &PlannedPush<'_>,
    fast_forward: bool,
) -> Outcome<()> {
    let rules = branch_rules(ops, plan.params).await?;
    refuse_unless_updatable(&rules, plan.remote_tip.is_none())?;
    refuse_non_fast_forward(&rules, fast_forward)?;
    refuse_default_branch(ops, plan.params).await?;
    require_branch_still_the_apps(ops, plan).await
}

/// Refuses a push to the repository's default branch.
async fn refuse_default_branch(ops: &Operations, params: &GitPushParams) -> Outcome<()> {
    let repository = ops.github.get(&repo_path(&params.repository, "")).await?;
    if text_at(&repository, "/default_branch")? == params.branch.as_str() {
        Err(Refusal::gateway(
            ErrorCode::RefNotAllowed,
            format!("{} is the default branch", params.branch.as_str()),
        ))
    } else {
        Ok(())
    }
}

async fn branch_rules(ops: &Operations, params: &GitPushParams) -> Outcome<BranchRules> {
    let branch = encode_segment(params.branch.as_str());
    let path = repo_path(&params.repository, &format!("/rules/branches/{branch}"));
    Ok(BranchRules::from_github(
        &get_pages(&ops.github, &path, None).await?,
    ))
}

/// Checks the push against where the remote branch is: the lease, the branch's rules, and who
/// pushed it last.
async fn check_remote_branch(ops: &Operations, plan: &PlannedPush<'_>) -> Outcome<()> {
    refuse_lease_mismatch(&plan.params.lease, plan.remote_tip.as_ref())?;
    refuse_unless_updatable(&plan.rules, plan.remote_tip.is_none())?;
    match &plan.remote_tip {
        Some(tip) => require_pushed_by_app(ops, branch_of(plan.params), tip).await,
        None => Ok(()),
    }
}

/// Refuses an existing branch the App did not push last, so an agent cannot overwrite it.
async fn require_pushed_by_app(
    ops: &Operations,
    branch: BranchAddress<'_>,
    tip: &ObjectId,
) -> Outcome<()> {
    if ops.ownership.is_pushed_by_app(branch, tip).await {
        Ok(())
    } else {
        Err(Refusal::gateway(
            ErrorCode::RefNotAllowed,
            format!("{} was not last pushed by the GitHub App", branch.branch),
        ))
    }
}

/// Checks again that the App pushed the existing branch last, as close to the push as can be: the
/// lease holds the commit, not the history of who moved the branch and back meanwhile.
async fn require_branch_still_the_apps(ops: &Operations, plan: &PlannedPush<'_>) -> Outcome<()> {
    match &plan.remote_tip {
        Some(tip) => require_pushed_by_app(ops, branch_of(plan.params), tip).await,
        None => Ok(()),
    }
}

/// Imports the bundle and checks the history it brings against the mirror, the branch's rules,
/// and the secret scan. Returns whether the push is a fast-forward.
pub(super) async fn verify_new_history(mirror: &Mirror, plan: &PlannedPush<'_>) -> Outcome<bool> {
    let new_oid = &plan.params.new_oid;
    import_bundle(mirror, &plan.params.bundle, new_oid).await?;
    if !connects_to_remote(mirror, new_oid).await? {
        return Err(invalid(
            "the bundle's history is unrelated to the repository's",
        ));
    }
    let fast_forward = match &plan.remote_tip {
        Some(tip) => is_ancestor(mirror, tip, new_oid).await?,
        None => true,
    };
    refuse_non_fast_forward(&plan.rules, fast_forward)?;
    refuse_secrets_in_new_content(mirror, new_oid).await?;
    Ok(fast_forward)
}

/// Refuses a push whose lease does not match where the remote branch is.
fn refuse_lease_mismatch(lease: &PushLease, remote_tip: Option<&ObjectId>) -> Outcome<()> {
    let matches = match (lease, remote_tip) {
        (PushLease::Absent {}, None) => true,
        (PushLease::At { oid }, Some(tip)) => oid == tip,
        (PushLease::Absent {}, Some(_)) | (PushLease::At { .. }, None) => false,
    };
    if matches {
        return Ok(());
    }
    let found = remote_tip.map_or("does not exist".to_owned(), |tip| {
        format!("is at {}", tip.as_str())
    });
    Err(Refusal::gateway(
        ErrorCode::LeaseMismatch,
        format!("the remote branch {found}, which is not what the lease expects"),
    ))
}

impl BranchRules {
    fn from_github(rules: &[Value]) -> Self {
        let types = rules
            .iter()
            .filter_map(|rule| rule.get("type")?.as_str())
            .map(str::to_owned)
            .collect();
        Self { types }
    }
}

/// Refuses when a rule forbids the push whatever its history: updates of the branch, a required
/// pull request, and, for a new branch, the creation of branches.
fn refuse_unless_updatable(rules: &BranchRules, creating: bool) -> Outcome<()> {
    let creation = creating.then_some("creation");
    ["update", "pull_request"]
        .into_iter()
        .chain(creation)
        .try_for_each(|rule| refuse_for(rules, rule))
}

/// Refuses a push that rewrites history when a rule forbids that.
fn refuse_non_fast_forward(rules: &BranchRules, fast_forward: bool) -> Outcome<()> {
    if fast_forward {
        Ok(())
    } else {
        refuse_for(rules, "non_fast_forward")
    }
}

fn refuse_for(rules: &BranchRules, rule: &str) -> Outcome<()> {
    if rules.types.iter().any(|candidate| candidate == rule) {
        Err(Refusal::gateway(
            ErrorCode::RefNotAllowed,
            format!("a ruleset on this branch has the {rule} rule, which forbids the push"),
        ))
    } else {
        Ok(())
    }
}
