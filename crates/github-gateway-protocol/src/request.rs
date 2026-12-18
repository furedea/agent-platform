//! What an agent may ask the Gateway to do.

use serde::{Deserialize, Serialize};

use crate::account::Repository;
use crate::approval::ApprovalRef;
use crate::auto_merge::PrAutoMergeParams;
use crate::git::{AgentBranchName, BranchName, Bundle, ObjectId};
use crate::github::{DatabaseId, IssueNumber, ReviewThreadId};
use crate::list::UniqueList;
use crate::text::{Body, Label, Title};

/// The most items a request list may hold.
const LIST_MAX: usize = 100;
/// The most workflow runs `run.list` returns.
const RUN_LIMIT_MAX: u8 = 100;

/// Label names, 1 to 100 and distinct.
pub type Labels = UniqueList<Label, LIST_MAX>;

/// A request: the operation in `op` and its parameters in `params`.
///
/// Only the operations decided in furedea/agent-config#291 exist, and the read-only status of a
/// step-up approval (furedea/agent-platform#13), so merge, approval, closing, deletion, deciding a
/// step-up approval, and arbitrary API relay cannot be expressed. Unknown operations and unknown fields
/// at any level fail to parse.
#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "op", content = "params", deny_unknown_fields)]
pub enum Request {
    /// Push an agent branch from a git bundle, guarded by a lease.
    #[serde(rename = "git.push")]
    GitPush(GitPushParams),
    /// Open a pull request from an agent branch.
    #[serde(rename = "pr.create")]
    PrCreate(PrCreateParams),
    /// Edit a pull request the App opened.
    #[serde(rename = "pr.edit")]
    PrEdit(PrEditParams),
    /// Comment on a pull request.
    #[serde(rename = "pr.comment")]
    PrComment(NumberedComment),
    /// Comment on an Issue.
    #[serde(rename = "issue.comment")]
    IssueComment(NumberedComment),
    /// Replace the body of a comment the App wrote.
    #[serde(rename = "comment.edit")]
    CommentEdit(CommentEditParams),
    /// Open an Issue.
    #[serde(rename = "issue.create")]
    IssueCreate(IssueCreateParams),
    /// Edit an Issue.
    #[serde(rename = "issue.edit")]
    IssueEdit(IssueEditParams),
    /// Reply to a review thread on a pull request the App opened.
    #[serde(rename = "review_thread.reply")]
    ReviewThreadReply(ReviewThreadReplyParams),
    /// Resolve a review thread on a pull request the App opened.
    #[serde(rename = "review_thread.resolve")]
    ReviewThreadResolve(ReviewThreadRef),
    /// Read parts of a pull request.
    #[serde(rename = "pr.read")]
    PrRead(PrReadParams),
    /// List workflow runs.
    #[serde(rename = "run.list")]
    RunList(RunListParams),
    /// View a workflow run and its jobs.
    #[serde(rename = "run.view")]
    RunView(RunRef),
    /// Read the logs of a workflow run's failed jobs.
    #[serde(rename = "run.logs")]
    RunLogs(RunRef),
    /// Re-run the failed jobs of a workflow run on a branch the App pushed.
    #[serde(rename = "run.rerun_failed")]
    RunRerunFailed(RunRef),
    /// Fetch branches of a repository as a git bundle.
    #[serde(rename = "repo.fetch")]
    RepoFetch(RepoFetchParams),
    /// Read how a step-up approval of a push stands; deciding one is not an agent's operation.
    #[serde(rename = "approval.status")]
    ApprovalStatus(ApprovalRef),
    /// Ask the Gateway to independently check and, if eligible, head-pinned squash-merge a PR.
    #[serde(rename = "pr.auto_merge")]
    PrAutoMerge(PrAutoMergeParams),
}

/// Parameters of `git.push`.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct GitPushParams {
    /// The repository to push to.
    pub repository: Repository,
    /// The branch to update or create.
    pub branch: AgentBranchName,
    /// A bundle holding `new_oid` and the objects the remote lacks.
    pub bundle: Bundle,
    /// The commit the branch will point to.
    pub new_oid: ObjectId,
    /// What the branch must point to before the push.
    pub lease: PushLease,
}

/// The state the remote branch must be in for a push to proceed; there is no unguarded push.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "expect", rename_all = "snake_case", deny_unknown_fields)]
pub enum PushLease {
    /// The branch must not exist yet.
    // A struct variant, because a unit variant of an internally tagged enum ignores
    // deny_unknown_fields.
    Absent {},
    /// The branch must point to `oid`.
    At {
        /// The commit the branch must point to.
        oid: ObjectId,
    },
}

/// Parameters of `pr.create`.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PrCreateParams {
    /// The repository to open the pull request in.
    pub repository: Repository,
    /// The title.
    pub title: Title,
    /// The description.
    pub body: Body,
    /// The branch to merge into.
    pub base: BranchName,
    /// The agent branch to merge from, in the same repository.
    pub head: AgentBranchName,
    /// Whether the pull request starts as a draft.
    pub draft: bool,
}

/// Parameters of `pr.edit`.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PrEditParams {
    /// The repository of the pull request.
    pub repository: Repository,
    /// The pull request.
    pub number: IssueNumber,
    /// What to change.
    pub changes: PrChanges,
}

/// The fields of a pull request to change; at least one is present.
#[derive(Debug, Deserialize, Serialize)]
#[serde(try_from = "PrChangesFields")]
pub struct PrChanges(PrChangesFields);

/// The optional fields of [`PrChanges`].
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PrChangesFields {
    /// The new title.
    #[serde(
        default,
        deserialize_with = "crate::optional::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub title: Option<Title>,
    /// The new description.
    #[serde(
        default,
        deserialize_with = "crate::optional::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub body: Option<Body>,
    /// The new branch to merge into.
    #[serde(
        default,
        deserialize_with = "crate::optional::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub base: Option<BranchName>,
    /// Whether the pull request becomes a draft (`true`) or ready for review (`false`).
    #[serde(
        default,
        deserialize_with = "crate::optional::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub draft: Option<bool>,
}

/// Parameters of `pr.comment` and `issue.comment`.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct NumberedComment {
    /// The repository of the Issue or pull request.
    pub repository: Repository,
    /// The Issue or pull request to comment on.
    pub number: IssueNumber,
    /// The comment.
    pub body: Body,
}

/// Parameters of `comment.edit`.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CommentEditParams {
    /// The repository of the comment.
    pub repository: Repository,
    /// The comment to edit.
    pub comment_id: DatabaseId,
    /// The new body.
    pub body: Body,
}

/// Parameters of `issue.create`.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct IssueCreateParams {
    /// The repository to open the Issue in.
    pub repository: Repository,
    /// The title.
    pub title: Title,
    /// The description.
    pub body: Body,
    /// Labels to apply.
    #[serde(
        default,
        deserialize_with = "crate::optional::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub labels: Option<Labels>,
    /// An Issue to add the new Issue to as a sub-issue.
    #[serde(
        default,
        deserialize_with = "crate::optional::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub parent: Option<IssueNumber>,
}

/// Parameters of `issue.edit`.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct IssueEditParams {
    /// The repository of the Issue.
    pub repository: Repository,
    /// The Issue.
    pub number: IssueNumber,
    /// What to change.
    pub changes: IssueChanges,
}

/// The fields of an Issue to change; at least one is present, and no label is both added and
/// removed.
#[derive(Debug, Deserialize, Serialize)]
#[serde(try_from = "IssueChangesFields")]
pub struct IssueChanges(IssueChangesFields);

/// The optional fields of [`IssueChanges`].
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct IssueChangesFields {
    /// The new title.
    #[serde(
        default,
        deserialize_with = "crate::optional::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub title: Option<Title>,
    /// The new description.
    #[serde(
        default,
        deserialize_with = "crate::optional::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub body: Option<Body>,
    /// Labels to add.
    #[serde(
        default,
        deserialize_with = "crate::optional::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub add_labels: Option<Labels>,
    /// Labels to remove.
    #[serde(
        default,
        deserialize_with = "crate::optional::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub remove_labels: Option<Labels>,
    /// Issues to add as sub-issues, 1 to 100 and distinct.
    #[serde(
        default,
        deserialize_with = "crate::optional::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub add_sub_issues: Option<UniqueList<IssueNumber, LIST_MAX>>,
}

/// Parameters of `review_thread.reply`.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewThreadReplyParams {
    /// The repository of the pull request.
    pub repository: Repository,
    /// The pull request the thread belongs to.
    pub number: IssueNumber,
    /// The thread.
    pub thread_id: ReviewThreadId,
    /// The reply.
    pub body: Body,
}

/// Parameters of `review_thread.resolve`: a review thread on a pull request.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewThreadRef {
    /// The repository of the pull request.
    pub repository: Repository,
    /// The pull request the thread belongs to.
    pub number: IssueNumber,
    /// The thread.
    pub thread_id: ReviewThreadId,
}

/// Parameters of `pr.read`.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PrReadParams {
    /// The repository of the pull request.
    pub repository: Repository,
    /// The pull request.
    pub number: IssueNumber,
    /// The parts to read, at least one and distinct.
    pub include: UniqueList<PrReadPart, { PrReadPart::COUNT }>,
}

/// A part of a pull request that `pr.read` returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PrReadPart {
    /// The unified diff.
    Diff,
    /// The changed files.
    Files,
    /// The reviews.
    Reviews,
    /// The review comments, with their threads.
    ReviewComments,
    /// The check runs of the head commit.
    Checks,
}

/// Parameters of `run.list`.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RunListParams {
    /// The repository of the runs.
    pub repository: Repository,
    /// Only runs on this branch.
    #[serde(
        default,
        deserialize_with = "crate::optional::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub branch: Option<BranchName>,
    /// Only runs for this commit.
    #[serde(
        default,
        deserialize_with = "crate::optional::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub head_oid: Option<ObjectId>,
    /// The most runs to return.
    #[serde(
        default,
        deserialize_with = "crate::optional::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub limit: Option<RunLimit>,
}

/// How many workflow runs `run.list` returns: 1 to 100.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "u8")]
pub struct RunLimit(u8);

/// Parameters of `run.view`, `run.logs`, and `run.rerun_failed`: a workflow run.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RunRef {
    /// The repository of the run.
    pub repository: Repository,
    /// The run.
    pub run_id: DatabaseId,
}

/// Parameters of `repo.fetch`.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RepoFetchParams {
    /// The repository to fetch.
    pub repository: Repository,
    /// The branches to fetch, 1 to 100 and distinct; only the default branch when absent.
    #[serde(
        default,
        deserialize_with = "crate::optional::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub branches: Option<UniqueList<BranchName, LIST_MAX>>,
}

/// Why a change set is empty.
#[derive(Debug, thiserror::Error)]
#[error("change set must change at least one field")]
pub struct NoChangesError;

/// Why Issue fields do not form [`IssueChanges`].
#[derive(Debug, thiserror::Error)]
pub enum IssueChangesError {
    /// Nothing would change.
    #[error(transparent)]
    NoChanges(#[from] NoChangesError),
    /// A label is both added and removed, so the outcome would depend on the order.
    #[error("label {0:?} is both added and removed")]
    LabelAddedAndRemoved(String),
}

/// Why a number is not a [`RunLimit`].
#[derive(Debug, thiserror::Error)]
#[error("run limit {0} is outside 1 to {RUN_LIMIT_MAX}")]
pub struct RunLimitError(u8);

impl PrChanges {
    /// The fields to change.
    #[must_use]
    pub fn fields(&self) -> &PrChangesFields {
        &self.0
    }
}

impl TryFrom<PrChangesFields> for PrChanges {
    type Error = NoChangesError;

    fn try_from(fields: PrChangesFields) -> Result<Self, Self::Error> {
        check_some_change(is_empty_pr_change(&fields)).map(|()| Self(fields))
    }
}

impl IssueChanges {
    /// The fields to change.
    #[must_use]
    pub fn fields(&self) -> &IssueChangesFields {
        &self.0
    }
}

impl TryFrom<IssueChangesFields> for IssueChanges {
    type Error = IssueChangesError;

    fn try_from(fields: IssueChangesFields) -> Result<Self, Self::Error> {
        check_issue_changes(&fields).map(|()| Self(fields))
    }
}

impl PrReadPart {
    /// The number of parts.
    const COUNT: usize = 5;
}

impl RunLimit {
    /// The limit.
    #[must_use]
    pub fn get(self) -> u8 {
        self.0
    }
}

impl TryFrom<u8> for RunLimit {
    type Error = RunLimitError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        check_run_limit(value).map(|()| Self(value))
    }
}

/// Whether a pull request change set leaves every field absent.
fn is_empty_pr_change(fields: &PrChangesFields) -> bool {
    let PrChangesFields {
        title,
        body,
        base,
        draft,
    } = fields;
    title.is_none() && body.is_none() && base.is_none() && draft.is_none()
}

/// Whether an Issue change set leaves every field absent.
fn is_empty_issue_change(fields: &IssueChangesFields) -> bool {
    let IssueChangesFields {
        title,
        body,
        add_labels,
        remove_labels,
        add_sub_issues,
    } = fields;
    title.is_none()
        && body.is_none()
        && add_labels.is_none()
        && remove_labels.is_none()
        && add_sub_issues.is_none()
}

/// Checks that an Issue change set changes something and adds no label it removes.
fn check_issue_changes(fields: &IssueChangesFields) -> Result<(), IssueChangesError> {
    check_some_change(is_empty_issue_change(fields))?;
    let added = fields.add_labels.as_ref().map_or(&[][..], Labels::as_slice);
    let removed = fields
        .remove_labels
        .as_ref()
        .map_or(&[][..], Labels::as_slice);
    match added.iter().find(|label| removed.contains(label)) {
        Some(label) => Err(IssueChangesError::LabelAddedAndRemoved(
            label.as_str().to_owned(),
        )),
        None => Ok(()),
    }
}

/// Refuses a change set that changes nothing.
fn check_some_change(is_empty: bool) -> Result<(), NoChangesError> {
    if is_empty {
        Err(NoChangesError)
    } else {
        Ok(())
    }
}

/// Checks that `limit` is 1 to 100.
fn check_run_limit(limit: u8) -> Result<(), RunLimitError> {
    if (1..=RUN_LIMIT_MAX).contains(&limit) {
        Ok(())
    } else {
        Err(RunLimitError(limit))
    }
}
