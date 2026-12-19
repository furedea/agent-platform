//! Trusted auto-merge settings shared by the Gateway and the standalone runner.

use std::collections::BTreeSet;

use github_gateway_protocol::{AutoMergeKind, Repository};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::glob::{Glob, MAX_PATTERN_BYTES};

const MAX_BLOCKED_PATHS: usize = 64;

/// Hard-coded size limits for every kind except `docs`.
pub(crate) const FLOOR_LIMITS: Limits = Limits {
    changed_lines: 300,
    changed_files: 15,
    deleted_files: 3,
};

/// Stricter hard-coded size limits for `docs` pull requests.
pub(crate) const DOCS_LIMITS: Limits = Limits {
    changed_lines: 100,
    changed_files: 5,
    deleted_files: 0,
};

/// Hard-coded change-size limits for one auto-merge kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Limits {
    /// Maximum added + deleted lines excluding lockfiles.
    pub(crate) changed_lines: u32,
    /// Maximum changed files.
    pub(crate) changed_files: u32,
    /// Maximum deleted files.
    pub(crate) deleted_files: u32,
}

impl Limits {
    /// The fixed limits for `kind`.
    pub(crate) const fn for_kind(kind: AutoMergeKind) -> Self {
        match kind {
            AutoMergeKind::Docs => DOCS_LIMITS,
            AutoMergeKind::Test | AutoMergeKind::Refactor | AutoMergeKind::Renovate => FLOOR_LIMITS,
        }
    }
}

/// The validated contents of `auto_merge.json`. An omitted setting never enables a merge.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(try_from = "Settings")]
pub struct Policy(Settings);

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    enabled: bool,
    allowed_pr_types: Vec<AutoMergeKind>,
    required_labels: Vec<String>,
    blocked_labels: Vec<String>,
    blocked_repositories: Vec<Repository>,
    blocked_paths: Vec<Glob>,
}

impl TryFrom<Settings> for Policy {
    type Error = &'static str;

    fn try_from(settings: Settings) -> Result<Self, Self::Error> {
        validate(&settings)?;
        Ok(Self(settings))
    }
}

fn validate(settings: &Settings) -> Result<(), &'static str> {
    let kinds = &settings.allowed_pr_types;
    if settings.enabled && kinds.is_empty() {
        return Err("enabled requires non-empty allowed_pr_types");
    }
    if settings.blocked_paths.len() > MAX_BLOCKED_PATHS {
        return Err("too many blocked_paths");
    }
    validate_labels(&settings.required_labels)?;
    validate_labels(&settings.blocked_labels)?;
    unique(kinds.iter())?;
    unique(settings.blocked_paths.iter())?;
    unique(
        settings
            .blocked_repositories
            .iter()
            .map(|repo| repo.as_str().to_ascii_lowercase()),
    )?;
    Ok(())
}

fn unique<T: Ord>(items: impl IntoIterator<Item = T>) -> Result<(), &'static str> {
    let mut seen = BTreeSet::new();
    if items.into_iter().any(|item| !seen.insert(item)) {
        return Err("duplicate policy entry");
    }
    Ok(())
}

fn validate_labels(labels: &[String]) -> Result<(), &'static str> {
    if labels
        .iter()
        .any(|label| label.trim().is_empty() || label.chars().any(char::is_control))
    {
        return Err("invalid label");
    }
    unique(labels.iter().map(|label| label.to_lowercase()))
}

impl Policy {
    pub(crate) fn enabled(&self) -> bool {
        self.0.enabled
    }

    pub(crate) fn allows(&self, kind: AutoMergeKind) -> bool {
        self.0.allowed_pr_types.contains(&kind)
    }

    pub(crate) fn blocked_paths(&self) -> &[Glob] {
        &self.0.blocked_paths
    }

    pub(crate) fn exclusion(&self, repository: &str, labels: &[String]) -> Option<&'static str> {
        exclusion(&self.0, repository, labels)
    }

    /// JSON Schema for both the standalone file and `gateway.auto_merge`.
    #[must_use]
    pub fn schema() -> Value {
        let array =
            |items: Value| json!({"type":"array","items":items,"uniqueItems":true,"default":[]});
        let labels =
            array(json!({"type":"string","pattern":r"^(?!.*[\u0000-\u001f\u007f-\u009f]).*\S"}));
        let paths = json!({"type":"string","minLength":1,"maxLength":MAX_PATTERN_BYTES,
            "pattern":r"^(?![!/])(?!.*(?:^|/)\.{1,2}(?:/|$))(?!.*//)(?!.*\/$)[^\\\[\]{}\u0000-\u001f\u007f-\u009f]+$"});
        json!({
            "$schema":"https://json-schema.org/draft/2020-12/schema",
            "type":"object","additionalProperties":false,
            "properties":{
                "enabled":{"type":"boolean","default":false},
                "allowed_pr_types":array(json!({"enum":[AutoMergeKind::Docs, AutoMergeKind::Test, AutoMergeKind::Refactor, AutoMergeKind::Renovate]})),
                "required_labels":labels,"blocked_labels":labels,
                "blocked_repositories":array(json!({"type":"string","pattern":r"^[a-zA-Z0-9][a-zA-Z0-9-]{0,38}/(?!\.{1,2}$)[a-zA-Z0-9_.-]{1,100}$"})),
                "blocked_paths":{"type":"array","items":paths,"maxItems":MAX_BLOCKED_PATHS,"default":[],"uniqueItems":true}
            },
            "if":{"required":["enabled"],"properties":{"enabled":{"const":true}}},
            "then":{"required":["allowed_pr_types"],"properties":{"allowed_pr_types":{"minItems":1}}}
        })
    }
}

fn exclusion(settings: &Settings, repository: &str, labels: &[String]) -> Option<&'static str> {
    if !settings.enabled {
        return Some("auto-merge is disabled");
    }
    if settings
        .blocked_repositories
        .iter()
        .any(|r| r.as_str().eq_ignore_ascii_case(repository))
    {
        return Some("repository is blocked");
    }
    let names: BTreeSet<_> = labels.iter().map(|s| s.to_lowercase()).collect();
    if settings
        .blocked_labels
        .iter()
        .any(|label| names.contains(&label.to_lowercase()))
    {
        return Some("a blocked label is present");
    }
    if !settings
        .required_labels
        .iter()
        .all(|label| names.contains(&label.to_lowercase()))
    {
        return Some("a required label is missing");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn defaults_disable_all_kinds_and_omit_no_keys() {
        let policy: Policy = serde_json::from_str("{}").unwrap();
        let defaults = json!({"enabled":false,"allowed_pr_types":[],"required_labels":[],
            "blocked_labels":[],"blocked_repositories":[],"blocked_paths":[]});
        assert_eq!(serde_json::to_value(&policy).unwrap(), defaults);
        let schema = Policy::schema();
        assert!(
            defaults
                .as_object()
                .unwrap()
                .iter()
                .all(|(key, value)| &schema["properties"][key]["default"] == value)
        );
        assert!(!policy.enabled());
        assert!(policy.exclusion("o/r", &[]).is_some());
    }

    #[test]
    fn path_limit_is_inclusive() {
        let paths: Vec<_> = (0..64).map(|i| format!("path{i}")).collect();
        assert!(serde_json::from_value::<Policy>(json!({"blocked_paths":paths})).is_ok());
        let mut too_many = paths;
        too_many.push("other".to_owned());
        assert!(serde_json::from_value::<Policy>(json!({"blocked_paths":too_many})).is_err());
    }

    proptest! {
        #[test]
        fn required_labels_are_conjunctive_and_blocks_win(name in "[a-z]{1,12}") {
            let config = json!({"enabled":true,"allowed_pr_types":["docs"],
                "blocked_paths":["docs/**"],"required_labels":["one",format!("two-{name}")],
                "blocked_labels":[format!("stop-{name}")],
                "blocked_repositories":[format!("org/{name}")]});
            let policy: Policy = serde_json::from_value(config.clone()).unwrap();
            prop_assert!(policy.enabled());
            prop_assert_eq!(serde_json::to_value(&policy).unwrap(),config);
            let mut labels = vec!["ONE".to_owned()];
            prop_assert!(policy.exclusion("another/r",&labels).is_some());
            labels.push(format!("TWO-{name}"));
            prop_assert_eq!(policy.exclusion("another/r",&labels),None);
            let repository = format!("Org/{}",name.to_uppercase());
            prop_assert!(policy.exclusion(&repository,&labels).is_some());
            labels.push(format!("Stop-{name}"));
            prop_assert!(policy.exclusion("another/r",&labels).is_some());
        }

        #[test]
        fn unknown_fields_fail_closed(key in "unknown_[a-z]+") {
            prop_assert!(serde_json::from_value::<Policy>(json!({(key):false})).is_err(), "unexpected key accepted");
        }
    }
}
