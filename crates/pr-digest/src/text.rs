//! Untrusted text never supplies a link target, shell argument or Markdown delimiter.

pub(crate) fn clean(input: &str, limit: usize) -> String {
    let normalized: String = input.chars().map(neutralize).collect();
    normalized
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(limit)
        .collect::<String>()
        .trim_end()
        .to_owned()
}

fn neutralize(ch: char) -> char {
    match ch {
        c if c.is_control()
            || matches!(c,
                '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'
            ) =>
        {
            ' '
        }
        '`' => '｀',
        '[' => '［',
        ']' => '］',
        '<' => '＜',
        '>' => '＞',
        '*' => '＊',
        '_' => '＿',
        '~' => '～',
        '|' => '｜',
        '#' => '＃',
        '\\' => '＼',
        '&' => '＆',
        c => c,
    }
}

#[cfg(test)]
mod tests {
    use super::clean;
    use proptest::prelude::*;

    #[test]
    fn normalizes_spaces_and_bounds_multibyte_text() {
        assert_eq!(clean("  a\r\n\u{202e} \t b  ", 3), "a b");
        assert_eq!(clean(" あい う", 3), "あい");
        assert_eq!(clean("あいうえ", 3), "あいう");
        assert_eq!(clean("hi", 0), "");
    }

    proptest! {
        #[test]
        fn single_line_bounded_and_idempotent(input in ".*", limit in 0..128usize) {
            let value=clean(&input,limit);
            prop_assert!(value.chars().count()<=limit);
            prop_assert!(!value.chars().any(char::is_control));
            prop_assert!(!value.contains(['`','[',']','<','>','|','*','_','~','#','\\','&']));
            prop_assert_eq!(clean(&value,limit),value);
        }
    }
}
