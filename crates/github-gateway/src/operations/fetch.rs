//! `repo.fetch`.

use github_gateway_protocol::{BranchName, RepoFetchParams, RepoFetchResult};
use serde_json::{Value, json};

use super::{Operations, from_github, text_at};
use crate::error::{Outcome, Refusal};
use crate::github_client::repo_path;
use crate::mirror::Mirror;
use crate::mirror_transfer::bundle_of;

pub(super) async fn repo_fetch(
    ops: &Operations,
    params: &RepoFetchParams,
) -> Outcome<RepoFetchResult> {
    let branches = branches_to_fetch(ops, params).await?;
    let token = ops.github.token().await?;
    let mirror = ops.mirrors.open(&params.repository, token).await?;
    mirror.sync().await?;
    let mut refs = Vec::new();
    for branch in &branches {
        refs.push(tip_of(&mirror, branch).await?);
    }
    let names: Vec<&str> = branches.iter().map(String::as_str).collect();
    let bundle = bundle_of(&mirror, &names, ops.max_bundle_bytes).await?;
    from_github(json!({ "bundle": bundle, "refs": refs }))
}

/// The branches to fetch: the requested ones, or else the repository's default branch.
async fn branches_to_fetch(ops: &Operations, params: &RepoFetchParams) -> Outcome<Vec<String>> {
    if let Some(branches) = &params.branches {
        let names = branches.as_slice().iter().map(BranchName::as_str);
        return Ok(names.map(str::to_owned).collect());
    }
    let repository = ops.github.get(&repo_path(&params.repository, "")).await?;
    Ok(vec![text_at(&repository, "/default_branch")?.to_owned()])
}

/// A branch and its tip, as the result names them.
async fn tip_of(mirror: &Mirror, branch: &str) -> Outcome<Value> {
    let tip = mirror
        .tip(branch)
        .await?
        .ok_or_else(|| Refusal::not_found(format!("branch {branch} does not exist")))?;
    Ok(json!({ "branch": branch, "oid": tip.as_str() }))
}
