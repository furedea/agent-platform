//! What the Gateway is configured with.

use std::path::{Path, PathBuf};

pub use crate::automerge::policy::Policy as AutoMergeConfig;
use github_gateway_protocol::Repository;
use serde::Deserialize;

/// The default limit on the size of one request, in bytes.
const DEFAULT_MAX_PAYLOAD_BYTES: usize = 32 * 1024 * 1024;
/// The suffix GitHub adds to the login of an App's bot account.
const BOT_SUFFIX: &str = "[bot]";

/// The configuration of the Gateway core, independent of how requests reach it.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GatewayConfig {
    /// The file holding the GitHub write token, read again for every request.
    pub token_path: PathBuf,
    /// The directory for the push ledger.
    pub state_dir: PathBuf,
    /// The directory holding one bare mirror per repository.
    pub mirrors_dir: PathBuf,
    /// The JSON Lines file audit records are appended to.
    pub audit_log_path: PathBuf,
    /// The accounts whose repositories agents may reach.
    pub trusted_owners: TrustedOwners,
    /// The GitHub App login.
    pub app_login: AppLogin,
    /// The base URL of GitHub's REST and GraphQL API, such as `https://api.github.com`.
    pub github_api_url: String,
    /// Where a repository's git remote is, such as `https://github.com/{repository}.git`.
    pub git_remote_template: RemoteTemplate,
    /// The largest request the Gateway accepts, in bytes.
    #[serde(default = "default_max_payload_bytes")]
    pub max_payload_bytes: usize,
    /// Issuer for workflow pushes. Without it the Gateway refuses such pushes.
    #[serde(default)]
    pub step_up: Option<StepUpConfig>,
    /// Trusted local policy for `pr.auto_merge`. Disabled when
    /// absent.
    #[serde(default)]
    pub auto_merge: Option<AutoMergeConfig>,
}

/// Step-up approval of pushes that change workflow files (furedea/agent-platform#13).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepUpConfig {
    /// The command that mints a token for one repository with `contents` and `workflows` write.
    pub mint_command: MintCommand,
}

/// A program and its arguments, run without a shell or an environment. `{token_dir}` is replaced
/// by a fresh private directory the command writes the token to as `token`, and
/// `{repository}` (`owner/name`), `{owner}`, and `{name}` by the repository of the push.
#[derive(Debug, Clone, Deserialize)]
#[serde(try_from = "Vec<String>")]
pub struct MintCommand(Vec<String>);

/// Why a list is not a [`MintCommand`].
#[derive(Debug, thiserror::Error)]
#[error(
    "mint_command must name a program and contain {{token_dir}} and {{repository}} or {{name}}"
)]
pub struct MintCommandError;

/// The configuration of the Gateway process: where it listens, and the core's configuration.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceConfig {
    /// The path of the agents' Unix domain socket.
    pub socket_path: PathBuf,
    /// The core's configuration.
    pub gateway: GatewayConfig,
}

/// Why a configuration file could not be used.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// The file could not be read.
    #[error("cannot read the configuration file {path}: {source}")]
    Read {
        /// The file.
        path: PathBuf,
        /// What went wrong.
        source: std::io::Error,
    },
    /// The file is not a valid configuration.
    #[error("invalid configuration file {path}: {source}")]
    Parse {
        /// The file.
        path: PathBuf,
        /// What went wrong.
        source: serde_json::Error,
    },
}

/// The accounts agents may reach, compared the way GitHub compares logins: ignoring case.
#[derive(Debug, Clone, Deserialize)]
#[serde(try_from = "Vec<String>")]
pub struct TrustedOwners(Vec<String>);

/// Why a list is not [`TrustedOwners`].
#[derive(Debug, thiserror::Error)]
#[error("trusted_owners must name at least one account")]
pub struct TrustedOwnersError;

/// The login of the GitHub App, with or without the `[bot]` suffix in the configuration. Only the
/// account of type bot matches: a user whose login is the App's slug does not.
#[derive(Debug, Clone, Deserialize)]
#[serde(transparent)]
pub struct AppLogin(String);

/// A git remote URL with `{repository}` (`owner/name`), `{owner}`, and `{name}` placeholders.
#[derive(Debug, Clone, Deserialize)]
#[serde(try_from = "String")]
pub struct RemoteTemplate(String);

/// Why a string is not a [`RemoteTemplate`].
#[derive(Debug, thiserror::Error)]
#[error("git_remote_template must contain {{repository}} or {{owner}} and {{name}}")]
pub struct RemoteTemplateError;

impl GatewayConfig {
    /// The largest bundle `repo.fetch` returns, in bytes: the most that fits in a response of
    /// `max_payload_bytes` once it is encoded as base64.
    pub(crate) fn max_bundle_bytes(&self) -> usize {
        self.max_payload_bytes / 4 * 3
    }

    /// The API base URL without a trailing slash.
    pub(crate) fn api_url(&self) -> &str {
        self.github_api_url.trim_end_matches('/')
    }
}

impl ServiceConfig {
    /// Returns effective public settings. Exclude issuer arguments, token paths and
    /// user-provided URLs, which can contain credentials.
    #[must_use]
    pub fn redacted(&self) -> serde_json::Value {
        let gateway = &self.gateway;
        serde_json::json!({
            "socket_path":self.socket_path,
            "gateway":{
                "trusted_owners":gateway.trusted_owners.0,
                "app_login":gateway.app_login.0,
                "state_dir":gateway.state_dir,
                "mirrors_dir":gateway.mirrors_dir,
                "audit_log_path":gateway.audit_log_path,
                "token_path":"<redacted>",
                "github_api_url":"<redacted>",
                "git_remote_template":"<redacted>",
                "max_payload_bytes":gateway.max_payload_bytes,
                "step_up":gateway.step_up.as_ref().map(|_|"<redacted>"),
                "auto_merge":gateway.auto_merge.clone().unwrap_or_default()
            }
        })
    }

    /// Reads the configuration from a JSON file.
    ///
    /// # Errors
    ///
    /// Returns an error when the file cannot be read or does not hold a valid configuration.
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let text = std::fs::read_to_string(path).map_err(|source| ConfigError::Read {
            path: path.to_owned(),
            source,
        })?;
        serde_json::from_str(&text).map_err(|source| ConfigError::Parse {
            path: path.to_owned(),
            source,
        })
    }
}

impl TrustedOwners {
    /// Whether the repository's owner is trusted.
    pub(crate) fn allows(&self, repository: &Repository) -> bool {
        let owner = owner_of(repository);
        self.0
            .iter()
            .any(|trusted| trusted.eq_ignore_ascii_case(owner))
    }
}

impl TryFrom<Vec<String>> for TrustedOwners {
    type Error = TrustedOwnersError;

    fn try_from(owners: Vec<String>) -> Result<Self, Self::Error> {
        check_owners(&owners).map(|()| Self(owners))
    }
}

impl AppLogin {
    /// An App login, with or without the `[bot]` suffix.
    #[must_use]
    pub fn new(login: impl Into<String>) -> Self {
        Self(login.into())
    }

    /// Whether `login`, as GitHub's REST API writes the login of an account, is the App's. REST
    /// writes a bot as `<slug>[bot]`, so a user whose login is the bare slug does not match.
    pub(crate) fn matches(&self, login: &str) -> bool {
        format!("{}{BOT_SUFFIX}", without_bot_suffix(&self.0)).eq_ignore_ascii_case(login)
    }
}

impl RemoteTemplate {
    /// The remote URL of a repository.
    pub(crate) fn url_for(&self, repository: &Repository) -> String {
        let (owner, name) = repository.as_str().split_once('/').unwrap_or_default();
        self.0
            .replace("{repository}", repository.as_str())
            .replace("{owner}", owner)
            .replace("{name}", name)
    }
}

impl MintCommand {
    /// The program and its arguments for a token of `repository` written into `token_dir`.
    pub(crate) fn for_push(&self, repository: &Repository, token_dir: &Path) -> Vec<String> {
        let token_dir = token_dir.to_string_lossy();
        self.0
            .iter()
            .map(|argument| fill_in(argument, repository, &token_dir))
            .collect()
    }
}

impl TryFrom<Vec<String>> for MintCommand {
    type Error = MintCommandError;

    fn try_from(arguments: Vec<String>) -> Result<Self, Self::Error> {
        check_mint_command(&arguments).map(|()| Self(arguments))
    }
}

impl TryFrom<String> for RemoteTemplate {
    type Error = RemoteTemplateError;

    fn try_from(template: String) -> Result<Self, Self::Error> {
        check_template(&template).map(|()| Self(template))
    }
}

/// Checks that a mint command names a program, where the token goes, and the repository.
fn check_mint_command(arguments: &[String]) -> Result<(), MintCommandError> {
    let mentions = |placeholder: &str| arguments.iter().any(|a| a.contains(placeholder));
    let complete = arguments.first().is_some_and(|program| !program.is_empty())
        && mentions("{token_dir}")
        && (mentions("{repository}") || mentions("{name}"));
    if complete {
        Ok(())
    } else {
        Err(MintCommandError)
    }
}

/// `argument` with the placeholders of a mint command filled in.
fn fill_in(argument: &str, repository: &Repository, token_dir: &str) -> String {
    let (owner, name) = repository.as_str().split_once('/').unwrap_or_default();
    argument
        .replace("{token_dir}", token_dir)
        .replace("{repository}", repository.as_str())
        .replace("{owner}", owner)
        .replace("{name}", name)
}

/// Checks that at least one owner is trusted.
fn check_owners(owners: &[String]) -> Result<(), TrustedOwnersError> {
    if owners.is_empty() {
        Err(TrustedOwnersError)
    } else {
        Ok(())
    }
}

/// Checks that a template says which repository it is for.
fn check_template(template: &str) -> Result<(), RemoteTemplateError> {
    let names_repository = template.contains("{repository}")
        || (template.contains("{owner}") && template.contains("{name}"));
    if names_repository {
        Ok(())
    } else {
        Err(RemoteTemplateError)
    }
}

/// The login REST would give an account GraphQL calls `login` of type `type_name`: GraphQL leaves
/// the suffix off a bot.
pub(crate) fn rest_login(login: &str, type_name: Option<&str>) -> String {
    if type_name == Some("Bot") {
        format!("{login}{BOT_SUFFIX}")
    } else {
        login.to_owned()
    }
}

/// The owner part of a repository.
pub(crate) fn owner_of(repository: &Repository) -> &str {
    repository
        .as_str()
        .split_once('/')
        .map_or("", |(owner, _)| owner)
}

/// The login without GitHub's `[bot]` suffix.
fn without_bot_suffix(login: &str) -> &str {
    let stem_length = login.len().saturating_sub(BOT_SUFFIX.len());
    let has_suffix = login
        .get(stem_length..)
        .is_some_and(|end| end.eq_ignore_ascii_case(BOT_SUFFIX));
    if has_suffix {
        login.get(..stem_length).unwrap_or(login)
    } else {
        login
    }
}

/// The default of `max_payload_bytes`.
fn default_max_payload_bytes() -> usize {
    DEFAULT_MAX_PAYLOAD_BYTES
}

#[cfg(test)]
mod tests;
