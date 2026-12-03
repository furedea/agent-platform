//! What the Gateway is configured with.

use std::path::{Path, PathBuf};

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
    /// The login of the GitHub App, such as `furedea-agent[bot]`.
    pub app_login: AppLogin,
    /// The base URL of GitHub's REST and GraphQL API, such as `https://api.github.com`.
    pub github_api_url: String,
    /// Where a repository's git remote is, such as `https://github.com/{repository}.git`.
    pub git_remote_template: RemoteTemplate,
    /// The largest request the Gateway accepts, in bytes.
    #[serde(default = "default_max_payload_bytes")]
    pub max_payload_bytes: usize,
}

/// The configuration of the Gateway process: where it listens, and the core's configuration.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceConfig {
    /// The path of the Unix domain socket to listen on.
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

impl TryFrom<String> for RemoteTemplate {
    type Error = RemoteTemplateError;

    fn try_from(template: String) -> Result<Self, Self::Error> {
        check_template(&template).map(|()| Self(template))
    }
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
mod tests {
    use super::*;

    fn repository(text: &str) -> Repository {
        Repository::try_from(text.to_owned()).unwrap()
    }

    #[test]
    fn trusted_owners_compare_without_regard_to_case() {
        let owners = TrustedOwners::try_from(vec!["Furedea".to_owned()]).unwrap();

        assert!(owners.allows(&repository("furedea/agent-platform")));
        assert!(!owners.allows(&repository("mallory/agent-platform")));
        assert!(!owners.allows(&repository("furedea-evil/agent-platform")));
    }

    #[test]
    fn no_trusted_owner_is_not_a_configuration() {
        assert!(TrustedOwners::try_from(Vec::new()).is_err());
    }

    fn assert_matches_only_the_bot_form(configured: &str) {
        let app = AppLogin::new(configured);

        assert!(app.matches("furedea-agent[bot]"));
        assert!(app.matches("Furedea-Agent[bot]"));
        assert!(!app.matches("furedea-agent"));
        assert!(!app.matches("furedea"));
        assert!(!app.matches("furedea-agent-two[bot]"));
    }

    #[test]
    fn the_app_login_matches_only_the_bot_form_whichever_way_it_is_configured() {
        assert_matches_only_the_bot_form("furedea-agent[bot]");
        assert_matches_only_the_bot_form("Furedea-Agent[Bot]");
        assert_matches_only_the_bot_form("furedea-agent");
    }

    #[test]
    fn a_graphql_bot_gets_the_suffix_and_a_user_does_not() {
        assert_eq!(
            rest_login("furedea-agent", Some("Bot")),
            "furedea-agent[bot]"
        );
        assert_eq!(rest_login("furedea-agent", Some("User")), "furedea-agent");
        assert_eq!(rest_login("furedea-agent", None), "furedea-agent");
    }

    #[test]
    fn the_remote_template_fills_in_the_repository() {
        let by_repository = RemoteTemplate::try_from("https://x/{repository}.git".to_owned());
        let by_parts = RemoteTemplate::try_from("/srv/{owner}/{name}.git".to_owned());
        let repo = repository("furedea/agent-platform");

        assert_eq!(
            by_repository.unwrap().url_for(&repo),
            "https://x/furedea/agent-platform.git"
        );
        assert_eq!(
            by_parts.unwrap().url_for(&repo),
            "/srv/furedea/agent-platform.git"
        );
        assert!(RemoteTemplate::try_from("https://x/fixed.git".to_owned()).is_err());
    }
}
