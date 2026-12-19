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

struct ScanState<'a> {
    current_path: Option<&'a str>,
    in_hunk: bool,
}

/// Scans a unified diff for newly added suppression directives in non-documentation files.
pub(crate) fn scan_added_suppressions(diff: &str) -> Vec<SuppressionHit> {
    let mut hits = Vec::new();
    let mut state = ScanState {
        current_path: None,
        in_hunk: false,
    };

    for line in diff.lines() {
        process_diff_line(line, &mut state, &mut hits);
    }
    hits
}

fn process_diff_line<'a>(line: &'a str, state: &mut ScanState<'a>, hits: &mut Vec<SuppressionHit>) {
    if line.starts_with("diff --git ") {
        state.current_path = None;
        state.in_hunk = false;
        return;
    }
    if line.starts_with("@@ ") {
        state.in_hunk = true;
        return;
    }
    if !state.in_hunk {
        update_header_path(line, state);
        return;
    }
    if let Some(hit) = match_added_line(line, state.current_path) {
        hits.push(hit);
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

fn match_added_line(line: &str, current_path: Option<&str>) -> Option<SuppressionHit> {
    let added = line.strip_prefix('+')?;
    let path = current_path.filter(|p| !is_doc_path(p))?;
    let compact: String = added
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .map(|ch| ch.to_ascii_lowercase())
        .collect();
    let directive = find_directive(&compact)?;
    Some(SuppressionHit {
        path: path.to_owned(),
        directive,
    })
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

    fn assert_detects_cfg_attr(line: &str) {
        let diff = format!("--- a/src/file.rs\n+++ b/src/file.rs\n@@ -1 +1 @@\n+{line}\n");
        assert_eq!(
            scan_added_suppressions(&diff),
            vec![SuppressionHit {
                path: "src/file.rs".to_owned(),
                directive: CFG_ATTR_DIRECTIVE,
            }],
            "{line}"
        );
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
    fn does_not_match_identifier_suffixes() {
        let diff = "--- a/src/file.rs\n+++ b/src/file.rs\n@@ -1 +1 @@\n+std::process::exit(1);\n";
        assert!(scan_added_suppressions(diff).is_empty());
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
