//! Hyphenation points of words, found with Liang's patterns as TeX uses them.
//!
//! A [`Hyphenator`] holds a pattern trie and a table of exception words. Wrapping text in
//! [`BreakMode::Hyphenate`](super::BreakMode::Hyphenate) asks one for the places where a word may
//! be split across two lines. The American English patterns are built in; see
//! [`Hyphenator::english_us`]. The pattern file and its license are named in `CREDITS.md`.

use std::{
    collections::HashMap,
    error::Error,
    fmt,
    sync::{Arc, OnceLock},
};

use bevy::prelude::*;

const ENGLISH_US_SOURCE: &str = include_str!("../../assets/hyphenation/hyph-en-us.tex");

/// Letters needed before the first break of a word, the TeX default for English.
const MINIMUM_LETTERS_BEFORE_BREAK: usize = 2;
/// Letters needed after the last break of a word, the TeX default for English.
const MINIMUM_LETTERS_AFTER_BREAK: usize = 3;

const ALPHABET: &str = "abcdefghijklmnopqrstuvwxyz";
/// The symbol of the word boundary dot in a pattern. The letters a to z are 0 to 25.
const DOT_SYMBOL: usize = 26;
const SYMBOL_COUNT: usize = 27;
/// A child slot that holds no node. The root is never a child, so 0 can mean none.
const NO_NODE: usize = 0;

const PATTERNS_COMMAND: &str = "\\patterns";
const HYPHENATION_COMMAND: &str = "\\hyphenation";

/// Why a TeX pattern source could not become a [`Hyphenator`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum HyphenationError {
    /// The source has no `\patterns{...}` block.
    MissingPatternsBlock,
    /// A command is not followed by an opening brace.
    MissingOpeningBrace {
        /// The command, such as `\patterns`.
        command: &'static str,
    },
    /// A block has no closing brace.
    UnclosedBlock {
        /// The command whose block is not closed.
        command: &'static str,
    },
    /// A pattern holds a character other than the lowercase letters a to z, the digits 0 to 9,
    /// and a `'.'` at its start or end, or it holds no letter.
    InvalidPattern {
        /// The pattern as written.
        pattern: String,
    },
    /// An exception word is empty, holds a character other than letters and `'-'`, or has a
    /// leading, trailing, or doubled `'-'`.
    InvalidExceptionWord {
        /// The word as written.
        word: String,
    },
}

impl fmt::Display for HyphenationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingPatternsBlock => write!(formatter, "the source has no \\patterns block"),
            Self::MissingOpeningBrace { command } => {
                write!(formatter, "{command} is not followed by an opening brace")
            }
            Self::UnclosedBlock { command } => {
                write!(formatter, "the block of {command} has no closing brace")
            }
            Self::InvalidPattern { pattern } => {
                write!(formatter, "the pattern '{pattern}' is not valid")
            }
            Self::InvalidExceptionWord { word } => {
                write!(formatter, "the exception word '{word}' is not valid")
            }
        }
    }
}

impl Error for HyphenationError {}

/// Finds the places where a word may be split across two lines.
///
/// A word needs at least 2 letters before the first break and at least 3 letters after the last
/// one. A hyphenator never changes after it is built, and cloning one is cheap: the clones share
/// the same patterns, so load them once and clone the hyphenator into every
/// [`WrapRules`](super::WrapRules) that needs it. A loaded hyphenator frees its patterns when its
/// last clone is dropped; the built-in English one lives for the whole program. Two hyphenators
/// are equal only when they share the same patterns, so a clone equals its original and two
/// separately loaded hyphenators never do, even from the same source. Load once (for example
/// into a `Resource`) and clone from there: rules rebuilt from a fresh load every frame compare
/// unequal and look changed every frame.
///
/// A hyphenator may have a [`name`](Self::name), given by [`Hyphenators::add`]. Savestates keep
/// only that name, so a [`WrappedText`](super::WrappedText) whose rules use a named hyphenator
/// comes back with the same patterns, as long as the game adds them to [`Hyphenators`] again at
/// startup. A hyphenator without a name is not saved: after a load its rules hyphenate
/// nothing, and one warning is logged.
///
/// ```ignore
/// let patterns = Hyphenator::from_tex_patterns(&source)?;
/// let rules = WrapRules::hyphenated().with_hyphenator(patterns.clone());
/// ```
#[derive(Clone)]
pub struct Hyphenator {
    data: Arc<HyphenatorData>,
    name: Option<Arc<str>>,
}

/// The name of the built-in American English hyphenator in [`Hyphenators`].
const ENGLISH_US_NAME: &str = "en-US";

/// The named hyphenators of a game, so savestates can refer to patterns by name.
///
/// The built-in American English patterns are in it from the start, as `"en-US"`. Add your own
/// in a startup system; a savestate stores only the name, so every game start must add the same
/// names again before a save is loaded. The registry itself is not saved.
///
/// ```ignore
/// fn setup(mut hyphenators: ResMut<Hyphenators>, mut commands: Commands) -> Result {
///     let german = hyphenators.add("de", Hyphenator::from_tex_patterns(GERMAN)?);
///     commands.spawn(WrappedText::new(story).with_rules(WrapRules::hyphenated().with_hyphenator(german)));
///     Ok(())
/// }
/// ```
#[derive(Resource, Clone, Debug)]
pub struct Hyphenators {
    by_name: HashMap<String, Hyphenator>,
}

impl Default for Hyphenators {
    /// A registry with the built-in English hyphenator named `"en-US"`.
    fn default() -> Self {
        let english = Hyphenator::english_us();
        let mut by_name = HashMap::new();
        by_name.insert(ENGLISH_US_NAME.to_owned(), english);
        Self { by_name }
    }
}

impl Hyphenators {
    /// Adds `hyphenator` under `name` and returns a clone that carries the name, to put in
    /// [`WrapRules::with_hyphenator`](super::WrapRules::with_hyphenator). The clone shares the
    /// patterns, so it equals `hyphenator`. Adding a name that is already there replaces the
    /// earlier hyphenator for rules that are loaded later; rules that already hold it keep it.
    ///
    /// Use the value `add` returns: the hyphenator you passed in has no name, so savestates cannot
    /// bring it back.
    ///
    /// ```ignore
    /// let german = hyphenators.add("de", Hyphenator::from_tex_patterns(GERMAN)?);
    /// let rules = WrapRules::hyphenated().with_hyphenator(german);
    /// ```
    pub fn add(&mut self, name: impl Into<String>, hyphenator: Hyphenator) -> Hyphenator {
        let name = name.into();
        let named = Hyphenator {
            data: hyphenator.data,
            name: Some(Arc::from(name.as_str())),
        };
        self.by_name.insert(name, named.clone());
        named
    }

    /// The hyphenator added under `name`, or `None` when there is none.
    pub fn get(&self, name: &str) -> Option<Hyphenator> {
        self.by_name.get(name).cloned()
    }
}

/// The patterns and exception words behind a [`Hyphenator`], shared by its clones.
#[derive(Default)]
struct HyphenatorData {
    trie: PatternTrie,
    exceptions: HashMap<String, Vec<bool>>,
}

impl PartialEq for Hyphenator {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.data, &other.data)
    }
}

impl Eq for Hyphenator {}

impl fmt::Debug for Hyphenator {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Hyphenator")
            .field("name", &self.name)
            .field("pattern_nodes", &self.data.trie.nodes.len())
            .field("exceptions", &self.data.exceptions.len())
            .finish()
    }
}

impl Hyphenator {
    /// The hyphenator for American English, built once from the embedded TeX patterns and their
    /// exception words. Every call returns a clone that shares those patterns, so two results
    /// are equal.
    ///
    /// The embedded file is known to parse. If it ever did not, the error is logged and the
    /// result is a hyphenator that finds no breaks, so text still wraps.
    pub fn english_us() -> Self {
        Self::shared_english_us().clone()
    }

    /// The built-in English hyphenator without a clone, for code that only needs a reference.
    pub(super) fn shared_english_us() -> &'static Self {
        static ENGLISH_US: OnceLock<Hyphenator> = OnceLock::new();
        ENGLISH_US.get_or_init(|| {
            let mut english = Self::from_tex_patterns(ENGLISH_US_SOURCE).unwrap_or_else(|error| {
                error!("the embedded English hyphenation patterns are not valid: {error}");
                Self::empty()
            });
            english.name = Some(Arc::from(ENGLISH_US_NAME));
            english
        })
    }

    /// A hyphenator without patterns, which finds no breaks. Crate-private: callers who want no
    /// hyphenation leave the hyphenator out of their rules, but a loaded name that no registry
    /// knows must not fall back to English.
    pub(super) fn empty() -> Self {
        Self {
            data: Arc::default(),
            name: None,
        }
    }

    /// The name given by [`Hyphenators::add`], or `None` for a hyphenator that has none. The
    /// built-in English one is named `"en-US"`.
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// Builds a hyphenator from text in the TeX pattern file format: a required
    /// `\patterns{...}` block of whitespace-separated patterns, an optional `\hyphenation{...}`
    /// block of exception words, and `%` comments that run to the end of the line.
    ///
    /// A pattern is lowercase letters a to z with digits between them, such as `z3o1phr`; a `'.'`
    /// at its start or end anchors it to the start or end of a word. An odd digit allows a break
    /// at its gap, and a higher even digit forbids it. An exception word is written with `'-'` at
    /// its allowed breaks, such as `ta-ble`; it replaces the patterns for that word but still
    /// obeys the letter minimums, and a word without `'-'` is never split.
    ///
    /// # Errors
    /// Returns a [`HyphenationError`] when there is no patterns block, a block has no opening or
    /// closing brace, a pattern or an exception word is not valid.
    pub fn from_tex_patterns(source: &str) -> Result<Self, HyphenationError> {
        let without_comments = strip_comments(source);
        let pattern_block = find_block(&without_comments, PATTERNS_COMMAND)?
            .ok_or(HyphenationError::MissingPatternsBlock)?;
        let exception_block = find_block(&without_comments, HYPHENATION_COMMAND)?;
        let mut trie = PatternTrie::default();
        for pattern in pattern_block.split_whitespace() {
            trie.insert(pattern)?;
        }
        let mut exceptions = HashMap::new();
        for word in exception_block.unwrap_or_default().split_whitespace() {
            let (key, breaks) = parse_exception(word)?;
            exceptions.insert(key, breaks);
        }
        Ok(Self {
            data: Arc::new(HyphenatorData { trie, exceptions }),
            name: None,
        })
    }

    /// The places where `word` may be split, as byte offsets into `word`. Each offset is where
    /// the next piece starts, so the piece before it ends in a hyphen. Offsets ascend.
    ///
    /// Matching ignores case. A word with a character that is not one of the letters a to z (in
    /// either case) has no breaks: that covers a digit, an apostrophe, a hyphen, and any letter
    /// outside a to z, such as an accented letter. Such a word wraps whole, because the built-in
    /// patterns only know a to z; other languages need their own patterns later. A word shorter
    /// than 5 letters has no breaks either.
    pub fn find_breaks(&self, word: &str) -> Vec<usize> {
        if !word
            .chars()
            .all(|character| character.is_ascii_alphabetic())
        {
            return Vec::new();
        }
        let letters: Vec<(usize, char)> = word.char_indices().collect();
        let minimum_letters = MINIMUM_LETTERS_BEFORE_BREAK + MINIMUM_LETTERS_AFTER_BREAK;
        if letters.len() < minimum_letters {
            return Vec::new();
        }
        let allowed = self.break_flags(&letters);
        let last_letter = letters.len() - MINIMUM_LETTERS_AFTER_BREAK;
        (MINIMUM_LETTERS_BEFORE_BREAK..=last_letter)
            .filter(|&letter| allowed.get(letter) == Some(&true))
            .filter_map(|letter| letters.get(letter).map(|&(offset, _)| offset))
            .collect()
    }

    /// Whether a break is allowed before each letter, and after the last one.
    fn break_flags(&self, letters: &[(usize, char)]) -> Vec<bool> {
        let key: String = letters
            .iter()
            .map(|&(_, letter)| letter.to_ascii_lowercase())
            .collect();
        match self.data.exceptions.get(&key) {
            Some(breaks) => breaks.clone(),
            None => {
                let word: Vec<char> = letters.iter().map(|&(_, letter)| letter).collect();
                self.data.trie.break_flags(&word)
            }
        }
    }
}

/// The source without its `%` comments.
fn strip_comments(source: &str) -> String {
    let mut result = String::with_capacity(source.len());
    let mut in_comment = false;
    for character in source.chars() {
        if character == '\n' || character == '\r' {
            in_comment = false;
        } else if character == '%' {
            in_comment = true;
        }
        if !in_comment {
            result.push(character);
        }
    }
    result
}

/// The text between the braces after `command`, or `None` when the command is absent.
fn find_block<'source>(
    source: &'source str,
    command: &'static str,
) -> Result<Option<&'source str>, HyphenationError> {
    let Some(command_index) = source.find(command) else {
        return Ok(None);
    };
    let after_command = &source[command_index + command.len()..];
    let body = after_command
        .trim_start()
        .strip_prefix('{')
        .ok_or(HyphenationError::MissingOpeningBrace { command })?;
    let close_index = body
        .find('}')
        .ok_or(HyphenationError::UnclosedBlock { command })?;
    if body[..close_index].contains('{') {
        return Err(HyphenationError::UnclosedBlock { command });
    }
    Ok(Some(&body[..close_index]))
}

/// Splits an exception word into its lowercase letters and the flag for each letter position,
/// and one past the last, that says whether a break is allowed before it.
fn parse_exception(word: &str) -> Result<(String, Vec<bool>), HyphenationError> {
    let invalid = || HyphenationError::InvalidExceptionWord {
        word: word.to_owned(),
    };
    let mut key = String::new();
    let mut break_positions = Vec::new();
    let mut after_hyphen = false;
    for character in word.chars() {
        if character == '-' {
            if key.is_empty() || after_hyphen {
                return Err(invalid());
            }
            after_hyphen = true;
            break_positions.push(key.chars().count());
        } else if character.is_alphabetic() {
            // Only ASCII is lowercased, so a non-ASCII key can never equal a looked-up word.
            key.push(character.to_ascii_lowercase());
            after_hyphen = false;
        } else {
            return Err(invalid());
        }
    }
    if key.is_empty() || after_hyphen {
        return Err(invalid());
    }
    let breaks = (0..=key.chars().count())
        .map(|position| break_positions.contains(&position))
        .collect();
    Ok((key, breaks))
}

/// One state of the pattern trie.
#[derive(Clone, Debug, Default)]
struct TrieNode {
    children: [usize; SYMBOL_COUNT],
    /// The digits of the pattern that ends here: one before each symbol, and one after the last.
    values: Option<Box<[u8]>>,
}

/// Liang patterns stored as a trie over the symbols a to z and the word boundary dot.
#[derive(Debug)]
struct PatternTrie {
    nodes: Vec<TrieNode>,
}

impl Default for PatternTrie {
    fn default() -> Self {
        Self {
            nodes: vec![TrieNode::default()],
        }
    }
}

impl PatternTrie {
    /// Adds a pattern token such as `.ach4` or `z3o1phr`. A repeated pattern replaces the earlier
    /// one.
    fn insert(&mut self, pattern: &str) -> Result<(), HyphenationError> {
        let invalid = || HyphenationError::InvalidPattern {
            pattern: pattern.to_owned(),
        };
        let length = pattern.chars().count();
        let mut symbols = Vec::new();
        let mut digits = vec![0_u8; length + 1];
        let mut after_digit = false;
        for (position, character) in pattern.chars().enumerate() {
            let is_digit = character.is_ascii_digit();
            if is_digit && after_digit {
                return Err(invalid());
            }
            after_digit = is_digit;
            if let Some(digit) = character.to_digit(10) {
                let slot = digits.get_mut(symbols.len()).ok_or_else(invalid)?;
                *slot = u8::try_from(digit).map_err(|_| invalid())?;
            } else {
                symbols.push(pattern_symbol(character, position, length).ok_or_else(invalid)?);
            }
        }
        if symbols.is_empty() {
            return Err(invalid());
        }
        digits.truncate(symbols.len() + 1);
        let node = symbols
            .iter()
            .fold(0, |node, &symbol| self.child_or_create(node, symbol));
        self.nodes[node].values = Some(digits.into_boxed_slice());
        Ok(())
    }

    fn child_or_create(&mut self, node: usize, symbol: usize) -> usize {
        let existing = self.nodes[node].children[symbol];
        if existing != NO_NODE {
            return existing;
        }
        let created = self.nodes.len();
        self.nodes.push(TrieNode::default());
        self.nodes[node].children[symbol] = created;
        created
    }

    /// Whether the patterns allow a break before each letter of `word`, and after the last.
    fn break_flags(&self, word: &[char]) -> Vec<bool> {
        let dotted: Vec<Option<usize>> = std::iter::once(Some(DOT_SYMBOL))
            .chain(word.iter().map(|&letter| letter_symbol(letter)))
            .chain(std::iter::once(Some(DOT_SYMBOL)))
            .collect();
        let mut gaps = vec![0_u8; dotted.len() + 1];
        for start in 0..dotted.len() {
            self.raise_gaps_from(start, &dotted, &mut gaps);
        }
        // Gap 0 lies before the leading dot, so letter k is at gap k + 1. An odd value allows a
        // break there.
        gaps.iter()
            .skip(1)
            .take(word.len() + 1)
            .map(|value| value % 2 == 1)
            .collect()
    }

    /// Raises each gap to the highest digit of every pattern that matches `dotted` from `start`.
    fn raise_gaps_from(&self, start: usize, dotted: &[Option<usize>], gaps: &mut [u8]) {
        let mut node = 0;
        for symbol in dotted.iter().skip(start) {
            let Some(symbol) = symbol else {
                return;
            };
            node = self.nodes[node].children[*symbol];
            if node == NO_NODE {
                return;
            }
            if let Some(values) = &self.nodes[node].values {
                for (gap, &digit) in gaps[start..].iter_mut().zip(values.iter()) {
                    *gap = (*gap).max(digit);
                }
            }
        }
    }
}

/// The symbol of a pattern character: a to z are 0 to 25, and a dot at the start or end is the
/// word boundary. Digits are handled by the caller.
fn pattern_symbol(character: char, position: usize, length: usize) -> Option<usize> {
    if let Some(symbol) = ALPHABET.find(character) {
        return Some(symbol);
    }
    let at_edge = position == 0 || position + 1 == length;
    (character == '.' && at_edge).then_some(DOT_SYMBOL)
}

/// The symbol of a letter in a word. Only ASCII letters match patterns, which keeps characters
/// such as the Kelvin sign out.
fn letter_symbol(letter: char) -> Option<usize> {
    if letter.is_ascii_alphabetic() {
        ALPHABET.find(letter.to_ascii_lowercase())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIMPLE_PATTERNS: &str = "\\patterns{ 1b 1c 1d 1e 1f }";

    fn simple() -> Hyphenator {
        Hyphenator::from_tex_patterns(SIMPLE_PATTERNS).expect("the simple patterns are valid")
    }

    fn from_source(source: &str) -> Hyphenator {
        Hyphenator::from_tex_patterns(source).expect("the test source is valid")
    }

    fn hyphenate(hyphenator: &Hyphenator, word: &str) -> String {
        let mut result = String::new();
        let mut previous = 0;
        for offset in hyphenator.find_breaks(word) {
            result.push_str(&word[previous..offset]);
            result.push('-');
            previous = offset;
        }
        result.push_str(&word[previous..]);
        result
    }

    #[test]
    fn english_us_hyphenates_with_patterns() {
        assert_eq!(
            hyphenate(&Hyphenator::english_us(), "hyphenation"),
            "hy-phen-ation"
        );
    }

    #[test]
    fn english_us_applies_the_exception_words() {
        let hyphenator = Hyphenator::english_us();
        assert_eq!(hyphenate(&hyphenator, "table"), "ta-ble");
        assert_eq!(hyphenate(&hyphenator, "associate"), "as-so-ciate");
        assert_eq!(hyphenate(&hyphenator, "project"), "project");
    }

    #[test]
    fn english_us_shares_one_set_of_patterns() {
        assert_eq!(Hyphenator::english_us(), Hyphenator::english_us());
        assert_ne!(simple(), Hyphenator::english_us());
    }

    #[test]
    fn a_clone_shares_the_patterns_of_its_original() {
        let original = simple();
        let copy = original.clone();
        assert_eq!(original, copy);
        assert!(Arc::ptr_eq(&original.data, &copy.data));
    }

    #[test]
    fn two_separately_loaded_hyphenators_are_not_equal() {
        assert_ne!(simple(), simple());
    }

    #[test]
    fn a_dropped_clone_leaves_the_other_working() {
        let original = simple();
        drop(original.clone());
        assert_eq!(original.find_breaks("abcdefg"), [2, 3, 4]);
        let copy = original.clone();
        drop(original);
        assert_eq!(copy.find_breaks("abcdefg"), [2, 3, 4]);
    }

    #[test]
    fn breaks_keep_two_letters_before_and_three_after() {
        assert_eq!(simple().find_breaks("abcdefg"), [2, 3, 4]);
    }

    #[test]
    fn short_words_have_no_breaks() {
        assert!(simple().find_breaks("abcd").is_empty());
        assert!(simple().find_breaks("").is_empty());
    }

    #[test]
    fn an_exception_overrides_the_patterns_but_obeys_the_minimums() {
        let hyphenator = from_source("\\patterns{ 1b 1c 1d 1e 1f } \\hyphenation{ a-bcd-efg }");
        assert_eq!(hyphenator.find_breaks("abcdefg"), [4]);
    }

    #[test]
    fn an_exception_word_without_a_hyphen_is_never_split() {
        let hyphenator = from_source("\\patterns{ 1b 1c 1d 1e 1f } \\hyphenation{ abcdefg }");
        assert!(hyphenator.find_breaks("abcdefg").is_empty());
    }

    #[test]
    fn an_exception_matches_whatever_the_case() {
        let hyphenator = from_source("\\patterns{ 1c } \\hyphenation{ ABC-defg }");
        assert_eq!(hyphenator.find_breaks("abcDEFG"), [3]);
    }

    #[test]
    fn an_even_pattern_value_cancels_an_odd_one() {
        let hyphenator = from_source("\\patterns{ 1c 1d 2cd }");
        assert_eq!(hyphenator.find_breaks("abcdefg"), [3]);
    }

    #[test]
    fn a_dot_anchors_a_pattern_to_the_word_edges() {
        let hyphenator = from_source("\\patterns{ .ab1c d1efgh. }");
        assert_eq!(hyphenator.find_breaks("abcdefgh"), [2, 4]);
        assert_eq!(hyphenator.find_breaks("xabcdefgh"), [5]);
    }

    #[test]
    fn matching_ignores_case() {
        let hyphenator = Hyphenator::english_us();
        assert_eq!(hyphenate(&hyphenator, "Hyphenation"), "Hy-phen-ation");
        assert_eq!(hyphenate(&hyphenator, "TABLE"), "TA-BLE");
    }

    #[test]
    fn words_with_non_letters_have_no_breaks() {
        let hyphenator = Hyphenator::english_us();
        assert!(hyphenator.find_breaks("hyphenation2").is_empty());
        assert!(hyphenator.find_breaks("don't-hyphenate").is_empty());
        assert!(hyphenator.find_breaks("hyphen ation").is_empty());
    }

    #[test]
    fn words_with_letters_outside_a_to_z_have_no_breaks() {
        let hyphenator = Hyphenator::english_us();
        for word in [
            "naïvely",
            "straße",
            "İstanbul",
            "café-like",
            "cafés",
            "ÉLÉPHANT",
        ] {
            assert!(hyphenator.find_breaks(word).is_empty(), "{word}");
        }
    }

    #[test]
    fn a_non_ascii_exception_word_never_matches() {
        let hyphenator = from_source("\\patterns{ 1c } \\hyphenation{ İb-cdefg }");
        assert!(hyphenator.find_breaks("İbcdefg").is_empty());
        assert_eq!(hyphenator.find_breaks("ibcdefg"), [2]);
    }

    #[test]
    fn mixed_case_ascii_words_still_hyphenate() {
        let hyphenator = Hyphenator::english_us();
        assert_eq!(hyphenate(&hyphenator, "HyPhEnAtIoN"), "Hy-PhEn-AtIoN");
        assert_eq!(hyphenate(&hyphenator, "HYPHENATION"), "HY-PHEN-ATION");
    }

    #[test]
    fn offsets_are_bytes_of_the_word() {
        let hyphenator = from_source("\\patterns{ 1c }");
        assert_eq!(hyphenator.find_breaks("abcdefg"), [2]);
    }

    #[test]
    fn comments_and_the_exception_block_are_read() {
        let source =
            "% header\n\\patterns{ % note\n 1c\n 1d % tail\n}\n\\hyphenation{\nab-cdefg\n}\n";
        let hyphenator = from_source(source);
        assert_eq!(hyphenator.find_breaks("abcdefg"), [2]);
        assert_eq!(hyphenator.find_breaks("abcdxyz"), [2, 3]);
    }

    #[test]
    fn malformed_sources_give_typed_errors() {
        let error_of = |source: &str| Hyphenator::from_tex_patterns(source).err();
        assert_eq!(
            error_of("1c 1d"),
            Some(HyphenationError::MissingPatternsBlock)
        );
        assert_eq!(
            error_of("\\patterns 1c"),
            Some(HyphenationError::MissingOpeningBrace {
                command: PATTERNS_COMMAND
            })
        );
        assert_eq!(
            error_of("\\patterns{ 1c"),
            Some(HyphenationError::UnclosedBlock {
                command: PATTERNS_COMMAND
            })
        );
        assert_eq!(
            error_of("\\patterns{ 1c }\\hyphenation{ ab-"),
            Some(HyphenationError::UnclosedBlock {
                command: HYPHENATION_COMMAND
            })
        );
    }

    #[test]
    fn invalid_patterns_are_rejected() {
        for pattern in ["1C", "a-1b", "a.b1c", "123", "a99b", "a1b77c"] {
            let source = format!("\\patterns{{ {pattern} }}");
            assert_eq!(
                Hyphenator::from_tex_patterns(&source).err(),
                Some(HyphenationError::InvalidPattern {
                    pattern: pattern.to_owned()
                }),
                "{pattern}"
            );
        }
    }

    #[test]
    fn a_nested_opening_brace_is_rejected() {
        assert_eq!(
            Hyphenator::from_tex_patterns("\\patterns{ 1c {1d} }").err(),
            Some(HyphenationError::UnclosedBlock {
                command: PATTERNS_COMMAND
            })
        );
        assert_eq!(
            Hyphenator::from_tex_patterns("\\patterns{ 1c } \\hyphenation{ ab-cd {ef} }").err(),
            Some(HyphenationError::UnclosedBlock {
                command: HYPHENATION_COMMAND
            })
        );
    }

    #[test]
    fn invalid_exception_words_are_rejected() {
        for word in ["-abc", "abc-", "ab--cd", "ab1cd"] {
            let source = format!("\\patterns{{ 1c }} \\hyphenation{{ {word} }}");
            assert_eq!(
                Hyphenator::from_tex_patterns(&source).err(),
                Some(HyphenationError::InvalidExceptionWord {
                    word: word.to_owned()
                }),
                "{word}"
            );
        }
    }

    #[test]
    fn the_empty_hyphenator_finds_no_breaks() {
        assert!(Hyphenator::empty().find_breaks("hyphenation").is_empty());
    }
}
