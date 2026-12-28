//! Strict line-level dependency version parsers and TOML table lookup for Renovate manifests.

use super::floors::{RenovateEcosystem, renovate_manifest_ecosystem};
use super::version_bump::Semver;

/// Full base and head contents of a modified TOML manifest (`Cargo.toml` or `pyproject.toml`),
/// used to resolve the exact enclosing TOML table of every changed line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TomlManifestPair {
    /// Content of the manifest at the pull request merge-base SHA.
    pub(crate) base: String,
    /// Content of the manifest at the pull request head SHA.
    pub(crate) head: String,
}

const CARGO_METADATA_KEYS: &[&str] = &[
    "authors",
    "build",
    "description",
    "documentation",
    "edition",
    "homepage",
    "license",
    "links",
    "msrv",
    "name",
    "readme",
    "repository",
    "resolver",
    "rust-version",
    "version",
];

pub(crate) fn extract_named_version(manifest: &str, line: &str) -> Option<(String, Semver)> {
    let trimmed = line.trim();
    match renovate_manifest_ecosystem(manifest) {
        Some(RenovateEcosystem::Npm) => extract_json_version(trimmed),
        Some(RenovateEcosystem::Go) => extract_go_mod_version(trimmed),
        Some(RenovateEcosystem::Python) => extract_pyproject_version(trimmed),
        Some(RenovateEcosystem::Cargo) => extract_cargo_toml_version(trimmed),
        None => extract_json_version(trimmed).or_else(|| extract_go_mod_version(trimmed)),
    }
}

/// Parses `@@ -old_start[,old_len] +new_start[,new_len] @@` into 1-based `(old_start, new_start)`.
pub(crate) fn parse_hunk_starts(line: &str) -> Option<(usize, usize)> {
    let rest = line.strip_prefix("@@ ")?;
    let (ranges, _) = rest.split_once(" @@")?;
    let mut parts = ranges.split_whitespace();
    let old_part = parts.next()?.strip_prefix('-')?;
    let new_part = parts.next()?.strip_prefix('+')?;
    let old_start = old_part.split(',').next()?.parse::<usize>().ok()?;
    let new_start = new_part.split(',').next()?.parse::<usize>().ok()?;
    Some((old_start, new_start))
}

/// Returns whether 1-based `line_no` inside `content` equals `expected_line` and lies inside an
/// allowed dependency table for `eco` (`Cargo` or `Python`).
#[expect(
    clippy::too_many_arguments,
    reason = "verifies ecosystem, content, line number, and exact line text together"
)]
pub(crate) fn toml_line_in_allowed_table(
    eco: RenovateEcosystem,
    content: &str,
    line_no: usize,
    expected_line: &str,
) -> bool {
    if line_no == 0 {
        return false;
    }
    let mut current: Option<&str> = None;
    let mut seen_lines = 0usize;
    let mut matched_line: Option<&str> = None;
    for line in content.lines().take(line_no) {
        seen_lines += 1;
        current = next_toml_header(line).or(current);
        matched_line = Some(line);
    }
    seen_lines == line_no
        && matched_line == Some(expected_line.strip_suffix('\r').unwrap_or(expected_line))
        && current.is_some_and(|header| is_allowed_toml_table(eco, header))
}

fn next_toml_header(line: &str) -> Option<&str> {
    let trimmed = strip_toml_comment(line).trim();
    let is_header =
        is_toml_table_header(trimmed) || (trimmed.starts_with("[[") && trimmed.ends_with("]]"));
    is_header.then_some(trimmed)
}

pub(crate) fn update_toml_section(
    eco: RenovateEcosystem,
    context_line: &str,
    slot: &mut Option<bool>,
) {
    let trimmed = strip_toml_comment(context_line).trim();
    if is_toml_table_header(trimmed) {
        *slot = Some(is_allowed_toml_table(eco, trimmed));
    } else if trimmed.starts_with("[[") && trimmed.ends_with("]]") {
        *slot = Some(false);
    }
}

fn strip_toml_comment(line: &str) -> &str {
    line.split('#').next().unwrap_or(line)
}

fn is_toml_table_header(trimmed: &str) -> bool {
    trimmed.starts_with('[') && trimmed.ends_with(']') && !trimmed.starts_with("[[")
}

fn is_allowed_toml_table(eco: RenovateEcosystem, header: &str) -> bool {
    match eco {
        RenovateEcosystem::Cargo => is_allowed_cargo_table(header),
        RenovateEcosystem::Python => matches!(
            header,
            "[project]" | "[project.optional-dependencies]" | "[dependency-groups]"
        ),
        RenovateEcosystem::Npm | RenovateEcosystem::Go => false,
    }
}

fn is_allowed_cargo_table(header: &str) -> bool {
    matches!(
        header,
        "[dependencies]" | "[dev-dependencies]" | "[workspace.dependencies]"
    ) || (header.starts_with("[target.")
        && (header.ends_with(".dependencies]") || header.ends_with(".dev-dependencies]")))
}

fn extract_json_version(trimmed: &str) -> Option<(String, Semver)> {
    let (lhs, rhs) = trimmed.split_once("\": \"")?;
    let name = lhs.strip_prefix('"')?;
    let ver_str = rhs.strip_suffix(',').unwrap_or(rhs).strip_suffix('"')?;
    if name.is_empty()
        || name == "version"
        || name.contains('"')
        || ver_str.contains(['"', ',', ' ', '\t'])
    {
        return None;
    }
    Semver::parse(ver_str).map(|ver| (name.to_owned(), ver))
}

fn extract_go_mod_version(trimmed: &str) -> Option<(String, Semver)> {
    let (body, suffix) = match trimmed.split_once("//") {
        Some((head, comment)) if comment.trim() == "indirect" => (head.trim(), " // indirect"),
        Some(_) => return None,
        None => (trimmed, ""),
    };
    let mut words = body.split_whitespace();
    let module = words.next()?;
    let maybe_ver = words.next()?;
    if words.next().is_none() && maybe_ver.starts_with('v') {
        return Semver::parse(maybe_ver).map(|ver| (format!("{module}{suffix}"), ver));
    }
    None
}

fn extract_pyproject_version(trimmed: &str) -> Option<(String, Semver)> {
    let (no_comma, comma) = match trimmed.strip_suffix(',') {
        Some(rest) => (rest, ","),
        None => (trimmed, ""),
    };
    let quote = no_comma
        .chars()
        .next()
        .filter(|ch| matches!(ch, '"' | '\''))?;
    let inner = no_comma.strip_prefix(quote)?.strip_suffix(quote)?;
    if inner.contains(['"', '\'', ' ', '\t', '@', ';']) {
        return None;
    }
    let (name, op, ver_raw) = split_pep508_spec(inner)?;
    if name.is_empty() {
        return None;
    }
    let ver = Semver::parse(ver_raw)?;
    Some((format!("{quote}{name}{op}\0{quote}{comma}"), ver))
}

fn split_pep508_spec(spec: &str) -> Option<(&str, &'static str, &str)> {
    ["==", ">=", "~=", "^"]
        .into_iter()
        .find_map(|op| spec.split_once(op).map(|(name, ver)| (name, op, ver)))
}

fn extract_cargo_toml_version(trimmed: &str) -> Option<(String, Semver)> {
    if trimmed.contains(" = {") {
        return parse_cargo_inline_table(trimmed);
    }
    let (lhs, rhs) = trimmed.split_once(" = \"")?;
    parse_cargo_simple(lhs, rhs)
}

fn parse_cargo_simple(lhs: &str, rhs: &str) -> Option<(String, Semver)> {
    let name = lhs.trim();
    let ver_str = rhs.strip_suffix('"')?;
    if !is_cargo_dep_key(name) || ver_str.contains(['"', ' ', '\t']) {
        return None;
    }
    let prefix_op = ver_str
        .chars()
        .next()
        .filter(|ch| matches!(ch, '=' | '^' | '~'));
    let ver = Semver::parse(ver_str)?;
    Some((format!("{name}={prefix_op:?}"), ver))
}

fn parse_cargo_inline_table(trimmed: &str) -> Option<(String, Semver)> {
    let (dep_lhs, table_rhs) = trimmed.split_once(" = {")?;
    let name = dep_lhs.trim();
    if !is_cargo_dep_key(name) || !table_rhs.ends_with('}') {
        return None;
    }
    let (before, after_key) = trimmed.split_once("version = \"")?;
    let (ver_str, after_ver) = after_key.split_once('"')?;
    if ver_str.contains([' ', '\t', ',']) {
        return None;
    }
    let prefix_op = ver_str
        .chars()
        .next()
        .filter(|ch| matches!(ch, '=' | '^' | '~'));
    let ver = Semver::parse(ver_str)?;
    Some((format!("{before}\0{prefix_op:?}\0{after_ver}"), ver))
}

fn is_cargo_dep_key(name: &str) -> bool {
    !name.is_empty()
        && !CARGO_METADATA_KEYS.contains(&name)
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

#[cfg(test)]
#[path = "manifest_parser_tests.rs"]
mod tests;
