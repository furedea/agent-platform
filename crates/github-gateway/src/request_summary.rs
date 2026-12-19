//! What the audit log says about a request: its operation, repository, and target.

use github_gateway_protocol::{
    DatabaseId, IssueNumber, RepoFetchParams, Repository, Request, ReviewThreadId, RunListParams,
};
use serde::Serialize;

use crate::secrets::find_secret;

/// What the audit log records in place of a name that holds a credential.
const REDACTED: &str = "[redacted: credential]";

/// The part of a request the audit log records besides its digest.
#[derive(Debug, Clone)]
pub(crate) struct RequestSummary {
    op: &'static str,
    repository: Repository,
    target: Option<Target>,
}

/// What a request acts on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Target {
    /// A branch.
    #[serde(rename = "ref")]
    Ref(String),
    /// Several branches.
    #[serde(rename = "refs")]
    Refs(Vec<String>),
    /// An Issue or pull request number.
    Number(u64),
    /// A comment's database ID.
    CommentId(u64),
    /// A review thread's node ID.
    ThreadId(String),
    /// A workflow run's database ID.
    RunId(u64),
    /// A step-up approval.
    ApprovalId(String),
}

impl RequestSummary {
    /// The operation's wire name.
    pub(crate) fn op(&self) -> &'static str {
        self.op
    }

    /// The repository the request is about.
    pub(crate) fn repository(&self) -> &Repository {
        &self.repository
    }

    /// The repository as the audit log records it: a name that holds a credential is redacted.
    pub(crate) fn recorded_repository(&self) -> String {
        recorded(self.repository.as_str())
    }

    /// What the request acts on, when it acts on one thing.
    pub(crate) fn target(&self) -> Option<&Target> {
        self.target.as_ref()
    }

    /// The summary of a parsed request.
    pub(crate) fn of(request: &Request) -> Self {
        summarize(request)
    }
}

fn summarize(request: &Request) -> RequestSummary {
    match request {
        Request::GitPush(p) => on("git.push", &p.repository, branch(p.branch.as_str())),
        Request::PrCreate(p) => on("pr.create", &p.repository, branch(p.head.as_str())),
        Request::PrEdit(p) => on("pr.edit", &p.repository, number(p.number)),
        Request::PrComment(p) => on("pr.comment", &p.repository, number(p.number)),
        Request::IssueComment(p) => on("issue.comment", &p.repository, number(p.number)),
        Request::CommentEdit(p) => on("comment.edit", &p.repository, comment(p.comment_id)),
        Request::IssueCreate(p) => summary("issue.create", &p.repository, None),
        Request::IssueEdit(p) => on("issue.edit", &p.repository, number(p.number)),
        Request::ReviewThreadReply(p) => {
            on("review_thread.reply", &p.repository, thread(&p.thread_id))
        }
        Request::ReviewThreadResolve(p) => {
            on("review_thread.resolve", &p.repository, thread(&p.thread_id))
        }
        Request::PrRead(p) => on("pr.read", &p.repository, number(p.number)),
        Request::RunList(p) => summary("run.list", &p.repository, listed_branch(p)),
        Request::RunView(p) => on("run.view", &p.repository, run(p.run_id)),
        Request::RunLogs(p) => on("run.logs", &p.repository, run(p.run_id)),
        Request::RunRerunFailed(p) => on("run.rerun_failed", &p.repository, run(p.run_id)),
        Request::RepoFetch(p) => summary("repo.fetch", &p.repository, fetched_branches(p)),
        Request::ApprovalStatus(p) => on(
            "approval.status",
            &p.repository,
            Target::ApprovalId(p.approval_id.as_str().to_owned()),
        ),
        Request::PrAutoMerge(p) => on("pr.auto_merge", &p.repository, number(p.number)),
    }
}

fn summary(op: &'static str, repository: &Repository, target: Option<Target>) -> RequestSummary {
    RequestSummary {
        op,
        repository: repository.clone(),
        target,
    }
}

fn on(op: &'static str, repository: &Repository, target: Target) -> RequestSummary {
    summary(op, repository, Some(target))
}

/// `text` for the audit log, or a note in its place when it holds a credential: a branch name or
/// a thread ID is chosen by the agent, and the log never holds a credential.
pub(crate) fn recorded(text: &str) -> String {
    if find_secret(text.as_bytes()).is_some() {
        REDACTED.to_owned()
    } else {
        text.to_owned()
    }
}

fn branch(name: &str) -> Target {
    Target::Ref(recorded(name))
}

fn number(number: IssueNumber) -> Target {
    Target::Number(number.get().get())
}

fn comment(id: DatabaseId) -> Target {
    Target::CommentId(id.get().get())
}

fn thread(id: &ReviewThreadId) -> Target {
    Target::ThreadId(recorded(id.as_str()))
}

fn run(id: DatabaseId) -> Target {
    Target::RunId(id.get().get())
}

fn listed_branch(params: &RunListParams) -> Option<Target> {
    params.branch.as_ref().map(|name| branch(name.as_str()))
}

fn fetched_branches(params: &RepoFetchParams) -> Option<Target> {
    let names = |branches: &[_]| {
        branches
            .iter()
            .map(|name: &github_gateway_protocol::BranchName| recorded(name.as_str()))
            .collect()
    };
    params
        .branches
        .as_ref()
        .map(|branches| Target::Refs(names(branches.as_slice())))
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn arbitrary_text() -> impl Strategy<Value = String> {
        proptest::collection::vec(any::<char>(), 0..=120)
            .prop_map(|chars| chars.into_iter().collect())
    }

    proptest! {
        #[test]
        fn recorded_redacts_exactly_the_texts_holding_a_credential(text in arbitrary_text()) {
            let recorded = recorded(&text);

            if find_secret(text.as_bytes()).is_some() {
                prop_assert_eq!(recorded, REDACTED);
            } else {
                prop_assert_eq!(recorded, text);
            }
        }
    }
}
