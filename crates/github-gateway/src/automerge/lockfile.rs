//! Structural verification for paired lockfiles in Renovate pull requests.
//!
//! Ensures added lockfile lines never introduce non-canonical registry hosts, `git+` / `http://` /
//! `file://` / `ssh://` / `path` sources, and that any existing package whose version changes in
//! the lockfile also transitions by a patch or minor bump only.

use std::collections::BTreeMap;

use super::floors::RenovateEcosystem;
use super::version_bump::Semver;

/// Accumulates structural checks across paired lockfile hunks in one pull request diff.
pub(crate) struct LockfileValidator {
    hunk_index: usize,
    current_pkg: Option<String>,
    removed_versions: BTreeMap<(String, String), Semver>,
    added_versions: BTreeMap<(String, String), Semver>,
}

/// Identifies the paired lockfile currently being inspected.
#[derive(Clone, Copy)]
pub(crate) struct LockfileRef<'a> {
    pub(crate) path: &'a str,
    pub(crate) eco: RenovateEcosystem,
}

pub(crate) fn new_validator() -> LockfileValidator {
    LockfileValidator {
        hunk_index: 0,
        current_pkg: None,
        removed_versions: BTreeMap::new(),
        added_versions: BTreeMap::new(),
    }
}

pub(crate) fn reset_file(state: &mut LockfileValidator) {
    state.current_pkg = None;
}

pub(crate) fn start_hunk(state: &mut LockfileValidator) {
    state.hunk_index += 1;
    state.current_pkg = None;
}

pub(crate) fn inspect_line(
    state: &mut LockfileValidator,
    lock: LockfileRef<'_>,
    line: &str,
) -> bool {
    if let Some(rest) = line.strip_prefix(' ') {
        update_context(state, lock.eco, rest);
        return true;
    }
    if let Some(rest) = line.strip_prefix('-') {
        record_removed(state, lock, rest);
        return true;
    }
    if let Some(rest) = line.strip_prefix('+') {
        return inspect_added_line(state, lock, rest);
    }
    true
}

pub(crate) fn finish(state: &LockfileValidator) -> bool {
    state.removed_versions.iter().all(|(key, old)| {
        state
            .added_versions
            .get(key)
            .is_none_or(|new| *old == *new || old.is_patch_or_minor_to(*new))
    })
}

fn inspect_added_line(state: &mut LockfileValidator, lock: LockfileRef<'_>, rest: &str) -> bool {
    if !added_line_sources_allowed(lock.eco, rest) {
        return false;
    }
    record_added(state, lock, rest);
    true
}

fn update_context(state: &mut LockfileValidator, eco: RenovateEcosystem, line: &str) {
    let trimmed = line.trim();
    if matches!(eco, RenovateEcosystem::Cargo | RenovateEcosystem::Python) {
        update_toml_context(state, trimmed);
        return;
    }
    if eco == RenovateEcosystem::Npm
        && let Some(pkg) = parse_npm_lock_pkg(trimmed)
    {
        state.current_pkg = Some(pkg.to_owned());
    }
}

fn update_toml_context(state: &mut LockfileValidator, trimmed: &str) {
    if trimmed == "[[package]]" {
        state.current_pkg = None;
    } else if let Some(pkg) = parse_toml_name(trimmed) {
        state.current_pkg = Some(pkg.to_owned());
    }
}

fn record_removed(state: &mut LockfileValidator, lock: LockfileRef<'_>, line: &str) {
    if let Some((pkg_key, ver)) = extract_lock_version(state, lock.eco, line) {
        state
            .removed_versions
            .insert((lock.path.to_owned(), pkg_key), ver);
    }
}

fn record_added(state: &mut LockfileValidator, lock: LockfileRef<'_>, line: &str) {
    if let Some((pkg_key, ver)) = extract_lock_version(state, lock.eco, line) {
        state
            .added_versions
            .insert((lock.path.to_owned(), pkg_key), ver);
    }
}

fn extract_lock_version(
    state: &LockfileValidator,
    eco: RenovateEcosystem,
    line: &str,
) -> Option<(String, Semver)> {
    let trimmed = line.trim();
    if eco == RenovateEcosystem::Go {
        return parse_go_sum_version(trimmed);
    }
    let ver = match eco {
        RenovateEcosystem::Cargo | RenovateEcosystem::Python => parse_toml_version(trimmed)?,
        RenovateEcosystem::Npm => parse_json_version_field(trimmed)?,
        RenovateEcosystem::Go => return None,
    };
    let key = state
        .current_pkg
        .clone()
        .unwrap_or_else(|| format!("hunk#{}", state.hunk_index));
    Some((key, ver))
}

fn parse_toml_name(trimmed: &str) -> Option<&str> {
    trimmed.strip_prefix("name = \"")?.strip_suffix('"')
}

fn parse_toml_version(trimmed: &str) -> Option<Semver> {
    let rest = trimmed.strip_prefix("version = \"")?;
    parse_lock_semver(rest.strip_suffix('"')?)
}

fn parse_npm_lock_pkg(trimmed: &str) -> Option<&str> {
    let rest = trimmed.strip_prefix('"')?;
    let (pkg, suffix) = rest.split_once("\": {")?;
    (suffix.is_empty() && pkg.starts_with("node_modules/")).then_some(pkg)
}

fn parse_json_version_field(trimmed: &str) -> Option<Semver> {
    let rest = trimmed.strip_prefix("\"version\": \"")?;
    let raw = rest.strip_suffix(',').unwrap_or(rest).strip_suffix('"')?;
    parse_lock_semver(raw)
}

fn parse_go_sum_version(trimmed: &str) -> Option<(String, Semver)> {
    let mut parts = trimmed.split_whitespace();
    let module = parts.next()?;
    let raw_ver = parts.next()?;
    let ver = parse_lock_semver(raw_ver.strip_suffix("/go.mod").unwrap_or(raw_ver))?;
    Some((module.to_owned(), ver))
}

fn parse_lock_semver(raw: &str) -> Option<Semver> {
    let trimmed = raw.trim().trim_start_matches('v');
    let without_build = trimmed.split('+').next().unwrap_or(trimmed);
    let core = without_build.split('-').next().unwrap_or(without_build);
    Semver::parse(core)
}

fn added_line_sources_allowed(eco: RenovateEcosystem, line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    if contains_forbidden_source(&lower) {
        return false;
    }
    lower
        .split("https://")
        .skip(1)
        .map(extract_url_token)
        .all(|token| https_authority_allowed(eco, token))
}

fn contains_forbidden_source(lower: &str) -> bool {
    lower.contains("git+")
        || lower.contains("ssh://")
        || lower.contains("file://")
        || lower.contains("http://")
        || lower.contains("path =")
        || lower.contains("\"path\":")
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
