//! A grid as a window onto a larger map that the game owns.
//!
//! The library holds only the window. Give a grid layer a [`MapView`] (the map cell shown at grid
//! cell 0, 0) and the game keeps the map itself, in any form it likes. Map cells are `IVec2`s and
//! map y grows downward, like grid rows. Moving the window with [`MapViewWriterItem::set_origin`]
//! scrolls the cells that stay in view (through [`DrawTarget::scroll`]) and marks only the
//! uncovered grid cells as needing a fill. The game then takes those cells with
//! [`MapViewWriterItem::drain_pending`] (as [`PendingFill`]s) and writes them from its map with
//! [`MapViewWriterItem::set`].
//!
//! The list of cells waiting for a fill ([`PendingFills`]) is separate from the grid's list of
//! cells waiting for a redraw on the GPU. Writing a cell through the writer adds it to the
//! redraw list and leaves the fill list alone; draining the fill list leaves the redraw list alone.
//!
//! For smooth movement, [`MapViewWriterItem::follow_camera`] splits a camera position in pixels
//! into whole cells for the origin and a leftover for the layer's [`LayerOffset`].

use std::ops::Range;

use bevy::{
    ecs::{query::QueryData, reflect::ReflectComponent},
    prelude::*,
};
use bevy_save_state::SaveStateAppExt;

use super::{
    cell_layout::GridCellSize,
    cell_style::WideCharacters,
    draw::{CellRectangle, DrawTarget, HasWideCharacters, cell_position, sealed},
    grid::{Cell, CellEdit, DirtyCells, GridError, TerminalGrid},
    layers::{self, LayerOffset},
};

/// The window of a grid layer onto a map: the map cell shown at grid cell 0, 0.
///
/// Map cells are `IVec2`s with y growing downward; negative coordinates are fine. The origin is
/// private so only [`MapViewWriterItem::set_origin`] and
/// [`MapViewWriterItem::follow_camera`] change it, which keeps the grid's contents and the list
/// of cells to fill in step with it. Adding a `MapView` adds [`PendingFills`] (every cell pending,
/// so the first fill covers the whole grid) and a [`LayerOffset`] of zero.
#[derive(Component, Reflect, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[reflect(Component, Default)]
#[require(PendingFills, LayerOffset)]
pub struct MapView {
    origin: IVec2,
}

impl MapView {
    /// A view whose grid cell 0, 0 shows the map cell `origin`.
    pub const fn new(origin: IVec2) -> Self {
        Self { origin }
    }

    /// The map cell shown at grid cell 0, 0.
    pub const fn origin(&self) -> IVec2 {
        self.origin
    }

    /// The map cell shown at `grid_cell`. A grid cell left of or above the grid (a negative
    /// coordinate) gives the map cell the window would show there. A coordinate past the end of
    /// the `i32` range stays at its end.
    pub fn map_cell(&self, grid_cell: IVec2) -> IVec2 {
        self.origin.saturating_add(grid_cell)
    }

    /// The grid cell that shows `map_cell` in a grid of `width` by `height` cells, or `None` when
    /// the map cell is outside the window.
    pub fn grid_cell(&self, map_cell: IVec2, width: u32, height: u32) -> Option<IVec2> {
        let column = u32::try_from(i64::from(map_cell.x) - i64::from(self.origin.x)).ok()?;
        let row = u32::try_from(i64::from(map_cell.y) - i64::from(self.origin.y)).ok()?;
        (column < width && row < height).then(|| cell_position(column, row))
    }
}

/// What a [`PendingFills`] list holds.
#[derive(Reflect, Clone, Debug, Default, PartialEq, Eq)]
enum PendingFillCells {
    /// Every grid cell needs a fill.
    #[default]
    All,
    /// These grid cells need a fill. May hold duplicates.
    Cells(Vec<IVec2>),
}

/// The grid cells of a [`MapView`] layer that still need to be filled from the game's map.
///
/// This is not the grid's list of changed cells: that one says which cells the GPU must redraw,
/// this one says which cells the game must still write. Only [`MapViewWriterItem`] changes it. A
/// new list has every cell pending. Past half of the grid's cells it becomes "every cell". After resizing a view's
/// grid, call [`MapViewWriterItem::mark_all`].
#[derive(Component, Reflect, Clone, Debug, Default, PartialEq, Eq)]
#[reflect(Component, Default)]
pub struct PendingFills {
    cells: PendingFillCells,
}

impl PendingFills {
    fn mark(&mut self, cell: IVec2, cell_count: usize) {
        if let PendingFillCells::Cells(cells) = &mut self.cells {
            cells.push(cell);
            if cells.len() > cell_count / 2 {
                self.cells = PendingFillCells::All;
            }
        }
    }

    fn mark_all(&mut self) {
        self.cells = PendingFillCells::All;
    }

    /// Moves every pending cell by `shift`, the movement of the grid's contents, and drops those
    /// that leave a `width` by `height` grid. A list of every cell stays that way.
    fn shift(&mut self, shift: IVec2, width: u32, height: u32) {
        let PendingFillCells::Cells(cells) = &mut self.cells else {
            return;
        };
        cells.retain_mut(|cell| {
            let moved_x = i64::from(cell.x) + i64::from(shift.x);
            let moved_y = i64::from(cell.y) + i64::from(shift.y);
            match (u32::try_from(moved_x), u32::try_from(moved_y)) {
                (Ok(x), Ok(y)) if x < width && y < height => {
                    *cell = cell_position(x, y);
                    true
                }
                _ => false,
            }
        });
    }

    fn is_idle(&self) -> bool {
        matches!(&self.cells, PendingFillCells::Cells(cells) if cells.is_empty())
    }

    /// Hands out the pending cells inside a `width` by `height` grid, row by row without
    /// duplicates, and starts a fresh empty list.
    fn take(&mut self, width: u32, height: u32) -> Vec<IVec2> {
        let taken = std::mem::replace(&mut self.cells, PendingFillCells::Cells(Vec::new()));
        match taken {
            PendingFillCells::All => (0..height)
                .flat_map(|y| (0..width).map(move |x| cell_position(x, y)))
                .collect(),
            PendingFillCells::Cells(mut cells) => {
                cells.retain(|cell| {
                    u32::try_from(cell.x).is_ok_and(|x| x < width)
                        && u32::try_from(cell.y).is_ok_and(|y| y < height)
                });
                cells.sort_by_key(|cell| (cell.y, cell.x));
                cells.dedup();
                cells
            }
        }
    }
}

/// Query data for moving and filling a map window: use `Query<MapViewWriter>`.
///
/// It edits the grid like [`GridWriter`](super::GridWriter) does, recording changed cells for
/// redrawing, and implements [`DrawTarget`], so the drawing helpers work on it too.
#[derive(QueryData)]
#[query_data(mutable)]
pub struct MapViewWriter {
    view: &'static mut MapView,
    pending: &'static mut PendingFills,
    offset: &'static mut LayerOffset,
    grid: &'static mut TerminalGrid,
    dirty_cells: &'static mut DirtyCells,
    cell_size: &'static GridCellSize,
}

impl MapViewWriterItem<'_, '_> {
    /// Width in cells.
    pub fn width(&self) -> u32 {
        self.grid.width()
    }

    /// Height in cells.
    pub fn height(&self) -> u32 {
        self.grid.height()
    }

    /// The cell at grid `position` (x counts left to right, y top to bottom, both from 0), or
    /// `None` outside the grid, including at negative positions.
    pub fn get(&self, position: IVec2) -> Option<&Cell> {
        self.grid.get(position)
    }

    /// Replaces the cell at grid `position` and records it for redrawing. Returns `false` and
    /// changes nothing outside the grid. This is how the game fills the cells that
    /// [`drain_pending`](Self::drain_pending) returned.
    ///
    /// On a grid with [`WideCharacters::TwoCells`](super::WideCharacters::TwoCells), a two-column
    /// glyph also overwrites the cell to its right, and in the last column it is stored as one
    /// cell. Writing either half of a wide pair clears the other half.
    pub fn set(&mut self, position: IVec2, cell: Cell) -> bool {
        match self.grid.classify_edit(position, &cell) {
            CellEdit::OutsideGrid => false,
            CellEdit::Unchanged => true,
            CellEdit::Changed(edit) => {
                let cell_count = self.grid.cells().len();
                self.grid.apply_edit(&edit);
                for index in edit.indices() {
                    self.dirty_cells.record(index, cell_count);
                }
                true
            }
        }
    }

    /// Changes the cell at grid `position` with `change`, which gets the current cell and returns
    /// the new one, and records the changed cells for redrawing. Returns `false` and changes
    /// nothing outside the grid.
    ///
    /// ```ignore
    /// view.update(grid_cell, |cell| cell.with_foreground(RED));
    /// ```
    ///
    /// On a grid with [`WideCharacters::TwoCells`](super::WideCharacters::TwoCells), either half of
    /// a wide pair gives `change` the lead cell (the whole character), and the result applies to
    /// both halves. A result with a narrow glyph breaks the pair, as [`set`](Self::set) of that
    /// glyph at the lead would: the other half is blanked and keeps its own colors, style, and
    /// effect.
    pub fn update(&mut self, position: IVec2, change: impl FnOnce(Cell) -> Cell) -> bool {
        match self.grid.classify_update(position, change) {
            CellEdit::OutsideGrid => false,
            CellEdit::Unchanged => true,
            CellEdit::Changed(edit) => {
                let cell_count = self.grid.cells().len();
                self.grid.apply_edit(&edit);
                for index in edit.indices() {
                    self.dirty_cells.record(index, cell_count);
                }
                true
            }
        }
    }

    /// Like [`update`](Self::update), but reports a position outside the grid as an error.
    ///
    /// # Errors
    /// Returns [`GridError::OutsideGrid`] with the grid size when `position` is off the grid.
    pub fn update_checked(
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

    /// Moves the window so grid cell 0, 0 shows `new_origin`.
    ///
    /// The cells that stay in view move with [`DrawTarget::scroll`] (by the old origin minus the
    /// new one) and the cells the move uncovers get `fill` and are marked as needing a fill from
    /// the map. A move of at least the grid's width or height in one direction replaces
    /// everything, so every cell is marked. Cells that were already waiting for a fill move with
    /// the contents, so several moves in a row before [`drain_pending`](Self::drain_pending) are
    /// fine. The same origin changes nothing.
    pub fn set_origin(&mut self, new_origin: IVec2, fill: Cell) {
        let old_origin = self.view.origin;
        if new_origin == old_origin {
            return;
        }
        self.view.origin = new_origin;
        let shift_x = i64::from(old_origin.x) - i64::from(new_origin.x);
        let shift_y = i64::from(old_origin.y) - i64::from(new_origin.y);
        let (width, height) = (self.width(), self.height());
        let (Ok(shift_x), Ok(shift_y)) = (i32::try_from(shift_x), i32::try_from(shift_y)) else {
            self.pending.mark_all();
            return;
        };
        if shift_x.unsigned_abs() >= width || shift_y.unsigned_abs() >= height {
            self.pending.mark_all();
            return;
        }
        let shift = IVec2::new(shift_x, shift_y);
        self.scroll(shift, fill);
        // Cells that were waiting for a fill moved with the contents.
        self.pending.shift(shift, width, height);
        let cell_count = self.grid.cells().len();
        for y in 0..height {
            for x in 0..width {
                if is_uncovered(x, shift_x, width) || is_uncovered(y, shift_y, height) {
                    self.pending.mark(cell_position(x, y), cell_count);
                }
            }
        }
    }

    /// Marks the grid cell that shows `map_cell` as needing a fill, for a map cell that changed.
    /// A map cell outside the window changes nothing, because it is not shown.
    pub fn mark_cell(&mut self, map_cell: IVec2) {
        let cell_count = self.grid.cells().len();
        if let Some(grid_cell) =
            self.view
                .grid_cell(map_cell, self.grid.width(), self.grid.height())
        {
            self.pending.mark(grid_cell, cell_count);
        }
    }

    /// Marks every grid cell that shows a cell of `area` (in map cells) as needing a fill. The
    /// parts of `area` outside the window are skipped, and any position and size is allowed.
    pub fn mark_area(&mut self, area: CellRectangle) {
        let origin = self.view.origin;
        let columns = clipped_span(area.x, area.width, origin.x, self.grid.width());
        let rows = clipped_span(area.y, area.height, origin.y, self.grid.height());
        let cell_count = self.grid.cells().len();
        for y in rows {
            for x in columns.clone() {
                self.pending.mark(cell_position(x, y), cell_count);
            }
        }
    }

    /// Marks every grid cell as needing a fill, for example after the whole map changed or the
    /// grid was resized.
    pub fn mark_all(&mut self) {
        self.pending.mark_all();
    }

    /// Takes the cells that need a fill and empties the list. Each entry names a grid cell and
    /// the map cell it shows now, row by row from the top, without duplicates. Cells outside the
    /// grid are dropped.
    pub fn drain_pending(&mut self) -> Vec<PendingFill> {
        // Reading through the shared reference leaves the component unflagged on idle frames.
        if self.pending.is_idle() {
            return Vec::new();
        }
        let (width, height) = (self.grid.width(), self.grid.height());
        let cells = self.pending.take(width, height);
        cells
            .into_iter()
            .map(|grid_cell| PendingFill {
                grid_cell,
                map_cell: self.view.map_cell(grid_cell),
            })
            .collect()
    }

    /// Follows a camera: puts the map cell under `camera_position` at the layer's visible
    /// top-left corner, with the leftover pixels going into the layer's [`LayerOffset`].
    ///
    /// `camera_position` is in map pixels from the corner of map cell 0, 0, x right and y down
    /// (see [`split_camera_position`]). A map cell is one cell of this layer, whose size in pixels
    /// comes from the layer's [`GridCellSize`](super::GridCellSize). While that size is not known
    /// (the layer's font is not loaded), this call does nothing and nothing is logged, so the
    /// layer shows its old cells until the size is known and the call is made again. It never
    /// touches the layer's `Transform` or z.
    ///
    /// The grid draws `margin_cells` extra cells on every side, which the offset slides in and
    /// out of view, so the grid must be `2 * margin_cells` larger than the visible area in each
    /// axis; the origin and the offset both include the margin. A smaller grid trips a debug
    /// assertion. `fill` and the pending cells work as in [`set_origin`](Self::set_origin).
    pub fn follow_camera(&mut self, camera_position: Vec2, margin_cells: u32, fill: Cell) {
        let Some(cell_size) = self.cell_size.get() else {
            return;
        };
        debug_assert!(
            u64::from(self.width()) >= 2 * u64::from(margin_cells)
                && u64::from(self.height()) >= 2 * u64::from(margin_cells),
            "a grid of {}x{} cells cannot hold a margin of {margin_cells} cells on every side",
            self.width(),
            self.height()
        );
        let split = split_camera_position(camera_position, cell_size);
        let margin = margin_cells.min(i32::MAX.cast_unsigned()).cast_signed();
        // The margin is a whole number of cells, so its pixels come from the same cell size.
        let margin_pixels = UVec2::splat(margin_cells).as_vec2() * cell_size.as_vec2();
        self.set_origin(split.cell.saturating_sub(IVec2::splat(margin)), fill);
        let pixels = -(split.leftover + margin_pixels);
        if self.offset.pixels() != pixels {
            self.offset.set(pixels);
        }
    }

    /// Whether wide characters take two cells on this view's grid. The text writers use it to
    /// count columns.
    pub fn wide_characters(&self) -> WideCharacters {
        self.grid.wide_characters()
    }
}

impl sealed::Sealed for MapViewWriterItem<'_, '_> {}

impl DrawTarget for MapViewWriterItem<'_, '_> {
    fn width(&self) -> u32 {
        MapViewWriterItem::width(self)
    }

    fn height(&self) -> u32 {
        MapViewWriterItem::height(self)
    }

    fn get(&self, position: IVec2) -> Option<&Cell> {
        MapViewWriterItem::get(self, position)
    }

    fn set(&mut self, position: IVec2, cell: Cell) -> bool {
        MapViewWriterItem::set(self, position, cell)
    }

    fn update(&mut self, position: IVec2, change: impl FnOnce(Cell) -> Cell) -> bool {
        MapViewWriterItem::update(self, position, change)
    }
}

impl HasWideCharacters for MapViewWriterItem<'_, '_> {
    fn wide_characters(&self) -> WideCharacters {
        MapViewWriterItem::wide_characters(self)
    }
}

/// Whether `position` along an axis of `length` cells holds no old cell after the contents move by
/// `shift`. Requires `shift.unsigned_abs() < length`.
fn is_uncovered(position: u32, shift: i32, length: u32) -> bool {
    if shift >= 0 {
        position < shift.unsigned_abs()
    } else {
        u64::from(position) + u64::from(shift.unsigned_abs()) >= u64::from(length)
    }
}

/// The grid coordinates along one axis that show the map cells `first..first + length`, for a
/// grid showing map cells from `origin` and `limit` cells long. Empty when none do.
fn clipped_span(first: i32, length: u32, origin: i32, limit: u32) -> Range<u32> {
    let raw_start = i64::from(first) - i64::from(origin);
    let raw_end = raw_start + i64::from(length);
    let start = clamp_to_limit(raw_start, limit);
    let end = clamp_to_limit(raw_end, limit).max(start);
    start..end
}

fn clamp_to_limit(value: i64, limit: u32) -> u32 {
    value.clamp(0, i64::from(limit)) as u32
}

/// A grid cell that needs a fill and the map cell it shows, from
/// [`MapViewWriterItem::drain_pending`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PendingFill {
    /// The cell of the grid to write.
    pub grid_cell: IVec2,
    /// The map cell that grid cell shows now.
    pub map_cell: IVec2,
}

/// A camera position split into whole cells and leftover pixels, from
/// [`split_camera_position`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraSplit {
    /// The map cell the position lies in.
    pub cell: IVec2,
    /// The pixels from that cell's top-left corner to the position, x right and y down.
    pub leftover: Vec2,
}

/// Splits a position in pixels into the whole map cell it lies in and the pixels left over inside
/// that cell.
///
/// `camera_position` is measured in map pixels from the corner of map cell 0, 0 with x growing
/// right and y growing down, like a layer point, and `cell_size` is the size of one map cell in
/// pixels. The division rounds toward negative infinity, so a point left of or above the corner
/// lies in a cell with a negative coordinate, and the leftover is always from zero up to (not
/// including) the cell size: `(-0.5, 17.0)` with cells of 16 gives cell `(-1, 1)` and leftover
/// `(15.5, 1.0)`. An empty cell size or a point that is not finite gives cell and leftover zero.
/// Cells beyond the `i32` range stay at its end.
pub fn split_camera_position(camera_position: Vec2, cell_size: UVec2) -> CameraSplit {
    if cell_size.x == 0 || cell_size.y == 0 || !camera_position.is_finite() {
        return CameraSplit {
            cell: IVec2::ZERO,
            leftover: Vec2::ZERO,
        };
    }
    let cell_pixels = cell_size.as_vec2();
    let cells = (camera_position / cell_pixels).floor();
    let leftover = (camera_position - cells * cell_pixels).clamp(Vec2::ZERO, cell_pixels);
    CameraSplit {
        cell: cells.as_ivec2(),
        leftover,
    }
}

/// Saves the map view components and keeps layer offsets applied.
pub(super) fn add_map_view_support(app: &mut App) {
    app.register_saved_component::<MapView>()
        .register_saved_component::<PendingFills>();
    layers::add_layer_offset_systems(app);
}

#[cfg(test)]
mod tests {
    use bevy::ecs::system::RunSystemOnce;

    use super::*;
    use crate::terminal::{grid::GridCanvas, shape::CenteredShape};

    const BLANK: Cell = Cell::new(' ', Color::WHITE, Color::BLACK);

    /// A letter that depends on the map cell only, so a scrolled grid can be compared with a
    /// fresh fill.
    fn map_cell_glyph(map_cell: IVec2) -> char {
        let index = (i64::from(map_cell.x) + 3 * i64::from(map_cell.y)).rem_euclid(26);
        char::from(b'a' + u8::try_from(index).unwrap())
    }

    fn map_cell_content(map_cell: IVec2) -> Cell {
        Cell::new(map_cell_glyph(map_cell), Color::WHITE, Color::BLACK)
    }

    fn spawn_view(world: &mut World, width: u32, height: u32, origin: IVec2) -> Entity {
        let grid = TerminalGrid::from(GridCanvas::new(width, height, BLANK));
        world.spawn((grid, MapView::new(origin))).id()
    }

    fn fill_pending(world: &mut World) -> Vec<PendingFill> {
        world
            .run_system_once(|mut views: Query<MapViewWriter>| {
                let mut view = views.single_mut().unwrap();
                let pending = view.drain_pending();
                for fill in &pending {
                    view.set(fill.grid_cell, map_cell_content(fill.map_cell));
                }
                pending
            })
            .unwrap()
    }

    #[test]
    fn set_checked_reports_a_position_outside_the_grid() {
        let mut world = World::new();
        spawn_view(&mut world, 3, 2, IVec2::ZERO);
        world
            .run_system_once(|mut views: Query<MapViewWriter>| {
                let mut view = views.single_mut().unwrap();
                assert_eq!(view.set_checked(IVec2::new(2, 1), BLANK), Ok(()));
                assert_eq!(
                    view.set_checked(IVec2::new(3, 0), BLANK),
                    Err(GridError::OutsideGrid {
                        position: IVec2::new(3, 0),
                        size: UVec2::new(3, 2)
                    })
                );
            })
            .unwrap();
    }

    #[test]
    fn update_and_effects_work_on_a_map_view_writer_and_mark_the_cells_for_redraw() {
        use crate::terminal::cell_style::CellEffectId;

        let mut world = World::new();
        let entity = spawn_view(&mut world, 12, 2, IVec2::ZERO);
        let effect = CellEffectId::from_index(2).unwrap();
        world.get_mut::<DirtyCells>(entity).unwrap().mark_clean();
        world
            .run_system_once(move |mut views: Query<MapViewWriter>| {
                let mut view = views.single_mut().unwrap();
                assert!(view.update(IVec2::new(1, 0), |cell| cell.with_background(Color::WHITE)));
                assert!(!view.update(IVec2::new(12, 0), |cell| cell));
                assert!(view.set_effect(IVec2::new(2, 0), Some(effect)));
                view.fill_effect(CenteredShape::circle(IVec2::new(2, 0), 0.0), None);
            })
            .unwrap();
        let grid = world.get::<TerminalGrid>(entity).unwrap();
        assert_eq!(
            grid.get(IVec2::new(1, 0)).map(Cell::background),
            Some(Color::WHITE)
        );
        assert!(grid.effect_cell_indices().is_empty());
        let dirty = world.get::<DirtyCells>(entity).unwrap();
        assert_eq!(dirty.changed_indices(), Some([1, 2, 2].as_slice()));
    }

    #[test]
    fn wrapped_text_drawn_to_a_two_cell_map_view_follows_the_grids_setting() {
        use crate::terminal::{
            cell_style::{CellWidth, WideCharacters},
            paint::CellPaint,
            text_layout::{WrapLayout, WrapRules},
        };

        let mut world = World::new();
        let canvas = GridCanvas::new(8, 2, BLANK).with_wide_characters(WideCharacters::TwoCells);
        world.spawn((TerminalGrid::from(canvas), MapView::new(IVec2::ZERO)));
        world
            .run_system_once(|mut views: Query<MapViewWriter>| {
                let mut view = views.single_mut().unwrap();
                assert_eq!(view.wide_characters(), WideCharacters::TwoCells);
                // The rules are left at their default on purpose: the grid's setting wins.
                let mut layout = WrapLayout::default();
                layout.lay_out("中文字", &WrapRules::width(4));
                view.write_wrapped_text(
                    IVec2::ZERO,
                    &layout,
                    CellPaint::new(Color::WHITE, Color::BLACK),
                );
            })
            .unwrap();
        let mut grids = world.query::<&TerminalGrid>();
        let grid = grids.single(&world).unwrap();
        let at = |x: i32, y: i32| *grid.get(IVec2::new(x, y)).unwrap();
        assert_eq!(
            (at(0, 0).glyph(), at(0, 0).width()),
            ('中', CellWidth::WideLead)
        );
        assert_eq!(at(1, 0).width(), CellWidth::WideContinuation);
        assert_eq!(at(2, 0).glyph(), '文');
        assert_eq!(at(0, 1).glyph(), '字');
    }

    fn drain(world: &mut World) -> Vec<IVec2> {
        world
            .run_system_once(|mut views: Query<MapViewWriter>| {
                let mut view = views.single_mut().unwrap();
                view.drain_pending()
                    .into_iter()
                    .map(|fill| fill.grid_cell)
                    .collect::<Vec<_>>()
            })
            .unwrap()
    }

    fn every_cell_matches_the_map(world: &mut World) -> bool {
        let mut views = world.query::<(&TerminalGrid, &MapView)>();
        let (grid, view) = views.single(world).unwrap();
        (0..grid.height()).all(|y| {
            (0..grid.width()).all(|x| {
                let grid_cell = cell_position(x, y);
                let expected = map_cell_content(view.map_cell(grid_cell));
                grid.get(grid_cell) == Some(&expected)
            })
        })
    }

    /// Fills a window at `old_origin`, moves it to `new_origin`, and checks that the cells that
    /// were not marked already show the right map cells. Returns the number of marked cells after
    /// checking that filling them completes the grid.
    fn scroll_and_check(width: u32, height: u32, old_origin: IVec2, new_origin: IVec2) -> usize {
        let mut world = World::new();
        spawn_view(&mut world, width, height, old_origin);
        fill_pending(&mut world);
        assert!(every_cell_matches_the_map(&mut world));
        let marked = world
            .run_system_once(move |mut views: Query<MapViewWriter>| {
                let mut view = views.single_mut().unwrap();
                view.set_origin(new_origin, BLANK);
                let pending = view.drain_pending();
                for y in 0..height {
                    for x in 0..width {
                        let grid_cell = cell_position(x, y);
                        if pending.iter().any(|fill| fill.grid_cell == grid_cell) {
                            continue;
                        }
                        let expected = map_cell_content(view.view.map_cell(grid_cell));
                        assert_eq!(view.get(grid_cell), Some(&expected), "{grid_cell}");
                    }
                }
                for fill in &pending {
                    view.set(fill.grid_cell, map_cell_content(fill.map_cell));
                }
                pending.len()
            })
            .unwrap();
        assert!(every_cell_matches_the_map(&mut world));
        marked
    }

    fn uncovered_count(width: u32, height: u32, shift: IVec2) -> usize {
        let kept_columns = width.saturating_sub(shift.x.unsigned_abs());
        let kept_rows = height.saturating_sub(shift.y.unsigned_abs());
        (width * height - kept_columns * kept_rows) as usize
    }

    #[test]
    fn scrolling_in_all_eight_directions_marks_exactly_the_uncovered_cells() {
        let origin = IVec2::new(10, 20);
        for step_y in -1..=1 {
            for step_x in -1..=1 {
                if step_x == 0 && step_y == 0 {
                    continue;
                }
                let step = IVec2::new(step_x, step_y);
                let marked = scroll_and_check(6, 4, origin, origin + step);
                assert_eq!(marked, uncovered_count(6, 4, step), "{step}");
            }
        }
    }

    #[test]
    fn scrolling_two_cells_marks_two_strips() {
        for step in [IVec2::new(2, 0), IVec2::new(0, -2), IVec2::new(-2, 1)] {
            let marked = scroll_and_check(8, 6, IVec2::ZERO, step);
            assert_eq!(marked, uncovered_count(8, 6, -step), "{step}");
        }
    }

    #[test]
    fn a_scroll_of_the_grid_size_or_more_marks_every_cell() {
        let old_origin = IVec2::new(-3, 5);
        for step in [
            IVec2::new(6, 0),
            IVec2::new(0, -4),
            IVec2::new(100, 100),
            IVec2::new(-7, 2),
            IVec2::MAX,
        ] {
            let new_origin = old_origin.wrapping_add(step);
            let marked = scroll_and_check(6, 4, old_origin, new_origin);
            assert_eq!(marked, 24, "{step}");
        }
    }

    #[test]
    fn scrolling_across_negative_origins_matches_a_fresh_fill() {
        let marked = scroll_and_check(6, 4, IVec2::new(-2, -1), IVec2::new(-3, 0));
        assert_eq!(marked, uncovered_count(6, 4, IVec2::new(1, -1)));
        let lowest = IVec2::MIN;
        scroll_and_check(6, 4, lowest, lowest + IVec2::X);
        scroll_and_check(6, 4, IVec2::new(-1_000_000, 7), IVec2::new(1_000_000, -7));
    }

    #[test]
    fn the_same_origin_changes_nothing() {
        let mut world = World::new();
        spawn_view(&mut world, 6, 4, IVec2::new(1, 2));
        fill_pending(&mut world);
        world
            .run_system_once(|mut views: Query<MapViewWriter>| {
                views
                    .single_mut()
                    .unwrap()
                    .set_origin(IVec2::new(1, 2), BLANK);
            })
            .unwrap();
        assert!(drain(&mut world).is_empty());
    }

    #[test]
    fn a_new_view_has_every_cell_pending_and_draining_clears_the_list() {
        let mut world = World::new();
        spawn_view(&mut world, 3, 2, IVec2::new(5, 5));
        let first = world
            .run_system_once(|mut views: Query<MapViewWriter>| {
                views.single_mut().unwrap().drain_pending()
            })
            .unwrap();
        let expected: Vec<PendingFill> = (0..2)
            .flat_map(|y| {
                (0..3).map(move |x| {
                    let grid_cell = IVec2::new(x, y);
                    PendingFill {
                        grid_cell,
                        map_cell: IVec2::new(5, 5) + grid_cell,
                    }
                })
            })
            .collect();
        assert_eq!(first, expected);
        assert!(drain(&mut world).is_empty());
    }

    #[test]
    fn mark_area_clips_to_the_window() {
        let mut world = World::new();
        spawn_view(&mut world, 6, 4, IVec2::new(10, -5));
        fill_pending(&mut world);
        world
            .run_system_once(|mut views: Query<MapViewWriter>| {
                let mut view = views.single_mut().unwrap();
                view.mark_area(CellRectangle::new(8, -6, 4, 3));
            })
            .unwrap();
        let expected = vec![
            IVec2::new(0, 0),
            IVec2::new(1, 0),
            IVec2::new(0, 1),
            IVec2::new(1, 1),
        ];
        assert_eq!(drain(&mut world), expected);
    }

    #[test]
    fn mark_area_outside_the_window_or_empty_marks_nothing() {
        let mut world = World::new();
        spawn_view(&mut world, 6, 4, IVec2::ZERO);
        fill_pending(&mut world);
        world
            .run_system_once(|mut views: Query<MapViewWriter>| {
                let mut view = views.single_mut().unwrap();
                view.mark_area(CellRectangle::new(6, 0, 3, 3));
                view.mark_area(CellRectangle::new(-9, 0, 9, 4));
                view.mark_area(CellRectangle::new(1, 1, 0, 3));
                view.mark_area(CellRectangle::new(1, 1, 3, 0));
            })
            .unwrap();
        assert!(drain(&mut world).is_empty());
    }

    #[test]
    fn mark_area_with_extreme_values_does_not_panic() {
        let mut world = World::new();
        spawn_view(&mut world, 6, 4, IVec2::ZERO);
        fill_pending(&mut world);
        world
            .run_system_once(|mut views: Query<MapViewWriter>| {
                let mut view = views.single_mut().unwrap();
                view.mark_area(CellRectangle::new(i32::MIN, i32::MIN, u32::MAX, u32::MAX));
            })
            .unwrap();
        assert_eq!(drain(&mut world).len(), 24);
    }

    #[test]
    fn mark_cell_marks_one_cell_and_skips_cells_outside() {
        let mut world = World::new();
        spawn_view(&mut world, 6, 4, IVec2::new(-2, -2));
        fill_pending(&mut world);
        world
            .run_system_once(|mut views: Query<MapViewWriter>| {
                let mut view = views.single_mut().unwrap();
                view.mark_cell(IVec2::new(0, 0));
                view.mark_cell(IVec2::new(0, 0));
                view.mark_cell(IVec2::new(-3, 0));
                view.mark_cell(IVec2::new(4, 0));
                view.mark_cell(IVec2::new(0, 2));
            })
            .unwrap();
        assert_eq!(drain(&mut world), vec![IVec2::new(2, 2)]);
    }

    #[test]
    fn mark_all_marks_every_cell() {
        let mut world = World::new();
        spawn_view(&mut world, 6, 4, IVec2::ZERO);
        fill_pending(&mut world);
        world
            .run_system_once(|mut views: Query<MapViewWriter>| {
                views.single_mut().unwrap().mark_all();
            })
            .unwrap();
        assert_eq!(drain(&mut world).len(), 24);
    }

    #[test]
    fn many_marked_cells_switch_to_every_cell() {
        let mut pending = PendingFills {
            cells: PendingFillCells::Cells(Vec::new()),
        };
        for x in 0..3 {
            pending.mark(IVec2::new(x, 0), 4);
        }
        assert_eq!(pending.cells, PendingFillCells::All);
    }

    #[test]
    fn scrolling_records_cells_for_redraw() {
        let mut world = World::new();
        let entity = spawn_view(&mut world, 6, 4, IVec2::ZERO);
        fill_pending(&mut world);
        world
            .get_mut::<DirtyCells>(entity)
            .unwrap()
            .bypass_change_detection()
            .mark_clean();
        world
            .run_system_once(|mut views: Query<MapViewWriter>| {
                views
                    .single_mut()
                    .unwrap()
                    .set_origin(IVec2::new(1, 0), BLANK);
            })
            .unwrap();
        let dirty_cells = world.get::<DirtyCells>(entity).unwrap();
        let changed = dirty_cells.changed_indices().map_or(1, <[usize]>::len);
        assert!(dirty_cells.redraws_everything() || changed > 0);
    }

    #[test]
    fn follow_camera_sets_the_origin_and_the_layer_offset_together() {
        let mut world = World::new();
        let entity = spawn_view(&mut world, 6, 4, IVec2::ZERO);
        world
            .entity_mut(entity)
            .insert(GridCellSize::known(UVec2::new(16, 16)));
        world
            .run_system_once(|mut views: Query<MapViewWriter>| {
                views
                    .single_mut()
                    .unwrap()
                    .follow_camera(Vec2::new(-20.0, 40.5), 1, BLANK);
            })
            .unwrap();
        let view = world.get::<MapView>(entity).unwrap();
        assert_eq!(view.origin(), IVec2::new(-3, 1));
        let offset = world.get::<LayerOffset>(entity).unwrap();
        assert_eq!(offset.pixels(), Vec2::new(-28.0, -24.5));
    }

    #[test]
    fn follow_camera_does_nothing_while_the_cell_size_is_unknown() {
        let mut world = World::new();
        let entity = spawn_view(&mut world, 6, 4, IVec2::new(2, 2));
        world
            .run_system_once(|mut views: Query<MapViewWriter>| {
                views
                    .single_mut()
                    .unwrap()
                    .follow_camera(Vec2::new(-20.0, 40.5), 1, BLANK);
            })
            .unwrap();
        assert_eq!(
            world.get::<MapView>(entity).unwrap().origin(),
            IVec2::new(2, 2)
        );
        assert_eq!(
            world.get::<LayerOffset>(entity).unwrap().pixels(),
            Vec2::ZERO
        );
    }

    #[test]
    fn map_cell_and_grid_cell_are_inverse_inside_the_window() {
        let view = MapView::new(IVec2::new(-3, 7));
        assert_eq!(view.map_cell(IVec2::ZERO), IVec2::new(-3, 7));
        assert_eq!(view.map_cell(IVec2::new(4, 2)), IVec2::new(1, 9));
        assert_eq!(
            view.grid_cell(IVec2::new(1, 9), 6, 4),
            Some(IVec2::new(4, 2))
        );
        assert_eq!(view.grid_cell(IVec2::new(-4, 7), 6, 4), None);
        assert_eq!(view.grid_cell(IVec2::new(3, 7), 6, 4), None);
        assert_eq!(view.grid_cell(IVec2::new(-3, 11), 6, 4), None);
        assert_eq!(view.grid_cell(IVec2::new(-3, 7), 0, 4), None);
    }

    #[test]
    fn negative_grid_cells_map_outside_the_window_and_round_trip_inside_it() {
        let view = MapView::new(IVec2::new(-3, 7));
        let outside = IVec2::new(-1, -2);
        assert_eq!(view.map_cell(outside), IVec2::new(-4, 5));
        assert_eq!(view.grid_cell(view.map_cell(outside), 6, 4), None);
        for grid_cell in [IVec2::ZERO, IVec2::new(5, 3), IVec2::new(2, 1)] {
            let map_cell = view.map_cell(grid_cell);
            assert_eq!(view.grid_cell(map_cell, 6, 4), Some(grid_cell));
        }
    }

    #[test]
    fn map_cells_saturate_instead_of_overflowing() {
        let view = MapView::new(IVec2::MAX);
        assert_eq!(view.map_cell(IVec2::MAX), IVec2::MAX);
        let view = MapView::new(IVec2::MIN);
        assert_eq!(view.map_cell(IVec2::MIN), IVec2::MIN);
        let view = MapView::new(IVec2::MIN);
        assert_eq!(view.grid_cell(IVec2::MAX, u32::MAX, u32::MAX), None);
    }

    #[test]
    fn whole_cells_round_toward_negative_infinity() {
        let size = UVec2::new(16, 16);
        let split = |x, y, size| split_camera_position(Vec2::new(x, y), size);
        let expected = |cell: IVec2, leftover: Vec2| CameraSplit { cell, leftover };
        assert_eq!(
            split(-0.5, 17.0, size),
            expected(IVec2::new(-1, 1), Vec2::new(15.5, 1.0))
        );
        assert_eq!(
            split(-16.0, -17.0, size),
            expected(IVec2::new(-1, -2), Vec2::new(0.0, 15.0))
        );
        assert_eq!(
            split(0.0, 32.0, size),
            expected(IVec2::new(0, 2), Vec2::ZERO)
        );
        assert_eq!(
            split(12.0, 5.0, UVec2::new(8, 16)),
            expected(IVec2::new(1, 0), Vec2::new(4.0, 5.0))
        );
    }

    #[test]
    fn whole_cells_handle_empty_sizes_and_odd_points() {
        let zero = CameraSplit {
            cell: IVec2::ZERO,
            leftover: Vec2::ZERO,
        };
        let point = Vec2::new(5.0, 5.0);
        assert_eq!(split_camera_position(point, UVec2::new(0, 16)), zero);
        assert_eq!(split_camera_position(point, UVec2::new(16, 0)), zero);
        let size = UVec2::splat(16);
        let not_a_number = Vec2::new(f32::NAN, 5.0);
        assert_eq!(split_camera_position(not_a_number, size), zero);
        let infinite = Vec2::new(f32::INFINITY, 5.0);
        assert_eq!(split_camera_position(infinite, size), zero);
        let huge = split_camera_position(Vec2::splat(f32::MAX), size);
        assert_eq!(huge.cell, IVec2::MAX);
        assert!((0.0..=16.0).contains(&huge.leftover.x));
    }

    #[test]
    fn moving_twice_before_draining_still_fills_every_cell() {
        let mut world = World::new();
        spawn_view(&mut world, 6, 4, IVec2::new(-2, 3));
        fill_pending(&mut world);
        world
            .run_system_once(|mut views: Query<MapViewWriter>| {
                let mut view = views.single_mut().unwrap();
                view.mark_cell(IVec2::new(0, 4));
                view.mark_area(CellRectangle::new(1, 3, 2, 2));
                view.set_origin(IVec2::new(-1, 3), BLANK);
                view.set_origin(IVec2::new(-1, 2), BLANK);
                view.set_origin(IVec2::new(-3, 2), BLANK);
            })
            .unwrap();
        fill_pending(&mut world);
        assert!(every_cell_matches_the_map(&mut world));
    }
}
