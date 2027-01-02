//! Repository sources and read-only GitHub authentication.

use std::env;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use github_gateway_protocol::Repository;
use serde::Deserialize;
use tokio::process::Command;

pub(crate) fn setting(key: &str) -> Option<String> {
    env::var(key).ok().filter(|v| !v.trim().is_empty())
}

pub(crate) async fn token() -> Result<String, String> {
    if let Some(value) = setting("GH_TOKEN").or_else(|| setting("GITHUB_TOKEN")) {
        return Ok(value.trim().to_owned());
    }
    let mut gh = Command::new("gh");
    gh.args(["auth", "token"])
        .env_remove("GH_TOKEN")
        .env_remove("GITHUB_TOKEN")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    tokio::time::timeout(Duration::from_secs(5), gh.output())
        .await
        .ok()
        .and_then(Result::ok)
        .filter(|out| out.status.success())
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "GH_TOKEN，GITHUB_TOKEN または gh auth token が必要です．".to_owned())
}

pub(crate) fn repositories(
    mut repos: Vec<Repository>,
    path: Option<&Path>,
) -> Result<Vec<Repository>, String> {
    if let Some(path) = path {
        repos.extend(read(path)?);
    } else if repos.is_empty() {
        repos = defaults()?;
    }
    let mut seen = std::collections::BTreeSet::new();
    repos.retain(|r| seen.insert(r.as_str().to_ascii_lowercase()));
    if repos.is_empty() {
        return Err(
            "--repo，--config，PR_DIGEST_CONFIG または T3_ISSUE_TO_PR で対象を指定してください．"
                .to_owned(),
        );
    }
    Ok(repos)
}

fn defaults() -> Result<Vec<Repository>, String> {
    if let Some(path) = setting("PR_DIGEST_CONFIG") {
        return read(Path::new(&path));
    }
    let dir = setting("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| setting("HOME").map(|home| PathBuf::from(home).join(".config")));
    if let Some(path) = dir.map(|dir| dir.join("agent-platform/pr_digest.json"))
        && path
            .try_exists()
            .map_err(|_| "pr_digest.json を確認できません．")?
    {
        return read(&path);
    }
    match setting("T3_ISSUE_TO_PR") {
        Some(source) if source.trim_start().starts_with('{') => parse(&source),
        Some(path) => read(Path::new(&path)),
        None => Ok(Vec::new()),
    }
}

fn read(path: &Path) -> Result<Vec<Repository>, String> {
    parse(&std::fs::read_to_string(path).map_err(|_| {
        format!(
            "設定ファイル {} を読み込めません．",
            crate::text::clean(&path.to_string_lossy(), 180)
        )
    })?)
}

#[derive(Deserialize)]
struct Config {
    repositories: Vec<Entry>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Entry {
    Name(Repository),
    Workflow { repository: Repository },
}

fn parse(source: &str) -> Result<Vec<Repository>, String> {
    let config: Config = serde_json::from_str(source)
        .map_err(|_| "repositories に owner/name を指定してください．".to_owned())?;
    Ok(config
        .repositories
        .into_iter()
        .map(|entry| match entry {
            Entry::Name(repo) | Entry::Workflow { repository: repo } => repo,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn accepts_names_and_t3_repositories_without_trusting_other_fields() {
        let entries = parse(r#"{"repositories":["org/widget"]}"#).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].as_str(), "org/widget");
        let workflow = r#"{
            "trusted_owners":["org"],
            "repositories":[{"repository":"org/widget","project":"/unused"}]
        }"#;
        assert_eq!(parse(workflow).unwrap(), entries);
        assert!(parse(r#"{"repositories":["org/.."]}"#).is_err());
        assert!(parse(r#"{"repositories":["org/repo;echo"]}"#).is_err());
        assert!(parse("{}").is_err());
    }
}
