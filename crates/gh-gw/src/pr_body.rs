//! The visible-length rule for pull request bodies.

use std::fmt::Display;

/// The most visible lines a pull request body may have outside `<details>`.
pub(crate) const MAX_VISIBLE_PR_BODY_LINES: usize = 40;

/// A pull request body with too many visible lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PrBodyTooLongError {
    /// The number of visible lines counted.
    pub(crate) visible: usize,
}

impl Display for PrBodyTooLongError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "PR body has {} visible lines outside <details> (limit: {}); \
             fold long tables or logs into <details>...</details>",
            self.visible, MAX_VISIBLE_PR_BODY_LINES
        )
    }
}

impl std::error::Error for PrBodyTooLongError {}

/// Counts the lines of `body` that are not inside `<details>` or a fenced code block.
pub(crate) fn count_visible_pr_body_lines(body: &str) -> usize {
    let mut state = BodyState::default();
    for line in body.lines() {
        visit(&mut state, line);
    }
    state.visible
}

#[derive(Default)]
struct BodyState {
    visible: usize,
    depth: usize,
    saw_tag: bool,
    code_fence: Option<char>,
}

fn visit(state: &mut BodyState, line: &str) {
    if let Some(open) = state.code_fence {
        state.visible += usize::from(state.depth == 0);
        state.code_fence = (fence_char(line) != Some(open)).then_some(open);
        return;
    }
    if let Some(open) = fence_char(line) {
        state.visible += usize::from(state.depth == 0);
        state.code_fence = Some(open);
        return;
    }
    let saw_tag = apply_details_tags(line, state);
    state.visible += usize::from(!saw_tag && state.depth == 0);
}

fn apply_details_tags(line: &str, state: &mut BodyState) -> bool {
    state.saw_tag = false;
    let lower = line.to_ascii_lowercase();
    let mut cursor = 0;
    while let Some(next) = scan_tag(&lower, cursor, state) {
        cursor = next;
    }
    state.saw_tag
}

fn scan_tag(lower: &str, cursor: usize, state: &mut BodyState) -> Option<usize> {
    let offset = lower[cursor..].find('<')?;
    let index = cursor + offset;
    let Some((length, open)) = details_tag(&lower[index..]) else {
        return Some(index + 1);
    };
    state.saw_tag = true;
    if open {
        state.depth += 1;
    } else {
        state.depth = state.depth.saturating_sub(1);
    }
    Some(index + length)
}

fn details_tag(rest: &str) -> Option<(usize, bool)> {
    if is_details_open(rest) {
        Some(("<details".len(), true))
    } else if rest.starts_with("</details>") {
        Some(("</details>".len(), false))
    } else {
        None
    }
}

fn fence_char(line: &str) -> Option<char> {
    let trimmed = line.trim_start();
    if trimmed.starts_with("```") {
        Some('`')
    } else if trimmed.starts_with("~~~") {
        Some('~')
    } else {
        None
    }
}

fn is_details_open(rest: &str) -> bool {
    let Some(tail) = rest.strip_prefix("<details") else {
        return false;
    };
    tail.is_empty() || tail.starts_with(|c: char| c == '>' || c.is_whitespace())
}

/// Checks that `body` has no more than [`MAX_VISIBLE_PR_BODY_LINES`] visible lines.
pub(crate) fn validate_pr_body_length(body: &str) -> Result<(), PrBodyTooLongError> {
    let visible = count_visible_pr_body_lines(body);
    if visible > MAX_VISIBLE_PR_BODY_LINES {
        Err(PrBodyTooLongError { visible })
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numbered_lines(count: usize) -> String {
        "line\n".repeat(count)
    }

    #[test]
    fn forty_visible_lines_are_allowed() {
        assert_eq!(count_visible_pr_body_lines(&numbered_lines(40)), 40);
        assert!(validate_pr_body_length(&numbered_lines(40)).is_ok());
    }

    #[test]
    fn forty_one_visible_lines_are_refused() {
        let error = validate_pr_body_length(&numbered_lines(41)).unwrap_err();
        assert_eq!(error.visible, 41);
        assert_eq!(
            error.to_string(),
            "PR body has 41 visible lines outside <details> (limit: 40); \
             fold long tables or logs into <details>...</details>"
        );
    }

    #[test]
    fn lines_inside_details_are_not_visible() {
        let body = format!(
            "{}<details>\n{} </details>\n",
            numbered_lines(20),
            numbered_lines(100)
        );
        assert_eq!(count_visible_pr_body_lines(&body), 20);
        assert!(validate_pr_body_length(&body).is_ok());
    }

    #[test]
    fn details_variants_are_hidden() {
        assert_eq!(
            count_visible_pr_body_lines("<details open>\ninside\n</details>"),
            0
        );
        assert_eq!(
            count_visible_pr_body_lines("<DETAILS>\ninside\n</DETAILS>"),
            0
        );
        assert_eq!(
            count_visible_pr_body_lines("<details>\n<details>\nnested\n</details>\n</details>"),
            0
        );
        assert_eq!(count_visible_pr_body_lines("<details>x</details>"), 0);
        assert_eq!(
            count_visible_pr_body_lines("<details>x</details>\nafter"),
            1
        );
    }

    #[test]
    fn details_inside_a_code_fence_does_not_hide_later_lines() {
        let body = "```\n<details>\n```\nafter\n";
        assert_eq!(count_visible_pr_body_lines(body), 4);
    }
}
