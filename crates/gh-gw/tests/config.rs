//! Local configuration never requires a running Gateway.
#![cfg(test)]

use serde_json::{Value, json};
use std::process::Command;

#[test]
fn gateway_config_uses_effective_defaults_and_hides_credentials() {
    let dir = tempfile::tempdir().unwrap();
    let config = json!({"socket_path":"/run/sock","gateway":{
        "trusted_owners":["org"],"app_login":"app","github_api_url":"https://api.github.com",
        "git_remote_template":"https://github.com/{repository}.git","token_path":"/secret/token",
        "audit_log_path":"/audit","mirrors_dir":"/mirrors","state_dir":"/state",
        "step_up":{"mint_command":["mint","secret","{token_dir}","{repository}"]},
        "auto_merge":{"allowed_pr_types":["docs"]}
    }});
    let path = dir.path().join("github_gateway.json");
    std::fs::write(&path, config.to_string()).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_gh-gw"))
        .args(["config", "show", "--json", "--config"])
        .arg(&path)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(!String::from_utf8_lossy(&out.stdout).contains("secret"));
    let shown: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(shown["gateway"]["auto_merge"]["enabled"], false);
    assert_eq!(
        shown["gateway"]["auto_merge"]["allowed_pr_types"],
        json!(["docs"])
    );
    assert_eq!(shown["gateway"]["max_payload_bytes"], 33_554_432);
    let policy_path = dir.path().join("auto_merge.json");
    std::fs::copy(&path, &policy_path).unwrap();
    let invalid = Command::new(env!("CARGO_BIN_EXE_gh-gw"))
        .args(["config", "validate", "--config"])
        .arg(policy_path)
        .output()
        .unwrap();
    assert_eq!(invalid.status.code(), Some(2));
}

#[test]
fn local_policy_is_validated_without_a_socket() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join(".config/agent-platform");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("auto_merge.json");
    std::fs::write(&path, r#"{"enabled":true}"#).unwrap();
    let run = |command: &str| {
        Command::new(env!("CARGO_BIN_EXE_gh-gw"))
            .args(["config", command])
            .env("HOME", home.path())
            .env_remove("XDG_CONFIG_HOME")
            .output()
            .unwrap()
    };
    assert_eq!(run("validate").status.code(), Some(2));
    std::fs::write(path, "{}").unwrap();
    assert!(run("validate").status.success());
    let show: Value = serde_json::from_slice(&run("show").stdout).unwrap();
    assert_eq!(show["blocked_paths"], json!([]));
    let schema: Value = serde_json::from_slice(&run("schema").stdout).unwrap();
    assert_eq!(schema["additionalProperties"], false);
}

#[test]
fn xdg_config_home_takes_precedence_over_home_when_absolute() {
    let home = tempfile::tempdir().unwrap();
    let xdg = tempfile::tempdir().unwrap();
    let home_dir = home.path().join(".config/agent-platform");
    let xdg_dir = xdg.path().join("agent-platform");
    std::fs::create_dir_all(&home_dir).unwrap();
    std::fs::create_dir_all(&xdg_dir).unwrap();
    std::fs::write(
        home_dir.join("auto_merge.json"),
        r#"{"blocked_labels":["from-home"]}"#,
    )
    .unwrap();
    std::fs::write(
        xdg_dir.join("auto_merge.json"),
        r#"{"blocked_labels":["from-xdg"]}"#,
    )
    .unwrap();

    let from_xdg = Command::new(env!("CARGO_BIN_EXE_gh-gw"))
        .args(["config", "show", "--json"])
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", xdg.path())
        .output()
        .unwrap();
    assert!(from_xdg.status.success(), "{from_xdg:?}");
    let shown: Value = serde_json::from_slice(&from_xdg.stdout).unwrap();
    assert_eq!(shown["blocked_labels"], json!(["from-xdg"]));

    let relative_xdg = Command::new(env!("CARGO_BIN_EXE_gh-gw"))
        .args(["config", "show", "--json"])
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", "relative/config")
        .output()
        .unwrap();
    assert!(relative_xdg.status.success(), "{relative_xdg:?}");
    let fallback: Value = serde_json::from_slice(&relative_xdg.stdout).unwrap();
    assert_eq!(fallback["blocked_labels"], json!(["from-home"]));
}
