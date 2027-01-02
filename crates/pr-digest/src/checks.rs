//! Counts for one head commit. Gate failures are a separate signal.

use serde::{Deserialize, Serialize};

use crate::diagnosis::{Evidence, Failure, diagnose};
use crate::pull::Target;
use crate::reviews::Reviews;
use crate::text::clean;

const REASON: &str = "auto-merge / reason";

#[derive(Deserialize)]
struct Run {
    name: String,
    status: String,
    conclusion: Option<String>,
    head_sha: Option<String>,
    id: Option<u64>,
    details_url: Option<String>,
    html_url: Option<String>,
    output: Option<Output>,
}

#[derive(Deserialize)]
struct Output {
    title: Option<String>,
    summary: Option<String>,
    text: Option<String>,
}

#[derive(Deserialize)]
struct Status {
    context: String,
    state: String,
    description: Option<String>,
}

#[derive(Default, Serialize)]
pub(crate) struct Checks {
    pub(crate) passed: usize,
    pub(crate) pending: usize,
    pub(crate) failed: usize,
    pub(crate) reason: Option<String>,
    pub(crate) gate_blocked: bool,
    pub(crate) failures: Vec<Failure>,
}

fn count(checks: &mut Checks, name: &str, state: &str) -> bool {
    match state {
        "success" | "neutral" | "skipped" => checks.passed += 1,
        "pending" | "expected" => checks.pending += 1,
        _ if matches!(name, REASON | "review-gate / review-gate" | "review-gate") => {
            checks.gate_blocked = true;
        }
        _ => return true,
    }
    false
}

fn job(url: &str) -> Option<u64> {
    let (_, id) = url.rsplit_once("/job/")?;
    id.split(['?', '#', '/']).next()?.parse().ok()
}

fn failed_run(checks: &mut Checks, run: Run) -> Option<Evidence> {
    let state = if run.status == "completed" {
        run.conclusion.as_deref().unwrap_or("pending")
    } else {
        "pending"
    };
    if !count(checks, &run.name, state) {
        return None;
    }
    let job = run
        .details_url
        .as_deref()
        .and_then(job)
        .or_else(|| run.html_url.as_deref().and_then(job))
        .or(run.id);
    let body = run
        .output
        .map(|o| {
            [o.title, o.summary, o.text]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default();
    Some(Evidence {
        name: run.name,
        body,
        job,
    })
}

fn failed_status(checks: &mut Checks, status: Status) -> Option<Evidence> {
    if status.context == REASON {
        checks.reason = status.description.as_deref().map(|d| clean(d, 140));
    }
    if !count(checks, &status.context, &status.state) {
        return None;
    }
    Some(Evidence {
        name: status.context,
        body: status.description.unwrap_or_default(),
        job: None,
    })
}

pub(crate) async fn read(
    target: &Target<'_>,
    sha: &str,
    reviews: &mut Reviews,
) -> Result<Checks, String> {
    let prefix = format!("repos/{}/commits/{sha}", target.repo);
    let runs: Vec<Run> = target
        .api
        .list(&format!("{prefix}/check-runs"), Some("check_runs"))
        .await?;
    let statuses = target
        .api
        .list(&format!("{prefix}/status"), Some("statuses"))
        .await?;
    let mut result = Checks::default();
    let runs: Vec<_> = runs
        .into_iter()
        .filter(|r| r.head_sha.as_deref().is_none_or(|s| s == sha))
        .collect();
    // A successful reusable review job also covers a summary posted as an issue comment.
    let completed: Vec<_> = runs
        .iter()
        .filter(|run| run.status == "completed" && run.conclusion.as_deref() == Some("success"))
        .map(|run| run.name.as_str())
        .collect();
    reviews.claude |= completed.contains(&"claude-review / Claude review");
    reviews.codex |= completed.contains(&"codex-review / Codex review");
    let mut evidence: Vec<_> = runs
        .into_iter()
        .filter_map(|run| failed_run(&mut result, run))
        .collect();
    evidence.extend(
        statuses
            .into_iter()
            .filter_map(|s| failed_status(&mut result, s)),
    );
    for failure in evidence {
        result.failures.push(diagnose(target, failure).await);
    }
    result.failed = result.failures.len();
    Ok(result)
}
