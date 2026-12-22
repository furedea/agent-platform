use std::collections::BTreeMap;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use github_gateway_protocol::{FileStatus, PrFile, Repository};
use serde_json::{Value, json};

use super::super::{from_github, without_nulls};
use super::{MergeTarget, ParsedPull, nonempty_string_at, optional_string_at};
use crate::automerge::floors::{RenovateEcosystem, renovate_manifest_ecosystem};
use crate::automerge::{RequiredChecks, TomlManifestPair};
use crate::error::{Outcome, Refusal};
use crate::github_client::{GithubClient, encode_segment, get_pages, repo_path};

/// The most GraphQL page calls reading review threads may make.
const MAX_THREAD_PAGES: usize = 50;
/// The GraphQL query listing only whether each review thread is resolved.
const THREADS_QUERY: &str = "query($owner: String!, $name: String!, $number: Int!, $after: String) { \
    repository(owner: $owner, name: $name) { pullRequest(number: $number) { \
    reviewThreads(first: 100, after: $after) { pageInfo { hasNextPage endCursor } \
    nodes { isResolved } } } } }";

pub(super) struct OwnedCheckRun {
    pub(super) app_id: Option<u64>,
    pub(super) name: String,
    pub(super) status: String,
    pub(super) conclusion: Option<String>,
}

pub(super) struct OwnedCommitStatus {
    pub(super) context: String,
    pub(super) state: String,
}

struct ThreadQuery<'a> {
    github: &'a GithubClient,
    owner: &'a str,
    name: &'a str,
    number: u64,
}

pub(super) async fn fetch_files(
    github: &GithubClient,
    pull_path: &str,
    pull: &ParsedPull,
) -> Outcome<Vec<PrFile>> {
    let raw = get_pages(github, &format!("{pull_path}/files"), None).await?;
    let files = raw
        .iter()
        .map(parse_file)
        .collect::<Outcome<Vec<PrFile>>>()?;
    if files.len() as u64 != pull.changed_files {
        return Err(Refusal::unavailable(format!(
            "GitHub listed {} of {} changed files of this pull request",
            files.len(),
            pull.changed_files
        )));
    }
    Ok(files)
}

fn parse_file(value: &Value) -> Outcome<PrFile> {
    if !value.is_object() {
        return Err(Refusal::internal(
            "GitHub's pull request file is not an object",
        ));
    }
    let mapped = without_nulls(json!({
        "path": value.get("filename"),
        "previous_path": value.get("previous_filename"),
        "status": value.get("status"),
        "additions": value.get("additions"),
        "deletions": value.get("deletions"),
    }));
    from_github(mapped)
}

pub(super) fn validate_diff_complete(diff: &str, files: &[PrFile]) -> Outcome<()> {
    if files.is_empty() {
        return Ok(());
    }
    let headers = diff
        .lines()
        .filter(|line| line.starts_with("diff --git "))
        .count();
    if headers < files.len() {
        return Err(Refusal::unavailable(
            "the pull request diff is incomplete or truncated",
        ));
    }
    Ok(())
}

pub(super) async fn fetch_toml_manifests(
    target: &MergeTarget<'_>,
    files: &[PrFile],
) -> Outcome<BTreeMap<String, TomlManifestPair>> {
    if !target.pull.facts().is_renovate() {
        return Ok(BTreeMap::new());
    }
    let toml_paths: Vec<&str> = files.iter().filter_map(modified_toml_path).collect();
    if toml_paths.is_empty() {
        return Ok(BTreeMap::new());
    }
    let merge_base_sha = fetch_merge_base_sha(target).await?;
    let mut manifests = BTreeMap::new();
    for path in toml_paths {
        let base = fetch_file_text(target, path, &merge_base_sha).await?;
        let head = fetch_file_text(target, path, target.pull.head_oid.as_str()).await?;
        manifests.insert(path.to_owned(), TomlManifestPair { base, head });
    }
    Ok(manifests)
}

async fn fetch_merge_base_sha(target: &MergeTarget<'_>) -> Outcome<String> {
    let endpoint = repo_path(
        &target.params.repository,
        &format!(
            "/compare/{}...{}",
            encode_segment(&target.pull.base_sha),
            encode_segment(target.pull.head_oid.as_str()),
        ),
    );
    let body = target.runner.github.get(&endpoint).await?;
    nonempty_string_at(&body, "/merge_base_commit/sha")
}

fn modified_toml_path(file: &PrFile) -> Option<&str> {
    let is_toml = matches!(
        renovate_manifest_ecosystem(file.path.as_str()),
        Some(RenovateEcosystem::Cargo | RenovateEcosystem::Python)
    );
    (file.status == FileStatus::Modified && is_toml).then_some(file.path.as_str())
}

async fn fetch_file_text(
    target: &MergeTarget<'_>,
    file_path: &str,
    git_ref: &str,
) -> Outcome<String> {
    let encoded_path = file_path
        .split('/')
        .map(encode_segment)
        .collect::<Vec<_>>()
        .join("/");
    let endpoint = repo_path(
        &target.params.repository,
        &format!("/contents/{encoded_path}?ref={}", encode_segment(git_ref)),
    );
    let body = target.runner.github.get(&endpoint).await?;
    decode_content_file(&body, target.runner.max_bytes)
}

fn decode_content_file(body: &Value, max_bytes: usize) -> Outcome<String> {
    if body.get("type").and_then(Value::as_str) != Some("file")
        || body.get("encoding").and_then(Value::as_str) != Some("base64")
    {
        return Err(Refusal::unavailable(
            "GitHub did not return a base64-encoded manifest file",
        ));
    }
    let raw = nonempty_string_at(body, "/content")?;
    let compact: String = raw.chars().filter(|ch| !ch.is_ascii_whitespace()).collect();
    let bytes = STANDARD
        .decode(compact)
        .map_err(|_| Refusal::internal("GitHub returned invalid base64 for manifest file"))?;
    if bytes.len() > max_bytes {
        return Err(Refusal::unavailable(
            "manifest file exceeds the maximum inspected size",
        ));
    }
    String::from_utf8(bytes).map_err(|_| Refusal::unavailable("manifest file is not valid UTF-8"))
}

pub(super) async fn fetch_checks(
    github: &GithubClient,
    repository: &Repository,
    pull: &ParsedPull,
) -> Outcome<Vec<OwnedCheckRun>> {
    let path = repo_path(
        repository,
        &format!("/commits/{}/check-runs", pull.head_oid.as_str()),
    );
    let raw = get_pages(github, &path, Some("check_runs")).await?;
    raw.iter()
        .map(|value| parse_check_run(value, pull.head_oid.as_str()))
        .collect()
}

fn parse_check_run(value: &Value, head: &str) -> Outcome<OwnedCheckRun> {
    if !value.is_object() {
        return Err(Refusal::internal("GitHub's check run is not an object"));
    }
    let name = nonempty_string_at(value, "/name")?;
    let status = nonempty_string_at(value, "/status")?;
    let conclusion = optional_string_at(value, "/conclusion")?;
    let app_id = value.pointer("/app/id").and_then(Value::as_u64);
    let conclusion = if value.get("head_sha").is_some_and(|sha| sha != head) {
        Some("wrong_head".to_owned())
    } else {
        conclusion
    };
    Ok(OwnedCheckRun {
        app_id,
        name,
        status,
        conclusion,
    })
}

pub(super) async fn fetch_statuses(
    github: &GithubClient,
    repository: &Repository,
    pull: &ParsedPull,
) -> Outcome<Vec<OwnedCommitStatus>> {
    let path = repo_path(
        repository,
        &format!("/commits/{}/status", pull.head_oid.as_str()),
    );
    let raw = get_pages(github, &path, Some("statuses")).await?;
    raw.iter().map(parse_status).collect()
}

fn parse_status(value: &Value) -> Outcome<OwnedCommitStatus> {
    if !value.is_object() {
        return Err(Refusal::internal("GitHub's commit status is not an object"));
    }
    let context = nonempty_string_at(value, "/context")?;
    let state = nonempty_string_at(value, "/state")?;
    Ok(OwnedCommitStatus { context, state })
}

pub(super) async fn fetch_rules(
    github: &GithubClient,
    repository: &Repository,
    base_ref: &str,
) -> Outcome<Vec<Value>> {
    let path = repo_path(
        repository,
        &format!("/rules/branches/{}", encode_segment(base_ref)),
    );
    get_pages(github, &path, None).await
}

pub(super) fn parse_required_checks(rules: &[Value]) -> Outcome<RequiredChecks> {
    let mut contexts = RequiredChecks::default();
    for rule in rules {
        parse_rule(rule, &mut contexts)?;
    }
    Ok(contexts)
}

fn parse_rule(rule: &Value, contexts: &mut RequiredChecks) -> Outcome<()> {
    let rule_type = rule
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| Refusal::internal("GitHub's branch rule has no string type"))?;
    if rule_type != "required_status_checks" {
        return Ok(());
    }
    let required = rule
        .pointer("/parameters/required_status_checks")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            Refusal::internal(
                "GitHub's required_status_checks rule has no required_status_checks list",
            )
        })?;
    for check in required {
        push_required_context(check, contexts)?;
    }
    Ok(())
}

fn push_required_context(check: &Value, contexts: &mut RequiredChecks) -> Outcome<()> {
    let context = nonempty_string_at(check, "/context")?;
    match check.get("integration_id") {
        None | Some(Value::Null) => {}
        Some(value) => {
            let id = value
                .as_u64()
                .ok_or_else(|| Refusal::internal("invalid required integration id"))?;
            contexts.integrations.push((context.clone(), id));
        }
    }
    if !contexts.contexts.contains(&context) {
        contexts.contexts.push(context);
    }
    Ok(())
}

#[expect(
    clippy::excessive_nesting,
    reason = "the bounded pagination loop returns early when a page has no next cursor"
)]
pub(super) async fn fetch_unresolved_threads(
    github: &GithubClient,
    repository: &Repository,
    number: u64,
) -> Outcome<usize> {
    let (owner, name) = repository.as_str().split_once('/').unwrap_or_default();
    let query = ThreadQuery {
        github,
        owner,
        name,
        number,
    };
    let mut unresolved = 0;
    let mut cursor = Value::Null;
    for _ in 0..MAX_THREAD_PAGES {
        let (count, next) = fetch_threads_page(&query, cursor).await?;
        unresolved += count;
        let Some(next) = next else {
            return Ok(unresolved);
        };
        cursor = next;
    }
    Err(Refusal::unavailable(
        "the pull request has too many review-thread pages to inspect",
    ))
}

async fn fetch_threads_page(
    query: &ThreadQuery<'_>,
    after: Value,
) -> Outcome<(usize, Option<Value>)> {
    let variables = json!({
        "owner": query.owner,
        "name": query.name,
        "number": query.number,
        "after": after,
    });
    let data = query.github.graphql(THREADS_QUERY, &variables).await?;
    let threads = data
        .pointer("/repository/pullRequest/reviewThreads")
        .ok_or_else(|| Refusal::internal("GitHub's review-thread answer has no threads"))?;
    let nodes = threads
        .get("nodes")
        .and_then(Value::as_array)
        .ok_or_else(|| Refusal::internal("GitHub's review-thread answer has no nodes"))?;
    let unresolved = count_unresolved(nodes)?;
    let page_info = threads
        .get("pageInfo")
        .ok_or_else(|| Refusal::internal("GitHub's review-thread answer has no pageInfo"))?;
    let has_next = page_info
        .get("hasNextPage")
        .and_then(Value::as_bool)
        .ok_or_else(|| Refusal::internal("GitHub's review-thread answer has no hasNextPage"))?;
    if !has_next {
        return Ok((unresolved, None));
    }
    let cursor = page_info
        .get("endCursor")
        .cloned()
        .filter(Value::is_string)
        .ok_or_else(|| Refusal::internal("GitHub's review-thread answer has no endCursor"))?;
    Ok((unresolved, Some(cursor)))
}

fn count_unresolved(nodes: &[Value]) -> Outcome<usize> {
    let flags = nodes
        .iter()
        .map(is_thread_unresolved)
        .collect::<Outcome<Vec<bool>>>()?;
    Ok(flags.into_iter().filter(|unresolved| *unresolved).count())
}

fn is_thread_unresolved(node: &Value) -> Outcome<bool> {
    let resolved = node
        .get("isResolved")
        .and_then(Value::as_bool)
        .ok_or_else(|| Refusal::internal("GitHub's review thread has no isResolved"))?;
    Ok(!resolved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_content_file_validates_encoding_size_and_utf8() {
        let encoded = STANDARD.encode("[dependencies]\nfoo = \"=1.0.0\"\n");
        let valid = json!({
            "type": "file",
            "encoding": "base64",
            "content": format!("{encoded}\n")
        });
        assert_eq!(
            decode_content_file(&valid, 1024).unwrap(),
            "[dependencies]\nfoo = \"=1.0.0\"\n"
        );
        assert!(decode_content_file(&valid, 5).is_err());
        assert!(
            decode_content_file(
                &json!({"type": "dir", "encoding": "base64", "content": encoded}),
                1024
            )
            .is_err()
        );
        let bad_utf8 =
            json!({"type": "file", "encoding": "base64", "content": STANDARD.encode([0xff, 0xfe])});
        assert!(decode_content_file(&bad_utf8, 1024).is_err());
    }
}
