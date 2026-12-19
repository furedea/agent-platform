//! Repository auto-merge policy (`.github/auto_merge.json`), read from the base commit.
//!
//! Policy may only narrow the hard-coded floors by listing the kinds it allows and adding
//! `extra_blocked_paths`; an empty or duplicate `allow` list fails parsing (fail-closed).

use std::collections::BTreeSet;

use github_gateway_protocol::AutoMergeKind;
use serde::Deserialize;

use super::glob::{Glob, GlobError};

/// The repository-relative path where a repository declares its auto-merge policy.
pub(crate) const POLICY_PATH: &str = ".github/auto_merge.json";
/// Maximum number of `extra_blocked_paths` entries a policy may declare.
pub(crate) const MAX_EXTRA_BLOCKED_PATHS: usize = 64;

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

/// Supported schema identifiers for `.github/auto_merge.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub(crate) enum PolicySchema {
    /// Version 1 of the auto-merge policy schema.
    #[serde(rename = "agent-platform/auto-merge-policy/v1")]
    V1,
}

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

/// Validated repository auto-merge policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Policy {
    /// Kinds the repository explicitly allows (empty is invalid).
    pub(crate) allow: Vec<AutoMergeKind>,
    /// Additional repository-specific glob patterns that always block auto-merge.
    pub(crate) extra_blocked_paths: Vec<Glob>,
}

/// The result of reading `.github/auto_merge.json` from the base commit.
#[derive(Debug)]
pub(crate) enum PolicyLoad {
    /// The policy file does not exist at the base commit.
    Missing,
    /// The policy file exists but could not be decoded or failed validation.
    Invalid(String),
    /// The validated repository policy.
    Loaded(Policy),
}

/// Why `.github/auto_merge.json` failed validation.
#[derive(Debug, thiserror::Error)]
pub(crate) enum PolicyError {
    /// The JSON failed to parse or contained an unknown field or schema version.
    #[error("invalid auto-merge policy JSON: {0}")]
    Json(#[from] serde_json::Error),
    /// The `allow` list declared no kinds.
    #[error("auto-merge policy allow list must not be empty")]
    EmptyAllow,
    /// The `allow` list repeated a kind.
    #[error("auto-merge policy allow list repeats `{0}`")]
    DuplicateAllow(&'static str),
    /// Too many entries in `extra_blocked_paths`.
    #[error("policy declares {count} extra_blocked_paths; maximum is {MAX_EXTRA_BLOCKED_PATHS}")]
    TooManyBlockedPaths {
        /// The declared entry count.
        count: usize,
    },
    /// An entry in `extra_blocked_paths` is not a valid glob.
    #[error("invalid extra_blocked_paths entry: {0}")]
    InvalidGlob(#[from] GlobError),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPolicy {
    #[expect(
        dead_code,
        reason = "deserialization enforces the exact schema identifier"
    )]
    schema: PolicySchema,
    allow: Vec<AutoMergeKind>,
    #[serde(default)]
    extra_blocked_paths: Vec<String>,
}

impl Policy {
    /// Parses and validates `.github/auto_merge.json` bytes.
    pub(crate) fn parse_json(bytes: &[u8]) -> Result<Self, PolicyError> {
        parse_policy_json(bytes)
    }

    /// Whether the repository policy includes `kind`.
    pub(crate) fn allows(&self, kind: AutoMergeKind) -> bool {
        self.allow.contains(&kind)
    }
}

fn parse_policy_json(bytes: &[u8]) -> Result<Policy, PolicyError> {
    let raw: RawPolicy = serde_json::from_slice(bytes)?;
    validate_allow(&raw.allow)?;
    if raw.extra_blocked_paths.len() > MAX_EXTRA_BLOCKED_PATHS {
        return Err(PolicyError::TooManyBlockedPaths {
            count: raw.extra_blocked_paths.len(),
        });
    }
    let extra_blocked_paths = raw
        .extra_blocked_paths
        .into_iter()
        .map(Glob::parse)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Policy {
        allow: raw.allow,
        extra_blocked_paths,
    })
}

fn validate_allow(allow: &[AutoMergeKind]) -> Result<(), PolicyError> {
    if allow.is_empty() {
        return Err(PolicyError::EmptyAllow);
    }
    let mut seen = BTreeSet::new();
    if let Some(kind) = allow.iter().copied().find(|kind| !seen.insert(*kind)) {
        return Err(PolicyError::DuplicateAllow(kind.as_str()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy(json: &str) -> Result<Policy, PolicyError> {
        Policy::parse_json(json.as_bytes())
    }

    fn assert_old_field_rejected(old_field: &str) {
        let json = format!(
            r#"{{"schema":"agent-platform/auto-merge-policy/v1","allow":["docs"],{old_field}}}"#
        );
        assert!(
            matches!(policy(&json), Err(PolicyError::Json(_))),
            "{old_field}"
        );
    }

    #[test]
    fn parses_explicit_allow_list_and_defaults_extra_blocked_paths() -> Result<(), PolicyError> {
        let policy = policy(
            r#"{"schema":"agent-platform/auto-merge-policy/v1","allow":["docs","test","refactor","renovate"]}"#,
        )?;
        assert_eq!(
            policy.allow,
            vec![
                AutoMergeKind::Docs,
                AutoMergeKind::Test,
                AutoMergeKind::Refactor,
                AutoMergeKind::Renovate,
            ]
        );
        assert!(policy.allows(AutoMergeKind::Docs));
        assert!(policy.allows(AutoMergeKind::Test));
        assert!(policy.extra_blocked_paths.is_empty());
        Ok(())
    }

    #[test]
    fn rejects_empty_duplicate_or_unknown_allow_entries_and_old_fields() {
        assert!(matches!(
            policy(r#"{"schema":"agent-platform/auto-merge-policy/v1","allow":[]}"#),
            Err(PolicyError::EmptyAllow)
        ));
        assert!(matches!(
            policy(r#"{"schema":"agent-platform/auto-merge-policy/v1","allow":["docs","docs"]}"#),
            Err(PolicyError::DuplicateAllow("docs"))
        ));
        assert!(matches!(
            policy(r#"{"schema":"agent-platform/auto-merge-policy/v1","allow":["release"]}"#),
            Err(PolicyError::Json(_))
        ));

        [
            r#""level":"L1""#,
            r#""limits":{"changed_lines":300}"#,
            r#""renovate":{"allow_lockfile_updates":true}"#,
            r#""update_branch":false"#,
            r#""allow_paths":["src/**"]"#,
        ]
        .into_iter()
        .for_each(assert_old_field_rejected);

        let bad_schema = r#"{"schema":"agent-platform/auto-merge-policy/v2","allow":["docs"]}"#;
        assert!(matches!(policy(bad_schema), Err(PolicyError::Json(_))));
    }

    #[test]
    fn extra_blocked_paths_are_capped_and_validated() {
        let too_many: Vec<String> = (0..=MAX_EXTRA_BLOCKED_PATHS)
            .map(|n| format!("\"path-{n}.md\""))
            .collect();
        let json = format!(
            r#"{{"schema":"agent-platform/auto-merge-policy/v1","allow":["docs"],"extra_blocked_paths":[{}]}}"#,
            too_many.join(",")
        );
        assert!(matches!(
            policy(&json),
            Err(PolicyError::TooManyBlockedPaths { .. })
        ));

        let bad_glob = r#"{"schema":"agent-platform/auto-merge-policy/v1","allow":["docs"],"extra_blocked_paths":["/absolute"]}"#;
        assert!(matches!(policy(bad_glob), Err(PolicyError::InvalidGlob(_))));
    }
}
