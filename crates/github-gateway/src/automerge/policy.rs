//! Repository auto-merge policy (`.github/auto-merge.json`), read from the base commit.
//!
//! Policy may only narrow the hard-coded floors: limits above the floor fail parsing (fail-closed)
//! instead of silently clamping, and `extra_blocked_paths` can only add blocks.

use github_gateway_protocol::AutoMergeLevel;
use serde::Deserialize;

use super::glob::{Glob, GlobError};

/// The repository-relative path where a repository declares its auto-merge policy.
pub(crate) const POLICY_PATH: &str = ".github/auto-merge.json";
/// Maximum number of `extra_blocked_paths` entries a policy may declare.
pub(crate) const MAX_EXTRA_BLOCKED_PATHS: usize = 64;

/// Hard floor for Category D change-size limits.
pub(crate) const FLOOR_LIMITS: Limits = Limits {
    changed_lines: 300,
    changed_files: 15,
    deleted_files: 3,
};

/// Stricter hard floor applied to L0 (`docs:` typo/formatting) pull requests.
pub(crate) const L0_LIMITS: Limits = Limits {
    changed_lines: 100,
    changed_files: 5,
    deleted_files: 0,
};

/// Supported schema identifiers for `.github/auto-merge.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub(crate) enum PolicySchema {
    /// Version 1 of the auto-merge policy schema.
    #[serde(rename = "agent-platform/auto-merge-policy/v1")]
    V1,
}

/// Validated change-size limits (always at or below [`FLOOR_LIMITS`]).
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
    /// Tightens `self` with the stricter L0 ceiling when `level` is [`AutoMergeLevel::L0`].
    pub(crate) fn effective(self, level: AutoMergeLevel) -> Self {
        match level {
            AutoMergeLevel::L0 => Self {
                changed_lines: self.changed_lines.min(L0_LIMITS.changed_lines),
                changed_files: self.changed_files.min(L0_LIMITS.changed_files),
                deleted_files: L0_LIMITS.deleted_files,
            },
            AutoMergeLevel::L1 => self,
        }
    }
}

/// Renovate-specific opt-in flags in `.github/auto-merge.json`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RenovatePolicy {
    /// Whether Renovate patch/minor (or GHSA) lockfile updates may bypass Category C.
    #[serde(default)]
    pub(crate) allow_lockfile_updates: bool,
}

/// Validated repository auto-merge policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Policy {
    /// Requested autonomy level (capped by Gateway config's `max_level`).
    pub(crate) level: AutoMergeLevel,
    /// Additional repository-specific glob patterns that always block auto-merge.
    pub(crate) extra_blocked_paths: Vec<Glob>,
    /// Validated size limits (at or below [`FLOOR_LIMITS`]).
    pub(crate) limits: Limits,
    /// Whether the Gateway may call `update-branch` when the PR is behind base.
    pub(crate) update_branch: bool,
    /// Renovate exception settings.
    pub(crate) renovate: RenovatePolicy,
}

/// The result of reading `.github/auto-merge.json` from the base commit.
#[derive(Debug)]
pub(crate) enum PolicyLoad {
    /// The policy file does not exist at the base commit.
    Missing,
    /// The policy file exists but could not be decoded or failed validation.
    Invalid(String),
    /// The validated repository policy.
    Loaded(Policy),
}

/// Why `.github/auto-merge.json` failed validation.
#[derive(Debug, thiserror::Error)]
pub(crate) enum PolicyError {
    /// The JSON failed to parse or contained an unknown field or schema version.
    #[error("invalid auto-merge policy JSON: {0}")]
    Json(#[from] serde_json::Error),
    /// A declared size limit exceeded the hard-coded floor.
    #[error("policy limit `{field}` ({value}) exceeds hard floor ({floor})")]
    LimitExceedsFloor {
        /// The offending field name.
        field: &'static str,
        /// The requested value.
        value: u32,
        /// The hard-coded floor.
        floor: u32,
    },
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
    level: AutoMergeLevel,
    #[serde(default)]
    extra_blocked_paths: Vec<String>,
    #[serde(default)]
    limits: RawLimits,
    #[serde(default = "default_true")]
    update_branch: bool,
    #[serde(default)]
    renovate: RenovatePolicy,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLimits {
    #[serde(default = "default_changed_lines")]
    changed_lines: u32,
    #[serde(default = "default_changed_files")]
    changed_files: u32,
    #[serde(default = "default_deleted_files")]
    deleted_files: u32,
}

impl Default for RawLimits {
    fn default() -> Self {
        Self {
            changed_lines: FLOOR_LIMITS.changed_lines,
            changed_files: FLOOR_LIMITS.changed_files,
            deleted_files: FLOOR_LIMITS.deleted_files,
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_changed_lines() -> u32 {
    FLOOR_LIMITS.changed_lines
}

fn default_changed_files() -> u32 {
    FLOOR_LIMITS.changed_files
}

fn default_deleted_files() -> u32 {
    FLOOR_LIMITS.deleted_files
}

impl Policy {
    /// Parses and validates `.github/auto-merge.json` bytes.
    pub(crate) fn parse_json(bytes: &[u8]) -> Result<Self, PolicyError> {
        parse_policy_json(bytes)
    }

    /// Effective level capped by the Gateway's `max_level`.
    pub(crate) fn effective_level(&self, max_level: AutoMergeLevel) -> AutoMergeLevel {
        self.level.min(max_level)
    }
}

fn parse_policy_json(bytes: &[u8]) -> Result<Policy, PolicyError> {
    let raw: RawPolicy = serde_json::from_slice(bytes)?;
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

    let limits = validate_limits(&raw.limits)?;
    Ok(Policy {
        level: raw.level,
        extra_blocked_paths,
        limits,
        update_branch: raw.update_branch,
        renovate: raw.renovate,
    })
}

fn validate_limits(raw: &RawLimits) -> Result<Limits, PolicyError> {
    check_floor(
        "changed_lines",
        raw.changed_lines,
        FLOOR_LIMITS.changed_lines,
    )?;
    check_floor(
        "changed_files",
        raw.changed_files,
        FLOOR_LIMITS.changed_files,
    )?;
    check_floor(
        "deleted_files",
        raw.deleted_files,
        FLOOR_LIMITS.deleted_files,
    )?;
    Ok(Limits {
        changed_lines: raw.changed_lines,
        changed_files: raw.changed_files,
        deleted_files: raw.deleted_files,
    })
}

fn check_floor(field: &'static str, value: u32, floor: u32) -> Result<(), PolicyError> {
    if value > floor {
        Err(PolicyError::LimitExceedsFloor {
            field,
            value,
            floor,
        })
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_minimal_valid_policy_with_floor_defaults() -> Result<(), PolicyError> {
        let json = br#"{"schema":"agent-platform/auto-merge-policy/v1","level":"L1"}"#;
        let policy = Policy::parse_json(json)?;
        assert_eq!(policy.level, AutoMergeLevel::L1);
        assert_eq!(policy.limits, FLOOR_LIMITS);
        assert!(policy.update_branch);
        assert!(!policy.renovate.allow_lockfile_updates);
        Ok(())
    }

    #[test]
    fn rejects_limits_above_floor_and_unknown_fields() {
        let over_lines = br#"{
            "schema":"agent-platform/auto-merge-policy/v1",
            "level":"L1",
            "limits":{"changed_lines":301}
        }"#;
        assert!(matches!(
            Policy::parse_json(over_lines),
            Err(PolicyError::LimitExceedsFloor {
                field: "changed_lines",
                value: 301,
                floor: 300
            })
        ));

        let unknown = br#"{
            "schema":"agent-platform/auto-merge-policy/v1",
            "level":"L0",
            "allow_paths":["src/**"]
        }"#;
        assert!(matches!(
            Policy::parse_json(unknown),
            Err(PolicyError::Json(_))
        ));

        let bad_schema = br#"{
            "schema":"agent-platform/auto-merge-policy/v2",
            "level":"L0"
        }"#;
        assert!(matches!(
            Policy::parse_json(bad_schema),
            Err(PolicyError::Json(_))
        ));
    }

    #[test]
    fn effective_level_never_exceeds_gateway_cap() -> Result<(), PolicyError> {
        let json = br#"{"schema":"agent-platform/auto-merge-policy/v1","level":"L1"}"#;
        let policy = Policy::parse_json(json)?;
        assert_eq!(
            policy.effective_level(AutoMergeLevel::L0),
            AutoMergeLevel::L0
        );
        assert_eq!(
            policy.effective_level(AutoMergeLevel::L1),
            AutoMergeLevel::L1
        );
        Ok(())
    }
}
