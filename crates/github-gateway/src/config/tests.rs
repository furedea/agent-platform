//! Tests for the Gateway configuration.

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
    let mint = serde_json::json!({ "mint_command": ["/bin/mint", "{repository}", "{token_dir}"] });
    gateway["step_up"] = serde_json::json!(step_up.then_some(mint));
    let config = serde_json::json!({
        "socket_path": "/run/sock",
        "admin_socket_path": admin_socket,
        "gateway": gateway,
    });
    serde_json::from_value(config).map_err(|error| error.to_string())
}

#[test]
fn step_up_mode_defaults_to_admin_and_accepts_inline_and_admin() {
    let mint = serde_json::json!(["/bin/mint", "{repository}", "{token_dir}"]);
    let omitted: StepUpConfig =
        serde_json::from_value(serde_json::json!({ "mint_command": mint })).unwrap();
    let inline: StepUpConfig =
        serde_json::from_value(serde_json::json!({ "mint_command": mint, "mode": "inline" }))
            .unwrap();
    let admin: StepUpConfig =
        serde_json::from_value(serde_json::json!({ "mint_command": mint, "mode": "admin" }))
            .unwrap();
    let invalid = serde_json::from_value::<StepUpConfig>(
        serde_json::json!({ "mint_command": mint, "mode": "automatic" }),
    );

    assert_eq!(omitted.mode, StepUpMode::Admin);
    assert_eq!(inline.mode, StepUpMode::Inline);
    assert_eq!(admin.mode, StepUpMode::Admin);
    assert!(invalid.is_err());
}

#[test]
fn auto_merge_allow_defaults_to_docs_and_accepts_explicit_kinds() {
    let default: AutoMergeConfig = serde_json::from_value(serde_json::json!({})).unwrap();
    assert_eq!(default.allow, vec![AutoMergeKind::Docs]);
    assert_eq!(default.serialization_wait_seconds, 120);

    let explicit: AutoMergeConfig = serde_json::from_value(serde_json::json!({
        "allow": ["docs", "refactor"],
        "serialization_wait_seconds": 5,
    }))
    .unwrap();
    assert_eq!(
        explicit.allow,
        vec![AutoMergeKind::Docs, AutoMergeKind::Refactor]
    );
    assert_eq!(explicit.serialization_wait_seconds, 5);
    assert!(
        serde_json::from_value::<AutoMergeConfig>(serde_json::json!({ "max_level": "L1" }))
            .is_err()
    );
}

#[test]
fn inline_step_up_does_not_need_an_admin_socket() {
    let mut gateway = serde_json::json!({
        "token_path": "/t", "state_dir": "/s", "mirrors_dir": "/m", "audit_log_path": "/a",
        "trusted_owners": ["furedea"], "app_login": "furedea-agent",
        "github_api_url": "https://api.github.com",
        "git_remote_template": "https://github.com/{repository}.git",
        "step_up": {
            "mint_command": ["/bin/mint", "{repository}", "{token_dir}"],
            "mode": "inline"
        },
    });
    let config = serde_json::json!({
        "socket_path": "/run/sock",
        "admin_socket_path": null,
        "gateway": gateway,
    });

    assert!(serde_json::from_value::<ServiceConfig>(config).is_ok());

    gateway["step_up"]["mode"] = serde_json::json!("admin");
    let config = serde_json::json!({
        "socket_path": "/run/sock",
        "admin_socket_path": null,
        "gateway": gateway,
    });
    assert!(serde_json::from_value::<ServiceConfig>(config).is_err());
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
