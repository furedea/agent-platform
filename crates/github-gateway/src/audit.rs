//! The audit log: one JSON line per request, written after the request has been decided.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;

use github_gateway_protocol::ErrorCause;
use serde::Serialize;
use sha2::{Digest, Sha256};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::caller::Caller;
use crate::request_summary::{RequestSummary, Target};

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

/// One line of the audit log.
#[derive(Debug, Serialize)]
struct AuditRecord<'a> {
    timestamp: String,
    caller_uid: Option<u32>,
    caller_pid: Option<u32>,
    op: Option<&'static str>,
    repository: Option<&'a str>,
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
}

impl<'a> AuditRecord<'a> {
    fn of(event: &AuditEvent<'a>) -> Self {
        let summary = event.summary;
        Self {
            timestamp: now_rfc3339(),
            caller_uid: event.caller.uid,
            caller_pid: event.caller.pid,
            op: summary.map(RequestSummary::op),
            repository: summary.map(|summary| summary.repository().as_str()),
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
fn append(file: &Mutex<File>, record: &AuditRecord<'_>) -> std::io::Result<()> {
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
