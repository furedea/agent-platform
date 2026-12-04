//! One invocation of gh-gw, from its arguments to what it prints and its exit status.

use std::ffi::OsString;
use std::io::Read;
use std::path::PathBuf;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use clap::Parser;
use github_gateway_protocol::{BranchName, RepoFetchResult, Response};

use crate::cli::Cli;
use crate::failure::Failure;
use crate::git::{GitError, Worktree};
use crate::render;
use crate::reply::{Reply, parse_reply};
use crate::request::{FollowUp, Sources, outgoing};
use crate::transport::{Transport, socket_path};

/// What an invocation may read besides its arguments.
pub struct Environment<'a> {
    /// The directory gh-gw runs in: the agent's git repository, and where relative
    /// `--body-file` paths start.
    pub working_dir: PathBuf,
    /// The value of [`SOCKET_ENV`](crate::SOCKET_ENV), if set.
    pub socket_env: Option<OsString>,
    /// Standard input, read for `--body-file -`.
    pub stdin: &'a mut dyn Read,
}

/// How an invocation ended, and what it prints.
#[derive(Debug)]
pub struct Report {
    /// How it ended.
    pub status: Status,
    /// What goes to standard output.
    pub stdout: String,
    /// What goes to standard error.
    pub stderr: String,
}

/// How an invocation ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// The Gateway carried the request out.
    Success,
    /// The Gateway, or GitHub through it, refused the request.
    Refused,
    /// The command line is not a request the protocol accepts; nothing was sent.
    Usage,
    /// gh-gw could not build the request, reach the Gateway, read its answer, or finish the
    /// local step after a success.
    Failed,
}

impl Status {
    /// The process exit code: 0, 1, 2, or 3, in the order of the variants.
    #[must_use]
    pub fn code(self) -> u8 {
        match self {
            Self::Success => 0,
            Self::Refused => 1,
            Self::Usage => 2,
            Self::Failed => 3,
        }
    }
}

impl std::fmt::Debug for Environment<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Environment")
            .field("working_dir", &self.working_dir)
            .field("socket_env", &self.socket_env)
            .finish_non_exhaustive()
    }
}

/// Runs gh-gw with `args` (the program name first), sending the request through `transport`.
pub fn execute<I, T>(
    args: I,
    environment: &mut Environment<'_>,
    transport: &dyn Transport,
) -> Report
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    match Cli::try_parse_from(args) {
        Ok(cli) => {
            carry_out(cli, environment, transport).unwrap_or_else(|failure| failed(&failure))
        }
        Err(error) => clap_report(&error),
    }
}

fn carry_out(
    cli: Cli,
    environment: &mut Environment<'_>,
    transport: &dyn Transport,
) -> Result<Report, Failure> {
    let socket = socket_path(cli.socket, environment.socket_env.clone());
    let worktree = Worktree::new(environment.working_dir.clone());
    let mut sources = Sources {
        worktree: &worktree,
        working_dir: &environment.working_dir,
        stdin: &mut *environment.stdin,
    };
    let outgoing = outgoing(cli.command, &mut sources)?;
    let request = serde_json::to_vec(&outgoing.request)
        .map_err(|error| Failure::local(format!("cannot encode the request: {error}")))?;
    let answer = transport.exchange(&socket, &request).map_err(|error| {
        Failure::local(format!(
            "cannot exchange the request with the GitHub Gateway at {}: {error}",
            socket.display()
        ))
    })?;
    match parse_reply(&answer)? {
        Reply::Refused(error) => Ok(Report {
            status: Status::Refused,
            stdout: if cli.json {
                format!("{}\n", String::from_utf8_lossy(&answer))
            } else {
                String::new()
            },
            stderr: render::refusal(&error),
        }),
        Reply::Done(response) => {
            follow_up(&worktree, &outgoing.follow_up, &response)?;
            Ok(Report {
                status: Status::Success,
                stdout: render::success(&response, cli.json)?,
                stderr: String::new(),
            })
        }
    }
}

/// Completes a request locally once the Gateway has carried it out.
fn follow_up(
    worktree: &Worktree,
    follow_up: &FollowUp,
    response: &Response,
) -> Result<(), Failure> {
    match (follow_up, response) {
        (FollowUp::RecordPush { remote }, Response::GitPush(result)) => worktree
            .remote(remote)
            .set_tip(result.branch.as_str(), &result.new_oid)
            .map_err(|error| unrecorded_push(&error)),
        (FollowUp::ImportFetch { remote }, Response::RepoFetch(result)) => {
            import_fetch(worktree, result, remote)
        }
        (FollowUp::None, _) => Ok(()),
        (FollowUp::RecordPush { .. }, _) => Err(unexpected_result("git.push")),
        (FollowUp::ImportFetch { .. }, _) => Err(unexpected_result("repo.fetch")),
    }
}

fn import_fetch(
    worktree: &Worktree,
    result: &RepoFetchResult,
    remote: &str,
) -> Result<(), Failure> {
    let bundle = STANDARD
        .decode(result.bundle.as_base64())
        .map_err(|error| Failure::local(format!("the fetched bundle is not base64: {error}")))?;
    let branches: Vec<&BranchName> = result
        .refs
        .as_slice()
        .iter()
        .map(|fetched| &fetched.branch)
        .collect();
    worktree
        .remote(remote)
        .fetch_bundle(&bundle, &branches)
        .map_err(|error| {
            Failure::local(format!(
                "cannot import the fetched branches into the remote-tracking refs of {remote}: {error}"
            ))
        })
}

fn unexpected_result(op: &str) -> Failure {
    Failure::local(format!(
        "the Gateway answered the {op} request with the result of another operation"
    ))
}

fn unrecorded_push(error: &GitError) -> Failure {
    Failure::local(format!(
        "the push succeeded, but the remote-tracking ref was not updated: {error}"
    ))
}

fn failed(failure: &Failure) -> Report {
    let status = match failure {
        Failure::Usage(_) => Status::Usage,
        Failure::Local(_) => Status::Failed,
    };
    Report {
        status,
        stdout: String::new(),
        stderr: format!("gh-gw: {}\n", failure.message()),
    }
}

/// The report of a command line that did not parse, or of `--help` and `--version`.
fn clap_report(error: &clap::Error) -> Report {
    let text = error.render().to_string();
    if error.use_stderr() {
        Report {
            status: Status::Usage,
            stdout: String::new(),
            stderr: text,
        }
    } else {
        Report {
            status: Status::Success,
            stdout: text,
            stderr: String::new(),
        }
    }
}
