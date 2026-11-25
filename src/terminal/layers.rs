//! Drawing: every grid gets a background and a foreground `TilemapChunk` child.

use std::fmt;

use bevy::{
    ecs::{lifecycle::Insert, reflect::ReflectComponent},
    prelude::*,
    sprite_render::{AlphaMode2d, TileData, TilemapChunk, TilemapChunkTileData},
};
use bevy_save_state::RebuiltChild;

use super::{
    font::{GlyphFonts, GridFont, LoadedFont},
    grid::TerminalGrid,
};

const BACKGROUND_LOCAL_Z: f32 = 0.0;
const FOREGROUND_LOCAL_Z: f32 = 0.1;

/// Largest width or height, in cells, that a grid may have and still be drawn.
pub const MAX_DRAWN_GRID_SIDE: u32 = 1024;

/// Which of the two drawn layers a child entity of a grid is.
#[derive(Component, Reflect, Clone, Copy, Debug, PartialEq, Eq)]
#[reflect(Component)]
pub enum GridLayer {
    /// Full-block tiles tinted with each cell's background color.
    Background,
    /// Glyph tiles tinted with each cell's foreground color, drawn above the background.
    Foreground,
}

impl GridLayer {
    const ALL: [Self; 2] = [Self::Background, Self::Foreground];

    const fn local_z(self) -> f32 {
        match self {
            Self::Background => BACKGROUND_LOCAL_Z,
            Self::Foreground => FOREGROUND_LOCAL_Z,
        }
    }
}

/// Failure while rebuilding a grid's layers.
#[derive(Debug)]
enum LayerError {
    MissingGlyphFonts,
}

impl fmt::Display for LayerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingGlyphFonts => write!(formatter, "the GlyphFonts resource is missing"),
        }
    }
}

impl std::error::Error for LayerError {}

struct LayerSpec {
    layer: GridLayer,
    chunk: TilemapChunk,
    tiles: TilemapChunkTileData,
    translation: Vec3,
}

/// Queues a layer rebuild when a grid gets its font or its cells.
///
/// The work runs as a world command so that a second trigger for the same insert sees the first
/// one's children and replaces them instead of adding duplicates.
pub fn queue_layer_rebuild(on: On<Insert<(GridFont, TerminalGrid)>>, mut commands: Commands) {
    let grid_entity = on.entity;
    commands.queue(move |world: &mut World| rebuild_grid_layers(world, grid_entity));
}

/// Rewrites the tiles of both layers of every grid whose cells changed, without respawning.
///
/// A grid whose layers are missing or sized for other dimensions (it was resized, or could not
/// be drawn before) gets its font re-inserted instead, which triggers a full rebuild.
pub fn sync_changed_grids(
    grids: Query<(Entity, &TerminalGrid, &GridFont, Option<&Children>), Changed<TerminalGrid>>,
    mut layers: Query<(&GridLayer, &TilemapChunk, &mut TilemapChunkTileData)>,
    glyph_fonts: Res<GlyphFonts>,
    mut commands: Commands,
) {
    for (grid_entity, grid, font, children) in &grids {
        let children = children.map(|children| &children[..]).unwrap_or_default();
        if !layers_match_grid(children, grid, &layers) {
            commands.entity(grid_entity).insert(*font);
            continue;
        }
        // A missing font was already reported when the layers were rebuilt.
        let Some(loaded) = glyph_fonts.get(*font) else {
            continue;
        };
        for &child in children {
            // Grids may have children that are not layers.
            let Ok((layer, _, mut tiles)) = layers.get_mut(child) else {
                continue;
            };
            match layer_tiles(grid, *layer, loaded) {
                Some(new_tiles) => *tiles = new_tiles,
                None => warn!(
                    "grid has {} cells for a {}x{} size; not redrawn",
                    grid.cells().len(),
                    grid.width(),
                    grid.height()
                ),
            }
        }
    }
}

fn layers_match_grid(
    children: &[Entity],
    grid: &TerminalGrid,
    layers: &Query<(&GridLayer, &TilemapChunk, &mut TilemapChunkTileData)>,
) -> bool {
    let grid_size = UVec2::new(grid.width(), grid.height());
    let mut layer_count = 0;
    for &child in children {
        if let Ok((_, chunk, _)) = layers.get(child) {
            if chunk.chunk_size != grid_size {
                return false;
            }
            layer_count += 1;
        }
    }
    layer_count == GridLayer::ALL.len()
}

fn rebuild_grid_layers(world: &mut World, grid_entity: Entity) -> Result {
    match plan_layer_rebuild(world, grid_entity)? {
        LayerRebuild::KeepCurrentLayers => {}
        LayerRebuild::ClearLayers => despawn_layer_children(world, grid_entity),
        LayerRebuild::Replace(specs) => {
            despawn_layer_children(world, grid_entity);
            for spec in specs {
                world.spawn((
                    ChildOf(grid_entity),
                    RebuiltChild,
                    spec.layer,
                    spec.chunk,
                    spec.tiles,
                    Transform::from_translation(spec.translation),
                    Visibility::Inherited,
                ));
            }
        }
    }
    Ok(())
}

fn despawn_layer_children(world: &mut World, grid_entity: Entity) {
    let Some(children) = world.get::<Children>(grid_entity) else {
        return;
    };
    let mut layer_children = Vec::new();
    for &child in children {
        if world.get::<GridLayer>(child).is_some() {
            layer_children.push(child);
        }
    }
    for child in layer_children {
        world.despawn(child);
    }
}

enum LayerRebuild {
    Replace([LayerSpec; 2]),
    /// The grid cannot be drawn at all, so stale layers must not stay on screen.
    ClearLayers,
    /// Only the requested font is unavailable; the grid keeps showing its previous font.
    KeepCurrentLayers,
}

/// Decides what a rebuild does with the grid's layers.
///
/// A grid missing its font or cells component is normal while components arrive one at a time
/// (savestate load), because the later insert triggers another rebuild.
fn plan_layer_rebuild(world: &World, grid_entity: Entity) -> Result<LayerRebuild, LayerError> {
    let glyph_fonts = world
        .get_resource::<GlyphFonts>()
        .ok_or(LayerError::MissingGlyphFonts)?;
    let (Some(grid), Some(font)) = (
        world.get::<TerminalGrid>(grid_entity),
        world.get::<GridFont>(grid_entity),
    ) else {
        return Ok(LayerRebuild::ClearLayers);
    };
    if let Some(problem) = undrawable_grid_problem(grid) {
        warn!("grid {grid_entity} is not drawn: {problem}");
        return Ok(LayerRebuild::ClearLayers);
    }
    let Some(loaded) = glyph_fonts.get(*font) else {
        warn!(
            "font {} is not loaded; grid {grid_entity} keeps its previous layers",
            font.file_stem()
        );
        return Ok(LayerRebuild::KeepCurrentLayers);
    };
    let specs = GridLayer::ALL.map(|layer| layer_spec(layer, grid, *font, loaded));
    let [Some(background), Some(foreground)] = specs else {
        warn!("grid {grid_entity} is not drawn: its pixel size overflows");
        return Ok(LayerRebuild::ClearLayers);
    };
    Ok(LayerRebuild::Replace([background, foreground]))
}

/// Why a grid cannot be drawn, or `None` if it can.
///
/// The GPU rejects zero-sized tilemaps, and the side cap keeps a corrupt savestate from
/// allocating huge layers.
fn undrawable_grid_problem(grid: &TerminalGrid) -> Option<String> {
    let (width, height) = (grid.width(), grid.height());
    if width == 0 || height == 0 {
        return Some(format!("its size {width}x{height} has a zero side"));
    }
    if width > MAX_DRAWN_GRID_SIDE || height > MAX_DRAWN_GRID_SIDE {
        return Some(format!(
            "its size {width}x{height} exceeds the {MAX_DRAWN_GRID_SIDE} cell side limit"
        ));
    }
    if !grid.is_consistent() {
        return Some(format!(
            "it has {} cells for a {width}x{height} size",
            grid.cells().len()
        ));
    }
    None
}

fn layer_spec(
    layer: GridLayer,
    grid: &TerminalGrid,
    font: GridFont,
    loaded: &LoadedFont,
) -> Option<LayerSpec> {
    Some(LayerSpec {
        layer,
        chunk: TilemapChunk {
            chunk_size: UVec2::new(grid.width(), grid.height()),
            tile_display_size: font.cell_size(),
            tileset: loaded.tileset().clone(),
            alpha_mode: AlphaMode2d::Blend,
        },
        tiles: layer_tiles(grid, layer, loaded)?,
        translation: layer_translation(grid_pixel_size(grid, font)?, layer),
    })
}

/// `None` when the size overflows, which only a corrupt savestate can produce.
fn grid_pixel_size(grid: &TerminalGrid, font: GridFont) -> Option<UVec2> {
    let cell_size = font.cell_size();
    Some(UVec2::new(
        grid.width().checked_mul(cell_size.x)?,
        grid.height().checked_mul(cell_size.y)?,
    ))
}

/// A chunk is centered on its entity, so the layer sits half the grid size right of and below
/// the grid entity, which marks the grid's top-left corner.
fn layer_translation(pixel_size: UVec2, layer: GridLayer) -> Vec3 {
    let half = pixel_size.as_vec2() / 2.0;
    Vec3::new(half.x, -half.y, layer.local_z())
}

/// Tiles for one layer in the chunk's bottom-up row order, or `None` if the grid's cell count
/// does not match its size.
fn layer_tiles(
    grid: &TerminalGrid,
    layer: GridLayer,
    loaded: &LoadedFont,
) -> Option<TilemapChunkTileData> {
    if !grid.is_consistent() {
        return None;
    }
    let tiles = grid
        .cells()
        .iter()
        .map(|cell| {
            let (tileset_index, color) = match layer {
                GridLayer::Background => (loaded.background_slot(), cell.bg),
                GridLayer::Foreground => (loaded.slot_for(cell.glyph), cell.fg),
            };
            Some(TileData {
                tileset_index,
                color,
                ..default()
            })
        })
        .collect();
    Some(TilemapChunkTileData::from_y_down_tiles(
        UVec2::new(grid.width(), grid.height()),
        tiles,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::grid::Cell;

    fn test_font() -> LoadedFont {
        let slots = vec![
            Some('a'),
            Some('b'),
            Some('c'),
            Some('d'),
            Some('?'),
            Some('█'),
        ];
        LoadedFont::new(Handle::default(), slots)
    }

    #[test]
    fn rows_are_flipped_to_y_up() {
        let mut grid = TerminalGrid::new(2, 2, Cell::default());
        grid.set(0, 0, Cell::new('a', Color::WHITE, Color::BLACK));
        grid.set(1, 0, Cell::new('b', Color::WHITE, Color::BLACK));
        grid.set(0, 1, Cell::new('c', Color::WHITE, Color::BLACK));
        grid.set(1, 1, Cell::new('d', Color::WHITE, Color::BLACK));
        let tiles = layer_tiles(&grid, GridLayer::Foreground, &test_font()).unwrap();
        let slots: Vec<u16> = tiles
            .0
            .iter()
            .map(|tile| tile.map(|tile| tile.tileset_index).unwrap())
            .collect();
        // The bottom grid row (c, d) comes first in Y-up order.
        assert_eq!(slots, vec![2, 3, 0, 1]);
    }

    #[test]
    fn background_uses_full_block_and_cell_background() {
        let bg = Color::srgb(1.0, 0.0, 0.0);
        let grid = TerminalGrid::new(1, 1, Cell::new('a', Color::WHITE, bg));
        let tiles = layer_tiles(&grid, GridLayer::Background, &test_font()).unwrap();
        let tile = tiles.0[0].unwrap();
        assert_eq!(tile.tileset_index, 5);
        assert_eq!(tile.color, bg);
    }

    #[test]
    fn inconsistent_grid_draws_nothing() {
        let mut grid = TerminalGrid::new(2, 2, Cell::default());
        grid.truncate_cells_for_test();
        assert!(layer_tiles(&grid, GridLayer::Foreground, &test_font()).is_none());
    }

    #[test]
    fn zero_sized_grids_are_not_drawn() {
        assert!(undrawable_grid_problem(&TerminalGrid::new(0, 5, Cell::default())).is_some());
        assert!(undrawable_grid_problem(&TerminalGrid::new(5, 0, Cell::default())).is_some());
    }

    #[test]
    fn grids_over_the_side_limit_are_not_drawn() {
        let too_wide = TerminalGrid::new(MAX_DRAWN_GRID_SIDE + 1, 1, Cell::default());
        assert!(undrawable_grid_problem(&too_wide).is_some());
        let at_limit = TerminalGrid::new(MAX_DRAWN_GRID_SIDE, 1, Cell::default());
        assert!(undrawable_grid_problem(&at_limit).is_none());
    }

    #[test]
    fn layers_are_offset_to_the_top_left_corner() {
        let pixel_size = UVec2::new(640, 400);
        let background = layer_translation(pixel_size, GridLayer::Background);
        let foreground = layer_translation(pixel_size, GridLayer::Foreground);
        assert_eq!(background, Vec3::new(320.0, -200.0, 0.0));
        assert!(foreground.z > background.z);
    }
}
