//! Styled text tags: colored, paused text from one string.
//!
//! A markup string such as `"[gold]Mira[/gold]\nThe [wait=0.5]lantern"` is parsed into a
//! [`StyledText`]: the plain text without the tags, highlight ranges for the colors, typewriter
//! pauses, and a list of problems for tags that were not understood. A tag that is not understood
//! stays visible in the plain text exactly as written, so a typo shows on screen instead of
//! vanishing, and parsing never panics.
//!
//! [`TextStyles`] holds the names a game defines: styles (a name for a [`CellPaint`]) and custom
//! colors. The 147 CSS color names and hex colors need no setup.

use std::{collections::HashMap, ops::Range};

use bevy::prelude::*;

use super::{
    css_color_names::CSS_COLOR_NAMES,
    paint::CellPaint,
    text_paint::{TextHighlight, TextPaint, TypewriterReveal},
};

const COLOR_TAG: &str = "color";
const BACKGROUND_TAG: &str = "background";
const WAIT_TAG: &str = "wait";

/// What was wrong with a tag that stayed in the text as written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkupProblemKind {
    /// A `[name=value]` tag whose name is not `color`, `background`, or `wait`, or an empty `[]`.
    UnknownTag,
    /// A shorthand tag `[name]` that is neither a named style nor a color name.
    UnknownName,
    /// The value of `color=` or `background=` is not a known color name.
    UnknownColor,
    /// The value of `color=` or `background=` starts with `#` but is not `#rgb`, `#rrggbb`, or
    /// `#rrggbbaa`.
    BadHex,
    /// The value of `wait=` is not a finite number of seconds that is zero or more.
    BadSeconds,
    /// A closing tag with nothing open to close, or with a name no open tag has.
    UnmatchedClose,
    /// A `[` with no `]` after it before the next `[` or the end of the text.
    UnterminatedTag,
}

/// One tag that was not understood, and where it is.
///
/// The tag's text stays in the plain text as written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarkupProblem {
    kind: MarkupProblemKind,
    position: usize,
    tag: String,
}

impl MarkupProblem {
    /// What was wrong.
    pub fn kind(&self) -> MarkupProblemKind {
        self.kind
    }

    /// Where the tag starts in the markup, counted in characters (not bytes) from 0.
    pub fn position(&self) -> usize {
        self.position
    }

    /// The text of the tag as written, brackets included. For an unterminated tag this is just `[`.
    pub fn tag(&self) -> &str {
        &self.tag
    }
}

/// A text with color ranges and typewriter pauses, parsed from tags.
///
/// Build one with [`StyledText::new`] (built-in color names and hex colors only) or with
/// [`TextStyles::parse`] (also the names a game added). All indices count characters of
/// [`plain_text`](Self::plain_text), the unit [`TextHighlight`] uses.
///
/// # Styled text tags
///
/// | Tag | Meaning |
/// | --- | --- |
/// | `[color=VALUE]...[/color]` | glyph color |
/// | `[background=VALUE]...[/background]` | color behind the glyphs |
/// | `[NAME]...[/NAME]` | a named style (its colors), else a color name (glyph color) |
/// | `[wait=SECONDS]` | a typewriter pause at that spot; no closing tag |
/// | `[/]` | closes the most recently opened tag |
/// | `[[` | a literal `[` |
///
/// A `VALUE` is a color name or hex `#rgb`, `#rrggbb`, or `#rrggbbaa`. Names ignore case, spaces,
/// underscores, and hyphens, so `Alice Blue`, `alice_blue`, and `ALICEBLUE` are the same. A lone
/// `]` is literal. A tag still open at the end of the text runs to the end. Inner tags win where
/// tags overlap. A closing tag closes the latest open tag with that name, and every tag opened
/// after it.
///
/// ```ignore
/// let log_line = StyledText::new("[red]Goblin[/red] takes [yellow]12[/yellow] damage");
/// grid.write_styled_wrapped_text(
///     IVec2::new(1, 1),
///     &log_line,
///     WrapRules::width(58),
///     Color::WHITE,
/// );
/// ```
///
/// Game text that may hold a `[` (a player named "[Bob]") goes through
/// [`escape`](Self::escape) first, so it shows exactly as written:
///
/// ```ignore
/// let line = StyledText::new(&format!("[red]{}[/red] hits you", StyledText::escape(&name)));
/// ```
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StyledText {
    plain_text: String,
    highlights: Vec<TextHighlight>,
    pauses: Vec<(usize, f32)>,
    problems: Vec<MarkupProblem>,
}

impl StyledText {
    /// Parses `markup` with the built-in CSS color names and hex colors only. A name that only a
    /// [`TextStyles`] knows stays in the text with a problem; use [`TextStyles::parse`] for those.
    pub fn new(markup: &str) -> Self {
        TextStyles::default().parse(markup)
    }

    /// `text` with every `[` doubled to `[[`, so that parsing the result gives back exactly
    /// `text` as plain text, whatever brackets it holds. Use it on names and other game text
    /// that you put inside a tagged line.
    pub fn escape(text: &str) -> String {
        text.replace('[', "[[")
    }

    /// The text without its tags. Tags that were not understood are still in it.
    pub fn plain_text(&self) -> &str {
        &self.plain_text
    }

    /// The color ranges, outer tags first, so that with
    /// [`TextPaint::with_highlight`] an inner tag wins where tags overlap.
    pub fn highlights(&self) -> &[TextHighlight] {
        &self.highlights
    }

    /// The typewriter pauses as `(character index, seconds)`, in text order. A pause happens once
    /// that many characters of the plain text are shown.
    pub fn pauses(&self) -> &[(usize, f32)] {
        &self.pauses
    }

    /// The tags that were not understood, in text order.
    pub fn problems(&self) -> &[MarkupProblem] {
        &self.problems
    }

    /// `base` plus this text's highlights, added after the highlights `base` already has.
    pub fn paint(&self, base: impl Into<TextPaint>) -> TextPaint {
        self.highlights
            .iter()
            .cloned()
            .fold(base.into(), TextPaint::with_highlight)
    }

    /// `reveal` plus this text's pauses.
    ///
    /// Ask the result for [`TypewriterReveal::visible_characters_at`] with
    /// [`plain_text`](Self::plain_text).
    pub fn typewriter(&self, mut reveal: TypewriterReveal) -> TypewriterReveal {
        // The parser only records pauses that are finite and zero or more.
        for (character_index, seconds) in &self.pauses {
            reveal.push_pause_at(*character_index, *seconds);
        }
        reveal
    }
}

/// The names a game defines for styled text tags: styles and custom colors.
///
/// Names ignore case, spaces, underscores, and hyphens. A style sets the glyph color and the
/// background of its [`CellPaint`]; its inverted flag is ignored, because a [`TextHighlight`]
/// cannot invert. Registering a style or color with the name of a CSS color logs a warning: the
/// style wins in the shorthand `[name]`, and a custom color wins over the CSS color in every tag.
///
/// ```ignore
/// fn setup_styles(mut styles: ResMut<TextStyles>) {
///     styles.add("highlight", CellPaint::new(Color::BLACK, Color::srgb(1.0, 0.85, 0.3)));
/// }
/// let line = styles.parse("[gold]Mira[/gold]\nThe [highlight]lantern[/highlight] is gone.");
/// ```
#[derive(Resource, Clone, Debug, Default)]
pub struct TextStyles {
    styles: HashMap<String, CellPaint>,
    colors: HashMap<String, Color>,
}

impl TextStyles {
    /// Adds the style `name`, or replaces it.
    pub fn add(&mut self, name: impl Into<String>, paint: CellPaint) -> &mut Self {
        let key = normalized_name(&name.into());
        warn_when_css_name(&key, "style");
        self.styles.insert(key, paint);
        self
    }

    /// Adds the custom color `name`, usable in `color=`, `background=`, and the shorthand tag, or
    /// replaces it.
    pub fn add_color(&mut self, name: impl Into<String>, color: Color) -> &mut Self {
        let key = normalized_name(&name.into());
        warn_when_css_name(&key, "color");
        self.colors.insert(key, color);
        self
    }

    /// Parses `markup` with the built-in names and hex colors plus the names added here.
    pub fn parse(&self, markup: &str) -> StyledText {
        let mut parser = Parser {
            styles: self,
            plain_text: String::new(),
            plain_count: 0,
            highlights: Vec::new(),
            open: Vec::new(),
            pauses: Vec::new(),
            problems: Vec::new(),
        };
        parser.run(&markup.chars().collect::<Vec<char>>());
        parser.finish()
    }

    fn color_for_key(&self, key: &str) -> Option<Color> {
        self.colors.get(key).copied().or_else(|| css_color(key))
    }

    /// The color a `color=` or `background=` value stands for.
    fn resolve_color(&self, value: &str) -> Result<Color, MarkupProblemKind> {
        let trimmed = value.trim();
        if let Some(digits) = trimmed.strip_prefix('#') {
            return parse_hex(digits).ok_or(MarkupProblemKind::BadHex);
        }
        self.color_for_key(&normalized_name(trimmed))
            .ok_or(MarkupProblemKind::UnknownColor)
    }
}

fn warn_when_css_name(key: &str, what: &str) {
    if css_color(key).is_some() {
        warn!("the {what} name \"{key}\" is also a CSS color name; the {what} is used first");
    }
}

/// The lookup key of a name: lowercase, without spaces, underscores, and hyphens.
fn normalized_name(name: &str) -> String {
    name.chars()
        .filter(|character| !matches!(character, ' ' | '_' | '-'))
        .flat_map(char::to_lowercase)
        .collect()
}

fn css_color(key: &str) -> Option<Color> {
    CSS_COLOR_NAMES
        .binary_search_by_key(&key, |(name, _)| *name)
        .ok()
        .and_then(|index| CSS_COLOR_NAMES.get(index))
        .map(|(_, color)| Color::from(*color))
}

/// A color from the hex digits after `#`: 3, 6, or 8 of them.
fn parse_hex(digits: &str) -> Option<Color> {
    let nibbles: Vec<u8> = digits
        .chars()
        .map(|digit| {
            digit
                .to_digit(16)
                .and_then(|value| u8::try_from(value).ok())
        })
        .collect::<Option<_>>()?;
    let bytes: Vec<u8> = match nibbles.len() {
        3 => nibbles.iter().map(|nibble| nibble * 17).collect(),
        6 | 8 => nibbles
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| pair.iter().fold(0, |sum, nibble| sum * 16 + nibble))
            .collect(),
        _ => return None,
    };
    match bytes.as_slice() {
        [red, green, blue] => Some(Color::srgb_u8(*red, *green, *blue)),
        [red, green, blue, alpha] => Some(Color::srgba_u8(*red, *green, *blue, *alpha)),
        _ => None,
    }
}

fn parse_seconds(value: &str) -> Option<f32> {
    value
        .trim()
        .parse::<f32>()
        .ok()
        .filter(|seconds| seconds.is_finite() && *seconds >= 0.0)
}

struct PendingHighlight {
    start: usize,
    end: Option<usize>,
    foreground: Option<Color>,
    background: Option<Color>,
}

struct OpenTag {
    key: String,
    highlight: usize,
}

struct Parser<'styles> {
    styles: &'styles TextStyles,
    plain_text: String,
    plain_count: usize,
    /// In the order the tags were opened, so an inner tag comes after the tag around it.
    highlights: Vec<PendingHighlight>,
    open: Vec<OpenTag>,
    pauses: Vec<(usize, f32)>,
    problems: Vec<MarkupProblem>,
}

impl Parser<'_> {
    fn run(&mut self, characters: &[char]) {
        let mut position = 0;
        while let Some(&character) = characters.get(position) {
            if character != '[' {
                self.push_character(character);
                position += 1;
            } else if characters.get(position + 1) == Some(&'[') {
                self.push_character('[');
                position += 2;
            } else {
                position = self.tag_at(characters, position);
            }
        }
    }

    /// Handles the tag that starts at `position` and returns the position after it.
    fn tag_at(&mut self, characters: &[char], position: usize) -> usize {
        let end = characters
            .iter()
            .enumerate()
            .skip(position + 1)
            .find(|(_, character)| matches!(**character, ']' | '['));
        let Some((end_position, ']')) = end.map(|(index, character)| (index, *character)) else {
            self.keep_literal("[", MarkupProblemKind::UnterminatedTag, position);
            return position + 1;
        };
        let content: String = characters
            .iter()
            .skip(position + 1)
            .take(end_position - position - 1)
            .collect();
        self.handle_tag(&content, position);
        end_position + 1
    }

    fn handle_tag(&mut self, content: &str, position: usize) {
        let tag_text = format!("[{content}]");
        if let Some(name) = content.strip_prefix('/') {
            self.close_tag(name, &tag_text, position);
        } else if let Some((name, value)) = content.split_once('=') {
            self.open_valued_tag(&normalized_name(name), value, &tag_text, position);
        } else {
            self.open_shorthand_tag(&normalized_name(content), &tag_text, position);
        }
    }

    fn open_valued_tag(&mut self, key: &str, value: &str, tag_text: &str, position: usize) {
        match key {
            COLOR_TAG | BACKGROUND_TAG => match self.styles.resolve_color(value) {
                Ok(color) if key == COLOR_TAG => self.open_tag(key, Some(color), None),
                Ok(color) => self.open_tag(key, None, Some(color)),
                Err(kind) => self.keep_literal(tag_text, kind, position),
            },
            WAIT_TAG => match parse_seconds(value) {
                Some(seconds) => self.pauses.push((self.plain_count, seconds)),
                None => self.keep_literal(tag_text, MarkupProblemKind::BadSeconds, position),
            },
            _ => self.keep_literal(tag_text, MarkupProblemKind::UnknownTag, position),
        }
    }

    fn open_shorthand_tag(&mut self, key: &str, tag_text: &str, position: usize) {
        if key.is_empty() {
            self.keep_literal(tag_text, MarkupProblemKind::UnknownTag, position);
        } else if let Some(paint) = self.styles.styles.get(key) {
            self.open_tag(key, paint.foreground_color(), paint.background_color());
        } else if let Some(color) = self.styles.color_for_key(key) {
            self.open_tag(key, Some(color), None);
        } else {
            self.keep_literal(tag_text, MarkupProblemKind::UnknownName, position);
        }
    }

    fn open_tag(&mut self, key: &str, foreground: Option<Color>, background: Option<Color>) {
        self.open.push(OpenTag {
            key: key.to_owned(),
            highlight: self.highlights.len(),
        });
        self.highlights.push(PendingHighlight {
            start: self.plain_count,
            end: None,
            foreground,
            background,
        });
    }

    fn close_tag(&mut self, name: &str, tag_text: &str, position: usize) {
        let key = normalized_name(name);
        let target = if key.is_empty() {
            self.open.len().checked_sub(1)
        } else {
            self.open.iter().rposition(|tag| tag.key == key)
        };
        let Some(index) = target else {
            self.keep_literal(tag_text, MarkupProblemKind::UnmatchedClose, position);
            return;
        };
        for tag in self.open.drain(index..) {
            // `highlight` was the length of `highlights` when the tag opened, and nothing removes.
            self.highlights[tag.highlight].end = Some(self.plain_count);
        }
    }

    fn push_character(&mut self, character: char) {
        self.plain_text.push(character);
        self.plain_count += 1;
    }

    fn keep_literal(&mut self, tag_text: &str, kind: MarkupProblemKind, position: usize) {
        for character in tag_text.chars() {
            self.push_character(character);
        }
        self.problems.push(MarkupProblem {
            kind,
            position,
            tag: tag_text.to_owned(),
        });
    }

    fn finish(self) -> StyledText {
        let plain_count = self.plain_count;
        let highlights = self
            .highlights
            .into_iter()
            .filter_map(|pending| {
                let end = pending.end.unwrap_or(plain_count);
                let characters: Range<usize> = pending.start..end;
                if characters.is_empty()
                    || (pending.foreground.is_none() && pending.background.is_none())
                {
                    return None;
                }
                let mut highlight = TextHighlight::new(characters);
                if let Some(foreground) = pending.foreground {
                    highlight = highlight.with_foreground(foreground);
                }
                if let Some(background) = pending.background {
                    highlight = highlight.with_background(background);
                }
                Some(highlight)
            })
            .collect();
        StyledText {
            plain_text: self.plain_text,
            highlights,
            pauses: self.pauses,
            problems: self.problems,
        }
    }
}

#[cfg(test)]
mod tests {
    use bevy::color::palettes::css;

    use super::*;
    use crate::terminal::{Cell, DrawTarget, GridCanvas, TextPaintError, WrapRules};

    fn css_color_of(color: Srgba) -> Color {
        Color::from(color)
    }

    /// The highlights as (characters, foreground, background).
    fn ranges(text: &StyledText) -> Vec<(Range<usize>, Option<Color>, Option<Color>)> {
        text.highlights()
            .iter()
            .map(|highlight| {
                (
                    highlight.characters().clone(),
                    highlight.foreground(),
                    highlight.background(),
                )
            })
            .collect()
    }

    fn kinds(text: &StyledText) -> Vec<MarkupProblemKind> {
        text.problems().iter().map(MarkupProblem::kind).collect()
    }

    #[test]
    fn escaped_text_round_trips_to_the_same_plain_text() {
        for original in ["[Bob]", "[[x", "a [red] b", "[", "plain", "é[wait=1]"] {
            let text = StyledText::new(&format!("[red]{}[/red]!", StyledText::escape(original)));
            assert_eq!(text.plain_text(), format!("{original}!"), "{original}");
            assert!(text.problems().is_empty(), "{original}");
            assert!(text.pauses().is_empty(), "{original}");
        }
    }

    #[test]
    fn text_without_tags_is_plain() {
        let text = StyledText::new("Hello, world");
        assert_eq!(text.plain_text(), "Hello, world");
        assert!(text.highlights().is_empty());
        assert!(text.pauses().is_empty());
        assert!(text.problems().is_empty());
    }

    #[test]
    fn a_color_tag_sets_the_foreground() {
        let text = StyledText::new("a[color=red]bc[/color]d");
        assert_eq!(text.plain_text(), "abcd");
        assert_eq!(ranges(&text), [(1..3, Some(css_color_of(css::RED)), None)]);
    }

    #[test]
    fn a_background_tag_sets_the_background() {
        let text = StyledText::new("[background=blue]ab[/background]");
        assert_eq!(ranges(&text), [(0..2, None, Some(css_color_of(css::BLUE)))]);
    }

    #[test]
    fn a_shorthand_color_name_sets_the_foreground() {
        let text = StyledText::new("[red]Goblin[/red] takes [yellow]12[/yellow] damage");
        assert_eq!(text.plain_text(), "Goblin takes 12 damage");
        assert_eq!(
            ranges(&text),
            [
                (0..6, Some(css_color_of(css::RED)), None),
                (13..15, Some(css_color_of(css::YELLOW)), None),
            ]
        );
        assert!(text.problems().is_empty());
    }

    #[test]
    fn a_named_style_sets_foreground_and_background() {
        let mut styles = TextStyles::default();
        let paint = CellPaint::new(Color::BLACK, Color::WHITE);
        styles.add("highlight", paint);
        let text = styles.parse("The [highlight]lantern[/highlight] is");
        assert_eq!(text.plain_text(), "The lantern is");
        assert_eq!(
            ranges(&text),
            [(4..11, Some(Color::BLACK), Some(Color::WHITE))]
        );
    }

    #[test]
    fn a_style_beats_a_color_with_the_same_name() {
        let mut styles = TextStyles::default();
        styles.add("red", CellPaint::foreground(Color::BLACK));
        let text = styles.parse("[red]x[/red] [color=red]y[/color]");
        assert_eq!(
            ranges(&text),
            [
                (0..1, Some(Color::BLACK), None),
                (2..3, Some(css_color_of(css::RED)), None),
            ]
        );
    }

    #[test]
    fn a_custom_color_works_in_every_tag_and_new_leaves_it_literal() {
        let teal = Color::srgb(0.0, 0.5, 0.5);
        let mut styles = TextStyles::default();
        styles.add_color("Deep Teal", teal);
        let text =
            styles.parse("[deep-teal]a[/]\n[color=DEEP_TEAL]b[/color][background=deepteal]c");
        assert!(text.problems().is_empty());
        assert_eq!(
            ranges(&text),
            [
                (0..1, Some(teal), None),
                (2..3, Some(teal), None),
                (3..4, None, Some(teal)),
            ]
        );
        let plain = StyledText::new("[deepteal]a[/deepteal]");
        assert_eq!(plain.plain_text(), "[deepteal]a[/deepteal]");
        assert_eq!(
            kinds(&plain),
            [
                MarkupProblemKind::UnknownName,
                MarkupProblemKind::UnmatchedClose
            ]
        );
    }

    #[test]
    fn a_custom_color_beats_a_css_color_of_the_same_name() {
        let mut styles = TextStyles::default();
        styles.add_color("red", Color::BLACK);
        let text = styles.parse("[red]a[/red]");
        assert_eq!(ranges(&text), [(0..1, Some(Color::BLACK), None)]);
    }

    #[test]
    fn inner_tags_come_after_outer_tags_so_they_win() {
        let text = StyledText::new("[red]ab[blue]cd[/blue]ef[/red]");
        assert_eq!(text.plain_text(), "abcdef");
        assert_eq!(
            ranges(&text),
            [
                (0..6, Some(css_color_of(css::RED)), None),
                (2..4, Some(css_color_of(css::BLUE)), None),
            ]
        );
        let paint = text.paint(Color::WHITE);
        let mut canvas = GridCanvas::new(8, 1, Cell::new(' ', Color::WHITE, Color::BLACK));
        canvas.write_text(IVec2::ZERO, text.plain_text(), &paint);
        let foregrounds: Vec<Color> = (0..6)
            .map(|x| {
                canvas
                    .get(IVec2::new(x, 0))
                    .map_or(Color::NONE, |cell| cell.foreground())
            })
            .collect();
        let red = css_color_of(css::RED);
        let blue = css_color_of(css::BLUE);
        assert_eq!(foregrounds, [red, red, blue, blue, red, red]);
    }

    #[test]
    fn a_bare_close_tag_closes_the_most_recent_tag() {
        let text = StyledText::new("[red]a[blue]b[/]c[/]d");
        assert_eq!(
            ranges(&text),
            [
                (0..3, Some(css_color_of(css::RED)), None),
                (1..2, Some(css_color_of(css::BLUE)), None),
            ]
        );
        assert!(text.problems().is_empty());
    }

    #[test]
    fn a_named_close_tag_also_closes_the_tags_opened_after_it() {
        let text = StyledText::new("[red]a[blue]b[/red]c");
        assert_eq!(
            ranges(&text),
            [
                (0..2, Some(css_color_of(css::RED)), None),
                (1..2, Some(css_color_of(css::BLUE)), None),
            ]
        );
        assert!(text.problems().is_empty());
    }

    #[test]
    fn a_double_bracket_is_a_literal_bracket_and_a_lone_close_bracket_is_literal() {
        let text = StyledText::new("[[red] a]b [[[red]c");
        assert_eq!(text.plain_text(), "[red] a]b [c");
        assert_eq!(
            ranges(&text),
            [(11..12, Some(css_color_of(css::RED)), None)]
        );
        assert!(text.problems().is_empty());
    }

    #[test]
    fn tags_that_are_still_open_run_to_the_end_without_a_problem() {
        let text = StyledText::new("ab[red]cd");
        assert_eq!(ranges(&text), [(2..4, Some(css_color_of(css::RED)), None)]);
        assert!(text.problems().is_empty());
    }

    #[test]
    fn an_empty_range_adds_no_highlight() {
        let text = StyledText::new("a[red][/red]b");
        assert!(text.highlights().is_empty());
        assert_eq!(text.plain_text(), "ab");
    }

    #[test]
    fn every_bad_tag_stays_visible_with_a_problem() {
        let cases = [
            ("[colr=red]oops[/colr]", MarkupProblemKind::UnknownTag),
            ("[effect=wave]x", MarkupProblemKind::UnknownTag),
            ("[]", MarkupProblemKind::UnknownTag),
            ("[nosuchname]x", MarkupProblemKind::UnknownName),
            ("[color=nosuchcolor]x", MarkupProblemKind::UnknownColor),
            ("[color=#12]x", MarkupProblemKind::BadHex),
            ("[background=#gg0000]x", MarkupProblemKind::BadHex),
            ("[wait=abc]x", MarkupProblemKind::BadSeconds),
            ("[wait=-1]x", MarkupProblemKind::BadSeconds),
            ("[wait=inf]x", MarkupProblemKind::BadSeconds),
            ("[/red]x", MarkupProblemKind::UnmatchedClose),
            ("[/]x", MarkupProblemKind::UnmatchedClose),
            ("a [red", MarkupProblemKind::UnterminatedTag),
        ];
        for (markup, kind) in cases {
            let text = StyledText::new(markup);
            assert_eq!(kinds(&text).first(), Some(&kind), "{markup}");
            assert!(text.pauses().is_empty(), "{markup}");
        }
        let text = StyledText::new("[colr=red]oops[/colr]");
        assert_eq!(text.plain_text(), "[colr=red]oops[/colr]");
        assert_eq!(text.problems().len(), 2);
        assert_eq!(
            text.problems().first().map(MarkupProblem::tag),
            Some("[colr=red]")
        );
        assert_eq!(
            kinds(&text),
            [
                MarkupProblemKind::UnknownTag,
                MarkupProblemKind::UnmatchedClose
            ]
        );
    }

    #[test]
    fn an_unterminated_bracket_before_another_tag_leaves_the_next_tag_working() {
        let text = StyledText::new("[a [red]b[/red]");
        assert_eq!(text.plain_text(), "[a b");
        assert_eq!(kinds(&text), [MarkupProblemKind::UnterminatedTag]);
        assert_eq!(ranges(&text), [(3..4, Some(css_color_of(css::RED)), None)]);
    }

    #[test]
    fn names_ignore_case_spaces_underscores_and_hyphens() {
        for name in ["Alice Blue", "alice_blue", "ALICEBLUE", "alice-blue"] {
            let text = StyledText::new(&format!("[color={name}]x[/color][{name}]y"));
            assert!(text.problems().is_empty(), "{name}");
            let alice = css_color_of(css::ALICE_BLUE);
            assert_eq!(
                ranges(&text),
                [(0..1, Some(alice), None), (1..2, Some(alice), None)],
                "{name}"
            );
        }
        let text = StyledText::new("[COLOR=red]a[/Color]");
        assert_eq!(ranges(&text).len(), 1);
        assert!(text.problems().is_empty());
    }

    #[test]
    fn hex_colors_come_in_three_forms() {
        let text = StyledText::new(
            "[color=#f80]a[/color][color=#ff8000]b[/color][color=#ff800040]c[/color]",
        );
        assert!(text.problems().is_empty());
        let orange = Color::srgb_u8(255, 136, 0);
        let exact = Color::srgb_u8(255, 128, 0);
        let faint = Color::srgba_u8(255, 128, 0, 64);
        assert_eq!(
            ranges(&text),
            [
                (0..1, Some(orange), None),
                (1..2, Some(exact), None),
                (2..3, Some(faint), None),
            ]
        );
    }

    #[test]
    fn indices_count_characters_not_bytes() {
        let text = StyledText::new("é[red]é[/red]é[wait=1]x[é");
        assert_eq!(text.plain_text(), "éééx[é");
        assert_eq!(ranges(&text), [(1..2, Some(css_color_of(css::RED)), None)]);
        assert_eq!(text.pauses(), [(3, 1.0)]);
        let problem = text.problems().first();
        assert_eq!(problem.map(MarkupProblem::position), Some(23));
    }

    #[test]
    fn pauses_sit_at_the_character_index_where_they_were_written() {
        let text = StyledText::new("[wait=0.25]ab[wait=1]c[wait=2][wait=3]");
        assert_eq!(text.plain_text(), "abc");
        assert_eq!(text.pauses(), [(0, 0.25), (2, 1.0), (3, 2.0), (3, 3.0)]);
    }

    #[test]
    fn a_typewriter_made_from_the_text_pauses_at_the_wait_spot() -> Result<(), TextPaintError> {
        let text = StyledText::new("ab[wait=1]cd");
        let reveal = text.typewriter(TypewriterReveal::new(2.0)?);
        let plain = text.plain_text();
        assert_eq!(reveal.visible_characters_at(plain, 1.0), 2);
        assert_eq!(reveal.visible_characters_at(plain, 2.0), 2);
        assert_eq!(reveal.visible_characters_at(plain, 2.5), 3);
        assert_eq!(reveal.visible_characters_at(plain, 3.0), 4);
        Ok(())
    }

    #[test]
    fn the_paint_keeps_the_base_highlights_before_the_text_highlights() {
        let base = TextPaint::solid(Color::WHITE)
            .with_highlight(TextHighlight::new(0..1).with_foreground(Color::BLACK));
        let paint = StyledText::new("[red]ab").paint(base);
        assert_eq!(paint.highlights().len(), 2);
        assert_eq!(
            paint
                .highlights()
                .first()
                .and_then(TextHighlight::foreground),
            Some(Color::BLACK)
        );
    }

    #[test]
    fn the_styled_writer_draws_highlighted_wrapped_cells() {
        let mut styles = TextStyles::default();
        styles.add("mark", CellPaint::new(Color::BLACK, Color::WHITE));
        let text = styles.parse("[red]ab[/red] [mark]cd[/mark] ef");
        let mut canvas = GridCanvas::new(8, 3, Cell::new(' ', Color::WHITE, Color::BLACK));
        canvas.write_styled_wrapped_text(
            IVec2::new(1, 0),
            &text,
            WrapRules::width(5),
            Color::WHITE,
        );
        let cell = |x: i32, y: i32| canvas.get(IVec2::new(x, y)).copied().unwrap_or_default();
        assert_eq!(cell(1, 0).glyph(), 'a');
        assert_eq!(cell(1, 0).foreground(), css_color_of(css::RED));
        assert_eq!(cell(3, 0).foreground(), Color::WHITE);
        // "ab cd" fits in 5 cells, then "ef" wraps.
        assert_eq!(cell(4, 0).glyph(), 'c');
        assert_eq!(cell(4, 0).foreground(), Color::BLACK);
        assert_eq!(cell(4, 0).background(), Color::WHITE);
        assert_eq!(cell(1, 1).glyph(), 'e');
        assert_eq!(cell(1, 1).background(), Color::BLACK);
    }
}
