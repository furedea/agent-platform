//! `issue.create` and `issue.edit`.

use github_gateway_protocol::{
    Body, ErrorCause, ErrorCode, IssueChangesFields, IssueCreateParams, IssueEditParams,
    IssueNumber, IssueRef, Label, Labels, Repository, Title,
};
use serde_json::{Value, json};

use super::{
    Operations, from_github, has_members, number_at, refuse_secret, refuse_secret_in, text_at,
    without_nulls,
};
use crate::audit::DispatchDecision;
use crate::error::{Outcome, Refusal};
use crate::github_client::{encode_segment, repo_path};
use crate::owner_verification::VerificationFailure;

pub(super) async fn create(ops: &Operations, params: &IssueCreateParams) -> Outcome<IssueRef> {
    if includes_agent_run(params.labels.as_ref()) {
        let refusal = Refusal::gateway(
            ErrorCode::AgentRunOnCreate,
            "create the Issue without agent:run, then request it separately with issue.edit",
        );
        ops.audit.record_dispatch(
            &params.repository,
            DispatchDecision::RefusedOnCreate(refusal.cause()),
        );
        return Err(refusal);
    }
    refuse_secret("title", params.title.as_str())?;
    refuse_secret("body", params.body.as_str())?;
    refuse_secrets_in_labels(params.labels.as_ref().map(Labels::as_slice))?;
    let labels = params
        .labels
        .as_ref()
        .map(|labels| label_names(labels.as_slice()));
    let body = without_nulls(json!({
        "title": params.title.as_str(),
        "body": params.body.as_str(),
        "labels": labels,
    }));
    let created = ops
        .github
        .post(&repo_path(&params.repository, "/issues"), &body)
        .await?;
    link_to_parent(ops, params, &created).await?;
    issue_ref(&created)
}

pub(super) async fn edit(ops: &Operations, params: &IssueEditParams) -> Outcome<IssueRef> {
    let number = params.number.get();
    let changes = params.changes.fields();
    let adding_agent_run = includes_agent_run(changes.add_labels.as_ref());
    if adding_agent_run && modifies_issue_content(changes) {
        let refusal = Refusal::gateway(
            ErrorCode::InvalidRequest,
            "apply title, body, or sub-issue edits separately before requesting agent:run",
        );
        ops.audit.record_dispatch(
            &params.repository,
            DispatchDecision::Denied(number.into(), refusal.cause()),
        );
        return Err(refusal);
    }
    let path = repo_path(&params.repository, &format!("/issues/{number}"));
    let issue = ops.github.get(&path).await?;
    refuse_pull_request(&issue, number)?;
    refuse_secret_in("title", changes.title.as_ref().map(Title::as_str))?;
    refuse_secret_in("body", changes.body.as_ref().map(Body::as_str))?;
    refuse_secrets_in_labels(changes.add_labels.as_ref().map(Labels::as_slice))?;
    // An edit can make several writes. Require confirmation before the first one.
    let issue = if adding_agent_run {
        confirm_dispatch(ops, params).await?;
        verify_unchanged_issue(ops, params, &issue).await?
    } else {
        issue
    };
    let edits = issue_edits(changes);
    let current = if has_members(&edits) {
        ops.github.patch(&path, &edits).await?
    } else {
        issue
    };
    change_labels(ops, &path, changes)
        .await
        .map_err(|refusal| refusal.with_note(PARTLY_APPLIED))?;
    add_sub_issues(ops, params)
        .await
        .map_err(|refusal| refusal.with_note(PARTLY_APPLIED))?;
    issue_ref(&current)
}

/// What a failed step of `issue.edit` says about the steps before it.
const PARTLY_APPLIED: &str =
    "earlier changes of this request may already be applied and are not rolled back";

/// Refuses a pull request: an Issue edit is not a pull request edit.
fn refuse_pull_request(issue: &Value, number: impl std::fmt::Display) -> Outcome<()> {
    if issue.get("pull_request").is_some() {
        Err(Refusal::not_found(format!(
            "#{number} is a pull request; edit it with pr.edit"
        )))
    } else {
        Ok(())
    }
}

/// The fields of an Issue that a `PATCH` changes.
fn issue_edits(changes: &IssueChangesFields) -> Value {
    without_nulls(json!({
        "title": changes.title.as_ref().map(Title::as_str),
        "body": changes.body.as_ref().map(Body::as_str),
    }))
}

/// Adds the new Issue under its parent, if the request names one.
async fn link_to_parent(
    ops: &Operations,
    params: &IssueCreateParams,
    created: &Value,
) -> Outcome<()> {
    let Some(parent) = params.parent else {
        return Ok(());
    };
    let child_id = number_at(created, "/id")?;
    let link = SubIssueLink {
        repository: &params.repository,
        parent,
        child_id,
    };
    let linked = add_sub_issue(ops, &link).await;
    linked.map_err(|refusal| after_creation(created, &refusal))
}

/// Adds and removes the labels the changes name.
async fn change_labels(
    ops: &Operations,
    issue_path: &str,
    changes: &IssueChangesFields,
) -> Outcome<()> {
    if let Some(labels) = &changes.add_labels {
        let body = json!({ "labels": label_names(labels.as_slice()) });
        ops.github
            .post(&format!("{issue_path}/labels"), &body)
            .await?;
    }
    if let Some(labels) = &changes.remove_labels {
        remove_labels(ops, issue_path, labels.as_slice()).await?;
    }
    Ok(())
}

/// Takes labels off an Issue. A label the Issue does not carry is already gone.
async fn remove_labels(ops: &Operations, issue_path: &str, labels: &[Label]) -> Outcome<()> {
    for label in labels {
        let path = format!("{issue_path}/labels/{}", encode_segment(label.as_str()));
        ignore_missing(ops.github.delete(&path).await)?;
    }
    Ok(())
}

/// Adds the Issues the changes name as sub-issues of the edited Issue.
async fn add_sub_issues(ops: &Operations, params: &IssueEditParams) -> Outcome<()> {
    let children = params.changes.fields().add_sub_issues.as_ref();
    for child in children.map_or(&[][..], |children| children.as_slice()) {
        let path = repo_path(&params.repository, &format!("/issues/{}", child.get()));
        let issue = ops.github.get(&path).await?;
        let child_id = number_at(&issue, "/id")?;
        let link = SubIssueLink {
            repository: &params.repository,
            parent: params.number,
            child_id,
        };
        add_sub_issue(ops, &link).await?;
    }
    Ok(())
}

/// An Issue to add under a parent: the child's database ID, which is not its number.
struct SubIssueLink<'a> {
    repository: &'a Repository,
    parent: IssueNumber,
    child_id: u64,
}

/// Adds a sub-issue under its parent.
async fn add_sub_issue(ops: &Operations, link: &SubIssueLink<'_>) -> Outcome<()> {
    let path = repo_path(
        link.repository,
        &format!("/issues/{}/sub_issues", link.parent.get()),
    );
    let body = json!({ "sub_issue_id": link.child_id });
    ops.github.post(&path, &body).await.map(|_| ())
}

/// Treats GitHub's 404 as success, for a change that asks for something to be gone.
fn ignore_missing(result: Outcome<Value>) -> Outcome<()> {
    match result {
        Err(refusal) if is_missing(&refusal) => Ok(()),
        other => other.map(|_| ()),
    }
}

/// Whether GitHub refused because the thing to remove is not there.
fn is_missing(refusal: &Refusal) -> bool {
    matches!(refusal.cause(), ErrorCause::GithubRejected(status) if status.get() == 404)
}

/// The refusal for a step after the Issue was created, which says the Issue exists.
fn after_creation(created: &Value, refusal: &Refusal) -> Refusal {
    let number = created
        .get("number")
        .and_then(Value::as_u64)
        .unwrap_or_default();
    refusal.with_message(format!(
        "Issue #{number} was created, but linking it failed"
    ))
}

async fn verify_unchanged_issue(
    ops: &Operations,
    params: &IssueEditParams,
    before: &Value,
) -> Outcome<Value> {
    let number = params.number.get();
    let path = repo_path(&params.repository, &format!("/issues/{number}"));
    let after = ops.github.get(&path).await?;
    refuse_pull_request(&after, number)?;
    if issue_snapshot(before) == issue_snapshot(&after) {
        return Ok(after);
    }
    let refusal = Refusal::gateway(
        ErrorCode::ApprovalMismatch,
        "the Issue changed while waiting for owner confirmation",
    );
    ops.audit.record_dispatch(
        &params.repository,
        DispatchDecision::Denied(number.into(), refusal.cause()),
    );
    Err(refusal)
}

fn issue_snapshot(issue: &Value) -> [Option<&Value>; 4] {
    [
        issue.get("title"),
        issue.get("body"),
        issue.get("updated_at"),
        issue.get("state"),
    ]
}

async fn confirm_dispatch(ops: &Operations, params: &IssueEditParams) -> Outcome<()> {
    let number = params.number.get();
    let reason = format!(
        "approve adding agent:run to {}#{number}",
        params.repository.as_str()
    );
    let result = ops.owner.verify(reason).await;
    let (decision, outcome) = match result {
        Ok(()) => (DispatchDecision::Approved(number.into()), Ok(())),
        Err(VerificationFailure::Busy(refusal)) => (
            DispatchDecision::Busy(number.into(), refusal.cause()),
            Err(refusal),
        ),
        Err(VerificationFailure::Denied(refusal)) => (
            DispatchDecision::Denied(number.into(), refusal.cause()),
            Err(refusal),
        ),
    };
    ops.audit.record_dispatch(&params.repository, decision);
    outcome
}

fn modifies_issue_content(changes: &IssueChangesFields) -> bool {
    changes.title.is_some() || changes.body.is_some() || changes.add_sub_issues.is_some()
}

fn includes_agent_run(labels: Option<&Labels>) -> bool {
    labels.is_some_and(|labels| {
        labels
            .as_slice()
            .iter()
            .any(|label| label.as_str().trim().eq_ignore_ascii_case("agent:run"))
    })
}

/// Refuses labels that hold a credential, which would become public as label names.
fn refuse_secrets_in_labels(labels: Option<&[Label]>) -> Outcome<()> {
    labels
        .unwrap_or_default()
        .iter()
        .try_for_each(|label| refuse_secret("label", label.as_str()))
}

fn label_names(labels: &[Label]) -> Vec<&str> {
    labels.iter().map(Label::as_str).collect()
}

/// An Issue as the protocol names it.
fn issue_ref(issue: &Value) -> Outcome<IssueRef> {
    from_github(json!({
        "number": number_at(issue, "/number")?,
        "url": text_at(issue, "/html_url")?,
    }))
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    proptest! {
        #[test]
        fn agent_run_is_protected_in_any_position_with_any_case_and_padding(
            label in "[ \\t\\n　]{0,5}(?i:agent:run)[ \\t\\n　]{0,5}",
            position in 0..=3usize,
        ) {
            let mut names = vec!["bug", "work", "agent:runner"];
            names.insert(position, &label);
            let labels: Labels = serde_json::from_value(json!(names)).unwrap();
            prop_assert!(includes_agent_run(Some(&labels)));
        }

        #[test]
        fn a_longer_label_does_not_require_confirmation(suffix in "[a-z0-9:-]{1,30}") {
            let labels: Labels = serde_json::from_value(json!([format!("agent:run{suffix}")])).unwrap();
            prop_assert!(!includes_agent_run(Some(&labels)));
        }
    }
}
