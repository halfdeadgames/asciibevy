//! Drawing helpers for grids: filled and dimmed rectangles, and box-drawing lines that merge
//! into proper junctions.
//!
//! Import [`DrawTarget`] and call the helpers on a [`GridCanvas`] or on a spawned grid's
//! [`GridWriter`](super::GridWriter) item. Writer edits keep their changed-cell tracking.
//!
//! Every box-drawing glyph is modeled as four arms (up, down, left, right), each empty, light,
//! double, or heavy. A line drawn over a cell merges its arms into the arms already there, and the
//! result is encoded back to a glyph, so crossing lines turn into `┼`, `├`, `╫`, and so on.
//! Junctions that Unicode lacks (double mixed with heavy, and single mixed with double on one
//! axis) use the Saiksistt fonts' custom glyphs in the Private Use Area. README.md lists every
//! glyph these helpers draw, the custom junction formula, and all of its code points, for anyone
//! restyling a font.

use std::{
    ops::Range,
    sync::atomic::{AtomicBool, Ordering},
};

use bevy::{
    color::{LinearRgba, Mix, Srgba},
    prelude::*,
};

use super::{
    cell_style::{CellEffectId, CellWidth, WideCharacters},
    color::{CellColorPart, GradientDirection, OklabGradient},
    grid::{Cell, GridCanvas, GridError, GridWriterItem, TerminalGrid},
    line::{LineSteps, line_cells},
    paint::CellPaint,
    shadow::CellSizeMismatch,
    shape::{CellShape, ShapeFill, shape_cells_within},
    text_layout::{
        DEFAULT_ELLIPSIS, HYPHEN, TextLine, TextScroll, WrapLayout, WrapRules,
        is_zero_cell_character,
    },
    text_markup::StyledText,
    text_paint::{PlacedCharacter, TextPaint, number_placements},
};

/// A rectangle of cells with its top-left corner at `x`, `y`.
///
/// The corner may lie left of or above a grid (negative values). Parts outside a grid are clipped
/// when drawing, so any position and size is allowed, up to the full `i32` range for the corner
/// and `u32::MAX` for the size.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellRectangle {
    /// Column of the left edge.
    pub x: i32,
    /// Row of the top edge.
    pub y: i32,
    /// Width in cells.
    pub width: u32,
    /// Height in cells.
    pub height: u32,
}

impl CellRectangle {
    /// Whether the rectangle has no cells: its width or its height is 0.
    ///
    /// ```ignore
    /// assert!(CellRectangle::new(3, 4, 0, 5).is_empty());
    /// ```
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.width == 0 || self.height == 0
    }

    /// Creates a rectangle from its top-left corner and size.
    pub const fn new(x: i32, y: i32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// The column of the rightmost cell, one left of `x` for a width of 0. Computed in `i64`, so
    /// it never overflows.
    pub(super) fn last_column(self) -> i64 {
        i64::from(self.x) + i64::from(self.width) - 1
    }

    /// The row of the bottom cell, one above `y` for a height of 0.
    pub(super) fn last_row(self) -> i64 {
        i64::from(self.y) + i64::from(self.height) - 1
    }

    /// The rectangle with the given inclusive edges. Edges beyond the `i32` range are clamped, and
    /// the size saturates at `u32::MAX`. A last edge before the first gives size 0.
    pub(super) fn from_inclusive_edges(
        first_column: i64,
        first_row: i64,
        last_column: i64,
        last_row: i64,
    ) -> Self {
        let (x, width) = span_between(first_column, last_column);
        let (y, height) = span_between(first_row, last_row);
        Self::new(x, y, width, height)
    }

    /// Creates a rectangle from its top-left corner and its size in cells.
    #[must_use]
    pub const fn from_position_and_size(position: IVec2, size: UVec2) -> Self {
        Self::new(position.x, position.y, size.x, size.y)
    }

    /// The column of the left edge (the same as `x`).
    #[must_use]
    pub const fn left(self) -> i32 {
        self.x
    }

    /// The row of the top edge (the same as `y`).
    #[must_use]
    pub const fn top(self) -> i32 {
        self.y
    }

    /// The column of the rightmost cell, inclusive: `x + width - 1`. At width 0 it is one left of
    /// [`left`](Self::left), so the rectangle has no columns. Values beyond the `i32` range are
    /// clamped, so this never overflows.
    #[must_use]
    pub fn right(self) -> i32 {
        clamp_to_i32(self.last_column())
    }

    /// The row of the bottom cell, inclusive: `y + height - 1`. At height 0 it is one above
    /// [`top`](Self::top), so the rectangle has no rows. Values beyond the `i32` range are
    /// clamped, so this never overflows.
    #[must_use]
    pub fn bottom(self) -> i32 {
        clamp_to_i32(self.last_row())
    }

    /// The cell at the middle: `x + width / 2` and `y + height / 2`, clamped to the `i32` range.
    /// For an even width or height there are two middle cells, and this picks the right (or
    /// lower) one.
    #[must_use]
    pub fn center(self) -> IVec2 {
        IVec2::new(
            clamp_to_i32(i64::from(self.x) + i64::from(self.width / 2)),
            clamp_to_i32(i64::from(self.y) + i64::from(self.height / 2)),
        )
    }

    /// The top-left corner: the column of the left edge and the row of the top edge.
    #[must_use]
    pub const fn position(self) -> IVec2 {
        IVec2::new(self.x, self.y)
    }

    /// The width and height in cells.
    #[must_use]
    pub const fn size(self) -> UVec2 {
        UVec2::new(self.width, self.height)
    }

    /// The rectangle shrunk by `cells` on all four sides: the corner moves in by `cells` (it stops
    /// at `i32::MAX`), and the width and height each lose twice `cells`, down to 0 at the least.
    /// When the result is empty (a width or height of 0), its corner is not meaningful and it
    /// contains no cells.
    #[must_use]
    pub fn inset(self, cells: u32) -> Self {
        Self::new(
            clamp_to_i32(i64::from(self.x) + i64::from(cells)),
            clamp_to_i32(i64::from(self.y) + i64::from(cells)),
            self.width.saturating_sub(cells.saturating_mul(2)),
            self.height.saturating_sub(cells.saturating_mul(2)),
        )
    }

    /// Whether the cell at `position` lies inside the rectangle. A rectangle with a width or height
    /// of 0 contains nothing.
    #[must_use]
    pub fn contains(self, position: IVec2) -> bool {
        self.width > 0
            && self.height > 0
            && (i64::from(self.x)..=self.last_column()).contains(&i64::from(position.x))
            && (i64::from(self.y)..=self.last_row()).contains(&i64::from(position.y))
    }

    /// Splits into a left and a right rectangle side by side. The left one gets `left_width`
    /// columns, or all of them when the width is smaller; the right one gets the rest. Both keep the
    /// same top row and height.
    #[must_use]
    pub fn split_columns(self, left_width: u32) -> (Self, Self) {
        let left = left_width.min(self.width);
        (
            Self::new(self.x, self.y, left, self.height),
            Self::new(
                clamp_to_i32(i64::from(self.x) + i64::from(left)),
                self.y,
                self.width - left,
                self.height,
            ),
        )
    }

    /// Splits into a top and a bottom rectangle. The top one gets `top_height` rows, or all of them
    /// when the height is smaller; the bottom one gets the rest. Both keep the same left column and
    /// width.
    #[must_use]
    pub fn split_rows(self, top_height: u32) -> (Self, Self) {
        let top = top_height.min(self.height);
        (
            Self::new(self.x, self.y, self.width, top),
            Self::new(
                self.x,
                clamp_to_i32(i64::from(self.y) + i64::from(top)),
                self.width,
                self.height - top,
            ),
        )
    }

    /// The smallest rectangle that has both `first` and `second` as cells, given in any order.
    /// The size stops at `u32::MAX`.
    #[must_use]
    pub fn from_corners(first: IVec2, second: IVec2) -> Self {
        let low = first.min(second);
        let high = first.max(second);
        Self::from_inclusive_edges(
            i64::from(low.x),
            i64::from(low.y),
            i64::from(high.x),
            i64::from(high.y),
        )
    }

    /// The row `index` of the rectangle, counting from 0 at the top, as a rectangle one row tall
    /// with the same left column and width. An `index` at or past the height gives a rectangle of
    /// height 0 at that row, so it contains no cell.
    #[must_use]
    pub fn row(self, index: usize) -> Self {
        // An index beyond i64 only matters as "far away", and the sum is clamped anyway.
        let offset = i64::try_from(index).unwrap_or(i64::MAX);
        let row_y = i64::from(self.y).saturating_add(offset);
        let height = u32::from(offset < i64::from(self.height) && row_y <= i64::from(i32::MAX));
        Self::new(self.x, clamp_to_i32(row_y), self.width, height)
    }

    /// The index of the row that `position` is in, counting from 0 at the top, or `None` when the
    /// cell is outside the rectangle.
    #[must_use]
    pub fn row_of(self, position: IVec2) -> Option<usize> {
        if !self.contains(position) {
            return None;
        }
        usize::try_from(i64::from(position.y) - i64::from(self.y)).ok()
    }

    /// The rectangle moved by `by` cells: a positive `x` moves it right, a positive `y` down. The
    /// size stays, and the corner stops at the `i32` limits.
    #[must_use]
    pub fn shifted(self, by: IVec2) -> Self {
        Self::new(
            clamp_to_i32(i64::from(self.x) + i64::from(by.x)),
            clamp_to_i32(i64::from(self.y) + i64::from(by.y)),
            self.width,
            self.height,
        )
    }

    /// The rectangle grown by `cells` on all four sides, the opposite of [`inset`](Self::inset):
    /// the corner moves out by `cells` (it stops at the `i32` limits), and the width and height
    /// each gain twice `cells` (they stop at `u32::MAX`).
    #[must_use]
    pub fn outset(self, cells: u32) -> Self {
        Self::new(
            clamp_to_i32(i64::from(self.x) - i64::from(cells)),
            clamp_to_i32(i64::from(self.y) - i64::from(cells)),
            self.width.saturating_add(cells.saturating_mul(2)),
            self.height.saturating_add(cells.saturating_mul(2)),
        )
    }

    /// The same area counted in finer cells: the corner and the size are multiplied by how many
    /// `fine_cell_size` cells fit in one `main_cell_size` cell, separately for x and y. A 3 by 2
    /// rectangle at 4, 5 in 16 by 16 pixel cells becomes a 6 by 4 rectangle at 8, 10 in 8 by 8
    /// pixel cells. The sizes can be in any common unit, such as pixels. Corners and sizes stop
    /// at the `i32` and `u32` limits.
    ///
    /// # Errors
    /// Returns [`CellSizeMismatch`] when a size is 0 in either axis, or when the main cell is not
    /// a whole multiple of the fine cell in either axis.
    pub fn in_finer_cells(
        self,
        main_cell_size: UVec2,
        fine_cell_size: UVec2,
    ) -> Result<Self, CellSizeMismatch> {
        let has_zero = main_cell_size.min_element() == 0 || fine_cell_size.min_element() == 0;
        if has_zero
            || !main_cell_size.x.is_multiple_of(fine_cell_size.x)
            || !main_cell_size.y.is_multiple_of(fine_cell_size.y)
        {
            return Err(CellSizeMismatch::new(main_cell_size, fine_cell_size));
        }
        let scale = main_cell_size / fine_cell_size;
        Ok(Self::new(
            clamp_to_i32(i64::from(self.x) * i64::from(scale.x)),
            clamp_to_i32(i64::from(self.y) * i64::from(scale.y)),
            self.width.saturating_mul(scale.x),
            self.height.saturating_mul(scale.y),
        ))
    }
}

/// The start and length of the cells from `first` to `last`, both included.
fn span_between(first: i64, last: i64) -> (i32, u32) {
    let first = first.clamp(i64::from(i32::MIN), i64::from(i32::MAX));
    let last = last.clamp(i64::from(i32::MIN), i64::from(i32::MAX));
    (clamp_to_i32(first), clamp_to_u32(last - first + 1))
}

pub(super) fn clamp_to_i32(value: i64) -> i32 {
    value.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

fn clamp_to_u32(value: i64) -> u32 {
    value.clamp(0, i64::from(u32::MAX)) as u32
}

/// The grid coordinates in `first..end` that lie on a grid `limit` cells long. Empty when none do.
fn visible_range(first: i64, end: i64, limit: u32) -> Range<u32> {
    clamp_to_u32(first)..clamp_to_u32(end.min(i64::from(limit)))
}

/// `position` as a grid coordinate, or `None` when it lies outside a grid `limit` cells long.
fn position_on_grid(position: i64, limit: u32) -> Option<u32> {
    u32::try_from(position)
        .ok()
        .filter(|&inside| inside < limit)
}

/// The look of a drawn line.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineStyle {
    /// Thin line: `─ │ ┌`.
    Single,
    /// Two parallel lines: `═ ║ ╔`.
    Double,
    /// Thick line: `━ ┃ ┏`.
    Heavy,
    /// Thin line whose corners are round: `╭ ╮ ╰ ╯`.
    Rounded,
}

impl LineStyle {
    fn weight(self) -> ArmWeight {
        match self {
            Self::Single | Self::Rounded => Light,
            Self::Double => Double,
            Self::Heavy => Heavy,
        }
    }
}

/// The way a bar from [`DrawTarget::draw_bar`] fills up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarDirection {
    /// Starts at the left edge and grows right.
    LeftToRight,
    /// Starts at the right edge and grows left.
    RightToLeft,
    /// Starts at the bottom edge and grows up.
    BottomToTop,
    /// Starts at the top edge and grows down.
    TopToBottom,
}

impl BarDirection {
    fn is_horizontal(self) -> bool {
        matches!(self, Self::LeftToRight | Self::RightToLeft)
    }
}

/// The private supertrait of `DrawTarget` and `HasWideCharacters`. Only the grid types the library
/// owns implement it, which keeps callers from implementing those traits for their own types.
pub(super) mod sealed {
    /// Implemented for `GridCanvas`, `GridWriterItem`, `MapViewWriterItem`, and `TerminalGrid`, and
    /// for nothing else.
    pub trait Sealed {}
}

impl sealed::Sealed for GridCanvas {}

impl sealed::Sealed for GridWriterItem<'_, '_> {}

impl sealed::Sealed for TerminalGrid {}

/// Something that knows whether wide characters take two cells: a [`TerminalGrid`], a
/// [`GridCanvas`], or the item of a [`GridWriter`](super::GridWriter) or
/// [`MapViewWriter`](super::MapViewWriter) query. Every [`DrawTarget`] is one.
///
/// Its use is [`WrapLayout::lay_out_for`], which lays text out the way that grid draws it, so caret
/// and click math matches the cells. You do not need to import this trait to call that method.
/// The trait is sealed, so callers cannot implement it.
pub trait HasWideCharacters: sealed::Sealed {
    /// Whether wide characters take two cells on this grid.
    fn wide_characters(&self) -> WideCharacters;

    /// The width in cells that fill rules use in [`WrapLayout::lay_out_for`], or `None` for a
    /// source without a width (no limit then). Every grid type here has one.
    fn fill_width(&self) -> Option<u32> {
        None
    }
}

impl HasWideCharacters for TerminalGrid {
    fn wide_characters(&self) -> WideCharacters {
        TerminalGrid::wide_characters(self)
    }

    fn fill_width(&self) -> Option<u32> {
        Some(TerminalGrid::width(self))
    }
}

impl HasWideCharacters for GridCanvas {
    fn wide_characters(&self) -> WideCharacters {
        GridCanvas::wide_characters(self)
    }

    fn fill_width(&self) -> Option<u32> {
        Some(GridCanvas::width(self))
    }
}

impl HasWideCharacters for GridWriterItem<'_, '_> {
    fn wide_characters(&self) -> WideCharacters {
        GridWriterItem::wide_characters(self)
    }

    fn fill_width(&self) -> Option<u32> {
        Some(GridWriterItem::width(self))
    }
}

/// A grid that cells can be read from and written to, plus drawing helpers built on that.
///
/// Implemented for exactly three types: [`GridCanvas`], [`GridWriterItem`](super::GridWriterItem)
/// (the item of [`GridWriter`](super::GridWriter) queries), and
/// [`MapViewWriterItem`](super::MapViewWriterItem) (the item of
/// [`MapViewWriter`](super::MapViewWriter) queries). The trait is sealed, so callers cannot add
/// their own implementors; write helpers that take `&mut impl DrawTarget` and they work on all
/// three.
///
/// The drawing methods take signed positions, clip at all four grid edges, and never panic for any
/// position or size. Positions off the grid are skipped silently; use
/// [`set_checked`](Self::set_checked) when a write must be known to land (see the "Errors" section
/// of the crate docs).
pub trait DrawTarget: sealed::Sealed + HasWideCharacters {
    /// Width in cells.
    fn width(&self) -> u32;

    /// Height in cells.
    fn height(&self) -> u32;

    /// The cell at `position` (x counts left to right, y top to bottom, both from 0), or `None`
    /// outside the grid, including at negative positions.
    fn get(&self, position: IVec2) -> Option<&Cell>;

    /// Replaces the cell at `position`. Returns `false` and changes nothing outside the grid.
    fn set(&mut self, position: IVec2, cell: Cell) -> bool;

    /// Changes the cell at `position` with `change`, which gets the current cell and returns the
    /// new one, so one part (the foreground, say) changes and the rest stays. Returns `false` and
    /// changes nothing outside the grid, like [`set`](Self::set).
    ///
    /// ```ignore
    /// target.update(position, |cell| cell.with_foreground(RED));
    /// ```
    ///
    /// On a grid with [`WideCharacters::TwoCells`](super::WideCharacters::TwoCells), either half of
    /// a wide pair gives `change` the lead cell (the whole character), and the result applies to
    /// both halves: the continuation takes its colors, style, and effect. A result with a narrow
    /// glyph breaks the pair, as [`set`](Self::set) of that glyph at the lead would: the other
    /// half is blanked and keeps its own colors, style, and effect.
    fn update(&mut self, position: IVec2, change: impl FnOnce(Cell) -> Cell) -> bool;

    /// Like [`update`](Self::update), but reports a position outside the grid as an error.
    ///
    /// # Errors
    /// Returns [`GridError::OutsideGrid`] with the grid size when `position` is off the grid.
    fn update_checked(
        &mut self,
        position: IVec2,
        change: impl FnOnce(Cell) -> Cell,
    ) -> Result<(), GridError> {
        if self.update(position, change) {
            Ok(())
        } else {
            Err(GridError::outside(position, self.width(), self.height()))
        }
    }

    /// Puts `effect` on the cell at `position`, or removes the effect with `None`, keeping the
    /// glyph, colors, and style. Returns `false` outside the grid, like [`set`](Self::set).
    ///
    /// ```ignore
    /// target.set_effect(position, Some(glow));
    /// ```
    fn set_effect(&mut self, position: IVec2, effect: Option<CellEffectId>) -> bool {
        self.update(position, |cell| match effect {
            Some(effect) => cell.with_effect(effect),
            None => cell.without_effect(),
        })
    }

    /// Puts `effect` on every cell of `shape` that lies inside the grid, or removes the effect
    /// from them with `None`, keeping glyphs, colors, and styles. Parts of the shape outside the
    /// grid are skipped, and only the part of the shape's bounds that overlaps the grid is
    /// visited. On a grid with wide pairs, a shape that covers one half of a pair puts the effect
    /// on both halves.
    ///
    /// ```ignore
    /// target.fill_effect(CenteredShape::circle(player, 4.0), Some(glow));
    /// ```
    fn fill_effect<S: CellShape>(&mut self, shape: S, effect: Option<CellEffectId>) {
        let cells = shape_cells_within(shape, ShapeFill::Filled, self.width(), self.height());
        for position in cells {
            self.set_effect(position, effect);
        }
    }

    /// How many cells `text` takes on this grid: one per character, or two for each wide character
    /// when [`wide_characters`](HasWideCharacters::wide_characters) is
    /// [`WideCharacters::TwoCells`]. The text writers use the same setting to count columns, so
    /// wrapped and one-line text lands on the right cells without the caller setting it again (see
    /// [`WrapRules::with_wide_characters`]). Use it to
    /// size or center text:
    ///
    /// ```ignore
    /// let title = "你好, world";
    /// let x = (grid.width().saturating_sub(grid.text_width_cells(title)) / 2) as i32;
    /// grid.write_text(IVec2::new(x, 0), title, paint);
    /// ```
    fn text_width_cells(&self, text: &str) -> u32 {
        u32::try_from(self.wide_characters().text_cells(text)).unwrap_or(u32::MAX)
    }

    /// Like [`set`](Self::set), but reports a position outside the grid as an error, for callers
    /// that need to know whether the position was on the grid. `Ok` means the position was on
    /// the grid; writing a cell identical to the one already there is also `Ok`, though it changes
    /// nothing. The drawing methods below skip off-grid positions silently; see the "Errors"
    /// section of the crate docs.
    ///
    /// # Errors
    /// Returns [`GridError::OutsideGrid`] with the grid size when `position` is off the grid.
    fn set_checked(&mut self, position: IVec2, cell: Cell) -> Result<(), GridError> {
        if self.set(position, cell) {
            Ok(())
        } else {
            Err(GridError::outside(position, self.width(), self.height()))
        }
    }

    /// Writes `glyph` into every cell of `rectangle`, colored by `paint`. A color the paint does
    /// not set stays as it was in each cell. Parts outside the grid, including parts left of or
    /// above it, are skipped.
    fn fill_rectangle(&mut self, rectangle: CellRectangle, glyph: char, paint: CellPaint) {
        for position in visible_cells(rectangle, self.width(), self.height()) {
            if let Some(existing) = self.get(position).copied() {
                self.set(position, paint.apply(existing, Some(glyph)));
            }
        }
    }

    /// Darkens the colors of every cell in `rectangle`, keeping glyphs and alpha.
    ///
    /// Foreground and background are mixed toward black in linear RGB (`LinearRgba`), so the
    /// result is a physically even fade. `amount` is clamped to `0.0..=1.0`: 0.0 changes nothing,
    /// 1.0 gives black. Parts outside the grid (on any side) are skipped. `Srgba` and `LinearRgba` colors keep
    /// their variant, other variants become `LinearRgba`, and a color that does not change is
    /// left exactly as it was.
    fn dim_rectangle(&mut self, rectangle: CellRectangle, amount: f32) {
        let amount = clamp_dim_amount(amount);
        if amount <= 0.0 {
            return;
        }
        for position in visible_cells(rectangle, self.width(), self.height()) {
            if let Some(cell) = self.get(position).copied() {
                // Setting a lead that keeps its pair already dimmed the continuation; dimming it
                // again would darken that half twice. A continuation whose lead lies left of the
                // rectangle is not covered that way, so it is dimmed here.
                let lead_was_dimmed = cell.width() == CellWidth::WideContinuation
                    && position.x > rectangle.x
                    && self
                        .get(position - IVec2::X)
                        .is_some_and(|lead| lead.width() == CellWidth::WideLead);
                if !lead_was_dimmed {
                    self.set(position, dim_cell(cell, amount));
                }
            }
        }
    }

    /// Draws a bar that fills `rectangle` up to `fill`, in steps of one eighth of a cell.
    ///
    /// `fill` is a fraction: below 0.0 and NaN count as 0.0, above 1.0 counts as 1.0. The bar is
    /// as long as the rectangle is wide (horizontal directions) or tall (vertical directions),
    /// and every row or column across its thickness gets the same cells. Any `fill` above 0.0
    /// shows at least one eighth, and the bar is completely full only when `fill` is 1.0 or more.
    /// Filled parts use `filled` and the rest uses `empty`. Parts outside the grid (on any side)
    /// are skipped, and a rectangle with width or height 0 draws nothing. Each cell's fill is
    /// worked out along the whole bar, so a bar that starts left of or above the grid shows the
    /// same cells (including the partial one) as it would unclipped.
    fn draw_bar(
        &mut self,
        rectangle: CellRectangle,
        direction: BarDirection,
        fill: f32,
        filled: Color,
        empty: Color,
    ) {
        let length = if direction.is_horizontal() {
            rectangle.width
        } else {
            rectangle.height
        };
        let filled_total = filled_eighths(fill, u64::from(length) * EIGHTHS_PER_CELL);
        for position in visible_cells(rectangle, self.width(), self.height()) {
            let distance = position_along_bar(rectangle, direction, position);
            let eighths = eighths_in_cell(filled_total, distance);
            self.set(position, bar_cell(direction, eighths, filled, empty));
        }
    }

    /// Draws a straight line of `glyph` from `start` to `end`, both included, colored by `paint`
    /// (a color the paint does not set stays as it was in each cell).
    ///
    /// `steps` picks 8-connected or 4-connected lines, see [`LineSteps`]. The cells are exactly
    /// those of [`line_cells`], and the line looks the same drawn in either direction. The glyph
    /// replaces what was there (no box-glyph merging). Either endpoint may lie outside the grid on
    /// any side. Only the cells inside the grid are drawn, and the walk jumps straight to the
    /// first of them and ends after the last, so the cost is proportional to the visible part
    /// plus a logarithmic search, whatever the endpoints are.
    fn draw_line(
        &mut self,
        start: IVec2,
        end: IVec2,
        steps: LineSteps,
        glyph: char,
        paint: CellPaint,
    ) {
        let mut cells = line_cells(start, end, steps);
        cells.skip_to_inside(self.width(), self.height());
        for position in cells {
            if let Some(existing) = self.get(position).copied() {
                self.set(position, paint.apply(existing, Some(glyph)));
            }
        }
    }

    /// Draws `shape` with `glyph` colored by `paint`, solid or as a ring depending on `fill`. A
    /// color the paint does not set stays as it was in each cell.
    ///
    /// The cells are those of `shape_cells`. The glyph replaces what was there (no box-glyph
    /// merging); colors the paint does not set stay.
    /// Only the part of the shape's [`bounds`](CellShape::bounds) that overlaps the grid is
    /// visited, so a huge or infinite radius costs no more than the grid's size.
    fn draw_shape<S: CellShape>(
        &mut self,
        shape: S,
        fill: ShapeFill,
        glyph: char,
        paint: CellPaint,
    ) {
        for position in shape_cells_within(shape, fill, self.width(), self.height()) {
            if let Some(existing) = self.get(position).copied() {
                self.set(position, paint.apply(existing, Some(glyph)));
            }
        }
    }

    /// Draws a horizontal line of `length` cells starting at `start` and going right.
    ///
    /// Merges into box-drawing glyphs already in the cells, and replaces anything else. `paint`
    /// colors the cells; a color it does not set stays as it was.
    ///
    /// A line that runs past the right edge is cut off like a window: its last visible cell is
    /// drawn as an interior cell with a full arm toward the edge, not as a line end. A line that
    /// starts left of the grid is cut the same way: its first visible cell is an interior cell
    /// with a full arm toward the left edge. A line above or below the grid draws nothing.
    fn draw_horizontal_line(
        &mut self,
        start: IVec2,
        length: u32,
        style: LineStyle,
        paint: CellPaint,
    ) {
        draw_line_on(
            self,
            start.x,
            start.y,
            length,
            Axis::Horizontal,
            LinePaint { style, paint },
        );
    }

    /// Draws a vertical line of `length` cells starting at `start` and going down.
    ///
    /// Merges into box-drawing glyphs already in the cells, and replaces anything else. `paint`
    /// colors the cells; a color it does not set stays as it was.
    ///
    /// A line that runs past the bottom edge is cut off like a window: its last visible cell is
    /// drawn as an interior cell with a full arm toward the edge, not as a line end. A line that
    /// starts above the grid is cut the same way: its first visible cell is an interior cell with
    /// a full arm toward the top edge. A line left or right of the grid draws nothing.
    fn draw_vertical_line(
        &mut self,
        start: IVec2,
        length: u32,
        style: LineStyle,
        paint: CellPaint,
    ) {
        draw_line_on(
            self,
            start.x,
            start.y,
            length,
            Axis::Vertical,
            LinePaint { style, paint },
        );
    }

    /// Draws the outline of `rectangle`, leaving its interior untouched. `paint` colors the
    /// outline cells; a color it does not set stays as it was in each cell, so
    /// `CellPaint::foreground(color)` keeps the background under the frame.
    ///
    /// A rectangle of height 1 draws a horizontal line, of width 1 a vertical line, and a
    /// rectangle with width or height 0 draws nothing. Lines already in the cells merge into
    /// junctions.
    ///
    /// A box that extends past any edge of the grid is cut off like a window: corners outside the
    /// grid are not drawn, and the visible cell along a clipped side nearest the cut is drawn as a
    /// straight interior piece with a full arm toward the edge.
    fn draw_box(&mut self, rectangle: CellRectangle, style: LineStyle, paint: CellPaint) {
        let line_paint = LinePaint { style, paint };
        draw_box_on(self, rectangle, line_paint, line_paint);
    }

    /// Draws the outline of `rectangle` with `top_and_bottom_style` on the top and bottom edges
    /// and `side_style` on the left and right sides, leaving its interior untouched.
    ///
    /// Each corner joins a horizontal arm of the top and bottom weight with a vertical arm of the
    /// side weight, using the custom junction glyphs where Unicode has none. Corners are round
    /// only when both styles are [`LineStyle::Rounded`]; otherwise a rounded style counts as
    /// [`LineStyle::Single`].
    ///
    /// Clipping, rectangles of width or height 0 or 1, and merging with lines already in the
    /// cells work as in [`draw_box`](Self::draw_box). A rectangle of height 1 draws a horizontal
    /// line in the top and bottom style, and one of width 1 a vertical line in the side style.
    fn draw_box_with_side_styles(
        &mut self,
        rectangle: CellRectangle,
        top_and_bottom_style: LineStyle,
        side_style: LineStyle,
        paint: CellPaint,
    ) {
        let top_and_bottom_paint = LinePaint {
            style: top_and_bottom_style,
            paint,
        };
        let side_paint = LinePaint {
            style: side_style,
            ..top_and_bottom_paint
        };
        draw_box_on(self, rectangle, top_and_bottom_paint, side_paint);
    }

    /// Draws the outline of `rectangle` like [`draw_box`](Self::draw_box) and writes `title` into
    /// its top edge, centered between the corners.
    ///
    /// `outline_paint` colors the outline and `title_paint` the title (and the cells of the
    /// title's window, which a paint with a background fills). A title wider than the edge between the
    /// corners is cut with the ellipsis, so it never covers a corner. Wide characters count by
    /// this target's [`WideCharacters`] setting. A rectangle narrower than 3 cells or shorter than
    /// 2 rows has no room for a title and draws like `draw_box`. Put spaces around the title for
    /// breathing room, as in `" Files "`.
    ///
    /// ```ignore
    /// let frame = CellRectangle::new(0, 0, 30, 20);
    /// grid.draw_titled_box(frame, LineStyle::Double, outline, " Files ", highlighted_title);
    /// ```
    fn draw_titled_box(
        &mut self,
        rectangle: CellRectangle,
        style: LineStyle,
        outline_paint: CellPaint,
        title: &str,
        title_paint: CellPaint,
    ) {
        self.draw_box(rectangle, style, outline_paint);
        if rectangle.width < 3 || rectangle.height < 2 {
            return;
        }
        let edge_cells = rectangle.width - 2;
        let window_cells = self.text_width_cells(title).min(edge_cells);
        if window_cells == 0 {
            return;
        }
        let first_column = i64::from(rectangle.x) + 1 + i64::from((edge_cells - window_cells) / 2);
        let window = TextLine::new(
            IVec2::new(i32::try_from(first_column).unwrap_or(i32::MAX), rectangle.y),
            window_cells,
        );
        self.write_truncated_text(window, title, title_paint);
    }

    /// Sets every cell of the grid to `fill`.
    fn clear(&mut self, fill: Cell) {
        for y in 0..self.height() {
            for x in 0..self.width() {
                self.set(cell_position(x, y), fill);
            }
        }
    }

    /// Sets every cell of row `row` (counted from 0 at the top) to `fill`, as
    /// [`clear`](Self::clear) does for the whole grid. A row outside the grid does nothing.
    ///
    /// Use it to rewrite a status line, so no old characters stay behind a shorter text:
    ///
    /// ```ignore
    /// target.clear_row(0, Cell::new(' '));
    /// target.write_text(IVec2::new(0, 0), "HP 7", paint);
    /// ```
    fn clear_row(&mut self, row: i32, fill: Cell) {
        let Ok(unsigned_row) = u32::try_from(row) else {
            return;
        };
        if unsigned_row >= self.height() {
            return;
        }
        for x in 0..self.width() {
            self.set(cell_position(x, unsigned_row), fill);
        }
    }

    /// Moves the whole grid's contents by `shift`: a positive `x` moves them right, a positive `y`
    /// down. Cells moved past an edge are lost and the vacated cells get `fill`. Any shift is
    /// allowed; one larger than the grid replaces every cell with `fill`.
    ///
    /// `shift` is the movement of the contents, not of a viewport: `scroll(IVec2::new(0, -1),
    /// fill)` moves the text up one row, as a terminal does after a new line.
    fn scroll(&mut self, shift: IVec2, fill: Cell) {
        let rectangle = CellRectangle::new(0, 0, self.width(), self.height());
        self.scroll_rectangle(rectangle, shift, fill);
    }

    /// Moves the contents of `rectangle` by `shift`, like [`scroll`](Self::scroll) but only
    /// inside the part of `rectangle` that lies on the grid. Cells moved past the edge of that
    /// part are lost, and vacated cells get `fill`. Cells outside the rectangle never change. A
    /// rectangle with width or height 0, or one completely off the grid, changes nothing. `shift`
    /// moves the contents, not a viewport: a negative `y` moves the text up.
    fn scroll_rectangle(&mut self, rectangle: CellRectangle, shift: IVec2, fill: Cell) {
        let (width, height) = (self.width(), self.height());
        let columns = visible_range(i64::from(rectangle.x), rectangle.last_column() + 1, width);
        let rows = visible_range(i64::from(rectangle.y), rectangle.last_row() + 1, height);
        // Every moved cell is read before the first write: a write next to a wide pair can blank
        // the pair's other half, and a later read must not see that.
        let mut moves = Vec::with_capacity(columns.len() * rows.len());
        for y in walk_order(rows.clone(), shift.y > 0) {
            let source_row = source_coordinate(y, shift.y, &rows);
            for x in walk_order(columns.clone(), shift.x > 0) {
                let source_column = source_coordinate(x, shift.x, &columns);
                let moved = source_column
                    .zip(source_row)
                    .and_then(|(source_x, source_y)| {
                        self.get(cell_position(source_x, source_y)).copied()
                    });
                moves.push((cell_position(x, y), moved.unwrap_or(fill)));
            }
        }
        for (position, cell) in moves {
            self.set(position, cell);
        }
    }

    /// Paints `gradient` over the colors `part` names in every cell of `rectangle`, keeping glyphs.
    ///
    /// Each cell takes the gradient color at its center along the whole rectangle, so a rectangle
    /// that reaches past the grid shows the same colors as it would unclipped. `direction` says
    /// where position 0.0 lies. Parts outside the grid (on any side) are skipped, and a rectangle
    /// with width or height 0 draws nothing.
    fn paint_gradient(
        &mut self,
        rectangle: CellRectangle,
        gradient: &OklabGradient,
        direction: GradientDirection,
        part: CellColorPart,
    ) {
        for position in visible_cells(rectangle, self.width(), self.height()) {
            let Some(cell) = self.get(position).copied() else {
                continue;
            };
            let color = gradient.sample(gradient_position(rectangle, direction, position));
            self.set(position, part.recolor(cell, |_| color));
        }
    }

    /// Writes `text` on one line into the window `line`, one character per cell, in `paint`.
    ///
    /// Text that fits is written and the rest of the window is filled with spaces in the same
    /// paint, so old text never shows through; a paint without a background keeps each cell's old
    /// background. Text that does not fit shows its first `width - 1` characters and the line's
    /// ellipsis in the last cell; a window of width 1 shows only the ellipsis, and one of width 0
    /// draws nothing. Cells outside the grid are skipped, and the window keeps its layout when it
    /// starts left of the grid, so the same cells show as would unclipped.
    ///
    /// A gradient spreads over the characters shown (the ellipsis included, the filling spaces
    /// not). Highlight indices count characters of `text`.
    ///
    /// On a grid with [`WideCharacters::TwoCells`] a wide character takes two cells. One that
    /// would cross into the ellipsis cell is dropped, and the cell it leaves free is cleared.
    ///
    /// An inverted paint without a background also swaps the cleared cells against their old
    /// colors, so redrawing it every frame toggles them. Set both colors for a stable inverted
    /// line, the same rule as [`CellPaint::inverted`].
    fn write_truncated_text(&mut self, line: TextLine, text: &str, paint: impl Into<TextPaint>) {
        write_one_line(self, line, text, &paint.into(), None);
    }

    /// Writes `text` on one line into the window `line` like
    /// [`write_truncated_text`](Self::write_truncated_text), showing only the first
    /// `visible_characters` characters of `text`: the typewriter effect. Get the count from
    /// [`TypewriterReveal::visible_characters_at`](super::TypewriterReveal::visible_characters_at).
    ///
    /// The cells of characters that are not shown yet are cleared like the rest of the window, so
    /// the text can also be hidden again by passing a smaller count. A gradient spreads over every
    /// character the full text would show, so it does not move while the text is revealed. The
    /// ellipsis shows with the character before it.
    ///
    /// An inverted paint without a background also swaps the cleared cells against their old
    /// colors, so redrawing it every frame toggles them. Set both colors for a stable inverted
    /// line, the same rule as [`CellPaint::inverted`].
    fn write_revealed_text(
        &mut self,
        line: TextLine,
        text: &str,
        paint: impl Into<TextPaint>,
        visible_characters: usize,
    ) {
        write_one_line(self, line, text, &paint.into(), Some(visible_characters));
    }

    /// Writes `text` on one line into the window `line` in `paint`, moving the text over time
    /// when it does not fit.
    ///
    /// Text that fits is written like [`write_truncated_text`](Self::write_truncated_text) and
    /// `scroll` is not consulted. Otherwise the window shows the part of the text chosen by
    /// [`TextScroll::offset_cells`] for `seconds_since_start`. The line's ellipsis replaces the
    /// leftmost window cell when text is hidden on the left, and the rightmost when text is hidden
    /// on the right. With a width of 1 the ellipsis shows if either side hides text. The caller
    /// owns the clock: restart it when the text or width changes. Cells outside the grid are
    /// skipped.
    ///
    /// An inverted paint without a background also swaps the cleared cells against their old
    /// colors, so redrawing it every frame toggles them. Set both colors for a stable inverted
    /// line, the same rule as [`CellPaint::inverted`].
    fn write_scrolling_text(
        &mut self,
        line: TextLine,
        text: &str,
        scroll: &TextScroll,
        seconds_since_start: f32,
        paint: impl Into<TextPaint>,
    ) {
        let paint = paint.into();
        let wide_characters = self.wide_characters();
        let text_length = wide_characters.text_cells(text);
        let width = line.width_cells() as usize;
        if text_length <= width {
            write_one_line(self, line, text, &paint, None);
            return;
        }
        let offset = scroll.offset_cells(text_length, width, seconds_since_start);
        let strip = scroll.strip_cells(text_length);
        let hidden_before = scroll.has_text_before(offset, text_length);
        let hidden_after = scroll.has_text_after(offset, width, text_length);
        let row = i64::from(line.position().y);
        let text_strip = text_strip_cells(text, wide_characters);
        let is_ellipsis_cell = |window_cell: usize| {
            (window_cell == 0 && hidden_before) || (window_cell + 1 == width && hidden_after)
        };
        let mut strip_cell = offset % strip;
        let mut placements = Vec::with_capacity(width);
        let mut covered_by_wide_lead = false;
        for window_cell in 0..width {
            let this_strip_cell = strip_cell;
            strip_cell = (strip_cell + 1) % strip;
            if covered_by_wide_lead {
                // The wide character before this cell writes the cell itself.
                covered_by_wide_lead = false;
                continue;
            }
            let cell_offset = i64::try_from(window_cell).unwrap_or(i64::MAX);
            let column = i64::from(line.position().x).saturating_add(cell_offset);
            // Strip cells past the text are the blank gap of a looping scroll.
            let strip_entry = text_strip.get(this_strip_cell).copied();
            placements.push(if is_ellipsis_cell(window_cell) {
                PlacedCharacter::added(line.ellipsis(), column, row, 0, window_cell)
            } else {
                match strip_entry {
                    Some(StripCell::Single {
                        glyph,
                        source_index,
                    }) => PlacedCharacter::from_source(glyph, column, row, 0, source_index),
                    // A wide character shows only when both its cells are in the window and
                    // neither is an ellipsis; a cut half shows as a space.
                    Some(StripCell::WideLead {
                        glyph,
                        source_index,
                    }) if window_cell + 1 < width && !is_ellipsis_cell(window_cell + 1) => {
                        covered_by_wide_lead = true;
                        PlacedCharacter::from_source(glyph, column, row, 0, source_index)
                            .with_width_cells(2)
                    }
                    _ => PlacedCharacter::added(' ', column, row, 0, window_cell),
                }
            });
        }
        write_placements(self, &mut placements, &[], &paint, None);
    }

    /// Draws a text that `layout` wrapped, in `paint`. `position` is the top-left cell of the
    /// text block: line `n` goes on row `position.y + n`, and a line's columns start at
    /// `position.x` plus the line's start column in the layout, so one layout draws the same shape
    /// at any position.
    ///
    /// The text drawn is the layout's own copy of the text given to [`WrapLayout::lay_out`].
    /// Wide characters follow this grid's [`WideCharacters`] setting, not the layout's rules: a
    /// layout laid out with another setting is wrapped again for the draw, so set the rules to
    /// match ([`WrapRules::with_wide_characters`]) to skip that work and to keep caret mappings
    /// from the layout in step with what is drawn.
    /// The rest of each line's area, from the end of its content to its right edge, is filled
    /// with spaces in the same paint, so old text never shows through; a paint without a
    /// background keeps each cell's old background. When the layout is truncated, the ellipsis of
    /// its rules is written in the cell right after the content of the last line. Rows past the
    /// line count are not touched, and cells and rows outside the grid are skipped. A layout that
    /// was never laid out draws nothing.
    ///
    /// A gradient with [`GradientSpan::WholeText`](super::GradientSpan::WholeText) runs over every
    /// written character, hyphens and the ellipsis included, whether or not they are on the grid.
    /// Highlight indices count characters of the text given to [`WrapLayout::lay_out`]; spaces
    /// dropped at a wrap keep their index, and a hyphen or ellipsis has none.
    ///
    /// The cells left of a line's indent are cleared too. An inverted paint without a background
    /// also swaps the cleared cells against their old colors, so redrawing it every frame toggles
    /// them. Set both colors for a stable inverted block, the same rule as [`CellPaint::inverted`].
    fn write_wrapped_text(
        &mut self,
        position: IVec2,
        layout: &WrapLayout,
        paint: impl Into<TextPaint>,
    ) {
        write_laid_out_text(self, position, layout, &paint.into(), None);
    }

    /// Wraps the plain text of `text` by `rules` and draws it at `position` (the top-left cell of
    /// the block) in `paint` plus the colors of the text's tags, like
    /// [`write_wrapped_text`](Self::write_wrapped_text). The tag colors win over `paint`'s own
    /// colors where they are set.
    ///
    /// This lays the text out on every call. A text that is drawn every frame should keep its
    /// own [`WrapLayout`] instead.
    ///
    /// For a typewriter reveal, lay out the plain text once and draw the revealed part:
    ///
    /// ```ignore
    /// layout.lay_out(text.plain_text(), &rules);
    /// let reveal = text.typewriter(TypewriterReveal::new(30.0)?);
    /// let visible = reveal.visible_characters_at(text.plain_text(), seconds);
    /// grid.write_revealed_wrapped_text(position, &layout, text.paint(base), visible);
    /// ```
    fn write_styled_wrapped_text(
        &mut self,
        position: IVec2,
        text: &StyledText,
        rules: WrapRules,
        paint: impl Into<TextPaint>,
    ) {
        let mut layout = WrapLayout::default();
        let rules = rules.resolved_in(self.width());
        let rules = rules.with_wide_characters(self.wide_characters());
        layout.lay_out(text.plain_text(), &rules);
        self.write_wrapped_text(position, &layout, text.paint(paint));
    }

    /// Draws a wrapped text like [`write_wrapped_text`](Self::write_wrapped_text), showing only
    /// the first `visible_characters` characters of the text given to [`WrapLayout::lay_out`]:
    /// the typewriter effect. Get the count from
    /// [`TypewriterReveal::visible_characters_at`](super::TypewriterReveal::visible_characters_at).
    ///
    /// The cells of characters that are not shown yet are cleared like the rest of each line. A
    /// hyphen or ellipsis shows with the character before it. A gradient spreads over the whole
    /// text, so it does not move while the text is revealed.
    ///
    /// The cells left of a line's indent are cleared too. An inverted paint without a background
    /// also swaps the cleared cells against their old colors, so redrawing it every frame toggles
    /// them. Set both colors for a stable inverted block, the same rule as [`CellPaint::inverted`].
    fn write_revealed_wrapped_text(
        &mut self,
        position: IVec2,
        layout: &WrapLayout,
        paint: impl Into<TextPaint>,
        visible_characters: usize,
    ) {
        write_laid_out_text(
            self,
            position,
            layout,
            &paint.into(),
            Some(visible_characters),
        );
    }

    /// The whole grid as a rectangle: its top-left corner is at 0, 0 and its size is the grid's
    /// width and height. It is read fresh from the grid, so it follows a grid that was resized
    /// (a fit that fills the window, say).
    ///
    /// ```ignore
    /// let (body, status_bar) = screen.area().split_rows(screen.height() - 1);
    /// ```
    fn area(&self) -> CellRectangle {
        CellRectangle::new(0, 0, self.width(), self.height())
    }

    /// Draws a titled box around `rectangle` that keeps each cell's colors. It is the same as
    /// [`draw_titled_box`](Self::draw_titled_box) with paints that set no colors, so the window
    /// takes the colors of what is already drawn there. Fill the area with the colors you want
    /// first. The title is centered in the top edge and cut with an ellipsis when it does not fit.
    ///
    /// ```ignore
    /// screen.draw_window(left_pane, LineStyle::Double, " Files ");
    /// ```
    fn draw_window(&mut self, rectangle: CellRectangle, style: LineStyle, title: &str) {
        self.draw_titled_box(
            rectangle,
            style,
            CellPaint::default(),
            title,
            CellPaint::default(),
        );
    }

    /// Writes `text` on row `row` of `rectangle` (0 is its top row), cut with an ellipsis to the
    /// rectangle's width, and clears the rest of that row inside the rectangle, so a shorter text
    /// leaves no old characters behind. A `row` that is not inside the rectangle changes nothing.
    /// Parts of the row outside the grid are skipped. `paint` works as for
    /// [`write_truncated_text`](Self::write_truncated_text); a [`TextPaint`] made by `default()`
    /// keeps each cell's colors.
    ///
    /// Returns the cells the text took: a one-row rectangle at the start of the row, as wide as
    /// the text. The width counts cells, so a wide character counts 2 and a cutting ellipsis 1. The
    /// cleared rest of the row is not part of it. Empty text, or a `row` outside the rectangle, gives a
    /// width of 0 (see [`CellRectangle::is_empty`]). The result is not clipped to the grid. Use it
    /// to place something on the text, such as a blinking `CellEffectZone`; you can ignore it
    /// otherwise.
    ///
    /// ```ignore
    /// for (row, index) in list.visible() {
    ///     screen.write_row(inner, row, &names[index], TextPaint::default());
    /// }
    /// let written = screen.write_row(area, 0, "Press a key", TextPaint::default());
    /// prompt_zone.set_shape(written);
    /// ```
    fn write_row(
        &mut self,
        rectangle: CellRectangle,
        row: usize,
        text: &str,
        paint: impl Into<TextPaint>,
    ) -> CellRectangle {
        let row_rectangle = rectangle.row(row);
        if row_rectangle.height == 0 || rectangle.width == 0 {
            return CellRectangle::new(row_rectangle.x, row_rectangle.y, 0, 1);
        }
        let line = TextLine::new(row_rectangle.position(), rectangle.width);
        let width = write_one_line(self, line, text, &paint.into(), None);
        CellRectangle::new(row_rectangle.x, row_rectangle.y, width, 1)
    }

    /// Sets the background color of the cell at `position`, keeping its glyph, foreground, style,
    /// and effect. The color replaces the old background: it is never blended with it, so a
    /// translucent color shows the layers below, not the old background. Returns `false` and
    /// changes nothing outside the grid, like [`update`](Self::update); you can ignore the
    /// result when an off-grid position does not matter.
    ///
    /// ```ignore
    /// highlights.set_background(target, Color::srgba(0.2, 0.8, 0.2, 0.5));
    /// ```
    fn set_background(&mut self, position: IVec2, color: Color) -> bool {
        self.update(position, |cell| cell.with_background(color))
    }

    /// Sets the background color of every cell inside `shape` (filled), like
    /// [`set_background`](Self::set_background) on each: glyphs, foregrounds, styles, and effects
    /// stay, and the color replaces the old background. Cells outside the grid are skipped without
    /// an error.
    ///
    /// ```ignore
    /// let blast = CenteredShape::circle(center, 3.0);
    /// highlights.tint_shape(blast, Color::srgba(1.0, 0.2, 0.2, 0.4));
    /// ```
    fn tint_shape<S: CellShape>(&mut self, shape: S, color: Color) {
        let cells = shape_cells_within(shape, ShapeFill::Filled, self.width(), self.height());
        for position in cells {
            self.set_background(position, color);
        }
    }

    /// Sets the background color of every cell in `cells`, like
    /// [`set_background`](Self::set_background) on each. Cells outside the grid are skipped without
    /// an error.
    ///
    /// ```ignore
    /// let move_tint = Color::srgba(0.2, 0.8, 0.2, 0.4);
    /// highlights.tint_cells(legal_moves(piece, &side_at), move_tint);
    /// ```
    fn tint_cells(&mut self, cells: impl IntoIterator<Item = IVec2>, color: Color) {
        for position in cells {
            self.set_background(position, color);
        }
    }
}

/// A run of cells on one row, from `first_column` to `last_column` (both included), that a writer
/// clears with spaces. Both columns may lie off the grid.
struct BlankRun {
    row: i64,
    first_column: i64,
    last_column: i64,
}

/// One cell of the strip of text that a scrolling line moves over.
#[derive(Clone, Copy, Debug)]
enum StripCell {
    /// A character that takes this one cell.
    Single { glyph: char, source_index: usize },
    /// The first cell of a wide character.
    WideLead { glyph: char, source_index: usize },
    /// The second cell of a wide character.
    WideContinuation,
}

/// The cells of `text` in order, two for each wide character on a grid that stores wide pairs.
fn text_strip_cells(text: &str, wide_characters: WideCharacters) -> Vec<StripCell> {
    let mut cells = Vec::with_capacity(text.len());
    for (source_index, glyph) in text.chars().enumerate() {
        if wide_characters.character_cells(glyph) == 2 {
            cells.push(StripCell::WideLead {
                glyph,
                source_index,
            });
            cells.push(StripCell::WideContinuation);
        } else {
            cells.push(StripCell::Single {
                glyph,
                source_index,
            });
        }
    }
    cells
}

/// Numbers `placements`, then writes each one that lies on the grid, and then clears the blank
/// runs. A placement that is not revealed is written as a blank cell. Parts of a cell that
/// `paint` does not set stay as they are.
fn write_placements<T: DrawTarget + ?Sized>(
    target: &mut T,
    placements: &mut [PlacedCharacter],
    blank_runs: &[BlankRun],
    paint: &TextPaint,
    visible_characters: Option<usize>,
) {
    number_placements(placements);
    let total = placements.len();
    for placed in placements.iter() {
        let Some(y) = position_on_grid(placed.row, target.height()) else {
            continue;
        };
        if placed.column == -1 && placed.width_cells() == 2 {
            // The lead is off the grid, so its continuation in column 0 would stay stale.
            let first = cell_position(0, y);
            if let Some(existing) = target.get(first).copied() {
                target.set(first, paint.blank_cell(existing));
            }
        }
        let Some(x) = position_on_grid(placed.column, target.width()) else {
            continue;
        };
        let position = cell_position(x, y);
        let Some(existing) = target.get(position).copied() else {
            continue;
        };
        if placed.is_revealed(visible_characters) {
            // The old cell's width must not leak in, so a wide pair is always stored afresh.
            let painted = paint.painted_cell(placed, total, existing);
            target.set(position, painted.with_width(CellWidth::Single));
            continue;
        }
        target.set(position, paint.blank_cell(existing));
        // A hidden wide character must clear its second cell too, or old content would show.
        if placed.width_cells() == 2 {
            let next = IVec2::new(position.x.saturating_add(1), position.y);
            if let Some(next_existing) = target.get(next).copied() {
                target.set(next, paint.blank_cell(next_existing));
            }
        }
    }
    for run in blank_runs {
        let Some(y) = position_on_grid(run.row, target.height()) else {
            continue;
        };
        let last_visible = i64::from(target.width()) - 1;
        for column in run.first_column.max(0)..=run.last_column.min(last_visible) {
            let Some(x) = position_on_grid(column, target.width()) else {
                continue;
            };
            let position = cell_position(x, y);
            let Some(existing) = target.get(position).copied() else {
                continue;
            };
            target.set(position, paint.blank_cell(existing));
        }
    }
}

/// Writes one line of `text` into the window `line`: the shared body of the truncated and
/// revealed one-line writers.
fn write_one_line<T: DrawTarget + ?Sized>(
    target: &mut T,
    line: TextLine,
    text: &str,
    paint: &TextPaint,
    visible_characters: Option<usize>,
) -> u32 {
    let width = line.width_cells() as usize;
    let wide_characters = target.wide_characters();
    // Characters with their cells, up to the first one that does not fit the window.
    let mut fitting: Vec<(char, usize)> = Vec::new();
    let mut used = 0usize;
    let mut is_truncated = false;
    for glyph in text.chars() {
        let glyph_cells = wide_characters.character_cells(glyph);
        if used.saturating_add(glyph_cells) > width {
            is_truncated = true;
            break;
        }
        used += glyph_cells;
        fitting.push((glyph, glyph_cells));
    }
    if is_truncated {
        // The ellipsis takes the last cell, so drop characters until one cell is free.
        while used >= width && used > 0 {
            used -= fitting.pop().map_or(used, |(_, glyph_cells)| glyph_cells);
        }
    }
    let row = i64::from(line.position().y);
    let first_column = i64::from(line.position().x);
    let mut column = first_column;
    let mut placements = Vec::with_capacity(fitting.len() + 1);
    for (source_index, &(glyph, glyph_cells)) in fitting.iter().enumerate() {
        placements.push(
            PlacedCharacter::from_source(glyph, column, row, 0, source_index)
                .with_width_cells(glyph_cells),
        );
        column = column.saturating_add(i64::try_from(glyph_cells).unwrap_or(1));
    }
    if is_truncated && width > 0 {
        placements.push(PlacedCharacter::added(
            line.ellipsis(),
            column,
            row,
            0,
            fitting.len(),
        ));
        column = column.saturating_add(1);
    }
    let blank_runs = [BlankRun {
        row,
        first_column: column,
        last_column: first_column + i64::from(line.width_cells()) - 1,
    }];
    write_placements(
        target,
        &mut placements,
        &blank_runs,
        paint,
        visible_characters,
    );
    // The text never takes more cells than the window, so the difference fits in `u32`.
    u32::try_from(column - first_column).unwrap_or(0)
}

/// Set once the first mismatched layout has been reported, so the warning prints once per run.
static WARNED_ABOUT_WIDE_MISMATCH: AtomicBool = AtomicBool::new(false);

/// Writes the lines of `layout` with the top-left cell of the text block at `position`.
///
/// A layout whose wide-character setting differs from the target's is laid out again with the
/// target's setting, so caret or click math must build its [`WrapLayout`] with the grid's setting.
fn write_laid_out_text<T: DrawTarget + ?Sized>(
    target: &mut T,
    position: IVec2,
    layout: &WrapLayout,
    paint: &TextPaint,
    visible_characters: Option<usize>,
) {
    let wide_characters = target.wide_characters();
    // The grid decides how wide characters are. A layout made with another setting is laid out
    // again here, which costs one allocation per draw; set the rules to match the grid to avoid
    // it.
    let relaid_out;
    let layout = match layout.rules() {
        Some(rules) if rules.wide_characters() != wide_characters => {
            if !WARNED_ABOUT_WIDE_MISMATCH.swap(true, Ordering::Relaxed) {
                warn!(
                    "a WrapLayout laid out for {:?} was drawn on a grid with {:?}; it is laid \
                     out again on every draw. Build it with WrapLayout::lay_out_for instead",
                    layout.wide_characters(),
                    wide_characters
                );
            }
            let mut again = WrapLayout::default();
            again.lay_out(
                layout.text(),
                &rules.clone().with_wide_characters(wide_characters),
            );
            relaid_out = again;
            &relaid_out
        }
        _ => layout,
    };
    let text = layout.text();
    let ellipsis = layout.rules().map_or(DEFAULT_ELLIPSIS, WrapRules::ellipsis);
    let line_count = layout.line_count();
    let left = i64::from(position.x);
    let mut placements = Vec::new();
    let mut blank_runs = Vec::new();
    for (line_number, line) in layout.lines().enumerate() {
        let offset = i64::try_from(line_number).unwrap_or(i64::MAX);
        let row = i64::from(position.y).saturating_add(offset);
        let first = layout.first_character_of_line(line_number).unwrap_or(0);
        let content = text.get(line.start..line.end).unwrap_or_default();
        let mut column = left + i64::from(line.start_column);
        let mut next_index = first;
        for glyph in content.chars() {
            next_index += 1;
            // A soft hyphen or zero-width space only marks a place to break: no cell, no drawing.
            if is_zero_cell_character(glyph) {
                continue;
            }
            let glyph_cells = wide_characters.character_cells(glyph);
            placements.push(
                PlacedCharacter::from_source(glyph, column, row, line_number, next_index - 1)
                    .with_width_cells(glyph_cells),
            );
            column = column.saturating_add(i64::try_from(glyph_cells).unwrap_or(1));
        }
        let ends_with_ellipsis = layout.is_truncated() && line_number + 1 == line_count;
        let hyphen = line.hyphenated.then_some(HYPHEN);
        for glyph in ends_with_ellipsis
            .then_some(ellipsis)
            .into_iter()
            .chain(hyphen)
        {
            placements.push(PlacedCharacter::added(
                glyph,
                column,
                row,
                line_number,
                next_index,
            ));
            column += 1;
        }
        blank_runs.push(BlankRun {
            row,
            first_column: left,
            last_column: left + i64::from(line.start_column) - 1,
        });
        blank_runs.push(BlankRun {
            row,
            first_column: column,
            last_column: left + i64::from(line.end_column),
        });
    }
    write_placements(
        target,
        &mut placements,
        &blank_runs,
        paint,
        visible_characters,
    );
}

/// The position of column `x` and row `y`, which must already lie on a grid. A coordinate above
/// `i32::MAX` saturates, which lies off every grid that can be stored, so the edit is rejected.
pub(super) fn cell_position(x: u32, y: u32) -> IVec2 {
    IVec2::new(
        i32::try_from(x).unwrap_or(i32::MAX),
        i32::try_from(y).unwrap_or(i32::MAX),
    )
}

/// The values of `range`, from the last to the first when `descending`.
fn walk_order(range: Range<u32>, descending: bool) -> impl Iterator<Item = u32> {
    let length = range.end.saturating_sub(range.start);
    (0..length).map(move |step| {
        if descending {
            range.end - 1 - step
        } else {
            range.start + step
        }
    })
}

/// Where the content that ends up at `destination` came from, or `None` when that lies outside
/// `range`.
fn source_coordinate(destination: u32, shift: i32, range: &Range<u32>) -> Option<u32> {
    u32::try_from(i64::from(destination) - i64::from(shift))
        .ok()
        .filter(|source| range.contains(source))
}

/// The gradient position (0.0 to 1.0) of the center of the cell at `position`, counted along the
/// whole rectangle whether or not its start is on the grid.
///
/// `position` must lie inside `rectangle`, which then has a width and height of at least 1.
fn gradient_position(
    rectangle: CellRectangle,
    direction: GradientDirection,
    position: IVec2,
) -> f32 {
    let from_left = i64::from(position.x) - i64::from(rectangle.x);
    let from_top = i64::from(position.y) - i64::from(rectangle.y);
    let (distance, length) = match direction {
        GradientDirection::LeftToRight => (from_left, rectangle.width),
        GradientDirection::RightToLeft => {
            (i64::from(rectangle.width) - 1 - from_left, rectangle.width)
        }
        GradientDirection::TopToBottom => (from_top, rectangle.height),
        GradientDirection::BottomToTop => {
            (i64::from(rectangle.height) - 1 - from_top, rectangle.height)
        }
    };
    ((distance as f64 + 0.5) / f64::from(length)) as f32
}

impl DrawTarget for GridCanvas {
    fn width(&self) -> u32 {
        GridCanvas::width(self)
    }

    fn height(&self) -> u32 {
        GridCanvas::height(self)
    }

    fn get(&self, position: IVec2) -> Option<&Cell> {
        GridCanvas::get(self, position)
    }

    fn set(&mut self, position: IVec2, cell: Cell) -> bool {
        GridCanvas::set(self, position, cell)
    }

    fn update(&mut self, position: IVec2, change: impl FnOnce(Cell) -> Cell) -> bool {
        GridCanvas::update(self, position, change)
    }
}

impl DrawTarget for GridWriterItem<'_, '_> {
    fn width(&self) -> u32 {
        GridWriterItem::width(self)
    }

    fn height(&self) -> u32 {
        GridWriterItem::height(self)
    }

    fn get(&self, position: IVec2) -> Option<&Cell> {
        GridWriterItem::get(self, position)
    }

    fn set(&mut self, position: IVec2, cell: Cell) -> bool {
        GridWriterItem::set(self, position, cell)
    }

    fn update(&mut self, position: IVec2, change: impl FnOnce(Cell) -> Cell) -> bool {
        GridWriterItem::update(self, position, change)
    }
}

/// Positions of the cells of `rectangle` that lie inside a `width` by `height` grid.
fn visible_cells(rectangle: CellRectangle, width: u32, height: u32) -> impl Iterator<Item = IVec2> {
    let columns = visible_range(i64::from(rectangle.x), rectangle.last_column() + 1, width);
    visible_range(i64::from(rectangle.y), rectangle.last_row() + 1, height)
        .flat_map(move |y| columns.clone().map(move |x| cell_position(x, y)))
}

const EIGHTHS_PER_CELL: u64 = 8;

/// Glyphs whose left 1 to 7 eighths are filled.
const LEFT_EIGHTHS_GLYPHS: [char; 7] = ['▏', '▎', '▍', '▌', '▋', '▊', '▉'];

/// Glyphs whose lower 1 to 7 eighths are filled.
const LOWER_EIGHTHS_GLYPHS: [char; 7] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇'];

/// How many eighths of a bar of `total_eighths` are filled for `fill`.
fn filled_eighths(fill: f32, total_eighths: u64) -> u64 {
    if total_eighths == 0 || fill.is_nan() || fill <= 0.0 {
        return 0;
    }
    if fill >= 1.0 {
        return total_eighths;
    }
    let scaled = (f64::from(fill) * total_eighths as f64).round() as u64;
    scaled.clamp(1, total_eighths - 1)
}

/// Zero-based distance in cells from the edge the bar starts at, counted along the whole bar
/// whether or not its start is on the grid.
///
/// `position` must lie inside `rectangle`.
fn position_along_bar(rectangle: CellRectangle, direction: BarDirection, position: IVec2) -> u64 {
    let from_left = i64::from(position.x) - i64::from(rectangle.x);
    let from_top = i64::from(position.y) - i64::from(rectangle.y);
    let distance = match direction {
        BarDirection::LeftToRight => from_left,
        BarDirection::RightToLeft => i64::from(rectangle.width) - 1 - from_left,
        BarDirection::TopToBottom => from_top,
        BarDirection::BottomToTop => i64::from(rectangle.height) - 1 - from_top,
    };
    distance.unsigned_abs()
}

/// How many eighths (0 to 8) of the cell at `position` are filled.
fn eighths_in_cell(filled_total: u64, position: u64) -> u8 {
    let before = position * EIGHTHS_PER_CELL;
    filled_total.saturating_sub(before).min(EIGHTHS_PER_CELL) as u8
}

/// The cell of a bar with `eighths` (0 to 8) filled, counted from the bar's starting edge.
fn bar_cell(direction: BarDirection, eighths: u8, filled: Color, empty: Color) -> Cell {
    let table_index = |count: u8| usize::from(count - 1);
    match eighths {
        0 => Cell::new(' ', empty, empty),
        1..=7 => match direction {
            BarDirection::LeftToRight => {
                Cell::new(LEFT_EIGHTHS_GLYPHS[table_index(eighths)], filled, empty)
            }
            BarDirection::BottomToTop => {
                Cell::new(LOWER_EIGHTHS_GLYPHS[table_index(eighths)], filled, empty)
            }
            BarDirection::RightToLeft => {
                Cell::new(LEFT_EIGHTHS_GLYPHS[table_index(8 - eighths)], empty, filled)
            }
            BarDirection::TopToBottom => Cell::new(
                LOWER_EIGHTHS_GLYPHS[table_index(8 - eighths)],
                empty,
                filled,
            ),
        },
        _ => Cell::new('█', filled, empty),
    }
}

fn clamp_dim_amount(amount: f32) -> f32 {
    if amount.is_nan() {
        0.0
    } else {
        amount.clamp(0.0, 1.0)
    }
}

fn dim_cell(cell: Cell, amount: f32) -> Cell {
    cell.with_foreground(dim_color(cell.foreground(), amount))
        .with_background(dim_color(cell.background(), amount))
}

/// Mixes `color` toward black in linear RGB. When that changes nothing, the original `Color` is
/// returned untouched. Otherwise the result stays in the original's color space for `Srgba` and
/// `LinearRgba`, and is `LinearRgba` for every other variant.
fn dim_color(color: Color, amount: f32) -> Color {
    let linear = LinearRgba::from(color);
    let black = LinearRgba::new(0.0, 0.0, 0.0, linear.alpha);
    let dimmed = linear.mix(&black, amount);
    if dimmed == linear {
        return color;
    }
    match color {
        Color::Srgba(_) => Color::Srgba(Srgba::from(dimmed)),
        _ => Color::LinearRgba(dimmed),
    }
}

// ---------------------------------------------------------------------------------------------
// Arm model: pure data and conversions, no grid access.
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ArmWeight {
    Empty,
    Light,
    Double,
    Heavy,
}

use ArmWeight::{Double, Empty, Heavy, Light};

impl ArmWeight {
    /// The weight's digit in a custom junction code point.
    const fn code_digit(self) -> u32 {
        match self {
            Empty => 0,
            Light => 1,
            Double => 2,
            Heavy => 3,
        }
    }

    /// The weight held by the lowest base-4 digit of `code_offset`.
    const fn from_code_digit(code_offset: u32) -> Self {
        match code_offset % 4 {
            0 => Empty,
            1 => Light,
            2 => Double,
            _ => Heavy,
        }
    }
}

/// The four arms of a box-drawing glyph, each reaching from the cell center to the cell edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Arms {
    up: ArmWeight,
    down: ArmWeight,
    left: ArmWeight,
    right: ArmWeight,
}

impl Arms {
    const fn new(up: ArmWeight, down: ArmWeight, left: ArmWeight, right: ArmWeight) -> Self {
        Self {
            up,
            down,
            left,
            right,
        }
    }

    fn along(axis: Axis, before: ArmWeight, after: ArmWeight) -> Self {
        match axis {
            Axis::Horizontal => Self::new(Empty, Empty, before, after),
            Axis::Vertical => Self::new(before, after, Empty, Empty),
        }
    }

    /// Where `drawn` has an arm it wins, otherwise `self` keeps its arm.
    fn merged_with(self, drawn: Self) -> Self {
        Self::new(
            pick_arm(self.up, drawn.up),
            pick_arm(self.down, drawn.down),
            pick_arm(self.left, drawn.left),
            pick_arm(self.right, drawn.right),
        )
    }

    fn with_every_arm_weighing(self, weight: ArmWeight) -> Self {
        let reweigh = |arm: ArmWeight| if arm == Empty { Empty } else { weight };
        Self::new(
            reweigh(self.up),
            reweigh(self.down),
            reweigh(self.left),
            reweigh(self.right),
        )
    }

    /// Sets both arms of each axis that holds two different non-empty weights to `weight`.
    fn with_mixed_axes_weighing(self, weight: ArmWeight) -> Self {
        let is_mixed = |first: ArmWeight, second: ArmWeight| {
            first != Empty && second != Empty && first != second
        };
        let mut arms = self;
        if is_mixed(self.up, self.down) {
            arms.up = weight;
            arms.down = weight;
        }
        if is_mixed(self.left, self.right) {
            arms.left = weight;
            arms.right = weight;
        }
        arms
    }

    /// The round corner glyph for a corner of two light arms.
    fn rounded_corner_glyph(self) -> Option<char> {
        match (self.up, self.down, self.left, self.right) {
            (Empty, Light, Empty, Light) => Some('╭'),
            (Empty, Light, Light, Empty) => Some('╮'),
            (Light, Empty, Light, Empty) => Some('╯'),
            (Light, Empty, Empty, Light) => Some('╰'),
            _ => None,
        }
    }
}

fn pick_arm(old: ArmWeight, drawn: ArmWeight) -> ArmWeight {
    if drawn == Empty { old } else { drawn }
}

/// Plain lines, corners, junctions, and half-lines, in the order up, down, left, right.
/// Dashed and diagonal glyphs are left out on purpose.
const PLAIN_GLYPHS: &[(char, Arms)] = &[
    ('─', Arms::new(Empty, Empty, Light, Light)),
    ('━', Arms::new(Empty, Empty, Heavy, Heavy)),
    ('│', Arms::new(Light, Light, Empty, Empty)),
    ('┃', Arms::new(Heavy, Heavy, Empty, Empty)),
    ('┌', Arms::new(Empty, Light, Empty, Light)),
    ('┍', Arms::new(Empty, Light, Empty, Heavy)),
    ('┎', Arms::new(Empty, Heavy, Empty, Light)),
    ('┏', Arms::new(Empty, Heavy, Empty, Heavy)),
    ('┐', Arms::new(Empty, Light, Light, Empty)),
    ('┑', Arms::new(Empty, Light, Heavy, Empty)),
    ('┒', Arms::new(Empty, Heavy, Light, Empty)),
    ('┓', Arms::new(Empty, Heavy, Heavy, Empty)),
    ('└', Arms::new(Light, Empty, Empty, Light)),
    ('┕', Arms::new(Light, Empty, Empty, Heavy)),
    ('┖', Arms::new(Heavy, Empty, Empty, Light)),
    ('┗', Arms::new(Heavy, Empty, Empty, Heavy)),
    ('┘', Arms::new(Light, Empty, Light, Empty)),
    ('┙', Arms::new(Light, Empty, Heavy, Empty)),
    ('┚', Arms::new(Heavy, Empty, Light, Empty)),
    ('┛', Arms::new(Heavy, Empty, Heavy, Empty)),
    ('├', Arms::new(Light, Light, Empty, Light)),
    ('┝', Arms::new(Light, Light, Empty, Heavy)),
    ('┞', Arms::new(Heavy, Light, Empty, Light)),
    ('┟', Arms::new(Light, Heavy, Empty, Light)),
    ('┠', Arms::new(Heavy, Heavy, Empty, Light)),
    ('┡', Arms::new(Heavy, Light, Empty, Heavy)),
    ('┢', Arms::new(Light, Heavy, Empty, Heavy)),
    ('┣', Arms::new(Heavy, Heavy, Empty, Heavy)),
    ('┤', Arms::new(Light, Light, Light, Empty)),
    ('┥', Arms::new(Light, Light, Heavy, Empty)),
    ('┦', Arms::new(Heavy, Light, Light, Empty)),
    ('┧', Arms::new(Light, Heavy, Light, Empty)),
    ('┨', Arms::new(Heavy, Heavy, Light, Empty)),
    ('┩', Arms::new(Heavy, Light, Heavy, Empty)),
    ('┪', Arms::new(Light, Heavy, Heavy, Empty)),
    ('┫', Arms::new(Heavy, Heavy, Heavy, Empty)),
    ('┬', Arms::new(Empty, Light, Light, Light)),
    ('┭', Arms::new(Empty, Light, Heavy, Light)),
    ('┮', Arms::new(Empty, Light, Light, Heavy)),
    ('┯', Arms::new(Empty, Light, Heavy, Heavy)),
    ('┰', Arms::new(Empty, Heavy, Light, Light)),
    ('┱', Arms::new(Empty, Heavy, Heavy, Light)),
    ('┲', Arms::new(Empty, Heavy, Light, Heavy)),
    ('┳', Arms::new(Empty, Heavy, Heavy, Heavy)),
    ('┴', Arms::new(Light, Empty, Light, Light)),
    ('┵', Arms::new(Light, Empty, Heavy, Light)),
    ('┶', Arms::new(Light, Empty, Light, Heavy)),
    ('┷', Arms::new(Light, Empty, Heavy, Heavy)),
    ('┸', Arms::new(Heavy, Empty, Light, Light)),
    ('┹', Arms::new(Heavy, Empty, Heavy, Light)),
    ('┺', Arms::new(Heavy, Empty, Light, Heavy)),
    ('┻', Arms::new(Heavy, Empty, Heavy, Heavy)),
    ('┼', Arms::new(Light, Light, Light, Light)),
    ('┽', Arms::new(Light, Light, Heavy, Light)),
    ('┾', Arms::new(Light, Light, Light, Heavy)),
    ('┿', Arms::new(Light, Light, Heavy, Heavy)),
    ('╀', Arms::new(Heavy, Light, Light, Light)),
    ('╁', Arms::new(Light, Heavy, Light, Light)),
    ('╂', Arms::new(Heavy, Heavy, Light, Light)),
    ('╃', Arms::new(Heavy, Light, Heavy, Light)),
    ('╄', Arms::new(Heavy, Light, Light, Heavy)),
    ('╅', Arms::new(Light, Heavy, Heavy, Light)),
    ('╆', Arms::new(Light, Heavy, Light, Heavy)),
    ('╇', Arms::new(Heavy, Light, Heavy, Heavy)),
    ('╈', Arms::new(Light, Heavy, Heavy, Heavy)),
    ('╉', Arms::new(Heavy, Heavy, Heavy, Light)),
    ('╊', Arms::new(Heavy, Heavy, Light, Heavy)),
    ('╋', Arms::new(Heavy, Heavy, Heavy, Heavy)),
    ('═', Arms::new(Empty, Empty, Double, Double)),
    ('║', Arms::new(Double, Double, Empty, Empty)),
    ('╒', Arms::new(Empty, Light, Empty, Double)),
    ('╓', Arms::new(Empty, Double, Empty, Light)),
    ('╔', Arms::new(Empty, Double, Empty, Double)),
    ('╕', Arms::new(Empty, Light, Double, Empty)),
    ('╖', Arms::new(Empty, Double, Light, Empty)),
    ('╗', Arms::new(Empty, Double, Double, Empty)),
    ('╘', Arms::new(Light, Empty, Empty, Double)),
    ('╙', Arms::new(Double, Empty, Empty, Light)),
    ('╚', Arms::new(Double, Empty, Empty, Double)),
    ('╛', Arms::new(Light, Empty, Double, Empty)),
    ('╜', Arms::new(Double, Empty, Light, Empty)),
    ('╝', Arms::new(Double, Empty, Double, Empty)),
    ('╞', Arms::new(Light, Light, Empty, Double)),
    ('╟', Arms::new(Double, Double, Empty, Light)),
    ('╠', Arms::new(Double, Double, Empty, Double)),
    ('╡', Arms::new(Light, Light, Double, Empty)),
    ('╢', Arms::new(Double, Double, Light, Empty)),
    ('╣', Arms::new(Double, Double, Double, Empty)),
    ('╤', Arms::new(Empty, Light, Double, Double)),
    ('╥', Arms::new(Empty, Double, Light, Light)),
    ('╦', Arms::new(Empty, Double, Double, Double)),
    ('╧', Arms::new(Light, Empty, Double, Double)),
    ('╨', Arms::new(Double, Empty, Light, Light)),
    ('╩', Arms::new(Double, Empty, Double, Double)),
    ('╪', Arms::new(Light, Light, Double, Double)),
    ('╫', Arms::new(Double, Double, Light, Light)),
    ('╬', Arms::new(Double, Double, Double, Double)),
    ('╴', Arms::new(Empty, Empty, Light, Empty)),
    ('╵', Arms::new(Light, Empty, Empty, Empty)),
    ('╶', Arms::new(Empty, Empty, Empty, Light)),
    ('╷', Arms::new(Empty, Light, Empty, Empty)),
    ('╸', Arms::new(Empty, Empty, Heavy, Empty)),
    ('╹', Arms::new(Heavy, Empty, Empty, Empty)),
    ('╺', Arms::new(Empty, Empty, Empty, Heavy)),
    ('╻', Arms::new(Empty, Heavy, Empty, Empty)),
    ('╼', Arms::new(Empty, Empty, Light, Heavy)),
    ('╽', Arms::new(Light, Heavy, Empty, Empty)),
    ('╾', Arms::new(Empty, Empty, Heavy, Light)),
    ('╿', Arms::new(Heavy, Light, Empty, Empty)),
];

/// Round corners. They decode like the square single corners but are never produced by encoding.
const ROUNDED_GLYPHS: [(char, Arms); 4] = [
    ('╭', Arms::new(Empty, Light, Empty, Light)),
    ('╮', Arms::new(Empty, Light, Light, Empty)),
    ('╯', Arms::new(Light, Empty, Light, Empty)),
    ('╰', Arms::new(Light, Empty, Empty, Light)),
];

/// First code point of the custom junctions in Supplementary Private Use Area-A. The Saiksistt
/// fonts put each one at this code point plus `up * 64 + down * 16 + left * 4 + right`, with
/// the weight digits of [`ArmWeight::code_digit`].
const CUSTOM_JUNCTION_FIRST: u32 = 0xF_0000;

/// Every four-arm combination has a code point in the custom range, used or not.
const CUSTOM_JUNCTION_RANGE_LENGTH: u32 = 256;

/// The arms of a box-drawing glyph, or `None` for any other character.
fn decode_glyph(glyph: char) -> Option<Arms> {
    PLAIN_GLYPHS
        .iter()
        .chain(ROUNDED_GLYPHS.iter())
        .find_map(|&(candidate, arms)| (candidate == glyph).then_some(arms))
        .or_else(|| decode_custom_junction(glyph))
}

/// The glyph with exactly these arms, or `None` when neither Unicode nor the custom junctions
/// have one.
fn encode_arms(arms: Arms) -> Option<char> {
    plain_glyph_for(arms).or_else(|| custom_junction_glyph(arms))
}

fn plain_glyph_for(arms: Arms) -> Option<char> {
    PLAIN_GLYPHS
        .iter()
        .find_map(|&(glyph, candidate)| (candidate == arms).then_some(glyph))
}

/// Whether the arms mix a double arm with a light or heavy one and Unicode has no glyph for them.
fn is_custom_junction(arms: Arms) -> bool {
    let weights = [arms.up, arms.down, arms.left, arms.right];
    let has_double = weights.contains(&Double);
    let has_other_weight = weights
        .iter()
        .any(|&weight| weight == Light || weight == Heavy);
    has_double && has_other_weight && plain_glyph_for(arms).is_none()
}

fn custom_junction_glyph(arms: Arms) -> Option<char> {
    if !is_custom_junction(arms) {
        return None;
    }
    let code_offset = arms.up.code_digit() * 64
        + arms.down.code_digit() * 16
        + arms.left.code_digit() * 4
        + arms.right.code_digit();
    char::from_u32(CUSTOM_JUNCTION_FIRST + code_offset)
}

fn decode_custom_junction(glyph: char) -> Option<Arms> {
    let code_offset = u32::from(glyph)
        .checked_sub(CUSTOM_JUNCTION_FIRST)
        .filter(|&offset| offset < CUSTOM_JUNCTION_RANGE_LENGTH)?;
    let arms = Arms::new(
        ArmWeight::from_code_digit(code_offset / 64),
        ArmWeight::from_code_digit(code_offset / 16),
        ArmWeight::from_code_digit(code_offset / 4),
        ArmWeight::from_code_digit(code_offset),
    );
    is_custom_junction(arms).then_some(arms)
}

/// Stand-in for merged arms that have no glyph. With the custom junctions this only happens for
/// a lone double half-line. The mixed-weight steps stay because fonts without the custom
/// junctions will need them once other glyph sheets can be loaded. The order of attempts is:
///
/// 1. (done by the caller) the exact glyph for the merged arms;
/// 2. every axis (up and down, or left and right) that mixes two different weights takes the
///    weight of the line being drawn, the other axis stays as merged;
/// 3. every non-empty arm takes the weight of the line being drawn (Double meeting Heavy
///    across axes);
/// 4. a full straight line in that weight, then the glyph of the drawn arms alone, then the
///    glyph that was there before.
fn glyph_for_arms_without_glyph(
    merged: Arms,
    drawn: Arms,
    line_weight: ArmWeight,
    existing_glyph: char,
) -> char {
    encode_arms(merged.with_mixed_axes_weighing(line_weight))
        .or_else(|| encode_arms(merged.with_every_arm_weighing(line_weight)))
        .or_else(|| full_line_glyph(merged, line_weight))
        .or_else(|| encode_arms(drawn))
        .unwrap_or(existing_glyph)
}

/// A full straight line in `weight` along the one axis the arms lie on, or `None` when the arms
/// are empty or touch both axes.
fn full_line_glyph(arms: Arms, weight: ArmWeight) -> Option<char> {
    let horizontal = arms.left != Empty || arms.right != Empty;
    let vertical = arms.up != Empty || arms.down != Empty;
    match (horizontal, vertical) {
        (true, false) => encode_arms(Arms::along(Axis::Horizontal, weight, weight)),
        (false, true) => encode_arms(Arms::along(Axis::Vertical, weight, weight)),
        _ => None,
    }
}

// ---------------------------------------------------------------------------------------------
// Line drawing on a DrawTarget.
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Axis {
    Horizontal,
    Vertical,
}

#[derive(Clone, Copy)]
struct LinePaint {
    style: LineStyle,
    paint: CellPaint,
}

/// The arms a line puts in one cell.
#[derive(Clone, Copy)]
struct Contribution {
    /// Used when the cell already holds a box-drawing glyph, so line ends join instead of
    /// crossing.
    when_joining: Arms,
    /// Used over any other glyph, so a line end over empty space still looks like a full line.
    when_alone: Arms,
}

impl Contribution {
    fn same(arms: Arms) -> Self {
        Self {
            when_joining: arms,
            when_alone: arms,
        }
    }

    fn for_line_cell(axis: Axis, position: u32, length: u32, weight: ArmWeight) -> Self {
        let full = Arms::along(axis, weight, weight);
        let when_joining = if length <= 1 {
            full
        } else if position == 0 {
            Arms::along(axis, Empty, weight)
        } else if position == length - 1 {
            Arms::along(axis, weight, Empty)
        } else {
            full
        };
        Self {
            when_joining,
            when_alone: full,
        }
    }
}

/// Draws a line of `length` cells from `x`, `y`. Offsets count from the line's own start, so a
/// line cut off at the left or top edge shows interior pieces there, not a line end.
fn draw_line_on<T: DrawTarget + ?Sized>(
    target: &mut T,
    x: i32,
    y: i32,
    length: u32,
    axis: Axis,
    paint: LinePaint,
) {
    let weight = paint.style.weight();
    let (start, fixed, limit, fixed_limit) = match axis {
        Axis::Horizontal => (x, y, target.width(), target.height()),
        Axis::Vertical => (y, x, target.height(), target.width()),
    };
    let Some(fixed_position) = position_on_grid(i64::from(fixed), fixed_limit) else {
        return;
    };
    let end = i64::from(start) + i64::from(length);
    for moving_position in visible_range(i64::from(start), end, limit) {
        let offset = clamp_to_u32(i64::from(moving_position) - i64::from(start));
        let (cell_x, cell_y) = match axis {
            Axis::Horizontal => (moving_position, fixed_position),
            Axis::Vertical => (fixed_position, moving_position),
        };
        let contribution = Contribution::for_line_cell(axis, offset, length, weight);
        draw_line_cell(target, cell_x, cell_y, contribution, paint);
    }
}

fn draw_box_on<T: DrawTarget + ?Sized>(
    target: &mut T,
    rectangle: CellRectangle,
    top_and_bottom_paint: LinePaint,
    side_paint: LinePaint,
) {
    if rectangle.width == 0 || rectangle.height == 0 {
        return;
    }
    if rectangle.height == 1 {
        draw_line_on(
            target,
            rectangle.x,
            rectangle.y,
            rectangle.width,
            Axis::Horizontal,
            top_and_bottom_paint,
        );
        return;
    }
    if rectangle.width == 1 {
        draw_line_on(
            target,
            rectangle.x,
            rectangle.y,
            rectangle.height,
            Axis::Vertical,
            side_paint,
        );
        return;
    }
    let horizontal_weight = top_and_bottom_paint.style.weight();
    let vertical_weight = side_paint.style.weight();
    let (width, height) = (target.width(), target.height());
    let left = i64::from(rectangle.x);
    let top = i64::from(rectangle.y);
    let right = rectangle.last_column();
    let bottom = rectangle.last_row();
    let across = Contribution::same(Arms::along(
        Axis::Horizontal,
        horizontal_weight,
        horizontal_weight,
    ));
    let edge_rows = [
        position_on_grid(top, height),
        position_on_grid(bottom, height),
    ];
    for column in visible_range(left + 1, right, width) {
        for row in edge_rows.into_iter().flatten() {
            draw_line_cell(target, column, row, across, top_and_bottom_paint);
        }
    }
    let down = Contribution::same(Arms::along(
        Axis::Vertical,
        vertical_weight,
        vertical_weight,
    ));
    let edge_columns = [
        position_on_grid(left, width),
        position_on_grid(right, width),
    ];
    for row in visible_range(top + 1, bottom, height) {
        for column in edge_columns.into_iter().flatten() {
            draw_line_cell(target, column, row, down, side_paint);
        }
    }
    let (horizontal, vertical) = (horizontal_weight, vertical_weight);
    let corners = [
        (left, top, Arms::new(Empty, vertical, Empty, horizontal)),
        (right, top, Arms::new(Empty, vertical, horizontal, Empty)),
        (left, bottom, Arms::new(vertical, Empty, Empty, horizontal)),
        (right, bottom, Arms::new(vertical, Empty, horizontal, Empty)),
    ];
    let corner_paint = corner_paint(top_and_bottom_paint, side_paint);
    for (corner_x, corner_y, arms) in corners {
        if let (Some(column), Some(row)) = (
            position_on_grid(corner_x, width),
            position_on_grid(corner_y, height),
        ) {
            draw_line_cell(target, column, row, Contribution::same(arms), corner_paint);
        }
    }
}

/// Corners are round only when both edges are, so a lone rounded style falls back to single.
fn corner_paint(top_and_bottom_paint: LinePaint, side_paint: LinePaint) -> LinePaint {
    let style = match (top_and_bottom_paint.style, side_paint.style) {
        (LineStyle::Rounded, LineStyle::Rounded) => LineStyle::Rounded,
        (LineStyle::Rounded, _) => LineStyle::Single,
        (style, _) => style,
    };
    LinePaint {
        style,
        ..top_and_bottom_paint
    }
}

fn draw_line_cell<T: DrawTarget + ?Sized>(
    target: &mut T,
    x: u32,
    y: u32,
    contribution: Contribution,
    paint: LinePaint,
) {
    let position = cell_position(x, y);
    let Some(existing) = target.get(position).copied() else {
        return;
    };
    let existing_arms = decode_glyph(existing.glyph());
    let drawn = if existing_arms.is_some() {
        contribution.when_joining
    } else {
        contribution.when_alone
    };
    let merged = existing_arms.map_or(drawn, |old| old.merged_with(drawn));
    let glyph = glyph_for_merged_arms(merged, existing_arms, drawn, paint.style, existing.glyph());
    target.set(position, paint.paint.apply(existing, Some(glyph)));
}

fn glyph_for_merged_arms(
    merged: Arms,
    existing_arms: Option<Arms>,
    drawn: Arms,
    style: LineStyle,
    existing_glyph: char,
) -> char {
    if style == LineStyle::Rounded
        && let Some(rounded) = merged.rounded_corner_glyph()
    {
        return rounded;
    }
    // The line adds nothing, so keep the glyph as drawn (for example a rounded corner).
    if existing_arms == Some(merged) {
        return existing_glyph;
    }
    encode_arms(merged).unwrap_or_else(|| {
        glyph_for_arms_without_glyph(merged, drawn, style.weight(), existing_glyph)
    })
}

#[cfg(test)]
mod tests {
    use bevy::ecs::system::RunSystemOnce;

    use super::*;
    use crate::terminal::grid::{DirtyCells, GlyphTint, GridWriter, PendingCells, TerminalGrid};

    const STYLES: [LineStyle; 3] = [LineStyle::Single, LineStyle::Double, LineStyle::Heavy];

    #[test]
    fn set_background_changes_only_the_background_and_reports_the_grid_edge() {
        let mut canvas = GridCanvas::new(2, 1, Cell::new('K', Color::WHITE, Color::BLACK));
        let tint = Color::srgba(0.2, 0.8, 0.2, 0.5);
        assert!(canvas.set_background(IVec2::new(1, 0), tint));
        assert_eq!(
            canvas.get(IVec2::new(1, 0)),
            Some(&Cell::new('K', Color::WHITE, tint))
        );
        assert_eq!(
            canvas.get(IVec2::ZERO),
            Some(&Cell::new('K', Color::WHITE, Color::BLACK))
        );
        assert!(!canvas.set_background(IVec2::new(2, 0), tint));
        assert!(!canvas.set_background(IVec2::new(-1, 0), tint));
    }

    #[test]
    fn a_rectangle_converts_to_and_from_a_position_and_a_size() {
        let rectangle = CellRectangle::from_position_and_size(IVec2::new(-3, 4), UVec2::new(5, 6));
        assert_eq!(rectangle, CellRectangle::new(-3, 4, 5, 6));
        assert_eq!(rectangle.position(), IVec2::new(-3, 4));
        assert_eq!(rectangle.size(), UVec2::new(5, 6));
    }

    #[test]
    fn inset_shrinks_every_side_and_never_underflows() {
        let rectangle = CellRectangle::new(2, 3, 10, 6);
        assert_eq!(rectangle.inset(0), rectangle);
        assert_eq!(rectangle.inset(1), CellRectangle::new(3, 4, 8, 4));
        assert_eq!(rectangle.inset(3), CellRectangle::new(5, 6, 4, 0));
        assert_eq!(rectangle.inset(100), CellRectangle::new(102, 103, 0, 0));
        assert_eq!(CellRectangle::new(0, 0, 0, 0).inset(1).size(), UVec2::ZERO);
        let far = CellRectangle::new(i32::MAX, i32::MIN, u32::MAX, u32::MAX).inset(u32::MAX);
        assert_eq!(far, CellRectangle::new(i32::MAX, i32::MAX, 0, 0));
        let huge = CellRectangle::new(i32::MIN, i32::MIN, u32::MAX, u32::MAX).inset(1);
        assert_eq!(
            huge,
            CellRectangle::new(i32::MIN + 1, i32::MIN + 1, u32::MAX - 2, u32::MAX - 2)
        );
    }

    #[test]
    fn contains_includes_every_edge_cell_and_nothing_outside() {
        let rectangle = CellRectangle::new(2, 3, 4, 2);
        for (x, y, inside) in [
            (2, 3, true),
            (5, 4, true),
            (1, 3, false),
            (6, 3, false),
            (2, 2, false),
            (2, 5, false),
        ] {
            assert_eq!(rectangle.contains(IVec2::new(x, y)), inside, "{x},{y}");
        }
        assert!(!CellRectangle::new(2, 3, 0, 5).contains(IVec2::new(2, 3)));
        assert!(!CellRectangle::new(2, 3, 5, 0).contains(IVec2::new(2, 3)));
    }

    #[test]
    fn contains_never_overflows_at_the_far_ends() {
        let everything = CellRectangle::new(i32::MIN, i32::MIN, u32::MAX, u32::MAX);
        assert!(everything.contains(IVec2::MIN));
        assert!(everything.contains(IVec2::splat(i32::MAX - 1)));
        assert!(!everything.contains(IVec2::MAX));
        let corner = CellRectangle::new(i32::MAX, i32::MAX, u32::MAX, u32::MAX);
        assert!(corner.contains(IVec2::MAX));
        assert!(!corner.contains(IVec2::new(i32::MAX - 1, i32::MAX)));
    }

    #[test]
    fn split_columns_gives_the_left_part_first_and_the_rest_to_the_right() {
        let rectangle = CellRectangle::new(2, 3, 10, 4);
        assert_eq!(
            rectangle.split_columns(3),
            (
                CellRectangle::new(2, 3, 3, 4),
                CellRectangle::new(5, 3, 7, 4)
            )
        );
        assert_eq!(
            rectangle.split_columns(0),
            (CellRectangle::new(2, 3, 0, 4), rectangle)
        );
        assert_eq!(
            rectangle.split_columns(10),
            (rectangle, CellRectangle::new(12, 3, 0, 4))
        );
        assert_eq!(
            rectangle.split_columns(99),
            (rectangle, CellRectangle::new(12, 3, 0, 4))
        );
        let far = CellRectangle::new(i32::MAX, 0, u32::MAX, 1).split_columns(u32::MAX);
        assert_eq!(far.1, CellRectangle::new(i32::MAX, 0, 0, 1));
    }

    #[test]
    fn split_rows_gives_the_top_part_first_and_the_rest_to_the_bottom() {
        let rectangle = CellRectangle::new(2, 3, 4, 10);
        assert_eq!(
            rectangle.split_rows(3),
            (
                CellRectangle::new(2, 3, 4, 3),
                CellRectangle::new(2, 6, 4, 7)
            )
        );
        assert_eq!(
            rectangle.split_rows(0),
            (CellRectangle::new(2, 3, 4, 0), rectangle)
        );
        assert_eq!(
            rectangle.split_rows(99),
            (rectangle, CellRectangle::new(2, 13, 4, 0))
        );
        let far = CellRectangle::new(0, i32::MAX, 1, u32::MAX).split_rows(u32::MAX);
        assert_eq!(far.1, CellRectangle::new(0, i32::MAX, 1, 0));
    }

    #[test]
    fn from_corners_includes_both_corners_in_any_order() {
        let expected = CellRectangle::new(-1, 2, 5, 3);
        assert_eq!(
            CellRectangle::from_corners(IVec2::new(-1, 2), IVec2::new(3, 4)),
            expected
        );
        assert_eq!(
            CellRectangle::from_corners(IVec2::new(3, 4), IVec2::new(-1, 2)),
            expected
        );
        assert_eq!(
            CellRectangle::from_corners(IVec2::new(-1, 4), IVec2::new(3, 2)),
            expected
        );
        assert_eq!(
            CellRectangle::from_corners(IVec2::new(7, 7), IVec2::new(7, 7)),
            CellRectangle::new(7, 7, 1, 1)
        );
        assert_eq!(
            CellRectangle::from_corners(IVec2::MIN, IVec2::MAX),
            CellRectangle::new(i32::MIN, i32::MIN, u32::MAX, u32::MAX)
        );
    }

    #[test]
    fn row_is_one_tall_and_past_the_end_is_empty() {
        let rectangle = CellRectangle::new(2, 3, 4, 2);
        assert_eq!(rectangle.row(0), CellRectangle::new(2, 3, 4, 1));
        assert_eq!(rectangle.row(1), CellRectangle::new(2, 4, 4, 1));
        assert_eq!(rectangle.row(2), CellRectangle::new(2, 5, 4, 0));
        assert_eq!(CellRectangle::new(2, 3, 4, 0).row(0).height, 0);
        assert_eq!(
            rectangle.row(usize::MAX),
            CellRectangle::new(2, i32::MAX, 4, 0)
        );
        let bottom = CellRectangle::new(0, i32::MAX, 1, u32::MAX);
        assert_eq!(bottom.row(0), CellRectangle::new(0, i32::MAX, 1, 1));
        assert_eq!(bottom.row(5), CellRectangle::new(0, i32::MAX, 1, 0));
    }

    #[test]
    fn row_of_and_row_contains_agree_on_every_cell() {
        let rectangles = [
            CellRectangle::new(2, 3, 4, 2),
            CellRectangle::new(0, 0, 0, 3),
            CellRectangle::new(0, i32::MAX - 1, 2, u32::MAX),
            CellRectangle::new(0, i32::MAX, 1, u32::MAX),
        ];
        for rectangle in rectangles {
            for y in [i32::MIN, 0, 2, 3, 4, 5, 6, i32::MAX - 1, i32::MAX] {
                for x in [0, 2, 5, 6] {
                    let position = IVec2::new(x, y);
                    for index in 0..8 {
                        assert_eq!(
                            rectangle.row_of(position) == Some(index),
                            rectangle.row(index).contains(position),
                            "{rectangle:?} row {index} at {position}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn row_of_gives_the_row_index_inside_and_none_outside() {
        let rectangle = CellRectangle::new(2, 3, 4, 2);
        assert_eq!(rectangle.row_of(IVec2::new(2, 3)), Some(0));
        assert_eq!(rectangle.row_of(IVec2::new(5, 4)), Some(1));
        assert_eq!(rectangle.row_of(IVec2::new(6, 4)), None);
        assert_eq!(rectangle.row_of(IVec2::new(2, 5)), None);
        assert_eq!(
            CellRectangle::new(2, 3, 4, 0).row_of(IVec2::new(2, 3)),
            None
        );
        let everything = CellRectangle::new(i32::MIN, i32::MIN, u32::MAX, u32::MAX);
        let last_row = usize::try_from(u32::MAX - 1).ok();
        assert_eq!(everything.row_of(IVec2::splat(i32::MAX - 1)), last_row);
        assert_eq!(everything.row_of(IVec2::MAX), None);
    }

    fn blank_canvas(width: u32, height: u32) -> GridCanvas {
        GridCanvas::new(width, height, Cell::default())
    }

    fn row_text(canvas: &GridCanvas, y: u32) -> String {
        (0..canvas.width())
            .map(|x| {
                canvas
                    .get(cell_position(x, y))
                    .map_or('?', |cell| cell.glyph())
            })
            .collect()
    }

    fn all_rows(canvas: &GridCanvas) -> Vec<String> {
        (0..canvas.height()).map(|y| row_text(canvas, y)).collect()
    }

    fn marked_cell(glyph: char) -> Cell {
        Cell::new(glyph, Color::WHITE, Color::BLACK)
    }

    const MARKED_PAINT: CellPaint = CellPaint::new(Color::WHITE, Color::BLACK);

    fn draw_box_with(canvas: &mut GridCanvas, rectangle: CellRectangle, style: LineStyle) {
        canvas.draw_box(rectangle, style, MARKED_PAINT);
    }

    fn horizontal_line_with(
        canvas: &mut GridCanvas,
        x: i32,
        y: i32,
        length: u32,
        style: LineStyle,
    ) {
        let start = IVec2::new(x, y);
        canvas.draw_horizontal_line(start, length, style, MARKED_PAINT);
    }

    fn vertical_line_with(canvas: &mut GridCanvas, x: i32, y: i32, length: u32, style: LineStyle) {
        let start = IVec2::new(x, y);
        canvas.draw_vertical_line(start, length, style, MARKED_PAINT);
    }

    #[test]
    fn table_has_the_expected_size_and_unique_entries() {
        assert_eq!(PLAIN_GLYPHS.len(), 109);
        for (index, (glyph, arms)) in PLAIN_GLYPHS.iter().enumerate() {
            for (other_glyph, other_arms) in &PLAIN_GLYPHS[index + 1..] {
                assert_ne!(glyph, other_glyph);
                assert_ne!(arms, other_arms, "{glyph} and {other_glyph} share arms");
            }
        }
    }

    #[test]
    fn every_plain_glyph_round_trips() {
        for &(glyph, arms) in PLAIN_GLYPHS {
            assert_eq!(decode_glyph(glyph), Some(arms), "decode {glyph}");
            assert_eq!(encode_arms(arms), Some(glyph), "encode {glyph}");
        }
    }

    #[test]
    fn rounded_corners_decode_like_single_corners() {
        for (rounded, square) in [('╭', '┌'), ('╮', '┐'), ('╯', '┘'), ('╰', '└')] {
            assert_eq!(decode_glyph(rounded), decode_glyph(square));
            let arms = decode_glyph(rounded).expect("rounded corner decodes");
            assert_eq!(encode_arms(arms), Some(square));
            assert_eq!(arms.rounded_corner_glyph(), Some(rounded));
        }
    }

    #[test]
    fn single_axis_arms_without_a_glyph_become_a_full_line_in_the_new_weight() {
        let cases = [
            (Arms::new(Empty, Empty, Double, Empty), Double, '═'),
            (Arms::new(Empty, Empty, Empty, Double), Double, '═'),
            (Arms::new(Double, Empty, Empty, Empty), Double, '║'),
            (Arms::new(Empty, Double, Empty, Empty), Double, '║'),
            (Arms::new(Empty, Empty, Heavy, Double), Heavy, '━'),
            (Arms::new(Heavy, Double, Empty, Empty), Heavy, '┃'),
        ];
        for (merged, weight, expected) in cases {
            let glyph = glyph_for_arms_without_glyph(merged, merged, weight, '╴');
            assert_eq!(glyph, expected, "{merged:?}");
        }
    }

    #[test]
    fn a_double_line_end_over_a_half_line_joins_it_with_a_custom_junction() {
        let mut canvas = blank_canvas(3, 1);
        canvas.set(IVec2::ZERO, marked_cell('╴'));
        horizontal_line_with(&mut canvas, 0, 0, 3, LineStyle::Double);
        // Single left, double right.
        assert_eq!(row_text(&canvas, 0), "\u{F0006}══");
    }

    #[test]
    fn other_characters_do_not_decode() {
        for glyph in ['a', ' ', '▒', '┄', '╌', '╱', '╳'] {
            assert_eq!(decode_glyph(glyph), None, "{glyph}");
        }
    }

    fn expected_center(horizontal: LineStyle, vertical: LineStyle) -> char {
        use LineStyle::{Double, Heavy, Single};
        match (horizontal, vertical) {
            (Single, Single) => '┼',
            (Single, Double) => '╫',
            (Single, Heavy) => '╂',
            (Double, Single) => '╪',
            (Double, Double) => '╬',
            (Heavy, Single) => '┿',
            (Heavy, Heavy) => '╋',
            // Custom junctions: heavy up and down with double left and right, and the reverse.
            (Double, Heavy) => '\u{F00FA}',
            (Heavy, Double) => '\u{F00AF}',
            _ => unreachable!("only plain styles are tested"),
        }
    }

    fn every_arm_set() -> impl Iterator<Item = Arms> {
        let weights = [Empty, Light, Double, Heavy];
        weights.into_iter().flat_map(move |up| {
            weights.into_iter().flat_map(move |down| {
                weights.into_iter().flat_map(move |left| {
                    weights
                        .into_iter()
                        .map(move |right| Arms::new(up, down, left, right))
                })
            })
        })
    }

    #[test]
    fn custom_junctions_cover_every_missing_double_mix_and_round_trip() {
        let custom: Vec<Arms> = every_arm_set()
            .filter(|&arms| is_custom_junction(arms))
            .collect();
        assert_eq!(custom.len(), 142);
        for arms in custom {
            assert_eq!(plain_glyph_for(arms), None, "{arms:?} has a Unicode glyph");
            let glyph = encode_arms(arms).expect("custom junction encodes");
            let code_point = u32::from(glyph);
            assert!(
                (CUSTOM_JUNCTION_FIRST..CUSTOM_JUNCTION_FIRST + CUSTOM_JUNCTION_RANGE_LENGTH)
                    .contains(&code_point),
                "{arms:?} encodes outside the custom range"
            );
            assert_eq!(decode_glyph(glyph), Some(arms), "{arms:?} round trip");
        }
    }

    #[test]
    fn custom_junction_code_points_follow_the_arm_formula() {
        let cases = [
            (Arms::new(Light, Double, Empty, Double), '\u{F0062}'),
            (Arms::new(Heavy, Double, Empty, Empty), '\u{F00E0}'),
            (Arms::new(Empty, Empty, Double, Heavy), '\u{F000B}'),
        ];
        for (arms, expected) in cases {
            assert_eq!(encode_arms(arms), Some(expected), "{arms:?}");
        }
    }

    fn weight_named(name: &str) -> ArmWeight {
        match name {
            "empty" => Empty,
            "light" => Light,
            "double" => Double,
            "heavy" => Heavy,
            other => panic!("README table has unknown weight {other:?}"),
        }
    }

    /// Font makers follow the README table, so it must list exactly the custom junctions the
    /// helpers draw, each with the arms it decodes to.
    #[test]
    fn readme_custom_junction_table_matches_the_code() {
        let readme = include_str!("../../README.md");
        let mut documented = Vec::new();
        for row in readme.lines().filter(|line| line.starts_with("| U+F")) {
            let columns: Vec<&str> = row.split('|').map(str::trim).collect();
            let code_point = u32::from_str_radix(&columns[1]["U+".len()..], 16).unwrap();
            let glyph = char::from_u32(code_point).unwrap();
            let arms = Arms::new(
                weight_named(columns[2]),
                weight_named(columns[3]),
                weight_named(columns[4]),
                weight_named(columns[5]),
            );
            assert_eq!(decode_glyph(glyph), Some(arms), "README row {row}");
            documented.push(glyph);
        }
        let mut expected: Vec<char> = every_arm_set()
            .filter(|&arms| is_custom_junction(arms))
            .filter_map(encode_arms)
            .collect();
        expected.sort_unstable();
        assert_eq!(documented, expected);
    }

    #[test]
    fn unused_custom_code_points_do_not_decode() {
        // All empty, all light (Unicode ┼), and a lone double half-line.
        for glyph in ['\u{F0000}', '\u{F0055}', '\u{F0002}', '\u{F0100}'] {
            assert_eq!(decode_glyph(glyph), None, "{glyph:?}");
        }
    }

    #[test]
    fn a_line_drawn_over_a_custom_junction_merges_with_it() {
        let mut canvas = blank_canvas(3, 3);
        vertical_line_with(&mut canvas, 1, 0, 3, LineStyle::Heavy);
        horizontal_line_with(&mut canvas, 0, 1, 2, LineStyle::Double);
        assert_eq!(
            canvas.get(IVec2::new(1, 1)).map(|cell| cell.glyph()),
            Some('\u{F00F8}')
        );
        horizontal_line_with(&mut canvas, 1, 1, 2, LineStyle::Double);
        assert_eq!(
            canvas.get(IVec2::new(1, 1)).map(|cell| cell.glyph()),
            Some('\u{F00FA}')
        );
    }

    #[test]
    fn every_style_pair_crosses_into_the_expected_glyph_in_both_orders() {
        for horizontal in STYLES {
            for vertical in STYLES {
                let mut horizontal_last = blank_canvas(3, 3);
                vertical_line_with(&mut horizontal_last, 1, 0, 3, vertical);
                horizontal_line_with(&mut horizontal_last, 0, 1, 3, horizontal);
                let mut vertical_last = blank_canvas(3, 3);
                horizontal_line_with(&mut vertical_last, 0, 1, 3, horizontal);
                vertical_line_with(&mut vertical_last, 1, 0, 3, vertical);
                let center =
                    |canvas: &GridCanvas| canvas.get(IVec2::new(1, 1)).map(|cell| cell.glyph());
                assert_eq!(
                    center(&horizontal_last),
                    Some(expected_center(horizontal, vertical)),
                    "{horizontal:?} drawn last over {vertical:?}"
                );
                assert_eq!(
                    center(&vertical_last),
                    Some(expected_center(horizontal, vertical)),
                    "{vertical:?} drawn last over {horizontal:?}"
                );
            }
        }
    }

    #[test]
    fn a_line_over_empty_space_is_full_width_and_replaces_text() {
        let mut canvas = blank_canvas(5, 1);
        canvas.write_text(
            IVec2::ZERO,
            "abcde",
            CellPaint::new(Color::WHITE, Color::BLACK),
        );
        horizontal_line_with(&mut canvas, 0, 0, 5, LineStyle::Double);
        assert_eq!(row_text(&canvas, 0), "═════");
    }

    #[test]
    fn single_box_outline_leaves_the_interior_alone() {
        let mut canvas = blank_canvas(6, 4);
        canvas.set(IVec2::new(2, 1), marked_cell('x'));
        draw_box_with(
            &mut canvas,
            CellRectangle::new(0, 0, 5, 4),
            LineStyle::Single,
        );
        assert_eq!(all_rows(&canvas), ["┌───┐ ", "│ x │ ", "│   │ ", "└───┘ "]);
    }

    #[test]
    fn each_style_draws_its_own_box() {
        let expected = [
            (LineStyle::Double, ["╔═╗", "║ ║", "╚═╝"]),
            (LineStyle::Heavy, ["┏━┓", "┃ ┃", "┗━┛"]),
            (LineStyle::Rounded, ["╭─╮", "│ │", "╰─╯"]),
        ];
        for (style, rows) in expected {
            let mut canvas = blank_canvas(3, 3);
            draw_box_with(&mut canvas, CellRectangle::new(0, 0, 3, 3), style);
            assert_eq!(all_rows(&canvas), rows, "{style:?}");
        }
    }

    #[test]
    fn thin_boxes_degrade_to_lines_and_empty_boxes_draw_nothing() {
        let mut canvas = blank_canvas(4, 3);
        draw_box_with(
            &mut canvas,
            CellRectangle::new(0, 0, 4, 1),
            LineStyle::Single,
        );
        draw_box_with(
            &mut canvas,
            CellRectangle::new(0, 1, 1, 2),
            LineStyle::Single,
        );
        draw_box_with(
            &mut canvas,
            CellRectangle::new(2, 1, 0, 2),
            LineStyle::Single,
        );
        draw_box_with(
            &mut canvas,
            CellRectangle::new(2, 1, 2, 0),
            LineStyle::Single,
        );
        assert_eq!(all_rows(&canvas), ["────", "│   ", "│   "]);
    }

    #[test]
    fn a_divider_joins_the_box_with_t_glyphs() {
        let mut canvas = blank_canvas(7, 4);
        draw_box_with(
            &mut canvas,
            CellRectangle::new(0, 0, 7, 4),
            LineStyle::Single,
        );
        horizontal_line_with(&mut canvas, 0, 2, 7, LineStyle::Single);
        assert_eq!(row_text(&canvas, 2), "├─────┤");
    }

    #[test]
    fn mixed_dividers_pick_the_mixed_t_glyphs() {
        let mut double_box = blank_canvas(7, 4);
        draw_box_with(
            &mut double_box,
            CellRectangle::new(0, 0, 7, 4),
            LineStyle::Double,
        );
        horizontal_line_with(&mut double_box, 0, 2, 7, LineStyle::Single);
        assert_eq!(row_text(&double_box, 2), "╟─────╢");

        let mut single_box = blank_canvas(7, 4);
        draw_box_with(
            &mut single_box,
            CellRectangle::new(0, 0, 7, 4),
            LineStyle::Single,
        );
        horizontal_line_with(&mut single_box, 0, 2, 7, LineStyle::Double);
        assert_eq!(row_text(&single_box, 2), "╞═════╡");

        let mut vertical = blank_canvas(5, 3);
        draw_box_with(
            &mut vertical,
            CellRectangle::new(0, 0, 5, 3),
            LineStyle::Single,
        );
        vertical_line_with(&mut vertical, 2, 0, 3, LineStyle::Heavy);
        assert_eq!(row_text(&vertical, 0), "┌─┰─┐");
        assert_eq!(row_text(&vertical, 2), "└─┸─┘");
    }

    #[test]
    fn rounded_corners_survive_merging_and_other_cells_use_normal_glyphs() {
        let mut canvas = blank_canvas(5, 3);
        draw_box_with(
            &mut canvas,
            CellRectangle::new(0, 0, 5, 3),
            LineStyle::Single,
        );
        draw_box_with(
            &mut canvas,
            CellRectangle::new(0, 0, 5, 3),
            LineStyle::Rounded,
        );
        assert_eq!(all_rows(&canvas), ["╭───╮", "│   │", "╰───╯"]);
    }

    #[test]
    fn a_rounded_line_across_a_single_box_makes_plain_t_and_cross_glyphs() {
        let mut canvas = blank_canvas(5, 3);
        draw_box_with(
            &mut canvas,
            CellRectangle::new(0, 0, 5, 3),
            LineStyle::Single,
        );
        horizontal_line_with(&mut canvas, 0, 1, 5, LineStyle::Rounded);
        vertical_line_with(&mut canvas, 2, 0, 3, LineStyle::Rounded);
        assert_eq!(all_rows(&canvas), ["┌─┬─┐", "├─┼─┤", "└─┴─┘"]);
    }

    #[test]
    fn fill_rectangle_clips_at_the_grid_edges() {
        let mut canvas = blank_canvas(4, 3);
        canvas.fill_rectangle(CellRectangle::new(2, 1, 10, 10), 'x', MARKED_PAINT);
        assert_eq!(all_rows(&canvas), ["    ", "  xx", "  xx"]);
    }

    #[test]
    fn fill_rectangle_outside_or_huge_never_panics() {
        let mut canvas = blank_canvas(4, 3);
        canvas.fill_rectangle(CellRectangle::new(10, 10, 3, 3), 'x', MARKED_PAINT);
        canvas.fill_rectangle(CellRectangle::new(i32::MAX - 1, 0, 5, 5), 'x', MARKED_PAINT);
        canvas.fill_rectangle(
            CellRectangle::new(0, i32::MAX, u32::MAX, u32::MAX),
            'x',
            MARKED_PAINT,
        );
        canvas.fill_rectangle(CellRectangle::new(0, 0, 0, 5), 'x', MARKED_PAINT);
        assert_eq!(all_rows(&canvas), ["    ", "    ", "    "]);
        canvas.fill_rectangle(
            CellRectangle::new(1, 1, u32::MAX, u32::MAX),
            'x',
            MARKED_PAINT,
        );
        assert_eq!(all_rows(&canvas), ["    ", " xxx", " xxx"]);
    }

    #[test]
    fn a_foreground_only_box_keeps_the_background_under_it() {
        let tinted = Color::srgb(0.0, 0.5, 0.0);
        let mut canvas = GridCanvas::new(3, 3, Cell::new('.', Color::WHITE, tinted));
        let red = Color::srgb(1.0, 0.0, 0.0);
        canvas.draw_box(
            CellRectangle::new(0, 0, 3, 3),
            LineStyle::Single,
            CellPaint::foreground(red),
        );
        let corner = canvas.get(IVec2::ZERO).copied().expect("corner exists");
        assert_eq!(corner.glyph(), '┌');
        assert_eq!(corner.foreground(), red);
        assert_eq!(corner.background(), tinted);
        assert_eq!(
            canvas.get(IVec2::new(1, 1)).map(|cell| cell.background()),
            Some(tinted)
        );
    }

    #[test]
    fn a_background_only_fill_writes_the_glyph_and_keeps_the_foreground() {
        let green = Color::srgb(0.0, 1.0, 0.0);
        let mut canvas = blank_canvas(2, 1);
        canvas.fill_rectangle(
            CellRectangle::new(0, 0, 2, 1),
            'x',
            CellPaint::background(green),
        );
        let cell = canvas.get(IVec2::ZERO).copied().expect("cell exists");
        assert_eq!(
            (cell.glyph(), cell.foreground(), cell.background()),
            ('x', Color::WHITE, green)
        );
    }

    #[test]
    fn a_new_glyph_over_own_colors_resets_the_tint() {
        let mut canvas = GridCanvas::new(
            1,
            1,
            Cell::new('a', Color::WHITE, Color::BLACK).with_tint(GlyphTint::OwnColors),
        );
        canvas.fill_rectangle(CellRectangle::new(0, 0, 1, 1), 'b', CellPaint::default());
        assert_eq!(
            canvas.get(IVec2::ZERO).map(|cell| cell.tint()),
            Some(GlyphTint::Foreground)
        );
    }

    #[test]
    fn lines_and_boxes_clip_without_panicking() {
        let mut canvas = blank_canvas(4, 3);
        horizontal_line_with(&mut canvas, i32::MAX - 1, 0, 10, LineStyle::Single);
        vertical_line_with(&mut canvas, 0, i32::MAX, u32::MAX, LineStyle::Single);
        draw_box_with(
            &mut canvas,
            CellRectangle::new(i32::MAX, i32::MAX, u32::MAX, 9),
            LineStyle::Heavy,
        );
        assert_eq!(all_rows(&canvas), ["    ", "    ", "    "]);
        horizontal_line_with(&mut canvas, 0, 0, u32::MAX, LineStyle::Single);
        draw_box_with(
            &mut canvas,
            CellRectangle::new(2, 1, u32::MAX, u32::MAX),
            LineStyle::Single,
        );
        assert_eq!(all_rows(&canvas), ["────", "  ┌─", "  │ "]);
    }

    fn side_styled_canvas(top_and_bottom: LineStyle, sides: LineStyle) -> GridCanvas {
        let mut canvas = blank_canvas(5, 4);
        canvas.draw_box_with_side_styles(
            CellRectangle::new(0, 0, 5, 4),
            top_and_bottom,
            sides,
            MARKED_PAINT,
        );
        canvas
    }

    fn arms_at(canvas: &GridCanvas, x: u32, y: u32) -> Arms {
        let glyph = canvas
            .get(cell_position(x, y))
            .expect("cell is inside the grid")
            .glyph();
        decode_glyph(glyph).expect("cell holds a box-drawing glyph")
    }

    #[test]
    fn every_ordered_style_pair_gives_corners_with_one_arm_per_axis() {
        use LineStyle::{Double, Heavy, Single};
        for top_and_bottom in [Single, Double, Heavy] {
            for sides in [Single, Double, Heavy] {
                let canvas = side_styled_canvas(top_and_bottom, sides);
                let horizontal = top_and_bottom.weight();
                let vertical = sides.weight();
                let expected = [
                    (0, 0, Arms::new(Empty, vertical, Empty, horizontal)),
                    (4, 0, Arms::new(Empty, vertical, horizontal, Empty)),
                    (0, 3, Arms::new(vertical, Empty, Empty, horizontal)),
                    (4, 3, Arms::new(vertical, Empty, horizontal, Empty)),
                ];
                for (x, y, arms) in expected {
                    assert_eq!(
                        arms_at(&canvas, x, y),
                        arms,
                        "{top_and_bottom:?} top and bottom, {sides:?} sides, corner {x},{y}"
                    );
                }
                let across = Arms::along(Axis::Horizontal, horizontal, horizontal);
                assert_eq!(arms_at(&canvas, 2, 0), across);
                let down = Arms::along(Axis::Vertical, vertical, vertical);
                assert_eq!(arms_at(&canvas, 0, 2), down);
            }
        }
    }

    #[test]
    fn the_same_style_twice_equals_draw_box() {
        for style in [
            LineStyle::Single,
            LineStyle::Double,
            LineStyle::Heavy,
            LineStyle::Rounded,
        ] {
            let mut plain = blank_canvas(5, 4);
            draw_box_with(&mut plain, CellRectangle::new(0, 0, 5, 4), style);
            let styled = side_styled_canvas(style, style);
            assert_eq!(all_rows(&styled), all_rows(&plain), "{style:?}");
        }
    }

    #[test]
    fn side_styles_round_the_corners_only_when_both_are_rounded() {
        let both = side_styled_canvas(LineStyle::Rounded, LineStyle::Rounded);
        assert_eq!(all_rows(&both)[0], "╭───╮");
        assert_eq!(all_rows(&both)[3], "╰───╯");
        let mixed = side_styled_canvas(LineStyle::Rounded, LineStyle::Single);
        assert_eq!(all_rows(&mixed)[0], "┌───┐");
        let heavy = side_styled_canvas(LineStyle::Rounded, LineStyle::Heavy);
        assert_eq!(all_rows(&heavy)[0], "┎───┒");
        assert_eq!(all_rows(&heavy)[3], "┖───┚");
    }

    #[test]
    fn side_styled_boxes_clip_and_degrade_without_panicking() {
        let mut canvas = blank_canvas(4, 3);
        for rectangle in [
            CellRectangle::new(2, 1, 10, 10),
            CellRectangle::new(i32::MAX, i32::MAX, u32::MAX, 9),
            CellRectangle::new(0, 0, 0, 3),
        ] {
            canvas.draw_box_with_side_styles(
                rectangle,
                LineStyle::Double,
                LineStyle::Heavy,
                MARKED_PAINT,
            );
        }
        let mut thin = blank_canvas(4, 3);
        thin.draw_box_with_side_styles(
            CellRectangle::new(0, 0, 4, 1),
            LineStyle::Double,
            LineStyle::Heavy,
            MARKED_PAINT,
        );
        assert_eq!(row_text(&thin, 0), "════");
        thin.draw_box_with_side_styles(
            CellRectangle::new(0, 1, 1, 2),
            LineStyle::Double,
            LineStyle::Heavy,
            MARKED_PAINT,
        );
        assert_eq!(row_text(&thin, 1), "┃   ");
    }

    fn colored_canvas() -> GridCanvas {
        let cell = Cell::new('a', Color::WHITE, Color::srgb(1.0, 0.0, 0.0));
        GridCanvas::new(3, 2, cell)
    }

    #[test]
    fn dim_rectangle_zero_changes_nothing_and_one_gives_black() {
        let mut canvas = colored_canvas();
        let original = *canvas.get(IVec2::ZERO).expect("cell exists");
        canvas.dim_rectangle(CellRectangle::new(0, 0, 3, 2), 0.0);
        assert_eq!(canvas.get(IVec2::new(1, 1)), Some(&original));
        canvas.dim_rectangle(CellRectangle::new(0, 0, 3, 2), 1.0);
        let black = LinearRgba::new(0.0, 0.0, 0.0, 1.0);
        let dimmed = canvas.get(IVec2::new(1, 1)).expect("cell exists");
        assert_eq!(dimmed.glyph(), 'a');
        assert_eq!(LinearRgba::from(dimmed.foreground()), black);
        assert_eq!(LinearRgba::from(dimmed.background()), black);
    }

    #[test]
    fn dim_rectangle_keeps_the_glyph_tint() {
        let mut canvas = colored_canvas();
        let own_colors = canvas
            .get(IVec2::ZERO)
            .expect("cell exists")
            .with_tint(GlyphTint::OwnColors);
        canvas.set(IVec2::ZERO, own_colors);
        canvas.dim_rectangle(CellRectangle::new(0, 0, 1, 1), 0.5);
        let dimmed = canvas.get(IVec2::ZERO).expect("cell exists");
        assert_eq!(dimmed.tint(), GlyphTint::OwnColors);
        assert_ne!(dimmed.foreground(), own_colors.foreground());
    }

    #[test]
    fn dim_rectangle_clamps_the_amount_and_halves_linear_light() {
        let mut half = colored_canvas();
        half.dim_rectangle(CellRectangle::new(0, 0, 3, 2), 0.5);
        let foreground = LinearRgba::from(half.get(IVec2::ZERO).expect("cell exists").foreground());
        assert!((foreground.red - 0.5).abs() < 1e-6 && (foreground.alpha - 1.0).abs() < 1e-6);
        let mut over = colored_canvas();
        over.dim_rectangle(CellRectangle::new(0, 0, 3, 2), 7.0);
        let mut full = colored_canvas();
        full.dim_rectangle(CellRectangle::new(0, 0, 3, 2), 1.0);
        assert_eq!(over.get(IVec2::ZERO), full.get(IVec2::ZERO));
        let mut under = colored_canvas();
        under.dim_rectangle(CellRectangle::new(0, 0, 3, 2), -3.0);
        assert_eq!(under.get(IVec2::ZERO), colored_canvas().get(IVec2::ZERO));
    }

    #[test]
    fn dim_rectangle_clips_at_the_edges_and_survives_huge_rectangles() {
        let mut canvas = colored_canvas();
        canvas.dim_rectangle(CellRectangle::new(2, 1, u32::MAX, u32::MAX), 1.0);
        canvas.dim_rectangle(CellRectangle::new(50, 50, 4, 4), 1.0);
        canvas.dim_rectangle(
            CellRectangle::new(i32::MAX, i32::MAX, u32::MAX, u32::MAX),
            1.0,
        );
        let untouched = colored_canvas();
        assert_eq!(
            canvas.get(IVec2::new(1, 1)),
            untouched.get(IVec2::new(1, 1))
        );
        assert_ne!(
            canvas.get(IVec2::new(2, 1)),
            untouched.get(IVec2::new(2, 1))
        );
    }

    #[test]
    fn writer_records_only_the_cells_that_changed() {
        let mut world = World::new();
        let grid = TerminalGrid::from(blank_canvas(8, 3));
        let entity = world.spawn(grid).id();
        world
            .get_mut::<DirtyCells>(entity)
            .expect("the require adds DirtyCells")
            .mark_clean();
        world
            .run_system_once(|mut writers: Query<GridWriter>| {
                for mut writer in &mut writers {
                    writer.fill_rectangle(CellRectangle::new(1, 1, 2, 1), 'x', MARKED_PAINT);
                    writer.fill_rectangle(CellRectangle::new(1, 1, 2, 1), 'x', MARKED_PAINT);
                    writer.fill_rectangle(
                        CellRectangle::new(6, 2, 9, 9),
                        ' ',
                        CellPaint::default(),
                    );
                    writer.dim_rectangle(CellRectangle::new(0, 0, 0, 0), 1.0);
                }
            })
            .expect("system runs");
        let dirty = world
            .get::<DirtyCells>(entity)
            .expect("grid has DirtyCells");
        assert_eq!(dirty.pending(), &PendingCells::Indices(vec![9, 10]));
    }

    #[test]
    fn dimming_black_cells_records_no_changes_even_twice() {
        let black_cell = Cell::new('a', Color::BLACK, Color::BLACK);
        let mut world = World::new();
        let grid = TerminalGrid::from(GridCanvas::new(3, 2, black_cell));
        let entity = world.spawn(grid).id();
        world
            .get_mut::<DirtyCells>(entity)
            .expect("the require adds DirtyCells")
            .mark_clean();
        world
            .run_system_once(|mut writers: Query<GridWriter>| {
                for mut writer in &mut writers {
                    writer.dim_rectangle(CellRectangle::new(0, 0, 3, 2), 0.5);
                    writer.dim_rectangle(CellRectangle::new(0, 0, 3, 2), 0.5);
                }
            })
            .expect("system runs");
        let dirty = world
            .get::<DirtyCells>(entity)
            .expect("grid has DirtyCells");
        assert_eq!(dirty.pending(), &PendingCells::Indices(Vec::new()));
        let grid = world.get::<TerminalGrid>(entity).expect("grid exists");
        assert_eq!(grid.get(IVec2::ZERO), Some(&black_cell));
    }

    #[test]
    fn dimming_keeps_the_srgba_color_variant() {
        let mut canvas = GridCanvas::new(
            1,
            1,
            Cell::new('a', Color::srgb(0.5, 0.5, 0.5), Color::srgb(1.0, 0.0, 0.0)),
        );
        canvas.dim_rectangle(CellRectangle::new(0, 0, 1, 1), 0.5);
        let cell = canvas.get(IVec2::ZERO).expect("cell exists");
        assert!(matches!(cell.foreground(), Color::Srgba(_)));
        assert!(matches!(cell.background(), Color::Srgba(_)));
        assert_ne!(cell.foreground(), Color::srgb(0.5, 0.5, 0.5));
    }

    #[test]
    fn a_single_line_ending_on_a_double_corner_uses_the_custom_junction() {
        let mut canvas = blank_canvas(3, 3);
        draw_box_with(
            &mut canvas,
            CellRectangle::new(0, 1, 3, 2),
            LineStyle::Double,
        );
        vertical_line_with(&mut canvas, 0, 0, 2, LineStyle::Single);
        // Single up, double down, empty left, double right.
        assert_eq!(row_text(&canvas, 1), "\u{F0062}═╗");
    }

    #[test]
    fn a_single_line_ending_on_a_double_tee_uses_the_custom_junction() {
        let mut canvas = blank_canvas(3, 1);
        canvas.set(IVec2::new(1, 0), marked_cell('╠'));
        horizontal_line_with(&mut canvas, 0, 0, 2, LineStyle::Single);
        // Double up and down, single left, double right.
        assert_eq!(
            canvas.get(IVec2::new(1, 0)).map(|cell| cell.glyph()),
            Some('\u{F00A6}')
        );
    }

    #[test]
    fn a_line_that_adds_no_arm_keeps_a_rounded_corner() {
        let mut canvas = blank_canvas(3, 3);
        draw_box_with(
            &mut canvas,
            CellRectangle::new(0, 0, 3, 3),
            LineStyle::Rounded,
        );
        vertical_line_with(&mut canvas, 0, 1, 2, LineStyle::Single);
        assert_eq!(
            canvas.get(IVec2::new(0, 2)).map(|cell| cell.glyph()),
            Some('╰')
        );
        assert_eq!(all_rows(&canvas), ["╭─╮", "│ │", "╰─╯"]);
    }

    #[test]
    fn a_box_wider_than_the_grid_shows_straight_pieces_at_the_right_edge() {
        let mut canvas = blank_canvas(4, 3);
        draw_box_with(
            &mut canvas,
            CellRectangle::new(0, 0, 6, 3),
            LineStyle::Single,
        );
        assert_eq!(all_rows(&canvas), ["┌───", "│   ", "└───"]);
    }

    #[test]
    fn a_horizontal_line_starting_left_of_the_grid_is_cut_like_a_window() {
        let mut canvas = blank_canvas(3, 1);
        canvas.set(IVec2::ZERO, marked_cell('│'));
        horizontal_line_with(&mut canvas, -3, 0, 5, LineStyle::Single);
        // Offset 3 is interior (a full cross), and offset 4 is the real line end.
        assert_eq!(row_text(&canvas, 0), "┼─ ");
        let mut from_the_edge = blank_canvas(3, 1);
        from_the_edge.set(IVec2::ZERO, marked_cell('│'));
        horizontal_line_with(&mut from_the_edge, 0, 0, 2, LineStyle::Single);
        assert_eq!(row_text(&from_the_edge, 0), "├─ ");
    }

    #[test]
    fn a_vertical_line_starting_above_the_grid_is_cut_like_a_window() {
        let mut canvas = blank_canvas(1, 3);
        canvas.set(IVec2::ZERO, marked_cell('─'));
        vertical_line_with(&mut canvas, 0, -3, 5, LineStyle::Single);
        assert_eq!(all_rows(&canvas), ["┼", "│", " "]);
    }

    #[test]
    fn lines_fully_outside_on_the_left_or_top_draw_nothing() {
        let mut canvas = blank_canvas(4, 3);
        horizontal_line_with(&mut canvas, -10, 0, 10, LineStyle::Single);
        horizontal_line_with(&mut canvas, 0, -1, 4, LineStyle::Single);
        vertical_line_with(&mut canvas, 0, -10, 10, LineStyle::Single);
        vertical_line_with(&mut canvas, -1, 0, 3, LineStyle::Single);
        assert_eq!(all_rows(&canvas), ["    ", "    ", "    "]);
    }

    #[test]
    fn lines_from_the_smallest_position_cover_the_grid_without_walking_billions() {
        let mut canvas = blank_canvas(4, 3);
        horizontal_line_with(&mut canvas, i32::MIN, 1, u32::MAX, LineStyle::Double);
        vertical_line_with(&mut canvas, 2, i32::MIN, u32::MAX, LineStyle::Double);
        assert_eq!(all_rows(&canvas), ["  ║ ", "══╬═", "  ║ "]);
    }

    #[test]
    fn a_box_extending_past_the_left_and_top_edges_keeps_only_its_visible_parts() {
        let mut canvas = blank_canvas(6, 5);
        draw_box_with(
            &mut canvas,
            CellRectangle::new(-2, -1, 5, 4),
            LineStyle::Single,
        );
        assert_eq!(
            all_rows(&canvas),
            ["  │   ", "  │   ", "──┘   ", "      ", "      "]
        );
        let mut above = blank_canvas(5, 3);
        draw_box_with(
            &mut above,
            CellRectangle::new(1, -2, 3, 4),
            LineStyle::Single,
        );
        assert_eq!(all_rows(&above), [" │ │ ", " └─┘ ", "     "]);
    }

    #[test]
    fn a_box_around_the_whole_grid_draws_nothing() {
        let mut canvas = blank_canvas(4, 3);
        draw_box_with(
            &mut canvas,
            CellRectangle::new(i32::MIN, i32::MIN, u32::MAX, u32::MAX),
            LineStyle::Single,
        );
        draw_box_with(
            &mut canvas,
            CellRectangle::new(-1, -1, 6, 5),
            LineStyle::Single,
        );
        assert_eq!(all_rows(&canvas), ["    ", "    ", "    "]);
    }

    #[test]
    fn thin_boxes_starting_off_the_grid_clip_as_lines() {
        let mut canvas = blank_canvas(4, 2);
        draw_box_with(
            &mut canvas,
            CellRectangle::new(-2, 0, 6, 1),
            LineStyle::Single,
        );
        draw_box_with(
            &mut canvas,
            CellRectangle::new(3, -3, 1, 5),
            LineStyle::Single,
        );
        assert_eq!(all_rows(&canvas), ["───┼", "   │"]);
    }

    #[test]
    fn fill_and_dim_rectangles_clip_at_negative_positions() {
        let mut canvas = blank_canvas(4, 3);
        canvas.fill_rectangle(CellRectangle::new(-2, -1, 4, 3), 'x', MARKED_PAINT);
        assert_eq!(all_rows(&canvas), ["xx  ", "xx  ", "    "]);
        canvas.fill_rectangle(
            CellRectangle::new(i32::MIN, i32::MIN, u32::MAX, u32::MAX),
            'y',
            MARKED_PAINT,
        );
        assert_eq!(all_rows(&canvas), ["yyyy", "yyyy", "yyyy"]);
        let mut colored = colored_canvas();
        colored.dim_rectangle(CellRectangle::new(-1, -1, 2, 2), 1.0);
        let untouched = colored_canvas();
        assert_ne!(colored.get(IVec2::ZERO), untouched.get(IVec2::ZERO));
        assert_eq!(
            colored.get(IVec2::new(1, 0)),
            untouched.get(IVec2::new(1, 0))
        );
        assert_eq!(
            colored.get(IVec2::new(0, 1)),
            untouched.get(IVec2::new(0, 1))
        );
    }

    const BAR_FILLED: Color = Color::srgb(0.0, 1.0, 0.0);
    const BAR_EMPTY: Color = Color::srgb(0.0, 0.0, 1.0);

    fn bar_on(
        width: u32,
        height: u32,
        rectangle: CellRectangle,
        direction: BarDirection,
        fill: f32,
    ) -> GridCanvas {
        let mut canvas = blank_canvas(width, height);
        canvas.draw_bar(rectangle, direction, fill, BAR_FILLED, BAR_EMPTY);
        canvas
    }

    fn horizontal_bar(direction: BarDirection, fill: f32) -> GridCanvas {
        bar_on(3, 1, CellRectangle::new(0, 0, 3, 1), direction, fill)
    }

    #[test]
    fn filled_eighths_rounds_to_the_nearest_eighth() {
        assert_eq!(filled_eighths(0.0, 24), 0);
        assert_eq!(filled_eighths(0.5, 24), 12);
        assert_eq!(filled_eighths(0.3, 96), 29);
        assert_eq!(filled_eighths(0.62, 96), 60);
        assert_eq!(filled_eighths(0.45, 48), 22);
        assert_eq!(filled_eighths(0.8, 48), 38);
    }

    #[test]
    fn filled_eighths_shows_a_tiny_fill_and_keeps_almost_full_below_full() {
        assert_eq!(filled_eighths(0.000_001, 24), 1);
        assert_eq!(filled_eighths(0.999, 24), 23);
        assert_eq!(filled_eighths(1.0, 24), 24);
    }

    #[test]
    fn filled_eighths_clamps_out_of_range_and_nan_fills() {
        assert_eq!(filled_eighths(7.0, 24), 24);
        assert_eq!(filled_eighths(f32::INFINITY, 24), 24);
        assert_eq!(filled_eighths(-3.0, 24), 0);
        assert_eq!(filled_eighths(f32::NEG_INFINITY, 24), 0);
        assert_eq!(filled_eighths(f32::NAN, 24), 0);
        assert_eq!(filled_eighths(0.5, 0), 0);
    }

    #[test]
    fn left_to_right_partial_cells_use_left_glyphs_with_filled_foreground() {
        let canvas = horizontal_bar(BarDirection::LeftToRight, 0.5);
        assert_eq!(row_text(&canvas, 0), "█▌ ");
        let partial = canvas.get(IVec2::new(1, 0)).expect("cell exists");
        assert_eq!(partial.foreground(), BAR_FILLED);
        assert_eq!(partial.background(), BAR_EMPTY);
        assert_eq!(
            canvas.get(IVec2::ZERO),
            Some(&Cell::new('█', BAR_FILLED, BAR_EMPTY))
        );
        assert_eq!(
            canvas.get(IVec2::new(2, 0)),
            Some(&Cell::new(' ', BAR_EMPTY, BAR_EMPTY))
        );
    }

    #[test]
    fn every_left_to_right_eighth_has_its_glyph() {
        for (index, glyph) in LEFT_EIGHTHS_GLYPHS.iter().enumerate() {
            let fill = (index + 1) as f32 / 8.0;
            let canvas = bar_on(
                1,
                1,
                CellRectangle::new(0, 0, 1, 1),
                BarDirection::LeftToRight,
                fill,
            );
            assert_eq!(
                canvas.get(IVec2::ZERO).map(|cell| cell.glyph()),
                Some(*glyph)
            );
        }
    }

    #[test]
    fn right_to_left_fills_from_the_right_with_swapped_colors() {
        let canvas = horizontal_bar(BarDirection::RightToLeft, 0.5);
        assert_eq!(row_text(&canvas, 0), " ▌█");
        assert_eq!(
            canvas.get(IVec2::new(2, 0)),
            Some(&Cell::new('█', BAR_FILLED, BAR_EMPTY))
        );
        let partial = canvas.get(IVec2::new(1, 0)).expect("cell exists");
        assert_eq!(partial.foreground(), BAR_EMPTY);
        assert_eq!(partial.background(), BAR_FILLED);
    }

    #[test]
    fn right_to_left_partial_glyph_leaves_the_right_k_eighths_filled() {
        let canvas = bar_on(
            1,
            1,
            CellRectangle::new(0, 0, 1, 1),
            BarDirection::RightToLeft,
            0.125,
        );
        assert_eq!(
            canvas.get(IVec2::ZERO),
            Some(&Cell::new('▉', BAR_EMPTY, BAR_FILLED))
        );
    }

    #[test]
    fn bottom_to_top_fills_from_the_bottom_with_lower_glyphs() {
        let canvas = bar_on(
            1,
            3,
            CellRectangle::new(0, 0, 1, 3),
            BarDirection::BottomToTop,
            0.5,
        );
        assert_eq!(all_rows(&canvas), [" ", "▄", "█"]);
        assert_eq!(
            canvas.get(IVec2::new(0, 1)),
            Some(&Cell::new('▄', BAR_FILLED, BAR_EMPTY))
        );
    }

    #[test]
    fn top_to_bottom_fills_from_the_top_with_swapped_colors() {
        let canvas = bar_on(
            1,
            3,
            CellRectangle::new(0, 0, 1, 3),
            BarDirection::TopToBottom,
            0.5,
        );
        assert_eq!(all_rows(&canvas), ["█", "▄", " "]);
        assert_eq!(
            canvas.get(IVec2::new(0, 1)),
            Some(&Cell::new('▄', BAR_EMPTY, BAR_FILLED))
        );
    }

    #[test]
    fn a_thick_bar_repeats_the_same_cells_across_its_thickness() {
        let canvas = bar_on(
            4,
            3,
            CellRectangle::new(0, 0, 4, 3),
            BarDirection::LeftToRight,
            0.4,
        );
        assert_eq!(all_rows(&canvas), ["█▋  ", "█▋  ", "█▋  "]);
        for y in 1..3 {
            for x in 0..4 {
                assert_eq!(
                    canvas.get(cell_position(x, y)),
                    canvas.get(cell_position(x, 0))
                );
            }
        }
    }

    #[test]
    fn a_bar_partly_off_the_grid_is_clipped_and_keeps_its_position() {
        let canvas = bar_on(
            4,
            2,
            CellRectangle::new(2, 1, 6, 5),
            BarDirection::LeftToRight,
            0.5,
        );
        assert_eq!(all_rows(&canvas), ["    ", "  ██"]);
        let from_the_right = bar_on(
            4,
            1,
            CellRectangle::new(2, 0, 6, 1),
            BarDirection::RightToLeft,
            0.5,
        );
        assert_eq!(row_text(&from_the_right, 0), "    ");
    }

    #[test]
    fn a_bar_starting_left_of_the_grid_keeps_the_partial_cell_where_the_whole_bar_puts_it() {
        // 6 cells at 0.7 fill 34 of 48 eighths: three full cells, then 10 more eighths, so
        // positions 3 is full, position 4 holds 2 eighths, and position 5 is empty.
        let canvas = bar_on(
            4,
            1,
            CellRectangle::new(-3, 0, 6, 1),
            BarDirection::LeftToRight,
            0.7,
        );
        assert_eq!(row_text(&canvas, 0), "█▎  ");
    }

    #[test]
    fn a_bar_starting_above_the_grid_keeps_the_partial_cell_where_the_whole_bar_puts_it() {
        let canvas = bar_on(
            1,
            3,
            CellRectangle::new(0, -2, 1, 6),
            BarDirection::TopToBottom,
            0.7,
        );
        assert_eq!(all_rows(&canvas), ["█", "█", "▆"]);
        assert_eq!(
            canvas.get(IVec2::new(0, 2)),
            Some(&Cell::new('▆', BAR_EMPTY, BAR_FILLED))
        );
    }

    #[test]
    fn a_right_to_left_bar_clipped_on_the_left_counts_from_its_right_edge() {
        let canvas = bar_on(
            3,
            1,
            CellRectangle::new(-2, 0, 6, 1),
            BarDirection::RightToLeft,
            0.3,
        );
        // 14 of 48 eighths fill from the right edge: position 0 is full and position 1 (the
        // grid's last column) holds 6, so the two columns left of it are empty.
        assert_eq!(row_text(&canvas, 0), "  ▎");
        let fuller = bar_on(
            3,
            1,
            CellRectangle::new(-2, 0, 6, 1),
            BarDirection::RightToLeft,
            0.5,
        );
        // 24 eighths: positions 0 to 2 are full, and position 3 (the grid's x = 0) is empty.
        assert_eq!(row_text(&fuller, 0), " ██");
    }

    #[test]
    fn a_bar_fully_off_the_grid_or_empty_or_huge_never_panics() {
        let mut canvas = blank_canvas(4, 2);
        for direction in [
            BarDirection::LeftToRight,
            BarDirection::RightToLeft,
            BarDirection::BottomToTop,
            BarDirection::TopToBottom,
        ] {
            for rectangle in [
                CellRectangle::new(10, 10, 3, 3),
                CellRectangle::new(0, 0, 0, 2),
                CellRectangle::new(0, 0, 4, 0),
                CellRectangle::new(i32::MAX, i32::MAX, u32::MAX, u32::MAX),
                CellRectangle::new(i32::MIN, i32::MIN, 5, 5),
            ] {
                canvas.draw_bar(rectangle, direction, 0.7, BAR_FILLED, BAR_EMPTY);
            }
        }
        assert_eq!(all_rows(&canvas), ["    ", "    "]);
        canvas.draw_bar(
            CellRectangle::new(0, 0, u32::MAX, u32::MAX),
            BarDirection::LeftToRight,
            f32::NAN,
            BAR_FILLED,
            BAR_EMPTY,
        );
        assert_eq!(all_rows(&canvas), ["    ", "    "]);
        canvas.draw_bar(
            CellRectangle::new(0, 0, u32::MAX, 1),
            BarDirection::LeftToRight,
            1.0,
            BAR_FILLED,
            BAR_EMPTY,
        );
        assert_eq!(row_text(&canvas, 0), "████");
    }

    #[test]
    fn writer_lines_record_the_cells_they_change() {
        let mut world = World::new();
        let entity = world.spawn(TerminalGrid::from(blank_canvas(8, 3))).id();
        world
            .get_mut::<DirtyCells>(entity)
            .expect("the require adds DirtyCells")
            .mark_clean();
        world
            .run_system_once(|mut writers: Query<GridWriter>| {
                for mut writer in &mut writers {
                    writer.draw_horizontal_line(
                        IVec2::new(2, 0),
                        3,
                        LineStyle::Single,
                        MARKED_PAINT,
                    );
                }
            })
            .expect("system runs");
        let dirty = world
            .get::<DirtyCells>(entity)
            .expect("grid has DirtyCells");
        assert_eq!(dirty.pending(), &PendingCells::Indices(vec![2, 3, 4]));
        let grid = world.get::<TerminalGrid>(entity).expect("grid exists");
        assert_eq!(
            grid.get(IVec2::new(3, 0)).map(|cell| cell.glyph()),
            Some('─')
        );
    }

    const SCROLL_FILL: char = '.';

    /// A 4 by 3 canvas holding `abcd`, `efgh`, and `ijkl`.
    fn letter_canvas() -> GridCanvas {
        let mut canvas = blank_canvas(4, 3);
        for (y, text) in (0i32..).zip(["abcd", "efgh", "ijkl"]) {
            let row = IVec2::new(0, y);
            canvas.write_text(row, text, CellPaint::new(Color::WHITE, Color::BLACK));
        }
        canvas
    }

    fn scrolled(shift: IVec2) -> Vec<String> {
        let mut canvas = letter_canvas();
        canvas.scroll(shift, marked_cell(SCROLL_FILL));
        all_rows(&canvas)
    }

    fn rectangle_scrolled(rectangle: CellRectangle, shift: IVec2) -> Vec<String> {
        let mut canvas = letter_canvas();
        canvas.scroll_rectangle(rectangle, shift, marked_cell(SCROLL_FILL));
        all_rows(&canvas)
    }

    #[test]
    fn clear_sets_every_cell() {
        let mut canvas = letter_canvas();
        canvas.clear(marked_cell(SCROLL_FILL));
        assert_eq!(all_rows(&canvas), ["....", "....", "...."]);
        let mut empty = blank_canvas(0, 0);
        empty.clear(marked_cell(SCROLL_FILL));
    }

    #[test]
    fn clear_row_leaves_no_old_characters_after_a_shorter_rewrite() {
        let mut canvas = letter_canvas();
        canvas.clear_row(1, marked_cell(SCROLL_FILL));
        canvas.write_text(
            IVec2::new(0, 1),
            "xy",
            CellPaint::new(Color::WHITE, Color::BLACK),
        );
        assert_eq!(all_rows(&canvas), ["abcd", "xy..", "ijkl"]);
    }

    #[test]
    fn clear_row_outside_the_grid_changes_nothing() {
        let mut canvas = letter_canvas();
        for row in [-1, 3, i32::MIN, i32::MAX] {
            canvas.clear_row(row, marked_cell(SCROLL_FILL));
        }
        assert_eq!(all_rows(&canvas), ["abcd", "efgh", "ijkl"]);
        blank_canvas(0, 0).clear_row(0, marked_cell(SCROLL_FILL));
    }

    #[test]
    fn rectangle_edges_and_center_of_a_normal_rectangle() {
        let rectangle = CellRectangle::new(2, 3, 5, 4);
        assert_eq!((rectangle.left(), rectangle.top()), (2, 3));
        assert_eq!((rectangle.right(), rectangle.bottom()), (6, 6));
        assert_eq!(rectangle.center(), IVec2::new(4, 5));
    }

    #[test]
    fn rectangle_edges_of_an_empty_rectangle_have_no_cells() {
        let rectangle = CellRectangle::new(2, 3, 0, 0);
        assert_eq!(rectangle.right(), rectangle.left() - 1);
        assert_eq!(rectangle.bottom(), rectangle.top() - 1);
        assert_eq!(rectangle.center(), IVec2::new(2, 3));
    }

    #[test]
    fn rectangle_edges_of_a_one_cell_rectangle_are_its_corner() {
        let rectangle = CellRectangle::new(-4, 7, 1, 1);
        assert_eq!((rectangle.right(), rectangle.bottom()), (-4, 7));
        assert_eq!(rectangle.center(), IVec2::new(-4, 7));
    }

    #[test]
    fn rectangle_edges_work_at_negative_corners() {
        let rectangle = CellRectangle::new(-10, -6, 4, 2);
        assert_eq!((rectangle.right(), rectangle.bottom()), (-7, -5));
        assert_eq!(rectangle.center(), IVec2::new(-8, -5));
    }

    #[test]
    fn rectangle_edges_clamp_near_the_largest_values() {
        let rectangle = CellRectangle::new(i32::MAX - 1, i32::MAX - 1, u32::MAX, u32::MAX);
        assert_eq!(
            (rectangle.right(), rectangle.bottom()),
            (i32::MAX, i32::MAX)
        );
        assert_eq!(rectangle.center(), IVec2::MAX);
        let smallest = CellRectangle::new(i32::MIN, i32::MIN, 0, 0);
        assert_eq!(smallest.right(), i32::MIN);
    }

    #[test]
    fn scroll_moves_contents_in_each_direction() {
        assert_eq!(scrolled(IVec2::new(1, 0)), [".abc", ".efg", ".ijk"]);
        assert_eq!(scrolled(IVec2::new(-1, 0)), ["bcd.", "fgh.", "jkl."]);
        assert_eq!(scrolled(IVec2::new(0, 1)), ["....", "abcd", "efgh"]);
        assert_eq!(scrolled(IVec2::new(0, -1)), ["efgh", "ijkl", "...."]);
        assert_eq!(scrolled(IVec2::new(1, 1)), ["....", ".abc", ".efg"]);
        assert_eq!(scrolled(IVec2::new(-2, -1)), ["gh..", "kl..", "...."]);
        assert_eq!(scrolled(IVec2::ZERO), ["abcd", "efgh", "ijkl"]);
    }

    #[test]
    fn scroll_by_more_than_the_grid_leaves_only_the_fill() {
        for shift in [
            IVec2::new(4, 0),
            IVec2::new(0, -3),
            IVec2::new(100, 100),
            IVec2::MIN,
            IVec2::MAX,
        ] {
            assert_eq!(scrolled(shift), ["....", "....", "...."], "{shift}");
        }
    }

    #[test]
    fn scroll_rectangle_moves_only_the_cells_inside() {
        assert_eq!(
            rectangle_scrolled(CellRectangle::new(1, 1, 2, 2), IVec2::new(1, 0)),
            ["abcd", "e.fh", "i.jl"]
        );
        assert_eq!(
            rectangle_scrolled(CellRectangle::new(1, 0, 2, 3), IVec2::new(0, -1)),
            ["afgd", "ejkh", "i..l"]
        );
    }

    #[test]
    fn scroll_rectangle_partly_off_the_grid_works_on_the_visible_part() {
        assert_eq!(
            rectangle_scrolled(CellRectangle::new(-1, -1, 3, 3), IVec2::new(1, 0)),
            [".acd", ".egh", "ijkl"]
        );
        assert_eq!(
            rectangle_scrolled(CellRectangle::new(2, 1, 100, 100), IVec2::new(-1, 0)),
            ["abcd", "efh.", "ijl."]
        );
        assert_eq!(
            rectangle_scrolled(
                CellRectangle::new(i32::MIN, i32::MIN, u32::MAX, u32::MAX),
                IVec2::new(1, 0)
            ),
            [".abc", ".efg", ".ijk"]
        );
    }

    #[test]
    fn scroll_rectangle_without_visible_cells_changes_nothing() {
        let unchanged = ["abcd", "efgh", "ijkl"];
        for rectangle in [
            CellRectangle::new(1, 1, 0, 2),
            CellRectangle::new(1, 1, 2, 0),
            CellRectangle::new(10, 10, 3, 3),
            CellRectangle::new(-5, 0, 3, 3),
            CellRectangle::new(i32::MAX, i32::MAX, u32::MAX, u32::MAX),
        ] {
            assert_eq!(
                rectangle_scrolled(rectangle, IVec2::new(1, 1)),
                unchanged,
                "{rectangle:?}"
            );
        }
    }

    #[test]
    fn writer_scroll_records_only_the_cells_that_changed() {
        let mut world = World::new();
        let entity = world.spawn(TerminalGrid::from(letter_canvas())).id();
        world
            .get_mut::<DirtyCells>(entity)
            .expect("the require adds DirtyCells")
            .mark_clean();
        world
            .run_system_once(|mut writers: Query<GridWriter>| {
                for mut writer in &mut writers {
                    writer.scroll_rectangle(
                        CellRectangle::new(0, 0, 2, 1),
                        IVec2::new(1, 0),
                        marked_cell(SCROLL_FILL),
                    );
                }
            })
            .expect("system runs");
        let dirty = world
            .get::<DirtyCells>(entity)
            .expect("grid has DirtyCells");
        // Moving right walks from the right, so index 1 is written before index 0.
        assert_eq!(dirty.pending(), &PendingCells::Indices(vec![1, 0]));
    }
}

#[cfg(test)]
mod text_tests {
    use super::*;
    use crate::terminal::{
        grid::GlyphTint,
        text_layout::BreakMode,
        text_paint::{GradientSpan, TextHighlight},
    };

    const FILL: char = 'x';

    fn canvas(width: u32, height: u32) -> GridCanvas {
        GridCanvas::new(width, height, Cell::new(FILL, Color::WHITE, Color::BLACK))
    }

    const RED: Color = Color::srgb(1.0, 0.0, 0.0);
    const BLUE: Color = Color::srgb(0.0, 0.0, 1.0);
    const GREEN: Color = Color::srgb(0.0, 1.0, 0.0);

    fn style() -> CellPaint {
        CellPaint::new(Color::WHITE, Color::BLACK)
    }

    /// A canvas whose cells hold a space with a blue background, so a kept background shows.
    fn blue_canvas(width: u32, height: u32) -> GridCanvas {
        GridCanvas::new(width, height, Cell::new('.', Color::WHITE, BLUE))
    }

    fn cell_at(canvas: &GridCanvas, x: i32, y: i32) -> Cell {
        canvas.get(IVec2::new(x, y)).copied().unwrap_or_default()
    }

    fn row_text(canvas: &GridCanvas, y: u32) -> String {
        (0..canvas.width())
            .map(|x| {
                canvas
                    .get(cell_position(x, y))
                    .map_or('?', |cell| cell.glyph())
            })
            .collect()
    }

    fn line(x: i32, y: i32, width_cells: u32) -> TextLine {
        TextLine::new(IVec2::new(x, y), width_cells)
    }

    #[test]
    fn wrapped_text_drawn_to_a_two_cell_grid_follows_the_grids_setting() {
        use crate::terminal::cell_style::CellWidth;

        let mut target = GridCanvas::new(8, 2, Cell::new(FILL, Color::WHITE, Color::BLACK))
            .with_wide_characters(WideCharacters::TwoCells);
        // The rules keep their default: the grid's setting is copied in when drawing.
        let mut layout = WrapLayout::default();
        layout.lay_out("中文字", &WrapRules::width(4));
        target.write_wrapped_text(IVec2::ZERO, &layout, style());
        assert_eq!(cell_at(&target, 0, 0).glyph(), '中');
        assert_eq!(cell_at(&target, 0, 0).width(), CellWidth::WideLead);
        assert_eq!(cell_at(&target, 1, 0).width(), CellWidth::WideContinuation);
        assert_eq!(cell_at(&target, 2, 0).glyph(), '文');
        assert_eq!(cell_at(&target, 0, 1).glyph(), '字');
        // The 4-wide block ends at column 3, so column 4 keeps the fill.
        assert_eq!(cell_at(&target, 4, 0).glyph(), FILL);
    }

    #[test]
    fn a_wide_character_cut_by_the_left_edge_blanks_its_continuation_cell() {
        let mut target = GridCanvas::new(6, 1, Cell::new(FILL, Color::WHITE, Color::BLACK))
            .with_wide_characters(WideCharacters::TwoCells);
        target.write_truncated_text(line(-1, 0, 5), "中文", style());
        assert_eq!(cell_at(&target, 0, 0).glyph(), ' ');
        assert_eq!(cell_at(&target, 1, 0).glyph(), '文');
    }

    #[test]
    fn area_is_the_whole_grid() {
        assert_eq!(canvas(7, 3).area(), CellRectangle::new(0, 0, 7, 3));
        assert_eq!(canvas(0, 0).area(), CellRectangle::new(0, 0, 0, 0));
    }

    #[test]
    fn a_window_keeps_the_colors_under_it_and_titles_its_top_edge() {
        let mut target = blue_canvas(10, 5);
        target.draw_window(target.area(), LineStyle::Single, " Hi ");
        let corner = cell_at(&target, 0, 0);
        assert_eq!(corner.glyph(), '┌');
        assert_eq!(corner.background(), BLUE);
        assert_eq!(corner.foreground(), Color::WHITE);
        let title = cell_at(&target, 4, 0);
        assert_eq!(title.glyph(), 'H');
        assert_eq!(title.background(), BLUE);
        // The inside is untouched.
        assert_eq!(cell_at(&target, 5, 2).glyph(), '.');
    }

    #[test]
    fn write_row_cuts_to_the_width_and_clears_the_rest_of_the_row() {
        let mut target = canvas(8, 3);
        let rectangle = CellRectangle::new(2, 1, 4, 2);
        target.write_row(rectangle, 0, "abcdefgh", style());
        let characters: Vec<char> = row_text(&target, 1).chars().collect();
        assert_eq!(characters[..5].iter().collect::<String>(), "xxabc");
        assert_eq!(characters[6..], ['x', 'x']);
        target.write_row(rectangle, 0, "a", style());
        assert_eq!(row_text(&target, 1), "xxa   xx");
        target.write_row(rectangle, 1, "bc", style());
        assert_eq!(row_text(&target, 2), "xxbc  xx");
    }

    #[test]
    fn write_row_outside_the_rectangle_changes_nothing() {
        let mut target = canvas(8, 3);
        let rectangle = CellRectangle::new(2, 1, 4, 2);
        target.write_row(rectangle, 2, "zzz", style());
        target.write_row(rectangle, usize::MAX, "zzz", style());
        target.write_row(CellRectangle::new(2, 1, 0, 2), 0, "zzz", style());
        assert!((0..3).all(|y| row_text(&target, y) == "xxxxxxxx"));
    }

    #[test]
    fn write_row_returns_the_cells_the_text_took() {
        let mut target = canvas(10, 3);
        let rectangle = CellRectangle::new(2, 1, 6, 2);
        assert_eq!(
            target.write_row(rectangle, 0, "abc", style()),
            CellRectangle::new(2, 1, 3, 1)
        );
        assert_eq!(
            target.write_row(rectangle, 1, "abcdefgh", style()),
            CellRectangle::new(2, 2, 6, 1)
        );
    }

    #[test]
    fn write_row_counts_wide_characters_as_two_cells() {
        let mut target = canvas(10, 1).with_wide_characters(WideCharacters::TwoCells);
        let rectangle = CellRectangle::new(0, 0, 8, 1);
        assert_eq!(
            target.write_row(rectangle, 0, "a中b", style()),
            CellRectangle::new(0, 0, 4, 1)
        );
        // The third wide character does not fit beside the ellipsis, so it is dropped.
        let narrow = CellRectangle::new(1, 0, 4, 1);
        assert_eq!(
            target.write_row(narrow, 0, "中中中", style()),
            CellRectangle::new(1, 0, 3, 1)
        );
    }

    #[test]
    fn write_row_returns_an_empty_rectangle_for_empty_text_or_a_missing_row() {
        let mut target = canvas(8, 3);
        let rectangle = CellRectangle::new(2, 1, 4, 2);
        assert!(target.write_row(rectangle, 0, "", style()).is_empty());
        assert!(target.write_row(rectangle, 2, "zzz", style()).is_empty());
        assert!(
            target
                .write_row(CellRectangle::new(2, 1, 0, 2), 0, "zzz", style())
                .is_empty()
        );
    }

    #[test]
    fn a_rectangle_is_empty_when_its_width_or_height_is_zero() {
        assert!(CellRectangle::new(3, 4, 0, 5).is_empty());
        assert!(CellRectangle::new(3, 4, 5, 0).is_empty());
        assert!(!CellRectangle::new(3, 4, 1, 1).is_empty());
    }

    #[test]
    fn write_row_with_the_default_paint_keeps_colors_and_inverts_on_request() {
        let mut target = blue_canvas(4, 1);
        target.write_row(target.area(), 0, "ab", TextPaint::default());
        assert_eq!(cell_at(&target, 0, 0).glyph(), 'a');
        assert_eq!(cell_at(&target, 0, 0).foreground(), Color::WHITE);
        assert_eq!(cell_at(&target, 0, 0).background(), BLUE);
        target.write_row(target.area(), 0, "ab", TextPaint::default().inverted());
        assert_eq!(cell_at(&target, 0, 0).foreground(), BLUE);
        assert_eq!(cell_at(&target, 0, 0).background(), Color::WHITE);
    }

    #[test]
    fn text_width_cells_counts_wide_characters_only_on_a_two_cell_target() {
        let one = canvas(8, 1);
        let two = canvas(8, 1).with_wide_characters(WideCharacters::TwoCells);
        assert_eq!(one.text_width_cells("a中b"), 3);
        assert_eq!(two.text_width_cells("a中b"), 4);
        assert_eq!(two.text_width_cells(""), 0);
    }

    #[test]
    fn styled_wrapped_text_on_a_two_cell_grid_counts_wide_characters() {
        let mut target = GridCanvas::new(8, 2, Cell::new(FILL, Color::WHITE, Color::BLACK))
            .with_wide_characters(WideCharacters::TwoCells);
        let text = StyledText::new("a中中");
        target.write_styled_wrapped_text(IVec2::ZERO, &text, WrapRules::width(4), style());
        assert_eq!(cell_at(&target, 1, 0).glyph(), '中');
        assert_eq!(cell_at(&target, 0, 1).glyph(), '中');
    }

    #[test]
    fn truncated_text_next_to_a_wide_character_leaves_room_for_the_ellipsis() {
        let mut target = GridCanvas::new(8, 1, Cell::new(FILL, Color::WHITE, Color::BLACK))
            .with_wide_characters(WideCharacters::TwoCells);
        target.write_truncated_text(line(0, 0, 4), "ab中中", style());
        assert_eq!(row_text(&target, 0), "ab… xxxx");
    }

    #[test]
    fn truncated_text_that_fits_is_padded_with_spaces() {
        let mut target = canvas(8, 1);
        target.write_truncated_text(line(1, 0, 5), "ab", style());
        assert_eq!(row_text(&target, 0), "xab   xx");
    }

    #[test]
    fn truncated_text_ends_in_the_ellipsis() {
        let mut target = canvas(8, 1);
        target.write_truncated_text(line(0, 0, 5), "abcdefgh", style());
        assert_eq!(row_text(&target, 0), "abcd…xxx");
    }

    #[test]
    fn truncated_text_in_a_window_of_one_shows_only_the_ellipsis() {
        let mut target = canvas(4, 1);
        target.write_truncated_text(line(1, 0, 1), "abc", style());
        assert_eq!(row_text(&target, 0), "x…xx");
    }

    #[test]
    fn truncated_text_in_a_window_of_zero_draws_nothing() {
        let mut target = canvas(4, 1);
        target.write_truncated_text(line(1, 0, 0), "abc", style());
        assert_eq!(row_text(&target, 0), "xxxx");
    }

    #[test]
    fn truncated_text_is_clipped_like_a_window() {
        let mut target = canvas(4, 2);
        target.write_truncated_text(line(-2, 0, 5), "abcdefgh", style());
        assert_eq!(row_text(&target, 0), "cd…x");
        target.write_truncated_text(line(0, 5, 4), "abc", style());
        target.write_truncated_text(line(i32::MAX, 1, 4), "abc", style());
        assert_eq!(row_text(&target, 1), "xxxx");
        // A huge window that starts far left of the grid still reaches it, and holds only spaces.
        target.write_truncated_text(line(i32::MIN, 1, u32::MAX), "abc", style());
        assert_eq!(row_text(&target, 1), "    ");
    }

    #[test]
    fn scrolling_text_that_fits_does_not_scroll() {
        let mut target = canvas(7, 1);
        let scroll = TextScroll::back_and_forth(1.0, 0.0);
        target.write_scrolling_text(line(0, 0, 5), "ab", &scroll, 3.0, style());
        assert_eq!(row_text(&target, 0), "ab   xx");
    }

    #[test]
    fn back_and_forth_text_marks_the_hidden_sides() {
        let scroll = TextScroll::back_and_forth(1.0, 0.0);
        for (seconds, expected) in [(0.0, "abc…"), (2.0, "…de…"), (4.0, "…fgh")] {
            let mut target = canvas(4, 1);
            target.write_scrolling_text(line(0, 0, 4), "abcdefgh", &scroll, seconds, style());
            assert_eq!(row_text(&target, 0), expected, "at {seconds}");
        }
    }

    #[test]
    fn looping_text_wraps_around_after_the_gap() {
        let scroll = TextScroll::looping(1.0, 0.0, 2);
        for (seconds, expected) in [(0.0, "ab…"), (1.0, "…cd"), (4.0, "… …")] {
            let mut target = canvas(3, 1);
            target.write_scrolling_text(line(0, 0, 3), "abcd", &scroll, seconds, style());
            assert_eq!(row_text(&target, 0), expected, "at {seconds}");
        }
    }

    #[test]
    fn scrolling_text_uses_the_ellipsis_of_the_line() {
        let mut target = canvas(4, 1);
        let scroll = TextScroll::back_and_forth(1.0, 0.0);
        let tilde_line = line(0, 0, 4).with_ellipsis('~');
        target.write_scrolling_text(tilde_line, "abcdefgh", &scroll, 0.0, style());
        assert_eq!(row_text(&target, 0), "abc~");
        let mut truncated = canvas(4, 1);
        truncated.write_truncated_text(tilde_line, "abcdefgh", style());
        assert_eq!(row_text(&truncated, 0), "abc~");
    }

    #[test]
    fn wrapped_text_fills_each_line_area_and_leaves_other_cells() {
        let mut layout = WrapLayout::default();
        let text = "the quick brown fox";
        layout.lay_out(text, &WrapRules::width(10));
        let mut target = canvas(12, 4);
        target.write_wrapped_text(IVec2::new(1, 1), &layout, style());
        assert_eq!(row_text(&target, 0), "xxxxxxxxxxxx");
        assert_eq!(row_text(&target, 1), "xthe quick x");
        assert_eq!(row_text(&target, 2), "xbrown fox x");
        assert_eq!(row_text(&target, 3), "xxxxxxxxxxxx");
    }

    #[test]
    fn soft_hyphens_draw_nothing_unless_a_line_breaks_there() {
        let mut layout = WrapLayout::default();
        layout.lay_out("ab\u{AD}cd", &WrapRules::width(6));
        let mut target = canvas(6, 1);
        target.write_wrapped_text(IVec2::ZERO, &layout, style());
        assert_eq!(row_text(&target, 0), "abcd  ");

        layout.lay_out("abc\u{AD}defgh", &WrapRules::width(5));
        let mut target = canvas(5, 2);
        target.write_wrapped_text(IVec2::ZERO, &layout, style());
        assert_eq!(row_text(&target, 0), "abc- ");
        assert_eq!(row_text(&target, 1), "defgh");
    }

    #[test]
    fn zero_width_spaces_draw_nothing() {
        let mut layout = WrapLayout::default();
        layout.lay_out("ab\u{200B}cd", &WrapRules::width(5));
        let mut target = canvas(5, 1);
        target.write_wrapped_text(IVec2::ZERO, &layout, style());
        assert_eq!(row_text(&target, 0), "abcd ");
    }

    #[test]
    fn truncated_wrapped_text_ends_in_the_ellipsis() {
        let mut layout = WrapLayout::default();
        let text = "one two three four";
        layout.lay_out(text, &WrapRules::width(8).with_maximum_lines(2));
        let mut target = canvas(8, 2);
        target.write_wrapped_text(IVec2::ZERO, &layout, style());
        assert_eq!(row_text(&target, 0), "one two ");
        assert_eq!(row_text(&target, 1), "three…  ");
    }

    #[test]
    fn wrapped_text_uses_the_ellipsis_of_the_rules() {
        let mut layout = WrapLayout::default();
        let text = "abcdef";
        layout.lay_out(
            text,
            &WrapRules::width(3).with_maximum_lines(1).with_ellipsis('~'),
        );
        let mut target = canvas(3, 1);
        target.write_wrapped_text(IVec2::ZERO, &layout, style());
        assert_eq!(row_text(&target, 0), "ab~");
    }

    #[test]
    fn wrapped_text_clips_rows_and_columns() {
        let mut layout = WrapLayout::default();
        let text = "the quick brown fox";
        let rules = WrapRules::width(6).with_break_mode(BreakMode::Character);
        layout.lay_out(text, &rules);
        let mut target = canvas(3, 1);
        target.write_wrapped_text(IVec2::new(-3, -1), &layout, style());
        assert_eq!(row_text(&target, 0), " br");
        target.write_wrapped_text(IVec2::new(-3, i32::MAX), &layout, style());
        target.write_wrapped_text(IVec2::new(-3, i32::MIN), &layout, style());
        target.write_wrapped_text(IVec2::new(i32::MAX, 0), &layout, style());
        assert_eq!(row_text(&target, 0), " br");
    }

    #[test]
    fn a_layout_that_was_never_laid_out_draws_nothing() {
        let layout = WrapLayout::default();
        let mut target = canvas(3, 1);
        target.write_wrapped_text(IVec2::ZERO, &layout, style());
        assert_eq!(row_text(&target, 0), "xxx");
    }

    #[test]
    fn a_layout_draws_the_same_shape_at_any_position() {
        let mut layout = WrapLayout::default();
        layout.lay_out(
            "the quick brown fox",
            &WrapRules::width(10).with_wrapped_line_indent(2),
        );
        let mut near = canvas(20, 3);
        near.write_wrapped_text(IVec2::new(1, 0), &layout, style());
        let mut far = canvas(20, 3);
        far.write_wrapped_text(IVec2::new(7, 0), &layout, style());
        for y in 0..2 {
            let shifted: String = (0..14).map(|x| cell_at(&far, x + 6, y).glyph()).collect();
            let original: String = (0..14).map(|x| cell_at(&near, x, y).glyph()).collect();
            assert_eq!(shifted, original, "row {y}");
        }
        assert_eq!(row_text(&far, 0), "xxxxxxxthe quick xxx");
    }

    #[test]
    fn writers_take_the_place_then_the_text_then_the_paint() {
        let paint = CellPaint::new(RED, GREEN);
        let mut target = canvas(6, 3);
        target.write_text(IVec2::new(1, 0), "ab", paint);
        target.write_truncated_text(line(1, 1, 3), "cd", paint);
        let scroll = TextScroll::back_and_forth(1.0, 0.0);
        target.write_scrolling_text(line(1, 2, 3), "ef", &scroll, 0.0, paint);
        assert_eq!(row_text(&target, 0), "xabxxx");
        assert_eq!(row_text(&target, 1), "xcd xx");
        assert_eq!(row_text(&target, 2), "xef xx");
        assert_eq!(cell_at(&target, 1, 0).foreground(), RED);
        assert_eq!(cell_at(&target, 1, 0).background(), GREEN);
        assert_eq!(cell_at(&target, 3, 1).background(), GREEN);
    }

    #[test]
    fn a_foreground_paint_keeps_the_background_and_clears_the_rest_of_the_width() {
        let mut target = blue_canvas(6, 1);
        target.write_truncated_text(line(1, 0, 4), "ab", CellPaint::foreground(RED));
        assert_eq!(row_text(&target, 0), ".ab  .");
        for x in 1..5 {
            assert_eq!(cell_at(&target, x, 0).background(), BLUE, "column {x}");
        }
        assert_eq!(cell_at(&target, 1, 0).foreground(), RED);
        assert_eq!(cell_at(&target, 4, 0).foreground(), RED);
        assert_eq!(cell_at(&target, 5, 0).foreground(), Color::WHITE);
    }

    #[test]
    fn a_paint_with_a_background_paints_the_cleared_cells_too() {
        let mut target = blue_canvas(6, 1);
        target.write_truncated_text(line(1, 0, 4), "ab", CellPaint::new(RED, GREEN));
        assert_eq!(cell_at(&target, 4, 0).background(), GREEN);
        assert_eq!(cell_at(&target, 5, 0).background(), BLUE);
    }

    #[test]
    fn an_inverted_paint_swaps_the_written_colors_last() {
        let mut target = blue_canvas(4, 1);
        target.write_truncated_text(line(0, 0, 3), "ab", CellPaint::new(RED, GREEN).inverted());
        for x in 0..3 {
            let cell = cell_at(&target, x, 0);
            assert_eq!(
                (cell.foreground(), cell.background()),
                (GREEN, RED),
                "column {x}"
            );
        }
        target.write_text(IVec2::new(3, 0), "c", CellPaint::new(RED, GREEN).inverted());
        assert_eq!(cell_at(&target, 3, 0).background(), RED);
    }

    #[test]
    fn writing_a_glyph_resets_the_tint() {
        let owned = Cell::new('.', Color::WHITE, BLUE).with_tint(GlyphTint::OwnColors);
        let mut target = GridCanvas::new(4, 1, owned);
        target.write_truncated_text(line(0, 0, 3), "ab", CellPaint::foreground(RED));
        for x in 0..3 {
            assert_eq!(cell_at(&target, x, 0).tint(), GlyphTint::Foreground);
        }
        assert_eq!(cell_at(&target, 3, 0).tint(), GlyphTint::OwnColors);
    }

    #[test]
    fn a_text_paint_gradient_or_highlight_works_in_every_writer() {
        let gradient = OklabGradient::new([(0.0, RED), (1.0, BLUE)]);
        let paint = TextPaint::gradient(gradient, GradientSpan::WholeText)
            .with_highlight(TextHighlight::new(0..1).with_background(GREEN));
        let mut target = canvas(6, 2);
        target.write_truncated_text(line(0, 0, 4), "abc", &paint);
        target.write_text(IVec2::new(0, 1), "abc", paint);
        for y in 0..2 {
            assert_eq!(cell_at(&target, 0, y).background(), GREEN, "row {y}");
            assert_eq!(cell_at(&target, 1, y).background(), Color::BLACK, "row {y}");
            assert_ne!(
                cell_at(&target, 0, y).foreground(),
                cell_at(&target, 2, y).foreground()
            );
        }
    }

    #[test]
    fn revealed_text_clears_the_part_that_is_not_shown_yet() {
        let mut target = canvas(8, 1);
        target.write_revealed_text(line(1, 0, 5), "abcd", style(), 2);
        assert_eq!(row_text(&target, 0), "xab   xx");
        target.write_revealed_text(line(1, 0, 5), "abcd", style(), 4);
        assert_eq!(row_text(&target, 0), "xabcd xx");
        target.write_revealed_text(line(1, 0, 5), "abcd", style(), 0);
        assert_eq!(row_text(&target, 0), "x     xx");
    }

    #[test]
    fn revealed_text_shows_the_ellipsis_with_the_character_before_it() {
        let mut early = canvas(5, 1);
        early.write_revealed_text(line(0, 0, 4), "abcdef", style(), 2);
        assert_eq!(row_text(&early, 0), "ab  x");
        let mut later = canvas(5, 1);
        later.write_revealed_text(line(0, 0, 4), "abcdef", style(), 3);
        assert_eq!(row_text(&later, 0), "abc…x");
    }

    #[test]
    fn revealed_wrapped_text_clears_the_hidden_part_of_each_line() {
        let mut layout = WrapLayout::default();
        layout.lay_out("the quick brown fox", &WrapRules::width(10));
        let mut target = canvas(10, 2);
        target.write_revealed_wrapped_text(IVec2::ZERO, &layout, style(), 6);
        assert_eq!(row_text(&target, 0), "the qu    ");
        assert_eq!(row_text(&target, 1), "          ");
        target.write_revealed_wrapped_text(IVec2::ZERO, &layout, style(), 19);
        assert_eq!(row_text(&target, 0), "the quick ");
        assert_eq!(row_text(&target, 1), "brown fox ");
    }

    #[test]
    fn an_indented_paragraph_clears_the_cells_left_of_the_indent() {
        let mut layout = WrapLayout::default();
        layout.lay_out(
            "ab cd ef gh",
            &WrapRules::width(6)
                .with_first_line_indent(1)
                .with_wrapped_line_indent(2),
        );
        let mut target = canvas(7, 3);
        target.write_wrapped_text(IVec2::ZERO, &layout, style());
        assert_eq!(row_text(&target, 0), " ab cdx");
        assert_eq!(row_text(&target, 1), "  ef  x");
        let mut revealed = canvas(7, 3);
        revealed.write_revealed_wrapped_text(IVec2::ZERO, &layout, style(), 0);
        assert_eq!(row_text(&revealed, 1), "      x");
        let mut kept = blue_canvas(7, 1);
        kept.write_wrapped_text(IVec2::ZERO, &layout, CellPaint::foreground(RED));
        assert_eq!(cell_at(&kept, 0, 0).glyph(), ' ');
        assert_eq!(cell_at(&kept, 0, 0).background(), BLUE);
    }

    #[test]
    fn wrapped_lines_keep_the_background_without_a_paint_background() {
        let mut layout = WrapLayout::default();
        layout.lay_out("ab cd", &WrapRules::width(4));
        let mut target = blue_canvas(5, 2);
        target.write_wrapped_text(IVec2::ZERO, &layout, CellPaint::foreground(RED));
        assert_eq!(row_text(&target, 0), "ab  .");
        assert_eq!(row_text(&target, 1), "cd  .");
        for x in 0..4 {
            assert_eq!(cell_at(&target, x, 1).background(), BLUE);
        }
    }

    #[test]
    fn a_titled_box_centers_its_title_in_the_top_edge() {
        let mut target = canvas(10, 3);
        target.draw_titled_box(
            CellRectangle::new(0, 0, 10, 3),
            LineStyle::Single,
            style(),
            "ab",
            CellPaint::foreground(RED),
        );
        assert_eq!(row_text(&target, 0), "┌───ab───┐");
        assert_eq!(cell_at(&target, 4, 0).foreground(), RED);
        assert_eq!(cell_at(&target, 1, 0).foreground(), Color::WHITE);
        assert_eq!(row_text(&target, 1), "│xxxxxxxx│");
        assert_eq!(row_text(&target, 2), "└────────┘");
    }

    #[test]
    fn a_titled_box_cuts_a_long_title_before_the_corners() {
        let mut target = canvas(8, 3);
        target.draw_titled_box(
            CellRectangle::new(0, 0, 8, 3),
            LineStyle::Single,
            style(),
            "abcdefghij",
            style(),
        );
        assert_eq!(row_text(&target, 0), "┌abcde…┐");
    }

    #[test]
    fn a_titled_box_counts_wide_characters_as_two_cells() {
        let mut target = canvas(8, 3).with_wide_characters(WideCharacters::TwoCells);
        target.draw_titled_box(
            CellRectangle::new(0, 0, 8, 3),
            LineStyle::Single,
            style(),
            "中文",
            style(),
        );
        assert_eq!(cell_at(&target, 2, 0).glyph(), '中');
        assert_eq!(cell_at(&target, 4, 0).glyph(), '文');
        assert_eq!(cell_at(&target, 0, 0).glyph(), '┌');
        assert_eq!(cell_at(&target, 7, 0).glyph(), '┐');
    }

    #[test]
    fn a_wide_title_cut_at_the_edge_leaves_no_half_character_and_keeps_the_corners() {
        let title = "中文字";
        // Five cells between the corners: two whole characters and the ellipsis.
        let mut target = canvas(7, 3).with_wide_characters(WideCharacters::TwoCells);
        target.draw_titled_box(
            CellRectangle::new(0, 0, 7, 3),
            LineStyle::Single,
            style(),
            title,
            style(),
        );
        assert_eq!(cell_at(&target, 0, 0).glyph(), '┌');
        assert_eq!(cell_at(&target, 1, 0).glyph(), '中');
        assert_eq!(cell_at(&target, 3, 0).glyph(), '文');
        assert_eq!(cell_at(&target, 5, 0).glyph(), '…');
        assert_eq!(cell_at(&target, 6, 0).glyph(), '┐');
        // Four cells: one whole character, the ellipsis, and a cleared cell, not half a character.
        let mut narrow = canvas(6, 3).with_wide_characters(WideCharacters::TwoCells);
        narrow.draw_titled_box(
            CellRectangle::new(0, 0, 6, 3),
            LineStyle::Single,
            style(),
            title,
            style(),
        );
        assert_eq!(cell_at(&narrow, 1, 0).glyph(), '中');
        assert_eq!(cell_at(&narrow, 3, 0).glyph(), '…');
        assert_eq!(cell_at(&narrow, 4, 0).glyph(), ' ');
        assert_eq!(cell_at(&narrow, 5, 0).glyph(), '┐');
    }

    #[test]
    fn a_titled_box_without_room_draws_only_the_box() {
        let mut target = canvas(4, 3);
        target.draw_titled_box(
            CellRectangle::new(0, 0, 2, 3),
            LineStyle::Single,
            style(),
            "ab",
            style(),
        );
        assert_eq!(row_text(&target, 0), "┌┐xx");
        let mut flat = canvas(6, 1);
        flat.draw_titled_box(
            CellRectangle::new(0, 0, 6, 1),
            LineStyle::Single,
            style(),
            "ab",
            style(),
        );
        assert!(!row_text(&flat, 0).contains('a'));
        let mut bare = canvas(6, 3);
        bare.draw_titled_box(
            CellRectangle::new(0, 0, 6, 3),
            LineStyle::Single,
            style(),
            "",
            style(),
        );
        assert_eq!(row_text(&bare, 0), "┌────┐");
    }
}
