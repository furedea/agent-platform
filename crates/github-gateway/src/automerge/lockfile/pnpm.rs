//! pnpm package keys, importer versions and snapshot dependency references.

use super::{Cursor, LockVersionLine, cursor_key, parse_lock_semver, strip_yaml_quotes};

#[derive(Default)]
pub(super) enum Block {
    // A diff hunk may start in the middle of a dependency list.
    #[default]
    Unknown,
    Dependencies,
    Metadata,
}

fn field_at<'a>(line: &'a str, indent: &str) -> Option<(&'a str, &'a str)> {
    let field = line.strip_prefix(indent)?;
    if field.starts_with(' ') {
        return None;
    }
    let (key, value) = field.split_once(':')?;
    Some((strip_yaml_quotes(key.trim_end()), value.trim()))
}

pub(super) fn update_cursor(cursor: &mut Cursor, line: &str) {
    if let Some((key, _)) = field_at(line, "    ") {
        cursor.pnpm_block = match key {
            "dependencies" | "optionalDependencies" => Block::Dependencies,
            _ => Block::Metadata,
        };
    }
    let trimmed = line.trim();
    if let LockVersionLine::Parsed(pkg, _) = parse_pnpm_pkg_at_version(trimmed) {
        cursor.package = Some(pkg);
    } else if let Some(pkg) = parse_pnpm_dep_block_key(trimmed) {
        cursor.package = Some(pkg.to_owned());
    }
}

pub(super) fn classify_version(hunk_index: usize, cursor: &Cursor, line: &str) -> LockVersionLine {
    let trimmed = line.trim();
    match parse_pnpm_pkg_at_version(trimmed) {
        LockVersionLine::NotVersion => {}
        other @ (LockVersionLine::Parsed(..) | LockVersionLine::Invalid) => return other,
    }
    let Some(rest) = trimmed.strip_prefix("version:") else {
        return classify_edge(&cursor.pnpm_block, line);
    };
    let unquoted = strip_yaml_quotes(rest.trim());
    let Some(ver) = parse_lock_semver(strip_pnpm_peers(unquoted)) else {
        return LockVersionLine::Invalid;
    };
    LockVersionLine::Parsed(cursor_key(hunk_index, cursor.package.as_deref()), ver)
}

fn classify_edge(block: &Block, line: &str) -> LockVersionLine {
    // Snapshot edges are six spaces deep. Importer dependencies at the same
    // depth open a mapping and carry their version on a separate line.
    let Some((name, raw)) = field_at(line, "      ") else {
        return LockVersionLine::NotVersion;
    };
    if raw.is_empty() || matches!(block, Block::Metadata) {
        return LockVersionLine::NotVersion;
    }
    if raw.contains("://") {
        return match (block, name) {
            // The source check validates registry tarballs even without a resolution header.
            (Block::Unknown, "tarball") => LockVersionLine::NotVersion,
            _ => LockVersionLine::Invalid,
        };
    }
    let value = strip_pnpm_peers(strip_yaml_quotes(raw));
    if matches!(block, Block::Unknown) && !looks_like_edge_value(value) {
        return LockVersionLine::NotVersion;
    }
    let version = value.trim_start_matches('v');
    // Keep edges separate from the package records they reference.
    match parse_lock_semver(version) {
        Some(ver) => LockVersionLine::Parsed(format!("edge:{name}"), ver),
        None => LockVersionLine::Invalid,
    }
}

pub(super) fn unparsed_edge_key(cursor: &Cursor, line: &str) -> Option<String> {
    if matches!(cursor.pnpm_block, Block::Metadata) {
        return None;
    }
    let (name, raw) = field_at(line, "      ")?;
    (!raw.is_empty()).then(|| format!("edge:{name}"))
}

fn looks_like_edge_value(value: &str) -> bool {
    let stripped = value.trim_start_matches(['"', '\'']);
    let candidate = stripped
        .rsplit_once('@')
        .map_or(stripped, |(_, rest)| rest)
        .trim_start_matches('v');
    candidate.starts_with(|c: char| c.is_ascii_digit())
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

fn strip_pnpm_peers(raw: &str) -> &str {
    raw.split('(').next().unwrap_or(raw)
}
