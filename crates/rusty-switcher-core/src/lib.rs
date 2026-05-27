//! Rusty Switcher Core
//!
//! Общая бизнес-логика переключения раскладок.

/// Проверка, что ядро работает
pub fn is_alive() -> bool {
    true
}

pub const MAX_PREVIOUS_WORD_CHARS: usize = 48;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutTarget {
    En,
    Ru,
}

impl LayoutTarget {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Ru => "ru",
        }
    }
}

pub fn convert_keyboard_layout(text: &str) -> String {
    convert_keyboard_layout_with_target(text).0
}

pub fn convert_keyboard_layout_with_target(text: &str) -> (String, LayoutTarget) {
    let source = detect_keyboard_layout_source(text);
    let target = match source {
        LayoutSource::Ru => LayoutTarget::En,
        LayoutSource::En => LayoutTarget::Ru,
    };
    let converted = text
        .chars()
        .map(|ch| match source {
            LayoutSource::Ru => map_ru_to_en(ch).unwrap_or(ch),
            LayoutSource::En => map_en_to_ru(ch).unwrap_or(ch),
        })
        .collect();
    (converted, target)
}

#[derive(Clone, Copy)]
enum LayoutSource {
    En,
    Ru,
}

fn detect_keyboard_layout_source(text: &str) -> LayoutSource {
    let mut latin = 0usize;
    let mut cyrillic = 0usize;

    for ch in text.chars() {
        let code = ch as u32;
        if (0x41..=0x5A).contains(&code) || (0x61..=0x7A).contains(&code) {
            latin += 1;
        } else if (0x410..=0x44F).contains(&code) || code == 0x401 || code == 0x451 {
            cyrillic += 1;
        }
    }

    if cyrillic > latin {
        LayoutSource::Ru
    } else {
        LayoutSource::En
    }
}

pub fn swap_case(text: &str) -> String {
    let mut result = String::new();

    for ch in text.chars() {
        let original = ch.to_string();
        let upper: String = ch.to_uppercase().collect();
        let lower: String = ch.to_lowercase().collect();

        if original == upper && original != lower {
            result.push_str(&lower);
        } else if original == lower && original != upper {
            result.push_str(&upper);
        } else {
            result.push(ch);
        }
    }

    result
}

pub fn trim_previous_word_copy(text: &str) -> String {
    let trimmed = text.trim_matches(|ch: char| ch.is_whitespace() || ch.is_control());
    if trimmed.chars().count() > MAX_PREVIOUS_WORD_CHARS {
        return String::new();
    }
    if trimmed
        .chars()
        .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return String::new();
    }
    trimmed.to_string()
}

fn map_en_to_ru(ch: char) -> Option<char> {
    Some(match ch {
        '`' => '\u{0451}',
        '~' => '\u{0401}',
        'q' => '\u{0439}',
        'Q' => '\u{0419}',
        'w' => '\u{0446}',
        'W' => '\u{0426}',
        'e' => '\u{0443}',
        'E' => '\u{0423}',
        'r' => '\u{043A}',
        'R' => '\u{041A}',
        't' => '\u{0435}',
        'T' => '\u{0415}',
        'y' => '\u{043D}',
        'Y' => '\u{041D}',
        'u' => '\u{0433}',
        'U' => '\u{0413}',
        'i' => '\u{0448}',
        'I' => '\u{0428}',
        'o' => '\u{0449}',
        'O' => '\u{0429}',
        'p' => '\u{0437}',
        'P' => '\u{0417}',
        '[' => '\u{0445}',
        '{' => '\u{0425}',
        ']' => '\u{044A}',
        '}' => '\u{042A}',
        'a' => '\u{0444}',
        'A' => '\u{0424}',
        's' => '\u{044B}',
        'S' => '\u{042B}',
        'd' => '\u{0432}',
        'D' => '\u{0412}',
        'f' => '\u{0430}',
        'F' => '\u{0410}',
        'g' => '\u{043F}',
        'G' => '\u{041F}',
        'h' => '\u{0440}',
        'H' => '\u{0420}',
        'j' => '\u{043E}',
        'J' => '\u{041E}',
        'k' => '\u{043B}',
        'K' => '\u{041B}',
        'l' => '\u{0434}',
        'L' => '\u{0414}',
        ';' => '\u{0436}',
        ':' => '\u{0416}',
        '\'' => '\u{044D}',
        '"' => '\u{042D}',
        'z' => '\u{044F}',
        'Z' => '\u{042F}',
        'x' => '\u{0447}',
        'X' => '\u{0427}',
        'c' => '\u{0441}',
        'C' => '\u{0421}',
        'v' => '\u{043C}',
        'V' => '\u{041C}',
        'b' => '\u{0438}',
        'B' => '\u{0418}',
        'n' => '\u{0442}',
        'N' => '\u{0422}',
        'm' => '\u{044C}',
        'M' => '\u{042C}',
        ',' => '\u{0431}',
        '<' => '\u{0411}',
        '.' => '\u{044E}',
        '>' => '\u{042E}',
        '/' => '.',
        '?' => ',',
        _ => return None,
    })
}

fn map_ru_to_en(ch: char) -> Option<char> {
    Some(match ch {
        '\u{0451}' => '`',
        '\u{0401}' => '~',
        '\u{0439}' => 'q',
        '\u{0419}' => 'Q',
        '\u{0446}' => 'w',
        '\u{0426}' => 'W',
        '\u{0443}' => 'e',
        '\u{0423}' => 'E',
        '\u{043A}' => 'r',
        '\u{041A}' => 'R',
        '\u{0435}' => 't',
        '\u{0415}' => 'T',
        '\u{043D}' => 'y',
        '\u{041D}' => 'Y',
        '\u{0433}' => 'u',
        '\u{0413}' => 'U',
        '\u{0448}' => 'i',
        '\u{0428}' => 'I',
        '\u{0449}' => 'o',
        '\u{0429}' => 'O',
        '\u{0437}' => 'p',
        '\u{0417}' => 'P',
        '\u{0445}' => '[',
        '\u{0425}' => '{',
        '\u{044A}' => ']',
        '\u{042A}' => '}',
        '\u{0444}' => 'a',
        '\u{0424}' => 'A',
        '\u{044B}' => 's',
        '\u{042B}' => 'S',
        '\u{0432}' => 'd',
        '\u{0412}' => 'D',
        '\u{0430}' => 'f',
        '\u{0410}' => 'F',
        '\u{043F}' => 'g',
        '\u{041F}' => 'G',
        '\u{0440}' => 'h',
        '\u{0420}' => 'H',
        '\u{043E}' => 'j',
        '\u{041E}' => 'J',
        '\u{043B}' => 'k',
        '\u{041B}' => 'K',
        '\u{0434}' => 'l',
        '\u{0414}' => 'L',
        '\u{0436}' => ';',
        '\u{0416}' => ':',
        '\u{044D}' => '\'',
        '\u{042D}' => '"',
        '\u{044F}' => 'z',
        '\u{042F}' => 'Z',
        '\u{0447}' => 'x',
        '\u{0427}' => 'X',
        '\u{0441}' => 'c',
        '\u{0421}' => 'C',
        '\u{043C}' => 'v',
        '\u{041C}' => 'V',
        '\u{0438}' => 'b',
        '\u{0418}' => 'B',
        '\u{0442}' => 'n',
        '\u{0422}' => 'N',
        '\u{044C}' => 'm',
        '\u{042C}' => 'M',
        '\u{0431}' => ',',
        '\u{0411}' => '<',
        '\u{044E}' => '.',
        '\u{042E}' => '>',
        '.' => '/',
        ',' => '?',
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_alive() {
        assert!(is_alive());
    }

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
