//! Painted text: gradients, highlights, an optional background, and a typewriter reveal.
//!
//! Build a [`TextPaint`] and draw with
//! [`DrawTarget::write_painted_text`](super::DrawTarget::write_painted_text) or
//! [`DrawTarget::write_painted_wrapped_text`](super::DrawTarget::write_painted_wrapped_text). The
//! plain text writers are unchanged. Painted writers only write the characters of the text: they
//! never pad a window or a wrapped line with spaces, so whatever lies behind stays there.
//!
//! A [`TypewriterReveal`] turns a time into a count of characters to show. It is a pure function
//! of time, so seeking forward or backward needs no state.

use std::{fmt, ops::Range};

use bevy::prelude::*;

use super::{color::OklabGradient, grid::Cell, text_layout::DEFAULT_ELLIPSIS};

/// How a gradient spreads over the lines of a text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GradientSpan {
    /// One gradient from the first written character to the last, in reading order across all
    /// lines.
    WholeText,
    /// The gradient starts again on every line.
    EachLine,
}

/// The color of the glyphs of a painted text.
#[derive(Clone, Debug, PartialEq)]
pub enum TextForeground {
    /// Every character has this color.
    Solid(Color),
    /// Colors sampled from a gradient by the character's place in its span. A span of one
    /// character gets the gradient's start color.
    Gradient {
        /// The colors to sample.
        gradient: OklabGradient,
        /// Whether the gradient spans the whole text or each line.
        span: GradientSpan,
    },
}

/// A range of characters of the source text with colors of its own.
///
/// Characters are counted in `char`s of the text given to the writer: not cells, not bytes. For
/// wrapped text they are indices into the text given to `WrapLayout::lay_out`, so a hyphen that
/// the layout inserted or an ellipsis belongs to no highlight.
#[derive(Clone, Debug, PartialEq)]
pub struct TextHighlight {
    characters: Range<usize>,
    foreground: Option<Color>,
    background: Option<Color>,
}

impl TextHighlight {
    /// A highlight of `characters` that changes nothing until a color is added.
    pub fn new(characters: Range<usize>) -> Self {
        Self {
            characters,
            foreground: None,
            background: None,
        }
    }

    /// The same highlight with another glyph color.
    #[must_use]
    pub fn with_foreground(self, foreground: Color) -> Self {
        Self {
            foreground: Some(foreground),
            ..self
        }
    }

    /// The same highlight with a color behind the glyphs.
    #[must_use]
    pub fn with_background(self, background: Color) -> Self {
        Self {
            background: Some(background),
            ..self
        }
    }

    /// The highlighted character indices.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub fn characters(&self) -> &Range<usize> {
        &self.characters
    }

    /// The glyph color, or `None` to keep the paint's.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub fn foreground(&self) -> Option<Color> {
        self.foreground
    }

    /// The color behind the glyphs, or `None` to keep the paint's.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub fn background(&self) -> Option<Color> {
        self.background
    }
}

/// The colors of a painted text.
///
/// Without a background, every written cell keeps the background and the tint mode it had, and
/// only the glyph and its foreground change. With one, the cell is overwritten like the plain
/// text writers do. Highlights come last: when several cover a character, the latest one that
/// sets a color wins, separately for the foreground and the background. A highlight background
/// is drawn even when the paint has none, and then the cell keeps its tint mode.
#[derive(Clone, Debug, PartialEq)]
pub struct TextPaint {
    foreground: TextForeground,
    background: Option<Color>,
    highlights: Vec<TextHighlight>,
    ellipsis: char,
}

impl TextPaint {
    /// Text of one color that keeps each cell's background.
    pub fn solid(color: Color) -> Self {
        Self {
            foreground: TextForeground::Solid(color),
            background: None,
            highlights: Vec::new(),
            ellipsis: DEFAULT_ELLIPSIS,
        }
    }

    /// The same paint with another character that marks where one-line text is cut off. Wrapped
    /// text uses the ellipsis of its `WrapRules` instead.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    #[must_use]
    pub fn with_ellipsis(self, ellipsis: char) -> Self {
        Self { ellipsis, ..self }
    }

    /// The character that marks where one-line text is cut off, [`DEFAULT_ELLIPSIS`] unless
    /// changed.
    pub fn ellipsis(&self) -> char {
        self.ellipsis
    }

    /// Text colored by `gradient` over `span` that keeps each cell's background.
    pub fn gradient(gradient: OklabGradient, span: GradientSpan) -> Self {
        Self {
            foreground: TextForeground::Gradient { gradient, span },
            background: None,
            highlights: Vec::new(),
            ellipsis: DEFAULT_ELLIPSIS,
        }
    }

    /// The same paint that overwrites the background of every written cell.
    #[must_use]
    pub fn with_background(self, background: Color) -> Self {
        Self {
            background: Some(background),
            ..self
        }
    }

    /// The same paint with one more highlight, which wins over the ones added before it.
    #[must_use]
    pub fn with_highlight(mut self, highlight: TextHighlight) -> Self {
        self.highlights.push(highlight);
        self
    }

    /// The glyph colors.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub fn foreground(&self) -> &TextForeground {
        &self.foreground
    }

    /// The background that overwrites cells, or `None` to keep them.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub fn background(&self) -> Option<Color> {
        self.background
    }

    /// The highlights, earliest first.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub fn highlights(&self) -> &[TextHighlight] {
        &self.highlights
    }

    /// The cell to write for `placed`, given the cell that is there now. `total` is the number of
    /// placed characters.
    pub(super) fn painted_cell(
        &self,
        placed: &PlacedCharacter,
        total: usize,
        existing: Cell,
    ) -> Cell {
        let mut foreground = match &self.foreground {
            TextForeground::Solid(color) => *color,
            TextForeground::Gradient { gradient, span } => {
                let position = match span {
                    GradientSpan::WholeText => span_position(placed.order, total),
                    GradientSpan::EachLine => span_position(placed.line_order, placed.line_length),
                };
                gradient.sample(position)
            }
        };
        let mut highlighted_background = None;
        if let Some(index) = placed.source_index {
            for highlight in self
                .highlights
                .iter()
                .filter(|highlight| highlight.characters.contains(&index))
            {
                foreground = highlight.foreground.unwrap_or(foreground);
                highlighted_background = highlight.background.or(highlighted_background);
            }
        }
        match (self.background, highlighted_background) {
            (Some(paint_background), highlight) => Cell::new(
                placed.glyph,
                foreground,
                highlight.unwrap_or(paint_background),
            ),
            (None, Some(background)) => Cell {
                glyph: placed.glyph,
                foreground,
                background,
                ..existing
            },
            (None, None) => Cell {
                glyph: placed.glyph,
                foreground,
                ..existing
            },
        }
    }
}

/// Where item `order` of `count` lies from 0.0 to 1.0. One item sits at 0.0.
fn span_position(order: usize, count: usize) -> f32 {
    if count <= 1 {
        0.0
    } else {
        order as f32 / (count - 1) as f32
    }
}

/// One character of a painted text with its place on the grid and in the text.
#[derive(Clone, Copy, Debug)]
pub(super) struct PlacedCharacter {
    glyph: char,
    pub(super) column: i64,
    pub(super) row: i64,
    line_number: usize,
    source_index: Option<usize>,
    /// How many source characters must be revealed before this one shows.
    reveal_after: usize,
    order: usize,
    line_order: usize,
    line_length: usize,
}

impl PlacedCharacter {
    /// A character of the source text at `source_index`.
    pub(super) fn from_source(
        glyph: char,
        column: i64,
        row: i64,
        line_number: usize,
        source_index: usize,
    ) -> Self {
        Self::new(
            glyph,
            column,
            row,
            line_number,
            Some(source_index),
            source_index.saturating_add(1),
        )
    }

    /// A character that the writer adds (an ellipsis or a hyphen), shown with the
    /// `revealed_before` source characters before it, and never before the first one.
    pub(super) fn added(
        glyph: char,
        column: i64,
        row: i64,
        line_number: usize,
        revealed_before: usize,
    ) -> Self {
        Self::new(
            glyph,
            column,
            row,
            line_number,
            None,
            revealed_before.max(1),
        )
    }

    fn new(
        glyph: char,
        column: i64,
        row: i64,
        line_number: usize,
        source_index: Option<usize>,
        reveal_after: usize,
    ) -> Self {
        Self {
            glyph,
            column,
            row,
            line_number,
            source_index,
            reveal_after,
            order: 0,
            line_order: 0,
            line_length: 0,
        }
    }

    /// Whether the character shows when `visible_characters` source characters are revealed.
    pub(super) fn is_revealed(&self, visible_characters: Option<usize>) -> bool {
        visible_characters.is_none_or(|visible| self.reveal_after <= visible)
    }
}

/// Fills in the reading order of `placements` and their order within their lines. Characters of
/// one line must be next to each other.
pub(super) fn number_placements(placements: &mut [PlacedCharacter]) {
    for (order, placed) in placements.iter_mut().enumerate() {
        placed.order = order;
    }
    for line in placements.chunk_by_mut(|first, second| first.line_number == second.line_number) {
        let line_length = line.len();
        for (line_order, placed) in line.iter_mut().enumerate() {
            placed.line_order = line_order;
            placed.line_length = line_length;
        }
    }
}

/// Why a [`TypewriterReveal`] could not be built.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TextPaintError {
    /// The speed is zero, negative, NaN, or infinite.
    InvalidSpeed {
        /// The rejected characters per second.
        characters_per_second: f32,
    },
    /// A pause is negative, NaN, or infinite.
    InvalidPause {
        /// The rejected pause in seconds.
        seconds: f32,
    },
}

impl fmt::Display for TextPaintError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSpeed {
                characters_per_second,
            } => write!(
                formatter,
                "typewriter speed {characters_per_second} must be positive and finite"
            ),
            Self::InvalidPause { seconds } => {
                write!(
                    formatter,
                    "typewriter pause {seconds} must be zero or more and finite"
                )
            }
        }
    }
}

impl std::error::Error for TextPaintError {}

#[derive(Clone, Debug, PartialEq)]
struct PauseRule {
    characters: String,
    seconds: f32,
}

/// A typewriter timing: a steady speed, plus extra pauses after chosen characters.
///
/// Character `k` (counting from 0) shows `(k + 1) / characters_per_second` seconds after the
/// start, plus every pause owed for the characters before it. [`visible_characters_at`]
/// (Self::visible_characters_at) is a pure function of the time, so any time can be asked in any
/// order.
#[derive(Clone, Debug, PartialEq)]
pub struct TypewriterReveal {
    characters_per_second: f32,
    pauses: Vec<PauseRule>,
}

impl TypewriterReveal {
    /// A reveal of `characters_per_second` characters each second and no pauses.
    ///
    /// # Errors
    /// Returns [`TextPaintError::InvalidSpeed`] when the speed is not positive and finite.
    pub fn new(characters_per_second: f32) -> Result<Self, TextPaintError> {
        if characters_per_second.is_finite() && characters_per_second > 0.0 {
            Ok(Self {
                characters_per_second,
                pauses: Vec::new(),
            })
        } else {
            Err(TextPaintError::InvalidSpeed {
                characters_per_second,
            })
        }
    }

    /// The same reveal that waits `seconds` more after each character found in `characters`
    /// (for example `".,!?"`). Pauses of several rules add up.
    ///
    /// # Errors
    /// Returns [`TextPaintError::InvalidPause`] when `seconds` is negative or not finite.
    pub fn with_pause_after(
        mut self,
        characters: &str,
        seconds: f32,
    ) -> Result<Self, TextPaintError> {
        if !seconds.is_finite() || seconds < 0.0 {
            return Err(TextPaintError::InvalidPause { seconds });
        }
        self.pauses.push(PauseRule {
            characters: characters.to_owned(),
            seconds,
        });
        Ok(self)
    }

    /// The speed in characters per second, without pauses.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub fn characters_per_second(&self) -> f32 {
        self.characters_per_second
    }

    /// How many characters of `text` show `seconds` after the start. Zero for a time that is
    /// negative, zero, or NaN, and never more than the number of characters in `text`. Pass the
    /// result as `visible_characters` to the painted writers.
    pub fn visible_characters_at(&self, text: &str, seconds: f32) -> usize {
        if seconds.is_nan() || seconds <= 0.0 {
            return 0;
        }
        let seconds = f64::from(seconds);
        let speed = f64::from(self.characters_per_second);
        let mut pause_total = 0.0;
        let mut revealed = 0;
        for (index, character) in text.chars().enumerate() {
            let appears_at = (index + 1) as f64 / speed + pause_total;
            if appears_at > seconds {
                break;
            }
            revealed = index + 1;
            pause_total += self.pause_after(character);
        }
        revealed
    }

    fn pause_after(&self, character: char) -> f64 {
        self.pauses
            .iter()
            .filter(|rule| rule.characters.contains(character))
            .map(|rule| f64::from(rule.seconds))
            .sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::{
        BreakMode, DEFAULT_ELLIPSIS, DrawTarget, GlyphTint, GridCanvas, TextLine, WrapLayout,
        WrapRules,
    };

    const RED: Color = Color::srgb(1.0, 0.0, 0.0);
    const BLUE: Color = Color::srgb(0.0, 0.0, 1.0);
    const GREEN: Color = Color::srgb(0.0, 1.0, 0.0);

    fn ramp() -> OklabGradient {
        OklabGradient::new([(0.0, Color::BLACK), (1.0, Color::WHITE)])
    }

    fn canvas() -> GridCanvas {
        GridCanvas::new(20, 6, Cell::new(' ', Color::WHITE, Color::BLACK))
    }

    fn line(width_cells: u32) -> TextLine {
        TextLine {
            x: 0,
            y: 0,
            width_cells,
        }
    }

    fn cell(canvas: &GridCanvas, x: u32, y: u32) -> Cell {
        canvas
            .get(IVec2::new(x.cast_signed(), y.cast_signed()))
            .copied()
            .unwrap_or_default()
    }

    fn glyphs(canvas: &GridCanvas, y: u32, length: u32) -> String {
        (0..length).map(|x| cell(canvas, x, y).glyph).collect()
    }

    fn wrapped(text: &str, first: i32, last: i32, mode: BreakMode) -> WrapLayout {
        let mut layout = WrapLayout::default();
        layout.lay_out(text, &WrapRules::between(first, last).with_break_mode(mode));
        layout
    }

    #[test]
    fn whole_text_gradient_runs_from_first_to_last_character() {
        let mut target = canvas();
        let paint = TextPaint::gradient(ramp(), GradientSpan::WholeText);
        target.write_painted_text(line(10), "abcde", &paint, None);
        assert_eq!(cell(&target, 0, 0).foreground, ramp().sample(0.0));
        assert_eq!(cell(&target, 2, 0).foreground, ramp().sample(0.5));
        assert_eq!(cell(&target, 4, 0).foreground, ramp().sample(1.0));
    }

    #[test]
    fn one_character_uses_the_gradient_start() {
        let mut target = canvas();
        let paint = TextPaint::gradient(ramp(), GradientSpan::WholeText);
        target.write_painted_text(line(10), "a", &paint, None);
        assert_eq!(cell(&target, 0, 0).foreground, ramp().sample(0.0));
    }

    #[test]
    fn whole_text_spreads_over_lines_and_each_line_restarts() {
        let layout = wrapped("ab cd", 0, 1, BreakMode::Word);
        let mut whole = canvas();
        let paint = TextPaint::gradient(ramp(), GradientSpan::WholeText);
        whole.write_painted_wrapped_text(0, &layout, &paint, None);
        assert_eq!(glyphs(&whole, 1, 2), "cd");
        assert_eq!(cell(&whole, 0, 1).foreground, ramp().sample(2.0 / 3.0));
        assert_eq!(cell(&whole, 1, 1).foreground, ramp().sample(1.0));

        let mut each = canvas();
        let paint = TextPaint::gradient(ramp(), GradientSpan::EachLine);
        each.write_painted_wrapped_text(0, &layout, &paint, None);
        assert_eq!(cell(&each, 0, 1).foreground, ramp().sample(0.0));
        assert_eq!(cell(&each, 1, 1).foreground, ramp().sample(1.0));
    }

    #[test]
    fn later_highlights_win_per_field() {
        let mut target = canvas();
        let paint = TextPaint::solid(Color::WHITE)
            .with_highlight(TextHighlight::new(0..3).with_foreground(RED))
            .with_highlight(TextHighlight::new(1..2).with_foreground(BLUE))
            .with_highlight(TextHighlight::new(2..4).with_background(GREEN));
        target.write_painted_text(line(10), "abcd", &paint, None);
        let foregrounds: Vec<Color> = (0..4).map(|x| cell(&target, x, 0).foreground).collect();
        assert_eq!(foregrounds, [RED, BLUE, RED, Color::WHITE]);
        assert_eq!(cell(&target, 1, 0).background, Color::BLACK);
        assert_eq!(cell(&target, 2, 0).background, GREEN);
        assert_eq!(cell(&target, 3, 0).background, GREEN);
    }

    #[test]
    fn no_background_keeps_cells_and_a_background_overwrites() {
        let mut kept = GridCanvas::new(
            4,
            1,
            Cell::new(' ', Color::WHITE, RED).with_tint(GlyphTint::OwnColors),
        );
        kept.write_painted_text(line(4), "ab", &TextPaint::solid(GREEN), None);
        let kept_cell = cell(&kept, 0, 0);
        assert_eq!(kept_cell.background, RED);
        assert_eq!(kept_cell.tint, GlyphTint::OwnColors);
        assert_eq!(kept_cell.foreground, GREEN);
        assert_eq!(cell(&kept, 2, 0).glyph, ' ');

        let mut overwritten = GridCanvas::new(
            4,
            1,
            Cell::new(' ', Color::WHITE, RED).with_tint(GlyphTint::OwnColors),
        );
        let paint = TextPaint::solid(GREEN).with_background(BLUE);
        overwritten.write_painted_text(line(4), "ab", &paint, None);
        assert_eq!(cell(&overwritten, 0, 0).background, BLUE);
        assert_eq!(cell(&overwritten, 0, 0).tint, GlyphTint::Foreground);
    }

    #[test]
    fn highlights_follow_source_indices_through_a_hyphenated_wrap() {
        let text = "Hyphenation table associate project hyphenation";
        let layout = wrapped(text, 1, 16, BreakMode::Hyphenate);
        let paint = TextPaint::solid(Color::WHITE)
            .with_highlight(TextHighlight::new(14..15).with_background(RED));
        let mut target = canvas();
        target.write_painted_wrapped_text(0, &layout, &paint, None);
        assert_eq!(glyphs(&target, 0, 16), " Hyphenation ta-");
        assert_eq!(glyphs(&target, 1, 4), " ble");
        assert_eq!(cell(&target, 1, 1).background, RED);
        assert_eq!(cell(&target, 2, 1).background, Color::BLACK);
        assert_eq!(cell(&target, 15, 0).background, Color::BLACK);
    }

    #[test]
    fn a_long_word_split_without_hyphens_keeps_its_indices() {
        let layout = wrapped("abcdefgh", 0, 2, BreakMode::Character);
        let paint = TextPaint::solid(Color::WHITE)
            .with_highlight(TextHighlight::new(3..4).with_foreground(RED));
        let mut target = canvas();
        target.write_painted_wrapped_text(0, &layout, &paint, None);
        assert_eq!(glyphs(&target, 1, 3), "def");
        assert_eq!(cell(&target, 0, 1).foreground, RED);
        assert_eq!(cell(&target, 1, 1).foreground, Color::WHITE);
    }

    #[test]
    fn unrevealed_characters_are_not_written() {
        let mut target = canvas();
        target.write_painted_text(line(10), "abcd", &TextPaint::solid(RED), Some(2));
        assert_eq!(glyphs(&target, 0, 4), "ab  ");
        let mut none = canvas();
        none.write_painted_text(line(10), "abcd", &TextPaint::solid(RED), Some(0));
        assert_eq!(glyphs(&none, 0, 4), "    ");
    }

    #[test]
    fn a_wrap_hyphen_shows_with_the_character_before_it() {
        let text = "Hyphenation table associate project hyphenation";
        let layout = wrapped(text, 1, 16, BreakMode::Hyphenate);
        let paint = TextPaint::solid(Color::WHITE);
        let mut early = canvas();
        early.write_painted_wrapped_text(0, &layout, &paint, Some(13));
        assert_eq!(cell(&early, 13, 0).glyph, 't');
        assert_eq!(cell(&early, 14, 0).glyph, ' ');
        assert_eq!(cell(&early, 15, 0).glyph, ' ');
        let mut later = canvas();
        later.write_painted_wrapped_text(0, &layout, &paint, Some(14));
        assert_eq!(cell(&later, 15, 0).glyph, '-');
    }

    #[test]
    fn truncated_text_ends_with_the_ellipsis_and_clipping_does_not_panic() {
        let mut target = canvas();
        target.write_painted_text(line(4), "abcdef", &TextPaint::solid(RED), None);
        assert_eq!(glyphs(&target, 0, 5), format!("abc{DEFAULT_ELLIPSIS} "));
        let shifted = TextLine {
            x: -2,
            y: 9,
            width_cells: 4,
        };
        target.write_painted_text(shifted, "abcdef", &TextPaint::solid(RED), None);
        let off_left = TextLine {
            x: -2,
            y: 1,
            width_cells: 8,
        };
        target.write_painted_text(off_left, "abcdef", &TextPaint::solid(RED), None);
        assert_eq!(glyphs(&target, 1, 4), "cdef");
    }

    #[test]
    fn a_custom_ellipsis_marks_the_cut() {
        let mut target = canvas();
        let paint = TextPaint::solid(RED).with_ellipsis('~');
        assert_eq!(paint.ellipsis(), '~');
        target.write_painted_text(line(4), "abcdef", &paint, None);
        assert_eq!(glyphs(&target, 0, 4), "abc~");
    }

    fn reveal() -> Result<TypewriterReveal, TextPaintError> {
        TypewriterReveal::new(2.0)?.with_pause_after(",.", 1.0)
    }

    #[test]
    fn reveal_counts_at_known_times() -> Result<(), TextPaintError> {
        let plain = TypewriterReveal::new(2.0)?;
        assert_eq!(plain.visible_characters_at("abcd", 0.0), 0);
        assert_eq!(plain.visible_characters_at("abcd", 0.5), 1);
        assert_eq!(plain.visible_characters_at("abcd", 0.75), 1);
        assert_eq!(plain.visible_characters_at("abcd", 1.5), 3);
        assert_eq!(plain.visible_characters_at("abcd", 2.0), 4);
        Ok(())
    }

    #[test]
    fn reveal_waits_after_pause_characters() -> Result<(), TextPaintError> {
        let reveal = reveal()?;
        assert_eq!(reveal.visible_characters_at("a,bc", 0.5), 1);
        assert_eq!(reveal.visible_characters_at("a,bc", 1.0), 2);
        assert_eq!(reveal.visible_characters_at("a,bc", 2.0), 2);
        assert_eq!(reveal.visible_characters_at("a,bc", 2.5), 3);
        assert_eq!(reveal.visible_characters_at("a,bc", 3.0), 4);
        Ok(())
    }

    #[test]
    fn reveal_handles_odd_times_and_texts() -> Result<(), TextPaintError> {
        let reveal = reveal()?;
        assert_eq!(reveal.visible_characters_at("abc", -5.0), 0);
        assert_eq!(reveal.visible_characters_at("abc", f32::NAN), 0);
        assert_eq!(reveal.visible_characters_at("abc", f32::INFINITY), 3);
        assert_eq!(reveal.visible_characters_at("abc", f32::MAX), 3);
        assert_eq!(reveal.visible_characters_at("", 100.0), 0);
        assert_eq!(reveal.visible_characters_at("héé", 100.0), 3);
        Ok(())
    }

    #[test]
    fn reveal_rejects_bad_speeds_and_pauses() -> Result<(), TextPaintError> {
        for speed in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert!(matches!(
                TypewriterReveal::new(speed),
                Err(TextPaintError::InvalidSpeed { .. })
            ));
        }
        let reveal = TypewriterReveal::new(1.0)?;
        for seconds in [-0.1, f32::NAN, f32::INFINITY] {
            assert!(matches!(
                reveal.clone().with_pause_after(".", seconds),
                Err(TextPaintError::InvalidPause { .. })
            ));
        }
        assert!(reveal.with_pause_after(".", 0.0).is_ok());
        Ok(())
    }

    #[test]
    fn accessors_return_what_was_built() -> Result<(), TextPaintError> {
        let highlight = TextHighlight::new(2..5)
            .with_foreground(RED)
            .with_background(BLUE);
        assert_eq!(highlight.characters(), &(2..5));
        assert_eq!(highlight.foreground(), Some(RED));
        assert_eq!(highlight.background(), Some(BLUE));
        let paint = TextPaint::solid(RED)
            .with_background(BLUE)
            .with_highlight(highlight.clone());
        assert_eq!(paint.foreground(), &TextForeground::Solid(RED));
        assert_eq!(paint.background(), Some(BLUE));
        assert_eq!(paint.highlights(), &[highlight]);
        let reveal = TypewriterReveal::new(12.0)?;
        assert!((reveal.characters_per_second() - 12.0).abs() < f32::EPSILON);
        Ok(())
    }
}
