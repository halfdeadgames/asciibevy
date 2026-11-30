//! Terminal-style grids of glyphs, drawn with one mesh per grid.
//!
//! Build a grid with [`GridCanvas`], then spawn an entity with `TerminalGrid::from(canvas)` and a
//! [`GridFont`]; the grid brings its own `Transform` and `Visibility`, so add a `Transform` only to
//! move its top-left corner, and the `Saved` marker when savestates should keep it. The plugin
//! gives it one drawing child and keeps it in sync with the cells. The child
//! is a `Mesh2d` painted by a custom material: a cell data texture holds each cell's glyph spot
//! and colors, and a font atlas holds the glyphs, many to each array layer, so fonts fit GPUs with
//! only 256 texture layers and 2048-pixel textures (WebGL2, phones). An atlas starts with only
//! its font's fallback glyph and takes in each glyph the first time a grid draws it; new glyphs
//! reach the GPU as small partial writes. When the atlas grows, the GPU copies the old texture
//! into a bigger one, so growth uploads nothing.
//!
//! A spawned [`TerminalGrid`] is read-only. Edit it with a `Query<GridWriter>`, which records the
//! changed cells in the grid's [`DirtyCells`] so only those cells are rewritten.
//!
//! # Errors
//!
//! Three rules decide how a bad value is handled:
//! - A bad input value is rejected with a `Result` when something is built, such as
//!   [`TypewriterReveal::new`].
//! - A position off the grid is skipped silently, because clipping is a drawing feature: text, boxes,
//!   and shapes may hang over any edge.
//! - A caller that needs to know whether a position was on the grid uses `set_checked` (on
//!   [`DrawTarget`], [`GridCanvas`], [`GridWriter`] items, and map view writers), which returns
//!   [`GridError::OutsideGrid`] for a position off the grid.
//!
//! # Resizing, scrolling, and clearing
//!
//! [`GridCanvas`] and [`GridWriter`] items resize in place with `resize` (the top-left corner
//! stays, new cells get an explicit fill) and `resize_shifted` (old cells also move by an offset).
//! A writer resize marks every cell changed, and the drawing is rebuilt for the new size. A size
//! of 0 is allowed. [`DrawTarget`] adds `clear`, `scroll`, and `scroll_rectangle`; they edit
//! through `get` and `set`, so a writer keeps tracking changed cells. In every shift, a positive
//! `x` moves contents right and a positive `y` moves them down.
//! [`GridStackCommands::resize_layers_in_cells`] resizes all layers of a stack to cover a number of
//! stack cells, and [`GridStackCommands::resize_layers`] does the same for a pixel size, each layer
//! in whole cells of its own font.
//!
//! # Fonts
//!
//! A [`GridFont`] is a name. The four Saiksistt fonts (`GridFont::SAIKSISTT_ALL`) are built in.
//! To add a font, draw a PNG sheet and call
//! `app.register_glyph_sheet(GridFont::named_static("my-font"), GlyphSheetSource::LayoutFile(..))`
//! (see [`GlyphSheetAppExt`]) before the app runs. The RON layout file names the image, the cell
//! size, an optional margin and spacing, and the character order (see [`glyph_sheet::GlyphSheetLayout`]).
//!
//! Characters the sheet lacks are filled in from the Saiksistt font with the closest cell shape,
//! resized to the sheet's cell size, so a sheet can hold only the glyphs it wants to change. A
//! character that no font has draws the layout's fallback glyph.
//!
//! A font can also be drawn by code: implement [`GlyphGenerator`] and call
//! `app.register_generated_font(GridFont::named_static("my-font"), cell_size, generator)`. The
//! generator draws each glyph the first time a grid shows it; characters it declines come from
//! the closest Saiksistt font like a sheet's missing glyphs.
//!
//! A TrueType file is a glyph source too: `app.register_true_type_font(font, "fonts/x/x.ttf",
//! TrueTypeSettings::new(pixel_height))` (see [`TrueTypeSettings`]) draws its outlines at that
//! pixel height into cells sized from the font, on demand, with smooth or hard edges. Characters
//! the file lacks come from Saiksistt as for any generated font.
//!
//! Each font's atlas may use at most [`font::GlyphAtlasSettings::memory_budget_bytes_per_font`]
//! bytes of texture memory; insert that resource before the app runs to change it. When an atlas
//! is full (that budget or the GPU's texture limits), characters it has no room for draw the
//! fallback glyph, and the font logs one warning.
//!
//! # Layer stacks
//!
//! A [`GridStack`] is a parent entity whose children with a [`TerminalGrid`] are layers drawn on
//! top of each other. The order of those children is the draw order, first is the bottom, and
//! children without a grid are skipped. Every layer sits at the stack's top-left corner with its
//! own font and cell size, [`stack::LAYER_DEPTH_STEP`] (1/1024) apart in z, so up to 1024 layers fit in
//! one z unit. Add and rearrange layers with [`GridStackCommands`] on the stack's
//! `EntityCommands`; layers are named by their entity, and a [`LayerPosition`] says where one goes
//! (`Index` counts grid layers only, 0 is the bottom). A bad layer or position gives a
//! [`StackError`] through Bevy's error handler. To hide or show a layer, set its `Visibility`.
//!
//! Spawn a stack with Bevy's `children![]`, each layer holding a [`TerminalGrid`] and a
//! [`GridFont`]. When the stack has `Saved`, its layers get `Saved` too, at the end of the frame
//! they are spawned in, so a savestate taken earlier in that frame misses them. A [`TextOverlay`]
//! builds the words layer for a drawing, in the drawing's cells.
//!
//! # Layer placement
//!
//! A [`LayerPlacement`] on a layer sets its offset (in whole cells, plus a pixel part for
//! sub-cell movement), zoom, rotation (around a pivot), and parallax against a named camera by
//! writing the layer's own `Transform`. Picking and the drive tools follow it. [`LayerOffset`]
//! stays the sub-cell scroll of the drawn cells only.
//!
//! # Laying out in cells
//!
//! Callers give positions in cells and never look cell sizes up. Every [`TerminalGrid`] has a
//! [`GridCellSize`] that the library keeps current from its font. The "stack cells" rule says what
//! a cell is: a layer of a [`GridStack`] counts cells in the stack's unit, which is the cell size
//! of the font in the stack's [`StackCellFont`] or, without one, of the stack's bottom layer (its
//! first grid child, so reordering layers changes the unit in that case). A half-width text layer
//! on top moves with the layer below it; a grid outside a stack counts in its own cell size.
//! [`LayerPlacement::with_offset_in_cells`] uses that rule, [`PlacedAtCell`] puts a grid or stack
//! at a cell of another one, and [`GridStackCommands::resize_layers_in_cells`] sizes a stack in
//! cells (it grows right and down). Negative cells move left or up. Cell layout never touches z:
//! set z yourself for draw order. [`PlacedAtCell`] reads only the target's `Transform` x and y, so
//! a zoom, rotation, or parallax in the target's own `LayerPlacement` is ignored. Pixels are only
//! for sub-cell amounts, and their names say so.
//!
//! # Perceptual colors
//!
//! `Color::mix` blends in the space of the color it is called on, so two `Srgba` colors blend
//! gamma-encoded channels. [`PerceptualMix::mix_perceptual`] blends in Oklab instead.
//! [`oklch_in_srgb_gamut`] builds a color from lightness, chroma, and hue and keeps it inside the
//! sRGB gamut.
//! [`OklabGradient`] blends between stops, [`ColorPalette`] holds hues or samples and snaps colors
//! with `nearest`, and [`DrawTarget::paint_gradient`] paints a gradient over cells. Cell colors
//! still reach the GPU as 8-bit sRGB, and [`DrawTarget::dim_rectangle`] still fades in linear RGB
//! on purpose.
//!
//! # Color effects
//!
//! A [`LayerEffect`] on a layer or on a [`GridStack`], and the [`ScreenEffect`] resource, change
//! the colors and opacity of everything drawn, in the shader and without touching cell data. Each
//! holds a [`ColorEffect`] for the glyphs and one for the backgrounds. See [`ColorEffect`] for the
//! order of the steps and [`LayerEffect`] for the order of the three levels.
//!
//! # Cell effects
//!
//! A [`CellEffectZone`] child of a layer animates the colors and glyphs of a [`ZoneShape`] of
//! cells (wave, pulse, flash, rainbow, glyph cycle, ripple) as they are packed for the GPU, so the
//! grid's own cells never change and removing the zone needs no cleanup. See [`CellEffect`] and
//! [`CellEffectRegistry`], which builds effects from text.
//!
//! # Pixel fit
//!
//! [`largest_whole_scale`] and [`first_fitting_font`] pick the largest whole-number scale, and the
//! first font of a ladder, that fit a window, so pixel fonts stay crisp. They only do arithmetic
//! on physical window pixels and read no window. A live resize system is not part of them.
//!
//! # Camera framing
//!
//! [`MapFraming`] turns a target into a camera position for a finite map: it centers the target,
//! keeps the map edges out of view, aligns a map smaller than the view, and zooms about a point.
//! [`snap_to_pixels`] rounds a position to whole screen pixels. It is pure arithmetic in map pixels.
//!
//! # Sub-cell drawing
//!
//! A [`SubCellCanvas`] holds dots smaller than a cell (2 by 2 or 2 by 4 per cell) that you draw
//! lines and rectangles on, then stamp onto a grid as Braille, square-font dot, quadrant, or octant
//! characters. Every font gets those glyphs drawn at load for the characters it lacks, in the
//! shape set by the layout's `dot_shape` (`Round` or `Square`).
//!
//! # Pointers
//!
//! [`GridPointer`] turns a point in logical window pixels, such as the cursor or a touch, into the
//! cell under it on one layer, or the topmost layer of a stack that draws something there. The
//! plugin also reports layers to Bevy's picking, so `PointerOver`, `PointerMove`, and
//! `PointerClick` observers work on a layer entity; see [`picking`] for the hit rule and for
//! reading the cell from a hit. Mouse and touch pointers both arrive through picking.

mod atlas;
mod atlas_upload;
mod camera_framing;
mod cell_data;
mod cell_effects;
mod cell_layout;
mod character_list;
mod color;
mod dot_glyphs;
mod draw;
mod effects;
// Public so the types the game does not import (`LoadedFont`, `GlyphSheetLayout`,
// `CharacterOrder`) stay reachable by path without unused re-exports.
pub mod font;
mod font_atlas;
mod glyph_generator;
pub mod glyph_sheet;
mod grid;
mod grid_material;
mod growing_atlas;
mod hyphenation;
mod layer_placement;
mod layers;
mod line;
// Public so `split_camera_position` and `CameraSplit` stay reachable by path without unused
// re-exports.
pub mod map_view;
mod paint;
// Public so `layer_point_from_world` and `cell_at_layer_point` stay reachable by path without
// unused re-exports.
pub mod picking;
mod pixel_fit;
mod shape;
// Public so `LAYER_DEPTH_STEP` stays reachable by path without an unused re-export.
pub mod stack;
mod subcell;
mod text_layout;
mod text_overlay;
mod text_paint;
mod true_type_font;
// Public so `FloatTrack` and `SequenceBuilder` stay reachable by path without unused re-exports.
pub mod tween;

use bevy::{
    app::MainScheduleOrder, asset::AssetEventSystems, ecs::schedule::ScheduleLabel, prelude::*,
};
use bevy_save_state::SaveStateAppExt;

#[cfg(feature = "input_driver")]
pub(crate) use atlas_upload::{RenderedAtlasStates, TextureSize};
pub use camera_framing::{MapAlignment, MapFraming, snap_to_pixels};
pub use cell_effects::{
    CellEffect, CellEffectParseError, CellEffectRegistry, CellEffectZone, ZoneShape,
};
#[cfg(feature = "input_driver")]
pub(crate) use cell_effects::{CellEffectZoneData, drawn_cells};
#[expect(unused_imports, reason = "public API that no game code uses yet")]
pub use cell_effects::{
    EffectContext, EffectParameters, EffectSpecification, ParameterKind, ParameterSpecification,
    ParameterValue, cell_hash, hash_to_unit,
};
pub use cell_layout::{GridCellSize, PlacedAtCell, StackCellFont};
pub use color::{
    CellColorPart, ColorPalette, GradientDirection, OklabGradient, PerceptualMix,
    oklch_in_srgb_gamut,
};
pub use draw::{BarDirection, CellRectangle, DrawTarget, LineStyle};
pub use effects::{ColorEffect, LayerEffect, ScreenEffect};
pub use font::{FontLookupError, GlyphFonts, GridFont};
#[cfg(feature = "input_driver")]
pub(crate) use font_atlas::FontAtlas;
pub(crate) use font_atlas::FontAtlases;
pub use glyph_generator::{GlyphGenerator, GlyphPixels};
pub use glyph_sheet::{GlyphSheetAppExt, GlyphSheetSource};
pub use grid::{Cell, DirtyCells, GlyphTint, GridCanvas, GridError, GridWriter, TerminalGrid};
#[expect(unused_imports, reason = "public API that no game code uses yet")]
pub use hyphenation::{HyphenationError, Hyphenator};
pub use layer_placement::LayerPlacement;
pub use layers::LayerOffset;
pub use line::{DistanceMeasure, LineSteps, line_cells};
pub use map_view::{MapView, MapViewWriter, PendingFill};
pub use paint::CellPaint;
pub use picking::{GridPointer, LayerHit};
#[expect(unused_imports, reason = "public API that no game code uses yet")]
pub use pixel_fit::{WholeScaleFit, first_fitting_font, largest_whole_scale};
pub use shape::{CellShape, CenteredShape, FittedShape, ShapeFill};
#[expect(unused_imports, reason = "public API that no game code uses yet")]
pub use stack::StackError;
pub use stack::{GridStack, GridStackCommands, LayerPosition};
pub use subcell::{SubCellCanvas, SubCellGrid, SubCellMode};
pub use text_layout::{
    BreakMode, DEFAULT_ELLIPSIS, TextLine, TextScroll, WrapAffinity, WrapLayout, WrapRules,
    WrappedLine,
};
pub use text_overlay::TextOverlay;
pub use text_paint::{GradientSpan, TextHighlight, TextPaint, TypewriterReveal};
#[expect(unused_imports, reason = "public API that no game code uses yet")]
pub use text_paint::{TextForeground, TextPaintError};
pub use true_type_font::{TrueTypeEdges, TrueTypeSettings};
#[expect(unused_imports, reason = "public API that no game code uses yet")]
pub use true_type_font::{TrueTypeError, TrueTypeGlyphGenerator};
pub use tween::{
    ColorTrack, StaggeredTrack, Timeline, Tween, TweenClock, TweenError, TweenSequence,
};
#[expect(unused_imports, reason = "public API that no game code uses yet")]
pub use tween::{DampedSpring, SoftLimit, SpringTrack};

/// A startup schedule that runs once, before every other startup schedule and before the first
/// state transition. The fonts load here, so grids spawned in `OnEnter` of the initial state, or
/// in any startup schedule, find their font.
#[derive(ScheduleLabel, Debug, Clone, PartialEq, Eq, Hash)]
pub struct TerminalStartup;

/// Ordering labels for the terminal's startup work in [`TerminalStartup`].
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub enum TerminalSystems {
    /// Loads the built-in and registered fonts into [`GlyphFonts`].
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
            .init_resource::<glyph_sheet::GlyphSheetRegistrations>()
            .init_resource::<glyph_generator::GeneratedFontRegistrations>()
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
            ))
            .add_observer(layers::queue_drawing_rebuild)
            .add_systems(
                TerminalStartup,
                font::load_glyph_fonts.in_set(TerminalSystems::LoadFonts),
            )
            .add_systems(Update, layers::sync_changed_grids)
            .add_systems(
                PostUpdate,
                layers::refresh_moved_drawing_depths
                    .after(bevy::transform::TransformSystems::Propagate)
                    .before(AssetEventSystems),
            );
        stack::add_stack_systems(app);
        layer_placement::add_layer_placement_systems(app);
        cell_layout::add_cell_layout_systems(app);
        picking::add_picking_systems(app);
        effects::add_effect_systems(app);
        cell_effects::add_cell_effect_systems(app);
        map_view::add_map_view_support(app);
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
