//! The grid data: cells of glyph, foreground color, and background color.

use bevy::{ecs::reflect::ReflectComponent, prelude::*};

/// One character position of a terminal grid.
#[derive(Clone, Copy, Debug, PartialEq, Reflect)]
pub struct Cell {
    /// Character to draw. Characters missing from the font draw as `?`.
    pub glyph: char,
    /// Color the glyph is tinted with.
    pub fg: Color,
    /// Color of the full-cell background behind the glyph.
    pub bg: Color,
}

impl Cell {
    /// Creates a cell from its three parts.
    pub const fn new(glyph: char, fg: Color, bg: Color) -> Self {
        Self { glyph, fg, bg }
    }
}

impl Default for Cell {
    fn default() -> Self {
        Self::new(' ', Color::WHITE, Color::BLACK)
    }
}

/// A rectangle of [`Cell`]s stored row by row, with row 0 at the top.
///
/// The cell count always equals `width * height` when built with [`TerminalGrid::new`]. Loading a
/// savestate bypasses the constructor, so the drawing code checks [`TerminalGrid::is_consistent`].
#[derive(Component, Clone, Debug, Reflect)]
#[reflect(Component)]
pub struct TerminalGrid {
    width: u32,
    height: u32,
    cells: Vec<Cell>,
    // Not saved: a loaded grid defaults to `All`, so it redraws fully.
    #[reflect(ignore)]
    dirty_cells: DirtyCells,
}

/// Which cells changed since the drawing code last looked.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) enum DirtyCells {
    /// Redraw every cell.
    #[default]
    All,
    /// Row-major indices of changed cells. May hold duplicates.
    Indices(Vec<usize>),
}

impl TerminalGrid {
    /// Creates a grid of `width` by `height` cells, all set to `fill`.
    pub fn new(width: u32, height: u32, fill: Cell) -> Self {
        let cell_count = width as usize * height as usize;
        Self {
            width,
            height,
            cells: vec![fill; cell_count],
            dirty_cells: DirtyCells::All,
        }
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

    /// The cell at `x` (left to right) and `y` (top to bottom), or `None` outside the grid.
    pub fn get(&self, x: u32, y: u32) -> Option<&Cell> {
        self.index_of(x, y).and_then(|index| self.cells.get(index))
    }

    /// Replaces the cell at `x`, `y`. Returns `false` and changes nothing outside the grid.
    pub fn set(&mut self, x: u32, y: u32, cell: Cell) -> bool {
        let Some(index) = self.index_of(x, y) else {
            return false;
        };
        let Some(slot) = self.cells.get_mut(index) else {
            return false;
        };
        if *slot != cell {
            *slot = cell;
            self.record_dirty_cell(index);
        }
        true
    }

    /// Hands the drawing code the changed cells and starts a fresh empty list.
    pub(super) fn take_dirty_cells(&mut self) -> DirtyCells {
        std::mem::replace(&mut self.dirty_cells, DirtyCells::Indices(Vec::new()))
    }

    /// Forgets all pending changes, because the layers were just rebuilt from the full grid.
    pub(super) fn mark_all_cells_clean(&mut self) {
        self.dirty_cells = DirtyCells::Indices(Vec::new());
    }

    /// Makes the next sync rewrite every cell, because the drawn layers may be stale.
    pub(super) fn mark_all_cells_dirty(&mut self) {
        self.dirty_cells = DirtyCells::All;
    }

    fn record_dirty_cell(&mut self, index: usize) {
        let redraw_all_above = self.cells.len() / 2;
        if let DirtyCells::Indices(indices) = &mut self.dirty_cells {
            indices.push(index);
            if indices.len() > redraw_all_above {
                self.dirty_cells = DirtyCells::All;
            }
        }
    }

    /// Writes `text` starting at `x`, `y`, clipping at the right edge.
    ///
    /// Returns how many cells were written.
    pub fn write_text(&mut self, x: u32, y: u32, text: &str, fg: Color, bg: Color) -> usize {
        let mut written = 0;
        for (offset, glyph) in (0u32..).zip(text.chars()) {
            let Some(column) = x.checked_add(offset) else {
                break;
            };
            if !self.set(column, y, Cell::new(glyph, fg, bg)) {
                break;
            }
            written += 1;
        }
        written
    }

    /// Breaks the length invariant the way a savestate load could.
    #[cfg(test)]
    pub(super) fn truncate_cells_for_test(&mut self) {
        self.cells.pop();
    }

    fn index_of(&self, x: u32, y: u32) -> Option<usize> {
        if x >= self.width || y >= self.height {
            return None;
        }
        Some(y as usize * self.width as usize + x as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marked_cell(glyph: char) -> Cell {
        Cell::new(glyph, Color::WHITE, Color::BLACK)
    }

    #[test]
    fn index_is_row_major_from_the_top() {
        let mut grid = TerminalGrid::new(3, 2, Cell::default());
        assert!(grid.set(2, 1, marked_cell('x')));
        assert_eq!(grid.cells()[5].glyph, 'x');
        assert_eq!(grid.get(2, 1).map(|cell| cell.glyph), Some('x'));
        assert!(grid.set(0, 0, marked_cell('t')));
        assert_eq!(grid.cells()[0].glyph, 't');
    }

    #[test]
    fn out_of_bounds_is_rejected() {
        let mut grid = TerminalGrid::new(3, 2, Cell::default());
        assert!(!grid.set(3, 0, marked_cell('x')));
        assert!(!grid.set(0, 2, marked_cell('x')));
        assert!(grid.get(3, 0).is_none());
        assert!(grid.get(0, 2).is_none());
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
        let written = grid.write_text(2, 0, "abcd", Color::WHITE, Color::BLACK);
        assert_eq!(written, 2);
        assert_eq!(grid.get(2, 0).map(|cell| cell.glyph), Some('a'));
        assert_eq!(grid.get(3, 0).map(|cell| cell.glyph), Some('b'));
        assert_eq!(grid.get(0, 1).map(|cell| cell.glyph), Some(' '));
    }

    #[test]
    fn new_grid_is_fully_dirty() {
        let mut grid = TerminalGrid::new(3, 2, Cell::default());
        assert_eq!(grid.take_dirty_cells(), DirtyCells::All);
        assert_eq!(grid.take_dirty_cells(), DirtyCells::Indices(Vec::new()));
    }

    #[test]
    fn changing_a_cell_records_its_index() {
        let mut grid = TerminalGrid::new(3, 2, Cell::default());
        grid.take_dirty_cells();
        grid.set(2, 1, marked_cell('x'));
        assert_eq!(grid.take_dirty_cells(), DirtyCells::Indices(vec![5]));
    }

    #[test]
    fn setting_the_same_cell_records_nothing() {
        let mut grid = TerminalGrid::new(3, 2, Cell::default());
        grid.take_dirty_cells();
        assert!(grid.set(1, 1, Cell::default()));
        assert_eq!(grid.take_dirty_cells(), DirtyCells::Indices(Vec::new()));
    }

    #[test]
    fn many_changes_switch_to_all() {
        let mut grid = TerminalGrid::new(2, 2, Cell::default());
        grid.take_dirty_cells();
        grid.set(0, 0, marked_cell('a'));
        grid.set(1, 0, marked_cell('b'));
        assert_eq!(grid.take_dirty_cells(), DirtyCells::Indices(vec![0, 1]));
        grid.set(0, 0, marked_cell('c'));
        grid.set(1, 0, marked_cell('d'));
        grid.set(0, 1, marked_cell('e'));
        assert_eq!(grid.take_dirty_cells(), DirtyCells::All);
    }

    #[test]
    fn out_of_bounds_set_records_nothing() {
        let mut grid = TerminalGrid::new(3, 2, Cell::default());
        grid.take_dirty_cells();
        assert!(!grid.set(3, 0, marked_cell('x')));
        assert_eq!(grid.take_dirty_cells(), DirtyCells::Indices(Vec::new()));
    }

    #[test]
    fn write_text_below_the_grid_writes_nothing() {
        let mut grid = TerminalGrid::new(4, 2, Cell::default());
        assert_eq!(grid.write_text(0, 2, "abc", Color::WHITE, Color::BLACK), 0);
    }
}
