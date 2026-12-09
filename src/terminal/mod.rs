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
mod font;
mod font_atlas;
mod glyph_art;
mod glyph_generator;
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

use bevy::{
    app::MainScheduleOrder, asset::AssetEventSystems, ecs::schedule::ScheduleLabel, prelude::*,
};
use bevy_save_state::SaveStateAppExt;

pub use camera_framing::{MapAlignment, MapFraming, snap_to_pixels};
pub use cell_effects::{
    CellEffect, CellEffectParseError, CellEffectRegistry, CellEffectZone, CellEffects,
    EffectContext, EffectParameters, EffectSpecification, ParameterKind, ParameterSpecification,
    ParameterValue, ZoneShape,
};
pub use cell_layout::{GridCellSize, PlacedAtCell, StackCellFont, StackCellUnits};
pub use cell_pointer::{
    CellClicked, CellDragCancelled, CellDragEnd, CellPressed, CellScrolled, HoveredCell,
};
pub use cell_style::{CellEffectId, CellStyle, CellWidth, WideCharacters};
pub use color::{
    CellColorPart, ColorPalette, GradientDirection, OklabGradient, PerceptualMix,
    oklch_in_srgb_gamut,
};
pub use draw::{BarDirection, CellRectangle, DrawTarget, HasWideCharacters, LineStyle};
pub use effects::{ColorEffect, LayerEffect, ScreenEffect};
pub use font::{
    FontLoadError, FontLookupError, FontSettled, FontStatus, GlyphAtlasSettings, GlyphFontRegistry,
    GlyphFontRegistryError, GlyphFonts, GridFont, LoadedFont, fonts_settled,
};
pub use glyph_art::{GlyphArt, GlyphArtAnchor, GlyphArtFit, GlyphArtSystems};
pub use glyph_generator::{GlyphGenerator, GlyphPixels};
pub use glyph_sheet::{
    CharacterOrder, DotShape, GlyphColors, GlyphSheetAppExt, GlyphSheetLayout, GlyphSheetSource,
};
pub(crate) use grid::DirtyCells;
pub use grid::{Cell, GlyphTint, GridCanvas, GridError, GridWriter, GridWriterItem, TerminalGrid};
pub use grid_glyph::{GridCell, GridGlyph, GridSlide, GridSlideFinished};
pub use grid_glyph_effects::{
    GridBounce, GridBump, GridEffectFinished, GridEffectKind, GridFade, GridFlash, GridPop,
    GridShake, GridSpin,
};
pub use highlight::HighlightLayer;
pub use hyphenation::{HyphenationError, Hyphenator};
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
pub use panel::{Panel, PanelSystems};
pub use picking::{
    GridPointer, LayerHit, OverlayLayer, PickEmptyCells, cell_at_layer_point,
    layer_point_from_world,
};
pub use pixel_fit::{WholeScaleFit, first_fitting_font, largest_whole_scale};
pub use shadow::{
    CellSizeMismatch, DropShadowCorners, DropShadowLayer, DropShadowSides, DropShadowStyle,
    DropShadowWriter, DropShadowWriterItem,
};
pub use shape::{CellShape, CenteredShape, FittedShape, ShapeCells, ShapeFill, shape_cells};
pub use stack::{
    GridStack, GridStackCommands, LAYER_DEPTH_STEP, LayerPosition, StackError, StackLayers,
};
pub use subcell::{SubCellCanvas, SubCellGrid, SubCellMode};
pub use terminal::Terminal;
pub use text_layout::{
    BreakMode, DEFAULT_ELLIPSIS, TextLine, TextScroll, WrapAffinity, WrapLayout, WrapRules,
    WrappedLine,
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
    use bevy::app::App;

    use super::font::GlyphFonts;

    #[cfg(feature = "input_driver")]
    pub use super::atlas_upload::{RenderedAtlasState, RenderedAtlasStates, TextureSize};
    #[cfg(feature = "input_driver")]
    pub use super::cell_effects::{CellEffectZoneData, drawn_cells};
    pub use super::font_atlas::{FontAtlas, FontAtlases};

    /// Registers the systems that run without a window or a renderer, for tests of code built on
    /// the terminal: stack placement, cell sizes, panels, and wrapped text. It also adds the
    /// resources those systems read.
    pub fn add_headless_terminal_systems(app: &mut App) {
        app.init_resource::<GlyphFonts>();
        super::stack::add_stack_systems(app);
        super::cell_layout::add_cell_layout_systems(app);
        super::panel::add_panel_systems(app);
        super::wrapped_text::add_wrapped_text_systems(app);
    }
}

/// A startup schedule that runs once, before every other startup schedule and before the first
/// state transition. The built-in fonts and generated fonts are ready here, so grids spawned in
/// `OnEnter` of the initial state, or in any startup schedule, find them. Fonts with files (sheets,
/// layouts, TrueType) start loading here and are ready a few frames later; grids that use them
/// draw nothing until then and appear on their own. See [`GlyphFonts::status`].
#[derive(ScheduleLabel, Debug, Clone, PartialEq, Eq, Hash)]
pub struct TerminalStartup;

/// Ordering labels for the terminal's startup work in [`TerminalStartup`].
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub enum TerminalSystems {
    /// Loads the built-in and generated fonts into [`GlyphFonts`] and starts the loads of the
    /// fonts with files.
    LoadFonts,
}

/// Registers the terminal grid types, loads the fonts, and draws grids.
pub struct TerminalPlugin;

impl Plugin for TerminalPlugin {
    fn build(&self, app: &mut App) {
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
            .init_asset::<font::FontFile>()
            .init_asset_loader::<font::FontFileLoader>()
            .init_resource::<glyph_sheet::GlyphSheetRegistrations>()
            .init_resource::<glyph_generator::GeneratedFontRegistrations>()
            .init_resource::<TextStyles>()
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
            .add_plugins((
                grid_material::GridMaterialPlugin,
                atlas_upload::GlyphUploadPlugin,
                grid_glyph::GridGlyphPlugin,
            ))
            .add_observer(layers::queue_drawing_rebuild)
            .add_systems(
                TerminalStartup,
                (font::load_glyph_fonts, font::start_font_loads)
                    .chain()
                    .in_set(TerminalSystems::LoadFonts),
            )
            .add_systems(
                Update,
                (font::start_font_loads, font::finish_font_loads)
                    .chain()
                    .run_if(font::fonts_are_loading)
                    .before(layers::sync_changed_grids),
            )
            .add_systems(
                Update,
                font::announce_settled_fonts
                    .after(font::finish_font_loads)
                    .run_if(font::fonts_await_announcement),
            )
            .add_systems(Update, layers::sync_changed_grids)
            .add_systems(
                PostUpdate,
                (
                    layers::refresh_moved_drawing_depths::<grid_material::GridMaterial>,
                    layers::refresh_moved_drawing_depths::<grid_glyph::GridGlyphMaterial>,
                )
                    .after(bevy::transform::TransformSystems::Propagate)
                    .before(AssetEventSystems),
            );
        stack::add_stack_systems(app);
        layer_placement::add_layer_placement_systems(app);
        layer_bounds::add_layer_bounds_systems(app);
        panel::add_panel_systems(app);
        highlight::add_highlight_systems(app);
        cell_layout::add_cell_layout_systems(app);
        picking::add_picking_systems(app);
        effects::add_effect_systems(app);
        cell_effects::add_cell_effect_systems(app);
        wrapped_text::add_wrapped_text_systems(app);
        paged_text::add_paged_text_systems(app);
        typewriter::add_typewriter_systems(app);
        glyph_art::add_glyph_art_systems(app);
        map_view::add_map_view_support(app);
        shadow::add_shadow_systems(app);
        window_fit::add_window_fit_systems(app);
        terminal::add_terminal_support(app);
        app
            // After every drawing system of the frame (commands from Update are applied by now),
            // and before the asset events the renderer extracts are sent.
            .add_systems(
                PostUpdate,
                font_atlas::resize_grown_atlases
                    .run_if(font_atlas::any_atlas_grew)
                    .before(AssetEventSystems),
            );
    }
}
