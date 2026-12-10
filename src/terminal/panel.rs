//! Panels: a stack layer that is sized to a rectangle of stack cells, placed there, and clipped.
//!
//! A [`Panel`] is the one-component way to say "this layer is this window of the stack". It builds
//! on [`LayerBounds`] (which places and clips) and adds the sizing, so a layer needs no hand-built
//! grid.

use bevy::{
    ecs::{entity::EntityHashSet, reflect::ReflectComponent},
    prelude::*,
};
use bevy_save_state::SaveStateAppExt;

use super::{
    Cell, CellPaint, CellRectangle, DirtyCells, DrawTarget, FontStatus, GlyphFonts, GridCanvas,
    GridFont, LayerBounds, LineStyle, StackCellFont, TerminalGrid,
    cell_layout::StackCellUnits,
    font::LoadedFont,
    stack::{cells_for_pixel_size, place_stack_layers},
};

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
    /// Panel layers follow their rectangles and their grids are sized to cover them.
    Sizing,
}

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
        }
    }

    /// This panel with a frame of `style` on the edge cells of its layer.
    ///
    /// Content that draws itself on the layer ([`WrappedText`](super::WrappedText),
    /// [`PagedText`](super::PagedText), [`TypewriterRun`](super::TypewriterRun), and
    /// [`GlyphArt`](super::GlyphArt)) uses only the cells inside the frame: the layer's area
    /// inset by 1, so wrap width, page height, and art fit follow the inner size. Your own
    /// [`GridWriter`](super::GridWriter) calls on the layer see the whole layer; take the inner
    /// cells from [`content_area`](Self::content_area).
    ///
    /// The library draws the frame last, every time the content redraws and whenever the panel is
    /// resized, so it wins over anything you drew on the edge cells. By default the frame keeps the
    /// colors of the cells under it (white glyphs, no background); set colors with
    /// [`with_frame_paint`](Self::with_frame_paint). A panel without a frame behaves as it always
    /// has.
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
/// box. Call it last in every redraw of self-drawing content.
pub(super) fn draw_panel_frame(panel: Option<&Panel>, target: &mut impl DrawTarget) {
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
) {
    warned.retain(|&layer| layers.contains(layer));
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
        if size.x != grid.width() || size.y != grid.height() {
            grid.resize_shifted(size.x, size.y, IVec2::ZERO, Cell::default());
            dirty_cells.mark_all();
            if let Some(pending) = pending.as_mut() {
                pending.mark_all();
            }
        }
    }
}

/// Saves [`Panel`] with savestates and registers the systems that follow and size panels. They run
/// before the stack places its layers, so the bounds are current when the layers are moved. It also
/// puts [`PanelSystems::Placement`] before [`PanelSystems::Bounds`], and that before
/// [`PanelSystems::Sizing`].
pub(super) fn add_panel_systems(app: &mut App) {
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
    use super::*;
    use crate::terminal::{
        GridStack, cell_layout::refresh_grid_cell_sizes, layer_bounds::bounds_offset_pixels,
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
