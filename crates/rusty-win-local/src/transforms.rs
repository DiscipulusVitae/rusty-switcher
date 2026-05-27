#[allow(unused_imports)]
pub(crate) use rusty_switcher_core::{
    convert_keyboard_layout, convert_keyboard_layout_with_target, swap_case,
    trim_previous_word_copy, LayoutTarget, MAX_PREVIOUS_WORD_CHARS,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_keyboard_layout_with_target() {
        let (ru_text, ru_target) = convert_keyboard_layout_with_target("ghbdtn");
        assert_eq!(ru_text, "\u{043F}\u{0440}\u{0438}\u{0432}\u{0435}\u{0442}");
        assert_eq!(ru_target, LayoutTarget::Ru);

        let (en_text, en_target) =
            convert_keyboard_layout_with_target("\u{0440}\u{0443}\u{0434}\u{0434}\u{0449}");
        assert_eq!(en_text, "hello");
        assert_eq!(en_target, LayoutTarget::En);
        assert_eq!(
            convert_keyboard_layout("ghbdtn"),
            "\u{043F}\u{0440}\u{0438}\u{0432}\u{0435}\u{0442}"
        );
    }

    #[test]
    fn swaps_case_for_latin_and_cyrillic() {
        assert_eq!(swap_case("Ab\u{0412}\u{0433}1"), "aB\u{0432}\u{0413}1");
    }

    #[test]
    fn trims_previous_word_copy_noise() {
        assert_eq!(
            trim_previous_word_copy("\r\n\u{0440}\u{0443}\u{0434}\u{0434}\u{0449}\n"),
            "\u{0440}\u{0443}\u{0434}\u{0434}\u{0449}"
        );
        assert_eq!(trim_previous_word_copy("abc def"), "");
        assert_eq!(
            trim_previous_word_copy(&"a".repeat(MAX_PREVIOUS_WORD_CHARS + 1)),
            ""
        );
    }
}
