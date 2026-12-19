//! The command line: what an agent types, parsed into protocol types.
//!
//! Parsing does no I/O. Every value the protocol constrains is parsed into its protocol type
//! here, so input the Gateway would refuse as `invalid_request` is refused before anything is
//! sent.

use std::num::NonZeroU64;
use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};
use github_gateway_protocol::{
    AgentBranchName, ApprovalId, BranchName, DatabaseId, IssueNumber, Label, ObjectId, PrReadPart,
    Repository, ReviewThreadId, RunLimit, Title,
};

/// Ask the GitHub Gateway to act on GitHub. gh-gw holds no GitHub token: every operation is
/// carried out, or refused, by the Gateway.
#[derive(Debug, Parser)]
#[command(name = "gh-gw", version)]
pub(crate) struct Cli {
    /// The Gateway's socket [default: `$GITHUB_GATEWAY_SOCKET`, else `/var/run/agent-gh-gateway/sock`].
    #[arg(long, global = true, value_name = "PATH")]
    pub(crate) socket: Option<PathBuf>,
    /// Print the Gateway's response as one line of JSON instead of a summary.
    #[arg(long, global = true)]
    pub(crate) json: bool,
    /// The operation.
    #[command(subcommand)]
    pub(crate) command: Command,
}

/// The operation groups.
#[derive(Debug, Subcommand)]
pub(crate) enum Command {
    /// Push a branch.
    #[command(subcommand)]
    Git(GitCommand),
    /// Fetch branches.
    #[command(subcommand)]
    Repo(RepoCommand),
    /// Open, edit, comment on, or read pull requests.
    #[command(subcommand)]
    Pr(PrCommand),
    /// Open, edit, or comment on Issues.
    #[command(subcommand)]
    Issue(IssueCommand),
    /// Edit a comment the App wrote.
    #[command(subcommand)]
    Comment(CommentCommand),
    /// Answer or resolve review threads.
    #[command(subcommand, name = "review-thread")]
    ReviewThread(ReviewThreadCommand),
    /// Read workflow runs and re-run failed jobs.
    #[command(subcommand)]
    Run(RunCommand),
    /// Read how the owner's approval of a held push stands.
    #[command(subcommand)]
    Approval(ApprovalCommand),
}

/// `gh-gw approval`.
#[derive(Debug, Subcommand)]
pub(crate) enum ApprovalCommand {
    /// Print how an approval stands: pending, pushed, failed, expired, ... (`approval.status`).
    Status(ApprovalStatusArgs),
}

/// Arguments of `gh-gw approval status`.
#[derive(Debug, Args)]
pub(crate) struct ApprovalStatusArgs {
    #[command(flatten)]
    pub(crate) repository: RepositoryArg,
    /// The approval ID `gh-gw git push` printed.
    #[arg(value_parser = parsed::<ApprovalId>)]
    pub(crate) approval_id: ApprovalId,
}

/// `gh-gw git`.
#[derive(Debug, Subcommand)]
pub(crate) enum GitCommand {
    /// Push a local branch to the same branch on GitHub, guarded by a lease (`git.push`).
    Push(GitPushArgs),
}

/// `gh-gw repo`.
#[derive(Debug, Subcommand)]
pub(crate) enum RepoCommand {
    /// Fetch branches into the remote-tracking refs of the current repository (`repo.fetch`).
    Fetch(RepoFetchArgs),
}

/// `gh-gw pr`.
#[derive(Debug, Subcommand)]
pub(crate) enum PrCommand {
    /// Open a pull request from an agent branch (`pr.create`).
    Create(PrCreateArgs),
    /// Edit a pull request the App opened (`pr.edit`).
    Edit(PrEditArgs),
    /// Comment on a pull request (`pr.comment`).
    Comment(NumberedCommentArgs),
    /// Read parts of a pull request (`pr.read`).
    Read(PrReadArgs),
    /// Evaluate and, if eligible, head-pinned squash-merge a pull request (`pr.auto_merge`).
    #[command(name = "auto-merge")]
    AutoMerge(PrAutoMergeArgs),
}

/// `gh-gw issue`.
#[derive(Debug, Subcommand)]
pub(crate) enum IssueCommand {
    /// Open an Issue (`issue.create`).
    Create(IssueCreateArgs),
    /// Edit an Issue (`issue.edit`).
    Edit(IssueEditArgs),
    /// Comment on an Issue (`issue.comment`).
    Comment(NumberedCommentArgs),
}

/// `gh-gw comment`.
#[derive(Debug, Subcommand)]
pub(crate) enum CommentCommand {
    /// Replace the body of a comment the App wrote (`comment.edit`).
    Edit(CommentEditArgs),
}

/// `gh-gw review-thread`.
#[derive(Debug, Subcommand)]
pub(crate) enum ReviewThreadCommand {
    /// Reply to a review thread on a pull request the App opened (`review_thread.reply`).
    Reply(ReviewThreadReplyArgs),
    /// Resolve a review thread on a pull request the App opened (`review_thread.resolve`).
    Resolve(ReviewThreadArgs),
}

/// `gh-gw run`.
#[derive(Debug, Subcommand)]
pub(crate) enum RunCommand {
    /// List workflow runs (`run.list`).
    List(RunListArgs),
    /// View a workflow run and its jobs (`run.view`).
    View(RunArgs),
    /// Print the logs of a run's failed jobs (`run.logs`).
    Logs(RunArgs),
    /// Re-run the failed jobs of a run on a branch the App pushed (`run.rerun_failed`).
    #[command(name = "rerun-failed")]
    RerunFailed(RunArgs),
}

/// The repository every operation names.
#[derive(Debug, Args)]
pub(crate) struct RepositoryArg {
    /// The repository, as `owner/name`.
    #[arg(long = "repo", value_name = "OWNER/NAME", value_parser = parsed::<Repository>)]
    pub(crate) repository: Repository,
}

/// Arguments of `git push`.
#[derive(Debug, Args)]
pub(crate) struct GitPushArgs {
    #[command(flatten)]
    pub(crate) repository: RepositoryArg,
    /// The local branch to push, `<type>/<kebab-subject>`; it is pushed to the same name.
    #[arg(long, value_parser = parsed::<AgentBranchName>)]
    pub(crate) branch: AgentBranchName,
    /// The remote whose remote-tracking refs say what GitHub already has.
    #[arg(long, default_value = "origin")]
    pub(crate) remote: String,
    /// What the branch must point to on GitHub: `absent`, or a full object ID [default: the
    /// remote-tracking ref of the branch, else absent].
    #[arg(long, value_name = "absent|OID", value_parser = lease)]
    pub(crate) lease: Option<LeaseArg>,
}

/// A lease given on the command line.
#[derive(Debug, Clone)]
pub(crate) enum LeaseArg {
    /// The branch must not exist yet.
    Absent,
    /// The branch must point to the commit.
    At(ObjectId),
}

/// Arguments of `repo fetch`.
#[derive(Debug, Args)]
pub(crate) struct RepoFetchArgs {
    #[command(flatten)]
    pub(crate) repository: RepositoryArg,
    /// A branch to fetch; repeat for more [default: the repository's default branch].
    #[arg(long = "branch", value_parser = parsed::<BranchName>)]
    pub(crate) branches: Vec<BranchName>,
    /// The remote whose remote-tracking refs receive the fetched branches.
    #[arg(long, default_value = "origin")]
    pub(crate) remote: String,
}

/// A body given inline or read from a file.
#[derive(Debug, Args)]
pub(crate) struct BodyArg {
    /// The body text.
    #[arg(long, conflicts_with = "body_file")]
    pub(crate) body: Option<String>,
    /// Read the body from a file, or from standard input when `-`.
    #[arg(long, value_name = "PATH")]
    pub(crate) body_file: Option<PathBuf>,
}

/// Arguments of `pr create`.
#[derive(Debug, Args)]
pub(crate) struct PrCreateArgs {
    #[command(flatten)]
    pub(crate) repository: RepositoryArg,
    /// The title.
    #[arg(long, value_parser = parsed::<Title>)]
    pub(crate) title: Title,
    #[command(flatten)]
    pub(crate) body: BodyArg,
    /// The branch to merge into.
    #[arg(long, value_parser = parsed::<BranchName>)]
    pub(crate) base: BranchName,
    /// The agent branch to merge from.
    #[arg(long, value_parser = parsed::<AgentBranchName>)]
    pub(crate) head: AgentBranchName,
    /// Open the pull request as a draft.
    #[arg(long)]
    pub(crate) draft: bool,
}

/// Arguments of `pr edit`.
#[derive(Debug, Args)]
pub(crate) struct PrEditArgs {
    #[command(flatten)]
    pub(crate) repository: RepositoryArg,
    /// The pull request.
    #[arg(long, value_parser = issue_number)]
    pub(crate) number: IssueNumber,
    /// The new title.
    #[arg(long, value_parser = parsed::<Title>)]
    pub(crate) title: Option<Title>,
    #[command(flatten)]
    pub(crate) body: BodyArg,
    /// The new branch to merge into.
    #[arg(long, value_parser = parsed::<BranchName>)]
    pub(crate) base: Option<BranchName>,
    /// Convert the pull request to a draft.
    #[arg(long, conflicts_with = "ready")]
    pub(crate) draft: bool,
    /// Mark the pull request ready for review.
    #[arg(long)]
    pub(crate) ready: bool,
}

/// Arguments of `pr comment` and `issue comment`.
#[derive(Debug, Args)]
pub(crate) struct NumberedCommentArgs {
    #[command(flatten)]
    pub(crate) repository: RepositoryArg,
    /// The pull request or Issue.
    #[arg(long, value_parser = issue_number)]
    pub(crate) number: IssueNumber,
    #[command(flatten)]
    pub(crate) body: BodyArg,
}

/// Arguments of `pr read`.
#[derive(Debug, Args)]
pub(crate) struct PrReadArgs {
    #[command(flatten)]
    pub(crate) repository: RepositoryArg,
    /// The pull request.
    #[arg(long, value_parser = issue_number)]
    pub(crate) number: IssueNumber,
    /// The parts to read [default: all].
    #[arg(long, value_enum, value_delimiter = ',')]
    pub(crate) include: Vec<PartArg>,
}

/// Arguments of `pr auto-merge`.
#[derive(Debug, Args)]
pub(crate) struct PrAutoMergeArgs {
    #[command(flatten)]
    pub(crate) repository: RepositoryArg,
    /// The pull request.
    #[arg(long, value_parser = issue_number)]
    pub(crate) number: IssueNumber,
}

/// A part of a pull request on the command line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum PartArg {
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

/// Arguments of `issue create`.
#[derive(Debug, Args)]
pub(crate) struct IssueCreateArgs {
    #[command(flatten)]
    pub(crate) repository: RepositoryArg,
    /// The title.
    #[arg(long, value_parser = parsed::<Title>)]
    pub(crate) title: Title,
    #[command(flatten)]
    pub(crate) body: BodyArg,
    /// A label to apply. Add agent:run separately with issue edit.
    #[arg(long = "label", value_parser = parsed::<Label>)]
    pub(crate) labels: Vec<Label>,
    /// An Issue to add the new Issue to as a sub-issue.
    #[arg(long, value_parser = issue_number)]
    pub(crate) parent: Option<IssueNumber>,
}

/// Arguments of `issue edit`.
#[derive(Debug, Args)]
pub(crate) struct IssueEditArgs {
    #[command(flatten)]
    pub(crate) repository: RepositoryArg,
    /// The Issue.
    #[arg(long, value_parser = issue_number)]
    pub(crate) number: IssueNumber,
    /// The new title.
    #[arg(long, value_parser = parsed::<Title>)]
    pub(crate) title: Option<Title>,
    #[command(flatten)]
    pub(crate) body: BodyArg,
    /// A label to add. Adding agent:run requires owner confirmation.
    #[arg(long = "add-label", value_parser = parsed::<Label>)]
    pub(crate) add_labels: Vec<Label>,
    /// A label to remove; repeat for more.
    #[arg(long = "remove-label", value_parser = parsed::<Label>)]
    pub(crate) remove_labels: Vec<Label>,
    /// An Issue to add as a sub-issue; repeat for more.
    #[arg(long = "add-sub-issue", value_parser = issue_number)]
    pub(crate) add_sub_issues: Vec<IssueNumber>,
}

/// Arguments of `comment edit`.
#[derive(Debug, Args)]
pub(crate) struct CommentEditArgs {
    #[command(flatten)]
    pub(crate) repository: RepositoryArg,
    /// The comment's database ID.
    #[arg(long, value_parser = database_id)]
    pub(crate) comment_id: DatabaseId,
    #[command(flatten)]
    pub(crate) body: BodyArg,
}

/// Arguments of `review-thread resolve`, and the thread of `review-thread reply`.
#[derive(Debug, Args)]
pub(crate) struct ReviewThreadArgs {
    #[command(flatten)]
    pub(crate) repository: RepositoryArg,
    /// The pull request the thread belongs to.
    #[arg(long, value_parser = issue_number)]
    pub(crate) number: IssueNumber,
    /// The thread's node ID, such as `PRRT_...`.
    #[arg(long, value_parser = parsed::<ReviewThreadId>)]
    pub(crate) thread_id: ReviewThreadId,
}

/// Arguments of `review-thread reply`.
#[derive(Debug, Args)]
pub(crate) struct ReviewThreadReplyArgs {
    #[command(flatten)]
    pub(crate) thread: ReviewThreadArgs,
    #[command(flatten)]
    pub(crate) body: BodyArg,
}

/// Arguments of `run list`.
#[derive(Debug, Args)]
pub(crate) struct RunListArgs {
    #[command(flatten)]
    pub(crate) repository: RepositoryArg,
    /// Only runs on this branch.
    #[arg(long, value_parser = parsed::<BranchName>)]
    pub(crate) branch: Option<BranchName>,
    /// Only runs for this commit.
    #[arg(long, value_parser = parsed::<ObjectId>)]
    pub(crate) head_oid: Option<ObjectId>,
    /// The most runs to return, 1 to 100.
    #[arg(long, value_parser = run_limit)]
    pub(crate) limit: Option<RunLimit>,
}

/// Arguments of `run view`, `run logs`, and `run rerun-failed`.
#[derive(Debug, Args)]
pub(crate) struct RunArgs {
    #[command(flatten)]
    pub(crate) repository: RepositoryArg,
    /// The run's database ID.
    #[arg(long, value_parser = database_id)]
    pub(crate) run_id: DatabaseId,
}

impl From<PartArg> for PrReadPart {
    fn from(part: PartArg) -> Self {
        match part {
            PartArg::Diff => Self::Diff,
            PartArg::Files => Self::Files,
            PartArg::Reviews => Self::Reviews,
            PartArg::ReviewComments => Self::ReviewComments,
            PartArg::Checks => Self::Checks,
        }
    }
}

/// Why a command-line value is not what the protocol accepts.
type ParseError = Box<dyn std::error::Error + Send + Sync>;

/// Parses a value into the protocol type that constrains it.
fn parsed<T>(value: &str) -> Result<T, ParseError>
where
    T: TryFrom<String>,
    T::Error: std::error::Error + Send + Sync + 'static,
{
    T::try_from(value.to_owned()).map_err(Into::into)
}

fn issue_number(value: &str) -> Result<IssueNumber, ParseError> {
    Ok(IssueNumber::from(value.parse::<NonZeroU64>()?))
}

fn database_id(value: &str) -> Result<DatabaseId, ParseError> {
    Ok(DatabaseId::from(value.parse::<NonZeroU64>()?))
}

fn run_limit(value: &str) -> Result<RunLimit, ParseError> {
    Ok(RunLimit::try_from(value.parse::<u8>()?)?)
}

fn lease(value: &str) -> Result<LeaseArg, ParseError> {
    if value == "absent" {
        Ok(LeaseArg::Absent)
    } else {
        parsed::<ObjectId>(value).map(LeaseArg::At)
    }
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    #[test]
    fn the_command_line_definition_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn a_lease_is_absent_or_a_full_object_id() {
        let oid = "a".repeat(40);

        assert!(matches!(lease("absent"), Ok(LeaseArg::Absent)));
        assert!(matches!(lease(&oid), Ok(LeaseArg::At(at)) if at.as_str() == oid));
        assert!(lease("abc123").is_err());
        assert!(lease("main").is_err());
    }
}
