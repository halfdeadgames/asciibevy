//! The grid data: cells of glyph, foreground color, and background color.
//!
//! A grid is built with [`GridCanvas`] and edited through [`GridWriter`]. [`TerminalGrid`] itself
//! only reads, so every edit goes through code that also records which cells changed.

use bevy::{
    ecs::{query::QueryData, reflect::ReflectComponent},
    prelude::*,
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
}

impl Cell {
    /// Creates a cell from its three parts.
    pub const fn new(glyph: char, foreground: Color, background: Color) -> Self {
        Self {
            glyph,
            foreground,
            background,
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
/// To replace a spawned grid as a whole, insert the new one with `commands.entity(e).insert(..)`,
/// which redraws it in full. Assigning through `&mut TerminalGrid` in the same frame as a
/// [`GridWriter`] edit can leave cells undrawn.
///
/// The cell count always equals `width * height` for a grid built from a [`GridCanvas`]. Loading a
/// savestate bypasses that, so the drawing code checks [`TerminalGrid::is_consistent`].
#[derive(Component, Clone, Debug, Reflect)]
#[reflect(Component)]
#[require(DirtyCells)]
pub struct TerminalGrid {
    width: u32,
    height: u32,
    cells: Vec<Cell>,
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
    pub(super) fn set(&mut self, x: u32, y: u32, cell: Cell) -> bool {
        match self.classify_edit(x, y, &cell) {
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

    /// Looks up what setting `cell` at `x`, `y` would do, so callers can skip no-op writes.
    pub(super) fn classify_edit(&self, x: u32, y: u32, cell: &Cell) -> CellEdit {
        let Some(index) = self.index_of(x, y) else {
            return CellEdit::OutsideGrid;
        };
        match self.cells.get(index) {
            None => CellEdit::OutsideGrid,
            Some(current) if current == cell => CellEdit::Unchanged,
            Some(_) => CellEdit::Changed(index),
        }
    }

    /// Writes `text` starting at `x`, `y`, clipping at the right edge.
    ///
    /// Returns how many cells were written.
    pub(super) fn write_text(
        &mut self,
        x: u32,
        y: u32,
        text: &str,
        foreground: Color,
        background: Color,
    ) -> usize {
        write_text_with(x, y, text, foreground, background, |column, row, cell| {
            self.set(column, row, cell)
        })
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

/// The one text-writing loop, shared by every type that edits cells.
fn write_text_with(
    x: u32,
    y: u32,
    text: &str,
    foreground: Color,
    background: Color,
    mut set_cell: impl FnMut(u32, u32, Cell) -> bool,
) -> usize {
    let mut written = 0;
    for (offset, glyph) in (0u32..).zip(text.chars()) {
        let Some(column) = x.checked_add(offset) else {
            break;
        };
        if !set_cell(column, y, Cell::new(glyph, foreground, background)) {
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

    /// The cell at `x` (left to right) and `y` (top to bottom), or `None` outside the canvas.
    pub fn get(&self, x: u32, y: u32) -> Option<&Cell> {
        self.grid.get(x, y)
    }

    /// Replaces the cell at `x`, `y`. Returns `false` and changes nothing outside the canvas.
    pub fn set(&mut self, x: u32, y: u32, cell: Cell) -> bool {
        self.grid.set(x, y, cell)
    }

    /// Writes `text` starting at `x`, `y`, clipping at the right edge.
    ///
    /// Returns how many cells were written.
    pub fn write_text(
        &mut self,
        x: u32,
        y: u32,
        text: &str,
        foreground: Color,
        background: Color,
    ) -> usize {
        self.grid.write_text(x, y, text, foreground, background)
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
#[derive(Component, Clone, Debug, Default, PartialEq, Eq, Reflect)]
#[reflect(Component, Default)]
pub struct DirtyCells(PendingCells);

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
    pub(super) fn mark_clean(&mut self) {
        self.0 = PendingCells::Indices(Vec::new());
    }

    /// Makes the next sync rewrite every cell, because the drawn layers may be stale.
    pub(super) fn mark_all_dirty(&mut self) {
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

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "public API that no game code uses yet")
)]
impl GridWriterItem<'_, '_> {
    /// Width in cells.
    pub fn width(&self) -> u32 {
        self.grid.width()
    }

    /// Height in cells.
    pub fn height(&self) -> u32 {
        self.grid.height()
    }

    /// The cell at `x` (left to right) and `y` (top to bottom), or `None` outside the grid.
    pub fn get(&self, x: u32, y: u32) -> Option<&Cell> {
        self.grid.get(x, y)
    }

    /// Replaces the cell at `x`, `y`. Returns `false` and changes nothing outside the grid.
    pub fn set(&mut self, x: u32, y: u32, cell: Cell) -> bool {
        match self.grid.classify_edit(x, y, &cell) {
            CellEdit::OutsideGrid => false,
            CellEdit::Unchanged => true,
            CellEdit::Changed(index) => {
                let cell_count = self.grid.cells().len();
                self.grid.set(x, y, cell);
                self.dirty_cells.record(index, cell_count);
                true
            }
        }
    }

    /// Writes `text` starting at `x`, `y`, clipping at the right edge.
    ///
    /// Returns how many cells were written.
    pub fn write_text(
        &mut self,
        x: u32,
        y: u32,
        text: &str,
        foreground: Color,
        background: Color,
    ) -> usize {
        write_text_with(x, y, text, foreground, background, |column, row, cell| {
            self.set(column, row, cell)
        })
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

    fn pending_of(world: &World, entity: Entity) -> PendingCells {
        world
            .get::<DirtyCells>(entity)
            .expect("grid has DirtyCells")
            .pending()
            .clone()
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
    fn write_text_below_the_grid_writes_nothing() {
        let mut grid = TerminalGrid::new(4, 2, Cell::default());
        assert_eq!(grid.write_text(0, 2, "abc", Color::WHITE, Color::BLACK), 0);
    }

    #[test]
    fn canvas_builds_the_same_cells_as_the_equivalent_writes() {
        let mut canvas = GridCanvas::new(4, 2, Cell::default());
        assert!(canvas.set(0, 1, marked_cell('z')));
        assert!(!canvas.set(4, 0, marked_cell('q')));
        assert_eq!(
            canvas.write_text(2, 0, "abcd", Color::WHITE, Color::BLACK),
            2
        );
        let mut expected = TerminalGrid::new(4, 2, Cell::default());
        expected.set(0, 1, marked_cell('z'));
        expected.write_text(2, 0, "abcd", Color::WHITE, Color::BLACK);
        assert_eq!((canvas.width(), canvas.height()), (4, 2));
        assert_eq!(canvas.get(2, 0).map(|cell| cell.glyph), Some('a'));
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
                    assert!(writer.set(2, 1, marked_cell('x')));
                }
            })
            .expect("system runs");
        assert_eq!(pending_of(&world, entity), PendingCells::Indices(vec![5]));
        let grid = world.get::<TerminalGrid>(entity).expect("grid exists");
        assert_eq!(grid.get(2, 1).map(|cell| cell.glyph), Some('x'));
    }

    #[test]
    fn writer_records_nothing_for_the_same_value_or_outside_the_grid() {
        let mut world = World::new();
        let entity = spawn_clean_grid(&mut world, 3, 2);
        world
            .run_system_once(|mut writers: Query<GridWriter>| {
                for mut writer in &mut writers {
                    assert!(writer.set(1, 1, Cell::default()));
                    assert!(!writer.set(3, 0, marked_cell('x')));
                    assert_eq!(
                        writer.write_text(0, 2, "abc", Color::WHITE, Color::BLACK),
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
                        writer.write_text(4, 0, "abc", Color::WHITE, Color::BLACK),
                        2
                    );
                    assert_eq!(writer.width(), 6);
                    assert_eq!(writer.height(), 2);
                    assert_eq!(writer.get(4, 0).map(|cell| cell.glyph), Some('a'));
                }
            })
            .expect("system runs");
        assert_eq!(
            pending_of(&world, entity),
            PendingCells::Indices(vec![4, 5])
        );
    }
}
