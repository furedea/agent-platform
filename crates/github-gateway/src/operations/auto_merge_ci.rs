//! Direct CI entry point. The read-only gate never constructs a merge request.

use github_gateway_protocol::{
    AutoMergeKind, AutoMergeOutcome, IssueNumber, PendingState, PrAutoMergeParams,
};
use serde_json::{Value, json};

use super::{
    Inspection, MAX_DIFF_BYTES, MergeTarget, ParsedPull, Runner, execute, fetch_pull, inspect,
    merge, moved, pull_path,
};
use crate::AutoMergeConfig;
use crate::automerge::{Verdict, floors::AllowedCommitType};
use crate::error::{Outcome, Refusal};
use crate::github_client::{GithubClient, encode_segment, get_pages, repo_path};
use crate::token::TokenSource;

/// Operation selected by the standalone binary.
#[derive(Debug)]
pub enum AutoMergeAction {
    /// Read only the reviews and static inputs.
    ReviewGate {
        /// Login whose live approval can satisfy the gate.
        approver: String,
    },
    /// Run a full read-only inspection.
    Evaluate,
    /// Inspect and perform a head-pinned operation.
    Merge {
        /// After a successful merge, update one eligible sibling.
        update_next_behind: bool,
    },
}

/// A direct GitHub invocation with an explicit policy and API endpoint.
#[derive(Debug)]
pub struct AutoMergeRequest {
    /// Repository and PR number.
    pub target: PrAutoMergeParams,
    /// Trusted local policy.
    pub policy: AutoMergeConfig,
    /// GitHub API base URL.
    pub api_url: String,
}

/// Run a standalone operation using the process's `GITHUB_TOKEN`.
///
/// # Errors
///
/// Fails closed on missing credentials, incomplete responses and GitHub errors.
pub async fn run_auto_merge(
    request: &AutoMergeRequest,
    action: AutoMergeAction,
) -> Result<Value, String> {
    run(request, action)
        .await
        .map_err(|error| format!("GitHub inspection failed ({:?})", error.cause()))
}

async fn run(request: &AutoMergeRequest, action: AutoMergeAction) -> Outcome<Value> {
    let github = GithubClient::new(
        request.api_url.trim_end_matches('/'),
        TokenSource::environment()?,
    )
    .map_err(|_| Refusal::internal("cannot construct GitHub client"))?;
    let runner = Runner {
        github: &github,
        audit: None,
        policy: &request.policy,
        max_bytes: MAX_DIFF_BYTES,
    };
    let params = &request.target;
    let pull = fetch_pull(&runner, params).await?;
    if let AutoMergeAction::ReviewGate { approver } = action {
        return review_gate(
            &MergeTarget {
                runner: &runner,
                params,
                pull: &pull,
            },
            &approver,
        )
        .await;
    }
    let safe_params = PrAutoMergeParams {
        repository: params.repository.clone(),
        number: params.number,
        dry_run: params.dry_run || matches!(action, AutoMergeAction::Evaluate),
    };
    let (outcome, pull) = execute(&runner, &safe_params, pull).await?;
    if safe_params.dry_run {
        return Ok(evaluation(&outcome, &pull));
    }
    let mut report = json!(outcome);
    if matches!(
        action,
        AutoMergeAction::Merge {
            update_next_behind: true
        }
    ) && matches!(outcome, AutoMergeOutcome::Merged(_))
    {
        let next = update_next(&runner, params, &pull.base_ref)
            .await
            .unwrap_or_else(
                |error| json!({"outcome":"error","cause":format!("{:?}",error.cause())}),
            );
        add_update(&mut report, next);
    }
    Ok(report)
}

fn add_update(report: &mut Value, next: Value) {
    let updated = next.get("updated_pr").cloned().unwrap_or_default();
    if let Some(object) = report.as_object_mut() {
        object.insert("updated_pr".to_owned(), updated);
        object.insert("next_update".to_owned(), next);
    }
}

fn evaluation(outcome: &AutoMergeOutcome, pull: &ParsedPull) -> Value {
    let kind = AllowedCommitType::from_title(&pull.title, &pull.body).map(AllowedCommitType::kind);
    match outcome {
        AutoMergeOutcome::Eligible { head_sha, kind, .. } => {
            json!({"verdict":"eligible","kind":kind,"head_sha":head_sha,"reasons":[]})
        }
        AutoMergeOutcome::Pending(p) => {
            json!({"verdict":"pending","kind":kind,"head_sha":p.head_sha,"state":p.state,"reasons":[p.state],"retry_after_seconds":p.retry_after_seconds})
        }
        AutoMergeOutcome::Blocked(b) => {
            json!({"verdict":"blocked","kind":kind,"head_sha":b.head_sha,"reasons":b.reasons})
        }
        AutoMergeOutcome::Merged(_) => json!(outcome),
    }
}

async fn review_gate(target: &MergeTarget<'_>, approver: &str) -> Outcome<Value> {
    let path = format!("{}/reviews", pull_path(target.params));
    let reviews = get_pages(target.runner.github, &path, None).await?;
    let head = target.pull.head_oid.as_str();
    let result = if live_approval(&reviews, approver, head) {
        json!({"passed":true,"reason":"human_approved","head_sha":head})
    } else {
        static_gate(target).await?
    };
    let refreshed = fetch_pull(target.runner, target.params).await?;
    if moved(target, &refreshed) {
        return Ok(json!({"passed":false,"head_sha":head,"reasons":["pull_changed"]}));
    }
    Ok(result)
}

async fn static_gate(target: &MergeTarget<'_>) -> Outcome<Value> {
    let head = target.pull.head_oid.as_str();
    match inspect(target, Inspection::Static).await? {
        Verdict::Eligible { kind } => {
            Ok(json!({"passed":true,"reason":"auto_merge_eligible","kind":kind,"head_sha":head}))
        }
        Verdict::Blocked { reasons } => {
            Ok(json!({"passed":false,"head_sha":head,"reasons":reasons}))
        }
        Verdict::Pending { state, .. } => {
            Ok(json!({"passed":false,"head_sha":head,"reasons":[state]}))
        }
    }
}

// GitHub returns reviews in chronological order, including across pages.
fn live_approval(reviews: &[Value], approver: &str, head: &str) -> bool {
    let latest = reviews.iter().rev().find(|review| {
        review
            .pointer("/user/login")
            .and_then(Value::as_str)
            .is_some_and(|login| login.eq_ignore_ascii_case(approver))
            && review.get("commit_id").and_then(Value::as_str) == Some(head)
    });
    latest
        .and_then(|review| review.get("state"))
        .and_then(Value::as_str)
        == Some("APPROVED")
}

async fn update_next(
    runner: &Runner<'_>,
    merged: &PrAutoMergeParams,
    base: &str,
) -> Outcome<Value> {
    let path = repo_path(
        &merged.repository,
        &format!("/pulls?state=open&base={}", encode_segment(base)),
    );
    let candidates = get_pages(runner.github, &path, None).await?;
    let iter = candidates
        .iter()
        .filter_map(|pr| candidate(pr, merged, base));
    for params in iter {
        let pull = fetch_pull(runner, &params).await?;
        let target = MergeTarget {
            runner,
            params: &params,
            pull: &pull,
        };
        match try_sibling(&target, base).await {
            Ok(Some(result)) => return Ok(result),
            Err(error) => return Ok(update_error(&error, params.number)),
            Ok(None) => (),
        }
    }
    Ok(json!({"outcome":"none"}))
}

fn update_error(error: &Refusal, number: IssueNumber) -> Value {
    json!({"outcome":"error","number":number,"cause":format!("{:?}",error.cause())})
}

fn candidate(pr: &Value, merged: &PrAutoMergeParams, base: &str) -> Option<PrAutoMergeParams> {
    let number: IssueNumber = serde_json::from_value(pr.get("number")?.clone()).ok()?;
    if number == merged.number || pr.get("draft")? != false || pr.pointer("/base/ref")? != base {
        return None;
    }
    Some(PrAutoMergeParams {
        repository: merged.repository.clone(),
        number,
        dry_run: false,
    })
}

async fn try_sibling(target: &MergeTarget<'_>, base: &str) -> Outcome<Option<Value>> {
    if eligible_sibling(target, base).await? {
        return update_sibling(target).await.map(Some);
    }
    Ok(None)
}

async fn eligible_sibling(target: &MergeTarget<'_>, base: &str) -> Outcome<bool> {
    let pull = target.pull;
    if pull.base_ref != base
        || pull.mergeable_state.as_deref() != Some("behind")
        || pull.facts().is_renovate()
    {
        return Ok(false);
    }
    let eligible = matches!(
        inspect(target, Inspection::Static).await?,
        Verdict::Eligible { kind } if kind != AutoMergeKind::Renovate
    );
    let refreshed = fetch_pull(target.runner, target.params).await?;
    Ok(eligible
        && !moved(target, &refreshed)
        && refreshed.mergeable_state.as_deref() == Some("behind"))
}

async fn update_sibling(target: &MergeTarget<'_>) -> Outcome<Value> {
    let number = target.params.number;
    let outcome = merge::put_update_branch(target).await?;
    match outcome {
        AutoMergeOutcome::Pending(p) if p.state == PendingState::BranchUpdated => {
            Ok(json!({"outcome":"updated","updated_pr":number,"head_sha":p.head_sha}))
        }
        AutoMergeOutcome::Blocked(_)
        | AutoMergeOutcome::Pending(_)
        | AutoMergeOutcome::Eligible { .. }
        | AutoMergeOutcome::Merged(_) => Ok(json!(outcome)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn only_the_last_review_by_the_approver_on_this_commit_matters(states in prop::collection::vec(any::<bool>(),1..32)) {
            let mut reviews:Vec<_>=states.iter().map(|approved|json!({"user":{"login":"Owner"},"commit_id":"current","state":if *approved {"APPROVED"} else {"DISMISSED"}})).collect();
            reviews.push(json!({"user":{"login":"owner"},"commit_id":"stale","state":"APPROVED"}));
            reviews.push(json!({"user":{"login":"other"},"commit_id":"current","state":"APPROVED"}));
            prop_assert_eq!(live_approval(&reviews,"owner","current"),*states.last().unwrap());
        }
    }
}
