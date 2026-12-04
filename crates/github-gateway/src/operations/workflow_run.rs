//! `run.list`, `run.view`, `run.logs`, and `run.rerun_failed`.

use github_gateway_protocol::{
    BranchName, ErrorCode, ObjectId, Repository, RunLimit, RunListParams, RunListResult,
    RunLogsResult, RunRef, RunRerunFailedResult, RunViewResult,
};
use serde_json::{Value, json};

use super::{Operations, from_github, text_at, without_nulls};
use crate::error::{Outcome, Refusal};
use crate::github_client::{encode_ref, get_pages, repo_path};
use crate::push_ledger::BranchAddress;

/// The number of runs `run.list` returns when the request names none.
const DEFAULT_RUN_LIMIT: u8 = 20;
/// The most failed jobs whose logs one `run.logs` fetches; the rest get a note, so a run of many
/// jobs costs a bounded number of calls to GitHub.
const MAX_LOGGED_JOBS: usize = 100;
/// The most bytes of log text one `run.logs` response holds, over all jobs.
const LOGS_BUDGET_BYTES: usize = 4 * 1024 * 1024;
/// What stands in for the log of a job when the response is full.
const LOG_OMITTED: &str = "(log omitted: the response reached its size or job limit)";
/// The most bytes of one job's log returned; the end of a log is where a failure is.
const LOG_TAIL_BYTES: usize = 256 * 1024;

pub(super) async fn list(ops: &Operations, params: &RunListParams) -> Outcome<RunListResult> {
    let limit = params
        .limit
        .map_or(DEFAULT_RUN_LIMIT, RunLimit::get)
        .to_string();
    let branch = params.branch.as_ref().map(BranchName::as_str);
    let head_sha = params.head_oid.as_ref().map(ObjectId::as_str);
    let mut query = vec![("per_page", limit.as_str())];
    query.extend(branch.map(|branch| ("branch", branch)));
    query.extend(head_sha.map(|sha| ("head_sha", sha)));
    let path = repo_path(&params.repository, "/actions/runs");
    let listed = ops.github.get_with_query(&path, &query).await?;
    let runs = listed.get("workflow_runs").and_then(Value::as_array);
    from_github(json!({ "runs": runs.into_iter().flatten().map(run).collect::<Vec<_>>() }))
}

pub(super) async fn view(ops: &Operations, params: &RunRef) -> Outcome<RunViewResult> {
    let run_json = ops.github.get(&run_path(params)).await?;
    let jobs = jobs_of(ops, params).await?;
    from_github(json!({
        "run": run(&run_json),
        "jobs": jobs.iter().map(job).collect::<Vec<_>>(),
    }))
}

pub(super) async fn logs(ops: &Operations, params: &RunRef) -> Outcome<RunLogsResult> {
    ops.github.get(&run_path(params)).await?;
    let failed: Vec<Value> = jobs_of(ops, params)
        .await?
        .into_iter()
        .filter(is_failed)
        .collect();
    let mut logs = Vec::new();
    let mut budget = LOGS_BUDGET_BYTES;
    for (index, job) in failed.iter().enumerate() {
        let request = LogRequest {
            params,
            job,
            limit: log_limit(index, budget),
        };
        let entry = log_of(ops, &request).await?;
        budget =
            budget.saturating_sub(entry.get("log").and_then(Value::as_str).map_or(0, str::len));
        logs.push(entry);
    }
    from_github(json!({ "logs": logs }))
}

pub(super) async fn rerun_failed(
    ops: &Operations,
    params: &RunRef,
) -> Outcome<RunRerunFailedResult> {
    let run_json = ops.github.get(&run_path(params)).await?;
    require_run_of_app_branch(ops, &params.repository, &run_json).await?;
    let path = format!("{}/rerun-failed-jobs", run_path(params));
    ops.github.post(&path, &json!({})).await?;
    from_github(json!({ "run_id": params.run_id.get() }))
}

/// The most of the log of failed job number `index` to return, when `budget` bytes are left.
fn log_limit(index: usize, budget: usize) -> usize {
    if index < MAX_LOGGED_JOBS {
        budget.min(LOG_TAIL_BYTES)
    } else {
        0
    }
}

/// A failed job whose log is wanted, and the most of it to return.
struct LogRequest<'a> {
    params: &'a RunRef,
    job: &'a Value,
    limit: usize,
}

/// The log of a failed job, cut to its end, or a note that the response has no room for it.
async fn log_of(ops: &Operations, request: &LogRequest<'_>) -> Outcome<Value> {
    let id = request
        .job
        .get("id")
        .and_then(Value::as_u64)
        .unwrap_or_default();
    let path = repo_path(
        &request.params.repository,
        &format!("/actions/jobs/{id}/logs"),
    );
    let log = if request.limit == 0 {
        LOG_OMITTED.to_owned()
    } else {
        ops.github.get_tail(&path, request.limit).await?
    };
    Ok(json!({ "job_id": id, "job_name": request.job.get("name"), "log": log }))
}

/// The jobs of a run, on every page.
async fn jobs_of(ops: &Operations, params: &RunRef) -> Outcome<Vec<Value>> {
    let path = format!("{}/jobs", run_path(params));
    get_pages(&ops.github, &path, Some("jobs")).await
}

/// Refuses unless the run is of a branch of this repository, other than the default branch, that
/// the App pushed last.
async fn require_run_of_app_branch(
    ops: &Operations,
    repository: &Repository,
    run_json: &Value,
) -> Outcome<()> {
    let branch = run_json
        .get("head_branch")
        .and_then(Value::as_str)
        .ok_or_else(|| not_allowed("the run is not of a branch"))?;
    require_own_repository(repository, run_json)?;
    let default = ops.github.get(&repo_path(repository, "")).await?;
    if text_at(&default, "/default_branch")? == branch {
        return Err(not_allowed("the run is of the default branch"));
    }
    let tip = branch_tip(ops, BranchAddress { repository, branch }).await?;
    require_run_of_tip(run_json, &tip)?;
    if ops
        .ownership
        .is_pushed_by_app(BranchAddress { repository, branch }, &tip)
        .await
    {
        Ok(())
    } else {
        Err(Refusal::gateway(
            ErrorCode::NotAppAuthored,
            format!("{branch} was not last pushed by the GitHub App"),
        ))
    }
}

/// Refuses a run of any commit but the branch's current tip. A run keeps its branch name after the
/// branch is deleted, so a run of someone else's commit could otherwise be rerun once the App
/// creates a branch of the same name.
fn require_run_of_tip(run_json: &Value, tip: &ObjectId) -> Outcome<()> {
    if run_json.get("head_sha").and_then(Value::as_str) == Some(tip.as_str()) {
        Ok(())
    } else {
        Err(Refusal::gateway(
            ErrorCode::NotAppAuthored,
            "the run is not of the branch's current commit",
        ))
    }
}

/// Refuses a run whose branch lives in another repository, such as a fork.
fn require_own_repository(repository: &Repository, run_json: &Value) -> Outcome<()> {
    let head_repository = run_json
        .pointer("/head_repository/full_name")
        .and_then(Value::as_str);
    if head_repository.is_some_and(|name| name.eq_ignore_ascii_case(repository.as_str())) {
        Ok(())
    } else {
        Err(not_allowed("the run is of a branch of another repository"))
    }
}

/// Where a branch is on GitHub.
pub(super) async fn branch_tip(ops: &Operations, branch: BranchAddress<'_>) -> Outcome<ObjectId> {
    let path = repo_path(
        branch.repository,
        &format!("/git/ref/heads/{}", encode_ref(branch.branch)),
    );
    let reference = ops.github.get(&path).await?;
    let sha = text_at(&reference, "/object/sha")?.to_owned();
    ObjectId::try_from(sha)
        .map_err(|_| Refusal::internal("GitHub reported a branch tip that is not an object ID"))
}

fn run_path(params: &RunRef) -> String {
    repo_path(
        &params.repository,
        &format!("/actions/runs/{}", params.run_id.get()),
    )
}

fn not_allowed(message: &str) -> Refusal {
    Refusal::gateway(ErrorCode::RefNotAllowed, message)
}

/// Whether a job failed, so its log is worth reading.
fn is_failed(job: &Value) -> bool {
    matches!(
        job.get("conclusion").and_then(Value::as_str),
        Some("failure" | "timed_out")
    )
}

/// A workflow run as the protocol names it.
fn run(run: &Value) -> Value {
    without_nulls(json!({
        "id": run.get("id"),
        "name": run.get("name").cloned().unwrap_or_else(|| json!("")),
        "head_branch": run.get("head_branch"),
        "head_oid": run.get("head_sha"),
        "event": run.get("event"),
        "status": run.get("status"),
        "conclusion": run.get("conclusion"),
        "url": run.get("html_url"),
        "created_at": run.get("created_at"),
    }))
}

/// A job as the protocol names it.
fn job(job: &Value) -> Value {
    without_nulls(json!({
        "id": job.get("id"),
        "name": job.get("name"),
        "status": job.get("status"),
        "conclusion": job.get("conclusion"),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_failed_and_timed_out_jobs_count_as_failed() {
        assert!(is_failed(&json!({"conclusion": "failure"})));
        assert!(is_failed(&json!({"conclusion": "timed_out"})));
        assert!(!is_failed(&json!({"conclusion": "success"})));
        assert!(!is_failed(&json!({"conclusion": null})));
    }
}
