//! Validation rules for pull request and issue bodies.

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
    has_visible_text: bool,
    code_fence: Option<(char, usize)>,
}

fn visit(state: &mut BodyState, line: &str) {
    if let Some((ch, len)) = state.code_fence {
        state.visible += usize::from(state.depth == 0);
        state.code_fence = (!closes_fence(line, ch, len)).then_some((ch, len));
        return;
    }
    if let Some(fence) = fence_marker(line) {
        state.visible += usize::from(state.depth == 0);
        state.code_fence = Some(fence);
        return;
    }
    let saw_tag = apply_details_tags(line, state);
    state.visible += usize::from((!saw_tag && state.depth == 0) || state.has_visible_text);
}

fn apply_details_tags(line: &str, state: &mut BodyState) -> bool {
    state.saw_tag = false;
    state.has_visible_text = false;
    let lower = line.to_ascii_lowercase();
    let mut cursor = 0;
    while let Some(next) = scan_tag(&lower, cursor, state) {
        cursor = next;
    }
    state.saw_tag
}

fn scan_tag(lower: &str, cursor: usize, state: &mut BodyState) -> Option<usize> {
    let rest = &lower[cursor..];
    let offset = rest.find(['<', '`']);
    observe_text(state, offset.map_or(rest, |i| &rest[..i]));
    let offset = offset?;
    let index = cursor + offset;
    if rest[offset..].starts_with('`') {
        let count = rest[offset..].chars().take_while(|&c| c == '`').count();
        let end = closing_backticks(&rest[offset..], count).map_or(count, |e| e + count);
        observe_text(state, &rest[offset..offset + end]);
        return Some(index + end);
    }
    let Some((length, open)) = details_tag(&lower[index..]) else {
        observe_text(state, "<");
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

fn observe_text(state: &mut BodyState, text: &str) {
    state.has_visible_text |= state.depth == 0 && text.chars().any(|c| !c.is_whitespace());
}

fn closing_backticks(rest: &str, count: usize) -> Option<usize> {
    rest.char_indices().skip(count).find_map(|(i, c)| {
        let run = rest[i..].chars().take_while(|&c| c == '`').count();
        (c == '`' && !rest[..i].ends_with('`') && run == count).then_some(i)
    })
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

fn fence_marker(line: &str) -> Option<(char, usize)> {
    let trimmed = line.trim_start();
    let ch = trimmed.chars().next().filter(|&c| c == '`' || c == '~')?;
    let len = trimmed.chars().take_while(|&c| c == ch).count();
    (len >= 3).then_some((ch, len))
}

fn closes_fence(line: &str, ch: char, len: usize) -> bool {
    let trimmed = line.trim_start();
    let run = trimmed.chars().take_while(|&c| c == ch).count();
    run >= len && trimmed[run..].trim().is_empty()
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

/// A body with no hiragana or katakana outside fenced code blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BodyNotJapaneseError;

impl Display for BodyNotJapaneseError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "body must be written in Japanese (include hiragana or katakana outside fenced code blocks)"
        )
    }
}

impl std::error::Error for BodyNotJapaneseError {}

/// Checks that `body` has hiragana or katakana outside fenced code blocks.
pub(crate) fn validate_japanese_body(body: &str) -> Result<(), BodyNotJapaneseError> {
    if contains_japanese_outside_code_fences(body) {
        Ok(())
    } else {
        Err(BodyNotJapaneseError)
    }
}

fn contains_japanese_outside_code_fences(body: &str) -> bool {
    let mut fence = None;
    body.lines().any(|line| scan_kana_line(&mut fence, line))
}

fn scan_kana_line(fence: &mut Option<(char, usize)>, line: &str) -> bool {
    if let Some((ch, len)) = *fence {
        *fence = (!closes_fence(line, ch, len)).then_some((ch, len));
        return false;
    }
    if let Some(marker) = fence_marker(line) {
        *fence = Some(marker);
        return false;
    }
    line.chars().any(is_kana)
}

fn is_kana(c: char) -> bool {
    matches!(c, '\u{3040}'..='\u{309F}' | '\u{30A0}'..='\u{30FF}')
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn arbitrary_body() -> impl Strategy<Value = String> {
        proptest::collection::vec(any::<char>(), 0..=80)
            .prop_map(|chars| chars.into_iter().collect())
    }

    fn markup_body() -> impl Strategy<Value = String> {
        const MARKUP_ALPHABET: &[char] = &[
            '<', '>', '/', 'd', 'e', 't', 'a', 'i', 'l', 's', 'D', 'E', 'T', 'A', 'I', 'L', 'S',
            '`', '~', '\n', ' ', '\t', '\r', 'x', 'é', '日', '🦀',
        ];
        proptest::collection::vec(prop::sample::select(MARKUP_ALPHABET), 0..=120)
            .prop_map(|chars| chars.into_iter().collect())
    }

    fn plain_line() -> impl Strategy<Value = String> {
        const PLAIN_ALPHABET: &[char] =
            &['a', 'b', 'c', 'x', '0', '1', '-', '_', ' ', '\t', 'é', '日'];
        proptest::collection::vec(prop::sample::select(PLAIN_ALPHABET), 0..=20)
            .prop_map(|chars| chars.into_iter().collect())
    }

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
    fn only_non_whitespace_outside_details_makes_a_tag_line_visible() {
        let visible = count_visible_pr_body_lines;
        assert_eq!(visible(" \t<details>text</details>  "), 0);
        assert_eq!(visible("\u{3000}<details>text</details>"), 0);
        assert_eq!(visible("<details>text</details> after"), 1);
        assert_eq!(visible("`code`<details>text</details>"), 1);
    }

    fn assert_literal_consumed(literal: &str) {
        let line = format!("{literal}<details>");
        let mut state = BodyState::default();
        let next = scan_tag(&line, 0, &mut state).unwrap();

        assert_eq!(line.get(next..), Some("<details>"), "{literal}");
        assert!(state.has_visible_text);
    }

    #[test]
    fn scanning_literal_markup_advances_to_the_next_tag() {
        ["<", "`", "`<details>`", "例 ``<details>``"]
            .into_iter()
            .for_each(assert_literal_consumed);
    }

    #[test]
    fn inline_code_ends_before_a_real_details_tag() {
        let body = "例 ``<details>``<details>\nhidden\n</details>\nafter";
        assert_eq!(count_visible_pr_body_lines(body), 2);
    }

    #[test]
    fn kana_counts_only_after_a_matching_fence_closes_without_trailing_text() {
        let body = |marker: &str| format!("~~~~rust\n{marker}\nかな");
        assert_not_japanese(&body("~~~"));
        assert_not_japanese(&body("````"));
        assert_not_japanese(&body("~~~~ text"));
        assert_not_japanese(&body(""));
        assert!(validate_japanese_body(&body("~~~~")).is_ok());
        assert!(validate_japanese_body(&body("  ~~~~~ \t")).is_ok());
    }

    #[test]
    fn details_inside_a_code_fence_does_not_hide_later_lines() {
        let body = "```\n<details>\n```\nafter\n";
        assert_eq!(count_visible_pr_body_lines(body), 4);
    }

    #[test]
    fn japanese_bodies_with_hiragana_katakana_and_punctuation_are_accepted() {
        assert!(validate_japanese_body("変更しました").is_ok());
        assert!(validate_japanese_body("テスト").is_ok());
        assert!(validate_japanese_body("変更しました、確認してください。").is_ok());
    }

    fn assert_not_japanese(body: &str) {
        let error = validate_japanese_body(body).unwrap_err();
        assert_eq!(
            error.to_string(),
            "body must be written in Japanese (include hiragana or katakana outside fenced code blocks)"
        );
    }

    #[test]
    fn english_only_and_kanji_only_bodies_are_refused() {
        assert_not_japanese("English only");
        assert_not_japanese("変更完了");
    }

    #[test]
    fn kana_inside_a_fenced_code_block_does_not_count() {
        assert_not_japanese("English\n```\nひらがな\n```\n");
        assert_not_japanese("English\n~~~text\nテスト\n~~~\n");
        assert!(validate_japanese_body("テスト\n```\nEnglish\n```\n").is_ok());
        assert!(validate_japanese_body("テスト\n~~~\nEnglish\n~~~\n").is_ok());
    }

    #[test]
    fn kana_inside_details_counts_but_kana_inside_its_code_block_does_not() {
        assert!(validate_japanese_body("English\n<details>\n日本語です\n</details>").is_ok());
        assert!(
            validate_japanese_body("English\n<details>\n```\n日本語です\n```\n</details>").is_err()
        );
    }

    #[test]
    fn japanese_check_and_visible_line_limit_are_independent() {
        let japanese_long = "行です\n".repeat(41);
        assert!(validate_japanese_body(&japanese_long).is_ok());
        assert!(validate_pr_body_length(&japanese_long).is_err());
        let japanese_short = "行です\n".repeat(40);
        assert!(validate_japanese_body(&japanese_short).is_ok());
        assert!(validate_pr_body_length(&japanese_short).is_ok());
        let english_short = numbered_lines(40);
        assert!(validate_japanese_body(&english_short).is_err());
        assert!(validate_pr_body_length(&english_short).is_ok());
    }

    #[test]
    fn details_corner_cases_are_visible() {
        let inline = format!("Use `<details>` for logs.\n{}", numbered_lines(41));
        assert_eq!(count_visible_pr_body_lines(&inline), 42);
        let fence = format!("````\n```\n<details>\n```\n````\n{}", numbered_lines(41));
        assert!(validate_pr_body_length(&fence).is_err());
        assert_eq!(count_visible_pr_body_lines("text <details></details>"), 1);
    }

    proptest! {
        #[test]
        fn visible_count_never_exceeds_total_lines(body in arbitrary_body()) {
            let visible = count_visible_pr_body_lines(&body);

            prop_assert!(visible <= body.lines().count());
        }

        #[test]
        fn markup_and_unicode_never_panic(body in markup_body()) {
            let visible = count_visible_pr_body_lines(&body);

            prop_assert!(visible <= body.lines().count());
            let _ = validate_pr_body_length(&body);
            let _ = validate_japanese_body(&body);
        }

        #[test]
        fn details_block_of_plain_lines_does_not_increase_visible_count(
            before in proptest::collection::vec(plain_line(), 0..=20),
            inner in proptest::collection::vec(plain_line(), 0..=30),
            after in proptest::collection::vec(plain_line(), 0..=20),
        ) {
            let outer_lines = before.len() + after.len();
            let details = format!("<details>\n{}\n</details>", inner.join("\n"));
            let body = before
                .into_iter()
                .chain([details])
                .chain(after)
                .collect::<Vec<_>>()
                .join("\n");
            let visible = count_visible_pr_body_lines(&body);

            prop_assert!(visible <= outer_lines);
            prop_assert!(visible <= body.lines().count());
        }

        #[test]
        fn validation_agrees_with_the_visible_line_limit(body in arbitrary_body()) {
            let visible = count_visible_pr_body_lines(&body);
            let validated = validate_pr_body_length(&body);

            prop_assert_eq!(validated.is_ok(), visible <= MAX_VISIBLE_PR_BODY_LINES);
            if let Err(error) = validated {
                prop_assert_eq!(error.visible, visible);
            }
        }
    }
}
