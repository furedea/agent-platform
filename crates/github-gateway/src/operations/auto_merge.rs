//! Read-only Gateway evaluation for `pr.auto_merge` (Phase 2-2 PR 2).
//!
//! Every decision input comes from GitHub and is evaluated by the pure `automerge::evaluate`
//! core. This module never calls `PUT /pulls/{n}/merge`: an eligible verdict is returned as an
//! explicit fail-closed refusal until PR 3 connects the head-pinned squash merge.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use github_gateway_protocol::{
    AutoMergeBlocked, AutoMergeCategory, AutoMergeLevel, AutoMergeOutcome, AutoMergePending,
    AutoMergeReason, ErrorCause, ErrorCode, ObjectId, PendingState, PrAutoMergeParams, PrFile,
    Repository, UniqueList, UniqueListError,
};
use serde_json::Value;

use super::{Operations, number_at, text_at};
use crate::audit::{AutoMergeAudit, AutoMergeVerdict};
use crate::automerge::policy::{POLICY_PATH, Policy, PolicyLoad};
use crate::automerge::{
    self, CheckRun, CommitStatus, EvaluationInput, PullRequestFacts, RequiredChecks, Verdict,
};
use crate::error::{Outcome, Refusal};
use crate::github_client::repo_path;

/// The largest pull request diff the Gateway evaluates; larger diffs fail closed.
const MAX_DIFF_BYTES: usize = 4 * 1024 * 1024;
/// The largest `.github/auto-merge.json` the Gateway decodes.
const MAX_POLICY_BYTES: usize = 64 * 1024;

#[path = "auto_merge_github.rs"]
mod github;

use github::{
    fetch_checks, fetch_files, fetch_rules, fetch_statuses, fetch_unresolved_threads,
    parse_required_checks, validate_diff_complete,
};

/// The parsed pull request metadata the evaluation and audit need.
struct ParsedPull {
    state: String,
    draft: bool,
    title: String,
    body: String,
    author_login: Option<String>,
    author_type: Option<String>,
    base_ref: String,
    base_sha: String,
    head_oid: ObjectId,
    mergeable: Option<bool>,
    mergeable_state: Option<String>,
    changed_files: u64,
}

struct MergeTarget<'a> {
    ops: &'a Operations,
    params: &'a PrAutoMergeParams,
    pull: &'a ParsedPull,
}

#[derive(Clone, Copy)]
struct AuditDetails<'a> {
    verdict: AutoMergeVerdict,
    level: Option<AutoMergeLevel>,
    state: Option<&'static str>,
    reasons: &'a [String],
}

impl ParsedPull {
    fn facts(&self) -> PullRequestFacts<'_> {
        PullRequestFacts {
            state: &self.state,
            draft: self.draft,
            title: &self.title,
            body: &self.body,
            author_login: self.author_login.as_deref(),
            author_type: self.author_type.as_deref(),
            base_ref: &self.base_ref,
            base_sha: &self.base_sha,
            head_sha: self.head_oid.as_str(),
            mergeable: self.mergeable,
            mergeable_state: self.mergeable_state.as_deref(),
            changed_files: self.changed_files,
        }
    }
}

pub(super) async fn auto_merge(
    ops: &Operations,
    params: &PrAutoMergeParams,
) -> Outcome<AutoMergeOutcome> {
    let Some(config) = ops.auto_merge else {
        return Err(Refusal::gateway(
            ErrorCode::AutoMergeDisabled,
            "pr.auto_merge is disabled in the Gateway configuration",
        ));
    };
    let number = params.number.get();
    let path = repo_path(&params.repository, &format!("/pulls/{number}"));
    let raw_pull = ops.github.get(&path).await?;
    let pull = parse_pull(&raw_pull, number.get())?;
    let policy = load_policy(ops, &params.repository, &pull.base_sha).await?;
    let target = MergeTarget {
        ops,
        params,
        pull: &pull,
    };
    if !matches!(policy, PolicyLoad::Loaded(_)) {
        let empty_files: [PrFile; 0] = [];
        let required = RequiredChecks::default();
        let verdict = automerge::evaluate(&EvaluationInput {
            policy: &policy,
            max_level: config.max_level,
            pull: pull.facts(),
            files: &empty_files,
            diff: "",
            checks: &[],
            statuses: &[],
            required_checks: &required,
            unresolved_threads: 0,
        });
        return finish(&target, verdict);
    }
    let files = fetch_files(ops, &path, &pull).await?;
    let diff = ops
        .github
        .get_diff(&path, ops.max_payload_bytes.min(MAX_DIFF_BYTES))
        .await?;
    if let Some(updated_pull) = detect_pull_movement(&target, &path).await? {
        let updated_target = MergeTarget {
            ops,
            params,
            pull: &updated_pull,
        };
        return Ok(finish_pending(
            &updated_target,
            PendingState::BranchUpdated,
            60,
        ));
    }
    validate_diff_complete(&diff, &files)?;
    let owned_checks = fetch_checks(ops, &params.repository, &pull).await?;
    let owned_statuses = fetch_statuses(ops, &params.repository, &pull).await?;
    let rules = fetch_rules(ops, &params.repository, &pull.base_ref).await?;
    let required_checks = parse_required_checks(&rules)?;
    let unresolved_threads =
        fetch_unresolved_threads(ops, &params.repository, number.get()).await?;
    let checks: Vec<CheckRun<'_>> = owned_checks
        .iter()
        .map(|check| CheckRun {
            name: &check.name,
            status: &check.status,
            conclusion: check.conclusion.as_deref(),
        })
        .collect();
    let statuses: Vec<CommitStatus<'_>> = owned_statuses
        .iter()
        .map(|status| CommitStatus {
            context: &status.context,
            state: &status.state,
        })
        .collect();
    let verdict = automerge::evaluate(&EvaluationInput {
        policy: &policy,
        max_level: config.max_level,
        pull: pull.facts(),
        files: &files,
        diff: &diff,
        checks: &checks,
        statuses: &statuses,
        required_checks: &required_checks,
        unresolved_threads,
    });
    finish(&target, verdict)
}

fn finish(target: &MergeTarget<'_>, verdict: Verdict) -> Outcome<AutoMergeOutcome> {
    match verdict {
        Verdict::Blocked { reasons } => finish_blocked(target, reasons),
        Verdict::Pending {
            state,
            retry_after_seconds,
        } => Ok(finish_pending(target, state, retry_after_seconds)),
        Verdict::Eligible { level } => finish_eligible(target, level),
    }
}

async fn detect_pull_movement(target: &MergeTarget<'_>, path: &str) -> Outcome<Option<ParsedPull>> {
    let number = target.params.number.get().get();
    let refreshed = parse_pull(&target.ops.github.get(path).await?, number)?;
    let moved = refreshed.head_oid != target.pull.head_oid
        || refreshed.base_sha != target.pull.base_sha
        || refreshed.base_ref != target.pull.base_ref;
    if moved { Ok(Some(refreshed)) } else { Ok(None) }
}

fn finish_blocked(
    target: &MergeTarget<'_>,
    reasons: Vec<AutoMergeReason>,
) -> Outcome<AutoMergeOutcome> {
    let audit_reasons: Vec<String> = reasons.iter().map(audit_reason).collect();
    record_audit(
        target,
        AuditDetails {
            verdict: AutoMergeVerdict::Blocked,
            level: None,
            state: None,
            reasons: &audit_reasons,
        },
    );
    let unique = UniqueList::try_from(reasons).map_err(invalid_reasons)?;
    Ok(AutoMergeOutcome::Blocked(AutoMergeBlocked {
        number: target.params.number,
        head_sha: target.pull.head_oid.clone(),
        reasons: unique,
    }))
}

fn finish_pending(
    target: &MergeTarget<'_>,
    state: PendingState,
    retry_after_seconds: u64,
) -> AutoMergeOutcome {
    let state_name = pending_state_name(state);
    let audit_reasons = vec![format!("pending: {state_name}")];
    record_audit(
        target,
        AuditDetails {
            verdict: AutoMergeVerdict::Pending,
            level: None,
            state: Some(state_name),
            reasons: &audit_reasons,
        },
    );
    AutoMergeOutcome::Pending(AutoMergePending {
        number: target.params.number,
        head_sha: target.pull.head_oid.clone(),
        state,
        retry_after_seconds,
    })
}

fn finish_eligible(target: &MergeTarget<'_>, level: AutoMergeLevel) -> Outcome<AutoMergeOutcome> {
    let audit_reasons = vec![format!("eligible at {}", level_label(level))];
    record_audit(
        target,
        AuditDetails {
            verdict: AutoMergeVerdict::Eligible,
            level: Some(level),
            state: None,
            reasons: &audit_reasons,
        },
    );
    let number = target.params.number.get();
    Err(Refusal::gateway(
        ErrorCode::Internal,
        format!(
            "pull request #{} is eligible at {}, but merging is disabled in this read-only evaluation build; no merge was performed",
            number,
            level_label(level)
        ),
    ))
}

fn audit_reason(reason: &AutoMergeReason) -> String {
    format!(
        "{}: {}",
        category_wire(reason.category),
        reason.detail.as_str()
    )
}

fn invalid_reasons(_: UniqueListError) -> Refusal {
    Refusal::internal("auto-merge evaluation produced an invalid reason list")
}

fn record_audit(target: &MergeTarget<'_>, details: AuditDetails<'_>) {
    target.ops.audit_auto_merge(&AutoMergeAudit {
        repository: target.params.repository.as_str(),
        number: target.params.number.get().get(),
        head_sha: target.pull.head_oid.as_str(),
        verdict: details.verdict,
        level: details.level,
        state: details.state,
        reasons: details.reasons,
    });
}

fn category_wire(category: AutoMergeCategory) -> &'static str {
    match category {
        AutoMergeCategory::Permission => "permission",
        AutoMergeCategory::Behavior => "behavior",
        AutoMergeCategory::Dependency => "dependency",
        AutoMergeCategory::TestIntegrity => "test_integrity",
        AutoMergeCategory::Eligibility => "eligibility",
    }
}

fn pending_state_name(state: PendingState) -> &'static str {
    match state {
        PendingState::BranchUpdated => "branch_updated",
        PendingState::ChecksRunning => "checks_running",
        PendingState::MergeabilityUnknown => "mergeability_unknown",
        PendingState::ReviewThreadsUnresolved => "review_threads_unresolved",
        PendingState::Busy => "busy",
    }
}

fn level_label(level: AutoMergeLevel) -> &'static str {
    match level {
        AutoMergeLevel::L0 => "L0",
        AutoMergeLevel::L1 => "L1",
    }
}

fn parse_pull(value: &Value, expected_number: u64) -> Outcome<ParsedPull> {
    let number = number_at(value, "/number")?;
    if number != expected_number {
        return Err(Refusal::internal(format!(
            "GitHub answered pull request #{expected_number} with number {number}"
        )));
    }
    let state = nonempty_string_at(value, "/state")?;
    let draft = value
        .get("draft")
        .and_then(Value::as_bool)
        .ok_or_else(|| Refusal::internal("GitHub's pull request has no boolean draft"))?;
    let title = nonempty_string_at(value, "/title")?;
    let body = optional_string_at(value, "/body")?.unwrap_or_default();
    let (author_login, author_type) = parse_author(value)?;
    let base_ref = nonempty_string_at(value, "/base/ref")?;
    let base_sha = nonempty_string_at(value, "/base/sha")?;
    let head_sha = nonempty_string_at(value, "/head/sha")?;
    let base_oid = parse_object_id(&base_sha, "base")?;
    let head_oid = parse_object_id(&head_sha, "head")?;
    let mergeable = parse_mergeable(value)?;
    let mergeable_state = optional_string_at(value, "/mergeable_state")?;
    let changed_files = number_at(value, "/changed_files")?;
    let _additions = number_at(value, "/additions")?;
    let _deletions = number_at(value, "/deletions")?;
    Ok(ParsedPull {
        state,
        draft,
        title,
        body,
        author_login,
        author_type,
        base_ref,
        base_sha: base_oid.as_str().to_owned(),
        head_oid,
        mergeable,
        mergeable_state,
        changed_files,
    })
}

fn parse_author(value: &Value) -> Outcome<(Option<String>, Option<String>)> {
    match value.get("user") {
        None | Some(Value::Null) => Ok((None, None)),
        Some(Value::Object(_)) => Ok((
            optional_string_at(value, "/user/login")?,
            optional_string_at(value, "/user/type")?,
        )),
        Some(_) => Err(Refusal::internal(
            "GitHub's pull request author is not an object",
        )),
    }
}

fn parse_mergeable(value: &Value) -> Outcome<Option<bool>> {
    match value.get("mergeable") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(mergeable)) => Ok(Some(*mergeable)),
        Some(_) => Err(Refusal::internal(
            "GitHub's pull request mergeable is not a boolean",
        )),
    }
}

fn parse_object_id(text: &str, which: &str) -> Outcome<ObjectId> {
    ObjectId::try_from(text.to_owned()).map_err(|_| {
        Refusal::internal(format!(
            "GitHub's pull request {which} commit is not a full object ID"
        ))
    })
}

fn nonempty_string_at(value: &Value, pointer: &str) -> Outcome<String> {
    let text = text_at(value, pointer)?;
    if text.is_empty() {
        Err(Refusal::internal(format!(
            "GitHub's answer has empty text at {pointer}"
        )))
    } else {
        Ok(text.to_owned())
    }
}

fn optional_string_at(value: &Value, pointer: &str) -> Outcome<Option<String>> {
    match value.pointer(pointer) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(Refusal::internal(format!(
            "GitHub's answer at {pointer} is not a string"
        ))),
    }
}

async fn load_policy(
    ops: &Operations,
    repository: &Repository,
    base_sha: &str,
) -> Outcome<PolicyLoad> {
    let path = repo_path(repository, &format!("/contents/{POLICY_PATH}"));
    let answer = match ops.github.get_with_query(&path, &[("ref", base_sha)]).await {
        Ok(answer) => answer,
        Err(refusal) if is_not_found(&refusal) => return Ok(PolicyLoad::Missing),
        Err(refusal) => return Err(refusal),
    };
    Ok(policy_from_contents(&answer))
}

fn is_not_found(refusal: &Refusal) -> bool {
    matches!(refusal.cause(), ErrorCause::Gateway(ErrorCode::NotFound))
}

fn policy_from_contents(value: &Value) -> PolicyLoad {
    let bytes = match decode_policy_contents(value) {
        Ok(bytes) => bytes,
        Err(detail) => return PolicyLoad::Invalid(detail),
    };
    match Policy::parse_json(&bytes) {
        Ok(policy) => PolicyLoad::Loaded(policy),
        Err(error) => PolicyLoad::Invalid(error.to_string()),
    }
}

fn decode_policy_contents(value: &Value) -> Result<Vec<u8>, String> {
    if let Some(kind) = value.get("type").and_then(Value::as_str)
        && kind != "file"
    {
        return Err(format!("contents response is a {kind}, not a file"));
    }
    if let Some(size) = value.get("size").and_then(Value::as_u64)
        && size > MAX_POLICY_BYTES as u64
    {
        return Err(format!("policy file exceeds {MAX_POLICY_BYTES} bytes"));
    }
    let encoding = value
        .get("encoding")
        .and_then(Value::as_str)
        .ok_or_else(|| "contents response has no encoding".to_owned())?;
    if encoding != "base64" {
        return Err(format!(
            "contents response encoding is {encoding}, not base64"
        ));
    }
    let content = value
        .get("content")
        .and_then(Value::as_str)
        .ok_or_else(|| "contents response has no content".to_owned())?;
    let compact: String = content
        .chars()
        .filter(|ch| !ch.is_ascii_whitespace())
        .collect();
    if compact.is_empty() {
        return Err("policy content is empty".to_owned());
    }
    if compact.len() > MAX_POLICY_BYTES * 2 {
        return Err(format!("policy file exceeds {MAX_POLICY_BYTES} bytes"));
    }
    let bytes = STANDARD
        .decode(compact.as_bytes())
        .map_err(|_| "policy content is not base64".to_owned())?;
    if bytes.len() > MAX_POLICY_BYTES {
        return Err(format!("policy file exceeds {MAX_POLICY_BYTES} bytes"));
    }
    Ok(bytes)
}
