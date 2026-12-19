//! The configuration commands run offline.
#![cfg(test)]

use serde_json::{Value, json};
use std::process::Command;

#[test]
fn configuration_errors_are_usage_errors_and_never_print_input() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("auto_merge.json");
    let run = |cmd: &str| {
        Command::new(env!("CARGO_BIN_EXE_gh-auto-merge"))
            .args(["config", cmd, "--config"])
            .arg(&path)
            .env_remove("GITHUB_TOKEN")
            .output()
            .unwrap()
    };
    std::fs::write(&path, r#"{"enabled":true,"secret":"sensitive"}"#).unwrap();
    let bad = run("validate");
    assert_eq!(bad.status.code(), Some(2));
    assert!(bad.stdout.is_empty());
    assert!(!String::from_utf8_lossy(&bad.stderr).contains("sensitive"));
    std::fs::write(path.as_path(), "{}").unwrap();
    assert!(run("validate").status.success());
    let shown: Value = serde_json::from_slice(&run("show").stdout).unwrap();
    assert_eq!(
        shown,
        json!({"enabled":false,"allowed_pr_types":[],"blocked_labels":[],"required_labels":[],"blocked_repositories":[],"blocked_paths":[]})
    );
    let schema = Command::new(env!("CARGO_BIN_EXE_gh-auto-merge"))
        .args(["config", "schema"])
        .output()
        .unwrap();
    let value: Value = serde_json::from_slice(&schema.stdout).unwrap();
    assert_eq!(value["additionalProperties"], false);
    assert_eq!(
        value["then"]["properties"]["allowed_pr_types"]["minItems"],
        1
    );
}
