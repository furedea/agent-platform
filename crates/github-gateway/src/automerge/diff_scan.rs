//! Category D unified-diff scanner for newly added linter/test suppression directives.
//!
//! Tracks `diff --git` and `@@ ` hunk boundaries so added lines starting with `++ ` are scanned
//! as content rather than headers, and handles Git-quoted destination paths fail-closed.

/// Suppression directives (lowercase, whitespace-stripped) that block auto-merge when added in a PR diff.
pub(crate) const DIRECTIVES: &[&str] = &[
    "#noqa",
    "#type:ignore",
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
    "#[ignore",
    "t.skip(",
    "@disabled",
];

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
    let &directive = DIRECTIVES.iter().find(|&&d| compact.contains(d))?;
    Some(SuppressionHit {
        path: path.to_owned(),
        directive,
    })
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
