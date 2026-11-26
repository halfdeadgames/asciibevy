//! Terminal-style grids of glyphs, drawn with Bevy's built-in `TilemapChunk`.
//!
//! Build a grid with [`GridCanvas`], then spawn an entity with `TerminalGrid::from(canvas)`, a
//! [`GridFont`], a `Transform` (the grid's top-left corner), a `Visibility`, and the `Saved`
//! marker. The plugin gives it background and foreground layer children and keeps them in sync
//! with the cells.
//!
//! A spawned [`TerminalGrid`] is read-only. Edit it with a `Query<GridWriter>`, which records the
//! changed cells in the grid's [`DirtyCells`] so only those tiles are redrawn.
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

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "connected to font loading in a later step")
)]
mod atlas;
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "connected to grid drawing in a later step")
)]
mod cell_data;
mod character_list;
mod draw;
// Public so the types the game does not import (`LoadedFont`, `GlyphSheetLayout`,
// `CharacterOrder`) stay reachable by path without unused re-exports.
pub mod font;
pub mod glyph_sheet;
mod grid;
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "connected to grid drawing in a later step")
)]
mod grid_material;
mod layers;
mod line;
mod shape;

use bevy::{
    app::MainScheduleOrder,
    ecs::schedule::ScheduleLabel,
    prelude::*,
    sprite_render::{TilemapChunk, TilemapChunkTileData},
};
use bevy_save_state::SaveStateAppExt;

pub use draw::{BarDirection, CellRectangle, DrawTarget, LineStyle};
pub use font::{GlyphFonts, GridFont};
pub use glyph_sheet::{GlyphSheetAppExt, GlyphSheetSource};
pub use grid::{Cell, DirtyCells, GridCanvas, GridWriter, TerminalGrid};
pub use layers::GridLayer;
pub use line::{DistanceMeasure, LineSteps, line_cells};
pub use shape::{CenteredShape, ShapeFill};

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
            .init_resource::<glyph_sheet::GlyphSheetRegistrations>()
            .register_saved_component::<TerminalGrid>()
            .register_rebuilt_component::<DirtyCells>()
            .register_saved_component::<GridFont>()
            .register_saved_component::<Transform>()
            .register_saved_component::<Visibility>()
            .register_rebuilt_component::<InheritedVisibility>()
            .register_rebuilt_component::<ViewVisibility>()
            .register_rebuilt_component::<GridLayer>()
            .register_rebuilt_component::<TilemapChunk>()
            .register_rebuilt_component::<TilemapChunkTileData>()
            .add_plugins(grid_material::GridMaterialPlugin)
            .add_observer(layers::queue_layer_rebuild)
            .add_systems(
                TerminalStartup,
                font::load_glyph_fonts.in_set(TerminalSystems::LoadFonts),
            )
            .add_systems(Update, layers::sync_changed_grids);
    }
}
