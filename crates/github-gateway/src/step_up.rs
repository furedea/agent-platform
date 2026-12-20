//! The step-up credential: a token for one repository with `contents` and `workflows` write,
//! minted for one approved push and revoked right after it (furedea/agent-platform#13, D4).

use std::fmt;
use std::future::Future;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Stdio;
use std::time::Duration;

use github_gateway_protocol::Repository;
use serde_json::Value;

use crate::config::MintCommand;
use crate::error::{Outcome, Refusal};
use crate::github_client::GithubClient;
use crate::token::{Token, TokenSource};

/// How long the mint command may run.
const MINT_TIMEOUT: Duration = Duration::from_mins(2);
/// The file the mint command writes the token to inside its directory.
const TOKEN_FILE: &str = "token";
/// Only the Gateway may read a directory a step-up token is written to.
const PRIVATE_DIR_MODE: u32 = 0o700;

/// A future an issuer returns.
pub(crate) type Pending<'a, T> = Pin<Box<dyn Future<Output = Outcome<T>> + Send + 'a>>;

/// Who issues step-up tokens. Phase 1 mints them on the Mac; another issuer (furedea/agent-config
/// #181) may replace it without changing verification.
pub(crate) trait StepUpIssuer: Send + Sync + fmt::Debug {
    /// A token for `repository` alone, with `contents` and `workflows` write.
    fn mint<'a>(&'a self, repository: &'a Repository) -> Pending<'a, Token>;

    /// Makes `token` unusable.
    fn revoke<'a>(&'a self, token: &'a Token) -> Pending<'a, ()>;
}

/// Mints with a command (the mint script of dotfiles) and revokes through GitHub's API.
#[derive(Debug)]
pub(crate) struct MintCommandIssuer {
    command: MintCommand,
    work_dir: PathBuf,
    github: GithubClient,
}

impl MintCommandIssuer {
    /// An issuer that runs `command` with token directories under `work_dir`.
    pub(crate) fn new(command: MintCommand, work_dir: PathBuf, github: GithubClient) -> Self {
        Self {
            command,
            work_dir,
            github,
        }
    }
}

impl StepUpIssuer for MintCommandIssuer {
    fn mint<'a>(&'a self, repository: &'a Repository) -> Pending<'a, Token> {
        Box::pin(mint_checked(self, repository))
    }

    fn revoke<'a>(&'a self, token: &'a Token) -> Pending<'a, ()> {
        Box::pin(revoke_now(&self.github, token))
    }
}

/// Concurrent pushes must never share a token file.
fn token_directory_name() -> Outcome<String> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes)
        .map_err(|error| Refusal::internal(format!("cannot name a token directory: {error}")))?;
    Ok(format!("{:032x}", u128::from_be_bytes(bytes)))
}

/// One token to mint: for which repository, and where the command writes it.
struct MintRequest<'a> {
    issuer: &'a MintCommandIssuer,
    repository: &'a Repository,
    token_dir: PathBuf,
}

/// Mints a token, and revokes it unless it reaches the repository alone.
async fn mint_checked(issuer: &MintCommandIssuer, repository: &Repository) -> Outcome<Token> {
    let request = MintRequest {
        issuer,
        repository,
        token_dir: issuer.work_dir.join(token_directory_name()?),
    };
    let minted = run_mint(&request).await;
    remove_token_dir(&request.token_dir).await;
    let token = minted?;
    let github = &issuer.github;
    if let Err(refusal) = require_scoped_to(github, repository, &token).await {
        report_revoke_failure(revoke_now(github, &token).await);
        return Err(refusal);
    }
    Ok(token)
}

/// Runs the mint command and reads the token it wrote.
async fn run_mint(request: &MintRequest<'_>) -> Outcome<Token> {
    let token_dir = &request.token_dir;
    prepare_private_dir(token_dir).await?;
    let arguments = request
        .issuer
        .command
        .for_push(request.repository, token_dir);
    let (program, rest) = arguments
        .split_first()
        .ok_or_else(|| Refusal::internal("the mint command is empty"))?;
    let mut child = tokio::process::Command::new(program)
        .args(rest)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| mint_failed(&format!("it cannot start: {error}")))?;
    let status = tokio::time::timeout(MINT_TIMEOUT, child.wait())
        .await
        .map_err(|_| mint_failed("it ran too long"))?
        .map_err(|error| mint_failed(&error.to_string()))?;
    if !status.success() {
        return Err(mint_failed(&format!("it exited with {status}")));
    }
    TokenSource::at(token_dir.join(TOKEN_FILE)).read().await
}

/// Refuses a token that reaches any repository but `repository`.
async fn require_scoped_to(
    github: &GithubClient,
    repository: &Repository,
    token: &Token,
) -> Outcome<()> {
    let reachable = github.get_as("/installation/repositories", token).await?;
    if reaches_only(&reachable, repository) {
        Ok(())
    } else {
        Err(Refusal::internal(format!(
            "the step-up token is not limited to {}",
            repository.as_str()
        )))
    }
}

async fn revoke_now(github: &GithubClient, token: &Token) -> Outcome<()> {
    github
        .delete_as("/installation/token", token)
        .await
        .map(|_| ())
}

/// Whether GitHub's list of the repositories a token reaches holds `repository` and nothing else.
fn reaches_only(reachable: &Value, repository: &Repository) -> bool {
    let Some(list) = reachable.get("repositories").and_then(Value::as_array) else {
        return false;
    };
    let [entry] = list.as_slice() else {
        return false;
    };
    reachable.get("total_count").and_then(Value::as_u64) == Some(1)
        && entry
            .get("full_name")
            .and_then(Value::as_str)
            .is_some_and(|name| name.eq_ignore_ascii_case(repository.as_str()))
}

/// Creates an empty directory only the Gateway can read.
async fn prepare_private_dir(dir: &Path) -> Outcome<()> {
    let failed = |error: std::io::Error| {
        Refusal::internal(format!(
            "cannot prepare the step-up token directory: {error}"
        ))
    };
    remove_token_dir(dir).await;
    tokio::fs::create_dir_all(dir).await.map_err(failed)?;
    tokio::fs::set_permissions(dir, std::fs::Permissions::from_mode(PRIVATE_DIR_MODE))
        .await
        .map_err(failed)
}

/// Removes a token directory, so the token lives only in the Gateway's memory.
async fn remove_token_dir(dir: &Path) {
    if let Err(error) = tokio::fs::remove_dir_all(dir).await
        && error.kind() != std::io::ErrorKind::NotFound
    {
        eprintln!("github-gateway: cannot remove a step-up token directory: {error}");
    }
}

fn mint_failed(why: &str) -> Refusal {
    Refusal::internal(format!("the step-up mint command failed: {why}"))
}

/// Reports a revoke that failed; the token then lives until it expires, within the hour.
pub(crate) fn report_revoke_failure(result: Outcome<()>) {
    if let Err(refusal) = result {
        eprintln!("github-gateway: cannot revoke a step-up token: {refusal:?}");
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn repository(text: &str) -> Repository {
        Repository::try_from(text.to_owned()).unwrap()
    }

    #[test]
    fn a_token_reaches_only_the_repository_when_github_lists_that_one_alone() {
        let repo = repository("furedea/platform");
        let one = json!({"total_count": 1, "repositories": [{"full_name": "Furedea/Platform"}]});
        let other = json!({"total_count": 1, "repositories": [{"full_name": "furedea/other"}]});
        let two = json!({"total_count": 2, "repositories": [
            {"full_name": "furedea/platform"}, {"full_name": "furedea/other"}
        ]});
        let truncated =
            json!({"total_count": 2, "repositories": [{"full_name": "furedea/platform"}]});

        assert!(reaches_only(&one, &repo));
        assert!(!reaches_only(&other, &repo));
        assert!(!reaches_only(&two, &repo));
        assert!(!reaches_only(&truncated, &repo));
        assert!(!reaches_only(&json!({}), &repo));
        let malformed = json!({"total_count": 1, "repositories": [
            {"full_name":"furedea/platform"}, {}
        ]});
        assert!(!reaches_only(&malformed, &repo));
    }
}
