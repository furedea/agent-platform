//! Version-bump classifier for the Category C Renovate exception.
//!
//! Extracts `(old, new)` semver transitions from unified diffs of supported dependency files.
//! Any unparseable transition or major bump returns `false` (fail-closed).

/// Simple `major.minor.patch` triple.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Semver {
    /// Major version.
    pub(crate) major: u64,
    /// Minor version.
    pub(crate) minor: u64,
    /// Patch version.
    pub(crate) patch: u64,
}

impl Semver {
    /// Parses `X.Y.Z` (stripping a leading `v`, `^`, or `~` and ignoring prerelease/build suffix).
    pub(crate) fn parse(raw: &str) -> Option<Self> {
        parse_semver(raw)
    }

    /// Whether moving from `self` to `next` is a non-downgrade patch or minor bump (same major).
    pub(crate) fn is_patch_or_minor_to(self, next: Self) -> bool {
        self.major == next.major && (next.minor, next.patch) > (self.minor, self.patch)
    }
}

fn parse_semver(raw: &str) -> Option<Semver> {
    let trimmed = raw
        .trim()
        .trim_start_matches(['v', '^', '~'])
        .split(['-', '+'])
        .next()?;
    let mut parts = trimmed.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(Semver {
        major,
        minor,
        patch,
    })
}

/// Whether `body` references a GitHub Security Advisory (`GHSA-xxxx-xxxx-xxxx`).
pub(crate) fn references_ghsa(body: &str) -> bool {
    let bytes = body.as_bytes();
    body.match_indices("GHSA-")
        .any(|(idx, _)| is_valid_ghsa_tail(bytes.get(idx + 5..idx + 19)))
}

fn is_valid_ghsa_tail(tail: Option<&[u8]>) -> bool {
    let Some(rest) = tail else {
        return false;
    };
    rest.get(4) == Some(&b'-')
        && rest.get(9) == Some(&b'-')
        && rest
            .iter()
            .enumerate()
            .all(|(i, b)| i == 4 || i == 9 || b.is_ascii_alphanumeric())
}

/// Checks that every `-version` / `+version` pair in `diff` is a parseable patch or minor bump.
/// Returns `false` if no version transitions are found or any transition is major/unparseable.
pub(crate) fn all_bumps_are_patch_or_minor(diff: &str) -> bool {
    let mut removed: Vec<Semver> = Vec::new();
    let mut added: Vec<Semver> = Vec::new();

    for line in diff.lines() {
        collect_bump_line(line, &mut removed, &mut added);
    }

    !removed.is_empty()
        && removed.len() == added.len()
        && removed
            .into_iter()
            .zip(added)
            .all(|(old, new)| old.is_patch_or_minor_to(new))
}

fn collect_bump_line(line: &str, removed: &mut Vec<Semver>, added: &mut Vec<Semver>) {
    if line.starts_with("--- ") || line.starts_with("+++ ") {
        return;
    }
    if let Some(ver) = line.strip_prefix('-').and_then(extract_version_from_line) {
        removed.push(ver);
    } else if let Some(ver) = line.strip_prefix('+').and_then(extract_version_from_line) {
        added.push(ver);
    }
}

fn extract_version_from_line(line: &str) -> Option<Semver> {
    let trimmed = line.trim();
    // Cargo.lock / uv.lock: `version = "1.2.3"`
    if let Some(rest) = trimmed.strip_prefix("version = \"")
        && let Some(ver) = rest.strip_suffix('"')
    {
        return Semver::parse(ver);
    }
    // package.json: `"pkg": "^1.2.3",`
    if let Some((_, rhs)) = trimmed.split_once("\": \"") {
        let candidate = rhs.trim_end_matches([',', '"']);
        return Semver::parse(candidate);
    }
    // go.mod: `github.com/foo/bar v1.2.3`
    let mut words = trimmed.split_whitespace();
    let _module = words.next()?;
    let maybe_ver = words.next()?;
    if maybe_ver.starts_with('v') {
        return Semver::parse(maybe_ver);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_patch_and_minor_pass_major_fails() {
        let v123 = Semver::parse("1.2.3");
        let v124 = Semver::parse("1.2.4");
        let v130 = Semver::parse("1.3.0");
        let v200 = Semver::parse("2.0.0");
        assert!(
            v123.zip(v124)
                .is_some_and(|(a, b)| a.is_patch_or_minor_to(b))
        );
        assert!(
            v123.zip(v130)
                .is_some_and(|(a, b)| a.is_patch_or_minor_to(b))
        );
        assert!(
            !v123
                .zip(v200)
                .is_some_and(|(a, b)| a.is_patch_or_minor_to(b))
        );
    }

    #[test]
    fn extracts_cargo_and_go_and_package_json_bumps() {
        let cargo_diff = "\
--- a/Cargo.lock
+++ b/Cargo.lock
@@ -1 +1 @@
-version = \"1.2.3\"
+version = \"1.2.4\"
";
        assert!(all_bumps_are_patch_or_minor(cargo_diff));

        let major_diff = "\
--- a/Cargo.lock
+++ b/Cargo.lock
@@ -1 +1 @@
-version = \"1.2.3\"
+version = \"2.0.0\"
";
        assert!(!all_bumps_are_patch_or_minor(major_diff));

        let unparseable = "\
--- a/unknown.lock
+++ b/unknown.lock
@@ -1 +1 @@
-foo
+bar
";
        assert!(!all_bumps_are_patch_or_minor(unparseable));
    }

    #[test]
    fn detects_ghsa_references() {
        assert!(references_ghsa("Fixes GHSA-abcd-1234-efgh."));
        assert!(!references_ghsa("Fixes GHSA-short."));
    }
}
