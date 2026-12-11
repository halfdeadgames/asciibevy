//! Drop shadows on their own layer: a ring of cells around a rectangle, drawn in the cells of the
//! shadow layer's font.
//!
//! Put a [`DropShadowLayer`] on a layer of a [`GridStack`](super::GridStack) between the drawing and
//! the popups. Its font's cell must divide the stack's unit exactly: the same font gives whole-cell
//! shadows, and a finer one (8 by 8 pixels under 16 by 16, say) gives finer steps.
//! [`DropShadowWriter`] takes rectangles in stack cells and draws their shadows in the layer's cells.

use bevy::{
    ecs::{entity::EntityHashSet, query::QueryData, reflect::ReflectComponent},
    prelude::*,
};

use super::{
    Cell, CellPaint, CellRectangle, DrawTarget, GridCellSize, GridStack, GridWriter,
    TerminalSystems,
    cell_layout::StackCellUnits,
    grid::{clamp_grid_size, should_warn_too_large},
    panel::PanelSystems,
    panel_placement::StackAreas,
};
use crate::save_support::SaveStateAppExt;

/// The glyph a shadow cell holds: a space, so only the background shows.
const SHADOW_GLYPH: char = ' ';

/// Why a rectangle could not be counted in finer cells: the main cell is not a whole multiple of
/// the fine cell, or a size is 0.
///
/// [`CellRectangle::in_finer_cells`] returns it. The two sizes are in any common unit, usually
/// pixels, with x the width and y the height.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellSizeMismatch {
    main_cell_size: UVec2,
    fine_cell_size: UVec2,
}

impl CellSizeMismatch {
    /// The error for these two sizes.
    pub(super) const fn new(main_cell_size: UVec2, fine_cell_size: UVec2) -> Self {
        Self {
            main_cell_size,
            fine_cell_size,
        }
    }

    /// The size of the main (coarser) cell that was given.
    pub const fn main_cell_size(&self) -> UVec2 {
        self.main_cell_size
    }

    /// The size of the fine cell that was given.
    pub const fn fine_cell_size(&self) -> UVec2 {
        self.fine_cell_size
    }
}

impl std::fmt::Display for CellSizeMismatch {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "a cell of {} by {} is not a whole number of cells of {} by {}",
            self.main_cell_size.x,
            self.main_cell_size.y,
            self.fine_cell_size.x,
            self.fine_cell_size.y
        )
    }
}

impl std::error::Error for CellSizeMismatch {}

/// How many fine cells of a [`DropShadowLayer`] fit in one stack cell, x for the width and y for the
/// height, or `None` while that is unknown.
///
/// Every [`DropShadowLayer`] gets one automatically and the library keeps it current. It is unknown
/// while a font is not loaded, and when the stack's cell is not a whole multiple of the layer's
/// cell. Savestates rebuild it instead of saving it.
#[derive(Component, Reflect, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[reflect(Component, Default)]
pub struct DropShadowRatio(Option<UVec2>);

/// The most shadows that wait for a layer to become ready.
const MAXIMUM_QUEUED_SHADOWS: usize = 64;

/// Shadows asked for before the layer knew its ratio, drawn as soon as it does. Savestates rebuild
/// it empty instead of saving it.
#[derive(Component, Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(Component, Default)]
pub struct DropShadowQueue(Vec<(CellRectangle, DropShadowStyle)>);

/// Marks a layer of a [`GridStack`](super::GridStack) as the one that holds drop shadows.
///
/// You pick the layer's font. Any font whose cell size divides the stack's unit (see
/// [`StackCellFont`](super::StackCellFont)) exactly, in both axes, works. The same font as the
/// stack gives whole-cell shadows, which suits a stack that is already on the smallest font; a
/// finer font gives finer steps, such as 8 by 8 pixel cells under a 16 by 16 pixel unit:
///
/// ```ignore
/// commands.entity(screen).push_layer((
///     DropShadowLayer,
///     TerminalGrid::from(GridCanvas::new(0, 0, Cell::TRANSPARENT)),
///     GridFont::SAIKSISTT_8X8,
/// ));
/// ```
///
/// The library sizes the layer's grid to the stack's area in the layer's own cells, so 8 by 8 pixel
/// cells under a 16 by 16 pixel unit get twice the columns and rows of the stack, and the grid
/// follows the stack when it grows or shrinks (the cells that fit both sizes stay, new cells are
/// see-through). The stack's area is a terminal's base grid, else the size its `FitToWindow`
/// fitted, else the first layer that is not a panel or a shadow layer. Give the layer a grid of any
/// size, such as the empty one above; it is resized to match. A shadow's thickness counts the
/// layer's cells, so
/// its depth is the font's cell size times the thickness. Draw with [`DropShadowWriter`]. The layer
/// ignores the pointer, so clicks go through it to the layers below. When the stack's cell is not
/// a whole multiple of the layer's cell in both axes (a coarser font is refused), or the layer is
/// not a child of a stack, the library logs one warning and [`DropShadowWriter::drop_shadow`]
/// draws nothing.
#[derive(Component, Reflect, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[reflect(Component, Default)]
#[require(DropShadowRatio, DropShadowQueue, Pickable = Pickable::IGNORE)]
pub struct DropShadowLayer;

/// Which sides of a rectangle get shadow: a small set of [`TOP`](Self::TOP),
/// [`BOTTOM`](Self::BOTTOM), [`LEFT`](Self::LEFT), and [`RIGHT`](Self::RIGHT), combined with `|`.
///
/// The default is `RIGHT | BOTTOM`, the classic drop shadow. [`ALL`](Self::ALL) is a halo.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq)]
#[reflect(Default)]
pub struct DropShadowSides(u8);

impl DropShadowSides {
    /// No side.
    pub const NONE: Self = Self(0);
    /// The side above the rectangle.
    pub const TOP: Self = Self(1);
    /// The side below the rectangle.
    pub const BOTTOM: Self = Self(2);
    /// The side left of the rectangle.
    pub const LEFT: Self = Self(4);
    /// The side right of the rectangle.
    pub const RIGHT: Self = Self(8);
    /// All four sides.
    pub const ALL: Self = Self(15);

    /// Whether every side of `other` is also in this set.
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// The sides that are in this set or in `other`.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl Default for DropShadowSides {
    fn default() -> Self {
        Self::RIGHT.union(Self::BOTTOM)
    }
}

impl std::ops::BitOr for DropShadowSides {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        self.union(other)
    }
}

/// How the walls of a shadow meet where a side is missing.
///
/// A shadow is a ring around the rectangle, `thickness` fine cells wide. A corner square is drawn
/// when both sides next to it are on. With `RIGHT | BOTTOM` (`W` is the rectangle, `S` the
/// shadow, `.` empty):
///
/// ```text
///   Notched (default)    Flush
///   WWWWWW.              WWWWWWS
///   WWWWWWS              WWWWWWS
///   WWWWWWS              WWWWWWS
///   .SSSSSS              SSSSSSS
/// ```
///
/// With all four sides the two are the same: a full halo.
#[derive(Reflect, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[reflect(Default)]
pub enum DropShadowCorners {
    /// A wall skips its first `thickness` cells at an end next to a side that is off, so the
    /// shadow looks cast from a light and starts below and right of the rectangle's corner.
    #[default]
    Notched,
    /// Every wall runs the full length of the rectangle's edge.
    Flush,
}

/// How a drop shadow looks: which sides, how thick, how its corners meet, and what it paints.
///
/// The shadow is a ring of cells around the rectangle (never on the rectangle itself), counted in
/// fine cells of the shadow layer. The default is one cell thick on the right and bottom, notched
/// corners, painted as a see-through black background (about half opaque) with a space glyph. A
/// cell is one cell of the shadow layer's own font, so the shadow's depth is that font's cell
/// size times the thickness:
///
/// ```text
///   WWWWWW.
///   WWWWWWS
///   WWWWWWS
///   .SSSSSS
/// ```
#[derive(Reflect, Clone, Copy, Debug, PartialEq)]
#[reflect(Default)]
pub struct DropShadowStyle {
    thickness: u32,
    sides: DropShadowSides,
    corners: DropShadowCorners,
    glyph: char,
    paint: CellPaint,
}

impl Default for DropShadowStyle {
    fn default() -> Self {
        Self::new()
    }
}

impl DropShadowStyle {
    /// The default style: 1 fine cell thick, right and bottom, notched, half-opaque black.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            thickness: 1,
            sides: DropShadowSides::RIGHT.union(DropShadowSides::BOTTOM),
            corners: DropShadowCorners::Notched,
            glyph: SHADOW_GLYPH,
            paint: CellPaint::background(Color::srgba(0.0, 0.0, 0.0, 0.5)),
        }
    }

    /// The same style `thickness` fine cells thick. A thickness of 0 draws nothing.
    #[must_use]
    pub const fn with_thickness(self, thickness: u32) -> Self {
        Self { thickness, ..self }
    }

    /// The same style with shadow on `sides`.
    #[must_use]
    pub const fn with_sides(self, sides: DropShadowSides) -> Self {
        Self { sides, ..self }
    }

    /// The same style with `corners` deciding how the walls meet.
    #[must_use]
    pub const fn with_corners(self, corners: DropShadowCorners) -> Self {
        Self { corners, ..self }
    }

    /// The same style with the shadow painted in `paint`. A color the paint does not set stays as
    /// it was in the cell.
    #[must_use]
    pub const fn with_paint(self, paint: CellPaint) -> Self {
        Self { paint, ..self }
    }

    /// The thickness in fine cells.
    #[must_use]
    pub const fn thickness(&self) -> u32 {
        self.thickness
    }

    /// The sides that get shadow.
    #[must_use]
    pub const fn sides(&self) -> DropShadowSides {
        self.sides
    }

    /// How the walls meet.
    #[must_use]
    pub const fn corners(&self) -> DropShadowCorners {
        self.corners
    }

    /// The paint of the shadow's cells.
    #[must_use]
    pub const fn paint(&self) -> CellPaint {
        self.paint
    }

    /// The same style with `glyph` in every shadow cell. The paint's foreground colors the glyph
    /// and its background colors the cell. For a dithered shadow that lets the drawing show
    /// through, use the shading block with a see-through black foreground:
    ///
    /// ```ignore
    /// let dithered = DropShadowStyle::new()
    ///     .with_glyph('\u{2591}')
    ///     .with_paint(CellPaint::foreground(Color::srgba(0.0, 0.0, 0.0, 0.6)));
    /// ```
    ///
    /// The shadow layer's font must have the glyph. The Saiksistt fonts have the shading blocks,
    /// and other fonts get them through the usual fallback.
    #[must_use]
    pub const fn with_glyph(self, glyph: char) -> Self {
        Self { glyph, ..self }
    }

    /// The glyph in every shadow cell. The default is a space.
    #[must_use]
    pub const fn glyph(&self) -> char {
        self.glyph
    }
}

impl DropShadowStyle {
    /// The rectangles that make up this style's shadow ring around `rectangle`, in the same
    /// cells as `rectangle`, never covering `rectangle` itself. Use it to find what a shadow
    /// covers, for example to size a popup so its shadow stays on screen.
    ///
    /// `rectangle` counts cells of the shadow layer, which are the stack's cells only when the
    /// layer uses the stack's font. On a finer layer, convert a rectangle in stack cells first
    /// with [`CellRectangle::in_finer_cells`]; [`DropShadowWriterItem::drop_shadow`] does that for
    /// you.
    /// The result is empty for a thickness of 0, no sides, or a rectangle without area. Parts may
    /// lie outside the grid (negative coordinates), and the walls and corners do not overlap.
    ///
    /// ```ignore
    /// let ring = DropShadowStyle::new().shadow_rectangles(CellRectangle::new(10, 5, 20, 8));
    /// ```
    #[must_use]
    pub fn shadow_rectangles(&self, rectangle: CellRectangle) -> Vec<CellRectangle> {
        ring_rectangles(rectangle, self)
    }
}

/// The rectangles of fine cells that make up the shadow ring of `fine_rectangle`.
fn ring_rectangles(fine_rectangle: CellRectangle, style: &DropShadowStyle) -> Vec<CellRectangle> {
    let thickness = i64::from(style.thickness);
    if thickness == 0 || fine_rectangle.width == 0 || fine_rectangle.height == 0 {
        return Vec::new();
    }
    let sides = style.sides;
    let (left, top) = (i64::from(fine_rectangle.x), i64::from(fine_rectangle.y));
    let (right, bottom) = (fine_rectangle.last_column(), fine_rectangle.last_row());
    let notched = style.corners == DropShadowCorners::Notched;
    // A wall skips `thickness` cells at an end whose neighbor side is off, when notched.
    let skip = |side: DropShadowSides| {
        if notched && !sides.contains(side) {
            thickness
        } else {
            0
        }
    };
    let walls = [
        (
            DropShadowSides::LEFT,
            (
                left - thickness,
                top + skip(DropShadowSides::TOP),
                left - 1,
                bottom - skip(DropShadowSides::BOTTOM),
            ),
        ),
        (
            DropShadowSides::RIGHT,
            (
                right + 1,
                top + skip(DropShadowSides::TOP),
                right + thickness,
                bottom - skip(DropShadowSides::BOTTOM),
            ),
        ),
        (
            DropShadowSides::TOP,
            (
                left + skip(DropShadowSides::LEFT),
                top - thickness,
                right - skip(DropShadowSides::RIGHT),
                top - 1,
            ),
        ),
        (
            DropShadowSides::BOTTOM,
            (
                left + skip(DropShadowSides::LEFT),
                bottom + 1,
                right - skip(DropShadowSides::RIGHT),
                bottom + thickness,
            ),
        ),
    ];
    let corners = [
        (
            DropShadowSides::TOP.union(DropShadowSides::LEFT),
            (left - thickness, top - thickness, left - 1, top - 1),
        ),
        (
            DropShadowSides::TOP.union(DropShadowSides::RIGHT),
            (right + 1, top - thickness, right + thickness, top - 1),
        ),
        (
            DropShadowSides::BOTTOM.union(DropShadowSides::LEFT),
            (left - thickness, bottom + 1, left - 1, bottom + thickness),
        ),
        (
            DropShadowSides::BOTTOM.union(DropShadowSides::RIGHT),
            (right + 1, bottom + 1, right + thickness, bottom + thickness),
        ),
    ];
    walls
        .into_iter()
        .chain(corners)
        .filter(|(needed, _)| sides.contains(*needed))
        .map(|(_, (first_column, first_row, last_column, last_row))| {
            CellRectangle::from_inclusive_edges(first_column, first_row, last_column, last_row)
        })
        .collect()
}

/// Query data for drawing on the [`DropShadowLayer`]: use `Single<DropShadowWriter>` when the scene has
/// one shadow layer.
///
/// It edits the layer's grid like [`GridWriter`] does, so only changed cells are redrawn. A system
/// cannot hold a `DropShadowWriter` and a [`GridWriter`] for the same layer at once, because both
/// write the grid.
///
/// ```ignore
/// fn draw_popup_shadow(mut shadow: Single<DropShadowWriter>) {
///     shadow.drop_shadow(CellRectangle::new(20, 10, 30, 6), DropShadowStyle::default());
/// }
/// ```
#[derive(QueryData)]
#[query_data(mutable)]
pub struct DropShadowWriter {
    grid: GridWriter,
    ratio: &'static DropShadowRatio,
    queue: &'static mut DropShadowQueue,
}

impl DropShadowWriterItem<'_, '_> {
    /// Draws the shadow of `rectangle`, which is counted in stack cells (the cells of the layers
    /// below, not of this layer). The rectangle is converted to this layer's own cells, and a
    /// ring of the style's paint is drawn around it on the chosen sides, `thickness` cells of this
    /// layer wide, so the depth is the layer font's cell size times the thickness. With the same
    /// font as the stack the steps are whole stack cells; a finer font gives finer steps. The rectangle's own cells are never painted: draw the popup on a layer above this
    /// one. With the default style (`W` the rectangle, `S` the shadow):
    ///
    /// ```text
    ///   WWWWWW.
    ///   WWWWWWS
    ///   WWWWWWS
    ///   .SSSSSS
    /// ```
    ///
    /// Drawing once works, even in the frame the layer spawns. While the layer does not know how
    /// many of its cells fit in a stack cell (its font is not loaded yet), the call is remembered
    /// and drawn in `PostUpdate` as soon as the ratio is known. A short list is kept, without
    /// repeats. If the cell sizes do not divide evenly, or the layer is not in a stack, one
    /// warning is logged and nothing is ever drawn. Parts outside the layer are clipped. Call
    /// [`clear`](Self::clear) first when the shadow moves.
    pub fn drop_shadow(&mut self, rectangle: CellRectangle, style: DropShadowStyle) {
        if let Some(ratio) = self.ratio.0 {
            paint_shadow(&mut self.grid, ratio, rectangle, style);
            return;
        }
        let entry = (rectangle, style);
        let pending = &self.queue.0;
        if pending.len() < MAXIMUM_QUEUED_SHADOWS && !pending.contains(&entry) {
            self.queue.0.push(entry);
        }
    }

    /// Clears the whole layer to see-through cells, removing every shadow, and forgets any shadow
    /// that was waiting for the layer to be ready.
    pub fn clear(&mut self) {
        if !self.queue.0.is_empty() {
            self.queue.0.clear();
        }
        self.grid.clear(transparent_shadow_cell());
    }
}

/// Fills the shadow of `rectangle` (in stack cells) into `grid`, given the fine cells per stack
/// cell.
fn paint_shadow(
    grid: &mut impl DrawTarget,
    ratio: UVec2,
    rectangle: CellRectangle,
    style: DropShadowStyle,
) {
    // The ratio is a whole number of at least 1 in each axis, so the conversion cannot fail.
    let Ok(fine_rectangle) = rectangle.in_finer_cells(ratio, UVec2::ONE) else {
        return;
    };
    for part in style.shadow_rectangles(fine_rectangle) {
        grid.fill_rectangle(part, style.glyph, style.paint);
    }
}

/// Draws the shadows that were asked for before their layer knew its ratio, then forgets them.
fn draw_queued_shadows(mut layers: Query<(GridWriter, &DropShadowRatio, &mut DropShadowQueue)>) {
    for (mut grid, ratio, mut queue) in &mut layers {
        let Some(ratio) = ratio.0 else {
            continue;
        };
        if queue.0.is_empty() {
            continue;
        }
        for (rectangle, style) in std::mem::take(&mut queue.0) {
            paint_shadow(&mut grid, ratio, rectangle, style);
        }
    }
}

/// The see-through cell that shadow layers are cleared and sized with.
fn transparent_shadow_cell() -> Cell {
    Cell::new(SHADOW_GLYPH, Color::WHITE, Color::NONE)
}

/// What the shadow sizing system reads and writes: a shadow layer's grid, its cell size, and its
/// stack. Without `GridStack` so it never touches a terminal's base grid.
type ShadowLayerData = (Entity, GridWriter, &'static GridCellSize, &'static ChildOf);

/// Sizes the grid of every [`DropShadowLayer`] to its stack's area in the layer's own cells, with
/// see-through new cells, so shadows reach every cell of a stack that grew. A stack whose area or
/// whose fonts are not known yet is skipped and tried again next frame; a cell size that does not
/// divide the stack's unit is warned about by [`update_shadow_ratios`]. A size over
/// [`MAXIMUM_GRID_CELLS`](super::MAXIMUM_GRID_CELLS) is shrunk, with one warning per layer.
fn size_shadow_layers(
    mut layers: Query<ShadowLayerData, (With<DropShadowLayer>, Without<GridStack>)>,
    areas: StackAreas,
    units: StackCellUnits,
    mut warned: Local<EntityHashSet>,
) {
    warned.retain(|&layer| layers.contains(layer));
    for (layer, mut grid, cell_size, child_of) in &mut layers {
        // A parent that is not a stack is reported once by `update_shadow_ratios`.
        let Ok(Some(area)) = areas.area_of(Some(child_of.parent())) else {
            continue;
        };
        let Some((fine_cell_size, stack_unit)) = cell_size.get().zip(units.layer_unit(layer))
        else {
            continue;
        };
        let Ok(one_stack_cell) =
            CellRectangle::new(0, 0, 1, 1).in_finer_cells(stack_unit, fine_cell_size)
        else {
            continue;
        };
        let ratio = one_stack_cell.size();
        let wanted = UVec2::new(
            area.x.saturating_mul(ratio.x),
            area.y.saturating_mul(ratio.y),
        );
        let size = clamp_grid_size(wanted);
        if should_warn_too_large(&mut warned, layer, size == wanted) {
            warn!(
                "Shadow layer {layer} would need {} by {} cells, which is too many, so it is {} by \
                 {} cells",
                wanted.x, wanted.y, size.x, size.y
            );
        }
        if grid.width() != size.x || grid.height() != size.y {
            grid.resize(size.x, size.y, transparent_shadow_cell());
        }
    }
}

/// Works out how many cells of each [`DropShadowLayer`] fit in a stack cell, once a frame after the
/// frame's changes to fonts, layer order, and stack fonts. Only a changed value is written.
///
/// A stack cell that is not a whole multiple of the layer's cell gets one warning per layer, and
/// the ratio stays unknown.
fn update_shadow_ratios(
    mut layers: Query<(Entity, &GridCellSize, &mut DropShadowRatio), With<DropShadowLayer>>,
    units: StackCellUnits,
    parents: Query<&ChildOf>,
    stacks: Query<(), With<GridStack>>,
    mut warned: Local<EntityHashSet>,
    mut outside_stack_warned: Local<EntityHashSet>,
) {
    warned.retain(|&layer| layers.contains(layer));
    outside_stack_warned.retain(|&layer| layers.contains(layer));
    for (layer, cell_size, mut ratio) in &mut layers {
        let in_stack = parents
            .get(layer)
            .is_ok_and(|child_of| stacks.contains(child_of.parent()));
        if !in_stack {
            if outside_stack_warned.insert(layer) {
                warn!(
                    "Shadow layer {layer} is not a child of a GridStack, so it cannot draw shadows"
                );
            }
            ratio.set_if_neq(DropShadowRatio(None));
            continue;
        }
        outside_stack_warned.remove(&layer);
        // An unknown size means a font is not loaded yet, which is normal while the app starts.
        let sizes = cell_size.get().zip(units.layer_unit(layer));
        let computed = sizes.and_then(|(fine_cell_size, stack_unit)| {
            match CellRectangle::new(0, 0, 1, 1).in_finer_cells(stack_unit, fine_cell_size) {
                Ok(one_stack_cell) => {
                    warned.remove(&layer);
                    Some(one_stack_cell.size())
                }
                Err(mismatch) => {
                    if warned.insert(layer) {
                        warn!("Shadow layer {layer} cannot draw shadows: {mismatch}");
                    }
                    None
                }
            }
        });
        ratio.set_if_neq(DropShadowRatio(computed));
    }
}

/// Saves [`DropShadowLayer`], rebuilds [`DropShadowRatio`] and [`DropShadowQueue`], and registers the systems
/// that size the shadow grids, keep the ratio current, and draw waiting shadows. They run in
/// `PostUpdate`, after the panels are sized (so after the window fit and the cell sizes) and before
/// the grids are synced.
pub(super) fn add_shadow_systems(app: &mut App) {
    app.register_saved_component::<DropShadowLayer>()
        .register_rebuilt_component::<DropShadowRatio>()
        .register_rebuilt_component::<DropShadowQueue>()
        .add_systems(
            PostUpdate,
            (
                size_shadow_layers,
                update_shadow_ratios,
                draw_queued_shadows,
            )
                .chain()
                .after(PanelSystems::Sizing)
                .before(TerminalSystems::SyncGrids),
        );
}

#[cfg(test)]
mod tests {
    use bevy::ecs::system::RunSystemOnce;

    use super::*;
    use crate::terminal::{GlyphFonts, GridCanvas, GridFont, StackCellFont, TerminalGrid};

    const STACK_UNIT: UVec2 = UVec2::new(16, 16);

    #[test]
    fn the_default_shadow_is_a_notched_ring_on_the_right_and_below() {
        let ring = DropShadowStyle::new().shadow_rectangles(CellRectangle::new(2, 1, 6, 4));
        assert_eq!(
            ring,
            vec![
                CellRectangle::new(8, 2, 1, 3),
                CellRectangle::new(3, 5, 5, 1),
                CellRectangle::new(8, 5, 1, 1),
            ]
        );
    }

    #[test]
    fn a_shadow_without_thickness_sides_or_area_is_empty() {
        let rectangle = CellRectangle::new(2, 1, 6, 4);
        let style = DropShadowStyle::new();
        assert!(
            style
                .with_thickness(0)
                .shadow_rectangles(rectangle)
                .is_empty()
        );
        assert!(
            style
                .with_sides(DropShadowSides::NONE)
                .shadow_rectangles(rectangle)
                .is_empty()
        );
        assert!(
            style
                .shadow_rectangles(CellRectangle::new(2, 1, 0, 4))
                .is_empty()
        );
    }
    const FINE_CELL: UVec2 = UVec2::new(8, 8);

    fn transparent() -> Cell {
        Cell::new(' ', Color::WHITE, Color::NONE)
    }

    fn shadow_app() -> App {
        let mut app = App::new();
        app.init_resource::<GlyphFonts>().add_systems(
            PostUpdate,
            (update_shadow_ratios, draw_queued_shadows).chain(),
        );
        app
    }

    fn spawn_bottom(app: &mut App, stack: Entity, size: UVec2) -> Entity {
        app.world_mut()
            .spawn((
                TerminalGrid::from(GridCanvas::new(2, 2, Cell::default())),
                GridCellSize::known(size),
                ChildOf(stack),
            ))
            .id()
    }

    fn spawn_shadow(app: &mut App, stack: Entity, size: UVec2) -> Entity {
        app.world_mut()
            .spawn((
                DropShadowLayer,
                TerminalGrid::from(GridCanvas::new(40, 20, transparent())),
                GridCellSize::known(size),
                ChildOf(stack),
            ))
            .id()
    }

    fn ratio_of(app: &App, layer: Entity) -> Option<UVec2> {
        app.world()
            .get::<DropShadowRatio>(layer)
            .and_then(|ratio| ratio.0)
    }

    fn cell_of(app: &App, layer: Entity, position: IVec2) -> Option<Cell> {
        app.world()
            .get::<TerminalGrid>(layer)
            .and_then(|grid| grid.get(position).copied())
    }

    fn drawn_shadow_app() -> (App, Entity) {
        let mut app = shadow_app();
        let stack = app.world_mut().spawn(GridStack).id();
        spawn_bottom(&mut app, stack, STACK_UNIT);
        let shadow = spawn_shadow(&mut app, stack, FINE_CELL);
        app.update();
        (app, shadow)
    }

    fn grid_size_of(app: &App, layer: Entity) -> UVec2 {
        let grid = app
            .world()
            .get::<TerminalGrid>(layer)
            .expect("the layer has a grid");
        UVec2::new(grid.width(), grid.height())
    }

    #[test]
    fn the_shadow_grid_is_sized_to_the_stack_area_and_follows_it_when_it_grows() {
        let mut app = App::new();
        app.init_resource::<GlyphFonts>().add_systems(
            PostUpdate,
            (
                size_shadow_layers,
                update_shadow_ratios,
                draw_queued_shadows,
            )
                .chain(),
        );
        let stack = app.world_mut().spawn(GridStack).id();
        let bottom = spawn_bottom(&mut app, stack, STACK_UNIT);
        let shadow = spawn_shadow(&mut app, stack, FINE_CELL);
        app.update();
        assert_eq!(grid_size_of(&app, shadow), UVec2::new(4, 4));
        assert_eq!(cell_of(&app, shadow, IVec2::new(3, 3)), Some(transparent()));

        app.world_mut()
            .entity_mut(bottom)
            .insert(TerminalGrid::from(GridCanvas::new(6, 3, Cell::default())));
        app.update();
        assert_eq!(grid_size_of(&app, shadow), UVec2::new(12, 6));
        assert_eq!(
            cell_of(&app, shadow, IVec2::new(11, 5)),
            Some(transparent())
        );

        app.world_mut()
            .run_system_once(|mut shadow: Single<DropShadowWriter>| {
                shadow.drop_shadow(CellRectangle::new(3, 1, 2, 1), DropShadowStyle::default());
            })
            .expect("the drawing system runs");
        let reaches_new_columns = (4..12).any(|x| {
            (0..6).any(|y| {
                cell_of(&app, shadow, IVec2::new(x, y))
                    .is_some_and(|cell| cell.background() != Color::NONE)
            })
        });
        assert!(
            reaches_new_columns,
            "no shadow cell in the columns the stack gained"
        );
    }

    #[test]
    fn shifted_moves_the_corner_and_keeps_the_size() {
        let moved = CellRectangle::new(2, 3, 4, 5).shifted(IVec2::new(-3, 1));
        assert_eq!(moved, CellRectangle::new(-1, 4, 4, 5));
        let at_limit = CellRectangle::new(i32::MAX, 0, 1, 1).shifted(IVec2::ONE);
        assert_eq!(at_limit.x, i32::MAX);
    }

    #[test]
    fn outset_grows_every_side() {
        let grown = CellRectangle::new(2, 3, 4, 5).outset(2);
        assert_eq!(grown, CellRectangle::new(0, 1, 8, 9));
        let rectangle = CellRectangle::new(5, 5, 6, 6);
        assert_eq!(rectangle.outset(2).inset(2), rectangle);
        assert_eq!(rectangle.outset(0), rectangle);
    }

    #[test]
    fn a_rectangle_in_16_by_16_cells_counts_twice_in_8_by_8_cells() {
        let fine = CellRectangle::new(4, 5, 3, 2).in_finer_cells(STACK_UNIT, FINE_CELL);
        assert_eq!(fine, Ok(CellRectangle::new(8, 10, 6, 4)));
    }

    #[test]
    fn a_rectangle_in_8_by_16_cells_counts_once_across_and_twice_down() {
        let fine = CellRectangle::new(4, 5, 3, 2).in_finer_cells(UVec2::new(8, 16), FINE_CELL);
        assert_eq!(fine, Ok(CellRectangle::new(4, 10, 3, 4)));
    }

    #[test]
    fn cells_that_do_not_divide_evenly_or_are_empty_are_a_mismatch() {
        let rectangle = CellRectangle::new(0, 0, 1, 1);
        let uneven = rectangle.in_finer_cells(STACK_UNIT, UVec2::new(6, 8));
        let expected = CellSizeMismatch::new(STACK_UNIT, UVec2::new(6, 8));
        assert_eq!(uneven, Err(expected));
        assert_eq!(expected.main_cell_size(), STACK_UNIT);
        assert_eq!(expected.fine_cell_size(), UVec2::new(6, 8));
        assert!(rectangle.in_finer_cells(STACK_UNIT, UVec2::ZERO).is_err());
        assert!(rectangle.in_finer_cells(UVec2::ZERO, FINE_CELL).is_err());
        assert!(rectangle.in_finer_cells(FINE_CELL, STACK_UNIT).is_err());
    }

    #[test]
    fn the_style_reports_its_parts() {
        let style = DropShadowStyle::default();
        assert_eq!(style.thickness(), 1);
        assert_eq!(
            style.sides(),
            DropShadowSides::RIGHT | DropShadowSides::BOTTOM
        );
        assert_eq!(style.corners(), DropShadowCorners::Notched);
        assert_eq!(
            style.paint().background_color(),
            Some(Color::srgba(0.0, 0.0, 0.0, 0.5))
        );
        let changed = style
            .with_thickness(2)
            .with_sides(DropShadowSides::ALL)
            .with_corners(DropShadowCorners::Flush)
            .with_paint(CellPaint::background(Color::WHITE));
        assert_eq!(changed.thickness(), 2);
        assert_eq!(changed.sides(), DropShadowSides::ALL);
        assert_eq!(changed.corners(), DropShadowCorners::Flush);
        assert_eq!(changed.paint().background_color(), Some(Color::WHITE));
    }

    #[test]
    fn sides_combine_and_report_what_they_contain() {
        let sides = DropShadowSides::TOP | DropShadowSides::LEFT;
        assert!(sides.contains(DropShadowSides::TOP));
        assert!(!sides.contains(DropShadowSides::ALL));
        assert!(DropShadowSides::ALL.contains(sides));
        assert!(sides.contains(DropShadowSides::NONE));
        assert!(!DropShadowSides::NONE.contains(DropShadowSides::TOP));
    }

    /// The ring of `style` around a 6 by 3 rectangle at 3, 3 on a 12 by 10 layer, one row of text
    /// per layer row, `S` for a shadow cell. A ratio of 1 keeps the rectangle in fine cells.
    fn picture(rectangle: CellRectangle, style: DropShadowStyle) -> Vec<String> {
        let mut canvas = GridCanvas::new(12, 10, transparent());
        paint_shadow(&mut canvas, UVec2::ONE, rectangle, style);
        (0..10)
            .map(|y| {
                (0..12)
                    .map(|x| match canvas.get(IVec2::new(x, y)) {
                        Some(cell) if cell.background() != Color::NONE => 'S',
                        _ => '.',
                    })
                    .collect()
            })
            .collect()
    }

    const POPUP: CellRectangle = CellRectangle::new(3, 3, 6, 3);

    fn assert_picture(actual: &[String], rows: [&str; 10]) {
        assert_eq!(actual, rows);
    }

    #[test]
    fn the_default_shadow_is_notched_on_the_right_and_bottom() {
        assert_picture(
            &picture(POPUP, DropShadowStyle::default()),
            [
                "............",
                "............",
                "............",
                "............",
                ".........S..",
                ".........S..",
                "....SSSSSS..",
                "............",
                "............",
                "............",
            ],
        );
    }

    #[test]
    fn a_flush_shadow_runs_the_full_edge() {
        let style = DropShadowStyle::default().with_corners(DropShadowCorners::Flush);
        assert_picture(
            &picture(POPUP, style),
            [
                "............",
                "............",
                "............",
                ".........S..",
                ".........S..",
                ".........S..",
                "...SSSSSSS..",
                "............",
                "............",
                "............",
            ],
        );
    }

    #[test]
    fn all_sides_make_a_halo_whatever_the_corners() {
        let halo = [
            "............",
            "............",
            "..SSSSSSSS..",
            "..S......S..",
            "..S......S..",
            "..S......S..",
            "..SSSSSSSS..",
            "............",
            "............",
            "............",
        ];
        let style = DropShadowStyle::default().with_sides(DropShadowSides::ALL);
        assert_picture(&picture(POPUP, style), halo);
        let flush = style.with_corners(DropShadowCorners::Flush);
        assert_picture(&picture(POPUP, flush), halo);
    }

    #[test]
    fn a_left_and_top_shadow_is_notched_toward_the_missing_sides() {
        let style =
            DropShadowStyle::default().with_sides(DropShadowSides::LEFT | DropShadowSides::TOP);
        assert_picture(
            &picture(POPUP, style),
            [
                "............",
                "............",
                "..SSSSSS....",
                "..S.........",
                "..S.........",
                "............",
                "............",
                "............",
                "............",
                "............",
            ],
        );
    }

    #[test]
    fn a_thicker_shadow_skips_more_cells_at_the_notch() {
        let style = DropShadowStyle::default().with_thickness(2);
        assert_picture(
            &picture(POPUP, style),
            [
                "............",
                "............",
                "............",
                "............",
                "............",
                ".........SS.",
                ".....SSSSSS.",
                ".....SSSSSS.",
                "............",
                "............",
            ],
        );
    }

    #[test]
    fn a_thickness_of_zero_or_no_sides_draws_nothing() {
        let empty = [""; 10].map(|_| "............");
        let none = DropShadowStyle::default().with_thickness(0);
        assert_picture(&picture(POPUP, none), empty);
        let no_sides = DropShadowStyle::default().with_sides(DropShadowSides::NONE);
        assert_picture(&picture(POPUP, no_sides), empty);
    }

    #[test]
    fn a_rectangle_at_the_layer_edge_is_clipped_safely() {
        let style = DropShadowStyle::default().with_sides(DropShadowSides::ALL);
        let drawn = picture(CellRectangle::new(0, 0, 6, 3), style);
        assert_eq!(drawn[0], "......S.....");
        assert_eq!(drawn[3], "SSSSSSS.....");
        let far = picture(CellRectangle::new(-40, 100, 6, 3), style);
        assert!(far.iter().all(|row| row == "............"));
    }

    #[test]
    fn the_rectangles_own_cells_are_never_painted() {
        for sides in [
            DropShadowSides::ALL,
            DropShadowSides::default(),
            DropShadowSides::LEFT,
        ] {
            for corners in [DropShadowCorners::Notched, DropShadowCorners::Flush] {
                let style = DropShadowStyle::default()
                    .with_thickness(2)
                    .with_sides(sides)
                    .with_corners(corners);
                let drawn = picture(POPUP, style);
                for row in &drawn[3..6] {
                    assert_eq!(&row[3..9], "......");
                }
            }
        }
    }

    #[test]
    fn a_shadow_layer_lets_clicks_pass_through() {
        let mut world = World::new();
        let layer = world.spawn(DropShadowLayer).id();
        assert_eq!(world.get::<Pickable>(layer), Some(&Pickable::IGNORE));
    }

    #[test]
    fn the_ratio_is_the_stack_cells_per_fine_cell() {
        let (app, shadow) = drawn_shadow_app();
        assert_eq!(ratio_of(&app, shadow), Some(UVec2::new(2, 2)));
    }

    #[test]
    fn shadow_cells_carry_the_chosen_glyph_and_paint() {
        let paint = CellPaint::foreground(Color::srgba(0.0, 0.0, 0.0, 0.6));
        let style = DropShadowStyle::default()
            .with_glyph('\u{2591}')
            .with_paint(paint);
        assert_eq!(style.glyph(), '\u{2591}');
        assert_eq!(DropShadowStyle::default().glyph(), ' ');
        let mut canvas = GridCanvas::new(12, 10, transparent());
        paint_shadow(&mut canvas, UVec2::ONE, POPUP, style);
        let cell = canvas.get(IVec2::new(9, 4)).copied();
        assert_eq!(
            cell.map(|cell| (cell.glyph(), cell.foreground(), cell.background())),
            Some(('\u{2591}', Color::srgba(0.0, 0.0, 0.0, 0.6), Color::NONE))
        );
    }

    #[test]
    fn the_same_font_as_the_stack_gives_a_whole_cell_ring() {
        let mut app = shadow_app();
        let stack = app.world_mut().spawn(GridStack).id();
        spawn_bottom(&mut app, stack, FINE_CELL);
        let shadow = spawn_shadow(&mut app, stack, FINE_CELL);
        app.update();
        assert_eq!(ratio_of(&app, shadow), Some(UVec2::new(1, 1)));
        app.world_mut()
            .run_system_once(|mut writer: Single<DropShadowWriter>| {
                writer.drop_shadow(CellRectangle::new(3, 3, 6, 3), DropShadowStyle::default());
            })
            .unwrap();
        let painted = |x, y| {
            cell_of(&app, shadow, IVec2::new(x, y))
                .is_some_and(|cell| cell.background() != Color::NONE)
        };
        assert!(painted(9, 4));
        assert!(painted(4, 6));
        assert!(painted(9, 6));
        assert!(!painted(9, 3));
        assert!(!painted(5, 4));
    }

    #[test]
    fn a_half_width_stack_unit_gives_a_ratio_of_one_across() {
        let mut app = shadow_app();
        let stack = app.world_mut().spawn(GridStack).id();
        spawn_bottom(&mut app, stack, UVec2::new(8, 16));
        let shadow = spawn_shadow(&mut app, stack, FINE_CELL);
        app.update();
        assert_eq!(ratio_of(&app, shadow), Some(UVec2::new(1, 2)));
    }

    #[test]
    fn a_stack_cell_font_decides_the_unit() {
        let mut app = shadow_app();
        app.world_mut()
            .resource_mut::<GlyphFonts>()
            .insert_for_test(GridFont::SAIKSISTT_16X16, STACK_UNIT);
        let stack = app
            .world_mut()
            .spawn((GridStack, StackCellFont::new(GridFont::SAIKSISTT_16X16)))
            .id();
        let shadow = spawn_shadow(&mut app, stack, FINE_CELL);
        app.update();
        assert_eq!(ratio_of(&app, shadow), Some(UVec2::new(2, 2)));
    }

    #[test]
    fn a_stack_cell_that_the_fine_cell_does_not_divide_leaves_the_ratio_unknown() {
        let mut app = shadow_app();
        let stack = app.world_mut().spawn(GridStack).id();
        spawn_bottom(&mut app, stack, STACK_UNIT);
        let shadow = spawn_shadow(&mut app, stack, UVec2::new(6, 6));
        app.update();
        app.update();
        assert_eq!(ratio_of(&app, shadow), None);
    }

    #[test]
    fn the_ratio_follows_a_change_of_the_layer_order() {
        let mut app = shadow_app();
        let stack = app.world_mut().spawn(GridStack).id();
        let bottom = spawn_bottom(&mut app, stack, STACK_UNIT);
        let shadow = spawn_shadow(&mut app, stack, FINE_CELL);
        app.update();
        assert_eq!(ratio_of(&app, shadow), Some(UVec2::new(2, 2)));
        app.world_mut().entity_mut(bottom).despawn();
        app.update();
        assert_eq!(ratio_of(&app, shadow), Some(UVec2::new(1, 1)));
    }

    #[test]
    fn drop_shadow_draws_the_ring_around_the_rectangle_in_fine_cells() {
        let (mut app, shadow) = drawn_shadow_app();
        app.world_mut()
            .run_system_once(|mut writer: Single<DropShadowWriter>| {
                writer.drop_shadow(CellRectangle::new(2, 1, 3, 2), DropShadowStyle::default());
            })
            .unwrap();
        // Stack cells 2, 1 and size 3 by 2 are fine cells 4, 2 and size 6 by 4, covering columns
        // 4 to 9 and rows 2 to 5. The notched right wall is column 10, rows 3 to 5, and the bottom
        // wall is row 6, columns 5 to 10.
        let shadow_background = Some(Color::srgba(0.0, 0.0, 0.0, 0.5));
        let background_at =
            |x, y| cell_of(&app, shadow, IVec2::new(x, y)).map(|cell| cell.background());
        assert_eq!(background_at(10, 3), shadow_background);
        assert_eq!(background_at(10, 6), shadow_background);
        assert_eq!(background_at(5, 6), shadow_background);
        assert_eq!(background_at(10, 2), Some(Color::NONE));
        assert_eq!(background_at(4, 6), Some(Color::NONE));
        assert_eq!(background_at(9, 5), Some(Color::NONE));
    }

    #[test]
    fn clear_removes_every_shadow() {
        let (mut app, shadow) = drawn_shadow_app();
        app.world_mut()
            .run_system_once(|mut writer: Single<DropShadowWriter>| {
                writer.drop_shadow(CellRectangle::new(0, 0, 4, 4), DropShadowStyle::default());
                writer.clear();
            })
            .unwrap();
        assert_eq!(cell_of(&app, shadow, IVec2::new(8, 4)), Some(transparent()));
    }

    #[test]
    fn a_shadow_asked_for_before_the_ratio_exists_is_drawn_once_it_does() {
        let mut app = shadow_app();
        let stack = app.world_mut().spawn(GridStack).id();
        spawn_bottom(&mut app, stack, STACK_UNIT);
        let shadow = spawn_shadow(&mut app, stack, FINE_CELL);
        app.world_mut()
            .run_system_once(|mut writer: Single<DropShadowWriter>| {
                writer.drop_shadow(CellRectangle::new(0, 0, 4, 4), DropShadowStyle::default());
            })
            .unwrap();
        assert_eq!(cell_of(&app, shadow, IVec2::new(8, 4)), Some(transparent()));
        app.update();
        let drawn = cell_of(&app, shadow, IVec2::new(8, 4)).map(|cell| cell.background());
        assert_eq!(drawn, Some(Color::srgba(0.0, 0.0, 0.0, 0.5)));
    }

    #[test]
    fn clearing_before_the_ratio_exists_drops_the_waiting_shadow() {
        let mut app = shadow_app();
        let stack = app.world_mut().spawn(GridStack).id();
        spawn_bottom(&mut app, stack, STACK_UNIT);
        let shadow = spawn_shadow(&mut app, stack, FINE_CELL);
        app.world_mut()
            .run_system_once(|mut writer: Single<DropShadowWriter>| {
                writer.drop_shadow(CellRectangle::new(0, 0, 4, 4), DropShadowStyle::default());
                writer.clear();
            })
            .unwrap();
        app.update();
        assert_eq!(cell_of(&app, shadow, IVec2::new(8, 4)), Some(transparent()));
    }

    #[test]
    fn a_shadow_layer_outside_a_stack_has_no_ratio() {
        let mut app = shadow_app();
        let shadow = app
            .world_mut()
            .spawn((
                DropShadowLayer,
                TerminalGrid::from(GridCanvas::new(4, 4, transparent())),
                GridCellSize::known(FINE_CELL),
            ))
            .id();
        app.update();
        assert_eq!(ratio_of(&app, shadow), None);
    }
}
