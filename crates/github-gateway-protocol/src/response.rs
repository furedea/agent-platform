//! What the Gateway returns for a request it carried out.
//!
//! The Gateway builds responses from GitHub's data, and `gh-gw` reads them. Values GitHub reports
//! (URLs, timestamps, logins, branch names of runs) stay strings, so a response never fails over a
//! form GitHub chose; identifiers the agent sends back in a request keep their request types.

use std::num::NonZeroU64;

use serde::{Deserialize, Serialize};

use crate::auto_merge::AutoMergeOutcome;
use crate::git::{AgentBranchName, BranchName, Bundle, ObjectId};
use crate::github::{DatabaseId, IssueNumber, ReviewThreadId};
use crate::list::first_repeat;
use crate::text::NonEmptyText;

/// A successful result: the operation in `op` and its result in `result`.
#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "op", content = "result", deny_unknown_fields)]
pub enum Response {
    /// The branch `git.push` updated.
    #[serde(rename = "git.push")]
    GitPush(GitPushOutcome),
    /// The pull request `pr.create` opened.
    #[serde(rename = "pr.create")]
    PrCreate(PullRequestRef),
    /// The pull request `pr.edit` changed.
    #[serde(rename = "pr.edit")]
    PrEdit(PullRequestRef),
    /// The comment `pr.comment` wrote.
    #[serde(rename = "pr.comment")]
    PrComment(CommentRef),
    /// The comment `issue.comment` wrote.
    #[serde(rename = "issue.comment")]
    IssueComment(CommentRef),
    /// The comment `comment.edit` changed.
    #[serde(rename = "comment.edit")]
    CommentEdit(CommentRef),
    /// The Issue `issue.create` opened.
    #[serde(rename = "issue.create")]
    IssueCreate(IssueRef),
    /// The Issue `issue.edit` changed.
    #[serde(rename = "issue.edit")]
    IssueEdit(IssueRef),
    /// The reply `review_thread.reply` wrote.
    #[serde(rename = "review_thread.reply")]
    ReviewThreadReply(CommentRef),
    /// The thread `review_thread.resolve` resolved.
    #[serde(rename = "review_thread.resolve")]
    ReviewThreadResolve(ReviewThreadResolveResult),
    /// The parts of the pull request `pr.read` asked for.
    #[serde(rename = "pr.read")]
    PrRead(PrReadResult),
    /// The runs `run.list` found.
    #[serde(rename = "run.list")]
    RunList(RunListResult),
    /// The run and jobs `run.view` asked for.
    #[serde(rename = "run.view")]
    RunView(RunViewResult),
    /// The failed jobs' logs `run.logs` asked for.
    #[serde(rename = "run.logs")]
    RunLogs(RunLogsResult),
    /// The run `run.rerun_failed` re-ran.
    #[serde(rename = "run.rerun_failed")]
    RunRerunFailed(RunRerunFailedResult),
    /// The bundle and branch tips `repo.fetch` fetched.
    #[serde(rename = "repo.fetch")]
    RepoFetch(RepoFetchResult),
    /// The outcome of `pr.auto_merge`: merged, blocked, or pending.
    #[serde(rename = "pr.auto_merge")]
    PrAutoMerge(AutoMergeOutcome),
}

/// The successful wire result of `git.push`. A refusal is an error response.
#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum GitPushOutcome {
    /// The branch was updated.
    Pushed(GitPushResult),
}

/// A branch `git.push` updated.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct GitPushResult {
    /// The branch.
    pub branch: AgentBranchName,
    /// Where the branch pointed before; absent when the push created it.
    #[serde(
        default,
        deserialize_with = "crate::optional::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub old_oid: Option<ObjectId>,
    /// Where the branch points now.
    pub new_oid: ObjectId,
}

/// A pull request.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PullRequestRef {
    /// Its number.
    pub number: IssueNumber,
    /// Its page.
    pub url: String,
}

/// An Issue.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct IssueRef {
    /// Its number.
    pub number: IssueNumber,
    /// Its page.
    pub url: String,
}

/// A comment or review comment.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CommentRef {
    /// Its database ID.
    pub comment_id: DatabaseId,
    /// Its location.
    pub url: String,
}

/// Result of `review_thread.resolve`.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewThreadResolveResult {
    /// The resolved thread.
    pub thread_id: ReviewThreadId,
}

/// Result of `pr.read`: the parts the request included.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PrReadResult {
    /// The pull request.
    pub number: IssueNumber,
    /// The unified diff.
    #[serde(
        default,
        deserialize_with = "crate::optional::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub diff: Option<String>,
    /// The changed files.
    #[serde(
        default,
        deserialize_with = "crate::optional::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub files: Option<Vec<PrFile>>,
    /// The reviews.
    #[serde(
        default,
        deserialize_with = "crate::optional::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub reviews: Option<Vec<Review>>,
    /// The review comments.
    #[serde(
        default,
        deserialize_with = "crate::optional::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub review_comments: Option<Vec<ReviewComment>>,
    /// The check runs of the head commit.
    #[serde(
        default,
        deserialize_with = "crate::optional::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub checks: Option<Vec<Check>>,
}

/// A file a pull request changes.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PrFile {
    /// The path after the change.
    pub path: NonEmptyText,
    /// The path before a rename or copy.
    #[serde(
        default,
        deserialize_with = "crate::optional::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub previous_path: Option<NonEmptyText>,
    /// How the file changed.
    pub status: FileStatus,
    /// Lines added.
    pub additions: u64,
    /// Lines deleted.
    pub deletions: u64,
}

/// How a pull request changes a file, as GitHub reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FileStatus {
    /// The file is new.
    Added,
    /// The file is deleted.
    Removed,
    /// The file's content changed.
    Modified,
    /// The file moved.
    Renamed,
    /// The file was copied.
    Copied,
    /// The file's mode or type changed.
    Changed,
    /// The file is listed without a change.
    Unchanged,
}

/// A pull request review.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Review {
    /// Its database ID.
    pub id: DatabaseId,
    /// Who wrote it; absent when the account was deleted.
    #[serde(
        default,
        deserialize_with = "crate::optional::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub author: Option<String>,
    /// Its state.
    pub state: ReviewState,
    /// Its summary, possibly empty.
    pub body: String,
    /// When it was submitted; absent while pending.
    #[serde(
        default,
        deserialize_with = "crate::optional::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub submitted_at: Option<String>,
}

/// The state of a pull request review, as GitHub reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ReviewState {
    /// Approved.
    Approved,
    /// Changes requested.
    ChangesRequested,
    /// Commented only.
    Commented,
    /// Dismissed.
    Dismissed,
    /// Not yet submitted.
    Pending,
}

/// A review comment on a line of a pull request.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewComment {
    /// Its database ID.
    pub id: DatabaseId,
    /// The thread it belongs to.
    pub thread_id: ReviewThreadId,
    /// Who wrote it; absent when the account was deleted.
    #[serde(
        default,
        deserialize_with = "crate::optional::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub author: Option<String>,
    /// The file it is on.
    pub path: NonEmptyText,
    /// The line it is on; absent when the comment is outdated or on the whole file.
    #[serde(
        default,
        deserialize_with = "crate::optional::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub line: Option<NonZeroU64>,
    /// Its text.
    pub body: String,
    /// When it was written.
    pub created_at: String,
}

/// A check run on the head commit of a pull request.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Check {
    /// Its name.
    pub name: NonEmptyText,
    /// Its progress.
    pub status: RunStatus,
    /// Its outcome; absent until it completes.
    #[serde(
        default,
        deserialize_with = "crate::optional::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub conclusion: Option<RunConclusion>,
    /// Its details page.
    #[serde(
        default,
        deserialize_with = "crate::optional::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub url: Option<String>,
}

/// Result of `run.list`.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RunListResult {
    /// The runs, newest first.
    pub runs: Vec<Run>,
}

/// Result of `run.view`.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RunViewResult {
    /// The run.
    pub run: Run,
    /// Its jobs.
    pub jobs: Vec<Job>,
}

/// A workflow run.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Run {
    /// Its database ID.
    pub id: DatabaseId,
    /// The workflow's name.
    pub name: String,
    /// The branch it ran on; absent for runs without one, such as some tag or fork runs.
    #[serde(
        default,
        deserialize_with = "crate::optional::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub head_branch: Option<String>,
    /// The commit it ran on.
    pub head_oid: ObjectId,
    /// The event that triggered it.
    pub event: NonEmptyText,
    /// Its progress.
    pub status: RunStatus,
    /// Its outcome; absent until it completes.
    #[serde(
        default,
        deserialize_with = "crate::optional::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub conclusion: Option<RunConclusion>,
    /// Its page.
    pub url: String,
    /// When it was created.
    pub created_at: String,
}

/// A job of a workflow run.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Job {
    /// Its database ID.
    pub id: DatabaseId,
    /// Its name.
    pub name: String,
    /// Its progress.
    pub status: RunStatus,
    /// Its outcome; absent until it completes.
    #[serde(
        default,
        deserialize_with = "crate::optional::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub conclusion: Option<RunConclusion>,
}

/// The progress of a workflow run, job, or check, as GitHub reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    /// Waiting for a runner.
    Queued,
    /// Running.
    InProgress,
    /// Finished.
    Completed,
    /// Waiting for an approval or a deployment protection rule.
    Waiting,
    /// Requested but not yet queued.
    Requested,
    /// Waiting for a concurrency group.
    Pending,
}

/// The outcome of a completed workflow run, job, or check, as GitHub reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RunConclusion {
    /// Succeeded.
    Success,
    /// Failed.
    Failure,
    /// Finished without success or failure.
    Neutral,
    /// Cancelled.
    Cancelled,
    /// Skipped.
    Skipped,
    /// Exceeded its time limit.
    TimedOut,
    /// Needs an action before it can continue.
    ActionRequired,
    /// Superseded by a newer run.
    Stale,
    /// Failed to start.
    StartupFailure,
}

/// Result of `run.logs`.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RunLogsResult {
    /// The logs of the failed jobs.
    pub logs: Vec<JobLog>,
}

/// The log of one job.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct JobLog {
    /// The job's database ID.
    pub job_id: DatabaseId,
    /// The job's name.
    pub job_name: String,
    /// The log text.
    pub log: String,
}

/// Result of `run.rerun_failed`.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RunRerunFailedResult {
    /// The run whose failed jobs were re-run.
    pub run_id: DatabaseId,
}

/// Result of `repo.fetch`.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RepoFetchResult {
    /// A bundle holding the fetched branches.
    pub bundle: Bundle,
    /// The tip of each fetched branch.
    pub refs: FetchedBranches,
}

/// The tips of the branches a fetch returned: at least one, each branch once.
#[derive(Debug, Deserialize, Serialize)]
#[serde(try_from = "Vec<FetchedBranch>")]
pub struct FetchedBranches(Vec<FetchedBranch>);

/// The tip of one fetched branch.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FetchedBranch {
    /// The branch.
    pub branch: BranchName,
    /// Its tip.
    pub oid: ObjectId,
}

/// Why a list of fetched branches is not [`FetchedBranches`].
#[derive(Debug, thiserror::Error)]
pub enum FetchedBranchesError {
    /// No branch was fetched.
    #[error("fetched branches must hold at least one branch")]
    Empty,
    /// A branch appears twice.
    #[error("branch {0:?} appears more than once")]
    Duplicate(String),
}

impl FetchedBranches {
    /// The branch tips, in the order given.
    #[must_use]
    pub fn as_slice(&self) -> &[FetchedBranch] {
        &self.0
    }
}

impl TryFrom<Vec<FetchedBranch>> for FetchedBranches {
    type Error = FetchedBranchesError;

    fn try_from(branches: Vec<FetchedBranch>) -> Result<Self, Self::Error> {
        check_fetched_branches(&branches).map(|()| Self(branches))
    }
}

/// Checks that at least one branch was fetched and none appears twice.
fn check_fetched_branches(branches: &[FetchedBranch]) -> Result<(), FetchedBranchesError> {
    if branches.is_empty() {
        return Err(FetchedBranchesError::Empty);
    }
    let repeated = first_repeat(branches, |earlier, fetched| {
        earlier.branch == fetched.branch
    })
    .and_then(|index| branches.get(index));
    match repeated {
        Some(fetched) => Err(FetchedBranchesError::Duplicate(
            fetched.branch.as_str().to_owned(),
        )),
        None => Ok(()),
    }
}
