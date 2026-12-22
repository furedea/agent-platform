//! Strict line-level dependency version parsers for Renovate manifest files.

use super::floors::{RenovateEcosystem, renovate_manifest_ecosystem};
use super::version_bump::Semver;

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

pub(crate) fn cargo_hunk_section_allowed(line: &str) -> Option<bool> {
    let rest = line.strip_prefix("@@ ")?;
    let (_, header) = rest.split_once("@@")?;
    let trimmed = header.trim();
    is_toml_table_header(trimmed).then(|| is_allowed_cargo_table(trimmed))
}

pub(crate) fn update_cargo_section(context_line: &str, slot: &mut Option<bool>) {
    let trimmed = context_line.trim();
    if is_toml_table_header(trimmed) {
        *slot = Some(is_allowed_cargo_table(trimmed));
    }
}

fn is_toml_table_header(trimmed: &str) -> bool {
    trimmed.starts_with('[') && trimmed.ends_with(']') && !trimmed.starts_with("[[")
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
