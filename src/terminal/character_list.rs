//! Parser for the glyph sheet character lists (`saiksistt-*.txt`).
//!
//! Each line of the file is one row of the sheet. Every character fills the next slot, in order.
//! Newlines only separate rows and are not slots. Two escapes exist: `\u{HEX}` for a code point
//! and `\\` for a backslash. The code point `U+10FFFD` marks an empty slot.

use std::{collections::HashMap, fmt, str::Chars};

/// Code point that marks a slot with no character mapped to it.
pub const EMPTY_SLOT_CODE_POINT: char = '\u{10FFFD}';

/// Why a character list could not be parsed. Every variant carries the 1-based line number.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CharacterListError {
    /// A backslash was followed by something other than `\` or `u`.
    UnknownEscape {
        /// Line of the bad escape.
        line: usize,
        /// The character after the backslash.
        escape: char,
    },
    /// The line ended right after a backslash.
    DanglingBackslash {
        /// Line of the bad escape.
        line: usize,
    },
    /// A `\u` escape was not written as `\u{HEX}`.
    MalformedUnicodeEscape {
        /// Line of the bad escape.
        line: usize,
    },
    /// The text between the braces of a `\u{...}` escape is not a hexadecimal number.
    BadHexadecimalValue {
        /// Line of the bad escape.
        line: usize,
        /// The text found between the braces.
        digits: String,
    },
    /// The hexadecimal value is not a Unicode scalar value.
    InvalidCodePoint {
        /// Line of the bad escape.
        line: usize,
        /// The rejected value.
        value: u32,
    },
}

impl fmt::Display for CharacterListError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownEscape { line, escape } => {
                write!(formatter, "line {line}: unknown escape `\\{escape}`")
            }
            Self::DanglingBackslash { line } => {
                write!(formatter, "line {line}: backslash at the end of the line")
            }
            Self::MalformedUnicodeEscape { line } => {
                write!(formatter, "line {line}: expected `\\u{{HEX}}`")
            }
            Self::BadHexadecimalValue { line, digits } => {
                write!(
                    formatter,
                    "line {line}: `{digits}` is not a hexadecimal number"
                )
            }
            Self::InvalidCodePoint { line, value } => {
                write!(
                    formatter,
                    "line {line}: U+{value:X} is not a valid code point"
                )
            }
        }
    }
}

impl std::error::Error for CharacterListError {}

/// Parses a character list into one entry per sheet slot.
///
/// `None` marks an empty slot. The slot index is the position in the returned list.
///
/// # Errors
/// Returns [`CharacterListError`] for an unknown escape, a malformed `\u{HEX}`, or a value that
/// is not a Unicode scalar value.
pub fn parse_character_list(text: &str) -> Result<Vec<Option<char>>, CharacterListError> {
    // An editor-added byte order mark would otherwise become slot 0 and shift every glyph.
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let mut slots = Vec::new();
    for (line_index, line) in text.lines().enumerate() {
        parse_line(line, line_index + 1, &mut slots)?;
    }
    Ok(slots)
}

/// The first row (1-based line number and its slot count) whose slot count is not
/// `row_length`, or `None` if every row fits. Lines that fail to parse are skipped, since
/// [`parse_character_list`] reports those.
///
/// Used to point at the line to fix when a list does not match its sheet, for example after a
/// stray invisible character was typed into it.
pub fn first_row_with_wrong_length(text: &str, row_length: usize) -> Option<(usize, usize)> {
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    text.lines().enumerate().find_map(|(line_index, line)| {
        let line_number = line_index + 1;
        let mut row = Vec::new();
        parse_line(line, line_number, &mut row).ok()?;
        (row.len() != row_length).then_some((line_number, row.len()))
    })
}

/// Maps each character to its first slot. Later duplicates are ignored.
pub fn first_slot_per_character(slots: &[Option<char>]) -> HashMap<char, u32> {
    let mut slot_by_character = HashMap::new();
    for (index, slot) in slots.iter().enumerate() {
        let Ok(slot_index) = u32::try_from(index) else {
            // The cell data texture stores slots as u32, so later slots stay unmapped.
            break;
        };
        if let Some(character) = slot {
            slot_by_character.entry(*character).or_insert(slot_index);
        }
    }
    slot_by_character
}

fn parse_line(
    line: &str,
    line_number: usize,
    slots: &mut Vec<Option<char>>,
) -> Result<(), CharacterListError> {
    let mut characters = line.chars();
    while let Some(character) = characters.next() {
        let resolved = if character == '\\' {
            parse_escape(&mut characters, line_number)?
        } else {
            character
        };
        slots.push((resolved != EMPTY_SLOT_CODE_POINT).then_some(resolved));
    }
    Ok(())
}

fn parse_escape(characters: &mut Chars<'_>, line: usize) -> Result<char, CharacterListError> {
    match characters.next() {
        Some('\\') => Ok('\\'),
        Some('u') => parse_unicode_escape(characters, line),
        Some(escape) => Err(CharacterListError::UnknownEscape { line, escape }),
        None => Err(CharacterListError::DanglingBackslash { line }),
    }
}

fn parse_unicode_escape(
    characters: &mut Chars<'_>,
    line: usize,
) -> Result<char, CharacterListError> {
    if characters.next() != Some('{') {
        return Err(CharacterListError::MalformedUnicodeEscape { line });
    }
    let mut digits = String::new();
    loop {
        match characters.next() {
            Some('}') => break,
            Some(digit) => digits.push(digit),
            None => return Err(CharacterListError::MalformedUnicodeEscape { line }),
        }
    }
    let value = u32::from_str_radix(&digits, 16)
        .map_err(|_| CharacterListError::BadHexadecimalValue { line, digits })?;
    char::from_u32(value).ok_or(CharacterListError::InvalidCodePoint { line, value })
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST_8X8: &str = include_str!("../../assets/fonts/saiksistt/saiksistt-8x8.txt");
    const LIST_8X16: &str = include_str!("../../assets/fonts/saiksistt/saiksistt-8x16.txt");
    const LIST_16X16: &str = include_str!("../../assets/fonts/saiksistt/saiksistt-16x16.txt");
    const LIST_16X32: &str = include_str!("../../assets/fonts/saiksistt/saiksistt-16x32.txt");
    const PNG_8X8: &[u8] = include_bytes!("../../assets/fonts/saiksistt/saiksistt-8x8.png");
    const PNG_8X16: &[u8] = include_bytes!("../../assets/fonts/saiksistt/saiksistt-8x16.png");
    const PNG_16X16: &[u8] = include_bytes!("../../assets/fonts/saiksistt/saiksistt-16x16.png");
    const PNG_16X32: &[u8] = include_bytes!("../../assets/fonts/saiksistt/saiksistt-16x32.png");

    fn png_height(png: &[u8]) -> u32 {
        let height_bytes: [u8; 4] = png[20..24].try_into().unwrap();
        u32::from_be_bytes(height_bytes)
    }

    #[test]
    fn real_8x16_list_has_expected_slots() {
        let slots = parse_character_list(LIST_8X16).unwrap();
        assert_eq!(slots.len(), 880);
        assert_eq!(slots[65], Some('A'));
        assert_eq!(slots[32], Some(' '));
        assert_eq!(slots[92], Some('\\'));
        assert_eq!(slots[0], Some('\u{0}'));
        assert_eq!(slots[255], Some('\u{A0}'));
        assert_eq!(slots[219], Some('█'));
        assert!(slots.iter().any(Option::is_none));
    }

    #[test]
    fn real_lists_match_sheet_rows() {
        let cases = [
            (LIST_8X8, PNG_8X8, 8),
            (LIST_8X16, PNG_8X16, 16),
            (LIST_16X16, PNG_16X16, 16),
            (LIST_16X32, PNG_16X32, 32),
        ];
        for (list, png, cell_height) in cases {
            let slots = parse_character_list(list).unwrap();
            let rows = png_height(png) / cell_height;
            assert_eq!(slots.len(), rows as usize * 16);
        }
    }

    #[test]
    fn escapes_and_empty_slots() {
        let slots = parse_character_list("a\\\\\\u{41}\\u{10FFFD}\r\nb").unwrap();
        assert_eq!(
            slots,
            vec![Some('a'), Some('\\'), Some('A'), None, Some('b')]
        );
    }

    #[test]
    fn newlines_are_not_slots() {
        assert_eq!(parse_character_list("ab\ncd\n").unwrap().len(), 4);
    }

    #[test]
    fn byte_order_mark_is_not_a_slot() {
        assert_eq!(
            parse_character_list("\u{FEFF}ab").unwrap(),
            vec![Some('a'), Some('b')]
        );
    }

    #[test]
    fn row_with_a_stray_character_is_found() {
        let text = "ab\nc\u{200B}d\nef";
        assert_eq!(first_row_with_wrong_length(text, 2), Some((2, 3)));
        assert_eq!(first_row_with_wrong_length("ab\ncd", 2), None);
    }

    #[test]
    fn real_lists_have_full_rows() {
        for text in [
            include_str!("../../assets/fonts/saiksistt/saiksistt-8x8.txt"),
            include_str!("../../assets/fonts/saiksistt/saiksistt-8x16.txt"),
            include_str!("../../assets/fonts/saiksistt/saiksistt-16x16.txt"),
            include_str!("../../assets/fonts/saiksistt/saiksistt-16x32.txt"),
        ] {
            assert_eq!(first_row_with_wrong_length(text, 16), None);
        }
    }

    #[test]
    fn unknown_escape_reports_line() {
        let error = parse_character_list("ab\n\\n").unwrap_err();
        assert_eq!(
            error,
            CharacterListError::UnknownEscape {
                line: 2,
                escape: 'n'
            }
        );
    }

    #[test]
    fn bad_hexadecimal_and_bad_shape_are_errors() {
        assert!(matches!(
            parse_character_list("\\u{zz}"),
            Err(CharacterListError::BadHexadecimalValue { line: 1, .. })
        ));
        assert_eq!(
            parse_character_list("\\u41"),
            Err(CharacterListError::MalformedUnicodeEscape { line: 1 })
        );
        assert_eq!(
            parse_character_list("\\u{41"),
            Err(CharacterListError::MalformedUnicodeEscape { line: 1 })
        );
        assert_eq!(
            parse_character_list("x\\"),
            Err(CharacterListError::DanglingBackslash { line: 1 })
        );
        assert_eq!(
            parse_character_list("\\u{D800}"),
            Err(CharacterListError::InvalidCodePoint {
                line: 1,
                value: 0xD800
            })
        );
    }

    #[test]
    fn duplicate_characters_keep_first_slot() {
        let slots = vec![Some('a'), None, Some('b'), Some('a')];
        let map = first_slot_per_character(&slots);
        assert_eq!(map.get(&'a'), Some(&0));
        assert_eq!(map.get(&'b'), Some(&2));
        assert_eq!(map.len(), 2);
    }

    #[test]
    fn slots_beyond_sixteen_bits_stay_mapped() {
        let slot_count = 70_000;
        let slots: Vec<Option<char>> = (0x1_0000..0x1_0000 + slot_count)
            .map(char::from_u32)
            .collect();
        let map = first_slot_per_character(&slots);
        let last_character = char::from_u32(0x1_0000 + slot_count - 1).unwrap();
        assert_eq!(map.get(&last_character), Some(&(slot_count - 1)));
        assert_eq!(map.len(), 70_000);
    }
}
