//! The terminal grid feature: every module of the library lives here, and the crate root
//! re-exports the public names flat. The caller-facing guide is the crate documentation in
//! `lib.rs`; callers write `use asciibevy::prelude::*;` for the common names.

mod atlas;
mod atlas_upload;
mod camera_framing;
mod cell_data;
mod cell_effects;
mod cell_layout;
mod cell_pointer;
mod cell_style;
mod character_list;
mod color;
mod css_color_names;
mod dot_glyphs;
mod draw;
mod effects;
mod follow_target;
mod font;
mod font_atlas;
mod glyph_art;
mod glyph_generator;
mod glyph_index;
mod glyph_sheet;
mod grid;
mod grid_glyph;
mod grid_glyph_effects;
mod grid_material;
mod growing_atlas;
mod highlight;
mod hyphenation;
mod layer_bounds;
mod layer_placement;
mod layers;
mod line;
mod map_view;
mod paged_text;
mod paint;
mod panel;
mod panel_placement;
mod picking;
mod pixel_fit;
mod shadow;
mod shape;
mod stack;
mod subcell;
#[expect(
    clippy::module_inception,
    reason = "the file is named after the Terminal type it holds"
)]
mod terminal;
mod text_layout;
mod text_markup;
mod text_overlay;
mod text_paint;
mod true_type_font;
mod tween;
mod typewriter;
mod window_fit;
mod wrapped_text;

use crate::save_support::SaveStateAppExt;
use bevy::{
    app::MainScheduleOrder, asset::AssetEventSystems, ecs::schedule::ScheduleLabel, prelude::*,
};

pub use camera_framing::{MapAlignment, MapFraming, snap_to_pixels};
pub use cell_effects::{
    CellEffect, CellEffectParseError, CellEffectRegistry, CellEffectZone, CellEffectZoneWriter,
    CellEffectZoneWriterItem, CellEffects, EffectContext, EffectParameters, EffectSpecification,
    ParameterKind, ParameterSpecification, ParameterValue, ZoneShape,
};
pub use cell_layout::{GridCellSize, PlacedAtCell, StackCellFont, StackCellUnits};
pub use cell_pointer::{
    CellClicked, CellDragCancelled, CellDragEnd, CellPressed, CellReleased, CellScrolled,
    HoveredCell,
};
pub use cell_style::{CellEffectId, CellStyle, CellWidth, WideCharacters};
pub use color::{
    CellColorPart, ColorPalette, GradientDirection, OklabGradient, PerceptualMix,
    oklch_in_srgb_gamut,
};
pub use draw::{BarDirection, CellRectangle, DrawTarget, HasWideCharacters, LineStyle};
pub use effects::{ColorEffect, LayerEffect, ScreenEffect};
pub use follow_target::{FollowTarget, MapPosition};
pub use font::{
    FontLoadError, FontLookupError, FontSettled, FontStatus, GlyphAtlasSettings, GlyphFontRegistry,
    GlyphFontRegistryError, GlyphFonts, GridFont, LoadedFont, fonts_settled,
};
pub use glyph_art::{GlyphArt, GlyphArtAnchor, GlyphArtFit, GlyphArtSystems};
pub use glyph_generator::{GlyphGenerator, GlyphPixels};
pub use glyph_index::GlyphsOnCells;
pub use glyph_sheet::{
    CharacterOrder, DotShape, GlyphColors, GlyphSheetAppExt, GlyphSheetLayout, GlyphSheetSource,
};
pub(crate) use grid::DirtyCells;
pub use grid::MAXIMUM_GRID_CELLS;
pub use grid::{Cell, GlyphTint, GridCanvas, GridError, GridWriter, GridWriterItem, TerminalGrid};
pub use grid_glyph::{GridCell, GridGlyph, GridSlide, GridSlideFinished};
pub use grid_glyph_effects::{
    DespawnWhenDone, GridBounce, GridBump, GridEffectFinished, GridEffectKind, GridFade, GridFlash,
    GridPop, GridShake, GridSpin,
};
pub use highlight::HighlightLayer;
pub use hyphenation::{HyphenationError, Hyphenator, Hyphenators};
pub use layer_bounds::{InPanel, LayerBounds, StackPanels};
pub use layer_placement::{LayerPlacement, ParallaxCamera};
pub use layers::LayerOffset;
pub use line::{DistanceMeasure, LineSteps, line_cells};
pub use map_view::{
    CameraSplit, MapView, MapViewWriter, MapViewWriterItem, PendingFill, PendingFills,
    split_camera_position,
};
pub use paged_text::{PagedText, PagedTextSystems};
pub use paint::CellPaint;
pub use panel::{GridDrawSystems, Panel, PanelSystems};
pub use panel_placement::PanelPlacement;
pub use picking::{
    GridPointer, LayerHit, OverlayLayer, PickEmptyCells, cell_at_layer_point,
    layer_point_from_world,
};
pub use pixel_fit::{WholeScaleFit, first_fitting_font, largest_whole_scale};
pub use shadow::{
    CellSizeMismatch, DropShadowCorners, DropShadowLayer, DropShadowSides, DropShadowStyle,
    DropShadowWriter, DropShadowWriterItem,
};
pub use shape::{
    CellSet, CellSetTooLarge, CellShape, CenteredShape, FittedShape, ShapeCells, ShapeFill,
    shape_cells,
};
pub use stack::{
    GridStack, GridStackCommands, LAYER_DEPTH_STEP, LayerPosition, StackError, StackLayers,
};
pub use subcell::{SubCellCanvas, SubCellGrid, SubCellMode};
pub use terminal::Terminal;
pub use text_layout::{
    BreakMode, DEFAULT_ELLIPSIS, TextAlignment, TextLine, TextScroll, WrapAffinity, WrapLayout,
    WrapRules, WrappedLine,
};
pub use text_markup::{MarkupProblem, MarkupProblemKind, StyledText, StyledTextParser, TextStyles};
pub use text_overlay::TextOverlay;
pub use text_paint::{
    GradientSpan, TextForeground, TextHighlight, TextPaint, TextPaintError, TypewriterReveal,
};
pub use true_type_font::{TrueTypeEdges, TrueTypeError, TrueTypeGlyphGenerator, TrueTypeSettings};
pub use tween::{
    ColorTrack, DEFAULT_SPRING_SETTLE_TOLERANCE, DampedSpring, FloatTrack, MAXIMUM_STAGGERED_ITEMS,
    SequenceBuilder, SoftLimit, SpringTrack, StaggeredTrack, Timeline, Tween, TweenClock,
    TweenError, TweenSequence,
};
pub use typewriter::{TypewriterFinished, TypewriterRun, TypewriterSystems};
pub use window_fit::{FitToWindow, GridFitted};
pub use wrapped_text::{TextSource, WrappedText, WrappedTextSystems};

/// Items that this repository's drive checks and its atlas stress demo read. The crate root
/// re-exports them in the hidden `dev` module only.
pub(crate) mod dev_support {
    #[cfg(feature = "input_driver")]
    pub use super::atlas_upload::{RenderedAtlasState, RenderedAtlasStates, TextureSize};
    #[cfg(feature = "input_driver")]
    pub use super::cell_effects::{CellEffectZoneData, drawn_cells};
    pub use super::font_atlas::{FontAtlas, FontAtlases};
}

/// A startup schedule that runs once, before every other startup schedule and before the first
/// state transition. The built-in fonts and generated fonts are ready here, so grids spawned in
/// `OnEnter` of the initial state, or in any startup schedule, find them. Fonts with files (sheets,
/// layouts, TrueType) start loading here and are ready a few frames later; grids that use them
/// draw nothing until then and appear on their own. See [`GlyphFonts::status`].
#[derive(ScheduleLabel, Debug, Clone, PartialEq, Eq, Hash)]
pub struct TerminalStartup;

/// Ordering labels for the terminal's own work: the startup font loading in [`TerminalStartup`]
/// and the per-frame copy of cells to the screen in `PostUpdate`.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub enum TerminalSystems {
    /// Loads the built-in and generated fonts into [`GlyphFonts`] and starts the loads of the
    /// fonts with files.
    LoadFonts,
    /// Copies the cells that changed this frame to what is drawn, in `PostUpdate`. It runs after
    /// [`PanelSystems::Sizing`], so a panel that was resized this frame draws too.
    ///
    /// Cells written in `Update` (or any earlier schedule) show in the same frame, with no ordering
    /// to add: `app.add_systems(Update, draw_stats_panel);` is enough. A system that writes cells
    /// in `PostUpdate` runs `.before(TerminalSystems::SyncGrids)`, or its cells show a frame
    /// late:
    ///
    /// ```ignore
    /// app.add_systems(
    ///     PostUpdate,
    ///     draw_into_panel
    ///         .after(PanelSystems::Sizing)
    ///         .before(TerminalSystems::SyncGrids),
    /// );
    /// ```
    SyncGrids,
}

/// Everything the terminal does without a window, a renderer, or an asset server, shared by
/// [`TerminalPlugin`] and [`HeadlessTerminalPlugin`] so the two cannot drift apart.
fn add_headless_parts(app: &mut App) {
    // Bevy runs the initial state transition before PreStartup, so only the front of the
    // startup order is early enough, whichever plugin was added first.
    app.init_schedule(TerminalStartup);
    app.world_mut()
        .resource_mut::<MainScheduleOrder>()
        .startup_labels
        .insert(0, TerminalStartup.intern());
    app.init_resource::<GlyphFonts>()
        .init_resource::<font_atlas::FontAtlases>()
        .init_resource::<font::GlyphAtlasSettings>()
        .init_resource::<font::AtlasPlan>()
        .init_resource::<font::FontLoadQueue>()
        .add_message::<FontSettled>()
        .init_resource::<glyph_sheet::GlyphSheetRegistrations>()
        .init_resource::<glyph_generator::GeneratedFontRegistrations>()
        .init_resource::<TextStyles>()
        // GridPointer reads it to skip see-through layers, with or without drawing.
        .init_resource::<ScreenEffect>()
        .register_saved_component::<TerminalGrid>()
        .register_rebuilt_component::<DirtyCells>()
        .register_saved_component::<GridFont>()
        .register_saved_component::<GridStack>()
        .register_saved_component::<Transform>()
        .register_saved_component::<Visibility>()
        .register_rebuilt_component::<InheritedVisibility>()
        .register_rebuilt_component::<ViewVisibility>()
        .register_rebuilt_component::<layers::GridDrawing>()
        .register_rebuilt_component::<layers::CellDataImage>()
        .register_rebuilt_component::<layers::DrawnDepth>()
        .register_rebuilt_component::<Mesh2d>()
        .register_rebuilt_component::<MeshMaterial2d<grid_material::GridMaterial>>()
        .add_systems(
            TerminalStartup,
            font::load_glyph_fonts.in_set(TerminalSystems::LoadFonts),
        )
        .add_systems(
            Update,
            font::announce_settled_fonts
                .after(font::finish_font_loads)
                .run_if(font::fonts_await_announcement),
        );
    app.configure_sets(
        PostUpdate,
        TerminalSystems::SyncGrids
            .after(PanelSystems::Sizing)
            // Drawings the sync rebuilds are spawned through commands, and they must get their
            // visibility this frame, or a resized grid blinks out for one frame.
            .before(bevy::camera::visibility::VisibilitySystems::VisibilityPropagate)
            .before(AssetEventSystems),
    );
    stack::add_stack_systems(app);
    layer_placement::add_layer_placement_systems(app);
    layer_bounds::add_layer_bounds_systems(app);
    panel::add_panel_systems(app);
    panel_placement::add_panel_placement_systems(app);
    highlight::add_highlight_systems(app);
    cell_layout::add_cell_layout_systems(app);
    picking::add_picking_systems(app);
    cell_effects::add_cell_effect_systems(app);
    grid_glyph::add_grid_glyph_logic(app);
    wrapped_text::add_wrapped_text_systems(app);
    paged_text::add_paged_text_systems(app);
    typewriter::add_typewriter_systems(app);
    map_view::add_map_view_support(app);
    follow_target::add_follow_target_systems(app);
    shadow::add_shadow_systems(app);
    window_fit::add_window_fit_systems(app);
    terminal::add_terminal_support(app);
}

/// Registers the terminal grid types, loads the fonts, and draws grids.
///
/// It needs the asset server and the renderer, so add it with `DefaultPlugins`. For tests and
/// tools that run without a window, add [`HeadlessTerminalPlugin`] with `MinimalPlugins` instead.
///
/// # Panics
/// Panics when the app has no `AssetServer` (add `AssetPlugin`, which `DefaultPlugins` includes),
/// or when [`HeadlessTerminalPlugin`] was added already.
pub struct TerminalPlugin;

impl Plugin for TerminalPlugin {
    fn build(&self, app: &mut App) {
        assert!(
            !app.is_plugin_added::<HeadlessTerminalPlugin>(),
            "add either TerminalPlugin or HeadlessTerminalPlugin, not both"
        );
        assert!(
            app.world().contains_resource::<AssetServer>(),
            "TerminalPlugin needs AssetPlugin (part of DefaultPlugins). For tests without a \
             window, add HeadlessTerminalPlugin with MinimalPlugins instead."
        );
        add_headless_parts(app);
        app.init_asset::<font::FontFile>()
            .init_asset_loader::<font::FontFileLoader>()
            .add_plugins((
                grid_material::GridMaterialPlugin,
                atlas_upload::GlyphUploadPlugin,
                grid_glyph::GridGlyphPlugin,
            ))
            .add_observer(layers::queue_drawing_rebuild)
            .add_systems(
                TerminalStartup,
                font::start_font_loads
                    .after(font::load_glyph_fonts)
                    .in_set(TerminalSystems::LoadFonts),
            )
            .add_systems(
                Update,
                (font::start_font_loads, font::finish_font_loads)
                    .chain()
                    .run_if(font::fonts_are_loading),
            )
            .add_systems(
                PostUpdate,
                (
                    layers::refresh_moved_drawing_depths::<grid_material::GridMaterial>,
                    layers::refresh_moved_drawing_depths::<grid_glyph::GridGlyphMaterial>,
                )
                    .after(bevy::transform::TransformSystems::Propagate)
                    .before(AssetEventSystems),
            );
        layers::add_grid_sync_systems(app);
        layer_bounds::add_clip_uniform_systems(app);
        cell_effects::add_cell_effect_drawing_systems(app);
        effects::add_effect_systems(app);
        glyph_art::add_glyph_art_systems(app);
        app
            // After every system that adds glyphs to the atlases (the grid sync, glyph drawings,
            // and cell effects order themselves before this), and before the asset events the
            // renderer extracts are sent.
            .add_systems(
                PostUpdate,
                font_atlas::resize_grown_atlases
                    .run_if(font_atlas::any_atlas_grew)
                    .after(TerminalSystems::SyncGrids)
                    .before(AssetEventSystems),
            );
    }
}

/// The terminal without a window, a renderer, or an asset server, for unit tests of game logic
/// and of widgets built on the terminal.
///
/// Add it with `MinimalPlugins` instead of [`TerminalPlugin`]. It runs everything that works on
/// the cells and the layout: the font table, stack placement, cell sizes, panels and their
/// bounds, highlights, drop shadows, wrapped, paged, and typewriter text, map views, the clocks
/// and lifetimes of cell effect zones, glyph slides (a `GridSlide` moves the `GridCell` and ends
/// with `GridSlideFinished`), and glyph effects (pop, flash, fade, and the others run their
/// clocks, send `GridEffectFinished`, and despawn glyphs that asked to). The built-in fonts and
/// generated fonts load in the first update. The cell pointer observers answer `Pointer` events that a test triggers itself,
/// but nothing turns mouse or touch input into them.
///
/// It leaves out everything that draws: grids keep their cells but never draw, cell effects
/// never change how cells look, glyphs are never drawn (so effects change no quad), glyph art and
/// screen effects do nothing, and the files of fonts
/// (glyph sheets and TrueType) never load, so those fonts stay pending. Use a built-in font or a
/// generated font in headless tests.
///
/// It adds an empty `Assets<Image>` for the fonts when the app has none, so an app that also
/// wants `ImagePlugin` adds it before this plugin.
///
/// ```rust
/// use asciibevy::prelude::*;
/// use bevy::prelude::*;
///
/// let mut app = App::new();
/// app.add_plugins((MinimalPlugins, HeadlessTerminalPlugin));
/// app.world_mut()
///     .spawn(Terminal::new(UVec2::new(20, 5), GridFont::SAIKSISTT_8X16));
/// app.update();
/// ```
///
/// # Panics
/// Panics when [`TerminalPlugin`] was added already.
pub struct HeadlessTerminalPlugin;

impl Plugin for HeadlessTerminalPlugin {
    fn build(&self, app: &mut App) {
        assert!(
            !app.is_plugin_added::<TerminalPlugin>(),
            "add either TerminalPlugin or HeadlessTerminalPlugin, not both"
        );
        // The fonts are packed into images at load, and `MinimalPlugins` has no `ImagePlugin`.
        app.init_resource::<Assets<Image>>();
        add_headless_parts(app);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_headless_plugin_places_cells_and_wraps_text_without_a_window() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, HeadlessTerminalPlugin));
        let terminal = app
            .world_mut()
            .spawn((
                Terminal::new(UVec2::new(20, 5), GridFont::SAIKSISTT_8X16),
                WrappedText::new("hello world"),
            ))
            .id();
        // A running zone makes every effect system run, so a system that needs drawing
        // resources fails here instead of in a caller's test.
        app.world_mut().spawn((
            CellEffectZone::new(CellRectangle::new(0, 0, 5, 1), [CellEffect::blink(0.5)]),
            ChildOf(terminal),
        ));
        for _ in 0..3 {
            app.update();
        }
        let cell_size = app
            .world()
            .resource::<GlyphFonts>()
            .cell_size(&GridFont::SAIKSISTT_8X16)
            .unwrap();
        assert_eq!(cell_size, UVec2::new(8, 16));
        let grid = app.world().get::<TerminalGrid>(terminal).unwrap();
        let first_row: String = (0..5)
            .map(|x| grid.get(IVec2::new(x, 0)).unwrap().glyph())
            .collect();
        assert_eq!(first_row, "hello");
        let placed = app.world().get::<GridCellSize>(terminal).unwrap();
        assert_eq!(placed.get(), Some(UVec2::new(8, 16)));
    }

    #[test]
    fn a_system_using_grid_pointer_runs_without_a_window() {
        fn read_pointer(pointer: GridPointer) {
            let _ = pointer;
        }
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, HeadlessTerminalPlugin))
            .add_systems(Update, read_pointer);
        app.update();
    }

    #[test]
    #[should_panic(expected = "TerminalPlugin needs AssetPlugin")]
    fn the_terminal_plugin_without_an_asset_server_panics_with_advice() {
        let mut app = App::new();
        app.add_plugins(TerminalPlugin);
    }

    #[test]
    #[should_panic(expected = "not both")]
    fn adding_both_plugins_panics() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, HeadlessTerminalPlugin));
        app.add_plugins(TerminalPlugin);
    }
}
