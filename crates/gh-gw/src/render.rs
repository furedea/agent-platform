//! What gh-gw prints: a short summary for people, or JSON for programs.

use github_gateway_protocol::{
    ApprovalPending, ApprovalStatusResult, AutoMergeOutcome, AutoMergePending, AutoMergeReason,
    ErrorCause, ErrorResponse, GitPushOutcome, GitPushResult, JobLog, ObjectId, RepoFetchResult,
    Response, RunLogsResult,
};
use serde::Serialize;
use serde_json::json;

use crate::failure::Failure;

/// The standard output of a request the Gateway carried out: JSON when `json`, else a summary.
pub(crate) fn success(response: &Response, json: bool) -> Result<String, Failure> {
    if json {
        json_line(response)
    } else {
        summary(response)
    }
}

/// The text for standard output of a request the Gateway carried out.
fn summary(response: &Response) -> Result<String, Failure> {
    match response {
        Response::GitPush(GitPushOutcome::Pushed(result)) => Ok(pushed(result)),
        Response::GitPush(GitPushOutcome::ApprovalRequired(pending)) => Ok(held(pending)),
        Response::ApprovalStatus(status) => Ok(approval_status(status)),
        Response::PrCreate(pull) | Response::PrEdit(pull) => Ok(line(&pull.url)),
        Response::IssueCreate(issue) | Response::IssueEdit(issue) => Ok(line(&issue.url)),
        Response::PrComment(comment)
        | Response::IssueComment(comment)
        | Response::CommentEdit(comment)
        | Response::ReviewThreadReply(comment) => Ok(line(&comment.url)),
        Response::ReviewThreadResolve(result) => {
            Ok(line(&format!("resolved {}", result.thread_id.as_str())))
        }
        Response::RunRerunFailed(result) => Ok(line(&format!(
            "re-running the failed jobs of run {}",
            result.run_id.get()
        ))),
        Response::RepoFetch(result) => Ok(fetched(result)),
        Response::RunLogs(result) => Ok(logs(result)),
        Response::PrRead(result) => pretty(result),
        Response::RunList(result) => pretty(result),
        Response::RunView(result) => pretty(result),
        Response::PrAutoMerge(outcome) => Ok(auto_merge(outcome)),
    }
}

/// The summary of `pr.auto_merge`: what was merged, blocked, or deferred.
fn auto_merge(outcome: &AutoMergeOutcome) -> String {
    match outcome {
        AutoMergeOutcome::Merged(merged) => line(&format!(
            "merged pull request #{} at {}: {} -> {} ({})",
            merged.number.get(),
            level_label(merged.level),
            merged.head_sha.as_str(),
            merged.merge_sha.as_str(),
            merged.url,
        )),
        AutoMergeOutcome::Blocked(blocked) => {
            let header = line(&format!(
                "blocked pull request #{} at {}",
                blocked.number.get(),
                blocked.head_sha.as_str(),
            ));
            let reasons: String = blocked
                .reasons
                .as_slice()
                .iter()
                .map(blocked_reason)
                .collect();
            header + &reasons
        }
        AutoMergeOutcome::Pending(pending) => pending_summary(pending),
    }
}

fn blocked_reason(reason: &AutoMergeReason) -> String {
    let category = serde_json::to_value(reason.category).unwrap_or_default();
    line(&format!(
        "  {}: {}",
        category.as_str().unwrap_or("unknown"),
        reason.detail.as_str(),
    ))
}

fn pending_summary(pending: &AutoMergePending) -> String {
    let state = serde_json::to_value(pending.state).unwrap_or_default();
    line(&format!(
        "pending pull request #{} at {}: {} (retry after {}s)",
        pending.number.get(),
        pending.head_sha.as_str(),
        state.as_str().unwrap_or("unknown"),
        pending.retry_after_seconds,
    ))
}

fn level_label(level: github_gateway_protocol::AutoMergeLevel) -> &'static str {
    match level {
        github_gateway_protocol::AutoMergeLevel::L0 => "L0",
        github_gateway_protocol::AutoMergeLevel::L1 => "L1",
    }
}

/// The JSON line for standard output of a request the Gateway carried out. It is the response
/// as the protocol defines it, except that a fetch's bundle, already imported, is left out.
fn json_line(response: &Response) -> Result<String, Failure> {
    let value = if let Response::RepoFetch(result) = response {
        json!({ "op": "repo.fetch", "result": { "refs": result.refs } })
    } else {
        serde_json::to_value(response).map_err(|error| unprintable(&error))?
    };
    Ok(line(&value.to_string()))
}

/// The message for standard error of a refused request.
pub(crate) fn refusal(error: &ErrorResponse) -> String {
    let message = error.message.as_str();
    match error.cause {
        ErrorCause::Gateway(code) => {
            let code = serde_json::to_value(code).unwrap_or_default();
            let code = code.as_str().unwrap_or("unknown");
            line(&format!(
                "gh-gw: the Gateway refused the request ({code}): {message}"
            ))
        }
        ErrorCause::GithubRejected(status) => line(&format!(
            "gh-gw: GitHub refused the request (github_rejected, HTTP {}): {message}",
            status.get()
        )),
    }
}

fn pushed(result: &GitPushResult) -> String {
    let old = result
        .old_oid
        .as_ref()
        .map_or("(new branch)", ObjectId::as_str);
    line(&format!(
        "pushed {}: {old} -> {}",
        result.branch.as_str(),
        result.new_oid.as_str()
    ))
}

/// A push the Gateway holds: what the owner has to approve, and how to follow it.
fn held(pending: &ApprovalPending) -> String {
    let mut text = line(&format!(
        "held {} at {} for the owner's approval {} (expires {}); nothing was pushed",
        pending.branch.as_str(),
        pending.new_oid.as_str(),
        pending.approval_id.as_str(),
        pending.expires_at,
    ));
    for change in &pending.workflow_changes {
        let kind = serde_json::to_value(change.change).unwrap_or_default();
        text.push_str(&line(&format!(
            "  {} {} in {}",
            kind.as_str().unwrap_or("changed"),
            change.path,
            change.commit.as_str()
        )));
    }
    text.push_str(&line(&format!(
        "follow it with: gh-gw approval status --repo <owner/name> {}",
        pending.approval_id.as_str()
    )));
    text
}

fn approval_status(status: &ApprovalStatusResult) -> String {
    let state = serde_json::to_value(status.state).unwrap_or_default();
    line(&format!(
        "approval {} of {} at {}: {} (expires {})",
        status.approval_id.as_str(),
        status.branch.as_str(),
        status.new_oid.as_str(),
        state.as_str().unwrap_or("unknown"),
        status.expires_at,
    ))
}

fn fetched(result: &RepoFetchResult) -> String {
    result
        .refs
        .as_slice()
        .iter()
        .map(|fetched| {
            line(&format!(
                "{} {}",
                fetched.oid.as_str(),
                fetched.branch.as_str()
            ))
        })
        .collect()
}

fn logs(result: &RunLogsResult) -> String {
    result.logs.iter().map(job_log).collect()
}

fn job_log(job: &JobLog) -> String {
    let header = line(&format!(
        "== {} (job {}) ==",
        job.job_name,
        job.job_id.get()
    ));
    let log = job.log.strip_suffix('\n').unwrap_or(&job.log);
    header + &line(log)
}

fn pretty(value: &impl Serialize) -> Result<String, Failure> {
    serde_json::to_string_pretty(value)
        .map(|text| line(&text))
        .map_err(|error| unprintable(&error))
}

fn line(text: &str) -> String {
    format!("{text}\n")
}

fn unprintable(error: &serde_json::Error) -> Failure {
    Failure::local(format!("cannot print the response: {error}"))
}

#[cfg(test)]
mod tests {
    use github_gateway_protocol::ErrorResponse;

    use super::*;

    fn error(json: &str) -> ErrorResponse {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn a_refusal_names_its_code_and_message() {
        let text = refusal(&error(
            r#"{"code":"lease_mismatch","message":"the branch moved"}"#,
        ));

        assert!(text.contains("lease_mismatch"), "{text}");
        assert!(text.contains("the branch moved"), "{text}");
    }

    #[test]
    fn a_refusal_by_github_names_its_http_status() {
        let text = refusal(&error(
            r#"{"code":"github_rejected","message":"Validation Failed","github_status":422}"#,
        ));

        assert!(text.contains("github_rejected"), "{text}");
        assert!(text.contains("422"), "{text}");
        assert!(text.contains("Validation Failed"), "{text}");
    }
}
