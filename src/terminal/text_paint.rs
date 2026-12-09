//! Painted text: gradients, highlights, an optional background, and a typewriter reveal.
//!
//! Every text writer ([`write_text`](super::GridCanvas::write_text) and the
//! [`DrawTarget`](super::DrawTarget) text methods) takes a paint after the place and the text
//! (the revealed writers add a character count after it). The paint is anything that converts into a [`TextPaint`]: a
//! [`CellPaint`] for plain colors, or a [`TextPaint`] (by value or by reference) for gradients and
//! highlights. A writer with a width fills the rest of that width with spaces in the same paint, so
//! a shorter text never leaves old characters behind.
//!
//! A [`TypewriterReveal`] turns a time into a count of characters to show. It is a pure function
//! of time, so seeking forward or backward needs no state.

use std::{fmt, ops::Range};

use bevy::prelude::*;

use super::{
    cell_style::{CellEffectId, CellStyle},
    color::{CellColorPart, OklabGradient},
    grid::Cell,
    paint::CellPaint,
};

/// How a gradient spreads over the lines of a text.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq)]
pub enum GradientSpan {
    /// One gradient from the first written character to the last, in reading order across all
    /// lines.
    WholeText,
    /// The gradient starts again on every line.
    EachLine,
}

/// The color of the glyphs of a painted text.
#[derive(Reflect, Clone, Debug, PartialEq)]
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

/// A range of characters of the source text with colors and a per-cell effect of its own.
///
/// Characters are counted in `char`s of the text given to the writer: not cells, not bytes. For
/// wrapped text they are indices into the text given to `WrapLayout::lay_out`, so a hyphen that
/// the layout inserted or an ellipsis belongs to no highlight.
#[derive(Reflect, Clone, Debug, PartialEq)]
pub struct TextHighlight {
    characters: Range<usize>,
    foreground: Option<Color>,
    background: Option<Color>,
    effect: Option<CellEffectId>,
    style: CellStyle,
    removed_style: CellStyle,
    gradient: Option<(OklabGradient, CellColorPart)>,
}

impl TextHighlight {
    /// A highlight of `characters` that changes nothing until a color, a style, or an effect is
    /// added.
    pub fn new(characters: Range<usize>) -> Self {
        Self {
            characters,
            foreground: None,
            background: None,
            effect: None,
            style: CellStyle::NONE,
            removed_style: CellStyle::NONE,
            gradient: None,
        }
    }

    /// The same highlight that colors the `target` colors of its characters from `gradient`: the
    /// first character gets the gradient's start, the last one its end, and the ones between
    /// are spread evenly over the highlight's own characters. A highlight of one character gets
    /// the start color. Spaces and line breaks in the span count as characters. Unlike a
    /// [`TextPaint`] gradient, which follows the whole text or each line, this one follows the
    /// highlight's own span. A plain color of this highlight (from
    /// [`with_foreground`](Self::with_foreground) or [`with_background`](Self::with_background))
    /// wins over the gradient on the same color.
    #[must_use]
    pub fn with_gradient(self, gradient: OklabGradient, target: CellColorPart) -> Self {
        Self {
            gradient: Some((gradient, target)),
            ..self
        }
    }

    /// The same highlight that also adds the decorations of `style` (underline, strikethrough) to
    /// every cell it covers, on top of the paint's own style change. Adding an empty style does
    /// nothing.
    ///
    /// Where highlights overlap they apply in order, the latest last: each one takes its removed
    /// decorations off the result so far and then adds its own. A decoration this highlight
    /// adds is no longer in its removed part.
    #[must_use]
    pub fn with_style_added(self, style: CellStyle) -> Self {
        Self {
            style: self.style | style,
            removed_style: self.removed_style.without(style),
            ..self
        }
    }

    /// The same highlight that also takes the decorations of `style` off every cell it covers
    /// (for example to cancel an underline from a highlight around it). Removing an empty style
    /// does nothing. A decoration this highlight removes is no longer in its added part.
    #[must_use]
    pub fn with_style_removed(self, style: CellStyle) -> Self {
        Self {
            style: self.style.without(style),
            removed_style: self.removed_style | style,
            ..self
        }
    }

    /// The same highlight that puts the per-cell effect `effect` on every cell it covers.
    #[must_use]
    pub fn with_effect(self, effect: CellEffectId) -> Self {
        Self {
            effect: Some(effect),
            ..self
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

    /// This highlight with its characters moved `offset` characters later and every other part
    /// the same. Crate-private: only the joining of texts needs it, and a clone with one field
    /// replaced cannot drop a field that is added later.
    pub(super) fn shifted(&self, offset: usize) -> Self {
        Self {
            characters: self.characters.start + offset..self.characters.end + offset,
            ..self.clone()
        }
    }

    /// The highlighted character indices.
    pub fn characters(&self) -> &Range<usize> {
        &self.characters
    }

    /// The glyph color, or `None` to keep the paint's.
    pub fn foreground(&self) -> Option<Color> {
        self.foreground
    }

    /// The color behind the glyphs, or `None` to keep the paint's.
    pub fn background(&self) -> Option<Color> {
        self.background
    }

    /// The per-cell effect the covered cells get, or `None` to keep the paint's.
    pub fn effect(&self) -> Option<CellEffectId> {
        self.effect
    }

    /// The decorations the covered cells get on top of their own, or an empty style for none.
    pub fn style(&self) -> CellStyle {
        self.style
    }

    /// The gradient and the colors it paints, or `None` for no gradient.
    pub fn gradient(&self) -> Option<(&OklabGradient, CellColorPart)> {
        self.gradient
            .as_ref()
            .map(|(gradient, target)| (gradient, *target))
    }

    /// The decorations the covered cells lose, or an empty style for none. They come off before
    /// [`style`](Self::style) is added.
    pub fn removed_style(&self) -> CellStyle {
        self.removed_style
    }
}

/// The colors of a painted text, and the text decorations (style) and effect its cells get.
///
/// Every written cell gets its glyph and the tint [`GlyphTint::Foreground`](super::GlyphTint),
/// like [`CellPaint::apply`] does for a written glyph. A color the paint does not set stays as it
/// was in the cell: a paint made by [`solid`](Self::solid) or [`gradient`](Self::gradient) sets
/// the foreground, [`with_background`](Self::with_background) sets the background, and a
/// [`CellPaint`] without a foreground gives a paint that keeps each cell's foreground. The
/// `default()` paint sets no color at all, so it keeps every cell's colors, and
/// `TextPaint::default().inverted()` swaps them.
/// Highlights come next: when several cover a character, the latest one that sets a color wins,
/// separately for the foreground and the background, and the latest one that names an effect puts
/// it on the cell (over the effect change of the paint itself). An [`inverted`](Self::inverted)
/// paint swaps
/// the foreground and background of each written cell last.
///
/// ```ignore
/// // Plain colors: pass a CellPaint.
/// grid.write_text(IVec2::new(2, 1), "Score", CellPaint::new(WHITE, BLACK));
/// // Gradients and highlights: pass a TextPaint, by value or by reference.
/// let title = TextPaint::gradient(sunset, GradientSpan::WholeText);
/// grid.write_text(IVec2::new(2, 3), "Title", &title);
/// ```
#[derive(Reflect, Clone, Debug, Default, PartialEq)]
pub struct TextPaint {
    foreground: Option<TextForeground>,
    background: Option<Color>,
    highlights: Vec<TextHighlight>,
    inverted: bool,
    /// The style and effect changes that every written cell gets. Holds no colors.
    changes: CellPaint,
}

impl From<CellPaint> for TextPaint {
    /// A paint with the colors of `paint`: a solid foreground when it has one (none keeps each
    /// cell's foreground), its background, and its inverted flag. Its style and effect changes
    /// apply to every written cell; a paint that names none keeps each cell's own.
    fn from(paint: CellPaint) -> Self {
        Self {
            foreground: paint.foreground_color().map(TextForeground::Solid),
            background: paint.background_color(),
            highlights: Vec::new(),
            inverted: paint.is_inverted(),
            changes: paint.style_and_effect(),
        }
    }
}

impl From<&CellPaint> for TextPaint {
    /// A paint with the colors of `paint`, so a held `&CellPaint` can be passed directly.
    fn from(paint: &CellPaint) -> Self {
        Self::from(*paint)
    }
}

impl From<Color> for TextPaint {
    /// A plain color is the foreground color; the background stays as it is. The same as
    /// `TextPaint::from(CellPaint::foreground(color))`.
    fn from(color: Color) -> Self {
        Self::solid(color)
    }
}

impl From<&Self> for TextPaint {
    /// A copy of `paint`, so a paint that is kept can be passed by reference.
    fn from(paint: &Self) -> Self {
        paint.clone()
    }
}

impl TextPaint {
    /// Text of one color that keeps each cell's background.
    pub fn solid(color: Color) -> Self {
        Self {
            foreground: Some(TextForeground::Solid(color)),
            background: None,
            highlights: Vec::new(),
            inverted: false,
            changes: CellPaint::default(),
        }
    }

    /// Text colored by `gradient` over `span` that keeps each cell's background.
    pub fn gradient(gradient: OklabGradient, span: GradientSpan) -> Self {
        Self {
            foreground: Some(TextForeground::Gradient { gradient, span }),
            background: None,
            highlights: Vec::new(),
            inverted: false,
            changes: CellPaint::default(),
        }
    }

    /// The same paint that also sets the text decorations of every written cell to `style`. A
    /// paint without a style keeps each cell's own. The last style call on a paint wins.
    #[must_use]
    pub fn with_style(self, style: CellStyle) -> Self {
        Self {
            changes: self.changes.with_style(style),
            ..self
        }
    }

    /// The same paint that adds the decorations of `style` to those each written cell has.
    #[must_use]
    pub fn with_style_added(self, style: CellStyle) -> Self {
        Self {
            changes: self.changes.with_style_added(style),
            ..self
        }
    }

    /// The same paint that takes the decorations of `style` off each written cell.
    #[must_use]
    pub fn with_style_removed(self, style: CellStyle) -> Self {
        Self {
            changes: self.changes.with_style_removed(style),
            ..self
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

    /// The same paint, but each written cell swaps its foreground and background as the last step,
    /// the same rule as [`CellPaint::inverted`].
    #[must_use]
    pub fn inverted(self) -> Self {
        Self {
            inverted: true,
            ..self
        }
    }

    /// The same paint with one more highlight, which wins over the ones added before it.
    #[must_use]
    pub fn with_highlight(mut self, highlight: TextHighlight) -> Self {
        self.highlights.push(highlight);
        self
    }

    /// The glyph colors, or `None` when the paint keeps each cell's foreground.
    pub fn foreground(&self) -> Option<&TextForeground> {
        self.foreground.as_ref()
    }

    /// Whether written cells swap their foreground and background last.
    pub fn is_inverted(&self) -> bool {
        self.inverted
    }

    /// The background that overwrites cells, or `None` to keep them.
    pub fn background(&self) -> Option<Color> {
        self.background
    }

    /// The highlights, earliest first.
    pub fn highlights(&self) -> &[TextHighlight] {
        &self.highlights
    }

    /// The cell to write for `placed`, given the cell that is there now. `total` is the number of
    /// placed characters.
    ///
    /// The glyph is always written, so the tint becomes [`GlyphTint::Foreground`](super::GlyphTint)
    /// whatever the paint sets: the same rule as [`CellPaint::apply`].
    pub(super) fn painted_cell(
        &self,
        placed: &PlacedCharacter,
        total: usize,
        existing: Cell,
    ) -> Cell {
        let mut foreground = self.foreground.as_ref().map(|foreground| match foreground {
            TextForeground::Solid(color) => *color,
            TextForeground::Gradient { gradient, span } => {
                let position = match span {
                    GradientSpan::WholeText => span_position(placed.order, total),
                    GradientSpan::EachLine => span_position(placed.line_order, placed.line_length),
                };
                gradient.sample(position)
            }
        });
        let mut background = self.background;
        let mut effect = None;
        let mut removed_style = CellStyle::NONE;
        let mut added_style = CellStyle::NONE;
        if let Some(index) = placed.source_index {
            for highlight in self
                .highlights
                .iter()
                .filter(|highlight| highlight.characters.contains(&index))
            {
                if let Some((gradient, target)) = &highlight.gradient {
                    let color = gradient.sample(span_position(
                        index - highlight.characters.start,
                        highlight.characters.len(),
                    ));
                    if *target != CellColorPart::Background {
                        foreground = Some(color);
                    }
                    if *target != CellColorPart::Foreground {
                        background = Some(color);
                    }
                }
                foreground = highlight.foreground.or(foreground);
                background = highlight.background.or(background);
                effect = highlight.effect.or(effect);
                // This highlight's edit comes after the edits so far: remove, then add.
                removed_style |= highlight.removed_style;
                added_style = added_style
                    .without(highlight.removed_style)
                    .union(highlight.style);
            }
        }
        let mut paint = self.cell_paint(foreground, background);
        paint = paint.with_style_edited_after(removed_style, added_style);
        if let Some(effect) = effect {
            paint = paint.with_effect(effect);
        }
        paint.apply(existing, Some(placed.glyph))
    }

    /// The cell to write where the paint has no character: a space in the paint's colors. A
    /// gradient gives its start color. Highlights do not apply.
    pub(super) fn blank_cell(&self, existing: Cell) -> Cell {
        let foreground = self.foreground.as_ref().map(|foreground| match foreground {
            TextForeground::Solid(color) => *color,
            TextForeground::Gradient { gradient, .. } => gradient.sample(0.0),
        });
        self.cell_paint(foreground, self.background)
            .apply(existing, Some(' '))
    }

    fn cell_paint(&self, foreground: Option<Color>, background: Option<Color>) -> CellPaint {
        let mut paint = self.changes;
        if let Some(foreground) = foreground {
            paint = paint.with_foreground(foreground);
        }
        if let Some(background) = background {
            paint = paint.with_background(background);
        }
        if self.inverted {
            paint = paint.inverted();
        }
        paint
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
    /// How many cells the character takes, from `column` on: 2 for a wide character on a grid
    /// that stores wide pairs. The next character of the line is placed that many columns on.
    width_cells: usize,
}

impl PlacedCharacter {
    /// A copy that takes `width_cells` cells (1 or 2) starting at its column.
    pub(super) fn with_width_cells(self, width_cells: usize) -> Self {
        Self {
            width_cells,
            ..self
        }
    }

    /// How many cells the character takes, starting at its column.
    pub(super) fn width_cells(&self) -> usize {
        self.width_cells
    }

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

    /// Character `index` of a one-line text of `total` characters, already numbered, so that
    /// `write_text` needs no list of placements.
    pub(super) fn in_single_line(
        glyph: char,
        column: i64,
        row: i64,
        index: usize,
        total: usize,
    ) -> Self {
        Self {
            order: index,
            line_order: index,
            line_length: total,
            ..Self::from_source(glyph, column, row, 0, index)
        }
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
            width_cells: 1,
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

/// A typewriter timing: a steady speed, plus extra pauses after chosen characters or at chosen
/// places in the text.
///
/// Character `k` (counting from 0) shows `(k + 1) / characters_per_second` seconds after the
/// start, plus every pause owed for the characters before it and every
/// [`with_pause_at`](Self::with_pause_at) pause placed at `k` or earlier.
/// [`visible_characters_at`](Self::visible_characters_at) is a pure function of the time, so any
/// time can be asked in any order.
#[derive(Clone, Debug, PartialEq)]
pub struct TypewriterReveal {
    characters_per_second: f32,
    pauses: Vec<PauseRule>,
    placed_pauses: Vec<(usize, f32)>,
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
                placed_pauses: Vec::new(),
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

    /// The same reveal that waits `seconds` more once `character_index` characters are shown, so
    /// the character with that index (counting from 0) appears `seconds` later. Pauses at the same
    /// place add up, and a place at or past the end of the text has no effect.
    ///
    /// # Errors
    /// Returns [`TextPaintError::InvalidPause`] when `seconds` is negative or not finite.
    pub fn with_pause_at(
        mut self,
        character_index: usize,
        seconds: f32,
    ) -> Result<Self, TextPaintError> {
        if !seconds.is_finite() || seconds < 0.0 {
            return Err(TextPaintError::InvalidPause { seconds });
        }
        self.push_pause_at(character_index, seconds);
        Ok(self)
    }

    /// Adds a placed pause that the caller has already checked.
    pub(super) fn push_pause_at(&mut self, character_index: usize, seconds: f32) {
        self.placed_pauses.push((character_index, seconds));
    }

    /// The speed in characters per second, without pauses.
    pub fn characters_per_second(&self) -> f32 {
        self.characters_per_second
    }

    /// How many characters of `text` show `seconds` after the start. Zero for a time that is
    /// negative, zero, or NaN, and never more than the number of characters in `text`. Pass the
    /// result as `visible_characters` to the painted writers.
    pub fn visible_characters_at(&self, text: &str, seconds: f32) -> usize {
        self.characters_shown_between(text, 0, usize::MAX, seconds)
    }

    /// Like [`visible_characters_at`](Self::visible_characters_at), but for the stretch of
    /// characters from index `first` up to (not including) index `end`, counted from the text
    /// start. The reveal starts at `first`: pauses placed before it are ignored. The result counts
    /// characters from `first`, so it never exceeds `end - first`.
    pub(super) fn characters_shown_between(
        &self,
        text: &str,
        first: usize,
        end: usize,
        seconds: f32,
    ) -> usize {
        if seconds.is_nan() || seconds <= 0.0 {
            return 0;
        }
        let seconds = f64::from(seconds);
        let speed = f64::from(self.characters_per_second);
        let mut pause_total = 0.0;
        let mut revealed = 0;
        let stretch = text
            .chars()
            .enumerate()
            .skip(first)
            .take(end.saturating_sub(first));
        for (index, character) in stretch {
            let position = index - first;
            pause_total += self.pause_placed_at(index);
            let appears_at = (position + 1) as f64 / speed + pause_total;
            if appears_at > seconds {
                break;
            }
            revealed = position + 1;
            pause_total += self.pause_after(character);
        }
        revealed
    }

    fn pause_placed_at(&self, character_index: usize) -> f64 {
        self.placed_pauses
            .iter()
            .filter(|(index, _)| *index == character_index)
            .map(|(_, seconds)| f64::from(*seconds))
            .sum()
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

    #[test]
    fn the_default_paint_sets_no_color_and_equals_a_default_cell_paint() {
        let paint = TextPaint::default();
        assert_eq!(paint, TextPaint::from(CellPaint::default()));
        assert!(paint.foreground().is_none());
        assert!(paint.background().is_none());
        assert!(!paint.is_inverted());
        assert!(TextPaint::default().inverted().is_inverted());
    }

    fn ramp() -> OklabGradient {
        OklabGradient::new([(0.0, Color::BLACK), (1.0, Color::WHITE)])
    }

    fn canvas() -> GridCanvas {
        GridCanvas::new(20, 6, Cell::new(' ', Color::WHITE, Color::BLACK))
    }

    fn line(width_cells: u32) -> TextLine {
        TextLine::new(IVec2::ZERO, width_cells)
    }

    fn cell(canvas: &GridCanvas, x: u32, y: u32) -> Cell {
        canvas
            .get(IVec2::new(x.cast_signed(), y.cast_signed()))
            .copied()
            .unwrap_or_default()
    }

    fn glyphs(canvas: &GridCanvas, y: u32, length: u32) -> String {
        (0..length).map(|x| cell(canvas, x, y).glyph()).collect()
    }

    /// A layout `width` cells wide. Drawing it at x 0 puts columns where they were laid out.
    fn wrapped(text: &str, width: u32, mode: BreakMode) -> WrapLayout {
        let mut layout = WrapLayout::default();
        layout.lay_out(text, &WrapRules::width(width).with_break_mode(mode));
        layout
    }

    #[test]
    fn whole_text_gradient_runs_from_first_to_last_character() {
        let mut target = canvas();
        let paint = TextPaint::gradient(ramp(), GradientSpan::WholeText);
        target.write_truncated_text(line(10), "abcde", &paint);
        assert_eq!(cell(&target, 0, 0).foreground(), ramp().sample(0.0));
        assert_eq!(cell(&target, 2, 0).foreground(), ramp().sample(0.5));
        assert_eq!(cell(&target, 4, 0).foreground(), ramp().sample(1.0));
    }

    #[test]
    fn one_character_uses_the_gradient_start() {
        let mut target = canvas();
        let paint = TextPaint::gradient(ramp(), GradientSpan::WholeText);
        target.write_truncated_text(line(10), "a", &paint);
        assert_eq!(cell(&target, 0, 0).foreground(), ramp().sample(0.0));
    }

    #[test]
    fn whole_text_spreads_over_lines_and_each_line_restarts() {
        let layout = wrapped("ab cd", 2, BreakMode::Word);
        let mut whole = canvas();
        let paint = TextPaint::gradient(ramp(), GradientSpan::WholeText);
        whole.write_wrapped_text(IVec2::ZERO, &layout, &paint);
        assert_eq!(glyphs(&whole, 1, 2), "cd");
        assert_eq!(cell(&whole, 0, 1).foreground(), ramp().sample(2.0 / 3.0));
        assert_eq!(cell(&whole, 1, 1).foreground(), ramp().sample(1.0));

        let mut each = canvas();
        let paint = TextPaint::gradient(ramp(), GradientSpan::EachLine);
        each.write_wrapped_text(IVec2::ZERO, &layout, &paint);
        assert_eq!(cell(&each, 0, 1).foreground(), ramp().sample(0.0));
        assert_eq!(cell(&each, 1, 1).foreground(), ramp().sample(1.0));
    }

    #[test]
    fn later_highlights_win_per_field() {
        let mut target = canvas();
        let paint = TextPaint::solid(Color::WHITE)
            .with_highlight(TextHighlight::new(0..3).with_foreground(RED))
            .with_highlight(TextHighlight::new(1..2).with_foreground(BLUE))
            .with_highlight(TextHighlight::new(2..4).with_background(GREEN));
        target.write_truncated_text(line(10), "abcd", &paint);
        let foregrounds: Vec<Color> = (0..4).map(|x| cell(&target, x, 0).foreground()).collect();
        assert_eq!(foregrounds, [RED, BLUE, RED, Color::WHITE]);
        assert_eq!(cell(&target, 1, 0).background(), Color::BLACK);
        assert_eq!(cell(&target, 2, 0).background(), GREEN);
        assert_eq!(cell(&target, 3, 0).background(), GREEN);
    }

    #[test]
    fn no_background_keeps_cells_and_a_background_overwrites() {
        let mut kept = GridCanvas::new(
            4,
            1,
            Cell::new(' ', Color::WHITE, RED).with_tint(GlyphTint::OwnColors),
        );
        kept.write_truncated_text(line(4), "ab", TextPaint::solid(GREEN));
        let kept_cell = cell(&kept, 0, 0);
        assert_eq!(kept_cell.background(), RED);
        assert_eq!(kept_cell.tint(), GlyphTint::Foreground);
        assert_eq!(kept_cell.foreground(), GREEN);
        assert_eq!(cell(&kept, 2, 0).glyph(), ' ');
        assert_eq!(cell(&kept, 2, 0).background(), RED);

        let mut overwritten = GridCanvas::new(
            4,
            1,
            Cell::new(' ', Color::WHITE, RED).with_tint(GlyphTint::OwnColors),
        );
        let paint = TextPaint::solid(GREEN).with_background(BLUE);
        overwritten.write_truncated_text(line(4), "ab", &paint);
        assert_eq!(cell(&overwritten, 0, 0).background(), BLUE);
        assert_eq!(cell(&overwritten, 0, 0).tint(), GlyphTint::Foreground);
        assert_eq!(cell(&overwritten, 3, 0).background(), BLUE);
    }

    #[test]
    fn a_highlight_background_also_resets_the_tint() {
        let owned = Cell::new(' ', Color::WHITE, RED).with_tint(GlyphTint::OwnColors);
        let mut target = GridCanvas::new(4, 1, owned);
        let paint =
            TextPaint::solid(GREEN).with_highlight(TextHighlight::new(0..1).with_background(BLUE));
        target.write_truncated_text(line(4), "ab", &paint);
        assert_eq!(cell(&target, 0, 0).background(), BLUE);
        for x in 0..4 {
            assert_eq!(
                cell(&target, x, 0).tint(),
                GlyphTint::Foreground,
                "column {x}"
            );
        }
    }

    #[test]
    fn a_cell_paint_converts_to_a_text_paint_with_the_same_colors() {
        let both: TextPaint = CellPaint::new(RED, BLUE).into();
        assert_eq!(both.foreground(), Some(&TextForeground::Solid(RED)));
        assert_eq!(both.background(), Some(BLUE));
        assert!(!both.is_inverted());
        let inverted: TextPaint = CellPaint::new(RED, BLUE).inverted().into();
        assert!(inverted.is_inverted());
        let reference = TextPaint::from(&both);
        assert_eq!(reference, both);
    }

    #[test]
    fn a_plain_color_converts_to_a_foreground_that_keeps_the_background() {
        let paint = TextPaint::from(RED);
        assert_eq!(paint, TextPaint::from(CellPaint::foreground(RED)));
        assert_eq!(paint.foreground(), Some(&TextForeground::Solid(RED)));
        assert_eq!(paint.background(), None);
        let mut target = canvas();
        target.write_text(IVec2::ZERO, "a", RED);
        assert_eq!(cell(&target, 0, 0).foreground(), RED);
        assert_eq!(cell(&target, 0, 0).background(), Color::BLACK);
    }

    #[test]
    fn a_reference_to_a_cell_paint_converts_like_the_paint() {
        let paint = CellPaint::new(RED, BLUE).inverted();
        assert_eq!(TextPaint::from(&paint), TextPaint::from(paint));
        let mut target = canvas();
        target.write_truncated_text(line(2), "a", paint);
        assert_eq!(cell(&target, 0, 0).foreground(), BLUE);
    }

    #[test]
    fn a_cell_paint_without_a_foreground_keeps_each_cell_foreground() {
        let paint: TextPaint = CellPaint::background(BLUE).into();
        assert_eq!(paint.foreground(), None);
        let mut target = GridCanvas::new(4, 1, Cell::new(' ', GREEN, RED));
        target.write_truncated_text(line(3), "ab", paint);
        for x in 0..3 {
            assert_eq!(cell(&target, x, 0).foreground(), GREEN, "column {x}");
            assert_eq!(cell(&target, x, 0).background(), BLUE, "column {x}");
        }
        assert_eq!(cell(&target, 3, 0).background(), RED);
    }

    #[test]
    fn a_styled_cell_paint_styles_every_written_cell() {
        let mut target = canvas();
        let paint = CellPaint::new(RED, BLUE).with_style(CellStyle::UNDERLINE);
        assert_eq!(target.write_text(IVec2::ZERO, "abc", paint), 3);
        for x in 0..3 {
            assert_eq!(
                cell(&target, x, 0).style(),
                CellStyle::UNDERLINE,
                "column {x}"
            );
        }
        assert_eq!(cell(&target, 3, 0).style(), CellStyle::NONE);
    }

    #[test]
    fn an_added_style_keeps_the_strikethrough_a_cell_has() {
        let struck =
            Cell::new(' ', Color::WHITE, Color::BLACK).with_style(CellStyle::STRIKETHROUGH);
        let mut target = GridCanvas::new(4, 1, struck);
        let paint = CellPaint::foreground(RED).with_style_added(CellStyle::UNDERLINE);
        target.write_text(IVec2::ZERO, "ab", paint);
        let both = CellStyle::UNDERLINE | CellStyle::STRIKETHROUGH;
        assert_eq!(cell(&target, 0, 0).style(), both);
        assert_eq!(cell(&target, 2, 0).style(), CellStyle::STRIKETHROUGH);
    }

    #[test]
    fn a_gradient_paint_carries_the_style() {
        let paint = TextPaint::gradient(ramp(), GradientSpan::WholeText)
            .with_style(CellStyle::STRIKETHROUGH)
            .with_highlight(TextHighlight::new(1..2).with_foreground(RED));
        let mut target = canvas();
        target.write_truncated_text(line(4), "abc", &paint);
        for x in 0..4 {
            assert_eq!(
                cell(&target, x, 0).style(),
                CellStyle::STRIKETHROUGH,
                "column {x}"
            );
        }
        let removed = paint.with_style_removed(CellStyle::STRIKETHROUGH);
        target.write_truncated_text(line(4), "abc", &removed);
        assert_eq!(cell(&target, 0, 0).style(), CellStyle::NONE);
    }

    #[test]
    fn a_highlight_effect_marks_only_its_cells_and_beats_the_paints_own_effect() {
        let own = CellEffectId::from_index(1).expect("index 1 fits");
        let highlighted = CellEffectId::from_index(2).expect("index 2 fits");
        let paint = TextPaint::from(CellPaint::new(RED, BLUE).with_effect(own))
            .with_highlight(TextHighlight::new(1..3).with_effect(highlighted));
        assert_eq!(
            paint.highlights().first().and_then(TextHighlight::effect),
            Some(highlighted)
        );
        let mut target = canvas();
        target.write_truncated_text(line(6), "abcd", &paint);
        let effects: Vec<Option<CellEffectId>> =
            (0..4).map(|x| cell(&target, x, 0).effect()).collect();
        assert_eq!(
            effects,
            [Some(own), Some(highlighted), Some(highlighted), Some(own)]
        );
        let plain = TextPaint::solid(RED).with_highlight(TextHighlight::new(1..2).with_effect(own));
        let mut fresh = canvas();
        fresh.write_truncated_text(line(6), "abcd", &plain);
        assert_eq!(cell(&fresh, 0, 0).effect(), None);
        assert_eq!(cell(&fresh, 1, 0).effect(), Some(own));
        assert_eq!(cell(&fresh, 2, 0).effect(), None);
    }

    #[test]
    fn a_paint_without_a_style_leaves_cell_styles_alone() {
        let underlined =
            Cell::new(' ', Color::WHITE, Color::BLACK).with_style(CellStyle::UNDERLINE);
        let mut target = GridCanvas::new(4, 1, underlined);
        target.write_text(IVec2::ZERO, "ab", CellPaint::new(RED, BLUE));
        target.write_truncated_text(line(4), "ab", TextPaint::solid(RED));
        for x in 0..4 {
            assert_eq!(
                cell(&target, x, 0).style(),
                CellStyle::UNDERLINE,
                "column {x}"
            );
        }
    }

    #[test]
    fn an_inverted_text_paint_swaps_the_written_colors_last() {
        let paint = TextPaint::solid(RED).with_background(BLUE).inverted();
        assert!(paint.is_inverted());
        let mut target = canvas();
        target.write_truncated_text(line(3), "ab", &paint);
        for x in 0..3 {
            let written = cell(&target, x, 0);
            assert_eq!((written.foreground(), written.background()), (BLUE, RED));
        }
        // Without a paint background the swap works on what the cell held.
        let mut kept = canvas();
        kept.write_text(IVec2::ZERO, "a", TextPaint::solid(RED).inverted());
        let swapped = cell(&kept, 0, 0);
        assert_eq!(
            (swapped.foreground(), swapped.background()),
            (Color::BLACK, RED)
        );
    }

    #[test]
    fn a_gradient_paint_fills_the_rest_of_the_width_with_its_start_color() {
        let mut target = canvas();
        let paint = TextPaint::gradient(ramp(), GradientSpan::WholeText);
        target.write_truncated_text(line(5), "ab", &paint);
        assert_eq!(glyphs(&target, 0, 6), "ab    ");
        assert_eq!(cell(&target, 4, 0).foreground(), ramp().sample(0.0));
    }

    #[test]
    fn highlights_follow_source_indices_through_a_hyphenated_wrap() {
        let text = "Hyphenation table associate project hyphenation";
        let layout = wrapped(text, 16, BreakMode::Hyphenate);
        let paint = TextPaint::solid(Color::WHITE)
            .with_highlight(TextHighlight::new(14..15).with_background(RED));
        let mut target = canvas();
        target.write_wrapped_text(IVec2::new(1, 0), &layout, &paint);
        assert_eq!(glyphs(&target, 0, 16), " Hyphenation ta-");
        assert_eq!(glyphs(&target, 1, 4), " ble");
        assert_eq!(cell(&target, 1, 1).background(), RED);
        assert_eq!(cell(&target, 2, 1).background(), Color::BLACK);
        assert_eq!(cell(&target, 15, 0).background(), Color::BLACK);
    }

    #[test]
    fn a_long_word_split_without_hyphens_keeps_its_indices() {
        let layout = wrapped("abcdefgh", 3, BreakMode::Character);
        let paint = TextPaint::solid(Color::WHITE)
            .with_highlight(TextHighlight::new(3..4).with_foreground(RED));
        let mut target = canvas();
        target.write_wrapped_text(IVec2::ZERO, &layout, &paint);
        assert_eq!(glyphs(&target, 1, 3), "def");
        assert_eq!(cell(&target, 0, 1).foreground(), RED);
        assert_eq!(cell(&target, 1, 1).foreground(), Color::WHITE);
    }

    #[test]
    fn unrevealed_characters_are_cleared_not_written() {
        let mut target = canvas();
        target.write_text(IVec2::ZERO, "wxyz", CellPaint::foreground(RED));
        target.write_revealed_text(line(10), "abcd", TextPaint::solid(RED), 2);
        assert_eq!(glyphs(&target, 0, 4), "ab  ");
        let mut none = canvas();
        none.write_revealed_text(line(10), "abcd", TextPaint::solid(RED), 0);
        assert_eq!(glyphs(&none, 0, 4), "    ");
    }

    #[test]
    fn a_wrap_hyphen_shows_with_the_character_before_it() {
        let text = "Hyphenation table associate project hyphenation";
        let layout = wrapped(text, 16, BreakMode::Hyphenate);
        let paint = TextPaint::solid(Color::WHITE);
        let at = IVec2::new(1, 0);
        let mut early = canvas();
        early.write_revealed_wrapped_text(at, &layout, &paint, 13);
        assert_eq!(cell(&early, 13, 0).glyph(), 't');
        assert_eq!(cell(&early, 14, 0).glyph(), ' ');
        assert_eq!(cell(&early, 15, 0).glyph(), ' ');
        let mut later = canvas();
        later.write_revealed_wrapped_text(at, &layout, &paint, 14);
        assert_eq!(cell(&later, 15, 0).glyph(), '-');
    }

    #[test]
    fn truncated_text_ends_with_the_ellipsis_and_clipping_does_not_panic() {
        let mut target = canvas();
        target.write_truncated_text(line(4), "abcdef", TextPaint::solid(RED));
        assert_eq!(glyphs(&target, 0, 5), format!("abc{DEFAULT_ELLIPSIS} "));
        let shifted = TextLine::new(IVec2::new(-2, 9), 4);
        target.write_truncated_text(shifted, "abcdef", TextPaint::solid(RED));
        let off_left = TextLine::new(IVec2::new(-2, 1), 8);
        target.write_truncated_text(off_left, "abcdef", TextPaint::solid(RED));
        assert_eq!(glyphs(&target, 1, 4), "cdef");
    }

    #[test]
    fn the_ellipsis_comes_from_the_line_not_the_paint() {
        let mut target = canvas();
        let tilde_line = line(4).with_ellipsis('~');
        target.write_truncated_text(tilde_line, "abcdef", TextPaint::solid(RED));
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
    fn a_pause_at_an_index_delays_the_character_with_that_index() -> Result<(), TextPaintError> {
        let reveal = TypewriterReveal::new(2.0)?.with_pause_at(2, 1.0)?;
        assert_eq!(reveal.visible_characters_at("abcd", 1.0), 2);
        assert_eq!(reveal.visible_characters_at("abcd", 1.5), 2);
        assert_eq!(reveal.visible_characters_at("abcd", 2.0), 2);
        assert_eq!(reveal.visible_characters_at("abcd", 2.5), 3);
        assert_eq!(reveal.visible_characters_at("abcd", 3.0), 4);
        let doubled = reveal.with_pause_at(2, 1.0)?;
        assert_eq!(doubled.visible_characters_at("abcd", 3.0), 2);
        assert_eq!(doubled.visible_characters_at("abcd", 3.5), 3);
        Ok(())
    }

    #[test]
    fn a_stretch_reveals_from_its_first_character_and_ignores_earlier_pauses()
    -> Result<(), TextPaintError> {
        let reveal = TypewriterReveal::new(2.0)?.with_pause_at(1, 5.0)?;
        // From index 2 the pause at index 1 no longer applies, and the stretch stops at index 4.
        assert_eq!(reveal.characters_shown_between("abcdef", 2, 4, 0.5), 1);
        assert_eq!(reveal.characters_shown_between("abcdef", 2, 4, 100.0), 2);
        assert_eq!(reveal.characters_shown_between("abcdef", 9, 12, 100.0), 0);
        Ok(())
    }

    #[test]
    fn a_pause_at_the_start_or_past_the_end_behaves() -> Result<(), TextPaintError> {
        let first = TypewriterReveal::new(2.0)?.with_pause_at(0, 1.0)?;
        assert_eq!(first.visible_characters_at("ab", 1.0), 0);
        assert_eq!(first.visible_characters_at("ab", 1.5), 1);
        let late = TypewriterReveal::new(2.0)?.with_pause_at(9, 5.0)?;
        assert_eq!(late.visible_characters_at("ab", 1.0), 2);
        assert!(matches!(
            TypewriterReveal::new(2.0)?.with_pause_at(1, f32::NAN),
            Err(TextPaintError::InvalidPause { .. })
        ));
        Ok(())
    }

    #[test]
    fn placed_and_character_pauses_add_up() -> Result<(), TextPaintError> {
        let reveal = reveal()?.with_pause_at(2, 1.0)?;
        // "a," shows at 0.5 and 1.0; the comma owes 1.0 and the placed pause 1.0 more.
        assert_eq!(reveal.visible_characters_at("a,bc", 2.5), 2);
        assert_eq!(reveal.visible_characters_at("a,bc", 3.5), 3);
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
        assert_eq!(paint.foreground(), Some(&TextForeground::Solid(RED)));
        assert_eq!(paint.background(), Some(BLUE));
        assert_eq!(paint.highlights(), &[highlight]);
        let reveal = TypewriterReveal::new(12.0)?;
        assert!((reveal.characters_per_second() - 12.0).abs() < f32::EPSILON);
        Ok(())
    }
}
