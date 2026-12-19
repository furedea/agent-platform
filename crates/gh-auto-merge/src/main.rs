//! Standalone GitHub Actions and local auto-merge client.

use std::num::NonZeroU64;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand};
use github_gateway::{AutoMergeAction, AutoMergeConfig, AutoMergeRequest, run_auto_merge};
use github_gateway_protocol::{PrAutoMergeParams, Repository};
use serde_json::{Value, json};

#[derive(Parser)]
#[command(
    version,
    about = "Inspect or squash-merge one pull request with GITHUB_TOKEN"
)]
struct Cli {
    /// Emit compact JSON.
    #[arg(long, global = true)]
    json: bool,
    /// GitHub API base URL.
    #[arg(long, global = true, default_value = "https://api.github.com")]
    api_url: String,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Check local settings without accessing GitHub.
    #[command(subcommand)]
    Config(Config),
    /// Check a current approval or static eligibility without waiting for CI.
    ReviewGate {
        #[command(flatten)]
        pull: Pull,
        #[arg(long,value_parser=clap::builder::NonEmptyStringValueParser::new())]
        approver: String,
    },
    /// Read-only full evaluation (always a dry run).
    Evaluate {
        #[command(flatten)]
        pull: Pull,
        #[arg(long)]
        dry_run: bool,
    },
    /// Re-evaluate and perform a head-pinned squash merge or branch update.
    Merge {
        #[command(flatten)]
        pull: Pull,
        #[arg(long)]
        update_next_behind: bool,
    },
}

#[derive(Subcommand)]
enum Config {
    Show {
        #[arg(long)]
        config: PathBuf,
    },
    Validate {
        #[arg(long)]
        config: PathBuf,
    },
    Schema,
}

#[derive(Args)]
struct Pull {
    #[arg(long,value_parser=repository)]
    repo: Repository,
    #[arg(long)]
    number: NonZeroU64,
    #[arg(long)]
    config: PathBuf,
}

fn repository(value: &str) -> Result<Repository, String> {
    Repository::try_from(value.to_owned()).map_err(|_| "expected owner/name".to_owned())
}

fn load(path: &Path) -> Result<AutoMergeConfig, &'static str> {
    let bytes = std::fs::read(path).map_err(|_| "cannot read --config")?;
    serde_json::from_slice(&bytes).map_err(|_| "invalid auto-merge policy")
}

fn config(command: Config) -> Result<Value, &'static str> {
    match command {
        Config::Show { config } => Ok(json!(load(&config)?)),
        Config::Validate { config } => load(&config).map(|_| json!({"valid":true})),
        Config::Schema => Ok(AutoMergeConfig::schema()),
    }
}

async fn run(cli: Cli) -> Result<Value, &'static str> {
    let (pull, action) = match cli.command {
        Command::Config(command) => return config(command),
        Command::ReviewGate { pull, approver } => (pull, AutoMergeAction::ReviewGate { approver }),
        Command::Evaluate { pull, .. } => (pull, AutoMergeAction::Evaluate),
        Command::Merge {
            pull,
            update_next_behind,
        } => (pull, AutoMergeAction::Merge { update_next_behind }),
    };
    let request = AutoMergeRequest {
        target: PrAutoMergeParams {
            repository: pull.repo,
            number: pull.number.into(),
            dry_run: !matches!(action, AutoMergeAction::Merge { .. }),
        },
        policy: load(&pull.config)?,
        api_url: cli.api_url,
    };
    if std::env::var("GITHUB_TOKEN")
        .ok()
        .is_none_or(|token| token.trim().is_empty())
    {
        return Err("GITHUB_TOKEN is required");
    }
    Ok(run_auto_merge(&request, action)
        .await
        .unwrap_or_else(|message| json!({"error":message})))
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    let compact = cli.json;
    match run(cli).await {
        Ok(value) => report(&value, compact),
        Err(message) => usage(message),
    }
}

fn usage(message: &str) -> ExitCode {
    eprintln!("gh-auto-merge: {message}");
    ExitCode::from(2)
}

fn report(value: &Value, compact: bool) -> ExitCode {
    if compact {
        println!("{value}");
    } else {
        println!("{value:#}");
    }
    if value.get("passed") == Some(&Value::Bool(false)) || value.get("error").is_some() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
