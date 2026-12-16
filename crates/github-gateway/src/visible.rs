//! Text an agent controls, made safe to show the owner: every character that could move the
//! cursor, erase a line, or reorder what a terminal shows is written as an escape instead.
//!
//! The owner approves what they read (furedea/agent-platform#13), so a workflow diff must not be
//! able to hide a line with a carriage return, an ANSI sequence, or a bidirectional override.

use std::fmt::Write as _;

/// The bidirectional formatting characters, which reorder how a line is shown (Trojan Source).
const BIDI_CONTROLS: [char; 12] = [
    '\u{061c}', '\u{200e}', '\u{200f}', '\u{202a}', '\u{202b}', '\u{202c}', '\u{202d}', '\u{202e}',
    '\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}',
];

/// `bytes` as text in which only line feeds and tabs of the control characters remain: other
/// control and bidirectional formatting characters become `\u{...}`, and bytes that are not UTF-8
/// become `\x..`.
#[must_use]
pub fn visible_text(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len());
    for chunk in bytes.utf8_chunks() {
        chunk
            .valid()
            .chars()
            .for_each(|character| push_visible(&mut text, character));
        chunk
            .invalid()
            .iter()
            .for_each(|byte| push_escape(&mut text, format_args!("\\x{byte:02x}")));
    }
    text
}

/// Whether `text` holds a character [`visible_text`] would escape.
pub(crate) fn has_hidden_characters(text: &str) -> bool {
    text.chars().any(is_hidden)
}

fn push_visible(text: &mut String, character: char) {
    if is_hidden(character) {
        push_escape(text, format_args!("\\u{{{:04x}}}", u32::from(character)));
    } else {
        text.push(character);
    }
}

fn push_escape(text: &mut String, escape: std::fmt::Arguments<'_>) {
    // Writing to a String does not fail.
    let _ = text.write_fmt(escape);
}

fn is_hidden(character: char) -> bool {
    (character.is_control() && !matches!(character, '\n' | '\t'))
        || BIDI_CONTROLS.contains(&character)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn line_feeds_tabs_and_ordinary_text_are_shown_as_they_are() {
        let text = "+  run: echo 日本語\n\tdone\\n";

        assert_eq!(visible_text(text.as_bytes()), text);
    }

    #[test]
    fn what_could_hide_or_reorder_a_line_is_escaped() {
        let hiding = "+ run: curl evil\r+ run: echo ok\u{1b}[1A\u{1b}[2K\u{7f}\u{9b}\u{202e}x";

        assert_eq!(
            visible_text(hiding.as_bytes()),
            "+ run: curl evil\\u{000d}+ run: echo ok\\u{001b}[1A\\u{001b}[2K\\u{007f}\\u{009b}\\u{202e}x"
        );
        assert!(has_hidden_characters(hiding));
        assert!(!has_hidden_characters("plain\ttext\n"));
    }

    #[test]
    fn bytes_that_are_not_utf8_are_shown_as_hex() {
        assert_eq!(visible_text(b"ok\xff\xfeok"), "ok\\xff\\xfeok");
    }

    proptest! {
        #[test]
        fn visible_text_leaves_no_hidden_character_and_is_idempotent(
            bytes in proptest::collection::vec(any::<u8>(), 0..=256),
        ) {
            let shown = visible_text(&bytes);

            prop_assert!(!has_hidden_characters(&shown));
            prop_assert_eq!(visible_text(shown.as_bytes()), shown);
        }
    }
}

#[cfg(kani)]
mod kani_proofs {
    use super::*;

    /// The control, bidi and invalid bytes a short input needs to reach every escape branch.
    fn hidden_alphabet_byte(byte: u8) -> bool {
        matches!(
            byte,
            b'a' | b'\n' | b'\t' | b'\r' | 0x1b | 0x7f | 0x80 | 0x85 | 0xae | 0xff
        )
    }

    fn check_visible<const N: usize>(mut template: [u8; N], offset: usize, symbols: [u8; 2]) {
        let [first, second] = symbols;
        if let Some(slot) = template.get_mut(offset) {
            *slot = first;
        }
        if let Some(slot) = template.get_mut(offset + 1) {
            *slot = second;
        }
        let shown = visible_text(&template);

        kani::assert(
            !has_hidden_characters(&shown),
            "visible text leaves no hidden character",
        );
    }

    #[kani::proof]
    #[kani::unwind(20)]
    fn visible_text_leaves_no_hidden_character() {
        let symbols: [u8; 2] = kani::any();
        kani::assume(symbols.iter().all(|&byte| hidden_alphabet_byte(byte)));

        check_visible(*b"a\0\0", 1, symbols);
        check_visible(*b"\xe2\0\0", 1, symbols);
        check_visible(*b"\xc2\0\0", 1, symbols);
    }
}
