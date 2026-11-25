//! Terminal-style grids of glyphs, drawn with Bevy's built-in `TilemapChunk`.
//!
//! Spawn an entity with [`TerminalGrid`], a [`GridFont`], a `Transform` (the grid's top-left
//! corner), a `Visibility`, and the `Saved` marker. The plugin gives it background and foreground
//! layer children and keeps them in sync with the cells.

mod char_list;
mod font;
mod grid;
mod layers;

use bevy::{
    prelude::*,
    sprite_render::{TilemapChunk, TilemapChunkTileData},
};
use bevy_save_state::SaveStateAppExt;

pub use font::{GlyphFonts, GridFont};
pub use grid::{Cell, TerminalGrid};
pub use layers::GridLayer;

/// Ordering labels for the terminal's startup work.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub enum TerminalSystems {
    /// Loads every font into [`GlyphFonts`]. Spawn grids after this set.
    LoadFonts,
}

/// Registers the terminal grid types, loads the fonts, and draws grids.
pub struct TerminalPlugin;

impl Plugin for TerminalPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<GlyphFonts>()
            .register_saved_component::<TerminalGrid>()
            .register_saved_component::<GridFont>()
            .register_saved_component::<Transform>()
            .register_saved_component::<Visibility>()
            .register_rebuilt_component::<InheritedVisibility>()
            .register_rebuilt_component::<ViewVisibility>()
            .register_rebuilt_component::<GridLayer>()
            .register_rebuilt_component::<TilemapChunk>()
            .register_rebuilt_component::<TilemapChunkTileData>()
            .add_observer(layers::queue_layer_rebuild)
            .add_systems(
                Startup,
                (
                    font::load_glyph_fonts.in_set(TerminalSystems::LoadFonts),
                    font::report_font_capacity.after(TerminalSystems::LoadFonts),
                ),
            )
            .add_systems(Update, layers::sync_changed_grids);
    }
}
