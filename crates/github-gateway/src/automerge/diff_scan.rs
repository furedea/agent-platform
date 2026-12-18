//! Category D unified-diff scanner for newly added linter/test suppression directives.
//!
//! Scans only added lines (`+` excluding `+++ `) in non-documentation files. Pattern scanning is
//! a defence-in-depth heuristic, not a formal proof.

/// Suppression directives that block auto-merge when added in a PR diff.
pub(crate) const DIRECTIVES: &[&str] = &[
    "# noqa",
    "# type: ignore",
    "#[allow(",
    "#[expect(",
    "@ts-ignore",
    "@ts-expect-error",
    "@ts-nocheck",
    "//nolint",
    "# pylint: disable",
    "# pyright: ignore",
    "eslint-disable",
    "pytest.mark.skip",
    "pytest.mark.xfail",
    "pytest.skip(",
    "unittest.skip",
    "describe.skip",
    "it.skip",
    "test.skip",
    "#[ignore]",
    "t.Skip(",
    "@Disabled",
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

/// Scans a unified diff for newly added suppression directives in non-documentation files.
pub(crate) fn scan_added_suppressions(diff: &str) -> Vec<SuppressionHit> {
    let mut hits = Vec::new();
    let mut current_path: Option<&str> = None;

    for line in diff.lines() {
        process_diff_line(line, &mut current_path, &mut hits);
    }
    hits
}

fn process_diff_line<'a>(
    line: &'a str,
    current_path: &mut Option<&'a str>,
    hits: &mut Vec<SuppressionHit>,
) {
    if let Some(rest) = line.strip_prefix("+++ b/") {
        *current_path = Some(rest);
        return;
    }
    if line == "+++ /dev/null" {
        *current_path = None;
        return;
    }
    if line.starts_with("+++ ") || line.starts_with("--- ") {
        return;
    }
    if let Some(hit) = match_added_line(line, *current_path) {
        hits.push(hit);
    }
}

fn match_added_line(line: &str, current_path: Option<&str>) -> Option<SuppressionHit> {
    let added = line.strip_prefix('+')?;
    let path = current_path.filter(|p| !is_doc_path(p))?;
    let &directive = DIRECTIVES.iter().find(|&&d| added.contains(d))?;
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
    fn ignores_doc_files_removed_lines_and_headers() {
        let diff = "\
--- a/docs/guide.md
+++ b/docs/guide.md
@@ -1 +1 @@
+# noqa
--- a/src/app.py
+++ b/src/app.py
@@ -1 +1 @@
-# noqa
 x = 1 # noqa
";
        assert!(scan_added_suppressions(diff).is_empty());
    }
}
