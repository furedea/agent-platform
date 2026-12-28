//! Linear-time, panic-free glob matching for repository-relative paths.
//!
//! Avoids compiling untrusted repository patterns into regular expressions (preventing `ReDoS`).
//! `**` matches zero or more path segments; `*` matches zero or more non-`/` characters within a
//! segment; `?` matches one non-`/` character within a segment.

/// Maximum length in bytes of a validated glob pattern.
pub(crate) const MAX_PATTERN_BYTES: usize = 256;
/// Maximum length in bytes of a path matched against a glob.
pub(crate) const MAX_PATH_BYTES: usize = 4096;

/// A validated glob pattern for repository-relative paths.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub(crate) struct Glob(String);

/// Why a string is not a valid [`Glob`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum GlobError {
    /// Unsupported syntax could silently miss a protected path.
    #[error("unsupported glob syntax")]
    Unsupported,
    /// The pattern is empty.
    #[error("glob pattern must not be empty")]
    Empty,
    /// The pattern exceeds [`MAX_PATTERN_BYTES`].
    #[error("glob pattern exceeds {MAX_PATTERN_BYTES} bytes")]
    TooLong,
    /// The pattern contains a control character.
    #[error("glob pattern must not contain control characters")]
    ControlChar,
    /// The pattern starts with `/`, which never matches a repository-relative path.
    #[error("glob pattern must not start with '/'")]
    LeadingSlash,
    /// The pattern ends with `/`, which never matches a repository-relative path.
    #[error("glob pattern must not end with '/'")]
    TrailingSlash,
    /// The pattern contains an empty segment (`//`), which never matches a repository-relative path.
    #[error("glob pattern must not contain empty segments ('//')")]
    EmptySegment,
    /// The pattern contains a `.` or `..` segment, which never matches a repository-relative path.
    #[error("glob pattern must not contain '.' or '..' segments")]
    DotSegment,
}

impl TryFrom<String> for Glob {
    type Error = GlobError;

    fn try_from(pattern: String) -> Result<Self, Self::Error> {
        Self::parse(pattern)
    }
}

impl Glob {
    /// Validates and constructs a [`Glob`].
    pub(crate) fn parse(pattern: impl Into<String>) -> Result<Self, GlobError> {
        parse_glob(pattern.into())
    }

    /// Whether `path` matches this glob.
    pub(crate) fn matches(&self, path: &str) -> bool {
        matches_glob(&self.0, path)
    }
}

fn parse_glob(pattern: String) -> Result<Glob, GlobError> {
    if pattern.is_empty() {
        return Err(GlobError::Empty);
    }
    if pattern.len() > MAX_PATTERN_BYTES {
        return Err(GlobError::TooLong);
    }
    if pattern.chars().any(char::is_control) {
        return Err(GlobError::ControlChar);
    }
    if pattern.starts_with('/') {
        return Err(GlobError::LeadingSlash);
    }
    if pattern.ends_with('/') {
        return Err(GlobError::TrailingSlash);
    }
    if pattern.contains("//") {
        return Err(GlobError::EmptySegment);
    }
    if pattern
        .split('/')
        .any(|segment| segment == "." || segment == "..")
    {
        return Err(GlobError::DotSegment);
    }
    if pattern.starts_with('!')
        || pattern.contains(['[', ']', '{', '}', '\\'])
        || pattern.trim().is_empty()
    {
        return Err(GlobError::Unsupported);
    }
    Ok(Glob(pattern))
}

/// Matches a repository-relative `path` against `pattern` in polynomial time without regexes.
pub(crate) fn matches_glob(pattern: &str, path: &str) -> bool {
    if pattern.is_empty() || pattern.len() > MAX_PATTERN_BYTES || path.len() > MAX_PATH_BYTES {
        return false;
    }
    let pattern_parts: Vec<&str> = pattern.split('/').collect();
    let target_parts: Vec<&str> = path.split('/').collect();

    let mut dp = vec![false; target_parts.len() + 1];
    if let Some(first) = dp.first_mut() {
        *first = true;
    }

    for part in pattern_parts {
        dp = step_dp(&dp, part, &target_parts);
    }
    dp.last().copied().unwrap_or(false)
}

fn step_dp(dp: &[bool], part: &str, target_parts: &[&str]) -> Vec<bool> {
    if part == "**" {
        return step_double_star(dp);
    }
    step_single_part(dp, part, target_parts)
}

fn step_double_star(dp: &[bool]) -> Vec<bool> {
    let mut seen = false;
    dp.iter()
        .map(|&matched| {
            seen |= matched;
            seen
        })
        .collect()
}

fn step_single_part(dp: &[bool], part: &str, target_parts: &[&str]) -> Vec<bool> {
    let mut next = vec![false; dp.len()];
    for (idx, seg) in target_parts.iter().enumerate() {
        let matched = dp.get(idx).copied().unwrap_or(false) && match_segment(part, seg);
        set_if(&mut next, idx + 1, matched);
    }
    next
}

fn set_if(slots: &mut [bool], idx: usize, value: bool) {
    if value && let Some(slot) = slots.get_mut(idx) {
        *slot = true;
    }
}

/// Mutable cursor state for wildcard matching inside one segment.
struct SegCursor {
    pat_idx: usize,
    seg_idx: usize,
    star_pat: Option<usize>,
    star_seg: usize,
}

fn step_cursor(cursor: &mut SegCursor, pattern_chars: &[char], seg_chars: &[char]) -> bool {
    match (
        pattern_chars.get(cursor.pat_idx),
        seg_chars.get(cursor.seg_idx),
    ) {
        (Some('*'), _) => record_star(cursor),
        (Some('?'), Some(_)) => advance_both(cursor),
        (Some(pc), Some(sc)) if pc == sc => advance_both(cursor),
        _ => backtrack_star(cursor),
    }
}

fn record_star(cursor: &mut SegCursor) -> bool {
    cursor.star_pat = Some(cursor.pat_idx);
    cursor.pat_idx += 1;
    cursor.star_seg = cursor.seg_idx;
    true
}

fn advance_both(cursor: &mut SegCursor) -> bool {
    cursor.pat_idx += 1;
    cursor.seg_idx += 1;
    true
}

fn backtrack_star(cursor: &mut SegCursor) -> bool {
    let Some(star_pat) = cursor.star_pat else {
        return false;
    };
    cursor.pat_idx = star_pat + 1;
    cursor.star_seg += 1;
    cursor.seg_idx = cursor.star_seg;
    true
}

/// Matches one path segment against one pattern segment (`*` and `?` only, no `/`).
fn match_segment(pat: &str, seg: &str) -> bool {
    let pattern_chars: Vec<char> = pat.chars().collect();
    let seg_chars: Vec<char> = seg.chars().collect();
    let mut cursor = SegCursor {
        pat_idx: 0,
        seg_idx: 0,
        star_pat: None,
        star_seg: 0,
    };

    while cursor.seg_idx < seg_chars.len() && step_cursor(&mut cursor, &pattern_chars, &seg_chars) {
    }
    if cursor.seg_idx < seg_chars.len() {
        return false;
    }
    while matches!(pattern_chars.get(cursor.pat_idx), Some('*')) {
        cursor.pat_idx += 1;
    }
    cursor.pat_idx == pattern_chars.len()
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn double_star_matches_zero_or_more_segments() {
        assert!(matches_glob("**/AGENTS.md", "AGENTS.md"));
        assert!(matches_glob("**/AGENTS.md", "agents/AGENTS.md"));
        assert!(matches_glob("**/AGENTS.md", "a/b/c/AGENTS.md"));
        assert!(!matches_glob("**/AGENTS.md", "AGENTS.md.bak"));
        assert!(matches_glob(
            ".github/workflows/**",
            ".github/workflows/ci.yml"
        ));
        assert!(matches_glob(
            ".github/workflows/**",
            ".github/workflows/sub/ci.yml"
        ));
    }

    #[test]
    fn single_star_and_question_stay_within_segment() {
        assert!(matches_glob("*.md", "README.md"));
        assert!(!matches_glob("*.md", "docs/README.md"));
        assert!(matches_glob("a?c", "abc"));
        assert!(!matches_glob("a?c", "a/c"));
        assert!(!matches_glob("a?c", "ac"));
    }

    #[test]
    fn star_retries_a_partial_suffix_without_crossing_a_separator() {
        assert!(matches_glob("pre*ab?", "preababc"));
        assert!(matches_glob("pre*ab?", "preabé"));
        assert!(!matches_glob("pre*ab?", "preab/abc"));
        assert!(!matches_glob("pre*ab?", "preabab"));
    }

    #[test]
    fn matching_enforces_inclusive_byte_limits_even_for_raw_patterns() {
        let pattern = "é".repeat(MAX_PATTERN_BYTES / 2);
        let oversized = format!("{pattern}a");
        assert!(matches_glob(&pattern, &pattern));
        assert!(!matches_glob(&oversized, &oversized));

        let path = "é".repeat(MAX_PATH_BYTES / 2);
        assert!(matches_glob("*", &path));
        assert!(!matches_glob("*", &format!("{path}a")));
        assert!(!matches_glob("", ""));
    }

    #[test]
    fn rejects_empty_control_or_oversized_patterns() {
        assert_eq!(Glob::parse(""), Err(GlobError::Empty));
        assert_eq!(Glob::parse("a\nb"), Err(GlobError::ControlChar));
        assert_eq!(
            Glob::parse("a".repeat(MAX_PATTERN_BYTES + 1)),
            Err(GlobError::TooLong)
        );
        assert!(Glob::parse("a".repeat(MAX_PATTERN_BYTES)).is_ok());
    }

    #[test]
    fn rejects_patterns_that_cannot_match_repo_relative_paths() {
        assert_eq!(Glob::parse("/secrets/**"), Err(GlobError::LeadingSlash));
        assert_eq!(Glob::parse("src/payments/"), Err(GlobError::TrailingSlash));
        assert_eq!(Glob::parse("a//b"), Err(GlobError::EmptySegment));
        assert_eq!(Glob::parse("./foo/**"), Err(GlobError::DotSegment));
        assert_eq!(Glob::parse("a/./b"), Err(GlobError::DotSegment));
        assert_eq!(Glob::parse("a/../b"), Err(GlobError::DotSegment));
        assert_eq!(Glob::parse("."), Err(GlobError::DotSegment));
        assert_eq!(Glob::parse("/"), Err(GlobError::LeadingSlash));
        assert!(Glob::parse("src/**").is_ok());
        assert!(Glob::parse("**/.*").is_ok());
    }

    #[test]
    fn unsupported_patterns_cannot_silently_miss_a_protected_path() {
        let patterns = ["!docs/**", "[ab].txt", "{a,b}.txt", "a\\b", "   "];
        assert!(
            patterns
                .into_iter()
                .all(|pattern| Glob::parse(pattern) == Err(GlobError::Unsupported))
        );
    }

    proptest! {
        #[test]
        fn recursive_blocks_cover_every_depth(parts in prop::collection::vec("[a-z]{1,6}",0..10)) {
            let suffix = parts.join("/");
            let path = if parts.is_empty() { "docs/a.md".to_owned() } else {format!("docs/{suffix}/a.md")};
            prop_assert!(Glob::parse("docs/**/*.md").unwrap().matches(&path));
            prop_assert!(!Glob::parse("docs/**/*.md").unwrap().matches(&format!("other/{path}")), "anchored");
        }

        #[test]
        fn matches_glob_is_total_and_deterministic(
            pat in "([a-z/*?.]{0,32})",
            path in "([a-z/.]{0,64})",
        ) {
            let first = matches_glob(&pat, &path);
            let second = matches_glob(&pat, &path);
            prop_assert_eq!(first, second);
        }
    }
}
