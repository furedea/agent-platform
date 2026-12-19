//! The audit log: one JSON line per request, written after the request has been decided.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;

use github_gateway_protocol::{AutoMergeKind, ErrorCause, Repository};
use serde::Serialize;
use sha2::{Digest, Sha256};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::approval::StoredApproval;
use crate::caller::Caller;
use crate::request_summary::{RequestSummary, Target, recorded};

/// An append-only JSON Lines file. A record holds metadata only: never a token, a bundle, or the
/// text of a request.
#[derive(Debug)]
pub(crate) struct AuditLog {
    file: Mutex<File>,
}

/// What happened to a request, as the audit log records it.
#[derive(Debug, Clone, Copy)]
pub(crate) enum AuditOutcome {
    /// The request was carried out.
    Done,
    /// The request was refused.
    Refused(ErrorCause),
}

/// A request that has been decided, as the audit log sees it.
#[derive(Debug)]
pub(crate) struct AuditEvent<'a> {
    /// Who sent it.
    pub(crate) caller: Caller,
    /// The bytes that were received.
    pub(crate) raw_request: &'a [u8],
    /// What it was about; absent when it did not parse.
    pub(crate) summary: Option<&'a RequestSummary>,
    /// What became of it.
    pub(crate) outcome: AuditOutcome,
}

/// A request on the admin socket, as the audit log sees it.
#[derive(Debug)]
pub(crate) struct AdminAuditEvent<'a> {
    pub(crate) caller: Caller,
    pub(crate) raw_request: &'a [u8],
    /// The operation and the approval it names; absent when the request did not parse.
    pub(crate) subject: Option<(&'static str, String)>,
    pub(crate) outcome: AuditOutcome,
}

/// A step an approval took (furedea/agent-platform#13, plan point 5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ApprovalEvent {
    /// A push was held for the owner.
    Requested,
    /// The owner approved it, and it was consumed.
    Approved,
    /// The owner refused it.
    Denied,
    /// Nobody decided before it expired.
    Expired,
    /// A newer push to the branch replaced it.
    Superseded,
    /// Its push was attempted; the outcome says how it ended.
    Executed,
}

/// A step an approval took, as the audit log records it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ApprovalStep<'a> {
    pub(crate) event: ApprovalEvent,
    pub(crate) approval: &'a StoredApproval,
    /// Who asked for it: the owner's admin client, or nobody the Gateway can name.
    pub(crate) caller: Caller,
    pub(crate) outcome: AuditOutcome,
}

/// One line of the audit log about an approval. It names the approval and the record digest,
/// never a token or the bundle.
#[derive(Debug, Serialize)]
struct ApprovalAuditRecord {
    timestamp: String,
    caller_uid: Option<u32>,
    caller_pid: Option<u32>,
    op: &'static str,
    repository: String,
    target: Target,
    approval_id: String,
    new_oid: String,
    record_digest: String,
    outcome: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    github_status: Option<u16>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum DispatchDecision {
    RefusedOnCreate(ErrorCause),
    Approved(u64),
    Denied(u64, ErrorCause),
}

/// A decision about dispatching work from an Issue. No user-provided text is logged.
#[derive(Debug, Serialize)]
struct DispatchRecord {
    timestamp: String,
    op: &'static str,
    repository: String,
    target: Option<Target>,
    outcome: String,
}

/// The verdict an auto-merge evaluation reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AutoMergeVerdict {
    /// Hard blocks require human review or fixes.
    Blocked,
    /// The pull request must wait before it can be evaluated again.
    Pending,
    /// The pull request was squash-merged at the inspected head commit.
    Merged,
}

impl AutoMergeVerdict {
    /// The name the audit log records it under.
    fn as_str(self) -> &'static str {
        match self {
            Self::Blocked => "blocked",
            Self::Pending => "pending",
            Self::Merged => "merged",
        }
    }
}

/// One auto-merge evaluation, as the audit log records it.
#[derive(Debug)]
pub(crate) struct AutoMergeAudit<'a> {
    /// The repository evaluated.
    pub(crate) repository: &'a str,
    /// The pull request number.
    pub(crate) number: u64,
    /// The head commit that was inspected.
    pub(crate) head_sha: &'a str,
    /// What the read-only evaluation decided.
    pub(crate) verdict: AutoMergeVerdict,
    /// The kind under which the pull request was eligible and merged.
    pub(crate) kind: Option<AutoMergeKind>,
    /// The pending state's wire name, when the verdict is pending.
    pub(crate) state: Option<&'static str>,
    /// One line per blocking or pending reason.
    pub(crate) reasons: &'a [String],
}

/// One line of the audit log about an auto-merge evaluation.
#[derive(Debug, Serialize)]
struct AutoMergeAuditRecord<'a> {
    timestamp: String,
    op: &'static str,
    repository: &'a str,
    number: u64,
    head_sha: &'a str,
    verdict: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    kind: Option<AutoMergeKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    state: Option<&'static str>,
    reasons: &'a [String],
}

/// One line of the audit log.
#[derive(Debug, Serialize)]
struct AuditRecord {
    timestamp: String,
    caller_uid: Option<u32>,
    caller_pid: Option<u32>,
    op: Option<&'static str>,
    repository: Option<String>,
    target: Option<Target>,
    payload_digest: String,
    outcome: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    github_status: Option<u16>,
}

impl AuditLog {
    /// Opens `path` for appending, creating it and its directory when missing.
    pub(crate) fn open(path: &Path) -> std::io::Result<Self> {
        create_parent(path)?;
        let file = OpenOptions::new().create(true).append(true).open(path)?;
        Ok(Self {
            file: Mutex::new(file),
        })
    }

    /// Appends the record of a request. A failure to write is reported on stderr: the request has
    /// already been decided, and the agent must not see a failure for an effect that happened.
    pub(crate) fn record(&self, event: &AuditEvent<'_>) {
        report_failure(append(&self.file, &AuditRecord::of(event)));
    }

    /// Appends the record of a request on the admin socket.
    pub(crate) fn record_admin(&self, event: &AdminAuditEvent<'_>) {
        let op = event.subject.as_ref().map(|(op, _)| *op);
        let target = event
            .subject
            .as_ref()
            .map(|(_, approval_id)| Target::ApprovalId(approval_id.clone()));
        let record = AuditRecord {
            timestamp: now_rfc3339(),
            caller_uid: event.caller.uid,
            caller_pid: event.caller.pid,
            op,
            repository: None,
            target,
            payload_digest: sha256_hex(event.raw_request),
            outcome: outcome_name(event.outcome),
            github_status: github_status(event.outcome),
        };
        report_failure(append(&self.file, &record));
    }

    /// Appends the record of a step an approval took.
    pub(crate) fn record_approval(&self, step: &ApprovalStep<'_>) {
        report_failure(append(&self.file, &ApprovalAuditRecord::of(step)));
    }

    pub(crate) fn record_dispatch(&self, repository: &Repository, decision: DispatchDecision) {
        let (op, target, outcome) = match decision {
            DispatchDecision::RefusedOnCreate(cause) => (
                "issue.agent_run.refused",
                None,
                AuditOutcome::Refused(cause),
            ),
            DispatchDecision::Approved(number) => (
                "issue.agent_run.approved",
                Some(Target::Number(number)),
                AuditOutcome::Done,
            ),
            DispatchDecision::Denied(number, cause) => (
                "issue.agent_run.denied",
                Some(Target::Number(number)),
                AuditOutcome::Refused(cause),
            ),
        };
        let record = DispatchRecord {
            timestamp: now_rfc3339(),
            op,
            repository: recorded(repository.as_str()),
            target,
            outcome: outcome_name(outcome),
        };
        report_failure(append(&self.file, &record));
    }

    /// Appends the record of one read-only auto-merge evaluation.
    pub(crate) fn record_auto_merge(&self, evaluation: &AutoMergeAudit<'_>) {
        let record = AutoMergeAuditRecord {
            timestamp: now_rfc3339(),
            op: "pr.auto_merge.evaluation",
            repository: evaluation.repository,
            number: evaluation.number,
            head_sha: evaluation.head_sha,
            verdict: evaluation.verdict.as_str(),
            kind: evaluation.kind,
            state: evaluation.state,
            reasons: evaluation.reasons,
        };
        report_failure(append(&self.file, &record));
    }
}

impl<'a> ApprovalStep<'a> {
    /// `event` happened to `approval` without a caller the Gateway can name, and succeeded.
    pub(crate) fn new(event: ApprovalEvent, approval: &'a StoredApproval) -> Self {
        Self {
            event,
            approval,
            caller: Caller::unknown(),
            outcome: AuditOutcome::Done,
        }
    }

    /// The same step, asked for by `caller`.
    pub(crate) fn by(self, caller: Caller) -> Self {
        Self { caller, ..self }
    }

    /// The same step, ended as `outcome` says.
    pub(crate) fn ended(self, outcome: AuditOutcome) -> Self {
        Self { outcome, ..self }
    }
}

impl ApprovalAuditRecord {
    fn of(step: &ApprovalStep<'_>) -> Self {
        let approval = step.approval;
        let record = &approval.record;
        Self {
            timestamp: now_rfc3339(),
            caller_uid: step.caller.uid,
            caller_pid: step.caller.pid,
            op: step.event.op(),
            repository: recorded(record.repository.as_str()),
            target: Target::Ref(recorded(record.branch.as_str())),
            approval_id: record.approval_id.as_str().to_owned(),
            new_oid: record.new_oid.as_str().to_owned(),
            record_digest: approval.digest.as_str().to_owned(),
            outcome: outcome_name(step.outcome),
            github_status: github_status(step.outcome),
        }
    }
}

impl ApprovalEvent {
    /// The name the audit log records it under.
    fn op(self) -> &'static str {
        match self {
            Self::Requested => "push.approval_requested",
            Self::Approved => "approval.approved",
            Self::Denied => "approval.denied",
            Self::Expired => "approval.expired",
            Self::Superseded => "approval.superseded",
            Self::Executed => "approval.executed",
        }
    }
}

impl AuditRecord {
    fn of(event: &AuditEvent<'_>) -> Self {
        let summary = event.summary;
        Self {
            timestamp: now_rfc3339(),
            caller_uid: event.caller.uid,
            caller_pid: event.caller.pid,
            op: summary.map(RequestSummary::op),
            repository: summary.map(RequestSummary::recorded_repository),
            target: summary.and_then(|summary| summary.target().cloned()),
            payload_digest: sha256_hex(event.raw_request),
            outcome: outcome_name(event.outcome),
            github_status: github_status(event.outcome),
        }
    }
}

fn create_parent(path: &Path) -> std::io::Result<()> {
    path.parent().map_or(Ok(()), std::fs::create_dir_all)
}

/// Writes one line and flushes it.
fn append<T: Serialize>(file: &Mutex<File>, record: &T) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(record).map_err(std::io::Error::other)?;
    line.push(b'\n');
    let mut file = file
        .lock()
        .map_err(|_| std::io::Error::other("the audit log lock is poisoned"))?;
    file.write_all(&line)?;
    file.flush()
}

fn report_failure(result: std::io::Result<()>) {
    if let Err(error) = result {
        eprintln!("github-gateway: cannot write the audit log: {error}");
    }
}

/// The current time as RFC 3339 in UTC.
fn now_rfc3339() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_default()
}

/// The SHA-256 digest of `bytes` in lowercase hexadecimal.
fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// `ok`, or the wire name of the refusal's code.
fn outcome_name(outcome: AuditOutcome) -> String {
    match outcome {
        AuditOutcome::Done => "ok".to_owned(),
        AuditOutcome::Refused(ErrorCause::GithubRejected(_)) => "github_rejected".to_owned(),
        AuditOutcome::Refused(ErrorCause::Gateway(code)) => serde_json::to_value(code)
            .ok()
            .and_then(|value| value.as_str().map(str::to_owned))
            .unwrap_or_else(|| "unknown".to_owned()),
    }
}

/// The status GitHub refused with, if it refused.
fn github_status(outcome: AuditOutcome) -> Option<u16> {
    match outcome {
        AuditOutcome::Refused(ErrorCause::GithubRejected(status)) => Some(status.get()),
        AuditOutcome::Refused(ErrorCause::Gateway(_)) | AuditOutcome::Done => None,
    }
}

#[cfg(test)]
mod tests {
    use github_gateway_protocol::{ErrorCode, HttpStatus};

    use super::*;

    #[test]
    fn the_digest_is_the_lowercase_hex_sha256() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn a_refusal_is_named_by_its_wire_code_and_github_status() {
        let refused = AuditOutcome::Refused(ErrorCause::Gateway(ErrorCode::LeaseMismatch));
        let rejected = AuditOutcome::Refused(ErrorCause::GithubRejected(
            HttpStatus::try_from(422).unwrap(),
        ));

        assert_eq!(outcome_name(AuditOutcome::Done), "ok");
        assert_eq!(outcome_name(refused), "lease_mismatch");
        assert_eq!(outcome_name(rejected), "github_rejected");
        assert_eq!(github_status(rejected), Some(422));
        assert_eq!(github_status(refused), None);
    }

    #[test]
    fn the_timestamp_is_rfc_3339_in_utc() {
        let timestamp = now_rfc3339();

        assert!(timestamp.ends_with('Z'), "{timestamp}");
        assert!(OffsetDateTime::parse(&timestamp, &Rfc3339).is_ok());
    }
}
