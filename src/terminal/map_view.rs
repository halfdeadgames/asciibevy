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
//! A roguelike's map window follows the player and fills what scrolled into view, without any
//! pixel math:
//!
//! ```ignore
//! screen.push_layer((Panel::new(CellRectangle::new(0, 0, 60, 40)), MapView::new(IVec2::ZERO)));
//!
//! fn draw_map(player: Res<Player>, dungeon: Res<Dungeon>, mut view: Single<MapViewWriter>) {
//!     view.follow_cell(player.cell);
//!     view.fill_pending(|map_cell| dungeon.cell(map_cell));
//! }
//! ```
//!
//! [`MapViewWriterItem::follow_cell`] and [`MapViewWriterItem::follow_point`] center a map cell or
//! a map point (a fraction scrolls smoothly) in the visible area, which is the grid minus the
//! view's margin on every side (divided by the layer's [`LayerPlacement`] zoom). A view with map
//! bounds ([`MapView::with_map_bounds`]) keeps the edges of a finite map out of view. For a camera
//! in pixels, [`MapViewWriterItem::follow_camera`] splits the position into whole cells for the
//! origin and a leftover for the layer's [`LayerOffset`].
//!
//! A [`HighlightLayer`](super::HighlightLayer) over a map view gets a view of its own that
//! mirrors the map's origin and offset every frame, so its cells are map cells too.

use std::ops::Range;

use bevy::{
    ecs::{entity::EntityHashSet, query::QueryData, reflect::ReflectComponent},
    prelude::*,
};

use super::{
    camera_framing::{MapAlignment, clamp_axis, snap_to_pixels},
    cell_layout::GridCellSize,
    cell_style::WideCharacters,
    draw::{CellRectangle, DrawTarget, HasWideCharacters, cell_position, sealed},
    grid::{Cell, CellEdit, DirtyCells, GridError, TerminalGrid},
    layer_placement::LayerPlacement,
    layers::{self, LayerOffset},
};
use crate::save_support::SaveStateAppExt;

/// The extra cells a [`MapView`] grid has on every side unless [`MapView::with_margin`] says
/// otherwise.
const DEFAULT_MARGIN_CELLS: u32 = 1;

/// The window of a grid layer onto a map: the map cell shown at grid cell 0, 0.
///
/// Map cells are `IVec2`s with y growing downward; negative coordinates are fine. The origin is
/// private so only [`MapViewWriterItem::set_origin`] and the follow methods change it, which keeps
/// the grid's contents and the list of cells to fill in step with it. Adding a `MapView` adds
/// [`PendingFills`] (every cell pending, so the first fill covers the whole grid) and a
/// [`LayerOffset`] of zero.
///
/// The margin is the number of extra grid cells on every side of the visible area. The sub-cell
/// offset of a smooth follow slides these cells in and out of view, so the grid must be
/// `2 * margin` cells larger than the visible area on each axis. A layer that is also a
/// [`Panel`](super::Panel) gets exactly that size from the panel sizing.
///
/// ```ignore
/// MapView::new(IVec2::ZERO)
///     .with_margin(1)
///     .with_blank(Cell::new(' ', Color::WHITE, Color::BLACK))
///     .with_map_bounds(CellRectangle::new(0, 0, 120, 80))
///     .with_alignment(MapAlignment::Center, MapAlignment::Center)
/// ```
#[derive(Component, Reflect, Clone, Copy, Debug, PartialEq)]
#[reflect(Component, Default)]
#[require(PendingFills, LayerOffset)]
pub struct MapView {
    origin: IVec2,
    #[reflect(default = "default_margin_cells")]
    margin: u32,
    #[reflect(default)]
    blank: Cell,
    #[reflect(default)]
    map_bounds: Option<CellRectangle>,
    #[reflect(default)]
    horizontal_alignment: MapAlignment,
    #[reflect(default)]
    vertical_alignment: MapAlignment,
}

const fn default_margin_cells() -> u32 {
    DEFAULT_MARGIN_CELLS
}

impl Default for MapView {
    fn default() -> Self {
        Self::new(IVec2::ZERO)
    }
}

impl MapView {
    /// A view whose grid cell 0, 0 shows the map cell `origin`, with a margin of 1 cell, the
    /// default [`Cell`] as the blank, and no map bounds.
    pub const fn new(origin: IVec2) -> Self {
        Self {
            origin,
            margin: DEFAULT_MARGIN_CELLS,
            blank: Cell::new(' ', Color::WHITE, Color::BLACK),
            map_bounds: None,
            horizontal_alignment: MapAlignment::Center,
            vertical_alignment: MapAlignment::Center,
        }
    }

    /// This view with `margin` extra grid cells on every side of the visible area.
    #[must_use]
    pub const fn with_margin(mut self, margin: u32) -> Self {
        self.margin = margin;
        self
    }

    /// This view with `blank` as the cell that scrolling leaves in the cells it uncovers, until
    /// the game fills them. On a layer that is also a [`Panel`](super::Panel), this is the one
    /// blank: it also fills the cells of the panel's grid when it is created or grown, and the
    /// panel's own blank ([`Panel::with_blank`](super::Panel::with_blank)) is ignored.
    #[must_use]
    pub const fn with_blank(mut self, blank: Cell) -> Self {
        self.blank = blank;
        self
    }

    /// This view for a finite map of `bounds` (in map cells): following keeps the map's edges out
    /// of view, and a map smaller than the visible area sits as the alignment says.
    #[must_use]
    pub const fn with_map_bounds(mut self, bounds: CellRectangle) -> Self {
        self.map_bounds = Some(bounds);
        self
    }

    /// This view with the alignment of a map smaller than the visible area on each axis. It
    /// matters only with map bounds. The default is [`MapAlignment::Center`] on both.
    #[must_use]
    pub const fn with_alignment(
        mut self,
        horizontal: MapAlignment,
        vertical: MapAlignment,
    ) -> Self {
        self.horizontal_alignment = horizontal;
        self.vertical_alignment = vertical;
        self
    }

    /// The extra grid cells on every side of the visible area.
    pub const fn margin(&self) -> u32 {
        self.margin
    }

    /// The cell that scrolling leaves in uncovered cells.
    pub const fn blank(&self) -> Cell {
        self.blank
    }

    /// The bounds of the finite map in map cells, or `None` for an endless map.
    pub const fn map_bounds(&self) -> Option<CellRectangle> {
        self.map_bounds
    }

    /// How a map narrower than the visible area sits horizontally.
    pub const fn horizontal_alignment(&self) -> MapAlignment {
        self.horizontal_alignment
    }

    /// How a map shorter than the visible area sits vertically.
    pub const fn vertical_alignment(&self) -> MapAlignment {
        self.vertical_alignment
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

    pub(super) fn mark_all(&mut self) {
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
///
/// It reads the layer's [`LayerPlacement`](super::LayerPlacement) (for the zoom that following
/// uses), so one system cannot hold it together with a `Query<&mut LayerPlacement>` over the same
/// layers: Bevy reports a query conflict. Change the zoom in a separate system ordered before the
/// one that follows.
#[derive(QueryData)]
#[query_data(mutable)]
pub struct MapViewWriter {
    view: &'static mut MapView,
    pending: &'static mut PendingFills,
    offset: &'static mut LayerOffset,
    grid: &'static mut TerminalGrid,
    dirty_cells: &'static mut DirtyCells,
    cell_size: &'static GridCellSize,
    placement: Option<&'static LayerPlacement>,
}

impl MapViewWriterItem<'_, '_> {
    /// The map cell shown at grid cell 0, 0.
    pub fn origin(&self) -> IVec2 {
        self.view.origin
    }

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
    /// new one) and the cells the move uncovers get the view's blank cell
    /// ([`MapView::with_blank`]) and are marked as needing a fill from the map.
    /// A move of at least the grid's width or height in one direction (a teleport) replaces
    /// everything: every cell is set to the view's blank cell and marked, so no stale content from
    /// the old origin stays visible if the fill skips a cell. Cells that were already waiting for a fill move with
    /// the contents, so several moves in a row before [`drain_pending`](Self::drain_pending) are
    /// fine. The same origin changes nothing.
    pub fn set_origin(&mut self, new_origin: IVec2) {
        let fill = self.view.blank;
        let old_origin = self.view.origin;
        if new_origin == old_origin {
            return;
        }
        self.view.origin = new_origin;
        let shift_x = i64::from(old_origin.x) - i64::from(new_origin.x);
        let shift_y = i64::from(old_origin.y) - i64::from(new_origin.y);
        let (width, height) = (self.width(), self.height());
        let (Ok(shift_x), Ok(shift_y)) = (i32::try_from(shift_x), i32::try_from(shift_y)) else {
            self.clear(fill);
            self.pending.mark_all();
            return;
        };
        if shift_x.unsigned_abs() >= width || shift_y.unsigned_abs() >= height {
            self.clear(fill);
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

    /// Changes the origin without scrolling the cells, without marking any cell as needing a fill,
    /// and without touching the layer's [`LayerOffset`]. The cells stay exactly where they are and
    /// now show the map cells of the new origin.
    ///
    /// Use this when you redraw the layer yourself, for example fixed art with a map block that
    /// you write again for the new origin. [`set_origin`](Self::set_origin) is the opposite: it
    /// scrolls the cells that stay in view, blanks the uncovered ones, and marks them to be filled.
    /// The writer's mutable access flags the [`MapView`] as changed, so a system using
    /// `Changed<MapView>` sees the move.
    ///
    /// ```ignore
    /// view.set_origin_in_place(IVec2::new(10, 4));
    /// ```
    pub fn set_origin_in_place(&mut self, new_origin: IVec2) {
        if self.view.origin != new_origin {
            self.view.origin = new_origin;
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

    /// Takes the cells that need a fill, empties the list, and writes each one with the cell that
    /// `content` returns for the map cell it shows now.
    ///
    /// ```ignore
    /// view.fill_pending(|map_cell| dungeon.cell(map_cell));
    /// ```
    ///
    /// `content` runs once per pending cell, row by row from the top, and not at all when nothing
    /// is pending. This is [`drain_pending`](Self::drain_pending) followed by
    /// [`set`](Self::set) for each entry.
    pub fn fill_pending(&mut self, mut content: impl FnMut(IVec2) -> Cell) {
        for fill in self.drain_pending() {
            self.set(fill.grid_cell, content(fill.map_cell));
        }
    }

    /// Moves the window so the map cell `cell` is at the center of the visible area, with the
    /// same edge handling as [`follow_point`](Self::follow_point).
    ///
    /// At zoom 1 the window rests on whole cells (a fractional zoom cannot): `cell` lands at visible column
    /// `floor(visible_width / 2)` and row `floor(visible_height / 2)`, so an odd size puts it in
    /// the middle and an even size puts it one cell right of and below the middle line. The
    /// layer's offset is zero at rest.
    ///
    /// ```ignore
    /// view.follow_cell(player.cell);
    /// ```
    pub fn follow_cell(&mut self, cell: IVec2) {
        self.follow_point(self.whole_cell_point(cell));
    }

    /// The point that [`follow_point`](Self::follow_point) must center so that `cell` lands at
    /// visible column `floor(visible_width / 2)` and row `floor(visible_height / 2)`, which gives
    /// a whole-cell origin with no leftover offset.
    pub(super) fn whole_cell_point(&self, cell: IVec2) -> Vec2 {
        let half = self.visible_cells() / 2.0;
        cell.as_vec2() + (half - half.floor())
    }

    /// Moves the window so the map point `point` is at the center of the visible area, with the
    /// leftover going into the layer's [`LayerOffset`], so a point that moves by fractions of a
    /// cell scrolls smoothly.
    ///
    /// The leftover offset is snapped to whole screen pixels at the layer's zoom, as
    /// [`follow_camera`](Self::follow_camera) does.
    ///
    /// `point` is in map cells, x right and y down, so the center of map cell 3, 4 is
    /// `(3.5, 4.5)`. The visible area is the grid minus the view's margin on every side, divided by
    /// the zoom of the layer's [`LayerPlacement`] when it has one. With map bounds
    /// ([`MapView::with_map_bounds`]) the window stops at the map's edges, and a map smaller than
    /// the visible area sits where the view's alignment says; without bounds it follows anywhere.
    ///
    /// While the layer's cell size is not known (its font is not loaded), this does nothing, as
    /// [`follow_camera`](Self::follow_camera) does.
    pub fn follow_point(&mut self, point: Vec2) {
        let Some(cell_size) = self.cell_size.get() else {
            return;
        };
        let visible = self.visible_cells();
        let mut top_left = point - visible / 2.0;
        if let Some(bounds) = self.view.map_bounds {
            let bounds_start = IVec2::new(bounds.x, bounds.y).as_vec2();
            let bounds_size = UVec2::new(bounds.width, bounds.height).as_vec2();
            top_left = Vec2::new(
                bounds_start.x
                    + clamp_axis(
                        top_left.x - bounds_start.x,
                        bounds_size.x,
                        visible.x,
                        self.view.horizontal_alignment,
                    ),
                bounds_start.y
                    + clamp_axis(
                        top_left.y - bounds_start.y,
                        bounds_size.y,
                        visible.y,
                        self.view.vertical_alignment,
                    ),
            );
            // A map smaller than the view sits by its alignment, which can be half a cell; round
            // that axis so the view still rests on whole cells.
            if bounds_size.x < visible.x {
                top_left.x = top_left.x.round();
            }
            if bounds_size.y < visible.y {
                top_left.y = top_left.y.round();
            }
        }
        self.follow_camera(top_left * cell_size.as_vec2());
    }

    /// Whether a follow can move the window now: the layer's cell size is known and the visible
    /// area is not empty.
    pub(super) fn can_follow(&self) -> bool {
        let visible = self.visible_cells();
        self.cell_size.get().is_some() && visible.x > 0.0 && visible.y > 0.0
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
    /// The grid draws the view's margin ([`MapView::with_margin`]) of extra cells on every side,
    /// which the offset slides in and out of view, so the grid must be `2 * margin` larger than
    /// the visible area on each axis; the origin and the offset both include the margin. A smaller
    /// grid is warned about once and still follows. The uncovered cells and the pending cells work
    /// as in [`set_origin`](Self::set_origin).
    ///
    /// The camera position is snapped first so the leftover offset lands on whole screen pixels at
    /// the layer's zoom (`round(position * zoom) / zoom` on each axis, see [`snap_to_pixels`]), so
    /// a layer zoomed to 2 moves in half-pixel steps and never shimmers. [`follow_point`] and
    /// [`follow_cell`] snap the same way, because they call this.
    ///
    /// [`follow_point`]: Self::follow_point
    /// [`follow_cell`]: Self::follow_cell
    pub fn follow_camera(&mut self, camera_position: Vec2) {
        let Some(cell_size) = self.cell_size.get() else {
            return;
        };
        let margin_cells = self.view.margin;
        let camera_position = snap_to_pixels(camera_position, self.zoom());
        let split = split_camera_position(camera_position, cell_size);
        let margin = margin_cells.min(i32::MAX.cast_unsigned()).cast_signed();
        // The margin is a whole number of cells, so its pixels come from the same cell size.
        let margin_pixels = UVec2::splat(margin_cells).as_vec2() * cell_size.as_vec2();
        self.set_origin(split.cell.saturating_sub(IVec2::splat(margin)));
        let pixels = -(split.leftover + margin_pixels);
        if self.offset.pixels() != pixels {
            self.offset.set(pixels);
        }
    }

    /// Moves this view to the origin and layer offset of another view, scrolling the cells like
    /// [`set_origin`](Self::set_origin). Writes only what differs. A highlight layer over a map
    /// uses it to scroll in step. A move of a whole grid or more clears the cells to the blank,
    /// because nobody refills a mirror, and the fill list is emptied every time for the same reason.
    pub(super) fn mirror(&mut self, origin: IVec2, offset: LayerOffset, margin: u32) {
        let (width, height) = (self.width(), self.height());
        let moved_x = (i64::from(origin.x) - i64::from(self.view.origin.x)).unsigned_abs();
        let moved_y = (i64::from(origin.y) - i64::from(self.view.origin.y)).unsigned_abs();
        if (moved_x, moved_y) != (0, 0)
            && (moved_x >= u64::from(width) || moved_y >= u64::from(height))
        {
            let blank = self.view.blank;
            self.clear(blank);
        }
        self.set_origin(origin);
        drop(self.pending.take(width, height));
        if *self.offset != offset {
            *self.offset = offset;
        }
        if self.view.margin != margin {
            self.view.margin = margin;
        }
    }

    /// Replaces the bounds of the finite map in map cells, or `None` for an endless map. The
    /// next follow call uses them.
    pub fn set_map_bounds(&mut self, bounds: Option<CellRectangle>) {
        if self.view.map_bounds != bounds {
            self.view.map_bounds = bounds;
        }
    }

    /// Replaces how a map smaller than the visible area sits on each axis. The next follow call
    /// uses it.
    pub fn set_alignment(&mut self, horizontal: MapAlignment, vertical: MapAlignment) {
        if self.view.horizontal_alignment != horizontal {
            self.view.horizontal_alignment = horizontal;
        }
        if self.view.vertical_alignment != vertical {
            self.view.vertical_alignment = vertical;
        }
    }

    /// The size in map cells of the area the follow methods center on: the grid minus the margin
    /// on every side, divided by the layer's zoom. A grid smaller than its margin has an empty
    /// visible area.
    fn visible_cells(&self) -> Vec2 {
        let margin_cells = self.view.margin.saturating_mul(2);
        let visible = UVec2::new(
            self.width().saturating_sub(margin_cells),
            self.height().saturating_sub(margin_cells),
        );
        visible.as_vec2() / self.zoom()
    }

    /// The zoom of the layer's [`LayerPlacement`], or 1 without one or when it is not a positive
    /// number.
    fn zoom(&self) -> f32 {
        let zoom = self.placement.map_or(1.0, LayerPlacement::drawn_zoom);
        if zoom.is_finite() && zoom > 0.0 {
            zoom
        } else {
            1.0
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

/// Whether a grid of `width` by `height` cells has room for `margin` extra cells on every side.
fn grid_holds_margin(width: u32, height: u32, margin: u32) -> bool {
    let both_sides = u64::from(margin) * 2;
    u64::from(width) >= both_sides && u64::from(height) >= both_sides
}

/// Warns once per view whose grid is too small for its margin. A grid with no cells at all is
/// skipped, since a panel layer starts that way until its size is known.
fn warn_about_small_grids(
    views: Query<(Entity, &MapView, &TerminalGrid)>,
    mut warned: Local<EntityHashSet>,
) {
    warned.retain(|&view| views.contains(view));
    for (entity, view, grid) in &views {
        let (width, height) = (grid.width(), grid.height());
        if width == 0 || height == 0 || grid_holds_margin(width, height, view.margin()) {
            warned.remove(&entity);
        } else if warned.insert(entity) {
            warn!(
                "MapView layer {entity} has a grid of {width}x{height} cells, too small for a \
                 margin of {} cells on every side, so its visible area is empty; make the grid \
                 at least 2 * margin large on each axis, or use a Panel, which sizes it",
                view.margin()
            );
        }
    }
}

/// Saves the map view components, keeps layer offsets applied, and warns about grids too small for
/// their margin.
pub(super) fn add_map_view_support(app: &mut App) {
    app.register_saved_component::<MapView>()
        .register_saved_component::<PendingFills>()
        .add_systems(Update, warn_about_small_grids);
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
                view.set_origin(new_origin);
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
    fn a_teleport_blanks_the_stale_cells() {
        let mut world = World::new();
        world.spawn((
            TerminalGrid::from(GridCanvas::new(6, 4, BLANK)),
            MapView::new(IVec2::ZERO).with_blank(BLANK),
        ));
        world
            .run_system_once(|mut views: Query<MapViewWriter>| {
                let mut view = views.single_mut().unwrap();
                view.fill_pending(map_cell_content);
                for far in [IVec2::new(1000, 1000), IVec2::new(i32::MAX, 0)] {
                    view.set_origin(IVec2::ZERO);
                    view.fill_pending(map_cell_content);
                    view.set_origin(far);
                    assert_eq!(view.get(IVec2::ZERO).map(Cell::glyph), Some(' '));
                }
            })
            .unwrap();
    }

    #[test]
    fn the_same_origin_changes_nothing() {
        let mut world = World::new();
        spawn_view(&mut world, 6, 4, IVec2::new(1, 2));
        fill_pending(&mut world);
        world
            .run_system_once(|mut views: Query<MapViewWriter>| {
                views.single_mut().unwrap().set_origin(IVec2::new(1, 2));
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
                views.single_mut().unwrap().set_origin(IVec2::new(1, 0));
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
                    .follow_camera(Vec2::new(-20.0, 40.5));
            })
            .unwrap();
        let view = world.get::<MapView>(entity).unwrap();
        assert_eq!(view.origin(), IVec2::new(-3, 1));
        let offset = world.get::<LayerOffset>(entity).unwrap();
        // The 40.5 snaps to 41 whole pixels at zoom 1.
        assert_eq!(offset.pixels(), Vec2::new(-28.0, -25.0));
    }

    #[test]
    fn following_snaps_the_offset_to_whole_screen_pixels_at_the_layer_zoom() {
        let cases = [
            (1.0, Vec2::new(-17.0, -16.0)),
            (2.0, Vec2::new(-16.5, -16.0)),
        ];
        for (zoom, expected_offset) in cases {
            let mut world = World::new();
            let grid = TerminalGrid::from(GridCanvas::new(12, 8, BLANK));
            let placement = LayerPlacement::new().with_zoom(zoom);
            let entity = world
                .spawn((
                    grid,
                    MapView::new(IVec2::ZERO),
                    GridCellSize::known(CELL_PIXELS),
                    placement,
                ))
                .id();
            world
                .run_system_once(|mut views: Query<MapViewWriter>| {
                    // 0.6 pixels past a cell edge: whole pixels at zoom 1, halves at zoom 2.
                    views
                        .single_mut()
                        .unwrap()
                        .follow_camera(Vec2::new(16.6, 32.0));
                })
                .unwrap();
            assert_eq!(
                origin_and_offset(&world, entity),
                (IVec2::new(0, 1), expected_offset),
                "zoom {zoom}"
            );
        }
    }

    #[test]
    fn set_origin_in_place_moves_the_origin_without_scrolling_or_marking() {
        let mut world = World::new();
        let entity = spawn_view(&mut world, 6, 4, IVec2::ZERO);
        fill_pending(&mut world);
        world
            .run_system_once(|mut views: Query<MapViewWriter>| {
                views
                    .single_mut()
                    .unwrap()
                    .set_origin_in_place(IVec2::new(3, -2));
            })
            .unwrap();
        assert_eq!(
            world.get::<MapView>(entity).unwrap().origin(),
            IVec2::new(3, -2)
        );
        assert_eq!(
            world.get::<LayerOffset>(entity).unwrap().pixels(),
            Vec2::ZERO
        );
        assert!(drain(&mut world).is_empty());
        // The cells are the ones filled for the old origin.
        let grid = world.get::<TerminalGrid>(entity).unwrap();
        assert_eq!(grid.get(IVec2::ZERO), Some(&map_cell_content(IVec2::ZERO)));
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
                    .follow_camera(Vec2::new(-20.0, 40.5));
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
                view.set_origin(IVec2::new(-1, 3));
                view.set_origin(IVec2::new(-1, 2));
                view.set_origin(IVec2::new(-3, 2));
            })
            .unwrap();
        fill_pending(&mut world);
        assert!(every_cell_matches_the_map(&mut world));
    }

    const CELL_PIXELS: UVec2 = UVec2::new(16, 16);

    /// A 12 by 8 grid with a margin of 1 shows 10 by 6 cells.
    fn spawn_followed_view(world: &mut World, view: MapView) -> Entity {
        let grid = TerminalGrid::from(GridCanvas::new(12, 8, BLANK));
        world
            .spawn((grid, view, GridCellSize::known(CELL_PIXELS)))
            .id()
    }

    fn follow_point_in(world: &mut World, point: Vec2) {
        world
            .run_system_once(move |mut views: Query<MapViewWriter>| {
                views.single_mut().unwrap().follow_point(point);
            })
            .unwrap();
    }

    fn follow_cell_in(world: &mut World, cell: IVec2) {
        world
            .run_system_once(move |mut views: Query<MapViewWriter>| {
                views.single_mut().unwrap().follow_cell(cell);
            })
            .unwrap();
    }

    fn origin_and_offset(world: &World, entity: Entity) -> (IVec2, Vec2) {
        let origin = world.get::<MapView>(entity).unwrap().origin();
        let offset = world.get::<LayerOffset>(entity).unwrap().pixels();
        (origin, offset)
    }

    #[test]
    fn follow_cell_rests_on_whole_cells_with_the_cell_at_half_the_visible_size() {
        // Visible 10 by 6 (even): the cell lands at column 5 and row 3, so the top-left is
        // (0, 2) with no leftover, and the offset is only the margin.
        let mut world = World::new();
        let entity = spawn_followed_view(&mut world, MapView::new(IVec2::ZERO));
        follow_cell_in(&mut world, IVec2::new(5, 5));
        assert_eq!(
            origin_and_offset(&world, entity),
            (IVec2::new(-1, 1), Vec2::new(-16.0, -16.0))
        );
    }

    #[test]
    fn follow_cell_with_an_odd_visible_size_centers_the_cell_with_no_leftover() {
        // A 13 by 9 grid with a margin of 1 shows 11 by 7 cells: the cell lands at column 5, row 3.
        let mut world = World::new();
        let grid = TerminalGrid::from(GridCanvas::new(13, 9, BLANK));
        let entity = world
            .spawn((
                grid,
                MapView::new(IVec2::ZERO),
                GridCellSize::known(CELL_PIXELS),
            ))
            .id();
        follow_cell_in(&mut world, IVec2::new(20, 30));
        assert_eq!(
            origin_and_offset(&world, entity),
            (IVec2::new(14, 26), Vec2::new(-16.0, -16.0))
        );
    }

    #[test]
    fn follow_cell_is_follow_point_at_the_whole_cell_point() {
        let mut world = World::new();
        let entity = spawn_followed_view(&mut world, MapView::new(IVec2::ZERO));
        follow_point_in(&mut world, Vec2::new(-4.0, 9.0));
        let by_point = origin_and_offset(&world, entity);
        follow_cell_in(&mut world, IVec2::new(0, 0));
        follow_cell_in(&mut world, IVec2::new(-4, 9));
        assert_eq!(origin_and_offset(&world, entity), by_point);
    }

    #[test]
    fn follow_point_scrolls_smoothly_by_fractions_of_a_cell() {
        let mut world = World::new();
        let entity = spawn_followed_view(&mut world, MapView::new(IVec2::ZERO));
        follow_point_in(&mut world, Vec2::new(5.0, 5.0));
        assert_eq!(
            origin_and_offset(&world, entity),
            (IVec2::new(-1, 1), Vec2::new(-16.0, -16.0))
        );
        follow_point_in(&mut world, Vec2::new(5.25, 5.0));
        assert_eq!(
            origin_and_offset(&world, entity),
            (IVec2::new(-1, 1), Vec2::new(-20.0, -16.0))
        );
    }

    #[test]
    fn follow_point_does_nothing_while_the_cell_size_is_unknown() {
        let mut world = World::new();
        let grid = TerminalGrid::from(GridCanvas::new(12, 8, BLANK));
        let entity = world.spawn((grid, MapView::new(IVec2::new(2, 2)))).id();
        follow_point_in(&mut world, Vec2::new(50.0, 50.0));
        assert_eq!(
            origin_and_offset(&world, entity),
            (IVec2::new(2, 2), Vec2::ZERO)
        );
    }

    #[test]
    fn a_bigger_margin_shrinks_the_visible_area() {
        let mut world = World::new();
        let view = MapView::new(IVec2::ZERO).with_margin(2);
        let entity = spawn_followed_view(&mut world, view);
        // Visible 8 by 4: the top-left is (0, 2), and the origin sits 2 cells further out.
        follow_cell_in(&mut world, IVec2::new(4, 4));
        assert_eq!(
            origin_and_offset(&world, entity),
            (IVec2::new(-2, 0), Vec2::new(-32.0, -32.0))
        );
    }

    #[test]
    fn map_bounds_keep_the_edges_of_a_finite_map_out_of_view() {
        let mut world = World::new();
        let view = MapView::new(IVec2::ZERO).with_map_bounds(CellRectangle::new(0, 0, 20, 20));
        let entity = spawn_followed_view(&mut world, view);
        follow_cell_in(&mut world, IVec2::new(0, 0));
        assert_eq!(
            origin_and_offset(&world, entity),
            (IVec2::new(-1, -1), Vec2::new(-16.0, -16.0))
        );
        follow_cell_in(&mut world, IVec2::new(19, 19));
        // The last visible top-left is (20 - 10, 20 - 6).
        assert_eq!(
            origin_and_offset(&world, entity),
            (IVec2::new(9, 13), Vec2::new(-16.0, -16.0))
        );
        follow_cell_in(&mut world, IVec2::new(10, 10));
        assert_eq!(
            origin_and_offset(&world, entity),
            (IVec2::new(4, 6), Vec2::new(-16.0, -16.0))
        );
    }

    #[test]
    fn map_bounds_away_from_zero_clamp_in_map_cells() {
        let mut world = World::new();
        let view = MapView::new(IVec2::ZERO).with_map_bounds(CellRectangle::new(100, 100, 50, 50));
        let entity = spawn_followed_view(&mut world, view);
        follow_cell_in(&mut world, IVec2::ZERO);
        assert_eq!(
            world.get::<MapView>(entity).unwrap().origin(),
            IVec2::splat(99)
        );
        follow_cell_in(&mut world, IVec2::splat(1000));
        // The last visible top-left is (150 - 10, 150 - 6).
        assert_eq!(
            world.get::<MapView>(entity).unwrap().origin(),
            IVec2::new(139, 143)
        );
    }

    #[test]
    fn a_map_smaller_than_the_visible_area_follows_the_alignment() {
        let cases = [
            (MapAlignment::Start, IVec2::new(-1, -1)),
            (MapAlignment::Center, IVec2::new(-4, -3)),
            (MapAlignment::End, IVec2::new(-7, -5)),
        ];
        for (alignment, expected_origin) in cases {
            let mut world = World::new();
            let view = MapView::new(IVec2::ZERO)
                .with_map_bounds(CellRectangle::new(0, 0, 4, 2))
                .with_alignment(alignment, alignment);
            let entity = spawn_followed_view(&mut world, view);
            follow_cell_in(&mut world, IVec2::new(1, 1));
            assert_eq!(
                world.get::<MapView>(entity).unwrap().origin(),
                expected_origin,
                "{alignment:?}"
            );
        }
        let mut world = World::new();
        let view = MapView::new(IVec2::ZERO)
            .with_map_bounds(CellRectangle::new(10, 20, 4, 2))
            .with_alignment(MapAlignment::End, MapAlignment::End);
        let entity = spawn_followed_view(&mut world, view);
        follow_cell_in(&mut world, IVec2::new(11, 21));
        assert_eq!(
            world.get::<MapView>(entity).unwrap().origin(),
            IVec2::new(3, 15)
        );
    }

    #[test]
    fn a_small_centered_map_rests_on_whole_cells_even_when_the_difference_is_odd() {
        let mut world = World::new();
        // A 3 by 1 map in a 10 by 6 visible area: the centered top-left would be (-3.5, -2.5).
        let view = MapView::new(IVec2::ZERO).with_map_bounds(CellRectangle::new(0, 0, 3, 1));
        let entity = spawn_followed_view(&mut world, view);
        follow_cell_in(&mut world, IVec2::new(1, 0));
        assert_eq!(
            origin_and_offset(&world, entity),
            (IVec2::new(-5, -4), Vec2::new(-16.0, -16.0))
        );
    }

    #[test]
    fn the_writer_changes_bounds_and_alignment_for_the_next_follow() {
        let mut world = World::new();
        let entity = spawn_followed_view(&mut world, MapView::new(IVec2::ZERO));
        world
            .run_system_once(|mut views: Query<MapViewWriter>| {
                let mut view = views.single_mut().unwrap();
                view.set_map_bounds(Some(CellRectangle::new(0, 0, 4, 2)));
                view.set_alignment(MapAlignment::Start, MapAlignment::End);
                view.follow_cell(IVec2::new(1, 1));
            })
            .unwrap();
        let view = world.get::<MapView>(entity).unwrap();
        assert_eq!(view.map_bounds(), Some(CellRectangle::new(0, 0, 4, 2)));
        assert_eq!(view.horizontal_alignment(), MapAlignment::Start);
        assert_eq!(view.vertical_alignment(), MapAlignment::End);
        assert_eq!(view.origin(), IVec2::new(-1, -5));
    }

    #[test]
    fn the_layer_zoom_divides_the_visible_area() {
        let mut world = World::new();
        let grid = TerminalGrid::from(GridCanvas::new(12, 8, BLANK));
        let placement = LayerPlacement::new().with_zoom(2.0);
        let entity = world
            .spawn((
                grid,
                MapView::new(IVec2::ZERO),
                GridCellSize::known(CELL_PIXELS),
                placement,
            ))
            .id();
        // Visible 5 by 3 cells: the top-left is (5.5 - 2.5, 5.5 - 1.5).
        follow_cell_in(&mut world, IVec2::new(5, 5));
        assert_eq!(
            origin_and_offset(&world, entity),
            (IVec2::new(2, 3), Vec2::new(-16.0, -16.0))
        );
    }

    #[test]
    fn a_zoom_that_is_not_positive_counts_as_one() {
        let mut world = World::new();
        let grid = TerminalGrid::from(GridCanvas::new(12, 8, BLANK));
        let placement = LayerPlacement::new().with_zoom(-3.0);
        let entity = world
            .spawn((
                grid,
                MapView::new(IVec2::ZERO),
                GridCellSize::known(CELL_PIXELS),
                placement,
            ))
            .id();
        follow_cell_in(&mut world, IVec2::new(5, 5));
        assert_eq!(
            world.get::<MapView>(entity).unwrap().origin(),
            IVec2::new(-1, 1)
        );
    }

    #[test]
    fn fill_pending_writes_each_pending_cell_once_and_then_nothing() {
        let mut world = World::new();
        spawn_view(&mut world, 6, 4, IVec2::new(-2, 3));
        let calls = world
            .run_system_once(|mut views: Query<MapViewWriter>| {
                let mut view = views.single_mut().unwrap();
                let mut calls = 0;
                view.fill_pending(|map_cell| {
                    calls += 1;
                    map_cell_content(map_cell)
                });
                let mut later_calls = 0;
                view.fill_pending(|map_cell| {
                    later_calls += 1;
                    map_cell_content(map_cell)
                });
                (calls, later_calls)
            })
            .unwrap();
        assert_eq!(calls, (24, 0));
        assert!(every_cell_matches_the_map(&mut world));
    }

    #[test]
    fn fill_pending_after_a_follow_fills_only_the_uncovered_cells() {
        let mut world = World::new();
        spawn_followed_view(&mut world, MapView::new(IVec2::ZERO));
        world
            .run_system_once(|mut views: Query<MapViewWriter>| {
                let mut view = views.single_mut().unwrap();
                view.fill_pending(map_cell_content);
                view.follow_cell(IVec2::new(5, 5));
                view.fill_pending(map_cell_content);
                view.follow_cell(IVec2::new(6, 5));
                let mut filled = 0;
                view.fill_pending(|map_cell| {
                    filled += 1;
                    map_cell_content(map_cell)
                });
                // One new column of 8 rows.
                assert_eq!(filled, 8);
            })
            .unwrap();
        assert!(every_cell_matches_the_map(&mut world));
    }

    #[test]
    fn uncovered_cells_get_the_blank_of_the_view_until_they_are_filled() {
        let mut world = World::new();
        let blank = Cell::new('?', Color::WHITE, Color::BLACK);
        let entity = spawn_view(&mut world, 6, 4, IVec2::ZERO);
        world
            .entity_mut(entity)
            .insert(MapView::new(IVec2::ZERO).with_blank(blank));
        fill_pending(&mut world);
        world
            .run_system_once(|mut views: Query<MapViewWriter>| {
                views.single_mut().unwrap().set_origin(IVec2::X);
            })
            .unwrap();
        let grid = world.get::<TerminalGrid>(entity).unwrap();
        for y in 0..4 {
            assert_eq!(grid.get(IVec2::new(5, y)), Some(&blank));
        }
    }

    #[test]
    fn a_grid_too_small_for_its_margin_does_not_panic_and_is_warned_about() {
        assert!(grid_holds_margin(2, 2, 1));
        assert!(!grid_holds_margin(1, 2, 1));
        assert!(!grid_holds_margin(2, 1, 1));
        assert!(grid_holds_margin(0, 0, 0));
        assert!(!grid_holds_margin(u32::MAX, 3, u32::MAX));
        let mut world = World::new();
        let grid = TerminalGrid::from(GridCanvas::new(1, 1, BLANK));
        let view = MapView::new(IVec2::ZERO);
        let entity = world
            .spawn((grid, view, GridCellSize::known(CELL_PIXELS)))
            .id();
        follow_cell_in(&mut world, IVec2::new(5, 5));
        // Nothing is visible, so the follow centers on the point itself.
        assert_eq!(
            world.get::<MapView>(entity).unwrap().origin(),
            IVec2::new(4, 4)
        );
        let mut app = App::new();
        app.add_systems(Update, warn_about_small_grids);
        let small = app
            .world_mut()
            .spawn((
                TerminalGrid::from(GridCanvas::new(1, 1, BLANK)),
                MapView::new(IVec2::ZERO),
            ))
            .id();
        app.update();
        app.update();
        app.world_mut().despawn(small);
        app.update();
    }

    #[test]
    fn a_panel_with_a_map_view_gets_its_margin_on_every_side() {
        use crate::terminal::{
            GlyphFonts, GridFont, GridStack, Panel, StackCellFont,
            cell_layout::refresh_grid_cell_sizes, panel::size_panel_layers,
        };

        const WIDE: GridFont = GridFont::SAIKSISTT_16X16;
        let mut app = App::new();
        app.init_resource::<GlyphFonts>().add_systems(
            PostUpdate,
            (refresh_grid_cell_sizes, size_panel_layers).chain(),
        );
        app.world_mut()
            .resource_mut::<GlyphFonts>()
            .insert_for_test(WIDE, UVec2::new(16, 16));
        let stack = app
            .world_mut()
            .spawn((GridStack, StackCellFont::new(WIDE)))
            .id();
        let layer = app
            .world_mut()
            .spawn((
                Panel::new(CellRectangle::new(2, 1, 5, 3)),
                MapView::new(IVec2::ZERO).with_margin(2),
                ChildOf(stack),
            ))
            .id();
        let plain = app
            .world_mut()
            .spawn((Panel::new(CellRectangle::new(2, 1, 5, 3)), ChildOf(stack)))
            .id();
        app.update();
        let size_of = |app: &App, entity: Entity| {
            let grid = app.world().get::<TerminalGrid>(entity).unwrap();
            UVec2::new(grid.width(), grid.height())
        };
        assert_eq!(size_of(&app, layer), UVec2::new(9, 7));
        assert_eq!(size_of(&app, plain), UVec2::new(5, 3));
        drain_in(app.world_mut());
        if let Some(mut panel) = app.world_mut().get_mut::<Panel>(layer) {
            panel.set_rectangle(CellRectangle::new(0, 0, 2, 2));
        }
        app.update();
        assert_eq!(size_of(&app, layer), UVec2::new(6, 6));
        // Resizing the grid makes every cell pending again.
        assert_eq!(drain_in(app.world_mut()), 36);
    }

    fn drain_in(world: &mut World) -> usize {
        world
            .run_system_once(|mut views: Query<MapViewWriter>| {
                views.single_mut().unwrap().drain_pending().len()
            })
            .unwrap()
    }
}
