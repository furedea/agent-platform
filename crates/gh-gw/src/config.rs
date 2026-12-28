//! Local configuration introspection, independent of the Gateway socket.

use std::path::{Path, PathBuf};

use clap::Subcommand;
use github_gateway::{AutoMergeConfig, ServiceConfig};
use serde_json::{Value, json};

use crate::app::{Report, Status};
use crate::failure::Failure;

#[derive(Debug, Subcommand)]
pub(crate) enum ConfigCommand {
    /// Show effective settings with secrets redacted.
    Show {
        #[arg(long)]
        config: Option<PathBuf>,
    },
    /// Validate a policy or service configuration.
    Validate {
        #[arg(long)]
        config: Option<PathBuf>,
    },
    /// Print the auto-merge schema or the named service file's schema.
    Schema {
        #[arg(long)]
        config: Option<PathBuf>,
    },
}

pub(crate) fn report(command: ConfigCommand, dir: &Path, compact: bool) -> Result<Report, Failure> {
    let value = match command {
        ConfigCommand::Show { config } => load(dir, config)?,
        ConfigCommand::Validate { config } => {
            load(dir, config)?;
            json!({"valid":true})
        }
        ConfigCommand::Schema { config } => schema(config.as_deref()),
    };
    let stdout = if compact {
        format!("{value}\n")
    } else {
        format!("{value:#}\n")
    };
    Ok(Report {
        status: Status::Success,
        stdout,
        stderr: String::new(),
    })
}

fn config_home() -> Result<PathBuf, Failure> {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from)
        && xdg.is_absolute()
    {
        return Ok(xdg);
    }
    let home = std::env::var_os("HOME")
        .ok_or_else(|| Failure::usage("set XDG_CONFIG_HOME, HOME, or pass --config"))?;
    Ok(PathBuf::from(home).join(".config"))
}

fn default_path() -> Result<PathBuf, Failure> {
    let root = config_home()?.join("agent-platform");
    let policy = root.join("auto_merge.json");
    if policy.exists() {
        Ok(policy)
    } else {
        Ok(root.join("github_gateway.json"))
    }
}

fn service_file(path: &Path) -> bool {
    matches!(
        path.file_name().and_then(|name| name.to_str()),
        Some("github_gateway.json" | "github-gateway.json")
    )
}

fn load(dir: &Path, path: Option<PathBuf>) -> Result<Value, Failure> {
    let path = path.map_or_else(default_path, |path| Ok(dir.join(path)))?;
    let bytes = std::fs::read(&path).map_err(|_| Failure::usage("cannot read configuration"))?;
    if !service_file(&path)
        && let Ok(policy) = serde_json::from_slice::<AutoMergeConfig>(&bytes)
    {
        return Ok(json!(policy));
    }
    if path
        .file_name()
        .is_some_and(|name| name == "auto_merge.json")
    {
        return Err(Failure::usage("invalid auto-merge policy"));
    }
    serde_json::from_slice::<ServiceConfig>(&bytes)
        .map(|service| service.redacted())
        .map_err(|_| Failure::usage("invalid policy or Gateway configuration"))
}

fn schema(path: Option<&Path>) -> Value {
    if !path.is_some_and(service_file) {
        return AutoMergeConfig::schema();
    }
    let string = json!({"type":"string"});
    json!({
        "$schema":"https://json-schema.org/draft/2020-12/schema",
        "type":"object","additionalProperties":false,"required":["socket_path","gateway"],
        "properties":{"socket_path":string,"gateway":{
            "type":"object","additionalProperties":false,
            "required":["trusted_owners","app_login","token_path","state_dir","mirrors_dir","audit_log_path","github_api_url","git_remote_template"],
            "properties":{
                "trusted_owners":{"type":"array","items":string,"minItems":1},
                "app_login":string,"token_path":string,"state_dir":string,"mirrors_dir":string,
                "audit_log_path":string,"github_api_url":string,"git_remote_template":string,
                "max_payload_bytes":{"type":"integer","minimum":0},
                "step_up":{"type":["object","null"],"additionalProperties":false,"required":["mint_command"],"properties":{"mint_command":{"type":"array","items":string,"minItems":1}}},
                "auto_merge":AutoMergeConfig::schema()
            }
        }}
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_gateway_file_names_select_the_service_schema() {
        let policy = AutoMergeConfig::schema();
        assert_eq!(schema(None), policy);
        let named = |file: &str| schema(Some(Path::new(file)));
        assert_eq!(named("auto_merge.json"), policy);
        assert_eq!(named("github_gateway.json/policy.json"), policy);

        let service = named("dir/github_gateway.json");
        assert_eq!(named("github-gateway.json"), service);
        assert_eq!(service["properties"]["socket_path"]["type"], "string");
        assert_eq!(
            service["properties"]["gateway"]["properties"]["auto_merge"],
            policy
        );
    }
}
