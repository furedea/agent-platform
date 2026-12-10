//! `github-gateway admin`: the owner's client for the admin socket.
//!
//! `approve` shows the record and the diff of its workflow changes first, then sends the digest
//! of exactly that record, so the Gateway refuses it if the record changed meanwhile. The Gateway,
//! not this client, asks the owner to confirm on the device.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;

use github_gateway::visible_text;
use github_gateway_protocol::{
    AdminRequest, AdminResponse, ApprovalDecision, ApprovalDetail, ApprovalEntry, ApprovalId,
    ApprovalRecord, ApprovalSelector, ErrorResponse, GitPushResult, NoParams, ObjectId, PushLease,
    WorkflowChange,
};
use serde_json::Value;

/// What the owner asks for.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum AdminAction {
    List,
    Show(ApprovalId),
    Approve(ApprovalId),
    Deny(ApprovalId),
}

impl AdminAction {
    /// The action named by `words`, such as `["approve", "<id>"]`.
    pub(crate) fn parse(words: &[String]) -> Option<Self> {
        let id = |text: &String| ApprovalId::try_from(text.clone()).ok();
        match words {
            [verb] if verb == "list" => Some(Self::List),
            [verb, text] if verb == "show" => id(text).map(Self::Show),
            [verb, text] if verb == "approve" => id(text).map(Self::Approve),
            [verb, text] if verb == "deny" => id(text).map(Self::Deny),
            _ => None,
        }
    }
}

/// Carries out `action` on the admin socket at `socket`, printing what the owner needs to see.
pub(crate) fn run(socket: &Path, action: AdminAction) -> Result<(), String> {
    match action {
        AdminAction::List => list(socket),
        AdminAction::Show(id) => show(socket, &id).map(|detail| print!("{}", detail_text(&detail))),
        AdminAction::Approve(id) => approve(socket, id),
        AdminAction::Deny(id) => deny(socket, id),
    }
}

fn list(socket: &Path) -> Result<(), String> {
    let response = exchange(socket, &AdminRequest::ApprovalList(NoParams {}))?;
    let AdminResponse::ApprovalList(list) = response else {
        return Err(unexpected(&response));
    };
    print!("{}", list_text(&list.approvals));
    Ok(())
}

/// Shows the approval, then approves the record shown.
fn approve(socket: &Path, id: ApprovalId) -> Result<(), String> {
    let detail = show(socket, &id)?;
    print!("{}", detail_text(&detail));
    println!("confirm on this Mac to push it");
    let request = AdminRequest::ApprovalApprove(ApprovalDecision {
        approval_id: id,
        record_digest: detail.record_digest,
    });
    let response = exchange(socket, &request)?;
    let AdminResponse::ApprovalApprove(executed) = response else {
        return Err(unexpected(&response));
    };
    print!("{}", pushed_text(&executed.push));
    Ok(())
}

fn deny(socket: &Path, id: ApprovalId) -> Result<(), String> {
    let request = AdminRequest::ApprovalDeny(ApprovalSelector { approval_id: id });
    let response = exchange(socket, &request)?;
    let AdminResponse::ApprovalDeny(denied) = response else {
        return Err(unexpected(&response));
    };
    println!("denied {}", denied.approval_id.as_str());
    Ok(())
}

fn show(socket: &Path, id: &ApprovalId) -> Result<ApprovalDetail, String> {
    let request = AdminRequest::ApprovalShow(ApprovalSelector {
        approval_id: id.clone(),
    });
    let response = exchange(socket, &request)?;
    let AdminResponse::ApprovalShow(detail) = response else {
        return Err(unexpected(&response));
    };
    Ok(*detail)
}

/// Sends one request line and reads the answer: a result, or the Gateway's refusal as the error.
fn exchange(socket: &Path, request: &AdminRequest) -> Result<AdminResponse, String> {
    let mut stream = UnixStream::connect(socket).map_err(|error| {
        format!(
            "cannot reach the admin socket {}: {error}",
            socket.display()
        )
    })?;
    let mut line = serde_json::to_vec(request).map_err(|error| error.to_string())?;
    line.push(b'\n');
    stream
        .write_all(&line)
        .map_err(|error| format!("cannot send the request: {error}"))?;
    let mut answer = String::new();
    BufReader::new(stream)
        .read_line(&mut answer)
        .map_err(|error| format!("cannot read the answer: {error}"))?;
    parse_answer(&answer)
}

/// The result in an answer line, or the refusal it carries as the error.
fn parse_answer(answer: &str) -> Result<AdminResponse, String> {
    let value: Value = serde_json::from_str(answer)
        .map_err(|error| format!("the Gateway's answer is not readable: {error}"))?;
    if value.get("code").is_some() {
        let refusal: ErrorResponse = serde_json::from_value(value)
            .map_err(|error| format!("the Gateway's refusal is not readable: {error}"))?;
        return Err(format!("the Gateway refused: {}", refusal.message.as_str()));
    }
    serde_json::from_value(value)
        .map_err(|error| format!("the Gateway's answer is not readable: {error}"))
}

fn unexpected(response: &AdminResponse) -> String {
    format!("the Gateway answered with the result of another operation: {response:?}")
}

/// One line per approval.
fn list_text(approvals: &[ApprovalEntry]) -> String {
    if approvals.is_empty() {
        return "no approvals\n".to_owned();
    }
    approvals.iter().map(entry_line).collect()
}

fn entry_line(entry: &ApprovalEntry) -> String {
    let record = &entry.record;
    format!(
        "{} {:?} {} {} {} expires {}\n",
        record.approval_id.as_str(),
        entry.state,
        record.repository.as_str(),
        record.branch.as_str(),
        record.new_oid.as_str(),
        record.expires_at,
    )
}

/// The record, where it stands, and the diff the owner approves.
fn detail_text(detail: &ApprovalDetail) -> String {
    let record = &detail.record;
    let mut text = format!(
        "approval {} ({:?})\n{}  record digest {}\n  workflow changes:\n",
        record.approval_id.as_str(),
        detail.state,
        record_text(record),
        detail.record_digest.as_str(),
    );
    text.extend(record.workflow_changes.iter().map(change_text));
    text.push('\n');
    text.push_str(&visible_text(detail.workflow_diff.as_bytes()));
    text
}

fn record_text(record: &ApprovalRecord) -> String {
    format!(
        "  repository    {}\n  branch        {}\n  lease         {}\n  new commit    {} ({} new commits)\n  expires       {}\n",
        record.repository.as_str(),
        record.branch.as_str(),
        lease_text(&record.lease),
        record.new_oid.as_str(),
        record.commits.len(),
        record.expires_at,
    )
}

fn lease_text(lease: &PushLease) -> String {
    match lease {
        PushLease::Absent {} => "the branch is new".to_owned(),
        PushLease::At { oid } => format!("the branch is at {}", oid.as_str()),
    }
}

fn change_text(change: &WorkflowChange) -> String {
    format!(
        "    {:<14} {} in {}\n",
        format!("{:?}", change.change),
        visible_text(change.path.as_bytes()),
        change.commit.as_str(),
    )
}

fn pushed_text(push: &GitPushResult) -> String {
    let old = push
        .old_oid
        .as_ref()
        .map_or("(new branch)", ObjectId::as_str);
    format!(
        "pushed {}: {old} -> {}\n",
        push.branch.as_str(),
        push.new_oid.as_str()
    )
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const ID: &str = "0123456789abcdef0123456789abcdef";

    fn words(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn each_action_names_one_approval_by_its_full_id_except_the_list() {
        let id = ApprovalId::try_from(ID.to_owned()).unwrap();

        assert_eq!(AdminAction::parse(&words("list")), Some(AdminAction::List));
        assert_eq!(
            AdminAction::parse(&words(&format!("approve {ID}"))),
            Some(AdminAction::Approve(id.clone()))
        );
        assert_eq!(
            AdminAction::parse(&words(&format!("deny {ID}"))),
            Some(AdminAction::Deny(id.clone()))
        );
        assert_eq!(
            AdminAction::parse(&words(&format!("show {ID}"))),
            Some(AdminAction::Show(id))
        );
        assert_eq!(AdminAction::parse(&words("approve 0123")), None);
        assert_eq!(AdminAction::parse(&words(&format!("list {ID}"))), None);
        assert_eq!(AdminAction::parse(&words("merge")), None);
    }

    #[test]
    fn a_refusal_is_an_error_with_the_gateway_s_message() {
        let answer = json!({"code": "approval_not_pending", "message": "the approval is pushed"});

        assert_eq!(
            parse_answer(&answer.to_string()).unwrap_err(),
            "the Gateway refused: the approval is pushed"
        );
    }

    #[test]
    fn a_diff_or_path_cannot_move_the_cursor_on_the_owner_s_terminal() {
        let change = WorkflowChange {
            commit: ObjectId::try_from("b".repeat(40)).unwrap(),
            path: ".github/workflows/x\u{1b}[2K.yml".to_owned(),
            change: github_gateway_protocol::WorkflowChangeKind::Added,
        };

        let text = change_text(&change);

        assert!(!text.contains('\u{1b}'), "{text:?}");
        assert!(text.contains("\\u{001b}"), "{text:?}");
    }

    #[test]
    fn the_detail_shows_the_branch_the_changes_and_the_diff_the_owner_approves() {
        let detail: ApprovalDetail = serde_json::from_value(json!({
            "record": {
                "schema": "github-gateway/approval-record/v1",
                "approval_id": ID,
                "repository": "furedea/platform",
                "branch": "ci/pin-actions",
                "lease": {"expect": "absent"},
                "new_oid": "b".repeat(40),
                "commits": ["b".repeat(40)],
                "bundle_sha256": "1".repeat(64),
                "workflow_changes": [
                    {"commit": "b".repeat(40), "path": ".github/workflows/ci.yml", "change": "added"}
                ],
                "workflow_diff_sha256": "2".repeat(64),
                "created_at": "2026-12-10T09:00:00Z",
                "expires_at": "2026-12-10T09:15:00Z",
            },
            "record_digest": "3".repeat(64),
            "state": "pending",
            "workflow_diff": "+on: push\n",
        }))
        .unwrap();

        let text = detail_text(&detail);

        let digest = "3".repeat(64);
        let missing: Vec<&str> = [
            "furedea/platform",
            "ci/pin-actions",
            "the branch is new",
            ".github/workflows/ci.yml",
            "+on: push",
            digest.as_str(),
        ]
        .into_iter()
        .filter(|expected| !text.contains(expected))
        .collect();
        assert!(missing.is_empty(), "{missing:?} missing from {text}");
    }
}
