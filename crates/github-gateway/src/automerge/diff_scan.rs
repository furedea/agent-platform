//! Category D unified-diff scanner for newly added linter/test suppression directives.
//!
//! Tracks `diff --git` and `@@ ` hunk boundaries so added lines starting with `++ ` are scanned
//! as content rather than headers, and handles Git-quoted destination paths fail-closed.

/// Suppression directives (lowercase, whitespace-stripped) that block auto-merge when added in a PR diff.
pub(crate) const DIRECTIVES: &[&str] = &[
    "#noqa",
    "#ruff:noqa",
    "#flake8:noqa",
    "#type:ignore",
    "#mypy:ignore-errors",
    "#nosec",
    "#pragma:nocover",
    "#fmt:off",
    "#[allow(",
    "#![allow(",
    "#[expect(",
    "#![expect(",
    "@ts-ignore",
    "@ts-expect-error",
    "@ts-nocheck",
    "//nolint",
    "#pylint:disable",
    "#pyright:ignore",
    "eslint-disable",
    "pytest.mark.skip",
    "pytest.mark.xfail",
    "pytest.skip(",
    "unittest.skip",
    "describe.skip",
    "it.skip",
    "test.skip",
    "xit(",
    "xdescribe(",
    "#[ignore",
    "t.skip(",
    "@disabled",
];

/// Directive literal reported for `cfg_attr`-gated suppressions.
const CFG_ATTR_DIRECTIVE: &str = "cfg_attr(";

/// Documentation file extensions excluded from suppression-directive scanning.
const DOC_EXTENSIONS: &[&str] = &[".md", ".mdx", ".txt", ".rst", ".adoc"];

/// One detected suppression directive in an added diff line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SuppressionHit {
    /// Repository-relative file path from the diff header.
    pub(crate) path: String,
    /// The matched directive literal.
    pub(crate) directive: &'static str,
}

/// A multi-line `cfg_attr` attribute being accumulated across consecutive added lines.
struct CfgAttrBuffer {
    path: String,
    text: String,
    lines: usize,
}

/// Maximum characters or added lines of one multi-line attribute tracked at a time.
const CFG_ATTR_MAX_CHARS: usize = 2048;
const CFG_ATTR_MAX_LINES: usize = 16;

struct ScanState<'a> {
    current_path: Option<&'a str>,
    in_hunk: bool,
    cfg_attr: Option<CfgAttrBuffer>,
}

/// Scans a unified diff for newly added suppression directives in non-documentation files.
pub(crate) fn scan_added_suppressions(diff: &str) -> Vec<SuppressionHit> {
    let mut hits = Vec::new();
    let mut state = ScanState {
        current_path: None,
        in_hunk: false,
        cfg_attr: None,
    };

    for line in diff.lines() {
        process_diff_line(line, &mut state, &mut hits);
    }
    flush_unterminated_cfg_attr(&mut state, &mut hits);
    hits
}

fn process_diff_line<'a>(line: &'a str, state: &mut ScanState<'a>, hits: &mut Vec<SuppressionHit>) {
    if line.starts_with("diff --git ") {
        flush_unterminated_cfg_attr(state, hits);
        state.current_path = None;
        state.in_hunk = false;
        return;
    }
    if line.starts_with("@@ ") {
        flush_unterminated_cfg_attr(state, hits);
        state.in_hunk = true;
        return;
    }
    if !state.in_hunk {
        flush_unterminated_cfg_attr(state, hits);
        update_header_path(line, state);
        return;
    }
    if let Some(hit) = advance_cfg_attr_with_context(line, state) {
        hits.push(hit);
    } else if let Some(hit) = match_added_line(line, state) {
        hits.push(hit);
    }
}

/// Advances an active multi-line `cfg_attr(` buffer across an unchanged context line in the same
/// hunk, so editing only the opening line of a benign attribute closes cleanly.
fn advance_cfg_attr_with_context(line: &str, state: &mut ScanState<'_>) -> Option<SuppressionHit> {
    let content = line.strip_prefix(' ')?;
    let compact: String = content
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .map(|ch| ch.to_ascii_lowercase())
        .collect();
    continue_cfg_attr(&compact, state)
}

fn flush_unterminated_cfg_attr(state: &mut ScanState<'_>, hits: &mut Vec<SuppressionHit>) {
    if let Some(buffer) = state.cfg_attr.take() {
        hits.push(hit_for(&buffer.path, CFG_ATTR_DIRECTIVE));
    }
}

fn update_header_path<'a>(line: &'a str, state: &mut ScanState<'a>) {
    if line == "+++ /dev/null" {
        state.current_path = None;
        return;
    }
    if let Some(rest) = line.strip_prefix("+++ b/") {
        state.current_path = Some(rest);
        return;
    }
    if let Some(rest) = line.strip_prefix("+++ \"b/") {
        state.current_path = Some(rest.strip_suffix('"').unwrap_or(rest));
        return;
    }
    if let Some(rest) = line.strip_prefix("+++ ") {
        state.current_path = Some(rest);
    }
}

fn match_added_line(line: &str, state: &mut ScanState<'_>) -> Option<SuppressionHit> {
    let added = line.strip_prefix('+')?;
    let path = state.current_path.filter(|p| !is_doc_path(p))?;
    let compact: String = added
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .map(|ch| ch.to_ascii_lowercase())
        .collect();
    if let Some(hit) = continue_cfg_attr(&compact, state) {
        return Some(hit);
    }
    if !compact.contains("cfg_attr(") {
        let directive = find_directive(&compact)?;
        return Some(hit_for(path, directive));
    }
    if contains_cfg_attr_suppression(&compact) {
        state.cfg_attr = None;
        return Some(hit_for(path, CFG_ATTR_DIRECTIVE));
    }
    remember_cfg_attr(compact, path, state)
}

fn remember_cfg_attr(
    compact: String,
    path: &str,
    state: &mut ScanState<'_>,
) -> Option<SuppressionHit> {
    if compact.contains(")]") {
        return None;
    }
    if compact.len() > CFG_ATTR_MAX_CHARS {
        return Some(hit_for(path, CFG_ATTR_DIRECTIVE));
    }
    state.cfg_attr = Some(CfgAttrBuffer {
        path: path.to_owned(),
        text: compact,
        lines: 1,
    });
    None
}

fn continue_cfg_attr(compact: &str, state: &mut ScanState<'_>) -> Option<SuppressionHit> {
    let mut next = state.cfg_attr.take()?;
    next.text.push_str(compact);
    next.lines += 1;
    if contains_cfg_attr_suppression(&next.text) {
        return Some(hit_for(&next.path, CFG_ATTR_DIRECTIVE));
    }
    if next.text.contains(")]") {
        return None;
    }
    if next.text.len() > CFG_ATTR_MAX_CHARS || next.lines >= CFG_ATTR_MAX_LINES {
        return Some(hit_for(&next.path, CFG_ATTR_DIRECTIVE));
    }
    state.cfg_attr = Some(next);
    None
}

fn contains_cfg_attr_suppression(compact: &str) -> bool {
    compact.contains("cfg_attr(")
        && DIRECTIVES.iter().any(|directive| {
            directive
                .strip_prefix("#[")
                .is_some_and(|marker| compact.contains(marker))
        })
}

fn hit_for(path: &str, directive: &'static str) -> SuppressionHit {
    SuppressionHit {
        path: path.to_owned(),
        directive,
    }
}

fn find_directive(compact: &str) -> Option<&'static str> {
    let cfg_attr = compact.contains("cfg_attr(")
        && (compact.contains("allow(")
            || compact.contains("expect(")
            || compact.contains("ignore"));
    if cfg_attr {
        return Some(CFG_ATTR_DIRECTIVE);
    }
    DIRECTIVES
        .iter()
        .copied()
        .find(|&directive| directive_present(directive, compact))
}

/// Whether `directive` is a standalone token rather than the tail of a longer identifier, so a
/// bare `xit(` does not match `exit(`.
fn directive_present(directive: &str, compact: &str) -> bool {
    if !matches!(directive, "xit(" | "xdescribe(") {
        return compact.contains(directive);
    }
    compact.match_indices(directive).any(|(idx, _)| {
        let before = idx.checked_sub(1).and_then(|i| compact.as_bytes().get(i));
        !before.is_some_and(|byte| is_identifier_byte(*byte))
    })
}

fn is_identifier_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn is_doc_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    DOC_EXTENSIONS.iter().any(|ext| lower.ends_with(ext))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_detects_directive(directive: &'static str) {
        let diff = format!("--- a/src/file.rs\n+++ b/src/file.rs\n@@ -1 +1 @@\n+{directive}\n");
        let hits = scan_added_suppressions(&diff);
        assert_eq!(
            hits,
            vec![SuppressionHit {
                path: "src/file.rs".to_owned(),
                directive,
            }]
        );
    }

    #[test]
    fn detects_every_directive_in_added_code_lines() {
        DIRECTIVES
            .iter()
            .copied()
            .for_each(assert_detects_directive);
    }

    #[test]
    fn detects_file_level_directives_and_disabled_tests() {
        assert_detects_directive("#ruff:noqa");
        assert_detects_directive("#flake8:noqa");
        assert_detects_directive("#mypy:ignore-errors");
        assert_detects_directive("#nosec");
        assert_detects_directive("#pragma:nocover");
        assert_detects_directive("#fmt:off");
        assert_detects_directive("xit(");
        assert_detects_directive("xdescribe(");
    }

    fn assert_cfg_attr_hit(diff: &str) {
        assert_eq!(
            scan_added_suppressions(diff),
            vec![SuppressionHit {
                path: "src/file.rs".to_owned(),
                directive: CFG_ATTR_DIRECTIVE,
            }],
            "{diff}"
        );
    }

    fn assert_detects_cfg_attr(line: &str) {
        assert_cfg_attr_hit(&format!(
            "--- a/src/file.rs\n+++ b/src/file.rs\n@@ -1 +1 @@\n+{line}\n"
        ));
    }

    #[test]
    fn detects_cfg_attr_gated_suppressions_only_with_a_suppressed_lint() {
        assert_detects_cfg_attr("#[cfg_attr(test, allow(dead_code))]");
        assert_detects_cfg_attr("#[cfg_attr(feature = \"x\", expect(unused))]");
        assert_detects_cfg_attr("#[cfg_attr(test, ignore)]");
        let benign = "--- a/src/file.rs\n+++ b/src/file.rs\n@@ -1 +1 @@\n+#[cfg_attr(test, derive(Debug))]\n";
        assert!(scan_added_suppressions(benign).is_empty());
    }

    #[test]
    fn disabled_tests_must_start_at_a_token_boundary() {
        let diff = "+++ b/src/app.js\n@@ -0,0 +1,3 @@\n+exit(1);\n+_xit();\n+my_xdescribe();\n";
        assert!(scan_added_suppressions(diff).is_empty());
        let diff = "+++ b/src/app.js\n@@ -0,0 +1,2 @@\n+run(); xit('case', fn);\n+{xdescribe('suite', fn);}\n";
        let hits = scan_added_suppressions(diff);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].directive, "xit(");
        assert_eq!(hits[1].directive, "xdescribe(");
    }

    fn padded_attribute(split: &str, size: usize) -> String {
        let prefix = "#[cfg_attr(";
        let padding = "a".repeat(size - prefix.len() - 1);
        let lines = 2 + split.matches('\n').count();
        format!(
            "+++ b/src/file.rs\n@@ -0,0 +1,{lines} @@\n+{prefix}{split}{padding},\n+derive(Debug))]\n"
        )
    }

    #[test]
    fn cfg_attr_buffer_allows_the_byte_limit_on_opening_and_continuation_lines() {
        let limit = CFG_ATTR_MAX_CHARS;
        assert!(scan_added_suppressions(&padded_attribute("", limit)).is_empty());
        assert_cfg_attr_hit(&padded_attribute("", limit + 1));
        assert!(scan_added_suppressions(&padded_attribute("\n+", limit)).is_empty());
        assert_cfg_attr_hit(&padded_attribute("\n+", limit + 1));
    }

    fn attribute_with_blank_lines(lines: usize) -> String {
        let padding = "+\n".repeat(lines - 2);
        format!(
            "+++ b/src/file.rs\n@@ -0,0 +1,{lines} @@\n+#[cfg_attr(test,\n{padding}+derive(Debug))]\n"
        )
    }

    #[test]
    fn benign_cfg_attr_must_close_by_the_line_limit() {
        let limit = CFG_ATTR_MAX_LINES;
        assert!(scan_added_suppressions(&attribute_with_blank_lines(limit)).is_empty());
        assert_cfg_attr_hit(&attribute_with_blank_lines(limit + 1));
    }

    #[test]
    fn scans_quoted_git_paths_and_plus_plus_lines_inside_hunks() {
        let diff = "\
diff --git a/docs/readme.md b/docs/readme.md
--- a/docs/readme.md
+++ b/docs/readme.md
@@ -1 +1 @@
+# noqa
diff --git \"a/src/caf\\303\\251.py\" \"b/src/caf\\303\\251.py\"
--- \"a/src/caf\\303\\251.py\"
+++ \"b/src/caf\\303\\251.py\"
@@ -1 +1 @@
+# noqa
diff --git a/src/app.js b/src/app.js
--- a/src/app.js
+++ b/src/app.js
@@ -1 +1 @@
+++ x; // eslint-disable-line
";
        let hits = scan_added_suppressions(diff);
        assert_eq!(
            hits,
            vec![
                SuppressionHit {
                    path: "src/caf\\303\\251.py".to_owned(),
                    directive: "#noqa",
                },
                SuppressionHit {
                    path: "src/app.js".to_owned(),
                    directive: "eslint-disable",
                },
            ]
        );
    }

    #[test]
    fn detects_cfg_attr_suppressions_split_across_added_lines() {
        let suppression = ["allow", "(dead_code)"].concat();
        let diff = format!(
            "--- a/src/file.rs\n+++ b/src/file.rs\n@@ -1,0 +1,4 @@\n+#[cfg_attr(\n+    test,\n+    {suppression}\n+)]\n"
        );
        assert_cfg_attr_hit(&diff);

        let benign = "--- a/src/file.rs\n+++ b/src/file.rs\n@@ -1,0 +1,4 @@\n+#[cfg_attr(\n+    test,\n+    derive(Debug)\n+)]\n";
        assert!(scan_added_suppressions(benign).is_empty());
    }

    #[test]
    fn detects_cfg_attr_suppression_across_blank_added_line() {
        let suppression = ["allow", "(dead_code)"].concat();
        let diff = format!(
            "--- a/src/file.rs\n+++ b/src/file.rs\n@@ -1,0 +1,5 @@\n+#[cfg_attr(\n+    test,\n+\n+    {suppression}\n+)]\n"
        );
        assert_cfg_attr_hit(&diff);

        let benign = "--- a/src/file.rs\n+++ b/src/file.rs\n@@ -1,0 +1,5 @@\n+#[cfg_attr(\n+    test,\n+\n+    derive(Debug)\n+)]\n";
        assert!(scan_added_suppressions(benign).is_empty());
    }

    #[test]
    fn fails_closed_on_padded_or_unterminated_cfg_attr() {
        let suppression = ["allow", "(dead_code)"].concat();
        let padding = "+    // padding\n".repeat(CFG_ATTR_MAX_LINES + 2);
        let padded = format!(
            "--- a/src/file.rs\n+++ b/src/file.rs\n@@ -1,0 +1,24 @@\n+#[cfg_attr(\n+    test,\n{padding}+    {suppression}\n+)]\n"
        );
        assert_cfg_attr_hit(&padded);

        let unterminated =
            "--- a/src/file.rs\n+++ b/src/file.rs\n@@ -1,0 +1,2 @@\n+#[cfg_attr(\n+    test,\n";
        assert_eq!(
            scan_added_suppressions(unterminated),
            vec![SuppressionHit {
                path: "src/file.rs".to_owned(),
                directive: CFG_ATTR_DIRECTIVE,
            }]
        );
    }

    #[test]
    fn a_benign_multiline_cfg_attr_closes_across_context_lines() {
        let diff = "--- a/src/file.rs\n+++ b/src/file.rs\n@@ -1,4 +1,4 @@\n+#[cfg_attr(\n     test,\n     derive(Debug)\n )]\n";
        assert!(scan_added_suppressions(diff).is_empty());
    }

    #[test]
    fn a_suppression_split_across_context_lines_is_still_detected() {
        let suppression = ["allow", "(dead_code)"].concat();
        let diff = format!(
            "--- a/src/file.rs\n+++ b/src/file.rs\n@@ -1,4 +1,4 @@\n+#[cfg_attr(\n     test,\n     {suppression}\n )]\n"
        );
        assert_cfg_attr_hit(&diff);
    }

    #[test]
    fn context_lines_keep_blank_lines_and_limit_fail_closed() {
        let suppression = ["allow", "(dead_code)"].concat();
        let blank = format!(
            "--- a/src/file.rs\n+++ b/src/file.rs\n@@ -1,4 +1,4 @@\n+#[cfg_attr(\n+    test,\n \n+    {suppression}\n+)]\n"
        );
        assert_cfg_attr_hit(&blank);
        let padding = "     // padding\n".repeat(CFG_ATTR_MAX_LINES + 2);
        let long = format!(
            "--- a/src/file.rs\n+++ b/src/file.rs\n@@ -1,0 +1,24 @@\n+#[cfg_attr(\n+    test,\n{padding}+    {suppression}\n+)]\n"
        );
        assert_cfg_attr_hit(&long);
        let unterminated = "--- a/src/file.rs\n+++ b/src/file.rs\n@@ -1,4 +1,4 @@\n+#[cfg_attr(\n     test,\n     derive(Debug)\n";
        assert_eq!(
            scan_added_suppressions(unterminated),
            vec![SuppressionHit {
                path: "src/file.rs".to_owned(),
                directive: CFG_ATTR_DIRECTIVE,
            }]
        );
    }

    #[test]
    fn ignores_doc_files_removed_lines_and_headers() {
        let diff = "\
diff --git a/docs/guide.md b/docs/guide.md
--- a/docs/guide.md
+++ b/docs/guide.md
@@ -1 +1 @@
+# noqa
diff --git a/src/app.py b/src/app.py
--- a/src/app.py
+++ b/src/app.py
@@ -1 +1 @@
-# noqa
 x = 1 # noqa
";
        assert!(scan_added_suppressions(diff).is_empty());
    }
}
