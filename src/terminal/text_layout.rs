//! Text layout for grids: wrapping text into lines of cells, and the types that describe one-line
//! text that is cut off or scrolls.
//!
//! [`WrapRules`] say how wide a block of text is (indents, line limit, break mode, ellipsis). A
//! reusable [`WrapLayout`] lays a text out under those rules and maps text positions to cells and
//! back, for example to place a caret. [`TextLine`] is the window of one-line text, and
//! [`TextScroll`] says how a line that is wider than its window moves over time. Drawing lives in
//! [`DrawTarget`](super::DrawTarget): `write_truncated_text`, `write_scrolling_text`,
//! `write_wrapped_text`, and the typewriter writers `write_revealed_text` and
//! `write_revealed_wrapped_text`.
//!
//! Columns in a laid-out [`WrapLayout`] count from the left edge of the text block (0 is the
//! block's first cell), never from the grid. The writer adds its position, so a layout draws
//! the same shape anywhere.
//!
//! Every character takes one cell, unless the rules say [`WideCharacters::TwoCells`]: then a
//! character that Unicode lists as two columns wide (for example 中) takes two cells, and every
//! column count in this module counts those two. Text positions are byte offsets into the `&str`
//! that was laid out, always on character boundaries; a mapping method returns `None` for an
//! offset that is out of range or inside a character.

use bevy::prelude::*;

use super::{
    cell_style::WideCharacters,
    draw::{CellRectangle, HasWideCharacters},
    hyphenation::{Hyphenator, Hyphenators},
};

/// Whether the warning about aligning fill rules was logged already: once per run is enough.
static WARNED_ABOUT_FILL_ALIGNMENT: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// The character drawn where text is cut off, unless the rules or the line name another one.
pub const DEFAULT_ELLIPSIS: char = '…';

/// The hyphen that hyphenation inserts, and the character that already counts as one in the text.
pub(super) const HYPHEN: char = '-';

/// Two letters and the hyphen: the narrowest line that can hold a hyphenated piece.
const MINIMUM_HYPHENATED_WIDTH: usize = 3;

/// A soft hyphen: invisible, and a place where a line may break with a hyphen.
const SOFT_HYPHEN: char = '\u{AD}';

/// A zero-width space: invisible, and a place where a line may break without a hyphen.
const ZERO_WIDTH_SPACE: char = '\u{200B}';

/// Whether `glyph` takes no cell in a text layout and draws nothing: a soft hyphen or a
/// zero-width space. Grid writes and [`WideCharacters::character_cells`] still count it as one
/// cell, so only the layout and the wrapped-text drawing treat it this way.
pub(super) const fn is_zero_cell_character(glyph: char) -> bool {
    matches!(glyph, SOFT_HYPHEN | ZERO_WIDTH_SPACE)
}

/// The cells `glyph` takes in a layout counting wide characters as `wide_characters`.
fn layout_cells(wide_characters: WideCharacters, glyph: char) -> usize {
    if is_zero_cell_character(glyph) {
        0
    } else {
        wide_characters.character_cells(glyph)
    }
}

/// The cells `text` takes in a layout counting wide characters as `wide_characters`.
fn layout_text_cells(wide_characters: WideCharacters, text: &str) -> usize {
    text.chars()
        .map(|glyph| layout_cells(wide_characters, glyph))
        .sum()
}

/// Where a wrapped line may break.
///
/// More modes may be added later, so match on it with a wildcard arm.
#[derive(Reflect, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum BreakMode {
    /// Take as many whole words as fit. A word longer than the line is split at a character.
    #[default]
    Word,
    /// Take as many characters as fit.
    Character,
    /// Wrap words as in [`Word`](Self::Word), but split a word that does not fit at the last
    /// hyphenation point where the piece and a hyphen fit. The rules are in [`WrapLayout`].
    Hyphenate,
}

/// Which line a text position belongs to when it lies at a soft wrap, where one line ends and the
/// next begins without a newline.
#[derive(Reflect, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WrapAffinity {
    /// The position is the start of the next line.
    #[default]
    NextLineStart,
    /// The position is the end of the earlier line.
    LineEnd,
}

/// Where each laid-out line sits between the left and right edge of its area.
///
/// The area of a line is the width of the block minus the line's indent (see
/// [`WrapRules::with_first_line_indent`]), so an indent always pushes the area right and the text
/// is aligned inside what is left. Widths count cells, and a wide character counts 2 on a
/// [`WideCharacters::TwoCells`] layout. Each line aligns on its own, so the last line of a
/// paragraph is centered too.
///
/// Centering rounds the spare cells down: a line that leaves 3 spare cells starts 1 cell from
/// the left edge. Rules without a width (see [`WrapRules::fill`]) have no right edge to align to
/// when laid out with [`WrapLayout::lay_out`]; a [`WrappedText`](super::WrappedText), or
/// [`WrapLayout::lay_out_for`] with a grid, gives them the container's width. `lay_out` logs one
/// warning per run of the program when it meets such rules with an alignment other than left.
///
/// The alignment is a setting of [`WrapRules`], so it applies to [`WrappedText`](super::WrappedText)
/// and to paged and typewriter text, which lay out with those rules. It does not apply to
/// [`TextLine`], whose one-line window has its own rules.
#[derive(Reflect, Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextAlignment {
    /// Lines start at the left edge of their area.
    #[default]
    Left,
    /// Lines are centered in their area.
    Center,
    /// Lines end at the right edge of their area.
    Right,
}

/// The settings that tell a [`WrapLayout`] how to wrap text.
///
/// The rules say how wide the text block is, not where it goes: the writer's position (see
/// [`write_wrapped_text`](super::DrawTarget::write_wrapped_text)) is the block's top-left cell, so
/// one laid-out layout draws the same shape at any position. Every line ends at the same right
/// edge, `width_cells - 1` cells right of the block's left edge. An indent moves the start of a line
/// right, so the line holds fewer cells. A line is always at least one cell wide: an indent that
/// reaches the right edge leaves the line its last cell.
///
/// Defaults: no indents, no line limit, the break mode is [`BreakMode::Word`], the ellipsis is
/// [`DEFAULT_ELLIPSIS`], [`BreakMode::Hyphenate`] uses [`Hyphenator::english_us`], every
/// character takes one cell ([`WideCharacters::OneCell`]), and lines are aligned
/// [`TextAlignment::Left`].
///
/// ```ignore
/// // A 30-cell block with a 2-cell hanging indent, at most 4 lines.
/// let rules = WrapRules::width(30).with_wrapped_line_indent(2).with_maximum_lines(4);
/// layout.lay_out(text, &rules);
/// grid.write_wrapped_text(IVec2::new(2, 5), &layout, CellPaint::new(WHITE, BLACK));
/// // Centered text that fills a panel, like a score label.
/// WrappedText::new("Score: 0").with_rules(WrapRules::fill().aligned(TextAlignment::Center))
/// ```
#[derive(Reflect, Clone, Debug, PartialEq, Eq)]
pub struct WrapRules {
    /// `None` for fill rules, whose width comes from the container.
    width_cells: Option<u32>,
    first_line_indent: u32,
    wrapped_line_indent: u32,
    maximum_lines: usize,
    break_mode: BreakMode,
    ellipsis: char,
    /// Not reflected: savestates keep `hyphenator_name`, and the registry gives the patterns back.
    #[reflect(ignore)]
    hyphenator: Option<Hyphenator>,
    /// The name of `hyphenator` for savestates. An empty name stands for a hyphenator that has
    /// no name, which a load cannot bring back.
    hyphenator_name: Option<String>,
    wide_characters: WideCharacters,
    /// Missing in savestates from before alignment existed, which load as left aligned.
    #[reflect(default)]
    alignment: TextAlignment,
}

/// What looking up the hyphenator of loaded rules found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum HyphenatorLookup {
    /// The rules need nothing: no hyphenator was saved, or it is already in place.
    NotNeeded,
    /// The saved name was found and its patterns are in place.
    Found,
    /// The saved name is in no registry; the rules now hyphenate nothing.
    Unknown(String),
    /// The saved rules had a hyphenator without a name; the rules now hyphenate nothing.
    Unnamed,
}

impl WrapRules {
    /// Rules for a block `width_cells` cells wide. A width of 0 counts as 1.
    pub const fn width(width_cells: u32) -> Self {
        Self::fill().with_resolved_width(width_cells)
    }

    /// Rules whose width comes from the container: a [`WrappedText`](super::WrappedText) wraps at
    /// the width of its layer, and follows the layer when it is resized.
    ///
    /// Plain [`WrapLayout::lay_out`] has no container, so with fill rules it applies no width
    /// limit: each paragraph (each run between newlines) stays on one line. Use
    /// [`width`](Self::width) for an exact width.
    pub const fn fill() -> Self {
        Self {
            width_cells: None,
            first_line_indent: 0,
            wrapped_line_indent: 0,
            maximum_lines: usize::MAX,
            break_mode: BreakMode::Word,
            ellipsis: DEFAULT_ELLIPSIS,
            hyphenator: None,
            hyphenator_name: None,
            wide_characters: WideCharacters::OneCell,
            alignment: TextAlignment::Left,
        }
    }

    /// A copy that aligns every line the way `alignment` says, inside the line's area (the block
    /// width minus the line's indent). The default is [`TextAlignment::Left`].
    ///
    /// ```ignore
    /// let rules = WrapRules::fill().aligned(TextAlignment::Center);
    /// ```
    #[must_use]
    pub fn aligned(self, alignment: TextAlignment) -> Self {
        Self { alignment, ..self }
    }

    /// Changes the alignment of these rules in place (see [`aligned`](Self::aligned)).
    pub fn set_alignment(&mut self, alignment: TextAlignment) {
        self.alignment = alignment;
    }

    /// How these rules align lines.
    #[must_use]
    pub const fn alignment(&self) -> TextAlignment {
        self.alignment
    }

    /// Fill rules that hyphenate: [`BreakMode::Hyphenate`] with the English (US) patterns of
    /// [`Hyphenator::english_us`]. Like [`fill`](Self::fill), the width comes from the container,
    /// so this is the one-call rule for a [`WrappedText`](super::WrappedText) of prose:
    ///
    /// ```ignore
    /// WrappedText::new(story).with_rules(WrapRules::hyphenated())
    /// ```
    ///
    /// Use [`with_hyphenator`](Self::with_hyphenator) after it for another language.
    #[must_use]
    pub fn hyphenated() -> Self {
        Self::fill()
            .with_break_mode(BreakMode::Hyphenate)
            .with_hyphenator(Hyphenator::english_us())
    }

    /// Whether these rules take their width from the container (see [`fill`](Self::fill)).
    #[must_use]
    pub const fn is_fill(&self) -> bool {
        self.width_cells.is_none()
    }

    /// A copy with the exact width `width_cells` (0 counts as 1), whatever the rules were.
    const fn with_resolved_width(mut self, width_cells: u32) -> Self {
        let width_cells = if width_cells == 0 { 1 } else { width_cells };
        // Assigning one field keeps this a const fn: a struct update would drop the hyphenator.
        self.width_cells = Some(width_cells);
        self
    }

    /// Fill rules become exact rules of `container_width` cells; exact rules stay as they are.
    pub(super) const fn resolved_in(self, container_width: u32) -> Self {
        if self.is_fill() {
            self.with_resolved_width(container_width)
        } else {
            self
        }
    }

    /// A copy that counts wide characters the way `wide_characters` says. With
    /// [`WideCharacters::TwoCells`], a character that Unicode lists as two columns wide (for
    /// example 中) takes two cells: a line holds fewer of them, a wide character that would
    /// straddle the right edge moves to the next line, and every column of the layout counts two
    /// cells for it. The default is [`WideCharacters::OneCell`].
    ///
    /// Drawing a layout or styled text on a grid (see
    /// [`write_wrapped_text`](super::DrawTarget::write_wrapped_text)) uses the grid's own setting
    /// instead of this one, so callers who only draw never need to set it. Set it when laying
    /// text out without a grid at hand, for example to find a caret column:
    ///
    /// ```ignore
    /// let rules = WrapRules::width(30).with_wide_characters(WideCharacters::TwoCells);
    /// ```
    ///
    /// A layout whose setting differs from the target grid's is laid out again when it is drawn,
    /// with the grid's setting. Caret or click math (`column_of_index`, `index_at`) must therefore
    /// use a [`WrapLayout`] built with the grid's own setting, or it will not match what is drawn.
    ///
    /// A character that is wider than the whole line still takes a line by itself, so a line
    /// never stays empty.
    #[must_use]
    pub fn with_wide_characters(self, wide_characters: WideCharacters) -> Self {
        Self {
            wide_characters,
            ..self
        }
    }

    /// How these rules count wide characters.
    #[must_use]
    pub fn wide_characters(&self) -> WideCharacters {
        self.wide_characters
    }

    /// A copy that starts the very first line `cells` cells right of the block's left edge, for a
    /// paragraph indent.
    #[must_use]
    pub fn with_first_line_indent(self, cells: u32) -> Self {
        Self {
            first_line_indent: cells,
            ..self
        }
    }

    /// A copy that starts every line except the very first `cells` cells right of the block's
    /// left edge. This includes lines that start after a newline, so it makes a hanging indent.
    #[must_use]
    pub fn with_wrapped_line_indent(self, cells: u32) -> Self {
        Self {
            wrapped_line_indent: cells,
            ..self
        }
    }

    /// A copy that limits the number of lines. When more text remains, the last line ends with the
    /// ellipsis. A limit of 0 counts as 1.
    #[must_use]
    pub fn with_maximum_lines(self, maximum_lines: usize) -> Self {
        Self {
            maximum_lines: maximum_lines.max(1),
            ..self
        }
    }

    /// A copy that breaks lines in the given mode.
    #[must_use]
    pub fn with_break_mode(self, break_mode: BreakMode) -> Self {
        Self { break_mode, ..self }
    }

    /// A copy that draws `ellipsis` where the line limit cuts text off. It takes one cell.
    #[must_use]
    pub fn with_ellipsis(self, ellipsis: char) -> Self {
        Self { ellipsis, ..self }
    }

    /// A copy that finds hyphenation points with `hyphenator` in [`BreakMode::Hyphenate`], instead
    /// of [`Hyphenator::english_us`]. Other break modes ignore it. A hyphenator is cheap to clone,
    /// so one loaded set of patterns can serve many rules.
    ///
    /// Savestates keep only the hyphenator's [name](Hyphenator::name), so pass the value that
    /// [`Hyphenators::add`](super::Hyphenators::add) returns: a hyphenator you did not add has no
    /// name and cannot be brought back.
    #[must_use]
    pub fn with_hyphenator(self, hyphenator: Hyphenator) -> Self {
        Self {
            hyphenator_name: Some(hyphenator.name().unwrap_or_default().to_owned()),
            hyphenator: Some(hyphenator),
            ..self
        }
    }

    /// The hyphenator these rules use, or `None` for the built-in English default when none was
    /// given. [`Hyphenator::name`] tells whether it survives a savestate: only a named one does.
    #[must_use]
    pub const fn hyphenator(&self) -> Option<&Hyphenator> {
        self.hyphenator.as_ref()
    }

    /// Puts back the hyphenator of rules that were loaded from a savestate, which keeps only its
    /// name. Rules that were built in code are left alone.
    pub(super) fn restore_hyphenator(&mut self, registry: &Hyphenators) -> HyphenatorLookup {
        if self.hyphenator.is_some() {
            return HyphenatorLookup::NotNeeded;
        }
        let Some(name) = self.hyphenator_name.as_deref() else {
            return HyphenatorLookup::NotNeeded;
        };
        if name.is_empty() {
            // The empty name stays, so a save made after this load still says "no name".
            self.hyphenator = Some(Hyphenator::empty());
            return HyphenatorLookup::Unnamed;
        }
        if let Some(found) = registry.get(name) {
            self.hyphenator = Some(found);
            return HyphenatorLookup::Found;
        }
        let missing = name.to_owned();
        // An empty hyphenator keeps the layout from falling back to English patterns.
        self.hyphenator = Some(Hyphenator::empty());
        HyphenatorLookup::Unknown(missing)
    }

    pub(super) fn ellipsis(&self) -> char {
        self.ellipsis
    }

    /// The first and last column of a line, counted from the block's left edge, last one included.
    fn line_columns(&self, is_first_line: bool) -> (i32, i32) {
        let indent = if is_first_line {
            self.first_line_indent
        } else {
            self.wrapped_line_indent
        };
        let start_column = i32::try_from(indent).unwrap_or(i32::MAX);
        let last_column = self.width_cells.map_or(i32::MAX, |width_cells| {
            i32::try_from(width_cells - 1).unwrap_or(i32::MAX)
        });
        (start_column, last_column.max(start_column))
    }
}

/// How many cells the columns `start_column` to `end_column` (both included) span, at least 1.
fn column_width(start_column: i32, end_column: i32) -> usize {
    let width = i64::from(end_column) - i64::from(start_column) + 1;
    usize::try_from(width.max(1)).unwrap_or(usize::MAX)
}

fn is_word_boundary(glyph: char) -> bool {
    glyph == ' ' || glyph == '\n' || glyph == ZERO_WIDTH_SPACE
}

/// Whether the line content from `line_start` to `break_index`, plus `hyphen_cells`, fits `width`.
fn fits(line_start: usize, break_index: usize, hyphen_cells: usize, width: usize) -> bool {
    break_index > line_start && break_index - line_start + hyphen_cells <= width
}

/// `start_column` plus `cells`, held at the largest column.
fn column_after(start_column: i32, cells: usize) -> i32 {
    let cells = i64::try_from(cells).unwrap_or(i64::MAX);
    let column = i64::from(start_column).saturating_add(cells);
    i32::try_from(column).unwrap_or(i32::MAX)
}

/// The part of a word without an existing hyphen, with its hyphenation points.
#[derive(Debug)]
struct RunBreaks {
    start: usize,
    end: usize,
    points: Vec<usize>,
    splits_hyphenated_word: bool,
}

impl RunBreaks {
    /// The last hyphenation point where the piece and a hyphen fit the line.
    fn last_fitting_point(&self, line_start: usize, width: usize) -> Option<usize> {
        let candidates = self
            .points
            .partition_point(|&point| point < line_start + width);
        self.points
            .get(..candidates)?
            .last()
            .copied()
            .filter(|&point| fits(line_start, point, 1, width))
    }
}

/// The bounds of one word and the break candidates of its runs, in character indices. Kept while
/// the lines of a word are laid out, so a very long word is scanned once.
#[derive(Debug)]
struct WordBreaks {
    start: usize,
    end: usize,
    runs: Vec<RunBreaks>,
}

impl WordBreaks {
    fn contains(&self, index: usize) -> bool {
        (self.start..self.end).contains(&index)
    }

    /// The last break in the word where the piece and a hyphen fit the line, as chosen run by run:
    /// a later run's fitting point wins, and so does a fitting existing hyphen.
    fn best_break(&self, line_start: usize, width: usize) -> Option<usize> {
        let limit = line_start + width;
        // Runs that end before the line starts or start after its room cannot hold a fit.
        let first = self.runs.partition_point(|run| run.end < line_start);
        let mut best = None;
        for run in self
            .runs
            .iter()
            .skip(first)
            .take_while(|run| run.start < limit)
        {
            best = run.last_fitting_point(line_start, width).or(best);
            if run.splits_hyphenated_word && fits(line_start, run.end + 1, 0, width) {
                best = Some(run.end + 1);
            }
        }
        best
    }
}

/// One laid-out line: where its content lies in the text and which columns it may use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct WrappedLine {
    /// Byte offset of the first character of the content.
    pub start: usize,
    /// Byte offset after the last character of the content. Dropped spaces and the newline are
    /// not part of the content.
    pub end: usize,
    /// Column of the line's first content cell, counted from the left edge of the text block (0 is
    /// the block's first cell, not the grid's). It is the start of the line's area (after the
    /// indent) for [`TextAlignment::Left`], and further right when the rules center or right
    /// align the line.
    pub start_column: i32,
    /// Last column of the line's area, included, counted from the left edge of the text block.
    /// Alignment does not move it.
    pub end_column: i32,
    /// Whether the line ends in a hyphen that hyphenation inserted. Drawing puts the hyphen in
    /// the cell right after the content, which always lies inside the line's columns. A split
    /// right after a hyphen that is already in the text adds none, and a truncated last line is
    /// never hyphenated, because its ellipsis takes that cell.
    pub hyphenated: bool,
}

/// The result of wrapping one text into lines, kept between calls so that laying out again
/// reuses its memory. Create one, call [`lay_out`](Self::lay_out) when the text or the rules
/// change, and draw it with [`write_wrapped_text`](super::DrawTarget::write_wrapped_text).
///
/// Wrapping rules:
/// - Only the very first line of the whole text uses the first-line indent of the rules. Every
///   other line, including a line that starts after a newline, uses the wrapped-line indent.
///   All columns count from the left edge of the text block, so the layout does not depend on
///   where it is drawn.
/// - `'\n'` ends a line and is not drawn; `"\r\n"` counts as one newline. Spaces after a newline
///   are kept, so paragraph indents survive. Consecutive newlines give empty lines. A newline at
///   the very end adds no extra line. Empty text gives no lines.
/// - A soft hyphen (`U+00AD`) and a zero-width space (`U+200B`) take no cell and draw nothing.
///   Both are places where a line may break in [`BreakMode::Word`] and [`BreakMode::Hyphenate`],
///   and a break there wins over an earlier space. A break at a soft hyphen needs a free cell for
///   the hyphen and makes the line [`hyphenated`](WrappedLine::hyphenated); a break at a
///   zero-width space adds no hyphen. A soft hyphen that is not used as a break draws nothing.
///   Only this layout and the wrapped-text drawing treat them so: grid writes still put one cell.
///   The index mapping skips them, so a column maps to the next drawn character.
/// - Only the space `' '` breaks a word. Every other character is a glyph and takes one cell, or
///   two cells for a wide character when the rules say [`WideCharacters::TwoCells`]. A wide
///   character that does not fit the room left on a line starts the next line; if that leaves a
///   word break behind it, the line breaks there as usual. In hyphenation mode a word that mixes
///   wide characters in is split only where the piece fits by cell count, else it wraps as in
///   word mode.
/// - In [`BreakMode::Word`] a line takes as many whole words as fit, and a word longer than the
///   line is split at a character. In [`BreakMode::Character`] a line takes as many characters as
///   fit. In both modes the spaces at a wrap are dropped: the trailing spaces of the wrapped line
///   and the leading spaces of the next line.
/// - In [`BreakMode::Hyphenate`] words wrap as in word mode, but a word that does not fit the
///   room left is split at the last hyphenation point where the piece plus a hyphen fits, and
///   the line is [`hyphenated`](WrappedLine::hyphenated). A word needs at least 2 letters before
///   and 3 after a point. A split right after a `'-'` already in the text adds no hyphen, and only
///   when letters alone lie on both sides of it: never between two hyphens or inside a number
///   range such as `1999-2000`.
///   Punctuation at the ends of a word stays with it, and a word with any other non-letter
///   inside its letters is never split. If no point fits, or the line is narrower than 3
///   cells, the word is handled as in word mode.
/// - If text remains after the last allowed line, ignoring spaces and newlines, the layout is
///   truncated: the last line is shortened to at most its width minus one cell, its trailing
///   spaces are trimmed, and drawing puts the ellipsis in the cell after the content. On a line
///   of width 1 only the ellipsis shows. On a hyphenated last line the ellipsis takes the
///   hyphen's cell.
///
/// Before the first `lay_out` there are no lines and every mapping method returns `None`.
///
/// Index mapping: positions are byte offsets from 0 to the text length, included, on character
/// boundaries. Empty text has no lines, yet after `lay_out` it has a virtual line 0 that
/// [`line_of_index`](Self::line_of_index), [`column_of_index`](Self::column_of_index), and
/// [`index_at`](Self::index_at) accept. `index_at(line_of_index(i), column_of_index(i))` gives
/// back `i` only for a position that has a cell; one at a wrap, in dropped spaces, or past the
/// content gives the nearest cell's position.
#[derive(Clone, Debug, Default)]
pub struct WrapLayout {
    lines: Vec<WrappedLine>,
    text: String,
    rules: Option<WrapRules>,
    truncated: bool,
    // The characters of `text` with their byte offsets, so lines are found by character index.
    glyphs: Vec<(usize, char)>,
    // Cells taken by all characters before each character index, one entry more than `glyphs`.
    // Only filled for `WideCharacters::TwoCells`; empty means every character takes one cell.
    cells_before: Vec<usize>,
}

impl WrapLayout {
    /// Recomputes the lines of `text` under `rules`, replacing any earlier result. The layout
    /// keeps its own copy of `text` for the mapping methods, and reuses its memory. Call it only
    /// when the text or the rules change. With [`WrapRules::fill`] rules there is no container
    /// width, so no width limit applies and each paragraph stays on one line.
    pub fn lay_out(&mut self, text: &str, rules: &WrapRules) {
        self.text.clear();
        self.text.push_str(text);
        self.rules = Some(rules.clone());
        self.lines.clear();
        self.truncated = false;
        self.glyphs.clear();
        self.glyphs.extend(text.char_indices());
        self.cells_before.clear();
        let has_zero_cell_character = self
            .glyphs
            .iter()
            .any(|&(_, glyph)| is_zero_cell_character(glyph));
        if rules.wide_characters == WideCharacters::TwoCells || has_zero_cell_character {
            let mut total = 0;
            self.cells_before.push(total);
            for &(_, glyph) in &self.glyphs {
                total += layout_cells(rules.wide_characters, glyph);
                self.cells_before.push(total);
            }
        }
        let mut position = 0;
        let mut word_cache = None;
        while position < self.glyphs.len() {
            if self.lines.len() >= rules.maximum_lines {
                self.truncate_when_text_remains(position);
                break;
            }
            position = self.lay_out_line(rules, position, &mut word_cache);
        }
        self.align_lines(rules);
    }

    /// Moves each line's start column right by the alignment. It runs after truncation, so a
    /// cut-off last line is aligned with its ellipsis. A line of rules without a width has no
    /// right edge and stays where it is.
    fn align_lines(&mut self, rules: &WrapRules) {
        if rules.alignment == TextAlignment::Left {
            return;
        }
        if rules.is_fill() {
            if !WARNED_ABOUT_FILL_ALIGNMENT.swap(true, std::sync::atomic::Ordering::Relaxed) {
                warn!(
                    "a WrapLayout was laid out with fill rules that ask for {:?} alignment, but \
                     fill rules have no width to align in, so the lines stay left. Use \
                     WrapLayout::lay_out_for with a grid, or WrapRules::width",
                    rules.alignment
                );
            }
            return;
        }
        let last_line = self.lines.len().saturating_sub(1);
        for (number, line) in self.lines.iter_mut().enumerate() {
            if line.end_column == i32::MAX {
                continue;
            }
            let content = self.text.get(line.start..line.end).unwrap_or_default();
            let mut cells = layout_text_cells(rules.wide_characters, content);
            // The ellipsis or the hyphen takes the cell right after the content.
            if line.hyphenated || (self.truncated && number == last_line) {
                cells += 1;
            }
            let spare = column_width(line.start_column, line.end_column).saturating_sub(cells);
            let shift = match rules.alignment {
                TextAlignment::Left => 0,
                TextAlignment::Center => spare / 2,
                TextAlignment::Right => spare,
            };
            line.start_column = column_after(line.start_column, shift);
        }
    }

    /// Like [`lay_out`](Self::lay_out), but counts wide characters the way `source` does: the
    /// rules' own wide-character setting is replaced by the grid's. `source` is a
    /// [`TerminalGrid`](super::TerminalGrid), a [`GridCanvas`](super::GridCanvas), or the item of a
    /// writer query, anything that is a [`HasWideCharacters`]. Build every layout that code maps
    /// carets or clicks with (`column_of_index`, `index_at`) this way, so the mapping matches what
    /// is drawn on that grid. You do not need to import the trait.
    ///
    /// With [`WrapRules::fill`] rules the text wraps at the width of `source`; a source without a
    /// width gives no limit, like [`lay_out`](Self::lay_out). Exact rules keep their own width.
    ///
    /// ```ignore
    /// layout.lay_out_for(&grid, text, &WrapRules::width(30));
    /// let column = layout.column_of_index(caret, WrapAffinity::default());
    /// ```
    pub fn lay_out_for(&mut self, source: &impl HasWideCharacters, text: &str, rules: &WrapRules) {
        let rules = match source.fill_width() {
            Some(width) => rules.clone().resolved_in(width),
            None => rules.clone(),
        };
        self.lay_out(text, &rules.with_wide_characters(source.wide_characters()));
    }

    /// How this layout counts wide characters, from the rules of the last `lay_out`. A layout
    /// that was never laid out reports [`WideCharacters::OneCell`].
    pub fn wide_characters(&self) -> WideCharacters {
        self.rules
            .as_ref()
            .map_or(WideCharacters::OneCell, |rules| rules.wide_characters)
    }

    /// The number of laid-out lines: 0 before the first `lay_out` and for empty text.
    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    /// A laid-out line: its content's byte range and its column range, or `None` for a line that
    /// does not exist.
    pub fn line(&self, line: usize) -> Option<WrappedLine> {
        self.lines.get(line).copied()
    }

    /// All laid-out lines in order, for code that needs each line's byte range, such as a drop
    /// cap or the start of every page. Empty before the first `lay_out` and for empty text.
    pub fn lines(&self) -> impl ExactSizeIterator<Item = WrappedLine> + '_ {
        self.lines.iter().copied()
    }

    /// Whether the line limit cut off text. If so, the last line ends with the ellipsis.
    pub fn is_truncated(&self) -> bool {
        self.truncated
    }

    /// The line a text position is on. Use it to place a caret or a selection end. Callers who do
    /// not care about soft wraps pass [`WrapAffinity::default`].
    ///
    /// - A position inside a line, or at its end, is on that line.
    /// - A position at a soft wrap (the end of a wrapped line, or inside the spaces dropped there)
    ///   is on the next line with [`WrapAffinity::NextLineStart`] and on the earlier line with
    ///   [`WrapAffinity::LineEnd`]. The position that is also the first character of the next
    ///   line follows the same rule.
    /// - At a hard newline the position stays on its line, whatever the affinity. The position
    ///   after the newline is the start of the next line.
    /// - Positions past the content of the last line (a trailing newline, trailing dropped
    ///   spaces, or text cut by truncation) are on the last line.
    /// - Empty text has no lines, but position 0 is reported as line 0.
    ///
    /// Returns `None` before the first `lay_out`, and for an offset past the text or inside a
    /// character.
    pub fn line_of_index(&self, index: usize, affinity: WrapAffinity) -> Option<usize> {
        self.rules.as_ref()?;
        self.text
            .is_char_boundary(index)
            .then(|| self.line_for(index, affinity))
    }

    /// The column, counted from the left edge of the text block, of the cell where a caret at a
    /// text position is drawn: the start column of its line (see
    /// [`line_of_index`](Self::line_of_index)) plus the number of characters between the line
    /// start and the position (a wide character on a [`WideCharacters::TwoCells`] layout counts
    /// two). Add the writer's x position to get the grid column. A position at
    /// or past the end of a line's content gets the column right after the content, which is one
    /// past the line's end column for a full line. Empty text gives the first-line indent of the
    /// rules. Callers who do not care about soft wraps pass [`WrapAffinity::default`].
    ///
    /// Returns `None` in the cases where `line_of_index` is `None`.
    pub fn column_of_index(&self, index: usize, affinity: WrapAffinity) -> Option<i32> {
        let rules = self.rules.as_ref()?;
        if !self.text.is_char_boundary(index) {
            return None;
        }
        if self.lines.is_empty() {
            return Some(rules.line_columns(true).0);
        }
        let line = self.lines.get(self.line_for(index, affinity))?;
        let clamped = index.clamp(line.start, line.end);
        let cells = layout_text_cells(rules.wide_characters, self.text.get(line.start..clamped)?);
        Some(column_after(line.start_column, cells))
    }

    /// The column of a text position, as [`column_of_index`](Self::column_of_index) gives it, and
    /// how many cells the character at that position takes: 2 for a wide character on a
    /// [`WideCharacters::TwoCells`] layout, otherwise 1. A position at or past the end of its
    /// line's content (the end of the text, or a newline) has no character, so it takes 1 cell,
    /// where a caret sits on a blank. It takes the same affinity as `column_of_index`, because the
    /// two must find the same line.
    ///
    /// ```ignore
    /// // Draw a caret over the character at `caret`, whatever its width.
    /// let (column, cells) = layout.cells_of_index(caret, WrapAffinity::default())?;
    /// let caret_window = TextLine::new(IVec2::new(origin.x + column, origin.y), cells);
    /// ```
    ///
    /// Returns `None` in the cases where `column_of_index` is `None`.
    pub fn cells_of_index(&self, index: usize, affinity: WrapAffinity) -> Option<(i32, u32)> {
        let column = self.column_of_index(index, affinity)?;
        let wide_characters = self.wide_characters();
        let character = self
            .lines
            .get(self.line_for(index, affinity))
            .filter(|line| index < line.end)
            .and_then(|_| self.text.get(index..))
            .and_then(|rest| rest.chars().next());
        let cells = match character {
            Some(glyph) if wide_characters.character_cells(glyph) == 2 => 2,
            _ => 1,
        };
        Some((column, cells))
    }

    /// The text position at a line and column, counted from the left edge of the text block (the
    /// grid column minus the writer's x position): the byte offset of the character drawn at that
    /// column, held to the line's content. A column left of the line's start column gives the
    /// line's start, and a column at or past the end of the content gives the line's end. On a
    /// [`WideCharacters::TwoCells`] layout, either column of a wide character gives that
    /// character's position.
    ///
    /// Returns `None` before the first `lay_out` and for a line that does not exist. For empty
    /// text after `lay_out`, line 0 is accepted and gives 0.
    pub fn index_at(&self, line: usize, column: i32) -> Option<usize> {
        let rules = self.rules.as_ref()?;
        if self.lines.is_empty() && line == 0 {
            return Some(0);
        }
        let line = self.lines.get(line)?;
        let cells_to_skip = i64::from(column) - i64::from(line.start_column);
        let skip = usize::try_from(cells_to_skip).unwrap_or(0);
        let content = self.text.get(line.start..line.end)?;
        let mut covered = 0usize;
        for (offset, glyph) in content.char_indices() {
            // A zero-cell character adds nothing, so a column maps to the next drawn character.
            covered = covered.saturating_add(layout_cells(rules.wide_characters, glyph));
            // A column on the second cell of a wide character maps to that character.
            if skip < covered {
                return Some(line.start + offset);
            }
        }
        Some(line.end)
    }

    /// The index, counted in characters of the text, of the first character of `line`'s content.
    /// The content's characters are consecutive in the text, so the character at column offset
    /// `k` of the line is at this index plus `k`.
    pub(super) fn first_character_of_line(&self, line: usize) -> Option<usize> {
        let start = self.lines.get(line)?.start;
        Some(
            match self.glyphs.binary_search_by_key(&start, |&(byte, _)| byte) {
                Ok(index) | Err(index) => index,
            },
        )
    }

    /// The text given to the last `lay_out`.
    pub(super) fn text(&self) -> &str {
        &self.text
    }

    pub(super) fn rules(&self) -> Option<&WrapRules> {
        self.rules.as_ref()
    }

    /// Picks the line of a valid position.
    fn line_for(&self, index: usize, affinity: WrapAffinity) -> usize {
        if self.lines.is_empty() {
            return 0;
        }
        let line = self
            .lines
            .partition_point(|laid_out| laid_out.start <= index)
            .saturating_sub(1);
        let prefer_earlier = affinity == WrapAffinity::LineEnd;
        let line_start = self.lines.get(line).map_or(0, |laid_out| laid_out.start);
        let line_end = self.lines.get(line).map_or(0, |laid_out| laid_out.end);
        if prefer_earlier && line > 0 && index == line_start && !self.is_hard_break_after(line - 1)
        {
            return line - 1;
        }
        let has_next = line + 1 < self.lines.len();
        if index >= line_end && has_next && !prefer_earlier && !self.is_hard_break_after(line) {
            return line + 1;
        }
        line
    }

    /// Whether a newline lies between the content of `line` and the next line.
    fn is_hard_break_after(&self, line: usize) -> bool {
        let (Some(current), Some(next)) = (self.lines.get(line), self.lines.get(line + 1)) else {
            return false;
        };
        self.text
            .get(current.end..next.start)
            .is_some_and(|between| between.contains('\n'))
    }

    /// Appends the line that starts at character `start` and returns the character where the next
    /// line starts.
    fn lay_out_line(
        &mut self,
        rules: &WrapRules,
        start: usize,
        word_cache: &mut Option<WordBreaks>,
    ) -> usize {
        let (start_column, end_column) = rules.line_columns(self.lines.is_empty());
        let width = column_width(start_column, end_column);
        let mut cells = 0;
        let mut last_space_break = None;
        // The latest soft hyphen or zero-width space where a break fits: the index after it, and
        // whether the line then ends in a hyphen.
        let mut last_marked_break: Option<(usize, bool)> = None;
        let mut seen_glyph = false;
        let mut index = start;
        while let Some(&(_, glyph)) = self.glyphs.get(index) {
            let newline_length = self.newline_length_at(index);
            if newline_length > 0 {
                self.append_line(start, index, start_column, end_column);
                return index + newline_length;
            }
            let glyph_cells = self.cells_at(index);
            // An empty line takes any character, so a wide one on a 1-cell line cannot loop.
            if cells > 0 && cells + glyph_cells > width {
                if rules.break_mode != BreakMode::Character
                    && self.glyph_at(index) != ' '
                    && let Some((marked_break, adds_hyphen)) = last_marked_break
                    && last_space_break.is_none_or(|space| marked_break > space)
                {
                    self.push_line(start, marked_break, start_column, end_column, adds_hyphen);
                    return if adds_hyphen {
                        marked_break
                    } else {
                        self.skip_dropped_spaces(marked_break)
                    };
                }
                if let Some(hyphen_break) =
                    self.find_hyphen_break(rules, start, index, width, word_cache)
                {
                    let adds_hyphen = self.glyph_at(hyphen_break - 1) != HYPHEN;
                    self.push_line(start, hyphen_break, start_column, end_column, adds_hyphen);
                    return hyphen_break;
                }
                let break_index =
                    self.choose_break_index(rules.break_mode, index, last_space_break);
                let line_end = self.trim_trailing_spaces(start, break_index);
                self.append_line(start, line_end, start_column, end_column);
                return self.skip_dropped_spaces(break_index);
            }
            if glyph != ' ' {
                seen_glyph = true;
            } else if seen_glyph && self.glyph_at(index - 1) != ' ' {
                last_space_break = Some(index);
            }
            // A break needs some content before it, and a soft hyphen also room for its hyphen.
            if cells > 0 {
                match glyph {
                    ZERO_WIDTH_SPACE => last_marked_break = Some((index + 1, false)),
                    SOFT_HYPHEN if cells < width => last_marked_break = Some((index + 1, true)),
                    _ => {}
                }
            }
            index += 1;
            cells += glyph_cells;
        }
        self.append_line(start, self.glyphs.len(), start_column, end_column);
        self.glyphs.len()
    }

    /// Picks the character where an overflowing line ends.
    fn choose_break_index(
        &self,
        mode: BreakMode,
        overflow_index: usize,
        last_space_break: Option<usize>,
    ) -> usize {
        match mode {
            BreakMode::Word | BreakMode::Hyphenate if self.glyph_at(overflow_index) != ' ' => {
                last_space_break.unwrap_or(overflow_index)
            }
            BreakMode::Word | BreakMode::Hyphenate | BreakMode::Character => overflow_index,
        }
    }

    /// Picks the character where the overflowing word is split, or `None` when the mode does not
    /// hyphenate or no hyphenation point fits the line.
    fn find_hyphen_break(
        &self,
        rules: &WrapRules,
        line_start: usize,
        overflow_index: usize,
        width: usize,
        word_cache: &mut Option<WordBreaks>,
    ) -> Option<usize> {
        if rules.break_mode != BreakMode::Hyphenate
            || width < MINIMUM_HYPHENATED_WIDTH
            || self.glyph_at(overflow_index) == ' '
        {
            return None;
        }
        let hyphenator = match &rules.hyphenator {
            Some(own) => own,
            None => Hyphenator::shared_english_us(),
        };
        let word = if word_cache
            .as_ref()
            .is_some_and(|cached| cached.contains(overflow_index))
        {
            word_cache.as_ref()
        } else {
            Some(&*word_cache.insert(self.word_breaks(hyphenator, overflow_index)))
        }?;
        let break_index = word.best_break(line_start, width)?;
        if self.cells_before.is_empty() {
            return Some(break_index);
        }
        // The break was chosen by character count; wide characters may need more cells.
        let hyphen_cells = usize::from(self.glyph_at(break_index - 1) != HYPHEN);
        (self.cells_between(line_start, break_index) + hyphen_cells <= width).then_some(break_index)
    }

    /// The cells taken by the characters from index `from` up to, not including, `to`.
    fn cells_between(&self, from: usize, to: usize) -> usize {
        match (self.cells_before.get(from), self.cells_before.get(to)) {
            (Some(before), Some(after)) => after - before,
            _ => to.saturating_sub(from),
        }
    }

    /// The cells the character at `index` takes.
    fn cells_at(&self, index: usize) -> usize {
        self.cells_between(index, index + 1)
    }

    /// Finds the bounds and the hyphenation points of the word that holds `overflow_index`, once,
    /// so every line of a long word can reuse them.
    fn word_breaks(&self, hyphenator: &Hyphenator, overflow_index: usize) -> WordBreaks {
        let start = self.word_start(overflow_index);
        let end = self.word_end(overflow_index);
        let mut runs = Vec::new();
        let mut run_start = start;
        while run_start < end {
            let run_end = self.run_end(run_start, end);
            runs.push(RunBreaks {
                start: run_start,
                end: run_end,
                points: self.hyphenation_points(hyphenator, run_start, run_end),
                splits_hyphenated_word: self.splits_hyphenated_word(run_start, run_end, end),
            });
            run_start = run_end + 1;
        }
        WordBreaks { start, end, runs }
    }

    /// Whether the existing hyphen at `hyphen_index` may end a line: letters only on both sides,
    /// so never between two hyphens and never inside a number range.
    fn splits_hyphenated_word(
        &self,
        run_start: usize,
        hyphen_index: usize,
        word_end: usize,
    ) -> bool {
        let next_start = hyphen_index + 1;
        if hyphen_index >= word_end || next_start >= word_end {
            return false;
        }
        let next_end = self.run_end(next_start, word_end);
        let all_letters = |start: usize, end: usize| {
            start < end && (start..end).all(|index| self.is_letter_at(index))
        };
        all_letters(run_start, hyphen_index) && all_letters(next_start, next_end)
    }

    /// The first character of the word that holds `index`, ignoring where the line starts.
    fn word_start(&self, index: usize) -> usize {
        let mut word_start = index;
        while word_start > 0 && !is_word_boundary(self.glyph_at(word_start - 1)) {
            word_start -= 1;
        }
        word_start
    }

    /// The character after the word that holds `index`.
    fn word_end(&self, index: usize) -> usize {
        let mut word_end = index;
        while word_end < self.glyphs.len()
            && !is_word_boundary(self.glyph_at(word_end))
            && self.newline_length_at(word_end) == 0
        {
            word_end += 1;
        }
        word_end
    }

    /// The end of the part of a word that has no existing hyphen.
    fn run_end(&self, run_start: usize, word_end: usize) -> usize {
        let mut run_end = run_start;
        while run_end < word_end && self.glyph_at(run_end) != HYPHEN {
            run_end += 1;
        }
        run_end
    }

    /// The ascending character indices of the hyphenation points inside the letters of a run.
    /// Punctuation around the letters stays out of the hyphenator's word.
    fn hyphenation_points(
        &self,
        hyphenator: &Hyphenator,
        run_start: usize,
        run_end: usize,
    ) -> Vec<usize> {
        let Some(letters_start) = (run_start..run_end).find(|&index| self.is_letter_at(index))
        else {
            return Vec::new();
        };
        let letters_end = (letters_start..run_end)
            .rev()
            .find(|&index| self.is_letter_at(index))
            .map_or(letters_start, |index| index + 1);
        let letters = self
            .text
            .get(self.byte_offset(letters_start)..self.byte_offset(letters_end))
            .unwrap_or_default();
        let letters_byte_start = self.byte_offset(letters_start);
        hyphenator
            .find_breaks(letters)
            .into_iter()
            .filter_map(|offset| {
                self.glyphs
                    .binary_search_by_key(&(letters_byte_start + offset), |&(byte, _)| byte)
                    .ok()
            })
            .collect()
    }

    fn is_letter_at(&self, index: usize) -> bool {
        self.glyph_at(index).is_alphabetic()
    }

    /// The byte offset of character `index`, or the text length past the last character.
    fn byte_offset(&self, index: usize) -> usize {
        self.glyphs
            .get(index)
            .map_or(self.text.len(), |&(offset, _)| offset)
    }

    fn glyph_at(&self, index: usize) -> char {
        self.glyphs.get(index).map_or(' ', |&(_, glyph)| glyph)
    }

    /// How many characters the newline at `index` has: 1 for `\n`, 2 for `\r\n`, else 0.
    fn newline_length_at(&self, index: usize) -> usize {
        match self.glyph_at(index) {
            '\n' => 1,
            '\r' if self
                .glyphs
                .get(index + 1)
                .is_some_and(|&(_, next)| next == '\n') =>
            {
                2
            }
            _ => 0,
        }
    }

    fn skip_dropped_spaces(&self, from: usize) -> usize {
        let mut index = from;
        while index < self.glyphs.len() && self.glyph_at(index) == ' ' {
            index += 1;
        }
        index + self.newline_length_at(index)
    }

    fn trim_trailing_spaces(&self, start: usize, end: usize) -> usize {
        let mut trimmed_end = end;
        while trimmed_end > start && self.glyph_at(trimmed_end - 1) == ' ' {
            trimmed_end -= 1;
        }
        trimmed_end
    }

    /// Stores a line whose content is the characters `start` to `end` (end exclusive).
    fn append_line(&mut self, start: usize, end: usize, start_column: i32, end_column: i32) {
        self.push_line(start, end, start_column, end_column, false);
    }

    fn push_line(
        &mut self,
        start: usize,
        end: usize,
        start_column: i32,
        end_column: i32,
        hyphenated: bool,
    ) {
        let line = WrappedLine {
            start: self.byte_offset(start),
            end: self.byte_offset(end),
            start_column,
            end_column,
            hyphenated,
        };
        self.lines.push(line);
    }

    /// Cuts the last line short and marks the layout truncated when real text follows it.
    fn truncate_when_text_remains(&mut self, position: usize) {
        let has_glyph = (position..self.glyphs.len())
            .any(|index| self.glyph_at(index) != ' ' && self.newline_length_at(index) == 0);
        if !has_glyph {
            return;
        }
        let wide_characters = self
            .rules
            .as_ref()
            .map_or(WideCharacters::OneCell, |rules| rules.wide_characters);
        let Some(last) = self.lines.last_mut() else {
            return;
        };
        let room = column_width(last.start_column, last.end_column) - 1;
        let content = self.text.get(last.start..last.end).unwrap_or_default();
        // Keep the characters that fit the room; a wide one that would cross it goes too.
        let mut used = 0usize;
        let mut kept = content.len();
        for (offset, glyph) in content.char_indices() {
            used = used.saturating_add(layout_cells(wide_characters, glyph));
            if used > room {
                kept = offset;
                break;
            }
        }
        last.end = last.start + content[..kept].trim_end_matches(' ').len();
        last.hyphenated = false;
        self.truncated = true;
    }
}

/// How one line of text that is wider than its window moves over time. A value with no playback
/// state: the offset for any moment is computed from the seconds since the scroll started, so one
/// scroll can drive any number of lines.
///
/// Two motions exist:
/// - [`back_and_forth`](Self::back_and_forth) pauses at the start, moves to the end of the text,
///   pauses, and moves back, forever.
/// - [`looping`](Self::looping) pauses at the start, then moves the text left until it wraps
///   around after a gap of blank cells, forever.
///
/// Offsets are whole cells, so text moves one cell per step and never jumps.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextScroll {
    mode: ScrollMode,
    cells_per_second: f32,
    pause_seconds: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScrollMode {
    BackAndForth,
    Looping { gap_cells: u32 },
}

impl TextScroll {
    /// A scroll that moves to the end of the text and back, pausing at both ends.
    ///
    /// A speed that is not finite or not above 0 gives a scroll that never moves. A pause that is
    /// not finite or below 0 counts as 0.
    pub fn back_and_forth(cells_per_second: f32, end_pause_seconds: f32) -> Self {
        Self::new(
            ScrollMode::BackAndForth,
            cells_per_second,
            end_pause_seconds,
        )
    }

    /// A scroll that moves the text left forever. The text is followed by `gap_cells` blank cells
    /// and then repeats. Each lap starts with a pause at offset 0.
    ///
    /// A speed that is not finite or not above 0 gives a scroll that never moves. A pause that is
    /// not finite or below 0 counts as 0.
    pub fn looping(cells_per_second: f32, lap_pause_seconds: f32, gap_cells: u32) -> Self {
        Self::new(
            ScrollMode::Looping { gap_cells },
            cells_per_second,
            lap_pause_seconds,
        )
    }

    fn new(mode: ScrollMode, cells_per_second: f32, pause_seconds: f32) -> Self {
        let speed_is_valid = cells_per_second.is_finite() && cells_per_second > 0.0;
        let pause_is_valid = pause_seconds.is_finite() && pause_seconds >= 0.0;
        Self {
            mode,
            cells_per_second: if speed_is_valid {
                cells_per_second
            } else {
                0.0
            },
            pause_seconds: if pause_is_valid { pause_seconds } else { 0.0 },
        }
    }

    /// How many cells the text has moved left at a given moment.
    ///
    /// Returns 0 when the text fits (`text_cells <= width_cells`), and when `seconds_since_start`
    /// is NaN, infinite, or negative. For back and forth the result is in
    /// `0..=text_cells - width_cells`. For a loop it is below `text_cells` plus the gap. The
    /// caller owns the clock: pass the seconds since this text was first shown, and restart it
    /// when the text or width changes. Very large values lose `f32` precision, so total uptime
    /// makes the steps uneven after long runs.
    pub fn offset_cells(
        &self,
        text_cells: usize,
        width_cells: usize,
        seconds_since_start: f32,
    ) -> usize {
        let moves = self.cells_per_second > 0.0;
        if text_cells <= width_cells || !seconds_since_start.is_finite() || !moves {
            return 0;
        }
        if seconds_since_start < 0.0 {
            return 0;
        }
        let seconds = f64::from(seconds_since_start);
        let speed = f64::from(self.cells_per_second);
        let pause = f64::from(self.pause_seconds);
        match self.mode {
            ScrollMode::BackAndForth => {
                let overflow = (text_cells - width_cells) as f64;
                back_and_forth_offset(overflow, speed, pause, seconds)
            }
            ScrollMode::Looping { .. } => {
                let strip = self.strip_cells(text_cells) as f64;
                loop_offset(strip, speed, pause, seconds)
            }
        }
    }

    /// The cells the text repeats over: the text, plus the gap when looping.
    pub(super) fn strip_cells(&self, text_cells: usize) -> usize {
        match self.mode {
            ScrollMode::BackAndForth => text_cells,
            ScrollMode::Looping { gap_cells } => {
                text_cells.saturating_add(usize::try_from(gap_cells).unwrap_or(usize::MAX))
            }
        }
    }

    /// Whether the strip cell just left of a window at `offset` holds text.
    pub(super) fn has_text_before(&self, offset: usize, text_cells: usize) -> bool {
        match self.mode {
            ScrollMode::BackAndForth => offset > 0,
            ScrollMode::Looping { .. } => {
                let strip = self.strip_cells(text_cells);
                (offset + strip - 1) % strip < text_cells
            }
        }
    }

    /// Whether the strip cell just right of a window `width_cells` wide at `offset` holds text.
    pub(super) fn has_text_after(
        &self,
        offset: usize,
        width_cells: usize,
        text_cells: usize,
    ) -> bool {
        match self.mode {
            ScrollMode::BackAndForth => offset + width_cells < text_cells,
            ScrollMode::Looping { .. } => {
                let strip = self.strip_cells(text_cells);
                (offset + width_cells) % strip < text_cells
            }
        }
    }
}

fn cells_from(value: f64) -> usize {
    // A float to integer cast clamps, and NaN becomes 0.
    value.max(0.0) as usize
}

fn back_and_forth_offset(overflow: f64, speed: f64, pause: f64, seconds: f64) -> usize {
    let travel = overflow / speed;
    let cycle = 2.0 * pause + 2.0 * travel;
    let mut elapsed = seconds % cycle;
    if elapsed < pause {
        return 0;
    }
    elapsed -= pause;
    if elapsed < travel {
        return cells_from((elapsed * speed).floor().min(overflow));
    }
    elapsed -= travel;
    if elapsed < pause {
        return cells_from(overflow);
    }
    elapsed -= pause;
    cells_from(overflow - (elapsed * speed).floor())
}

fn loop_offset(strip: f64, speed: f64, pause: f64, seconds: f64) -> usize {
    let lap = pause + strip / speed;
    let elapsed = seconds % lap;
    if elapsed < pause {
        return 0;
    }
    let traveled = ((elapsed - pause) * speed).floor();
    cells_from(traveled.min(strip - 1.0))
}

/// Where one line of text goes: the window of cells the writer may use, and the character that
/// marks where text is cut off or hidden.
///
/// The position is the window's first cell (x counts right, y counts down, both from the grid's
/// top-left cell). It may lie left of or above the grid; drawing clips.
///
/// ```ignore
/// // A 12-cell window at column 3, row 5, with a custom cut-off mark.
/// let window = TextLine::new(IVec2::new(3, 5), 12).with_ellipsis('~');
/// // The third row of a list rectangle, as wide as the rectangle.
/// let row = TextLine::in_row(list_area, 2);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextLine {
    position: IVec2,
    width_cells: u32,
    ellipsis: char,
}

impl TextLine {
    /// A window of `width_cells` cells whose first cell is at `position`, with the
    /// [`DEFAULT_ELLIPSIS`].
    #[must_use]
    pub const fn new(position: IVec2, width_cells: u32) -> Self {
        Self {
            position,
            width_cells,
            ellipsis: DEFAULT_ELLIPSIS,
        }
    }

    /// The one-line window of row `row` of `rectangle` (0 is the top row), as wide as the
    /// rectangle. A row at or past the rectangle's height gives a window of width 0 at that row,
    /// which draws nothing, the same rule as [`CellRectangle::row`].
    #[must_use]
    pub fn in_row(rectangle: CellRectangle, row: u32) -> Self {
        let row_rectangle = rectangle.row(row as usize);
        Self::new(
            IVec2::new(row_rectangle.x, row_rectangle.y),
            row_rectangle.width * row_rectangle.height,
        )
    }

    /// A copy that marks cut-off or hidden text with `ellipsis` instead of the
    /// [`DEFAULT_ELLIPSIS`]. It takes one cell.
    #[must_use]
    pub const fn with_ellipsis(self, ellipsis: char) -> Self {
        Self { ellipsis, ..self }
    }

    /// The position of the window's first cell.
    #[must_use]
    pub const fn position(&self) -> IVec2 {
        self.position
    }

    /// The width of the window in cells.
    #[must_use]
    pub const fn width_cells(&self) -> u32 {
        self.width_cells
    }

    /// The character that marks where text is cut off or hidden.
    #[must_use]
    pub const fn ellipsis(&self) -> char {
        self.ellipsis
    }
}

#[cfg(test)]
mod tests {
    use std::sync::OnceLock;

    use super::*;

    fn line_texts(layout: &WrapLayout, text: &str) -> Vec<String> {
        (0..layout.line_count())
            .filter_map(|line| {
                let laid_out = layout.line(line)?;
                Some(text[laid_out.start..laid_out.end].to_owned())
            })
            .collect()
    }

    fn wrap(text: &str, rules: &WrapRules) -> Vec<String> {
        let mut layout = WrapLayout::default();
        layout.lay_out(text, rules);
        line_texts(&layout, text)
    }

    fn laid_out(text: &str, rules: &WrapRules) -> WrapLayout {
        let mut layout = WrapLayout::default();
        layout.lay_out(text, rules);
        layout
    }

    fn assert_position(
        layout: &WrapLayout,
        index: usize,
        affinity: WrapAffinity,
        line: usize,
        column: i32,
    ) {
        assert_eq!(
            layout.line_of_index(index, affinity),
            Some(line),
            "line of {index}"
        );
        assert_eq!(
            layout.column_of_index(index, affinity),
            Some(column),
            "column of {index}"
        );
    }

    #[test]
    fn before_the_first_lay_out_there_are_no_lines() {
        let layout = WrapLayout::default();
        assert_eq!(layout.line_count(), 0);
        assert!(layout.rules().is_none());
        assert!(!layout.is_truncated());
        assert_eq!(layout.line_of_index(0, WrapAffinity::default()), None);
        assert_eq!(layout.column_of_index(0, WrapAffinity::default()), None);
        assert_eq!(layout.index_at(0, 0), None);
    }

    #[test]
    fn words_wrap_at_spaces() {
        assert_eq!(
            wrap("the quick brown fox", &WrapRules::width(10)),
            ["the quick", "brown fox"]
        );
    }

    #[test]
    fn a_long_word_is_split_and_fills_the_line() {
        assert_eq!(
            wrap("abcdefghij", &WrapRules::width(4)),
            ["abcd", "efgh", "ij"]
        );
    }

    #[test]
    fn character_mode_fills_each_line() {
        let rules = WrapRules::width(4).with_break_mode(BreakMode::Character);
        assert_eq!(wrap("ab cd ef", &rules), ["ab c", "d ef"]);
    }

    #[test]
    fn spaces_at_the_wrap_point_are_dropped() {
        let rules = WrapRules::width(4);
        assert_eq!(wrap("aaaa  bbbb", &rules), ["aaaa", "bbbb"]);
        assert_eq!(wrap("ab   cd", &rules), ["ab", "cd"]);
        assert_eq!(wrap("aaaa  \nbbbb", &rules), ["aaaa", "bbbb"]);
    }

    #[test]
    fn a_paragraph_indent_after_a_newline_is_kept() {
        assert_eq!(wrap("ab\n  cd", &WrapRules::width(10)), ["ab", "  cd"]);
    }

    #[test]
    fn newline_and_carriage_return_line_feed_both_break() {
        assert_eq!(
            wrap("ab\ncd\r\nef", &WrapRules::width(10)),
            ["ab", "cd", "ef"]
        );
    }

    #[test]
    fn consecutive_newlines_give_empty_lines() {
        assert_eq!(wrap("a\n\nb", &WrapRules::width(10)), ["a", "", "b"]);
    }

    #[test]
    fn a_trailing_newline_adds_no_line() {
        let rules = WrapRules::width(10);
        assert_eq!(wrap("a\n", &rules), ["a"]);
        assert_eq!(wrap("a\r\n", &rules), ["a"]);
    }

    #[test]
    fn empty_text_gives_no_lines() {
        assert!(wrap("", &WrapRules::width(10)).is_empty());
    }

    #[test]
    fn only_the_very_first_line_uses_the_first_line_indent() {
        let rules = WrapRules::width(10).with_first_line_indent(5);
        let text = "abcde fghij\nklm";
        let layout = laid_out(text, &rules);
        assert_eq!(line_texts(&layout, text), ["abcde", "fghij", "klm"]);
        let columns = |line: usize| {
            layout
                .line(line)
                .map(|laid_out| (laid_out.start_column, laid_out.end_column))
        };
        assert_eq!(columns(0), Some((5, 9)));
        assert_eq!(columns(1).map(|pair| pair.0), Some(0));
        assert_eq!(columns(2), Some((0, 9)));
    }

    #[test]
    fn the_line_limit_cuts_text_and_marks_the_layout_truncated() {
        let text = "one two three four";
        let layout = laid_out(text, &WrapRules::width(8).with_maximum_lines(2));
        assert_eq!(line_texts(&layout, text), ["one two", "three"]);
        assert!(layout.is_truncated());
    }

    #[test]
    fn the_last_line_leaves_room_for_the_ellipsis_and_trims_trailing_spaces() {
        let text = "abcd efgh";
        let rules = WrapRules::width(6)
            .with_maximum_lines(1)
            .with_break_mode(BreakMode::Character);
        let layout = laid_out(text, &rules);
        assert_eq!(line_texts(&layout, text), ["abcd"]);
        assert!(layout.is_truncated());
    }

    #[test]
    fn remaining_spaces_and_newlines_do_not_truncate() {
        let text = "ab\n  \n";
        let layout = laid_out(text, &WrapRules::width(10).with_maximum_lines(1));
        assert_eq!(line_texts(&layout, text), ["ab"]);
        assert!(!layout.is_truncated());
    }

    #[test]
    fn a_width_one_line_keeps_only_the_ellipsis() {
        let text = "abc";
        let layout = laid_out(text, &WrapRules::width(1).with_maximum_lines(1));
        assert_eq!(line_texts(&layout, text), [""]);
        assert!(layout.is_truncated());
    }

    #[test]
    fn a_line_limit_of_zero_counts_as_one() {
        let text = "ab cd";
        let layout = laid_out(text, &WrapRules::width(2).with_maximum_lines(0));
        assert_eq!(layout.line_count(), 1);
        assert!(layout.is_truncated());
    }

    #[test]
    fn laying_out_again_replaces_the_earlier_result() {
        let mut layout = WrapLayout::default();
        layout.lay_out(
            "one two three four",
            &WrapRules::width(3).with_maximum_lines(2),
        );
        layout.lay_out("ab", &WrapRules::width(10));
        assert_eq!(line_texts(&layout, "ab"), ["ab"]);
        assert!(!layout.is_truncated());
    }

    #[test]
    fn many_lines_are_all_kept() {
        let text = format!("{}b", "a\n".repeat(100));
        let layout = laid_out(&text, &WrapRules::width(10));
        assert_eq!(layout.line_count(), 101);
        assert_eq!(
            layout.line(100).map(|line| line.start),
            Some(text.len() - 1)
        );
    }

    #[test]
    fn multibyte_characters_take_one_cell_and_offsets_are_bytes() {
        let text = "😀😁😂";
        let layout = laid_out(text, &WrapRules::width(2));
        assert_eq!(line_texts(&layout, text), ["😀😁", "😂"]);
        assert_eq!(layout.line(0).map(|line| line.end), Some(8));
    }

    fn two_cells(width_cells: u32) -> WrapRules {
        WrapRules::width(width_cells).with_wide_characters(WideCharacters::TwoCells)
    }

    #[test]
    fn lay_out_for_takes_the_wide_setting_of_the_target() {
        use crate::terminal::grid::{Cell, GridCanvas};

        let blank = Cell::default();
        let one = GridCanvas::new(8, 1, blank);
        let two = GridCanvas::new(8, 1, blank).with_wide_characters(WideCharacters::TwoCells);
        let mut layout = WrapLayout::default();
        assert_eq!(layout.wide_characters(), WideCharacters::OneCell);
        layout.lay_out_for(&two, "中文字", &WrapRules::width(4));
        assert_eq!(layout.wide_characters(), WideCharacters::TwoCells);
        assert_eq!(layout.line_count(), 2);
        layout.lay_out_for(&one, "中文字", &two_cells(4));
        assert_eq!(layout.wide_characters(), WideCharacters::OneCell);
        assert_eq!(layout.line_count(), 1);
    }

    #[test]
    fn cells_of_index_gives_the_column_and_the_width_of_the_character() {
        let text = "a中b";
        let next = WrapAffinity::NextLineStart;
        let two = laid_out(text, &two_cells(10));
        assert_eq!(two.cells_of_index(0, next), Some((0, 1)));
        assert_eq!(two.cells_of_index(1, next), Some((1, 2)));
        assert_eq!(two.cells_of_index(4, next), Some((3, 1)));
        // The end of the text has no character: a blank cell.
        assert_eq!(two.cells_of_index(5, next), Some((4, 1)));
        let one = laid_out(text, &WrapRules::width(10));
        assert_eq!(one.cells_of_index(1, next), Some((1, 1)));
        assert_eq!(one.cells_of_index(5, next), Some((3, 1)));
        // Inside a character, or before a layout, there is no answer.
        assert_eq!(two.cells_of_index(2, next), None);
        assert_eq!(WrapLayout::default().cells_of_index(0, next), None);
    }

    #[test]
    fn cells_of_index_at_a_newline_or_an_empty_text_takes_one_cell() {
        let next = WrapAffinity::NextLineStart;
        let lines = laid_out("中\n文", &two_cells(10));
        assert_eq!(lines.cells_of_index(3, next), Some((2, 1)));
        assert_eq!(lines.cells_of_index(4, next), Some((0, 2)));
        let empty = laid_out("", &two_cells(10));
        assert_eq!(empty.cells_of_index(0, next), Some((0, 1)));
    }

    #[test]
    fn lay_out_for_accepts_a_terminal_grid() {
        use crate::terminal::grid::{Cell, GridCanvas, TerminalGrid};

        let canvas =
            GridCanvas::new(8, 1, Cell::default()).with_wide_characters(WideCharacters::TwoCells);
        let grid = TerminalGrid::from(canvas);
        let mut layout = WrapLayout::default();
        layout.lay_out_for(&grid, "中文字", &WrapRules::width(4));
        assert_eq!(layout.wide_characters(), WideCharacters::TwoCells);
        assert_eq!(layout.line_count(), 2);
    }

    #[test]
    fn rules_count_one_cell_per_character_unless_told_otherwise() {
        assert_eq!(
            WrapRules::width(4).wide_characters(),
            WideCharacters::OneCell
        );
        assert_eq!(two_cells(4).wide_characters(), WideCharacters::TwoCells);
        assert_eq!(wrap("中文字", &WrapRules::width(4)), ["中文字"]);
    }

    #[test]
    fn wide_characters_take_two_cells_of_a_line() {
        assert_eq!(wrap("中文字", &two_cells(4)), ["中文", "字"]);
    }

    #[test]
    fn a_wide_character_that_would_straddle_the_edge_starts_the_next_line() {
        assert_eq!(wrap("a中中", &two_cells(4)), ["a中", "中"]);
        assert_eq!(wrap("a中中", &WrapRules::width(4)), ["a中中"]);
        let character_mode = two_cells(4).with_break_mode(BreakMode::Character);
        assert_eq!(wrap("abc中d", &character_mode), ["abc", "中d"]);
    }

    #[test]
    fn a_wide_character_wider_than_the_line_still_takes_a_line() {
        assert_eq!(wrap("中a", &two_cells(1)), ["中", "a"]);
    }

    #[test]
    fn a_wide_word_wraps_at_spaces_by_cell_count() {
        assert_eq!(wrap("中文 字字", &two_cells(5)), ["中文", "字字"]);
    }

    #[test]
    fn columns_count_two_for_a_wide_character_and_map_back() {
        let text = "a中b";
        let layout = laid_out(text, &two_cells(10));
        let next = WrapAffinity::NextLineStart;
        assert_position(&layout, 0, next, 0, 0);
        assert_position(&layout, 1, next, 0, 1);
        assert_position(&layout, 4, next, 0, 3);
        assert_position(&layout, 5, next, 0, 4);
        assert_eq!(layout.index_at(0, 0), Some(0));
        assert_eq!(layout.index_at(0, 1), Some(1));
        // The continuation column maps to the wide character.
        assert_eq!(layout.index_at(0, 2), Some(1));
        assert_eq!(layout.index_at(0, 3), Some(4));
        assert_eq!(layout.index_at(0, 4), Some(5));
        for index in [0, 1, 4, 5] {
            let column = layout.column_of_index(index, next).expect("on a line");
            assert_eq!(layout.index_at(0, column), Some(index));
        }
    }

    #[test]
    fn one_cell_layouts_count_a_wide_character_once() {
        let layout = laid_out("a中b", &WrapRules::width(10));
        assert_eq!(layout.column_of_index(4, WrapAffinity::default()), Some(2));
        assert_eq!(layout.index_at(0, 2), Some(4));
    }

    #[test]
    fn truncation_drops_a_wide_character_that_would_cross_the_ellipsis_cell() {
        let text = "中中中";
        let layout = laid_out(text, &two_cells(4).with_maximum_lines(1));
        assert!(layout.is_truncated());
        assert_eq!(line_texts(&layout, text), ["中"]);
        let wider = laid_out(text, &two_cells(5).with_maximum_lines(1));
        assert_eq!(line_texts(&wider, text), ["中中"]);
    }

    #[test]
    fn a_wide_word_is_not_hyphenated_past_the_line() {
        let rules = two_cells(4).with_break_mode(BreakMode::Hyphenate);
        for line in wrap("abc中文 defghij", &rules) {
            assert!(WideCharacters::TwoCells.text_cells(&line) <= 4, "{line}");
        }
    }

    #[test]
    fn a_bad_line_gives_none() {
        let layout = laid_out("ab", &WrapRules::width(10));
        assert_eq!(layout.line(1), None);
        assert_eq!(
            layout.line(0),
            Some(WrappedLine {
                start: 0,
                end: 2,
                start_column: 0,
                end_column: 9,
                hyphenated: false
            })
        );
    }

    #[test]
    fn a_soft_wrap_defaults_to_the_next_line_start() {
        let layout = laid_out("hello world", &WrapRules::width(5));
        let next = WrapAffinity::NextLineStart;
        assert_position(&layout, 0, next, 0, 0);
        assert_position(&layout, 4, next, 0, 4);
        assert_position(&layout, 5, next, 1, 0);
        assert_position(&layout, 6, next, 1, 0);
        assert_position(&layout, 11, next, 1, 5);
        assert_eq!(layout.line_of_index(5, WrapAffinity::default()), Some(1));
        assert_eq!(layout.column_of_index(5, WrapAffinity::default()), Some(0));
    }

    #[test]
    fn line_end_affinity_keeps_a_soft_wrap_on_the_earlier_line() {
        let layout = laid_out("hello world", &WrapRules::width(5));
        let end = WrapAffinity::LineEnd;
        assert_position(&layout, 5, end, 0, 5);
        assert_position(&layout, 6, end, 0, 5);
        assert_position(&layout, 7, end, 1, 1);
    }

    #[test]
    fn a_character_wrap_without_dropped_spaces_follows_the_affinity() {
        let rules = WrapRules::width(3).with_break_mode(BreakMode::Character);
        let layout = laid_out("abcdef", &rules);
        assert_position(&layout, 3, WrapAffinity::NextLineStart, 1, 0);
        assert_position(&layout, 3, WrapAffinity::LineEnd, 0, 3);
    }

    #[test]
    fn a_hard_newline_stays_on_its_line_whatever_the_affinity() {
        let layout = laid_out("ab\ncd", &WrapRules::width(10));
        for affinity in [WrapAffinity::NextLineStart, WrapAffinity::LineEnd] {
            assert_position(&layout, 2, affinity, 0, 2);
            assert_position(&layout, 3, affinity, 1, 0);
        }
    }

    #[test]
    fn a_hard_newline_after_dropped_spaces_stays_on_its_line() {
        let layout = laid_out("abc  \nd", &WrapRules::width(3));
        assert_position(&layout, 4, WrapAffinity::NextLineStart, 0, 3);
        assert_position(&layout, 6, WrapAffinity::NextLineStart, 1, 0);
        assert_position(&layout, 6, WrapAffinity::LineEnd, 1, 0);
    }

    #[test]
    fn a_trailing_newline_maps_to_the_last_line_end() {
        let layout = laid_out("ab\n", &WrapRules::width(10));
        assert_position(&layout, 3, WrapAffinity::NextLineStart, 0, 2);
    }

    #[test]
    fn a_multibyte_character_counts_as_one_column() {
        let layout = laid_out("a😀b", &WrapRules::width(10));
        let next = WrapAffinity::NextLineStart;
        assert_position(&layout, 1, next, 0, 1);
        assert_position(&layout, 5, next, 0, 2);
        assert_position(&layout, 6, next, 0, 3);
        assert_eq!(layout.index_at(0, 2), Some(5));
        assert_eq!(layout.line_of_index(2, WrapAffinity::default()), None);
        assert_eq!(layout.column_of_index(3, WrapAffinity::default()), None);
    }

    #[test]
    fn a_truncated_layout_maps_cut_text_to_the_last_line_end() {
        let layout = laid_out("hello world", &WrapRules::width(5).with_maximum_lines(1));
        assert_position(&layout, 8, WrapAffinity::NextLineStart, 0, 4);
        assert_position(&layout, 11, WrapAffinity::NextLineStart, 0, 4);
    }

    #[test]
    fn a_column_counts_from_the_left_edge_of_the_text_block() {
        let layout = laid_out("hello world", &WrapRules::width(5));
        assert_position(&layout, 2, WrapAffinity::NextLineStart, 0, 2);
        assert_position(&layout, 8, WrapAffinity::NextLineStart, 1, 2);
    }

    #[test]
    fn indents_move_the_columns_of_the_lines_they_apply_to() {
        let rules = WrapRules::width(8)
            .with_first_line_indent(3)
            .with_wrapped_line_indent(1);
        let text = "hello big world";
        let layout = laid_out(text, &rules);
        assert_eq!(line_texts(&layout, text), ["hello", "big", "world"]);
        let columns = |line: usize| {
            layout
                .line(line)
                .map(|laid_out| (laid_out.start_column, laid_out.end_column))
        };
        // Every line ends at the same right edge: the width minus one.
        assert_eq!(columns(0), Some((3, 7)));
        assert_eq!(columns(1), Some((1, 7)));
        assert_eq!(columns(2), Some((1, 7)));
        assert_position(&layout, 2, WrapAffinity::NextLineStart, 0, 5);
        assert_position(&layout, 8, WrapAffinity::NextLineStart, 1, 3);
    }

    #[test]
    fn a_hanging_indent_applies_to_lines_after_a_newline_too() {
        let rules = WrapRules::width(8).with_wrapped_line_indent(2);
        let text = "ab\ncd";
        let layout = laid_out(text, &rules);
        let columns = |line: usize| layout.line(line).map(|laid_out| laid_out.start_column);
        assert_eq!(columns(0), Some(0));
        assert_eq!(columns(1), Some(2));
    }

    #[test]
    fn an_indent_past_the_right_edge_leaves_one_cell() {
        let layout = laid_out("abc", &WrapRules::width(4).with_first_line_indent(9));
        assert_eq!(layout.line(0).map(|line| line.start_column), Some(9));
        assert_eq!(layout.line(0).map(|line| line.end_column), Some(9));
        // The one cell holds "a"; the wrapped lines have no indent, so "bc" fills the next line.
        assert_eq!(line_texts(&layout, "abc"), ["a", "bc"]);
    }

    #[test]
    fn rules_of_width_zero_count_as_width_one() {
        assert_eq!(wrap("abc", &WrapRules::width(0)), ["a", "b", "c"]);
    }

    #[test]
    fn a_layout_stores_columns_from_the_block_edge_whatever_the_indents() {
        let text = "ab cd ef gh";
        let layout = laid_out(text, &WrapRules::width(5).with_wrapped_line_indent(1));
        let starts: Vec<i32> = (0..layout.line_count())
            .filter_map(|line| layout.line(line).map(|laid_out| laid_out.start_column))
            .collect();
        assert_eq!(starts, [0, 1, 1]);
    }

    #[test]
    fn index_at_holds_the_column_to_the_line() {
        let layout = laid_out("hello world", &WrapRules::width(5));
        assert_eq!(layout.index_at(1, 2), Some(8));
        assert_eq!(layout.index_at(0, -3), Some(0));
        assert_eq!(layout.index_at(0, 99), Some(5));
        assert_eq!(layout.index_at(1, 99), Some(11));
        assert_eq!(layout.index_at(1, 0), Some(6));
        assert_eq!(layout.index_at(2, 0), None);
        assert_eq!(layout.index_at(0, i32::MIN), Some(0));
        assert_eq!(layout.index_at(0, i32::MAX), Some(5));
    }

    #[test]
    fn empty_text_has_a_virtual_line_zero() {
        let layout = laid_out("", &WrapRules::width(10).with_first_line_indent(2));
        assert_position(&layout, 0, WrapAffinity::NextLineStart, 0, 2);
        assert_eq!(layout.index_at(0, 5), Some(0));
        assert_eq!(layout.index_at(1, 0), None);
    }

    #[test]
    fn an_index_past_the_text_gives_none() {
        let layout = laid_out("ab", &WrapRules::width(10));
        let default = WrapAffinity::default();
        assert_eq!(layout.line_of_index(3, default), None);
        assert_eq!(layout.column_of_index(3, default), None);
        assert_eq!(layout.line_of_index(usize::MAX, default), None);
    }

    #[test]
    fn a_custom_ellipsis_is_kept_in_the_rules() {
        let rules = WrapRules::width(4).with_ellipsis('~');
        assert_eq!(rules.ellipsis(), '~');
        assert_eq!(WrapRules::width(4).ellipsis(), DEFAULT_ELLIPSIS);
    }

    #[test]
    fn a_text_line_keeps_its_position_width_and_ellipsis() {
        let line = TextLine::new(IVec2::new(-3, 7), 12);
        assert_eq!(line.position(), IVec2::new(-3, 7));
        assert_eq!(line.width_cells(), 12);
        assert_eq!(line.ellipsis(), DEFAULT_ELLIPSIS);
        let tilde = line.with_ellipsis('~');
        assert_eq!(tilde.ellipsis(), '~');
        assert_eq!(tilde.position(), line.position());
        assert_eq!(tilde.width_cells(), line.width_cells());
    }

    #[test]
    fn in_row_gives_the_one_line_window_of_a_row_of_the_rectangle() {
        let list = CellRectangle::new(4, 10, 20, 3);
        assert_eq!(
            TextLine::in_row(list, 0),
            TextLine::new(IVec2::new(4, 10), 20)
        );
        assert_eq!(
            TextLine::in_row(list, 2),
            TextLine::new(IVec2::new(4, 12), 20)
        );
    }

    #[test]
    fn in_row_past_the_height_gives_a_window_of_width_zero_at_that_row() {
        let list = CellRectangle::new(4, 10, 20, 3);
        assert_eq!(
            TextLine::in_row(list, 3),
            TextLine::new(IVec2::new(4, 13), 0)
        );
        assert_eq!(TextLine::in_row(list, u32::MAX).width_cells(), 0);
    }

    #[test]
    fn in_row_of_a_zero_size_rectangle_has_no_cells() {
        for rectangle in [
            CellRectangle::new(2, 3, 0, 5),
            CellRectangle::new(2, 3, 5, 0),
            CellRectangle::new(2, 3, 0, 0),
        ] {
            assert_eq!(TextLine::in_row(rectangle, 0).width_cells(), 0);
        }
    }

    /// Breaks before the letters b to f, so the breaks of a word are easy to predict.
    fn simple_hyphenator() -> Hyphenator {
        static SIMPLE: OnceLock<Hyphenator> = OnceLock::new();
        SIMPLE
            .get_or_init(|| {
                Hyphenator::from_tex_patterns("\\patterns{ 1b 1c 1d 1e 1f }")
                    .expect("the test patterns are valid")
            })
            .clone()
    }

    fn hyphenating(end_column: i32) -> WrapRules {
        WrapRules::width(end_column.cast_unsigned() + 1)
            .with_break_mode(BreakMode::Hyphenate)
            .with_hyphenator(simple_hyphenator())
    }

    /// The lines as drawn: the content, plus the hyphen that hyphenation inserted.
    fn displayed(text: &str, rules: &WrapRules) -> Vec<String> {
        let layout = laid_out(text, rules);
        (0..layout.line_count())
            .filter_map(|line| {
                let laid_out = layout.line(line)?;
                let hyphen = if laid_out.hyphenated { "-" } else { "" };
                Some(format!("{}{hyphen}", &text[laid_out.start..laid_out.end]))
            })
            .collect()
    }

    fn hyphenated_flags(text: &str, rules: &WrapRules) -> Vec<bool> {
        let layout = laid_out(text, rules);
        (0..layout.line_count())
            .filter_map(|line| layout.line(line).map(|laid_out| laid_out.hyphenated))
            .collect()
    }

    #[test]
    fn a_soft_hyphen_is_a_break_point_that_adds_a_hyphen() {
        let text = "abc\u{AD}defgh";
        let rules = WrapRules::width(5);
        let lines = wrap(text, &rules);
        assert_eq!(lines[0].trim_end_matches('\u{AD}'), "abc", "{lines:?}");
        assert_eq!(lines[1], "defgh");
        assert_eq!(hyphenated_flags(text, &rules), [true, false]);
    }

    #[test]
    fn an_unused_soft_hyphen_takes_no_cell_and_adds_no_hyphen() {
        let text = "ab\u{AD}cd";
        let rules = WrapRules::width(4);
        assert_eq!(wrap(text, &rules), [text]);
        assert_eq!(hyphenated_flags(text, &rules), [false]);
        let layout = laid_out(text, &rules);
        // The text positions after the soft hyphen sit one column further left than their index.
        assert_eq!(
            layout.column_of_index(text.len(), WrapAffinity::default()),
            Some(4)
        );
        // Column 2 is the cell of `c`, which starts at byte 4 behind the 2-byte soft hyphen.
        assert_eq!(layout.index_at(0, 2), Some(4));
    }

    #[test]
    fn a_soft_hyphen_needs_room_for_its_hyphen() {
        let text = "abc\u{AD}defg";
        let rules = WrapRules::width(3);
        let lines = wrap(text, &rules);
        assert_eq!(lines[0].trim_end_matches('\u{AD}'), "abc", "{lines:?}");
        assert_eq!(hyphenated_flags(text, &rules).first(), Some(&false));
    }

    #[test]
    fn a_zero_width_space_breaks_without_a_hyphen() {
        let text = "abc\u{200B}defgh";
        let rules = WrapRules::width(5);
        let lines = wrap(text, &rules);
        assert_eq!(lines[0].trim_end_matches('\u{200B}'), "abc", "{lines:?}");
        assert_eq!(lines[1], "defgh");
        assert_eq!(hyphenated_flags(text, &rules), [false, false]);
    }

    #[test]
    fn a_marked_break_after_the_last_space_wins_over_that_space() {
        let rules = WrapRules::width(8);
        let lines = wrap("ab cdef\u{200B}ghij", &rules);
        assert_eq!(lines[0].trim_end_matches('\u{200B}'), "ab cdef");
    }

    #[test]
    fn a_word_with_a_soft_hyphen_is_not_hyphenated_by_the_patterns() {
        let text = "ab\u{AD}abab";
        let lines = wrap(text, &hyphenating(3));
        assert_eq!(lines[0], "ab\u{AD}", "{lines:?}");
        assert_eq!(hyphenated_flags(text, &hyphenating(3)), [true, false]);
    }

    #[test]
    fn a_word_that_does_not_fit_is_split_at_the_last_point_that_fits() {
        let rules = hyphenating(4);
        assert_eq!(displayed("abcdefg", &rules), ["abcd-", "efg"]);
        assert_eq!(hyphenated_flags("abcdefg", &rules), [true, false]);
    }

    #[test]
    fn hyphenation_leaves_words_that_fit_whole() {
        assert_eq!(displayed("abc defg", &hyphenating(7)), ["abc defg"]);
    }

    #[test]
    fn a_very_long_word_hyphenates_in_linear_time() {
        let text = "abcdefghij".repeat(20_000);
        let rules = hyphenating(4);
        let started = std::time::Instant::now();
        let layout = laid_out(&text, &rules);
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        assert!(layout.line_count() > 40_000);
        for line in 0..layout.line_count() {
            let laid_out = layout.line(line).expect("line exists");
            let cells = laid_out.end - laid_out.start + usize::from(laid_out.hyphenated);
            assert!(cells <= 5, "line {line} takes {cells} cells");
        }
    }

    #[test]
    fn the_english_patterns_are_the_default_hyphenator() {
        let rules = WrapRules::width(8).with_break_mode(BreakMode::Hyphenate);
        assert_eq!(displayed("hyphenation", &rules), ["hyphen-", "ation"]);
    }

    #[test]
    fn rules_with_a_loaded_hyphenator_wrap_like_the_built_in_one() {
        let loaded =
            Hyphenator::from_tex_patterns(include_str!("../../assets/hyphenation/hyph-en-us.tex"))
                .expect("the English patterns are valid");
        let rules = WrapRules::width(8)
            .with_break_mode(BreakMode::Hyphenate)
            .with_hyphenator(loaded);
        assert_eq!(displayed("hyphenation", &rules), ["hyphen-", "ation"]);
        assert_eq!(
            displayed("hyphenation", &rules.clone()),
            ["hyphen-", "ation"]
        );
    }

    #[test]
    fn hyphenated_rules_fill_the_container_and_hyphenate_with_the_english_patterns() {
        let rules = WrapRules::hyphenated();
        assert!(rules.is_fill());
        assert_eq!(rules.break_mode, BreakMode::Hyphenate);
        assert!(
            rules
                .hyphenator
                .as_ref()
                .is_some_and(|hyphenator| *hyphenator == Hyphenator::english_us())
        );
        assert_eq!(
            displayed("hyphenation", &rules.resolved_in(8)),
            ["hyphen-", "ation"]
        );
    }

    #[test]
    fn a_split_after_an_existing_hyphen_adds_none() {
        let rules = hyphenating(5);
        assert_eq!(displayed("ab-xyzwvu", &rules), ["ab-", "xyzwvu"]);
        assert_eq!(hyphenated_flags("ab-xyzwvu", &rules), [false, false]);
    }

    #[test]
    fn a_split_never_falls_between_two_hyphens() {
        // Four cells, one short: the only hyphen break would fall between the two hyphens.
        let lines = displayed("x--y", &hyphenating(2));
        assert_ne!(lines.first().map(String::as_str), Some("x-"));
        assert!(lines.iter().all(|line| !line.starts_with('-')));
    }

    #[test]
    fn a_number_range_is_not_split_at_its_hyphen() {
        // Seven cells wide, so a split at the hyphen would give "1999-" and "2000".
        assert_eq!(displayed("1999-2000", &hyphenating(6)), ["1999-20", "00"]);
    }

    #[test]
    fn a_hyphen_between_letters_still_splits_without_an_added_hyphen() {
        let rules = hyphenating(6);
        assert_eq!(displayed("well-known", &rules), ["well-", "known"]);
        assert_eq!(hyphenated_flags("well-known", &rules), [false, false]);
    }

    #[test]
    fn punctuation_stays_attached_to_its_word() {
        assert_eq!(
            displayed("(abcdefg),", &hyphenating(5)),
            ["(abcd-", "efg),"]
        );
    }

    #[test]
    fn a_line_narrower_than_three_cells_never_hyphenates() {
        let rules = hyphenating(1);
        assert_eq!(displayed("abcdefg", &rules), ["ab", "cd", "ef", "g"]);
        assert_eq!(hyphenated_flags("abcdefg", &rules), [false; 4]);
    }

    #[test]
    fn a_word_with_a_non_letter_inside_is_never_hyphenated() {
        let rules = hyphenating(4);
        assert_eq!(displayed("abcd3efg", &rules), ["abcd3", "efg"]);
        assert_eq!(hyphenated_flags("abcd3efg", &rules), [false, false]);
    }

    #[test]
    fn an_ellipsis_takes_the_hyphen_cell() {
        let text = "abcdefg hijklmn";
        let layout = laid_out(text, &hyphenating(4).with_maximum_lines(1));
        assert!(layout.is_truncated());
        assert_eq!(layout.line(0).map(|line| line.hyphenated), Some(false));
        assert_eq!(line_texts(&layout, text), ["abcd"]);
    }

    #[test]
    fn the_caret_at_a_hyphenated_line_end_sits_on_the_hyphen_cell() {
        let layout = laid_out("abcdefg", &hyphenating(4));
        assert_position(&layout, 4, WrapAffinity::LineEnd, 0, 4);
        assert_position(&layout, 4, WrapAffinity::NextLineStart, 1, 0);
        assert_eq!(layout.line(0).map(|line| line.end_column), Some(4));
    }

    fn offset_of(scroll: &TextScroll, seconds: f32) -> usize {
        scroll.offset_cells(10, 4, seconds)
    }

    #[test]
    fn invalid_scroll_values_give_a_scroll_that_does_not_move() {
        for scroll in [
            TextScroll::back_and_forth(0.0, 1.0),
            TextScroll::back_and_forth(-1.0, 1.0),
            TextScroll::back_and_forth(f32::NAN, 1.0),
            TextScroll::looping(f32::INFINITY, 0.0, 2),
        ] {
            assert_eq!(offset_of(&scroll, 3.0), 0);
        }
        assert_eq!(
            TextScroll::back_and_forth(2.0, -0.5),
            TextScroll::back_and_forth(2.0, 0.0)
        );
    }

    #[test]
    fn an_invalid_time_gives_zero() {
        let back = TextScroll::back_and_forth(2.0, 0.0);
        let looping = TextScroll::looping(2.0, 0.0, 2);
        for seconds in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -1.0] {
            assert_eq!(offset_of(&back, seconds), 0);
            assert_eq!(offset_of(&looping, seconds), 0);
        }
    }

    #[test]
    fn text_that_fits_never_scrolls() {
        let back = TextScroll::back_and_forth(2.0, 0.0);
        let looping = TextScroll::looping(2.0, 0.0, 2);
        assert_eq!(back.offset_cells(4, 4, 3.0), 0);
        assert_eq!(looping.offset_cells(4, 4, 3.0), 0);
        assert_eq!(looping.offset_cells(0, 0, 3.0), 0);
    }

    #[test]
    fn back_and_forth_follows_each_phase() {
        let scroll = TextScroll::back_and_forth(2.0, 1.0);
        // Overflow 6, travel 3 s, cycle 8 s.
        let expected = [
            (0.5, 0),
            (1.0, 0),
            (1.5, 1),
            (2.0, 2),
            (3.9, 5),
            (4.0, 6),
            (4.9, 6),
            (5.0, 6),
            (5.5, 5),
            (7.9, 1),
            (8.0, 0),
            (8.5, 0),
            (10.0, 2),
        ];
        for (seconds, offset) in expected {
            assert_eq!(offset_of(&scroll, seconds), offset, "at {seconds}");
        }
    }

    #[test]
    fn back_and_forth_without_a_pause_turns_at_once() {
        let scroll = TextScroll::back_and_forth(2.0, 0.0);
        assert_eq!(offset_of(&scroll, 0.0), 0);
        assert_eq!(offset_of(&scroll, 3.0), 6);
        assert_eq!(offset_of(&scroll, 4.0), 4);
        assert_eq!(offset_of(&scroll, 6.0), 0);
    }

    #[test]
    fn a_loop_follows_pause_travel_and_wrap() {
        let scroll = TextScroll::looping(2.0, 1.0, 2);
        // Strip 12 cells, lap 1 s pause plus 6 s travel.
        let expected = [
            (0.5, 0),
            (1.0, 0),
            (1.5, 1),
            (3.0, 4),
            (6.9, 11),
            (7.0, 0),
            (8.5, 1),
        ];
        for (seconds, offset) in expected {
            assert_eq!(offset_of(&scroll, seconds), offset, "at {seconds}");
        }
    }

    #[test]
    fn a_loop_with_no_gap_stays_below_the_text_length() {
        let scroll = TextScroll::looping(100.0, 0.0, 0);
        assert_eq!(offset_of(&scroll, 0.099), 9);
        assert_eq!(offset_of(&scroll, 0.1), 0);
    }

    #[test]
    fn a_loop_with_a_huge_gap_does_not_overflow() {
        let scroll = TextScroll::looping(1000.0, 0.0, u32::MAX);
        assert_eq!(offset_of(&scroll, 1_000_000.0), 1_000_000_000);
        let strip = 10 + u64::from(u32::MAX);
        for seconds in [0.0, 1.0, 3e6, 1e9, f32::MAX] {
            let offset = offset_of(&scroll, seconds);
            assert!((offset as u64) < strip, "offset {offset} at {seconds}");
        }
    }

    fn first_start_column(text: &str, rules: &WrapRules) -> Option<i32> {
        laid_out(text, rules).line(0).map(|line| line.start_column)
    }

    #[test]
    fn lines_start_left_centered_or_right_aligned_in_cells() {
        let rules = WrapRules::width(10);
        assert_eq!(first_start_column("abc", &rules), Some(0));
        let centered = rules.clone().aligned(TextAlignment::Center);
        // Seven spare cells round down to three.
        assert_eq!(first_start_column("abc", &centered), Some(3));
        let right = rules.aligned(TextAlignment::Right);
        assert_eq!(first_start_column("abc", &right), Some(7));
    }

    #[test]
    fn each_wrapped_line_aligns_on_its_own() {
        let rules = WrapRules::width(5).aligned(TextAlignment::Right);
        let layout = laid_out("abcd e", &rules);
        let columns: Vec<i32> = layout.lines().map(|line| line.start_column).collect();
        assert_eq!(columns, vec![1, 4]);
    }

    #[test]
    fn wide_characters_count_two_cells_when_aligning() {
        let rules = WrapRules::width(10).with_wide_characters(WideCharacters::TwoCells);
        let centered = rules.clone().aligned(TextAlignment::Center);
        assert_eq!(first_start_column("中文", &centered), Some(3));
        assert_eq!(
            first_start_column("中文", &rules.aligned(TextAlignment::Right)),
            Some(6)
        );
        let one_cell = WrapRules::width(10).aligned(TextAlignment::Right);
        assert_eq!(first_start_column("中文", &one_cell), Some(8));
    }

    #[test]
    fn an_indent_shrinks_the_area_the_text_is_aligned_in() {
        let indented = WrapRules::width(10).with_first_line_indent(2);
        let centered = indented.clone().aligned(TextAlignment::Center);
        // The area is columns 2 to 9: eight cells, five spare, two before the text.
        assert_eq!(first_start_column("abc", &centered), Some(4));
        let right = indented.aligned(TextAlignment::Right);
        assert_eq!(first_start_column("abc", &right), Some(7));
    }

    #[test]
    fn a_truncated_last_line_aligns_with_its_ellipsis() {
        let rules = WrapRules::width(8)
            .with_maximum_lines(1)
            .aligned(TextAlignment::Right);
        let layout = laid_out("abcdefghijkl", &rules);
        assert!(layout.is_truncated());
        // Seven letters and the ellipsis fill the eight cells.
        assert_eq!(layout.line(0).map(|line| line.start_column), Some(0));
    }

    #[test]
    fn rules_without_a_width_do_not_align() {
        let rules = WrapRules::fill().aligned(TextAlignment::Center);
        assert_eq!(first_start_column("abc", &rules), Some(0));
        let mut layout = WrapLayout::default();
        let grid = crate::terminal::TerminalGrid::new(9, 1, crate::terminal::Cell::default());
        layout.lay_out_for(&grid, "abc", &rules);
        assert_eq!(layout.line(0).map(|line| line.start_column), Some(3));
    }

    #[test]
    fn carets_follow_the_aligned_line() {
        let rules = WrapRules::width(10).aligned(TextAlignment::Center);
        let layout = laid_out("abc", &rules);
        assert_eq!(layout.column_of_index(0, WrapAffinity::default()), Some(3));
        assert_eq!(layout.column_of_index(3, WrapAffinity::default()), Some(6));
        assert_eq!(layout.index_at(0, 4), Some(1));
    }

    #[test]
    fn the_alignment_is_saved_with_the_rules() {
        let mut app = App::new();
        app.register_type::<WrapRules>()
            .register_type::<TextAlignment>();
        let saved = WrapRules::width(6).aligned(TextAlignment::Right);
        let loaded = crate::terminal::wrapped_text::reflect_round_trip(&app, &saved);
        assert_eq!(loaded.alignment(), TextAlignment::Right);
        assert_eq!(loaded, saved);
        let mut changed = loaded;
        changed.set_alignment(TextAlignment::Left);
        assert_eq!(changed.alignment(), TextAlignment::Left);
    }
}
