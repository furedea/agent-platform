//! Path classification against the hard-coded A/B/C floors and repository `blocked_paths`.

use github_gateway_protocol::AutoMergeCategory;

use super::floors::{BLOCKED_PATHS, SECRET_SEGMENT_WORDS};
use super::glob::{Glob, MAX_PATH_BYTES, matches_glob};

/// Classifies `path` against the hard-coded A/B/C floors only.
///
/// Unprintable paths (control characters or bidirectional overrides) and paths exceeding
/// [`MAX_PATH_BYTES`] always return [`AutoMergeCategory::Permission`] (fail-closed).
pub(crate) fn classify_floor(path: &str) -> Option<AutoMergeCategory> {
    if path.len() > MAX_PATH_BYTES || has_unprintable(path) || has_secret_segment_word(path) {
        return Some(AutoMergeCategory::Permission);
    }
    if let Some((category, _)) = BLOCKED_PATHS
        .iter()
        .find(|(_, pattern)| matches_glob(pattern, path))
    {
        return Some(*category);
    }
    None
}

/// Classifies `path` against the hard-coded floors first, then `blocked_paths`.
///
/// Because floors run first, adding `blocked_paths` can only add blocks and never weaken or
/// reclassify a floor block.
pub(crate) fn classify_path(path: &str, extra_blocked: &[Glob]) -> Option<AutoMergeCategory> {
    if let Some(category) = classify_floor(path) {
        return Some(category);
    }
    if extra_blocked.iter().any(|glob| glob.matches(path)) {
        return Some(AutoMergeCategory::Eligibility);
    }
    None
}

/// Classifies a changed file, checking both `path` and `previous_path` (for renames/copies).
/// Returns the highest-severity (lowest enum ordinal: A < B < C < D < E) category if either blocks.
pub(crate) fn classify_change(
    path: &str,
    previous_path: Option<&str>,
    extra_blocked: &[Glob],
) -> Option<AutoMergeCategory> {
    let current = classify_path(path, extra_blocked);
    let previous = previous_path.and_then(|prev| classify_path(prev, extra_blocked));
    match (current, previous) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) | (None, Some(a)) => Some(a),
        (None, None) => None,
    }
}

fn has_unprintable(path: &str) -> bool {
    path.chars()
        .any(|ch| ch.is_control() || is_bidi_control(ch))
}

fn is_bidi_control(ch: char) -> bool {
    matches!(
        ch,
        '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}' | '\u{061C}'
    )
}

fn has_secret_segment_word(path: &str) -> bool {
    path.split('/').any(|seg| {
        let lower = seg.to_ascii_lowercase();
        SECRET_SEGMENT_WORDS.iter().any(|word| lower.contains(word))
    })
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn classifies_category_a_b_c_and_allowed_paths() {
        assert_eq!(
            classify_floor(".github/workflows/ci.yml"),
            Some(AutoMergeCategory::Permission)
        );
        assert_eq!(
            classify_floor(".github/auto_merge.json"),
            Some(AutoMergeCategory::Permission)
        );
        assert_eq!(
            classify_floor(".github/auto-merge.json"),
            Some(AutoMergeCategory::Permission)
        );
        assert_eq!(
            classify_floor("crates/github-gateway/src/lib.rs"),
            Some(AutoMergeCategory::Permission)
        );
        assert_eq!(
            classify_floor("src/oauth_helper.rs"),
            Some(AutoMergeCategory::Permission)
        );
        assert_eq!(
            classify_floor("src/SecretStore.ts"),
            Some(AutoMergeCategory::Permission)
        );
        assert_eq!(
            classify_floor("auth/package.json"),
            Some(AutoMergeCategory::Permission)
        );
        assert_eq!(
            classify_floor("CODEOWNERS"),
            Some(AutoMergeCategory::Permission)
        );
        assert_eq!(
            classify_floor("agents/skills/dev/SKILL.md"),
            Some(AutoMergeCategory::Behavior)
        );
        assert_eq!(
            classify_floor("docs/AGENTS.md"),
            Some(AutoMergeCategory::Behavior)
        );
        assert_eq!(
            classify_floor("flake.lock"),
            Some(AutoMergeCategory::Dependency)
        );
        assert_eq!(classify_floor("docs/guide.md"), None);
    }

    #[test]
    fn blocks_dotfiles_and_build_configs() {
        assert_eq!(
            classify_floor(".cargo/config.toml"),
            Some(AutoMergeCategory::Permission)
        );
        assert_eq!(
            classify_floor(".envrc"),
            Some(AutoMergeCategory::Permission)
        );
        assert_eq!(
            classify_floor(".ls-lint.yml"),
            Some(AutoMergeCategory::Behavior)
        );
        assert_eq!(
            classify_floor(".unknown-tool/config.toml"),
            Some(AutoMergeCategory::Behavior)
        );
    }

    fn assert_behavior(path: &str) {
        assert_eq!(
            classify_floor(path),
            Some(AutoMergeCategory::Behavior),
            "{path}"
        );
    }

    #[test]
    fn blocks_non_dotfile_linter_configs() {
        [
            "ruff.toml",
            "web/biome.json",
            "pyrightconfig.json",
            "pytest.ini",
            "tox.ini",
            "mypy.ini",
            "setup.cfg",
            "tsconfig.json",
            "web/tsconfig.build.json",
            "vitest.config.ts",
            "jest.config.js",
        ]
        .into_iter()
        .for_each(assert_behavior);
    }

    #[test]
    fn rename_from_blocked_path_stays_blocked() {
        assert_eq!(
            classify_change("docs/notes.md", Some(".github/workflows/ci.yml"), &[]),
            Some(AutoMergeCategory::Permission)
        );
    }

    #[test]
    fn unprintable_path_is_blocked_as_permission() {
        assert_eq!(
            classify_floor("docs/\u{202E}guide.md"),
            Some(AutoMergeCategory::Permission)
        );
    }

    #[test]
    fn only_paths_beyond_the_byte_limit_fail_closed_for_length() {
        let path = "é".repeat(MAX_PATH_BYTES / 2);
        assert_eq!(classify_floor(&path), None);
        assert_eq!(
            classify_floor(&format!("{path}a")),
            Some(AutoMergeCategory::Permission)
        );
    }

    fn lockfile_blocked_everywhere(pattern: &str) -> bool {
        let sample = pattern.trim_start_matches("**/");
        classify_floor(sample) == Some(AutoMergeCategory::Dependency)
            && classify_floor(&format!("sub/{sample}")) == Some(AutoMergeCategory::Dependency)
    }

    #[test]
    fn every_lockfile_pattern_is_blocked_by_floor() {
        use crate::automerge::floors::LOCKFILE_PATTERNS;

        assert!(
            LOCKFILE_PATTERNS
                .iter()
                .all(|&pattern| lockfile_blocked_everywhere(pattern))
        );
    }

    proptest! {
        #[test]
        fn blocked_paths_never_weaken_floor_blocks(
            path in "[a-zA-Z0-9._/-]{1,64}",
            extra in proptest::collection::vec("[a-z0-9*/._-]{1,24}", 0..8),
        ) {
            let globs: Vec<Glob> = extra
                .into_iter()
                .filter_map(|p| Glob::parse(p).ok())
                .collect();
            let floor = classify_floor(&path);
            let combined = classify_path(&path, &globs);
            if let Some(floor_cat) = floor {
                prop_assert_eq!(combined, Some(floor_cat));
            }
        }
    }
}
