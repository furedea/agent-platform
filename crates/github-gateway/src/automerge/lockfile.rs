//! Structural verification for paired lockfiles in Renovate pull requests.
//!
//! Ensures added lockfile lines never introduce non-canonical registry hosts, `git+` / `http://` /
//! `file:` / `ssh://` / `link:` / `path` sources, fails closed on non-`X.Y.Z` version entries,
//! and verifies that every bumped package in `Cargo.lock`, `uv.lock`, `package-lock.json`,
//! `pnpm-lock.yaml`, or `go.sum` transitions by a unique patch or minor bump.

use std::collections::{BTreeMap, BTreeSet};

use super::floors::RenovateEcosystem;
use super::version_bump::Semver;

/// Lockfile serialization format used to parse package identities and versions.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum LockfileFormat {
    /// TOML lockfiles (`Cargo.lock`, `uv.lock`).
    Toml,
    /// npm JSON lockfiles (`package-lock.json`).
    NpmJson,
    /// pnpm YAML lockfiles (`pnpm-lock.yaml`).
    PnpmYaml,
    /// Go checksum files (`go.sum`).
    GoSum,
}

/// Identifies the paired lockfile currently being inspected.
#[derive(Clone, Copy)]
pub(crate) struct LockfileRef<'a> {
    pub(crate) path: &'a str,
    pub(crate) eco: RenovateEcosystem,
    pub(crate) format: LockfileFormat,
}

/// Accumulates structural checks across paired lockfile hunks in one pull request diff.
pub(crate) struct LockfileValidator {
    hunk_index: usize,
    removed_pkg: Option<String>,
    added_pkg: Option<String>,
    removed_versions: BTreeMap<(String, String), BTreeSet<Semver>>,
    added_versions: BTreeMap<(String, String), BTreeSet<Semver>>,
}

enum LockVersionLine {
    NotVersion,
    Parsed(String, Semver),
    Invalid,
}

pub(crate) fn lockfile_format(path: &str) -> Option<LockfileFormat> {
    match path.rsplit('/').next().unwrap_or(path) {
        "Cargo.lock" | "uv.lock" => Some(LockfileFormat::Toml),
        "package-lock.json" => Some(LockfileFormat::NpmJson),
        "pnpm-lock.yaml" => Some(LockfileFormat::PnpmYaml),
        "go.sum" => Some(LockfileFormat::GoSum),
        _ => None,
    }
}

pub(crate) fn new_validator() -> LockfileValidator {
    LockfileValidator {
        hunk_index: 0,
        removed_pkg: None,
        added_pkg: None,
        removed_versions: BTreeMap::new(),
        added_versions: BTreeMap::new(),
    }
}

pub(crate) fn reset_file(state: &mut LockfileValidator) {
    state.removed_pkg = None;
    state.added_pkg = None;
}

pub(crate) fn start_hunk(state: &mut LockfileValidator) {
    state.hunk_index += 1;
    state.removed_pkg = None;
    state.added_pkg = None;
}

pub(crate) fn inspect_line(
    state: &mut LockfileValidator,
    lock: LockfileRef<'_>,
    line: &str,
) -> bool {
    if let Some(rest) = line.strip_prefix(' ') {
        update_cursor(&mut state.removed_pkg, lock.format, rest);
        update_cursor(&mut state.added_pkg, lock.format, rest);
        return true;
    }
    if let Some(rest) = line.strip_prefix('-') {
        update_cursor(&mut state.removed_pkg, lock.format, rest);
        return record_removed(state, lock, rest);
    }
    if let Some(rest) = line.strip_prefix('+') {
        return inspect_added_line(state, lock, rest);
    }
    true
}

pub(crate) fn finish(state: &LockfileValidator) -> bool {
    state.removed_versions.iter().all(|(key, removed_set)| {
        state
            .added_versions
            .get(key)
            .is_none_or(|added_set| unique_patch_or_minor_transition(removed_set, added_set))
    })
}

fn unique_patch_or_minor_transition(removed: &BTreeSet<Semver>, added: &BTreeSet<Semver>) -> bool {
    if added.is_empty() {
        return true;
    }
    if removed.len() != 1 || added.len() != 1 {
        return false;
    }
    match (removed.iter().next(), added.iter().next()) {
        (Some(old), Some(new)) => *old == *new || old.is_patch_or_minor_to(*new),
        _ => false,
    }
}

fn inspect_added_line(state: &mut LockfileValidator, lock: LockfileRef<'_>, rest: &str) -> bool {
    if !added_line_sources_allowed(lock, rest) {
        return false;
    }
    update_cursor(&mut state.added_pkg, lock.format, rest);
    record_added(state, lock, rest)
}

fn update_cursor(cursor: &mut Option<String>, format: LockfileFormat, line: &str) {
    let trimmed = line.trim();
    match format {
        LockfileFormat::Toml => update_toml_cursor(cursor, trimmed),
        LockfileFormat::NpmJson => update_npm_json_cursor(cursor, trimmed),
        LockfileFormat::PnpmYaml => update_pnpm_cursor(cursor, trimmed),
        LockfileFormat::GoSum => {}
    }
}

fn update_toml_cursor(cursor: &mut Option<String>, trimmed: &str) {
    if trimmed == "[[package]]" {
        *cursor = None;
    } else if let Some(pkg) = parse_toml_name(trimmed) {
        *cursor = Some(pkg.to_owned());
    }
}

fn update_npm_json_cursor(cursor: &mut Option<String>, trimmed: &str) {
    if let Some(pkg) = parse_npm_lock_pkg(trimmed) {
        *cursor = Some(pkg.to_owned());
    }
}

fn update_pnpm_cursor(cursor: &mut Option<String>, trimmed: &str) {
    if let LockVersionLine::Parsed(pkg, _) = parse_pnpm_pkg_at_version(trimmed) {
        *cursor = Some(pkg);
    } else if let Some(pkg) = parse_pnpm_dep_block_key(trimmed) {
        *cursor = Some(pkg.to_owned());
    }
}

fn record_removed(state: &mut LockfileValidator, lock: LockfileRef<'_>, line: &str) -> bool {
    match classify_lock_version(
        state.hunk_index,
        state.removed_pkg.as_deref(),
        lock.format,
        line,
    ) {
        LockVersionLine::NotVersion => true,
        LockVersionLine::Invalid => false,
        LockVersionLine::Parsed(pkg_key, ver) => {
            state
                .removed_versions
                .entry((lock.path.to_owned(), pkg_key))
                .or_default()
                .insert(ver);
            true
        }
    }
}

fn record_added(state: &mut LockfileValidator, lock: LockfileRef<'_>, line: &str) -> bool {
    match classify_lock_version(
        state.hunk_index,
        state.added_pkg.as_deref(),
        lock.format,
        line,
    ) {
        LockVersionLine::NotVersion => true,
        LockVersionLine::Invalid => false,
        LockVersionLine::Parsed(pkg_key, ver) => {
            state
                .added_versions
                .entry((lock.path.to_owned(), pkg_key))
                .or_default()
                .insert(ver);
            true
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "passes hunk fallback, per-side cursor, format, and trimmed line explicitly"
)]
fn classify_lock_version(
    hunk_index: usize,
    cursor: Option<&str>,
    format: LockfileFormat,
    line: &str,
) -> LockVersionLine {
    let trimmed = line.trim();
    match format {
        LockfileFormat::GoSum => classify_go_sum_version(trimmed),
        LockfileFormat::PnpmYaml => classify_pnpm_version(hunk_index, cursor, trimmed),
        LockfileFormat::Toml => classify_toml_version(hunk_index, cursor, trimmed),
        LockfileFormat::NpmJson => classify_json_version(hunk_index, cursor, trimmed),
    }
}

fn cursor_key(hunk_index: usize, cursor: Option<&str>) -> String {
    cursor.map_or_else(|| format!("hunk#{hunk_index}"), str::to_owned)
}

fn classify_toml_version(
    hunk_index: usize,
    cursor: Option<&str>,
    trimmed: &str,
) -> LockVersionLine {
    let Some(rest) = trimmed.strip_prefix("version = \"") else {
        return LockVersionLine::NotVersion;
    };
    let Some(ver) = rest.strip_suffix('"').and_then(parse_lock_semver) else {
        return LockVersionLine::Invalid;
    };
    LockVersionLine::Parsed(cursor_key(hunk_index, cursor), ver)
}

fn classify_json_version(
    hunk_index: usize,
    cursor: Option<&str>,
    trimmed: &str,
) -> LockVersionLine {
    let Some(rest) = trimmed.strip_prefix("\"version\": \"") else {
        return LockVersionLine::NotVersion;
    };
    let raw = rest.strip_suffix(',').unwrap_or(rest);
    let Some(ver) = raw.strip_suffix('"').and_then(parse_lock_semver) else {
        return LockVersionLine::Invalid;
    };
    LockVersionLine::Parsed(cursor_key(hunk_index, cursor), ver)
}

fn classify_pnpm_version(
    hunk_index: usize,
    cursor: Option<&str>,
    trimmed: &str,
) -> LockVersionLine {
    match parse_pnpm_pkg_at_version(trimmed) {
        LockVersionLine::NotVersion => {}
        other @ (LockVersionLine::Parsed(..) | LockVersionLine::Invalid) => return other,
    }
    let Some(rest) = trimmed.strip_prefix("version:") else {
        return LockVersionLine::NotVersion;
    };
    let unquoted = strip_yaml_quotes(rest.trim());
    let Some(ver) = parse_lock_semver(strip_pnpm_peers(unquoted)) else {
        return LockVersionLine::Invalid;
    };
    LockVersionLine::Parsed(cursor_key(hunk_index, cursor), ver)
}

fn parse_pnpm_pkg_at_version(trimmed: &str) -> LockVersionLine {
    let Some(key) = trimmed.strip_suffix(':') else {
        return LockVersionLine::NotVersion;
    };
    let unquoted = strip_yaml_quotes(key).trim_start_matches('/');
    let without_peers = strip_pnpm_peers(unquoted);
    let Some((name, raw_ver)) = without_peers.rsplit_once('@') else {
        return LockVersionLine::NotVersion;
    };
    if name.is_empty() || name.contains(char::is_whitespace) {
        return LockVersionLine::NotVersion;
    }
    match parse_lock_semver(raw_ver) {
        Some(ver) => LockVersionLine::Parsed(name.to_owned(), ver),
        None => LockVersionLine::Invalid,
    }
}

fn parse_pnpm_dep_block_key(trimmed: &str) -> Option<&str> {
    let key = trimmed.strip_suffix(':')?;
    let unquoted = strip_yaml_quotes(key);
    let reserved = matches!(
        unquoted,
        "cpu"
            | "dependencies"
            | "devDependencies"
            | "engines"
            | "importers"
            | "integrity"
            | "lockfileVersion"
            | "optionalDependencies"
            | "os"
            | "overrides"
            | "packages"
            | "peerDependencies"
            | "peerDependenciesMeta"
            | "resolution"
            | "settings"
            | "snapshots"
            | "specifier"
            | "tarball"
            | "transitivePeerDependencies"
            | "version"
    );
    (!unquoted.is_empty() && !unquoted.contains(char::is_whitespace) && !reserved)
        .then_some(unquoted)
}

fn strip_yaml_quotes(raw: &str) -> &str {
    raw.strip_prefix('\'')
        .and_then(|s| s.strip_suffix('\''))
        .or_else(|| raw.strip_prefix('"').and_then(|s| s.strip_suffix('"')))
        .unwrap_or(raw)
}

fn strip_pnpm_peers(raw: &str) -> &str {
    raw.split('(').next().unwrap_or(raw)
}

fn parse_toml_name(trimmed: &str) -> Option<&str> {
    trimmed.strip_prefix("name = \"")?.strip_suffix('"')
}

fn parse_npm_lock_pkg(trimmed: &str) -> Option<&str> {
    let rest = trimmed.strip_prefix('"')?;
    let (pkg, suffix) = rest.split_once("\": {")?;
    (suffix.is_empty() && pkg.starts_with("node_modules/")).then_some(pkg)
}

fn classify_go_sum_version(trimmed: &str) -> LockVersionLine {
    if trimmed.is_empty() {
        return LockVersionLine::NotVersion;
    }
    let mut parts = trimmed.split_whitespace();
    let (Some(module), Some(raw_ver)) = (parts.next(), parts.next()) else {
        return LockVersionLine::Invalid;
    };
    let clean_ver = raw_ver.strip_suffix("/go.mod").unwrap_or(raw_ver);
    match parse_lock_semver(clean_ver) {
        Some(ver) => LockVersionLine::Parsed(module.to_owned(), ver),
        None => LockVersionLine::Invalid,
    }
}

fn parse_lock_semver(raw: &str) -> Option<Semver> {
    let trimmed = raw.trim().trim_start_matches('v');
    let without_build = trimmed.split('+').next().unwrap_or(trimmed);
    let core = without_build.split('-').next().unwrap_or(without_build);
    Semver::parse(core)
}

fn added_line_sources_allowed(lock: LockfileRef<'_>, line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    if contains_forbidden_source(&lower)
        || !required_https_fields_present(&lower)
        || (lock.format == LockfileFormat::PnpmYaml && contains_forbidden_pnpm_resolution(&lower))
    {
        return false;
    }
    if !is_source_bearing_line(lock, &lower) {
        return true;
    }
    lower
        .split("https://")
        .skip(1)
        .map(extract_url_token)
        .all(|token| https_authority_allowed(lock.eco, token))
}

fn is_source_bearing_line(lock: LockfileRef<'_>, lower: &str) -> bool {
    let trimmed = lower.trim();
    match lock.eco {
        RenovateEcosystem::Npm => {
            trimmed.starts_with("\"resolved\":")
                || ["resolution", "tarball", "repo", "registry", "source"]
                    .iter()
                    .any(|key| starts_with_yaml_key(trimmed, key))
        }
        RenovateEcosystem::Cargo => trimmed.starts_with("source ="),
        RenovateEcosystem::Python | RenovateEcosystem::Go => true,
    }
}

fn contains_forbidden_pnpm_resolution(lower: &str) -> bool {
    let trimmed = lower.trim();
    if starts_with_yaml_key(trimmed, "resolution") {
        return ["repo", "directory", "type"]
            .iter()
            .any(|key| has_yaml_mapping_key(trimmed, key));
    }
    starts_with_yaml_key(trimmed, "repo") || is_forbidden_pnpm_type(trimmed)
}

fn is_forbidden_pnpm_type(trimmed: &str) -> bool {
    starts_with_yaml_key(trimmed, "type")
        && trimmed
            .split_once(':')
            .is_some_and(|(_, val)| matches!(strip_yaml_quotes(val.trim()), "git" | "directory"))
}

fn starts_with_yaml_key(trimmed: &str, key: &str) -> bool {
    let stripped = trimmed.strip_prefix(['"', '\'']).unwrap_or(trimmed);
    stripped
        .strip_prefix(key)
        .is_some_and(|rest| rest.trim_start_matches(['"', '\'', ' ']).starts_with(':'))
}

fn has_yaml_mapping_key(lower: &str, key: &str) -> bool {
    lower.match_indices(key).any(|(idx, _)| {
        let after = lower.get(idx + key.len()..).unwrap_or("");
        is_value_boundary(lower, idx) && after.trim_start_matches(['"', '\'', ' ']).starts_with(':')
    })
}

fn contains_forbidden_source(lower: &str) -> bool {
    [
        "file:",
        "git+",
        "git://",
        "ssh://",
        "http://",
        "link:",
        "github:",
        "gitlab:",
        "bitbucket:",
    ]
    .iter()
    .any(|scheme| has_value_prefix(lower, scheme))
        || [
            "git =",
            "path =",
            "\"path\":",
            "editable =",
            "\"link\": true",
            "\"link\":true",
        ]
        .iter()
        .any(|needle| lower.contains(needle))
}

fn has_value_prefix(lower: &str, scheme: &str) -> bool {
    lower
        .match_indices(scheme)
        .any(|(idx, _)| is_value_boundary(lower, idx))
}

fn is_value_boundary(lower: &str, idx: usize) -> bool {
    lower
        .get(..idx)
        .and_then(|prefix| prefix.chars().next_back())
        .is_none_or(is_value_delimiter)
}

fn is_value_delimiter(prev: char) -> bool {
    prev.is_ascii_whitespace() || matches!(prev, '"' | '\'' | '=' | '{' | ',' | ':')
}

fn required_https_fields_present(lower: &str) -> bool {
    let trimmed = lower.trim();
    let needs_https = trimmed.starts_with("\"resolved\":")
        || starts_with_yaml_key(trimmed, "tarball")
        || (starts_with_yaml_key(trimmed, "resolution")
            && has_yaml_mapping_key(trimmed, "tarball"));
    !needs_https || trimmed.contains("https://")
}

fn extract_url_token(after_scheme: &str) -> &str {
    after_scheme
        .split(|ch: char| ch.is_whitespace() || matches!(ch, '"' | '\'' | ')' | ',' | '}' | ';'))
        .next()
        .unwrap_or(after_scheme)
}

fn https_authority_allowed(eco: RenovateEcosystem, after_scheme: &str) -> bool {
    let host = after_scheme.split('/').next().unwrap_or("");
    match eco {
        RenovateEcosystem::Python => matches!(host, "files.pythonhosted.org" | "pypi.org"),
        RenovateEcosystem::Npm => host == "registry.npmjs.org",
        RenovateEcosystem::Cargo => {
            host == "index.crates.io"
                || after_scheme.starts_with("github.com/rust-lang/crates.io-index")
        }
        RenovateEcosystem::Go => false,
    }
}
