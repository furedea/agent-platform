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
    /// How a push that changes workflow files is carried out once the owner approves it. Without
    /// it, such a push goes to GitHub with the write token like any other, and GitHub refuses it
    /// unless that token has `workflows` write.
    #[serde(default)]
    pub step_up: Option<StepUpConfig>,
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
#[serde(deny_unknown_fields, try_from = "ServiceFields")]
pub struct ServiceConfig {
    /// The path of the agents' Unix domain socket.
    pub socket_path: PathBuf,
    /// The path of the owner's Unix domain socket, for decisions on step-up approvals. It must
    /// be out of the agents' reach; the Gateway makes it readable and writable by its user only.
    pub admin_socket_path: Option<PathBuf>,
    /// The core's configuration.
    pub gateway: GatewayConfig,
}

/// The fields of a [`ServiceConfig`] before they are checked together.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ServiceFields {
    socket_path: PathBuf,
    #[serde(default)]
    admin_socket_path: Option<PathBuf>,
    gateway: GatewayConfig,
}

/// Why the fields do not form a [`ServiceConfig`].
#[derive(Debug, thiserror::Error)]
pub enum ServiceConfigError {
    /// Step-up approval is configured, but nothing would let the owner decide.
    #[error("gateway.step_up needs admin_socket_path, where the owner approves")]
    StepUpWithoutAdminSocket,
    /// The admin socket is the agents' socket.
    #[error("admin_socket_path must differ from socket_path")]
    SharedSocket,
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

impl TryFrom<ServiceFields> for ServiceConfig {
    type Error = ServiceConfigError;

    fn try_from(fields: ServiceFields) -> Result<Self, Self::Error> {
        check_sockets(&fields).map(|()| Self {
            socket_path: fields.socket_path,
            admin_socket_path: fields.admin_socket_path,
            gateway: fields.gateway,
        })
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

/// Checks that the owner has a socket to approve on when step-up is configured, apart from the
/// agents' socket.
fn check_sockets(fields: &ServiceFields) -> Result<(), ServiceConfigError> {
    match &fields.admin_socket_path {
        None if fields.gateway.step_up.is_some() => {
            Err(ServiceConfigError::StepUpWithoutAdminSocket)
        }
        Some(admin) if *admin == fields.socket_path => Err(ServiceConfigError::SharedSocket),
        None | Some(_) => Ok(()),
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
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn repository(text: &str) -> Repository {
        Repository::try_from(text.to_owned()).unwrap()
    }

    fn account_name() -> impl Strategy<Value = String> {
        "[A-Za-z0-9][A-Za-z0-9-]{0,11}"
    }

    fn repo_name() -> impl Strategy<Value = String> {
        "[A-Za-z0-9_][A-Za-z0-9._-]{0,15}"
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

    fn service(admin_socket: Option<&str>, step_up: bool) -> Result<ServiceConfig, String> {
        let mut gateway = serde_json::json!({
            "token_path": "/t", "state_dir": "/s", "mirrors_dir": "/m", "audit_log_path": "/a",
            "trusted_owners": ["furedea"], "app_login": "furedea-agent",
            "github_api_url": "https://api.github.com",
            "git_remote_template": "https://github.com/{repository}.git",
        });
        let mint =
            serde_json::json!({ "mint_command": ["/bin/mint", "{repository}", "{token_dir}"] });
        gateway["step_up"] = serde_json::json!(step_up.then_some(mint));
        let config = serde_json::json!({
            "socket_path": "/run/sock",
            "admin_socket_path": admin_socket,
            "gateway": gateway,
        });
        serde_json::from_value(config).map_err(|error| error.to_string())
    }

    #[test]
    fn step_up_needs_an_admin_socket_apart_from_the_agents_socket() {
        assert!(service(None, false).is_ok());
        assert!(service(Some("/gateway/admin.sock"), true).is_ok());
        assert!(
            service(None, true)
                .unwrap_err()
                .contains("admin_socket_path")
        );
        assert!(
            service(Some("/run/sock"), true)
                .unwrap_err()
                .contains("differ")
        );
    }

    #[test]
    fn the_mint_command_fills_in_the_repository_and_the_token_directory() {
        let command = MintCommand::try_from(vec![
            "/bin/mint".to_owned(),
            "--repository".to_owned(),
            "{name}".to_owned(),
            "{token_dir}".to_owned(),
            "{repository}".to_owned(),
        ])
        .unwrap();

        assert_eq!(
            command.for_push(&repository("furedea/agent-platform"), Path::new("/t/1")),
            [
                "/bin/mint",
                "--repository",
                "agent-platform",
                "/t/1",
                "furedea/agent-platform"
            ]
        );
    }

    /// A complete mint command without the argument `dropped`.
    fn mint_without(dropped: &str) -> Result<MintCommand, MintCommandError> {
        let arguments = ["/bin/mint", "{repository}", "{token_dir}"]
            .into_iter()
            .filter(|argument| *argument != dropped)
            .map(str::to_owned)
            .collect::<Vec<_>>();
        MintCommand::try_from(arguments)
    }

    #[test]
    fn a_mint_command_that_cannot_scope_the_token_or_say_where_it_goes_is_not_a_configuration() {
        let without = mint_without;

        assert!(without("").is_ok());
        assert!(without("{repository}").is_err());
        assert!(without("{token_dir}").is_err());
        assert!(MintCommand::try_from(Vec::new()).is_err());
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

    proptest! {
        #[test]
        fn owner_allowlist_accepts_exactly_the_trusted_owners_ignoring_ascii_case(
            trusted in proptest::collection::vec(account_name(), 1..=5),
            owner in account_name(),
            name in repo_name(),
        ) {
            let owners = TrustedOwners::try_from(trusted.clone()).unwrap();
            let repo = repository(&format!("{owner}/{name}"));
            let expected = trusted
                .iter()
                .any(|trusted_owner| trusted_owner.eq_ignore_ascii_case(&owner));

            prop_assert_eq!(owners.allows(&repo), expected);
        }

        #[test]
        fn an_owner_not_in_the_allowlist_is_always_denied(
            trusted in proptest::collection::vec(account_name(), 1..=5),
            owner in account_name(),
            name in repo_name(),
        ) {
            prop_assume!(
                !trusted
                    .iter()
                    .any(|trusted_owner| trusted_owner.eq_ignore_ascii_case(&owner))
            );
            let owners = TrustedOwners::try_from(trusted).unwrap();
            let repo = repository(&format!("{owner}/{name}"));

            prop_assert!(!owners.allows(&repo));
        }
    }
}

#[cfg(kani)]
mod kani_proofs {
    use super::*;

    #[kani::proof]
    fn an_owner_not_in_the_allowlist_is_always_denied() {
        let trusted: [u8; 4] = kani::any();
        let other: [u8; 4] = kani::any();
        kani::assume(trusted.iter().all(|byte| byte.is_ascii_lowercase()));
        kani::assume(other.iter().all(|byte| byte.is_ascii_lowercase()));
        let trusted_owner = String::from_utf8(trusted.to_vec()).unwrap_or_default();
        let other_owner = String::from_utf8(other.to_vec()).unwrap_or_default();
        kani::assume(!trusted_owner.eq_ignore_ascii_case(&other_owner));

        if let Ok(owners) = TrustedOwners::try_from(vec![trusted_owner])
            && let Ok(repo) = Repository::try_from(format!("{other_owner}/repo"))
        {
            assert!(!owners.allows(&repo));
        }
    }
}
