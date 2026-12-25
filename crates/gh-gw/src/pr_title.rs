//! Client-side title policy for pull requests, whose titles become squash commit subjects.

use github_gateway_protocol::Title;

use crate::failure::Failure;

/// Use ASCII as a deterministic check without parsing the commit subject.
pub(crate) fn validate_pr_title(title: Title) -> Result<Title, Failure> {
    if !title.as_str().is_ascii() {
        return Err(Failure::usage(
            "PR title must be an English Conventional Commit subject using only ASCII characters",
        ));
    }
    Ok(title)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn validate(text: &str) -> Result<Title, Failure> {
        validate_pr_title(Title::try_from(text.to_owned()).unwrap())
    }

    fn assert_accepted(text: &str) {
        assert_eq!(validate(text).unwrap().as_str(), text);
    }

    fn assert_usage_error(text: &str) {
        assert!(matches!(validate(text), Err(Failure::Usage(_))), "{text:?}");
    }

    #[test]
    fn english_titles_keep_their_punctuation_and_do_not_require_a_prefix() {
        assert_accepted("feat(scope)!: change the API");
        assert_accepted("chore(deps): bump foo from 1.0.0 to 1.0.1");
        assert_accepted("Handle ~ and ! in paths");
    }

    #[test]
    fn japanese_scripts_and_non_ascii_punctuation_are_usage_errors() {
        assert_usage_error("ひらがな");
        assert_usage_error("カタカナ");
        assert_usage_error("漢字");
        assert_usage_error("fix: parse 日本語 input");
        assert_usage_error("docs： update README");
        assert_usage_error("fix: rename café");
        assert_usage_error("fix: trim\u{3000}spaces");
        assert_usage_error("fix: handle \u{80}");
    }

    proptest! {
        #[test]
        fn printable_ascii_titles_pass_unchanged(text in "[ -~]{1,256}") {
            let title = validate(&text).unwrap();
            prop_assert_eq!(title.as_str(), text);
        }

        #[test]
        fn one_non_ascii_character_anywhere_is_rejected(
            prefix in "[ -~]{0,127}",
            ch in prop::char::range('\u{80}', char::MAX),
            suffix in "[ -~]{0,128}",
        ) {
            let text = format!("{prefix}{ch}{suffix}");
            prop_assert!(matches!(validate(&text), Err(Failure::Usage(_))));
        }
    }
}
