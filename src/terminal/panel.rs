//! Panels: a stack layer that is sized to a rectangle of stack cells, placed there, and clipped.
//!
//! A [`Panel`] is the one-component way to say "this layer is this window of the stack". It builds
//! on [`LayerBounds`] (which places and clips) and adds the sizing, so a layer needs no hand-built
//! grid.

use bevy::{
    ecs::{
        entity::{EntityHashMap, EntityHashSet},
        reflect::ReflectComponent,
    },
    prelude::*,
};

use super::{
    Cell, CellPaint, CellRectangle, CellWidth, DirtyCells, DrawTarget, FontStatus, GlyphFonts,
    GridCanvas, GridFont, GridWriter, GridWriterItem, LayerBounds, LineStyle, MapView,
    StackCellFont, TerminalGrid, TerminalSystems,
    cell_layout::StackCellUnits,
    font::LoadedFont,
    grid::{clamp_grid_size, should_warn_too_large},
    stack::{cells_for_pixel_size, place_stack_layers},
};
use crate::save_support::SaveStateAppExt;

/// Ordering labels for the `PostUpdate` systems that keep panels current. Order your own system
/// against them when it must see a panel's final size, or change a panel before it is applied.
///
/// Within a frame `Placement` runs before `Bounds`, `Bounds` before `Sizing`, and all of them run
/// before the stack places its layers. A system that changes a [`PanelPlacement`](super::PanelPlacement)
/// and wants it applied this frame runs `.before(PanelSystems::Placement)`.
/// A system that needs the new size of a [`Panel`] layer this frame runs
/// `.after(PanelSystems::Sizing)`; a system that changes a panel's rectangle and wants it applied
/// this frame runs `.after(PanelSystems::Bounds).before(PanelSystems::Sizing)`. A `PostUpdate`
/// system that writes cells runs `.before(TerminalSystems::SyncGrids)` (see
/// [`TerminalSystems`](super::TerminalSystems)), or its cells show a frame late:
///
/// ```ignore
/// app.add_systems(
///     PostUpdate,
///     (
///         move_panel
///             .after(PanelSystems::Bounds)
///             .before(PanelSystems::Sizing),
///         draw_into_panel
///             .after(PanelSystems::Sizing)
///             .before(TerminalSystems::SyncGrids),
///     ),
/// );
/// ```
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub enum PanelSystems {
    /// Every [`PanelPlacement`](super::PanelPlacement) writes the rectangle of its [`Panel`], from
    /// the stack's size or from the panels it is placed against. It runs in two passes, one before
    /// and one after the window fit (`FitToWindow`), so a panel follows a stack that was resized in
    /// the same frame.
    Placement,
    /// Cell sizes are refreshed from the fonts, and the bounds of every layer in an
    /// [`InPanel`](super::InPanel) are synced to its panel's rectangle.
    Bounds,
    /// Panel layers follow their rectangles and their grids are sized to cover them. The window
    /// fit (`FitToWindow`) runs before it, so a stack resized by the fit is sized first.
    Sizing,
}

/// The engine's own late-frame drawing in `PostUpdate`: wrapped text redrawn after a resize, and
/// the frames of panels. It runs after [`PanelSystems::Sizing`] and before
/// [`TerminalSystems::SyncGrids`]. Order your own `PostUpdate` drawing `.after(GridDrawSystems)` to
/// draw over the engine's text on a layer. A panel's frame stays the panel's: the engine restores
/// it whenever the layer changes, so draw inside [`Panel::content_area`], or give the panel no
/// frame and draw the border yourself:
///
/// ```ignore
/// app.add_systems(
///     PostUpdate,
///     draw_over_the_text
///         .after(GridDrawSystems)
///         .before(TerminalSystems::SyncGrids),
/// );
/// ```
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GridDrawSystems;

/// A rectangle of a [`GridStack`](super::GridStack) that one layer fills: the layer's grid is sized
/// to cover it, the layer sits at its top-left corner, and everything the layer draws outside it is
/// clipped.
///
/// The rectangle is in stack cells, the stack's unit: the cell size of its
/// [`StackCellFont`], or else of its bottom layer (so in that fallback case, reordering layers
/// changes what the same rectangle covers). A layer whose own font has a different cell size gets
/// its own cell count over the same pixel area: an 8 by 16 text layer in a 16 by 16 stack gets
/// twice the columns of the rectangle's width. New cells are [`Cell::default`]; cells that fit the
/// old and the new size stay.
///
/// A `Panel` needs nothing else to be a layer, so it works with `push_layer` as it is:
/// the component requires an empty [`TerminalGrid`], and a layer without a [`GridFont`] takes the
/// font of the stack's [`StackCellFont`]. A layer whose font (or whose stack's font) is still
/// loading is sized when the font is ready. Changing the rectangle with
/// [`set_rectangle`](Self::set_rectangle) sizes and places the layer again.
///
/// ```ignore
/// let mut screen = commands.spawn((GridStack, StackCellFont::new(TEXT_FONT)));
/// screen.push_layer((
///     Journal,
///     Panel::new(CellRectangle::new(0, 0, 50, 43)),
///     WrappedText::new(story).with_rules(WrapRules::hyphenated()),
///     PagedText::new(),
/// ));
/// ```
///
/// # Panel, `StackPanels`, and `InPanel`
///
/// A `Panel` belongs to one layer and holds its own rectangle. [`StackPanels`](super::StackPanels)
/// and [`InPanel`](super::InPanel) are for several layers that share one named rectangle and move as
/// one (a map and its overlay): the rectangle lives on the stack, and the layers keep the grids
/// they were given. Do not put a `Panel` and an `InPanel` on the same layer, since both write its
/// bounds.
///
/// # Other layer components
///
/// A `Panel` keeps the layer's [`LayerBounds`] equal to its rectangle every frame, so bounds you set
/// by hand on the same layer are replaced: the panel always wins, without a warning. A
/// [`LayerPlacement`](super::LayerPlacement) on the same layer still works and adds its offset,
/// zoom, and rotation on top of the panel's corner, as it does with bounds. Removing the `Panel`
/// leaves the layer's grid size and bounds as they were.
#[derive(Component, Reflect, Clone, Copy, Debug, PartialEq)]
#[reflect(Component, Default)]
#[require(
    TerminalGrid = TerminalGrid::from(GridCanvas::new(0, 0, Cell::default())),
    LayerBounds = LayerBounds::from_rectangle(CellRectangle::new(0, 0, 0, 0))
)]
pub struct Panel {
    rectangle: CellRectangle,
    frame: Option<LineStyle>,
    frame_paint: CellPaint,
    #[reflect(default)]
    blank: Cell,
}

impl Default for Panel {
    /// An empty panel at 0, 0, which covers no cells until you give it a rectangle with
    /// [`set_rectangle`](Self::set_rectangle).
    fn default() -> Self {
        Self::new(CellRectangle::new(0, 0, 0, 0))
    }
}

impl Panel {
    /// A panel over `rectangle`, in stack cells: x right, y down from the stack's top-left corner.
    /// It has no frame.
    pub const fn new(rectangle: CellRectangle) -> Self {
        Self {
            rectangle,
            frame: None,
            frame_paint: CellPaint::unset(),
            blank: Cell::BLANK,
        }
    }

    /// This panel with `blank` as the cell that fills the grid when it is created and every new
    /// cell when the grid grows. The default is [`Cell::BLANK`] (opaque black). An overlay panel
    /// that must not hide the layers below uses [`Cell::TRANSPARENT`].
    ///
    /// On a layer that also has a [`MapView`], the view's blank
    /// ([`MapView::with_blank`]) is the one blank and this one is ignored (one warning if it was
    /// set to a different cell): set it on the `MapView` only.
    ///
    /// ```ignore
    /// Panel::new(CellRectangle::new(0, 1, 60, 39)).with_blank(Cell::TRANSPARENT)
    /// ```
    #[must_use]
    pub const fn with_blank(mut self, blank: Cell) -> Self {
        self.blank = blank;
        self
    }

    /// The cell that fills new cells of the panel's grid.
    pub const fn blank(&self) -> Cell {
        self.blank
    }

    /// Replaces the fill for new cells. It applies the next time the grid grows; cells already in
    /// the grid stay as they are. On a layer with a [`MapView`] the view's blank wins, as for
    /// [`with_blank`](Self::with_blank).
    pub const fn set_blank(&mut self, blank: Cell) {
        self.blank = blank;
    }

    /// This panel with a frame of `style` on the edge cells of its layer. A frame on a layer that
    /// has a [`MapView`] is not supported (the map would scroll it away); put the frame on another
    /// panel around the map:
    ///
    /// ```ignore
    /// commands.spawn((Panel::new(map_area).with_frame(LineStyle::Single), ChildOf(screen)));
    /// commands.spawn((Panel::new(map_area.inset(1)), MapView::default(), ChildOf(screen)));
    /// ```
    ///
    /// Content that draws itself on the layer ([`WrappedText`](super::WrappedText),
    /// [`PagedText`](super::PagedText), [`TypewriterRun`](super::TypewriterRun), and
    /// [`GlyphArt`](super::GlyphArt)) uses only the cells inside the frame: the layer's area
    /// inset by 1, so wrap width, page height, and art fit follow the inner size. Your own
    /// [`GridWriter`](super::GridWriter) calls on the layer see the whole layer; take the inner
    /// cells from [`content_area`](Self::content_area).
    ///
    /// The library redraws the frame of every framed panel after your writes: a system in
    /// `PostUpdate` (before the grids are copied to the screen) draws it whenever the layer's grid
    /// or the `Panel` changed, so it wins over anything you drew on the edge cells and survives
    /// `clear(Cell::BLANK)`. It writes only the edge cells that differ, so it does not keep the
    /// grid marked as changed. By default the frame keeps the colors of the cells under it (white
    /// glyphs, no background); set colors with [`with_frame_paint`](Self::with_frame_paint). A
    /// panel without a frame behaves as it always has.
    ///
    /// A [`MapView`] layer scrolls its cells, so it would scroll its frame too. That is not
    /// supported: a panel with a frame and a `MapView` gets one warning and no frame. Put the
    /// frame on another panel over the map.
    ///
    /// ```ignore
    /// commands.spawn((
    ///     Panel::new(CellRectangle::new(18, 30, 60, 12)).with_frame(LineStyle::Double),
    ///     WrappedText::new("The [highlight]lantern[/highlight] is gone."),
    /// ));
    /// ```
    #[must_use]
    pub const fn with_frame(mut self, style: LineStyle) -> Self {
        self.frame = Some(style);
        self
    }

    /// This panel with the frame drawn in `paint`. It has no effect without a frame.
    ///
    /// ```ignore
    /// Panel::new(rectangle)
    ///     .with_frame(LineStyle::Double)
    ///     .with_frame_paint(CellPaint::foreground(Color::from(GOLD)))
    /// ```
    #[must_use]
    pub const fn with_frame_paint(mut self, paint: CellPaint) -> Self {
        self.frame_paint = paint;
        self
    }

    /// The paint of the frame. The default sets no colors.
    pub const fn frame_paint(&self) -> CellPaint {
        self.frame_paint
    }

    /// Replaces the paint of the frame; the content redraws and draws the frame again.
    pub const fn set_frame_paint(&mut self, paint: CellPaint) {
        self.frame_paint = paint;
    }

    /// The cells that self-drawing content may use on a layer whose whole area is `area`: all of
    /// it, or one cell in from every edge when the panel has a frame. Use it to keep your own
    /// drawing inside the frame. Pass the layer's `area()`.
    #[must_use]
    pub fn content_area(&self, area: CellRectangle) -> CellRectangle {
        content_area(Some(self), area)
    }

    /// The frame style, or `None` for a panel without a frame.
    pub const fn frame(&self) -> Option<LineStyle> {
        self.frame
    }

    /// Replaces the frame: `Some(style)` adds or restyles it, `None` removes it. Self-drawing
    /// content redraws with the new inner size.
    pub const fn set_frame(&mut self, frame: Option<LineStyle>) {
        self.frame = frame;
    }

    /// The rectangle in stack cells.
    pub const fn rectangle(&self) -> CellRectangle {
        self.rectangle
    }

    /// Replaces the rectangle, in stack cells. The layer is sized and placed again.
    pub const fn set_rectangle(&mut self, rectangle: CellRectangle) {
        self.rectangle = rectangle;
    }
}

/// The cells that self-drawing content may use on a layer whose whole area is `area`: all of it,
/// or one cell in from every edge when the layer's panel has a frame. Every content system that
/// draws on a panel layer takes its size and origin from this, so they all agree.
pub(super) fn content_area(panel: Option<&Panel>, area: CellRectangle) -> CellRectangle {
    if panel.and_then(Panel::frame).is_some() {
        area.inset(1)
    } else {
        area
    }
}

/// Draws the panel's frame on the edge cells of the layer, if it has one: first blanks those
/// cells, since content may have spilled onto them (lines of other pages, say), then draws the
/// box. Only the frame system calls it, on a scratch copy of the edge cells.
fn draw_panel_frame(panel: Option<&Panel>, target: &mut impl DrawTarget) {
    let (Some(style), Some(panel)) = (panel.and_then(Panel::frame), panel) else {
        return;
    };
    let area = target.area();
    let size = area.size();
    let last_column = size.x.cast_signed().saturating_sub(1);
    let last_row = size.y.cast_signed().saturating_sub(1);
    let blank = CellPaint::new(Color::WHITE, Color::NONE);
    for edge in [
        CellRectangle::new(0, 0, size.x, 1),
        CellRectangle::new(0, last_row, size.x, 1),
        CellRectangle::new(0, 0, 1, size.y),
        CellRectangle::new(last_column, 0, 1, size.y),
    ] {
        target.fill_rectangle(edge, ' ', blank);
    }
    target.draw_box(area, style, panel.frame_paint());
}

/// The cells on the four edges of a `width` by `height` grid. Corners appear twice.
fn edge_positions(width: u32, height: u32) -> Vec<IVec2> {
    let last_column = width.saturating_sub(1).cast_signed();
    let last_row = height.saturating_sub(1).cast_signed();
    let columns =
        (0..width.cast_signed()).flat_map(|x| [IVec2::new(x, 0), IVec2::new(x, last_row)]);
    let rows =
        (0..height.cast_signed()).flat_map(|y| [IVec2::new(0, y), IVec2::new(last_column, y)]);
    columns.chain(rows).collect()
}

/// Blanks the cells of a frame drawn for a grid of `old_size` that are not on an edge of the
/// current grid (or, when `keep_current_edges` is false, every cell of that frame), when they still
/// hold that frame's glyphs.
fn blank_old_frame(
    panel: &Panel,
    writer: &mut GridWriterItem,
    old_size: UVec2,
    keep_current_edges: bool,
) {
    let mut old_frame = GridCanvas::new(old_size.x, old_size.y, Cell::BLANK);
    draw_panel_frame(Some(panel), &mut old_frame);
    let new_edges = if keep_current_edges {
        edge_positions(writer.width(), writer.height())
    } else {
        Vec::new()
    };
    for position in edge_positions(old_size.x, old_size.y) {
        if new_edges.contains(&position) {
            continue;
        }
        let holds_old_frame = old_frame
            .get(position)
            .zip(writer.get(position))
            .is_some_and(|(old, current)| old.glyph() == current.glyph());
        if holds_old_frame {
            writer.set(position, panel.blank());
        }
    }
}

/// Which layers the frame system visits: those whose grid or panel changed, without a map view.
type FramedPanelFilter = (
    Or<(Changed<TerminalGrid>, Changed<Panel>)>,
    Without<MapView>,
);

/// Draws the frame of every panel that has one, when its grid or its `Panel` changed. The frame is
/// drawn on a copy of the edge cells and only the cells that differ are written back, so a frame
/// that is already there leaves the grid unchanged and this system does not wake itself up again.
///
/// When a framed panel grew or shrank since its frame was drawn, the old frame cells that are now
/// inside are blanked with the panel's blank first (only those that still show the old frame's
/// glyph), so a static grid is not left with stray lines. When a frame is removed, its cells that
/// still show the frame's glyph are blanked the same way.
fn draw_panel_frames(
    mut panels: Query<(Entity, &Panel, GridWriter), FramedPanelFilter>,
    existing: Query<Entity, With<Panel>>,
    mut drawn_frames: Local<EntityHashMap<(UVec2, LineStyle)>>,
) {
    drawn_frames.retain(|&entity, _| existing.contains(entity));
    for (entity, panel, mut writer) in &mut panels {
        let Some(style) = panel.frame() else {
            // The frame was removed: blank every cell of it that still shows its glyph.
            if let Some((old_size, old_style)) = drawn_frames.remove(&entity) {
                let mut old_panel = *panel;
                old_panel.set_frame(Some(old_style));
                blank_old_frame(&old_panel, &mut writer, old_size, false);
            }
            continue;
        };
        if writer.width() == 0 || writer.height() == 0 {
            continue;
        }
        let size = UVec2::new(writer.width(), writer.height());
        if let Some((old_size, _)) = drawn_frames.insert(entity, (size, style))
            && old_size != size
        {
            blank_old_frame(panel, &mut writer, old_size, true);
        }
        let edges = edge_positions(writer.width(), writer.height());
        let mut scratch = GridCanvas::new(writer.width(), writer.height(), Cell::BLANK)
            .with_wide_characters(writer.wide_characters());
        for position in &edges {
            // A half of a wide character is copied as a plain cell: the scratch grid has no
            // partner for it, and the real grid blanks the partner when the frame cell is written.
            if let Some(cell) = writer.get(*position).copied() {
                scratch.set(*position, cell.with_width(CellWidth::Single));
            }
        }
        draw_panel_frame(Some(panel), &mut scratch);
        for position in edges {
            if let Some(cell) = scratch.get(position).copied() {
                writer.set(position, cell);
            }
        }
    }
}

/// Warns once per entity that has a framed `Panel` and a `MapView`, whose frame would scroll away.
fn warn_about_framed_map_views(
    layers: Query<(Entity, &Panel), With<MapView>>,
    mut warned: Local<EntityHashSet>,
) {
    warned.retain(|&layer| layers.contains(layer));
    for (layer, panel) in &layers {
        if panel.frame().is_some() && warned.insert(layer) {
            warn!(
                "Panel layer {layer} has a frame and a MapView, but a map view scrolls its cells, \
                 so no frame is drawn; put the frame on another panel over the map"
            );
        }
    }
}

/// The columns and rows of a layer whose cells are `layer_cell_size` pixels, when it covers
/// `rectangle` stack cells of `unit` pixels. Whole cells, rounded down.
fn panel_grid_size(unit: UVec2, layer_cell_size: UVec2, rectangle: CellRectangle) -> UVec2 {
    let size = rectangle.size();
    let pixels = UVec2::new(size.x.saturating_mul(unit.x), size.y.saturating_mul(unit.y));
    cells_for_pixel_size(layer_cell_size, pixels)
}

/// Whether `font` will never load: it is unknown or failed. A font that is still loading is waited
/// for.
fn font_unavailable(fonts: &GlyphFonts, font: &GridFont) -> bool {
    matches!(fonts.status(font), FontStatus::Unknown | FontStatus::Failed)
}

/// Makes each panel layer's bounds equal to its rectangle, which places and clips the layer.
pub(super) fn follow_panel_rectangles(mut layers: Query<(&Panel, &mut LayerBounds)>) {
    for (panel, mut bounds) in &mut layers {
        if bounds.rectangle() != panel.rectangle() {
            bounds.set_rectangle(panel.rectangle());
        }
    }
}

/// What the sizing system reads and writes on a panel layer.
type PanelLayerData = (
    Entity,
    &'static Panel,
    &'static mut TerminalGrid,
    &'static mut DirtyCells,
    Option<&'static GridFont>,
    Option<&'static ChildOf>,
    Option<&'static super::MapView>,
    Option<&'static mut super::PendingFills>,
);

/// The layers `size_panel_layers` already warned about, for a conflicting blank and for a size over
/// the grid maximum.
#[derive(Default)]
pub(super) struct SizingWarnings {
    blank: EntityHashSet,
    too_large: EntityHashSet,
}

/// Sizes the grid of every panel layer to its rectangle, and gives a layer without a font the
/// stack's. A layer whose cell sizes are not known yet is left alone and tried again next frame; it
/// warns once when a font will never load.
pub(super) fn size_panel_layers(
    mut layers: Query<PanelLayerData>,
    stack_fonts: Query<&StackCellFont>,
    units: StackCellUnits,
    fonts: Res<GlyphFonts>,
    mut commands: Commands,
    mut warned: Local<EntityHashSet>,
    mut size_warnings: Local<SizingWarnings>,
) {
    warned.retain(|&layer| layers.contains(layer));
    size_warnings.blank.retain(|&layer| layers.contains(layer));
    size_warnings
        .too_large
        .retain(|&layer| layers.contains(layer));
    for (layer, panel, mut grid, mut dirty_cells, own_font, parent, map_view, mut pending) in
        &mut layers
    {
        let stack_font = parent
            .and_then(|parent| stack_fonts.get(parent.parent()).ok())
            .map(StackCellFont::font);
        let font = match (own_font, stack_font) {
            (Some(font), _) => font,
            (None, Some(font)) => {
                commands.entity(layer).insert(font.clone());
                font
            }
            (None, None) => {
                if warned.insert(layer) {
                    warn!(
                        "Panel layer {layer} has no GridFont and its stack has no StackCellFont, \
                         so it draws nothing; add a font to the layer or the stack"
                    );
                }
                continue;
            }
        };
        let layer_cell_size = fonts.get(font).map(LoadedFont::cell_size);
        let (Some(layer_cell_size), Some(unit)) = (layer_cell_size, units.layer_unit(layer)) else {
            let never_loads = font_unavailable(&fonts, font)
                || stack_font.is_some_and(|font| font_unavailable(&fonts, font));
            // Its own font is ready but the stack's unit is not, and no StackCellFont can supply
            // it: the unit would have to come from a bottom layer with a loaded font.
            let no_unit_source =
                layer_cell_size.is_some() && stack_font.is_none() && parent.is_some();
            if never_loads && warned.insert(layer) {
                warn!(
                    "Panel layer {layer} cannot be sized: its font or its stack's cell font is \
                     not loaded and never will be"
                );
            } else if no_unit_source && warned.insert(layer) {
                warn!(
                    "Panel layer {layer} cannot be sized: its stack has no StackCellFont and no \
                     bottom layer with a loaded font, so the stack's cell size is unknown; add a \
                     StackCellFont to the stack"
                );
            }
            continue;
        };
        warned.remove(&layer);
        let mut size = panel_grid_size(unit, layer_cell_size, panel.rectangle());
        // A map view needs its margin cells on every side of the rectangle.
        if let Some(map_view) = map_view {
            size = size.saturating_add(UVec2::splat(map_view.margin().saturating_mul(2)));
        }
        // On a map layer the view's blank is the one blank. A panel blank that was changed from
        // the default and differs from it is ignored, with one warning.
        let blank = map_view.map_or(panel.blank(), MapView::blank);
        let conflicting =
            map_view.is_some() && panel.blank() != Cell::BLANK && panel.blank() != blank;
        if conflicting {
            if size_warnings.blank.insert(layer) {
                warn!(
                    "Panel layer {layer} has a MapView, so the blank of the MapView is used and \
                     the blank of the Panel is ignored; set the blank on the MapView only"
                );
            }
        } else {
            size_warnings.blank.remove(&layer);
        }
        let wanted = size;
        size = clamp_grid_size(wanted);
        if should_warn_too_large(&mut size_warnings.too_large, layer, size == wanted) {
            warn!(
                "Panel layer {layer} would need {} by {} cells, which is too many, so it is {} by \
                 {} cells",
                wanted.x, wanted.y, size.x, size.y
            );
        }
        if size.x != grid.width() || size.y != grid.height() {
            grid.resize_shifted(size.x, size.y, IVec2::ZERO, blank);
            dirty_cells.mark_all();
            if let Some(pending) = pending.as_mut() {
                pending.mark_all();
            }
        }
    }
}

/// Registers the system that draws the frames of panels, after the panels are sized and before the
/// grids are copied to the screen. Content drawn in `Update` is already in the grid by then, and
/// wrapped text that is drawn again after a resize in `PostUpdate` is drawn before the frames, so
/// it never wipes them.
pub(super) fn add_panel_frame_system(app: &mut App) {
    app.configure_sets(
        PostUpdate,
        GridDrawSystems
            .after(PanelSystems::Sizing)
            .before(TerminalSystems::SyncGrids),
    )
    .add_systems(
        PostUpdate,
        draw_panel_frames
            .in_set(GridDrawSystems)
            .after(PanelSystems::Sizing)
            .after(super::wrapped_text::RelayoutPass::Draw)
            .before(TerminalSystems::SyncGrids),
    );
}

/// Saves [`Panel`] with savestates and registers the systems that follow and size panels. They run
/// before the stack places its layers, so the bounds are current when the layers are moved. It also
/// puts [`PanelSystems::Placement`] before [`PanelSystems::Bounds`], and that before
/// [`PanelSystems::Sizing`]. The frame system comes with them.
pub(super) fn add_panel_systems(app: &mut App) {
    add_panel_frame_system(app);
    app.add_systems(Update, warn_about_framed_map_views);
    app.register_saved_component::<Panel>()
        .configure_sets(
            PostUpdate,
            (
                PanelSystems::Placement.before(PanelSystems::Bounds),
                PanelSystems::Bounds.before(PanelSystems::Sizing),
            ),
        )
        .add_systems(
            PostUpdate,
            (follow_panel_rectangles, size_panel_layers)
                .in_set(PanelSystems::Sizing)
                .before(place_stack_layers),
        );
}

#[cfg(test)]
mod tests {
    use bevy::ecs::system::RunSystemOnce;

    use super::*;
    use crate::terminal::{
        GridStack, HeadlessTerminalPlugin, Terminal, cell_layout::refresh_grid_cell_sizes,
        layer_bounds::bounds_offset_pixels,
    };

    const WIDE: GridFont = GridFont::SAIKSISTT_16X16;
    const HALF: GridFont = GridFont::SAIKSISTT_8X16;

    fn test_app() -> App {
        let mut app = App::new();
        app.init_resource::<GlyphFonts>().add_systems(
            PostUpdate,
            (
                refresh_grid_cell_sizes,
                follow_panel_rectangles,
                size_panel_layers,
            )
                .chain(),
        );
        let mut fonts = app.world_mut().resource_mut::<GlyphFonts>();
        fonts.insert_for_test(WIDE, UVec2::new(16, 16));
        fonts.insert_for_test(HALF, UVec2::new(8, 16));
        app
    }

    fn stack_of_wide_cells(app: &mut App) -> Entity {
        app.world_mut()
            .spawn((GridStack, StackCellFont::new(WIDE)))
            .id()
    }

    fn grid_size(app: &App, layer: Entity) -> Option<UVec2> {
        app.world()
            .get::<TerminalGrid>(layer)
            .map(|grid| UVec2::new(grid.width(), grid.height()))
    }

    fn bounds_of(app: &App, layer: Entity) -> Option<CellRectangle> {
        app.world()
            .get::<LayerBounds>(layer)
            .map(LayerBounds::rectangle)
    }

    #[test]
    fn the_grid_size_counts_whole_cells_of_the_layers_own_font_over_the_stack_area() {
        let rectangle = CellRectangle::new(3, 2, 5, 3);
        let unit = UVec2::new(16, 16);
        assert_eq!(
            panel_grid_size(unit, UVec2::new(16, 16), rectangle),
            UVec2::new(5, 3)
        );
        assert_eq!(
            panel_grid_size(unit, UVec2::new(8, 16), rectangle),
            UVec2::new(10, 3)
        );
        assert_eq!(
            panel_grid_size(unit, UVec2::new(16, 8), rectangle),
            UVec2::new(5, 6)
        );
        assert_eq!(
            panel_grid_size(UVec2::new(8, 16), UVec2::new(16, 16), rectangle),
            UVec2::new(2, 3)
        );
        assert_eq!(
            panel_grid_size(unit, unit, CellRectangle::new(0, 0, 0, 4)),
            UVec2::new(0, 4)
        );
        assert_eq!(
            panel_grid_size(UVec2::MAX, UVec2::splat(16), CellRectangle::new(0, 0, 2, 2)),
            UVec2::splat(u32::MAX / 16)
        );
    }

    #[test]
    fn a_panel_sizes_and_places_a_layer_that_has_only_a_panel() {
        let mut app = test_app();
        let stack = stack_of_wide_cells(&mut app);
        let layer = app
            .world_mut()
            .spawn((Panel::new(CellRectangle::new(2, 1, 5, 3)), ChildOf(stack)))
            .id();
        app.update();
        assert_eq!(grid_size(&app, layer), Some(UVec2::new(5, 3)));
        assert_eq!(app.world().get::<GridFont>(layer), Some(&WIDE));
        let bounds = app.world().get::<LayerBounds>(layer).expect("bounds exist");
        assert_eq!(bounds.rectangle(), CellRectangle::new(2, 1, 5, 3));
        // The layer sits at the rectangle's corner, in the stack's 16 by 16 pixels.
        assert_eq!(
            bounds_offset_pixels(bounds, UVec2::new(16, 16)),
            Vec2::new(32.0, 16.0)
        );
    }

    #[test]
    fn a_layer_with_a_narrower_font_gets_more_columns_over_the_same_area() {
        let mut app = test_app();
        let stack = stack_of_wide_cells(&mut app);
        let rectangle = CellRectangle::new(0, 0, 5, 3);
        let wide = app
            .world_mut()
            .spawn((Panel::new(rectangle), ChildOf(stack)))
            .id();
        let text = app
            .world_mut()
            .spawn((Panel::new(rectangle), HALF, ChildOf(stack)))
            .id();
        app.update();
        assert_eq!(grid_size(&app, wide), Some(UVec2::new(5, 3)));
        assert_eq!(grid_size(&app, text), Some(UVec2::new(10, 3)));
        assert_eq!(app.world().get::<GridFont>(text), Some(&HALF));
    }

    #[test]
    fn changing_the_rectangle_sizes_and_places_the_layer_again() {
        let mut app = test_app();
        let stack = stack_of_wide_cells(&mut app);
        let layer = app
            .world_mut()
            .spawn((Panel::new(CellRectangle::new(0, 0, 4, 2)), ChildOf(stack)))
            .id();
        app.update();
        if let Some(mut panel) = app.world_mut().get_mut::<Panel>(layer) {
            panel.set_rectangle(CellRectangle::new(6, 3, 2, 5));
        }
        app.update();
        assert_eq!(grid_size(&app, layer), Some(UVec2::new(2, 5)));
        assert_eq!(bounds_of(&app, layer), Some(CellRectangle::new(6, 3, 2, 5)));
    }

    #[test]
    fn a_panel_wins_over_bounds_set_by_hand() {
        let mut app = test_app();
        let stack = stack_of_wide_cells(&mut app);
        let layer = app
            .world_mut()
            .spawn((
                Panel::new(CellRectangle::new(1, 1, 2, 2)),
                LayerBounds::cells(9, 9, 9, 9),
                ChildOf(stack),
            ))
            .id();
        app.update();
        assert_eq!(bounds_of(&app, layer), Some(CellRectangle::new(1, 1, 2, 2)));
    }

    #[test]
    fn a_layer_waits_for_a_font_that_is_still_loading() {
        let mut app = test_app();
        let pending = GridFont::named_static("pending panel font");
        app.world_mut()
            .resource_mut::<GlyphFonts>()
            .mark_pending_for_test(pending.clone());
        let stack = app
            .world_mut()
            .spawn((GridStack, StackCellFont::new(pending.clone())))
            .id();
        let layer = app
            .world_mut()
            .spawn((Panel::new(CellRectangle::new(0, 0, 4, 2)), ChildOf(stack)))
            .id();
        app.update();
        assert_eq!(grid_size(&app, layer), Some(UVec2::ZERO));
        app.world_mut()
            .resource_mut::<GlyphFonts>()
            .insert_for_test(pending, UVec2::new(8, 8));
        app.update();
        assert_eq!(grid_size(&app, layer), Some(UVec2::new(4, 2)));
    }

    #[test]
    fn a_panel_on_a_layer_with_a_stack_free_font_counts_its_own_cells() {
        let mut app = test_app();
        let layer = app
            .world_mut()
            .spawn((Panel::new(CellRectangle::new(0, 0, 3, 2)), HALF))
            .id();
        app.update();
        // Outside a stack the unit is the layer's own cell size.
        assert_eq!(grid_size(&app, layer), Some(UVec2::new(3, 2)));
    }

    #[test]
    fn a_frame_insets_the_content_area_by_one_cell() {
        let area = CellRectangle::new(0, 0, 10, 5);
        let plain = Panel::new(area);
        assert_eq!(plain.frame(), None);
        assert_eq!(content_area(Some(&plain), area), area);
        assert_eq!(content_area(None, area), area);
        assert_eq!(plain.content_area(area), area);
        let with_frame = plain.with_frame(LineStyle::Single);
        assert_eq!(with_frame.content_area(area), area.inset(1));
        let painted = with_frame.with_frame_paint(CellPaint::foreground(Color::BLACK));
        assert_eq!(painted.frame_paint(), CellPaint::foreground(Color::BLACK));
        assert_eq!(plain.frame_paint(), CellPaint::default());
        let mut framed = plain.with_frame(LineStyle::Double);
        assert_eq!(framed.frame(), Some(LineStyle::Double));
        assert_eq!(
            content_area(Some(&framed), area),
            CellRectangle::new(1, 1, 8, 3)
        );
        framed.set_frame(None);
        assert_eq!(framed, plain);
        let tiny = Panel::new(CellRectangle::new(0, 0, 2, 1)).with_frame(LineStyle::Single);
        let inner = content_area(Some(&tiny), CellRectangle::new(0, 0, 2, 1));
        assert_eq!(inner.size(), UVec2::ZERO);
    }

    fn framed_panel_app(extra: impl Bundle) -> (App, Entity) {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, HeadlessTerminalPlugin));
        let terminal = app
            .world_mut()
            .spawn(Terminal::new(UVec2::new(20, 10), WIDE))
            .id();
        let layer = app
            .world_mut()
            .spawn((
                Panel::new(CellRectangle::new(0, 0, 6, 4)).with_frame(LineStyle::Single),
                extra,
                ChildOf(terminal),
            ))
            .id();
        for _ in 0..4 {
            app.update();
        }
        (app, layer)
    }

    fn glyph_at(app: &App, layer: Entity, x: i32, y: i32) -> Option<char> {
        app.world()
            .get::<TerminalGrid>(layer)
            .and_then(|grid| grid.get(IVec2::new(x, y)))
            .map(Cell::glyph)
    }

    fn draw_stats(app: &mut App) {
        app.world_mut()
            .run_system_once(|mut writers: Query<GridWriter, With<Panel>>| {
                for mut writer in &mut writers {
                    writer.clear(Cell::BLANK);
                    writer.write_text(IVec2::new(1, 1), "HP", CellPaint::default());
                }
            })
            .expect("the drawing system runs");
    }

    #[test]
    fn the_frame_survives_clearing_and_drawing_on_a_panel_with_a_grid_writer() {
        let (mut app, layer) = framed_panel_app(());
        assert_eq!(glyph_at(&app, layer, 0, 0), Some('┌'));
        draw_stats(&mut app);
        assert_eq!(glyph_at(&app, layer, 0, 0), Some(' '));
        app.update();
        assert_eq!(glyph_at(&app, layer, 0, 0), Some('┌'));
        assert_eq!(glyph_at(&app, layer, 5, 3), Some('┘'));
        assert_eq!(glyph_at(&app, layer, 3, 0), Some('─'));
        assert_eq!(glyph_at(&app, layer, 0, 2), Some('│'));
        assert_eq!(glyph_at(&app, layer, 1, 1), Some('H'));
    }

    #[test]
    fn the_frame_wins_over_content_written_on_the_edge() {
        let (mut app, layer) = framed_panel_app(());
        app.world_mut()
            .run_system_once(|mut writers: Query<GridWriter, With<Panel>>| {
                for mut writer in &mut writers {
                    writer.set(IVec2::new(2, 0), Cell::new('x', Color::WHITE, Color::BLACK));
                }
            })
            .expect("the drawing system runs");
        app.update();
        assert_eq!(glyph_at(&app, layer, 2, 0), Some('─'));
    }

    #[test]
    fn a_frame_that_is_already_drawn_marks_no_cell_for_redraw() {
        let (mut app, layer) = framed_panel_app(());
        app.world_mut()
            .get_mut::<DirtyCells>(layer)
            .expect("the layer has dirty cells")
            .bypass_change_detection()
            .mark_clean();
        // Flag the grid as changed without editing a cell: the frame system runs and finds the
        // frame in place.
        app.world_mut()
            .get_mut::<TerminalGrid>(layer)
            .expect("the layer has a grid")
            .set_changed();
        app.update();
        let dirty_cells = app
            .world()
            .get::<DirtyCells>(layer)
            .expect("the layer has dirty cells");
        assert_eq!(dirty_cells.changed_indices(), Some([].as_slice()));
    }

    #[test]
    fn a_framed_map_view_layer_gets_no_frame() {
        let (app, layer) = framed_panel_app(MapView::default());
        assert_ne!(glyph_at(&app, layer, 0, 0), Some('┌'));
    }

    #[test]
    fn a_frame_over_a_wide_character_on_the_edge_leaves_no_half_behind() {
        use crate::terminal::WideCharacters;

        let canvas =
            GridCanvas::new(0, 0, Cell::BLANK).with_wide_characters(WideCharacters::TwoCells);
        let (mut app, layer) = framed_panel_app(TerminalGrid::from(canvas));
        app.world_mut()
            .run_system_once(|mut writers: Query<GridWriter, With<Panel>>| {
                for mut writer in &mut writers {
                    // A wide character in columns 4 and 5; column 5 is the right frame edge.
                    writer.set(
                        IVec2::new(4, 1),
                        Cell::new('中', Color::WHITE, Color::BLACK),
                    );
                }
            })
            .expect("the drawing system runs");
        app.update();
        assert_eq!(glyph_at(&app, layer, 5, 1), Some('│'));
        let grid = app.world().get::<TerminalGrid>(layer).expect("a grid");
        let lead = grid.get(IVec2::new(4, 1)).expect("the cell exists");
        assert_ne!(lead.glyph(), '中');
        assert_eq!(lead.width(), CellWidth::Single);
        let edge = grid.get(IVec2::new(5, 1)).expect("the cell exists");
        assert_eq!(edge.width(), CellWidth::Single);
    }

    fn panel_with_blank_app(blank: Cell) -> (App, Entity) {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, HeadlessTerminalPlugin));
        let terminal = app
            .world_mut()
            .spawn(Terminal::new(UVec2::new(20, 10), WIDE))
            .id();
        let layer = app
            .world_mut()
            .spawn((
                Panel::new(CellRectangle::new(0, 0, 4, 3)).with_blank(blank),
                ChildOf(terminal),
            ))
            .id();
        for _ in 0..4 {
            app.update();
        }
        (app, layer)
    }

    #[test]
    fn a_transparent_blank_starts_transparent_and_fills_new_cells_when_the_panel_grows() {
        let (mut app, layer) = panel_with_blank_app(Cell::TRANSPARENT);
        let cell_at = |app: &App, x: i32, y: i32| {
            app.world()
                .get::<TerminalGrid>(layer)
                .and_then(|grid| grid.get(IVec2::new(x, y)))
                .copied()
        };
        assert_eq!(cell_at(&app, 0, 0), Some(Cell::TRANSPARENT));
        assert_eq!(cell_at(&app, 3, 2), Some(Cell::TRANSPARENT));
        app.world_mut()
            .get_mut::<Panel>(layer)
            .expect("the layer has a panel")
            .set_rectangle(CellRectangle::new(0, 0, 8, 5));
        app.update();
        assert_eq!(cell_at(&app, 7, 4), Some(Cell::TRANSPARENT));
        let default_panel = Panel::new(CellRectangle::new(0, 0, 1, 1));
        assert_eq!(default_panel.blank(), Cell::BLANK);
    }

    #[test]
    fn a_map_layer_grows_with_the_blank_of_its_map_view_and_ignores_a_different_panel_blank() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, HeadlessTerminalPlugin));
        let terminal = app
            .world_mut()
            .spawn(Terminal::new(UVec2::new(20, 10), WIDE))
            .id();
        let layer = app
            .world_mut()
            .spawn((
                // The panel's own blank differs from the view's: it is ignored with one warning.
                Panel::new(CellRectangle::new(0, 0, 4, 3)).with_blank(Cell::new(
                    'x',
                    Color::WHITE,
                    Color::BLACK,
                )),
                MapView::default().with_blank(Cell::TRANSPARENT),
                ChildOf(terminal),
            ))
            .id();
        for _ in 0..4 {
            app.update();
        }
        let grid = app.world().get::<TerminalGrid>(layer).expect("a grid");
        assert_eq!(grid.get(IVec2::new(0, 0)), Some(&Cell::TRANSPARENT));
        app.world_mut()
            .get_mut::<Panel>(layer)
            .expect("the layer has a panel")
            .set_rectangle(CellRectangle::new(0, 0, 8, 5));
        app.update();
        let grid = app.world().get::<TerminalGrid>(layer).expect("a grid");
        assert_eq!(grid.get(IVec2::new(9, 6)), Some(&Cell::TRANSPARENT));
    }

    #[test]
    fn a_grown_framed_panel_blanks_the_old_frame_cells_that_are_now_inside() {
        let (mut app, layer) = framed_panel_app(());
        assert_eq!(glyph_at(&app, layer, 5, 1), Some('│'));
        app.world_mut()
            .get_mut::<Panel>(layer)
            .expect("the layer has a panel")
            .set_rectangle(CellRectangle::new(0, 0, 8, 5));
        app.update();
        app.update();
        assert_eq!(glyph_at(&app, layer, 5, 1), Some(' '));
        assert_eq!(glyph_at(&app, layer, 3, 3), Some(' '));
        assert_eq!(glyph_at(&app, layer, 7, 1), Some('│'));
        assert_eq!(glyph_at(&app, layer, 3, 4), Some('─'));
        assert_eq!(glyph_at(&app, layer, 7, 4), Some('┘'));
    }

    #[test]
    fn removing_a_frame_blanks_the_frame_cells() {
        let (mut app, layer) = framed_panel_app(());
        assert_eq!(glyph_at(&app, layer, 0, 0), Some('┌'));
        app.world_mut()
            .get_mut::<Panel>(layer)
            .expect("the layer has a panel")
            .set_frame(None);
        for _ in 0..3 {
            app.update();
        }
        assert_eq!(glyph_at(&app, layer, 0, 0), Some(' '));
        assert_eq!(glyph_at(&app, layer, 3, 0), Some(' '));
        assert_eq!(glyph_at(&app, layer, 5, 3), Some(' '));
        assert_eq!(glyph_at(&app, layer, 0, 2), Some(' '));
    }

    #[test]
    fn the_default_panel_is_empty_at_the_corner() {
        assert_eq!(Panel::default().rectangle(), CellRectangle::new(0, 0, 0, 0));
    }

    #[test]
    fn the_panel_reports_and_replaces_its_rectangle() {
        let mut panel = Panel::new(CellRectangle::new(1, 2, 3, 4));
        assert_eq!(panel.rectangle(), CellRectangle::new(1, 2, 3, 4));
        panel.set_rectangle(CellRectangle::new(0, 0, 1, 1));
        assert_eq!(panel, Panel::new(CellRectangle::new(0, 0, 1, 1)));
    }
}
