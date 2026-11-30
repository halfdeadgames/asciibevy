//! The grid data: cells of glyph, foreground color, and background color.
//!
//! A grid is built with [`GridCanvas`] and edited through [`GridWriter`]. [`TerminalGrid`] itself
//! only reads, so every edit goes through code that also records which cells changed.

use std::{
    ops::Range,
    sync::atomic::{AtomicU64, Ordering},
};

use bevy::{
    ecs::{query::QueryData, reflect::ReflectComponent},
    prelude::*,
};

use super::{
    cell_layout::GridCellSize,
    paint::CellPaint,
    text_paint::{PlacedCharacter, TextPaint},
};

/// One character position of a terminal grid.
#[derive(Clone, Copy, Debug, PartialEq, Reflect)]
pub struct Cell {
    /// Character to draw. Characters missing from the font draw as `?`.
    pub glyph: char,
    /// Color the glyph is tinted with.
    pub foreground: Color,
    /// Color of the full-cell background behind the glyph.
    pub background: Color,
    /// Whether the glyph takes the foreground color or keeps the colors its sheet drew.
    pub tint: GlyphTint,
}

/// How a cell colors its glyph.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
#[non_exhaustive]
pub enum GlyphTint {
    /// The glyph is multiplied by the cell's foreground color. This is the usual mode.
    #[default]
    Foreground,
    /// The glyph keeps its own colors from the sheet. The foreground color only scales the
    /// glyph's alpha, so it can fade the glyph.
    OwnColors,
}

impl Cell {
    /// Creates a cell from its three parts, tinted by its foreground color.
    pub const fn new(glyph: char, foreground: Color, background: Color) -> Self {
        Self {
            glyph,
            foreground,
            background,
            tint: GlyphTint::Foreground,
        }
    }

    /// The same cell with another way of coloring its glyph.
    ///
    /// ```rust
    /// let faded = Cell::new('A', Color::srgba(1.0, 1.0, 1.0, 0.5), Color::BLACK)
    ///     .with_tint(GlyphTint::OwnColors);
    /// ```
    #[must_use]
    pub const fn with_tint(self, tint: GlyphTint) -> Self {
        Self { tint, ..self }
    }

    /// The same cell with another glyph. The colors and the tint stay.
    #[must_use]
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub const fn with_glyph(self, glyph: char) -> Self {
        Self { glyph, ..self }
    }

    /// The same cell with another foreground (glyph) color.
    #[must_use]
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub const fn with_foreground(self, foreground: Color) -> Self {
        Self { foreground, ..self }
    }

    /// The same cell with another background color.
    #[must_use]
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub const fn with_background(self, background: Color) -> Self {
        Self { background, ..self }
    }

    /// The same cell with the foreground and background colors swapped.
    #[must_use]
    pub const fn inverted(self) -> Self {
        Self {
            foreground: self.background,
            background: self.foreground,
            ..self
        }
    }

    /// The same cell after `paint` changed its colors. The glyph and tint stay.
    #[must_use]
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub fn painted(self, paint: CellPaint) -> Self {
        paint.apply(self, None)
    }
}

/// Why a checked write to a grid did not happen.
///
/// Only [`set_checked`](GridCanvas::set_checked) reports this. Every other drawing call skips
/// positions off the grid without a word, because clipping is a drawing feature. See the "Errors"
/// section of the terminal module docs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum GridError {
    /// The position lies outside the grid, so nothing was written.
    ///
    /// A grid loaded from a broken savestate can hold fewer cells than its width and height say.
    /// A write to one of the missing cells is reported with this variant too, even though the
    /// position looks inside the size; the drawing code warns about such grids.
    OutsideGrid {
        /// The position that was asked for (x counts left to right, y top to bottom, from 0).
        position: IVec2,
        /// The size of the grid in cells: width in x and height in y.
        size: UVec2,
    },
}

impl std::fmt::Display for GridError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::OutsideGrid { position, size } => write!(
                formatter,
                "cell {},{} is outside the grid, which is {} by {} cells",
                position.x, position.y, size.x, size.y
            ),
        }
    }
}

impl std::error::Error for GridError {}

impl GridError {
    /// The error for a write at `position` to a grid of `width` by `height` cells.
    pub(super) fn outside(position: IVec2, width: u32, height: u32) -> Self {
        Self::OutsideGrid {
            position,
            size: UVec2::new(width, height),
        }
    }
}

impl Default for Cell {
    fn default() -> Self {
        Self::new(' ', Color::WHITE, Color::BLACK)
    }
}

/// A rectangle of [`Cell`]s stored row by row, with row 0 at the top.
///
/// Read cells here; build a grid with [`GridCanvas`] and edit a spawned one with [`GridWriter`].
/// To replace a spawned grid as a whole, either insert the new one with
/// `commands.entity(e).insert(..)` or assign it with `*grid = new_grid` through
/// `&mut TerminalGrid`. Both redraw it in full, even in the same frame as a [`GridWriter`] edit,
/// because every grid carries a private serial number that the drawing code compares.
///
/// The cell count always equals `width * height` for a grid built from a [`GridCanvas`]. Loading a
/// savestate bypasses that, so the drawing code checks [`TerminalGrid::is_consistent`].
///
/// A grid requires a `Transform` and a `Visibility`, so spawning one with a
/// [`GridFont`](super::GridFont) is enough to show it. Its `Transform` is the grid's top-left
/// corner in world pixels, with y pointing up; add your own `Transform` to put the grid somewhere.
#[derive(Component, Debug, Reflect)]
#[reflect(Component)]
#[require(DirtyCells, GridCellSize, Transform, Visibility)]
pub struct TerminalGrid {
    width: u32,
    height: u32,
    cells: Vec<Cell>,
    /// Not saved: a loaded grid gets a fresh serial from `GridSerial::default`.
    #[reflect(ignore)]
    serial: GridSerial,
}

/// Tells grids apart for the drawing code: every grid that is built or cloned gets a number no
/// other grid has had. Equality of grids does not use it. Cloning mints a new number (it is not
/// `Copy`), so reflect-based cloning cannot carry a serial over to a different grid.
#[derive(Debug, PartialEq, Eq)]
struct GridSerial(u64);

impl Clone for GridSerial {
    fn clone(&self) -> Self {
        Self::next()
    }
}

impl GridSerial {
    fn next() -> Self {
        static NEXT_SERIAL: AtomicU64 = AtomicU64::new(1);
        Self(NEXT_SERIAL.fetch_add(1, Ordering::Relaxed))
    }
}

impl Default for GridSerial {
    fn default() -> Self {
        Self::next()
    }
}

impl Clone for TerminalGrid {
    /// The clone is a different grid to the drawing code, so it gets its own serial.
    fn clone(&self) -> Self {
        Self {
            width: self.width,
            height: self.height,
            cells: self.cells.clone(),
            serial: GridSerial::next(),
        }
    }
}

/// What an edit of one cell would do, decided without changing anything.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CellEdit {
    OutsideGrid,
    Unchanged,
    /// The cell differs; holds its row-major index.
    Changed(usize),
}

impl TerminalGrid {
    pub(super) fn new(width: u32, height: u32, fill: Cell) -> Self {
        let cell_count = width as usize * height as usize;
        Self {
            width,
            height,
            cells: vec![fill; cell_count],
            serial: GridSerial::next(),
        }
    }

    /// The number the drawing code uses to tell this grid from a replaced one.
    pub(super) fn serial(&self) -> u64 {
        self.serial.0
    }

    /// Width in cells.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Height in cells.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// All cells, row by row from the top. Index is `y * width + x`.
    pub fn cells(&self) -> &[Cell] {
        &self.cells
    }

    /// Whether the cell count matches the size, which drawing requires.
    pub fn is_consistent(&self) -> bool {
        self.cells.len() == self.width as usize * self.height as usize
    }

    /// The cell at `position` (x counts left to right, y top to bottom, both from 0), or `None`
    /// outside the grid, including at negative positions.
    pub fn get(&self, position: IVec2) -> Option<&Cell> {
        self.index_of(position)
            .and_then(|index| self.cells.get(index))
    }

    /// Replaces the cell at `position`. Returns `false` and changes nothing outside the grid.
    pub(super) fn set(&mut self, position: IVec2, cell: Cell) -> bool {
        match self.classify_edit(position, &cell) {
            CellEdit::OutsideGrid => false,
            CellEdit::Unchanged => true,
            CellEdit::Changed(index) => {
                if let Some(slot) = self.cells.get_mut(index) {
                    *slot = cell;
                }
                true
            }
        }
    }

    /// Looks up what setting `cell` at `position` would do, so callers can skip no-op writes.
    pub(super) fn classify_edit(&self, position: IVec2, cell: &Cell) -> CellEdit {
        let Some(index) = self.index_of(position) else {
            return CellEdit::OutsideGrid;
        };
        match self.cells.get(index) {
            None => CellEdit::OutsideGrid,
            Some(current) if current == cell => CellEdit::Unchanged,
            Some(_) => CellEdit::Changed(index),
        }
    }

    /// Writes `text` starting at `position` in `paint`, showing only the part that is inside the
    /// grid.
    ///
    /// Returns how many cells were written.
    pub(super) fn write_text(
        &mut self,
        position: IVec2,
        text: &str,
        paint: impl Into<TextPaint>,
    ) -> usize {
        let size = UVec2::new(self.width, self.height);
        write_text_with(
            size,
            position,
            text,
            &paint.into(),
            |cell_position, repaint| {
                let existing = self.get(cell_position).copied();
                existing.is_some_and(|existing| self.set(cell_position, repaint(existing)))
            },
        )
    }

    /// Changes the size to `width` by `height`, moving the old cell at `x`, `y` to
    /// `x + shift.x`, `y + shift.y`. Old cells that land outside the new size are dropped, and
    /// every new cell nothing moved onto gets `fill`.
    pub(super) fn resize_shifted(&mut self, width: u32, height: u32, shift: IVec2, fill: Cell) {
        let mut cells = vec![fill; width as usize * height as usize];
        let columns = overlap_range(self.width, width, shift.x);
        let rows = overlap_range(self.height, height, shift.y);
        for row in rows {
            for column in columns.clone() {
                let new_column = shifted(column, shift.x);
                let new_row = shifted(row, shift.y);
                let old_index = self.index_of_unsigned(column, row);
                let new_index = new_row as usize * width as usize + new_column as usize;
                if let (Some(&moved), Some(slot)) = (
                    old_index.and_then(|index| self.cells.get(index)),
                    cells.get_mut(new_index),
                ) {
                    *slot = moved;
                }
            }
        }
        self.width = width;
        self.height = height;
        self.cells = cells;
    }

    /// Breaks the length invariant the way a savestate load could.
    #[cfg(test)]
    pub(super) fn truncate_cells_for_test(&mut self) {
        self.cells.pop();
    }

    /// The row-major index of `position`, or `None` when it is negative or outside the grid.
    fn index_of(&self, position: IVec2) -> Option<usize> {
        let x = u32::try_from(position.x).ok()?;
        let y = u32::try_from(position.y).ok()?;
        self.index_of_unsigned(x, y)
    }

    fn index_of_unsigned(&self, x: u32, y: u32) -> Option<usize> {
        if x >= self.width || y >= self.height {
            return None;
        }
        Some(y as usize * self.width as usize + x as usize)
    }
}

/// The old coordinates along one axis that stay inside a new length of `new_length` after moving
/// by `shift`. Computed in `i64`, so no shift overflows.
fn overlap_range(old_length: u32, new_length: u32, shift: i32) -> Range<u32> {
    let shift = i64::from(shift);
    let first = (-shift).clamp(0, i64::from(old_length));
    let end = i64::from(old_length)
        .min(i64::from(new_length) - shift)
        .max(first);
    clamp_to_u32(first)..clamp_to_u32(end)
}

fn clamp_to_u32(value: i64) -> u32 {
    value.clamp(0, i64::from(u32::MAX)) as u32
}

/// `coordinate` moved by `shift`. Only called for coordinates that [`overlap_range`] returned,
/// which land inside the new size.
fn shifted(coordinate: u32, shift: i32) -> u32 {
    clamp_to_u32(i64::from(coordinate) + i64::from(shift))
}

/// The one text-writing loop, shared by every type that edits cells.
///
/// Characters left of the grid are skipped, writing stops at the right edge, and a row outside the
/// grid writes nothing. Column math runs in `i64`, so no start position overflows. A gradient
/// spreads over the whole text, clipped characters included, so clipping does not shift colors.
///
/// `edit_cell` receives a position and a function that turns the cell there into the cell to
/// write, and returns whether the cell was written.
fn write_text_with(
    size: UVec2,
    position: IVec2,
    text: &str,
    paint: &TextPaint,
    mut edit_cell: impl FnMut(IVec2, &dyn Fn(Cell) -> Cell) -> bool,
) -> usize {
    let row_inside = u32::try_from(position.y).is_ok_and(|row| row < size.y);
    if !row_inside {
        return 0;
    }
    let total = text.chars().count();
    let mut written = 0;
    for (offset, glyph) in (0i64..).zip(text.chars()) {
        let column = i64::from(position.x) + offset;
        if column < 0 {
            continue;
        }
        if column >= i64::from(size.x) {
            break;
        }
        let Ok(column_position) = i32::try_from(column) else {
            break;
        };
        let index = usize::try_from(offset).unwrap_or(usize::MAX);
        let placed =
            PlacedCharacter::in_single_line(glyph, column, i64::from(position.y), index, total);
        let repaint = |existing: Cell| paint.painted_cell(&placed, total, existing);
        if !edit_cell(IVec2::new(column_position, position.y), &repaint) {
            break;
        }
        written += 1;
    }
    written
}

/// A grid under construction, before it is spawned.
///
/// Draw into it, then turn it into a [`TerminalGrid`] with `TerminalGrid::from(canvas)` (or
/// `.into()`). It is a plain value, not a component, and tracks no changes because a freshly
/// spawned grid is drawn in full.
#[derive(Clone, Debug)]
pub struct GridCanvas {
    grid: TerminalGrid,
}

impl GridCanvas {
    /// Creates a canvas of `width` by `height` cells, all set to `fill`.
    pub fn new(width: u32, height: u32, fill: Cell) -> Self {
        Self {
            grid: TerminalGrid::new(width, height, fill),
        }
    }

    /// Width in cells.
    pub fn width(&self) -> u32 {
        self.grid.width()
    }

    /// Height in cells.
    pub fn height(&self) -> u32 {
        self.grid.height()
    }

    /// The cell at `position` (x counts left to right, y top to bottom, both from 0), or `None`
    /// outside the canvas, including at negative positions.
    pub fn get(&self, position: IVec2) -> Option<&Cell> {
        self.grid.get(position)
    }

    /// Replaces the cell at `position`. Returns `false` and changes nothing outside the canvas.
    pub fn set(&mut self, position: IVec2, cell: Cell) -> bool {
        self.grid.set(position, cell)
    }

    /// Like [`set`](Self::set), but reports a position outside the canvas as an error.
    ///
    /// # Errors
    /// Returns [`GridError::OutsideGrid`] with the canvas size when `position` is off the canvas.
    pub fn set_checked(&mut self, position: IVec2, cell: Cell) -> Result<(), GridError> {
        if self.set(position, cell) {
            Ok(())
        } else {
            Err(GridError::outside(position, self.width(), self.height()))
        }
    }

    /// Writes `text` starting at `position` in `paint`, showing only the part that is inside the
    /// canvas: text that starts left of the canvas loses its first characters, and it is clipped
    /// at the right edge. A row outside the canvas writes nothing. Nothing is cleared: cells
    /// that the text does not cover keep their content. Use
    /// [`write_truncated_text`](super::DrawTarget::write_truncated_text) to clear a window.
    ///
    /// `paint` is a [`CellPaint`] for plain colors (one without a background keeps each cell's
    /// background), or a [`TextPaint`] for gradients and highlights.
    ///
    /// Returns how many cells were written.
    pub fn write_text(
        &mut self,
        position: IVec2,
        text: &str,
        paint: impl Into<TextPaint>,
    ) -> usize {
        self.grid.write_text(position, text, paint)
    }

    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    /// Changes the size to `width` by `height`, keeping the top-left corner. Cells outside the new
    /// size are dropped and new cells get `fill`. Any size is accepted, including 0. Every cell is
    /// redrawn.
    pub fn resize(&mut self, width: u32, height: u32, fill: Cell) {
        self.grid.resize_shifted(width, height, IVec2::ZERO, fill);
    }

    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    /// Like [`resize`](Self::resize), but the old cell at `x`, `y` moves to `x + shift.x`,
    /// `y + shift.y` in the new size: a positive `x` moves contents right, a positive `y` down.
    /// Moved cells outside the new size are dropped, and new cells get `fill`. Growing by 2
    /// columns at the left uses `shift` `IVec2::new(2, 0)`. Every cell is redrawn.
    pub fn resize_shifted(&mut self, width: u32, height: u32, shift: IVec2, fill: Cell) {
        self.grid.resize_shifted(width, height, shift, fill);
    }
}

impl From<GridCanvas> for TerminalGrid {
    fn from(canvas: GridCanvas) -> Self {
        canvas.grid
    }
}

/// Which cells need redrawing, as seen by the drawing code.
#[derive(Clone, Debug, Default, PartialEq, Eq, Reflect)]
pub(super) enum PendingCells {
    /// Redraw every cell.
    #[default]
    All,
    /// Row-major indices of changed cells. May hold duplicates.
    Indices(Vec<usize>),
}

/// The cells of a [`TerminalGrid`] that changed since the drawing code last looked.
///
/// Every grid gets one automatically. Only the terminal module changes it, through
/// [`GridWriter`], so outside code can read it but never forge or clear it. It is not saved: a
/// loaded grid starts with all cells pending and redraws fully.
///
/// The second field is the serial of the grid the drawing last showed; 0 means none yet. When it
/// differs from the grid's serial, the grid was replaced and everything is redrawn.
#[derive(Component, Clone, Debug, Default, PartialEq, Eq, Reflect)]
#[reflect(Component, Default)]
pub struct DirtyCells(PendingCells, u64);

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "public read API that no game code uses yet")
)]
impl DirtyCells {
    /// Whether the next drawing pass rewrites every cell.
    pub fn redraws_everything(&self) -> bool {
        self.0 == PendingCells::All
    }

    /// The row-major indices waiting to be redrawn, or `None` when everything is.
    pub fn changed_indices(&self) -> Option<&[usize]> {
        match &self.0 {
            PendingCells::All => None,
            PendingCells::Indices(indices) => Some(indices),
        }
    }

    #[cfg(test)]
    pub(super) fn pending(&self) -> &PendingCells {
        &self.0
    }

    /// Hands the drawing code the pending cells and starts a fresh empty list.
    pub(super) fn take(&mut self) -> PendingCells {
        std::mem::replace(&mut self.0, PendingCells::Indices(Vec::new()))
    }

    /// Forgets all pending changes, because the layers were just rebuilt from the full grid.
    #[cfg(test)]
    pub(super) fn mark_clean(&mut self) {
        self.0 = PendingCells::Indices(Vec::new());
    }

    /// Like `mark_clean`, and remembers that the drawing shows the grid with `grid_serial`.
    pub(super) fn mark_clean_for(&mut self, grid_serial: u64) {
        self.0 = PendingCells::Indices(Vec::new());
        self.1 = grid_serial;
    }

    /// The serial of the grid the drawing last showed.
    pub(super) fn drawn_grid_serial(&self) -> u64 {
        self.1
    }

    /// Records which grid the drawing now shows.
    pub(super) fn set_drawn_grid_serial(&mut self, grid_serial: u64) {
        self.1 = grid_serial;
    }

    /// Marks every cell as changed, for edits such as a resize that move or replace them all.
    pub(super) fn mark_all(&mut self) {
        self.0 = PendingCells::All;
    }

    /// Notes that the cell at `index` changed. Past half of `cell_count`, a full redraw is
    /// cheaper than tracking.
    pub(super) fn record(&mut self, index: usize, cell_count: usize) {
        let redraw_all_above = cell_count / 2;
        if let PendingCells::Indices(indices) = &mut self.0 {
            indices.push(index);
            if indices.len() > redraw_all_above {
                self.0 = PendingCells::All;
            }
        }
    }
}

/// Query data for editing a spawned grid: use `Query<GridWriter, With<MyGrid>>`.
///
/// Edits change the [`TerminalGrid`] and record the changed cells in [`DirtyCells`]. A write of
/// an identical cell touches neither, so nothing is flagged as changed.
#[derive(QueryData)]
#[query_data(mutable)]
pub struct GridWriter {
    grid: &'static mut TerminalGrid,
    dirty_cells: &'static mut DirtyCells,
}

impl GridWriterItem<'_, '_> {
    /// Width in cells.
    pub fn width(&self) -> u32 {
        self.grid.width()
    }

    /// Height in cells.
    pub fn height(&self) -> u32 {
        self.grid.height()
    }

    /// The cell at `position` (x counts left to right, y top to bottom, both from 0), or `None`
    /// outside the grid, including at negative positions.
    pub fn get(&self, position: IVec2) -> Option<&Cell> {
        self.grid.get(position)
    }

    /// Replaces the cell at `position`. Returns `false` and changes nothing outside the grid.
    pub fn set(&mut self, position: IVec2, cell: Cell) -> bool {
        match self.grid.classify_edit(position, &cell) {
            CellEdit::OutsideGrid => false,
            CellEdit::Unchanged => true,
            CellEdit::Changed(index) => {
                let cell_count = self.grid.cells().len();
                self.grid.set(position, cell);
                self.dirty_cells.record(index, cell_count);
                true
            }
        }
    }

    /// Like [`set`](Self::set), but reports a position outside the grid as an error.
    ///
    /// # Errors
    /// Returns [`GridError::OutsideGrid`] with the grid size when `position` is off the grid.
    pub fn set_checked(&mut self, position: IVec2, cell: Cell) -> Result<(), GridError> {
        if self.set(position, cell) {
            Ok(())
        } else {
            Err(GridError::outside(position, self.width(), self.height()))
        }
    }

    /// Writes `text` starting at `position` in `paint`, showing only the part that is inside the
    /// grid: text that starts left of the grid loses its first characters, and it is clipped at
    /// the right edge. A row outside the grid writes nothing. Nothing is cleared: cells that the
    /// text does not cover keep their content. Use
    /// [`write_truncated_text`](super::DrawTarget::write_truncated_text) to clear a window.
    ///
    /// `paint` is a [`CellPaint`] for plain colors (one without a background keeps each cell's
    /// background), or a [`TextPaint`] for gradients and highlights.
    ///
    /// Returns how many cells were written.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub fn write_text(
        &mut self,
        position: IVec2,
        text: &str,
        paint: impl Into<TextPaint>,
    ) -> usize {
        let size = UVec2::new(self.grid.width(), self.grid.height());
        write_text_with(
            size,
            position,
            text,
            &paint.into(),
            |cell_position, repaint| {
                let existing = self.get(cell_position).copied();
                existing.is_some_and(|existing| self.set(cell_position, repaint(existing)))
            },
        )
    }

    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    /// Changes the size to `width` by `height`, keeping the top-left corner. Cells outside the new
    /// size are dropped and new cells get `fill`. Any size is accepted, including 0. Every cell is
    /// redrawn.
    pub fn resize(&mut self, width: u32, height: u32, fill: Cell) {
        self.resize_shifted(width, height, IVec2::ZERO, fill);
    }

    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    /// Like [`resize`](Self::resize), but the old cell at `x`, `y` moves to `x + shift.x`,
    /// `y + shift.y` in the new size: a positive `x` moves contents right, a positive `y` down.
    /// Moved cells outside the new size are dropped, and new cells get `fill`. Growing by 2
    /// columns at the left uses `shift` `IVec2::new(2, 0)`. Every cell is redrawn.
    pub fn resize_shifted(&mut self, width: u32, height: u32, shift: IVec2, fill: Cell) {
        self.grid.resize_shifted(width, height, shift, fill);
        self.dirty_cells.mark_all();
    }
}

#[cfg(test)]
mod tests {
    use bevy::ecs::system::RunSystemOnce;

    use super::*;

    fn marked_cell(glyph: char) -> Cell {
        Cell::new(glyph, Color::WHITE, Color::BLACK)
    }

    fn spawn_clean_grid(world: &mut World, width: u32, height: u32) -> Entity {
        let grid = TerminalGrid::from(GridCanvas::new(width, height, Cell::default()));
        let entity = world.spawn(grid).id();
        let mut dirty_cells = world
            .get_mut::<DirtyCells>(entity)
            .expect("the require adds DirtyCells");
        dirty_cells.mark_clean();
        entity
    }

    #[test]
    fn cloning_a_serial_or_a_grid_mints_a_new_serial() {
        let original = GridSerial::next();
        let copy = original.clone();
        assert_ne!(original, copy);
        let grid = TerminalGrid::new(2, 2, Cell::default());
        let grid_copy = grid.clone();
        assert_ne!(grid.serial(), grid_copy.serial());
    }

    fn pending_of(world: &World, entity: Entity) -> PendingCells {
        world
            .get::<DirtyCells>(entity)
            .expect("grid has DirtyCells")
            .pending()
            .clone()
    }

    const FILL_GLYPH: char = '.';

    fn fill_cell() -> Cell {
        marked_cell(FILL_GLYPH)
    }

    fn white_on_black() -> CellPaint {
        CellPaint::new(Color::WHITE, Color::BLACK)
    }

    /// A 3 by 2 canvas holding `abc` over `def`.
    fn letter_canvas() -> GridCanvas {
        let mut canvas = GridCanvas::new(3, 2, Cell::default());
        canvas.write_text(IVec2::ZERO, "abc", white_on_black());
        canvas.write_text(IVec2::new(0, 1), "def", white_on_black());
        canvas
    }

    fn rows_of(canvas: &GridCanvas) -> Vec<String> {
        (0..canvas.height().cast_signed())
            .map(|y| {
                (0..canvas.width().cast_signed())
                    .map(|x| canvas.get(IVec2::new(x, y)).map_or('?', |cell| cell.glyph))
                    .collect()
            })
            .collect()
    }

    #[test]
    fn growing_keeps_the_top_left_and_fills_the_rest() {
        let mut canvas = letter_canvas();
        canvas.resize(4, 3, fill_cell());
        assert_eq!(rows_of(&canvas), ["abc.", "def.", "...."]);
        assert!(TerminalGrid::from(canvas).is_consistent());
    }

    #[test]
    fn shrinking_drops_the_outer_cells() {
        let mut canvas = letter_canvas();
        canvas.resize(2, 1, fill_cell());
        assert_eq!(rows_of(&canvas), ["ab"]);
    }

    #[test]
    fn resizing_to_zero_leaves_an_empty_consistent_grid() {
        for (width, height) in [(0, 0), (0, 3), (3, 0)] {
            let mut canvas = letter_canvas();
            canvas.resize(width, height, fill_cell());
            assert_eq!((canvas.width(), canvas.height()), (width, height));
            assert!(TerminalGrid::from(canvas).is_consistent());
        }
        let mut canvas = GridCanvas::new(0, 0, Cell::default());
        canvas.resize(2, 1, fill_cell());
        assert_eq!(rows_of(&canvas), [".."]);
    }

    #[test]
    fn shifting_moves_cells_right_and_down() {
        let mut canvas = letter_canvas();
        canvas.resize_shifted(4, 3, IVec2::new(1, 1), fill_cell());
        assert_eq!(rows_of(&canvas), ["....", ".abc", ".def"]);
    }

    #[test]
    fn negative_shift_moves_cells_left_and_up_and_drops_the_overhang() {
        let mut canvas = letter_canvas();
        canvas.resize_shifted(3, 2, IVec2::new(-1, -1), fill_cell());
        assert_eq!(rows_of(&canvas), ["ef.", "..."]);
    }

    #[test]
    fn shifting_beyond_the_grid_drops_everything() {
        for shift in [
            IVec2::new(3, 0),
            IVec2::new(0, -2),
            IVec2::new(1000, 1000),
            IVec2::MIN,
            IVec2::MAX,
        ] {
            let mut canvas = letter_canvas();
            canvas.resize_shifted(3, 2, shift, fill_cell());
            assert_eq!(rows_of(&canvas), ["...", "..."], "{shift}");
        }
    }

    #[test]
    fn writer_resize_marks_every_cell_dirty() {
        let mut world = World::new();
        let entity = spawn_clean_grid(&mut world, 3, 2);
        world
            .run_system_once(|mut writers: Query<GridWriter>| {
                for mut writer in &mut writers {
                    writer.resize(2, 2, fill_cell());
                }
            })
            .expect("system runs");
        assert_eq!(pending_of(&world, entity), PendingCells::All);
        let grid = world.get::<TerminalGrid>(entity).expect("grid exists");
        assert_eq!((grid.width(), grid.height()), (2, 2));
        assert!(grid.is_consistent());
    }

    #[test]
    fn writer_shifted_resize_marks_every_cell_dirty() {
        let mut world = World::new();
        let entity = spawn_clean_grid(&mut world, 3, 2);
        world
            .run_system_once(|mut writers: Query<GridWriter>| {
                for mut writer in &mut writers {
                    writer.resize_shifted(3, 2, IVec2::new(1, 0), fill_cell());
                }
            })
            .expect("system runs");
        assert_eq!(pending_of(&world, entity), PendingCells::All);
        let grid = world.get::<TerminalGrid>(entity).expect("grid exists");
        assert_eq!(
            grid.get(IVec2::ZERO).map(|cell| cell.glyph),
            Some(FILL_GLYPH)
        );
    }

    #[test]
    fn index_is_row_major_from_the_top() {
        let mut grid = TerminalGrid::new(3, 2, Cell::default());
        assert!(grid.set(IVec2::new(2, 1), marked_cell('x')));
        assert_eq!(grid.cells()[5].glyph, 'x');
        assert_eq!(grid.get(IVec2::new(2, 1)).map(|cell| cell.glyph), Some('x'));
        assert!(grid.set(IVec2::ZERO, marked_cell('t')));
        assert_eq!(grid.cells()[0].glyph, 't');
    }

    #[test]
    fn out_of_bounds_is_rejected() {
        let mut grid = TerminalGrid::new(3, 2, Cell::default());
        let outside = [
            IVec2::new(3, 0),
            IVec2::new(0, 2),
            IVec2::new(-1, 0),
            IVec2::new(0, -1),
            IVec2::new(-1, -1),
            IVec2::MIN,
            IVec2::MAX,
            IVec2::new(i32::MIN, 0),
            IVec2::new(0, i32::MAX),
        ];
        for position in outside {
            assert!(!grid.set(position, marked_cell('x')), "{position}");
            assert!(grid.get(position).is_none(), "{position}");
        }
        assert!(grid.cells().iter().all(|cell| cell.glyph == ' '));
    }

    #[test]
    fn constructor_keeps_length_invariant() {
        for (width, height) in [(0, 0), (1, 1), (80, 25), (5, 0)] {
            let grid = TerminalGrid::new(width, height, Cell::default());
            assert_eq!(grid.cells().len(), width as usize * height as usize);
            assert!(grid.is_consistent());
        }
    }

    #[test]
    fn write_text_clips_at_right_edge() {
        let mut grid = TerminalGrid::new(4, 2, Cell::default());
        let written = grid.write_text(IVec2::new(2, 0), "abcd", white_on_black());
        assert_eq!(written, 2);
        assert_eq!(grid.get(IVec2::new(2, 0)).map(|cell| cell.glyph), Some('a'));
        assert_eq!(grid.get(IVec2::new(3, 0)).map(|cell| cell.glyph), Some('b'));
        assert_eq!(grid.get(IVec2::new(0, 1)).map(|cell| cell.glyph), Some(' '));
    }

    #[test]
    fn write_text_below_the_grid_writes_nothing() {
        let mut grid = TerminalGrid::new(4, 2, Cell::default());
        let written = grid.write_text(IVec2::new(0, 2), "abc", white_on_black());
        assert_eq!(written, 0);
        let written = grid.write_text(IVec2::new(0, -1), "abc", white_on_black());
        assert_eq!(written, 0);
    }

    #[test]
    fn write_text_starting_left_of_the_grid_shows_the_tail() {
        let mut grid = TerminalGrid::new(4, 2, Cell::default());
        let written = grid.write_text(IVec2::new(-2, 1), "abcdef", white_on_black());
        assert_eq!(written, 4);
        let row: String = grid.cells()[4..].iter().map(|cell| cell.glyph).collect();
        assert_eq!(row, "cdef");
        let written = grid.write_text(IVec2::new(-3, 0), "abcd", white_on_black());
        assert_eq!(written, 1);
        assert_eq!(grid.cells()[0].glyph, 'd');
    }

    #[test]
    fn write_text_far_outside_the_grid_writes_nothing() {
        let mut grid = TerminalGrid::new(4, 2, Cell::default());
        for position in [
            IVec2::new(i32::MIN, 0),
            IVec2::new(i32::MAX, 0),
            IVec2::new(0, i32::MIN),
            IVec2::new(0, i32::MAX),
            IVec2::MIN,
            IVec2::MAX,
        ] {
            let written = grid.write_text(position, "abc", white_on_black());
            assert_eq!(written, 0, "{position}");
        }
        assert!(grid.cells().iter().all(|cell| cell.glyph == ' '));
    }

    #[test]
    fn write_text_keeps_the_colors_a_paint_does_not_set() {
        let red = Color::srgb(1.0, 0.0, 0.0);
        let blue = Color::srgb(0.0, 0.0, 1.0);
        let owned = Cell::new('.', Color::WHITE, blue).with_tint(GlyphTint::OwnColors);
        let mut grid = TerminalGrid::new(4, 1, owned);
        grid.write_text(IVec2::new(1, 0), "ab", CellPaint::foreground(red));
        let written = grid.get(IVec2::new(1, 0)).copied();
        assert_eq!(written, Some(Cell::new('a', red, blue)));
        assert_eq!(grid.get(IVec2::new(0, 0)).copied(), Some(owned));
    }

    #[test]
    fn write_text_takes_a_cell_paint_a_text_paint_or_a_reference_to_one() {
        let red = Color::srgb(1.0, 0.0, 0.0);
        let mut grid = TerminalGrid::new(6, 1, Cell::default());
        let text_paint = TextPaint::solid(red);
        grid.write_text(IVec2::ZERO, "a", CellPaint::foreground(red));
        grid.write_text(IVec2::new(1, 0), "b", &text_paint);
        grid.write_text(IVec2::new(2, 0), "c", text_paint);
        let foregrounds: Vec<Color> = (0..3)
            .map(|x| {
                grid.get(IVec2::new(x, 0))
                    .map_or(Color::NONE, |cell| cell.foreground)
            })
            .collect();
        assert_eq!(foregrounds, [red, red, red]);
    }

    #[test]
    fn write_text_with_a_foreground_less_paint_keeps_each_foreground() {
        let blue = Color::srgb(0.0, 0.0, 1.0);
        let mut grid = TerminalGrid::new(3, 1, Cell::new('.', Color::WHITE, Color::BLACK));
        grid.write_text(IVec2::ZERO, "ab", CellPaint::background(blue));
        let kept = grid.get(IVec2::ZERO).copied();
        assert_eq!(kept, Some(Cell::new('a', Color::WHITE, blue)));
    }

    #[test]
    fn write_text_inverts_last() {
        let (red, blue) = (Color::srgb(1.0, 0.0, 0.0), Color::srgb(0.0, 0.0, 1.0));
        let mut grid = TerminalGrid::new(2, 1, Cell::default());
        grid.write_text(IVec2::ZERO, "a", CellPaint::new(red, blue).inverted());
        assert_eq!(
            grid.get(IVec2::ZERO).copied(),
            Some(Cell::new('a', blue, red))
        );
    }

    #[test]
    fn canvas_builds_the_same_cells_as_the_equivalent_writes() {
        let mut canvas = GridCanvas::new(4, 2, Cell::default());
        assert!(canvas.set(IVec2::new(0, 1), marked_cell('z')));
        assert!(!canvas.set(IVec2::new(4, 0), marked_cell('q')));
        assert_eq!(
            canvas.write_text(IVec2::new(2, 0), "abcd", white_on_black()),
            2
        );
        let mut expected = TerminalGrid::new(4, 2, Cell::default());
        expected.set(IVec2::new(0, 1), marked_cell('z'));
        expected.write_text(IVec2::new(2, 0), "abcd", white_on_black());
        assert_eq!((canvas.width(), canvas.height()), (4, 2));
        assert_eq!(
            canvas.get(IVec2::new(2, 0)).map(|cell| cell.glyph),
            Some('a')
        );
        let built = TerminalGrid::from(canvas);
        assert_eq!(built.cells(), expected.cells());
        assert!(built.is_consistent());
    }

    #[test]
    fn dirty_cells_start_as_all_then_empty_after_take() {
        let mut dirty_cells = DirtyCells::default();
        assert!(dirty_cells.redraws_everything());
        assert_eq!(dirty_cells.take(), PendingCells::All);
        assert_eq!(dirty_cells.take(), PendingCells::Indices(Vec::new()));
        assert_eq!(dirty_cells.changed_indices(), Some(&[][..]));
    }

    #[test]
    fn recording_a_cell_keeps_its_index() {
        let mut dirty_cells = DirtyCells::default();
        dirty_cells.mark_clean();
        dirty_cells.record(5, 6);
        assert_eq!(dirty_cells.changed_indices(), Some(&[5][..]));
    }

    #[test]
    fn many_recorded_cells_switch_to_all() {
        let mut dirty_cells = DirtyCells::default();
        dirty_cells.mark_clean();
        dirty_cells.record(0, 4);
        dirty_cells.record(1, 4);
        assert_eq!(dirty_cells.pending(), &PendingCells::Indices(vec![0, 1]));
        dirty_cells.record(0, 4);
        assert!(dirty_cells.redraws_everything());
    }

    #[test]
    fn spawning_a_grid_adds_dirty_cells_set_to_all() {
        let mut world = World::new();
        let grid = TerminalGrid::from(GridCanvas::new(3, 2, Cell::default()));
        let entity = world.spawn(grid).id();
        let dirty_cells = world.get::<DirtyCells>(entity).expect("require applied");
        assert!(dirty_cells.redraws_everything());
    }

    #[test]
    fn writer_records_exactly_the_changed_index() {
        let mut world = World::new();
        let entity = spawn_clean_grid(&mut world, 3, 2);
        world
            .run_system_once(|mut writers: Query<GridWriter>| {
                for mut writer in &mut writers {
                    assert!(writer.set(IVec2::new(2, 1), marked_cell('x')));
                }
            })
            .expect("system runs");
        assert_eq!(pending_of(&world, entity), PendingCells::Indices(vec![5]));
        let grid = world.get::<TerminalGrid>(entity).expect("grid exists");
        assert_eq!(grid.get(IVec2::new(2, 1)).map(|cell| cell.glyph), Some('x'));
    }

    fn positions_off_a_three_by_two_grid() -> [IVec2; 8] {
        [
            IVec2::new(3, 0),
            IVec2::new(0, 2),
            IVec2::new(-1, 0),
            IVec2::new(0, -1),
            IVec2::new(i32::MIN, 0),
            IVec2::new(0, i32::MIN),
            IVec2::MIN,
            IVec2::MAX,
        ]
    }

    #[test]
    fn canvas_set_checked_writes_inside_and_reports_outside() {
        let mut canvas = GridCanvas::new(3, 2, Cell::default());
        assert_eq!(
            canvas.set_checked(IVec2::new(2, 1), marked_cell('x')),
            Ok(())
        );
        assert_eq!(
            canvas.get(IVec2::new(2, 1)).map(|cell| cell.glyph),
            Some('x')
        );
        for position in positions_off_a_three_by_two_grid() {
            assert_eq!(
                canvas.set_checked(position, marked_cell('q')),
                Err(GridError::OutsideGrid {
                    position,
                    size: UVec2::new(3, 2)
                }),
                "{position}"
            );
        }
        let written = TerminalGrid::from(canvas);
        assert_eq!(
            written
                .cells()
                .iter()
                .filter(|cell| cell.glyph != ' ')
                .count(),
            1
        );
    }

    #[test]
    fn writer_set_checked_writes_inside_and_reports_outside() {
        let mut world = World::new();
        let entity = spawn_clean_grid(&mut world, 3, 2);
        world
            .run_system_once(|mut writers: Query<GridWriter>| {
                for mut writer in &mut writers {
                    assert_eq!(
                        writer.set_checked(IVec2::new(2, 1), marked_cell('x')),
                        Ok(())
                    );
                    for position in positions_off_a_three_by_two_grid() {
                        assert_eq!(
                            writer.set_checked(position, marked_cell('q')),
                            Err(GridError::OutsideGrid {
                                position,
                                size: UVec2::new(3, 2)
                            }),
                            "{position}"
                        );
                    }
                }
            })
            .expect("system runs");
        assert_eq!(pending_of(&world, entity), PendingCells::Indices(vec![5]));
    }

    #[test]
    fn grid_error_names_the_position_and_the_size() {
        let error = GridError::outside(IVec2::new(-1, 4), 3, 2);
        assert_eq!(
            error.to_string(),
            "cell -1,4 is outside the grid, which is 3 by 2 cells"
        );
    }

    #[test]
    fn writer_records_nothing_for_the_same_value_or_outside_the_grid() {
        let mut world = World::new();
        let entity = spawn_clean_grid(&mut world, 3, 2);
        world
            .run_system_once(|mut writers: Query<GridWriter>| {
                for mut writer in &mut writers {
                    assert!(writer.set(IVec2::new(1, 1), Cell::default()));
                    assert!(!writer.set(IVec2::new(3, 0), marked_cell('x')));
                    assert!(!writer.set(IVec2::new(-1, 0), marked_cell('x')));
                    assert_eq!(
                        writer.write_text(IVec2::new(0, 2), "abc", white_on_black()),
                        0
                    );
                }
            })
            .expect("system runs");
        assert_eq!(
            pending_of(&world, entity),
            PendingCells::Indices(Vec::new())
        );
    }

    #[test]
    fn writer_text_records_each_changed_cell_once() {
        let mut world = World::new();
        let entity = spawn_clean_grid(&mut world, 6, 2);
        world
            .run_system_once(|mut writers: Query<GridWriter>| {
                for mut writer in &mut writers {
                    assert_eq!(
                        writer.write_text(IVec2::new(4, 0), "abc", white_on_black()),
                        2
                    );
                    assert_eq!(writer.width(), 6);
                    assert_eq!(writer.height(), 2);
                    assert_eq!(
                        writer.get(IVec2::new(4, 0)).map(|cell| cell.glyph),
                        Some('a')
                    );
                }
            })
            .expect("system runs");
        assert_eq!(
            pending_of(&world, entity),
            PendingCells::Indices(vec![4, 5])
        );
    }
}
