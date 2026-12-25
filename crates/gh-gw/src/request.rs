//! Turning a parsed command into the request to send, and what to do locally once it succeeds.

use std::io::Read;
use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use github_gateway_protocol::{
    AgentBranchName, Body, Bundle, CommentEditParams, GitPushParams, IssueChanges,
    IssueChangesFields, IssueCreateParams, IssueEditParams, NumberedComment, PrAutoMergeParams,
    PrChanges, PrChangesFields, PrCreateParams, PrEditParams, PrReadParams, PrReadPart, PushLease,
    RepoFetchParams, Request, ReviewThreadRef, ReviewThreadReplyParams, RunListParams, RunRef,
    UniqueList,
};

use crate::cli::{
    BodyArg, Command, CommentCommand, CommentEditArgs, GitCommand, GitPushArgs, IssueCommand,
    IssueCreateArgs, IssueEditArgs, LeaseArg, NumberedCommentArgs, PartArg, PrAutoMergeArgs,
    PrCommand, PrCreateArgs, PrEditArgs, PrReadArgs, RepoCommand, RepoFetchArgs, ReviewThreadArgs,
    ReviewThreadCommand, RunArgs, RunCommand, RunListArgs,
};
use crate::failure::Failure;
use crate::git::{Remote, Worktree};
use crate::pr_body::{validate_japanese_body, validate_pr_body_length};
use crate::pr_title::validate_pr_title;

/// A request ready to send, and the local step that completes it.
#[derive(Debug)]
pub(crate) struct Outgoing {
    pub(crate) request: Request,
    pub(crate) follow_up: FollowUp,
}

/// What gh-gw does in the agent's repository after the Gateway carried out the request.
#[derive(Debug)]
pub(crate) enum FollowUp {
    /// Nothing.
    None,
    /// Point the remote-tracking ref of the pushed branch at the pushed commit.
    RecordPush {
        /// The remote whose tracking ref follows the branch.
        remote: String,
    },
    /// Fetch the returned bundle into the remote-tracking refs of `remote`.
    ImportFetch {
        /// The remote whose tracking refs receive the branches.
        remote: String,
    },
}

/// What building a request may read: the agent's repository and standard input.
pub(crate) struct Sources<'a> {
    pub(crate) worktree: &'a Worktree,
    pub(crate) working_dir: &'a Path,
    pub(crate) stdin: &'a mut dyn Read,
}

/// Builds the request for `command`, reading bodies and making a push's bundle.
pub(crate) fn outgoing(command: Command, sources: &mut Sources<'_>) -> Result<Outgoing, Failure> {
    match command {
        Command::Git(GitCommand::Push(args)) => push_request(args, sources.worktree),
        Command::Repo(RepoCommand::Fetch(args)) => repo_fetch(args),
        Command::Pr(command) => without_follow_up(pull_request(command, sources)),
        Command::Issue(command) => without_follow_up(issue(command, sources)),
        Command::Comment(CommentCommand::Edit(args)) => {
            without_follow_up(comment_edit(args, sources))
        }
        Command::ReviewThread(command) => without_follow_up(review_thread(command, sources)),
        Command::Run(command) => without_follow_up(Ok(run(command))),
    }
}

fn without_follow_up(request: Result<Request, Failure>) -> Result<Outgoing, Failure> {
    request.map(|request| Outgoing {
        request,
        follow_up: FollowUp::None,
    })
}

fn comment_edit(args: CommentEditArgs, sources: &mut Sources<'_>) -> Result<Request, Failure> {
    Ok(Request::CommentEdit(CommentEditParams {
        repository: args.repository.repository,
        comment_id: args.comment_id,
        body: required_body(args.body, sources)?,
    }))
}

/// The `git.push` request for the local branch: its tip, its lease, and its bundle.
fn push_request(args: GitPushArgs, worktree: &Worktree) -> Result<Outgoing, Failure> {
    let new_oid = worktree.branch_tip(&args.branch).map_err(|error| {
        Failure::local(format!(
            "cannot find the local branch {}: {error}",
            args.branch.as_str()
        ))
    })?;
    let remote = worktree.remote(&args.remote);
    let lease = match args.lease {
        Some(LeaseArg::Absent) => PushLease::Absent {},
        Some(LeaseArg::At(oid)) => PushLease::At { oid },
        None => tracked_lease(remote, &args.branch)?,
    };
    let bundle = push_bundle(remote, &args.branch)?;
    Ok(Outgoing {
        request: Request::GitPush(GitPushParams {
            repository: args.repository.repository,
            branch: args.branch,
            bundle,
            new_oid,
            lease,
        }),
        follow_up: FollowUp::RecordPush {
            remote: args.remote,
        },
    })
}

/// The bundle of `branch` that a push sends, in base64.
fn push_bundle(remote: Remote<'_>, branch: &AgentBranchName) -> Result<Bundle, Failure> {
    let name = branch.as_str();
    let bytes = remote
        .bundle_for_push(branch)
        .map_err(|error| Failure::local(format!("cannot bundle the branch {name}: {error}")))?;
    encoded_bundle(&bytes, name)
}

/// Replaces the bundle of a `git.push` request with one holding the branch's whole history,
/// for a Gateway whose mirror lacks commits the remote-tracking refs reach, such as those of a
/// branch deleted or force-pushed since. Other requests are left as they are.
pub(crate) fn use_self_contained_bundle(
    request: &mut Request,
    worktree: &Worktree,
) -> Result<(), Failure> {
    let Request::GitPush(params) = request else {
        return Ok(());
    };
    let name = params.branch.as_str();
    let bytes = worktree
        .self_contained_bundle(&params.branch)
        .map_err(|error| {
            Failure::local(format!(
                "cannot bundle the whole history of the branch {name}: {error}"
            ))
        })?;
    params.bundle = encoded_bundle(&bytes, name)?;
    Ok(())
}

/// The bundle bytes of the branch `name`, in base64.
fn encoded_bundle(bytes: &[u8], name: &str) -> Result<Bundle, Failure> {
    Bundle::try_from(STANDARD.encode(bytes)).map_err(|error| {
        Failure::local(format!(
            "cannot encode the bundle of the branch {name} as base64: {error}"
        ))
    })
}

/// The lease the remote-tracking ref implies: at its commit, or absent when there is none.
fn tracked_lease(remote: Remote<'_>, branch: &AgentBranchName) -> Result<PushLease, Failure> {
    let tip = remote
        .tip(branch.as_str())
        .map_err(|error| Failure::local(format!("cannot read the remote-tracking ref: {error}")))?;
    Ok(tip.map_or(PushLease::Absent {}, |oid| PushLease::At { oid }))
}

fn repo_fetch(args: RepoFetchArgs) -> Result<Outgoing, Failure> {
    Ok(Outgoing {
        request: Request::RepoFetch(RepoFetchParams {
            repository: args.repository.repository,
            branches: unique_or_none(args.branches)?,
        }),
        follow_up: FollowUp::ImportFetch {
            remote: args.remote,
        },
    })
}

fn pull_request(command: PrCommand, sources: &mut Sources<'_>) -> Result<Request, Failure> {
    match command {
        PrCommand::Create(args) => pr_create(args, sources),
        PrCommand::Edit(args) => pr_edit(args, sources),
        PrCommand::Comment(args) => numbered_comment(args, sources).map(Request::PrComment),
        PrCommand::Read(args) => pr_read(args),
        PrCommand::AutoMerge(args) => Ok(pr_auto_merge(args)),
    }
}

fn pr_auto_merge(args: PrAutoMergeArgs) -> Request {
    Request::PrAutoMerge(PrAutoMergeParams {
        dry_run: args.dry_run,
        repository: args.repository.repository,
        number: args.number,
    })
}

fn pr_create(args: PrCreateArgs, sources: &mut Sources<'_>) -> Result<Request, Failure> {
    let title = validate_pr_title(args.title)?;
    let body = required_body(args.body, sources)?;
    validate_pr_body_length(body.as_str()).map_err(Failure::usage)?;
    validate_japanese_body(body.as_str()).map_err(Failure::usage)?;
    Ok(Request::PrCreate(PrCreateParams {
        repository: args.repository.repository,
        title,
        body,
        base: args.base,
        head: args.head,
        draft: args.draft,
    }))
}

fn pr_edit(args: PrEditArgs, sources: &mut Sources<'_>) -> Result<Request, Failure> {
    let title = args.title.map(validate_pr_title).transpose()?;
    let draft = match (args.draft, args.ready) {
        (true, _) => Some(true),
        (false, true) => Some(false),
        (false, false) => None,
    };
    let body = optional_body(args.body, sources)?;
    if let Some(body) = &body {
        validate_pr_body_length(body.as_str()).map_err(Failure::usage)?;
        validate_japanese_body(body.as_str()).map_err(Failure::usage)?;
    }
    let fields = PrChangesFields {
        title,
        body,
        base: args.base,
        draft,
    };
    Ok(Request::PrEdit(PrEditParams {
        repository: args.repository.repository,
        number: args.number,
        changes: PrChanges::try_from(fields).map_err(Failure::usage)?,
    }))
}

fn pr_read(args: PrReadArgs) -> Result<Request, Failure> {
    let parts: Vec<PrReadPart> = if args.include.is_empty() {
        ALL_PARTS.into_iter().map(PrReadPart::from).collect()
    } else {
        args.include.into_iter().map(PrReadPart::from).collect()
    };
    Ok(Request::PrRead(PrReadParams {
        repository: args.repository.repository,
        number: args.number,
        include: UniqueList::try_from(parts).map_err(Failure::usage)?,
    }))
}

/// Every part of a pull request, which `pr read` returns when `--include` is not given.
const ALL_PARTS: [PartArg; 5] = [
    PartArg::Diff,
    PartArg::Files,
    PartArg::Reviews,
    PartArg::ReviewComments,
    PartArg::Checks,
];

fn issue(command: IssueCommand, sources: &mut Sources<'_>) -> Result<Request, Failure> {
    match command {
        IssueCommand::Create(args) => issue_create(args, sources),
        IssueCommand::Edit(args) => issue_edit(args, sources),
        IssueCommand::Comment(args) => numbered_comment(args, sources).map(Request::IssueComment),
    }
}

fn issue_create(args: IssueCreateArgs, sources: &mut Sources<'_>) -> Result<Request, Failure> {
    let body = required_body(args.body, sources)?;
    validate_japanese_body(body.as_str()).map_err(Failure::usage)?;
    Ok(Request::IssueCreate(IssueCreateParams {
        repository: args.repository.repository,
        title: args.title,
        body,
        labels: unique_or_none(args.labels)?,
        parent: args.parent,
    }))
}

fn issue_edit(args: IssueEditArgs, sources: &mut Sources<'_>) -> Result<Request, Failure> {
    let body = optional_body(args.body, sources)?;
    if let Some(body) = &body {
        validate_japanese_body(body.as_str()).map_err(Failure::usage)?;
    }
    let fields = IssueChangesFields {
        title: args.title,
        body,
        add_labels: unique_or_none(args.add_labels)?,
        remove_labels: unique_or_none(args.remove_labels)?,
        add_sub_issues: unique_or_none(args.add_sub_issues)?,
    };
    Ok(Request::IssueEdit(IssueEditParams {
        repository: args.repository.repository,
        number: args.number,
        changes: IssueChanges::try_from(fields).map_err(Failure::usage)?,
    }))
}

fn numbered_comment(
    args: NumberedCommentArgs,
    sources: &mut Sources<'_>,
) -> Result<NumberedComment, Failure> {
    Ok(NumberedComment {
        repository: args.repository.repository,
        number: args.number,
        body: required_body(args.body, sources)?,
    })
}

fn review_thread(
    command: ReviewThreadCommand,
    sources: &mut Sources<'_>,
) -> Result<Request, Failure> {
    match command {
        ReviewThreadCommand::Reply(args) => {
            let ReviewThreadArgs {
                repository,
                number,
                thread_id,
            } = args.thread;
            Ok(Request::ReviewThreadReply(ReviewThreadReplyParams {
                repository: repository.repository,
                number,
                thread_id,
                body: required_body(args.body, sources)?,
            }))
        }
        ReviewThreadCommand::Resolve(args) => Ok(Request::ReviewThreadResolve(ReviewThreadRef {
            repository: args.repository.repository,
            number: args.number,
            thread_id: args.thread_id,
        })),
    }
}

fn run(command: RunCommand) -> Request {
    match command {
        RunCommand::List(args) => Request::RunList(run_list(args)),
        RunCommand::View(args) => Request::RunView(run_ref(args)),
        RunCommand::Logs(args) => Request::RunLogs(run_ref(args)),
        RunCommand::RerunFailed(args) => Request::RunRerunFailed(run_ref(args)),
    }
}

fn run_list(args: RunListArgs) -> RunListParams {
    RunListParams {
        repository: args.repository.repository,
        branch: args.branch,
        head_oid: args.head_oid,
        limit: args.limit,
    }
}

fn run_ref(args: RunArgs) -> RunRef {
    RunRef {
        repository: args.repository.repository,
        run_id: args.run_id,
    }
}

/// A list the protocol requires to be distinct and non-empty, or `None` when nothing was given.
fn unique_or_none<T: PartialEq, const MAX: usize>(
    items: Vec<T>,
) -> Result<Option<UniqueList<T, MAX>>, Failure> {
    if items.is_empty() {
        return Ok(None);
    }
    UniqueList::try_from(items)
        .map(Some)
        .map_err(Failure::usage)
}

fn required_body(body: BodyArg, sources: &mut Sources<'_>) -> Result<Body, Failure> {
    optional_body(body, sources)?.ok_or_else(|| Failure::usage("--body or --body-file is required"))
}

/// The body given by `--body` or read from `--body-file`, if either was given.
fn optional_body(body: BodyArg, sources: &mut Sources<'_>) -> Result<Option<Body>, Failure> {
    let Some(text) = body_text(body, sources)? else {
        return Ok(None);
    };
    Body::try_from(text).map(Some).map_err(|error| {
        Failure::usage(format!(
            "the body given by --body or --body-file is not a valid body: {error}"
        ))
    })
}

/// The text of `--body`, or the contents of `--body-file`.
fn body_text(body: BodyArg, sources: &mut Sources<'_>) -> Result<Option<String>, Failure> {
    match (body.body, body.body_file) {
        (Some(text), _) => Ok(Some(text)),
        (None, Some(path)) => read_body_file(&path, sources).map(Some),
        (None, None) => Ok(None),
    }
}

fn read_body_file(path: &Path, sources: &mut Sources<'_>) -> Result<String, Failure> {
    let mut text = String::new();
    let read = if path == Path::new("-") {
        sources.stdin.read_to_string(&mut text).map(|_| ())
    } else {
        std::fs::read_to_string(sources.working_dir.join(path)).map(|read| text = read)
    };
    read.map_err(|error| {
        Failure::local(format!(
            "cannot read the body from {}: {error}",
            path.display()
        ))
    })?;
    Ok(text)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use clap::Parser;

    use super::*;
    use crate::cli::{Cli, Invocation};

    const REPO: &str = "furedea/platform";

    fn request(command_line: &str) -> Result<Request, Failure> {
        let cli =
            Cli::try_parse_from(std::iter::once("gh-gw").chain(command_line.split_whitespace()))
                .unwrap();
        let worktree = Worktree::new(PathBuf::from("."));
        let mut stdin = std::io::empty();
        let mut sources = Sources {
            worktree: &worktree,
            working_dir: Path::new("."),
            stdin: &mut stdin,
        };
        let command = match cli.command {
            Invocation::Remote(command) => command,
            Invocation::Config(_) => return Err(Failure::usage("local command")),
        };
        outgoing(command, &mut sources).map(|outgoing| outgoing.request)
    }

    fn pr_create(body: &str) -> Result<Request, Failure> {
        request(&format!(
            "pr create --repo {REPO} --title t --body {body} --base main --head feat/x"
        ))
    }

    fn issue_create(body: &str) -> Result<Request, Failure> {
        request(&format!(
            "issue create --repo {REPO} --title t --body {body}"
        ))
    }

    fn edit(command: &str, body: &str) -> Result<Request, Failure> {
        request(&format!(
            "{command} edit --repo {REPO} --number 1 --body {body}"
        ))
    }

    fn comment(command: &str, body: &str) -> Result<Request, Failure> {
        request(&format!(
            "{command} comment --repo {REPO} --number 1 --body {body}"
        ))
    }

    fn assert_refused(result: Result<Request, Failure>) {
        let error = result.unwrap_err();
        assert!(
            matches!(&error, Failure::Usage(message) if message.contains("must be written in Japanese")),
            "{error:?}"
        );
    }

    fn assert_accepted(result: Result<Request, Failure>) {
        let error = result.err();
        assert!(error.is_none(), "{error:?}");
    }

    #[test]
    fn english_bodies_are_refused_for_pr_and_issue_create_and_edit() {
        assert_refused(pr_create("English"));
        assert_refused(edit("pr", "English"));
        assert_refused(issue_create("English"));
        assert_refused(edit("issue", "English"));
    }

    #[test]
    fn japanese_bodies_and_english_comments_are_accepted() {
        assert_accepted(pr_create("本文です"));
        assert_accepted(edit("pr", "本文です"));
        assert_accepted(issue_create("本文です"));
        assert_accepted(edit("issue", "本文です"));
        assert_accepted(comment("pr", "English"));
        assert_accepted(comment("issue", "English"));
        assert_accepted(request(&format!(
            "comment edit --repo {REPO} --comment-id 1 --body English"
        )));
        assert_accepted(request(&format!(
            "review-thread reply --repo {REPO} --number 1 --thread-id PRRT_1 --body English"
        )));
    }
}
