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

#[test]
fn shared_policy_is_opt_in_and_rejects_ambiguous_configuration() {
    let parse = |s: &str| serde_json::from_str::<AutoMergeConfig>(s);
    assert!(parse(r#"{"enabled":true,"allowed_pr_types":["docs"]}"#).is_ok());
    assert!(parse("{}").is_ok());
    for invalid in [
        r#"{"required_labels":[" "]}"#,
        r#"{"blocked_labels":["a\nb"]}"#,
        r#"{"allow":["docs"]}"#,
        r#"{"level":"L0"}"#,
        r#"{"update_branch":false}"#,
        r#"{"enabled":true}"#,
        r#"{"enabled":true,"allowed_pr_types":[]}"#,
        r#"{"enabled":true,"enabled":false}"#,
        r#"{"allowed_pr_types":["feat"]}"#,
        r#"{"allowed_pr_types":["docs","docs"]}"#,
        r#"{"required_labels":["a","A"]}"#,
        r#"{"blocked_labels":["b","b"]}"#,
        r#"{"blocked_repositories":["a/b","A/B"]}"#,
        r#"{"blocked_repositories":["a/.."]}"#,
        r#"{"blocked_repositories":["a/b/c"]}"#,
        r#"{"blocked_paths":["foo","foo"]}"#,
        r#"{"blocked_paths":["../x"]}"#,
        r#"{"blocked_paths":["[invalid"]}"#,
        r#"{"blocked_paths":["!safe"]}"#,
    ] {
        assert!(parse(invalid).is_err(), "{invalid}");
    }
}

fn service_config() -> serde_json::Value {
    serde_json::json!({
        "socket_path": "/run/sock",
        "gateway": {
            "token_path": "/private/token", "state_dir": "/s", "mirrors_dir": "/m", "audit_log_path": "/a",
            "trusted_owners": ["furedea"], "app_login": "furedea-agent",
            "github_api_url": "https://private.example/api",
            "git_remote_template": "https://private.example/{repository}.git",
            "step_up": {"mint_command": ["/bin/mint", "private-arg", "{repository}", "{token_dir}"]}
        }
    })
}

#[test]
fn public_settings_show_the_default_limit_but_hide_credentials_and_issuer_arguments() {
    let config: ServiceConfig = serde_json::from_value(service_config()).unwrap();
    let shown = config.redacted();
    let gateway = &shown["gateway"];

    assert_eq!(gateway["max_payload_bytes"], 32 * 1024 * 1024);
    assert_eq!(gateway["app_login"], "furedea-agent");
    for field in [
        "token_path",
        "github_api_url",
        "git_remote_template",
        "step_up",
    ] {
        assert_eq!(gateway[field], "<redacted>", "{field}");
    }
    assert!(!shown.to_string().contains("private"));
}

#[test]
fn the_bundle_limit_uses_only_complete_base64_quartets() {
    let config: ServiceConfig = serde_json::from_value(service_config()).unwrap();
    let mut gateway = config.gateway;
    for (payload, bundle) in [(0, 0), (3, 0), (4, 3), (7, 3), (8, 6)] {
        gateway.max_payload_bytes = payload;
        assert_eq!(gateway.max_bundle_bytes(), bundle, "payload: {payload}");
    }
}

#[test]
fn a_step_up_issuer_needs_only_the_agent_socket_and_rejects_retired_fields() {
    let mut config = service_config();
    assert!(serde_json::from_value::<ServiceConfig>(config.clone()).is_ok());
    let mut legacy = config.clone();
    legacy["admin_socket_path"] = serde_json::json!("/admin.sock");
    assert!(serde_json::from_value::<ServiceConfig>(legacy).is_err());
    for mode in ["inline", "admin"] {
        config["gateway"]["step_up"]["mode"] = serde_json::json!(mode);
        assert!(serde_json::from_value::<ServiceConfig>(config.clone()).is_err());
    }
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
    for path in ["fixed", "{owner}", "{name}"] {
        assert!(
            RemoteTemplate::try_from(format!("https://x/{path}.git")).is_err(),
            "{path}"
        );
    }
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
