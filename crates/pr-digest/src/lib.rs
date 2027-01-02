//! Read-only pull request digest.

mod api;
mod checks;
mod config;
mod diagnosis;
mod mutation;
mod pull;
mod render;
mod reviews;
mod text;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, ValueEnum};
use futures_util::{StreamExt, stream};
use github_gateway_protocol::Repository;
use serde::Serialize;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use api::Api;
use mutation::Mutation;

#[derive(Parser)]
#[command(
    version,
    about = "Summarize open pull requests and weekly mutation testing (read-only)"
)]
struct Cli {
    /// Include owner/name. Repeat for more repositories.
    #[arg(long,value_parser=repository)]
    repo: Vec<Repository>,
    /// JSON file with a repositories array.
    #[arg(long)]
    config: Option<PathBuf>,
    /// Trusted GitHub API base URL (`PR_DIGEST_API_BASE`).
    #[arg(long)]
    api_base: Option<String>,
    #[arg(long, value_enum, default_value = "markdown")]
    format: Format,
    /// RFC 3339 reference time for dependency cooldowns.
    #[arg(long,value_parser=parse_time)]
    now: Option<OffsetDateTime>,
}

fn parse_time(s: &str) -> Result<OffsetDateTime, time::error::Parse> {
    OffsetDateTime::parse(s, &Rfc3339)
}

fn repository(value: &str) -> Result<Repository, &'static str> {
    Repository::try_from(value.to_owned()).map_err(|_| "expected owner/name")
}

#[derive(Clone, Copy, ValueEnum)]
enum Format {
    Markdown,
    Json,
}

#[derive(Serialize)]
struct Digest {
    repositories: Vec<Report>,
}

#[derive(Serialize)]
struct Report {
    repository: Repository,
    pulls: Vec<pull::Pull>,
    mutation: Mutation,
    advisories: diagnosis::Advisories,
    errors: Vec<String>,
}

async fn collect(api: &Api, repository: Repository, now: OffsetDateTime) -> Report {
    let repo = repository.as_str();
    let mut errors = Vec::new();
    let open: Vec<pull::OpenPull> = api
        .list(&format!("repos/{repo}/pulls?state=open"), None)
        .await
        .unwrap_or_else(|e| {
            errors.push(format!("PR 一覧 {e}"));
            Vec::new()
        });
    let mut pulls = Vec::new();
    for pr in open {
        let n = pr.number;
        let target = pull::Target {
            api,
            repo,
            number: n,
            now,
        };
        match pull::read(&target, pr).await {
            Ok(row) => pulls.push(row),
            Err(e) => errors.push(format!("PR #{n} {e}")),
        }
    }
    let issues = mutation::issues(api, repo).await.unwrap_or_else(|e| {
        errors.push(format!("Issue 一覧 {e}"));
        Vec::new()
    });
    let run = mutation::run(api, repo).await.unwrap_or_else(|e| {
        errors.push(format!("mutation.yml {e}"));
        None
    });
    Report {
        repository,
        advisories: diagnosis::advisories(&pulls),
        pulls,
        mutation: Mutation { issues, run },
        errors,
    }
}

async fn digest(cli: Cli) -> Result<Digest, String> {
    let repos = config::repositories(cli.repo, cli.config.as_deref())?;
    let base = cli
        .api_base
        .or_else(|| config::setting("PR_DIGEST_API_BASE"))
        .unwrap_or_else(|| "https://api.github.com".to_owned());
    let api = Api::new(&base, config::token().await?)?;
    let now = cli.now.unwrap_or_else(OffsetDateTime::now_utc);
    let repositories = stream::iter(repos)
        .map(|repo| collect(&api, repo, now))
        .buffered(4)
        .collect()
        .await;
    Ok(Digest { repositories })
}

/// Parse the command line and print a complete or partial digest.
pub async fn run() -> ExitCode {
    let cli = Cli::parse();
    let format = cli.format;
    let result = match digest(cli).await {
        Ok(digest) => digest,
        Err(err) => {
            eprintln!("pr-digest: {err}");
            return ExitCode::from(2);
        }
    };
    match format {
        Format::Markdown => render::markdown(&result),
        Format::Json => match serde_json::to_string(&result) {
            Ok(text) => println!("{text}"),
            Err(_) => return ExitCode::FAILURE,
        },
    }
    if result.repositories.iter().all(|r| !r.errors.is_empty()) {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
