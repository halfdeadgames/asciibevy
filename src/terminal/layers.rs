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
    grid::{Cell, DirtyCells, PendingCells, TerminalGrid},
};

const BACKGROUND_LOCAL_Z: f32 = 0.0;
const FOREGROUND_LOCAL_Z: f32 = 0.1;

/// Largest width or height, in cells, that a grid may have and still be drawn.
pub const MAXIMUM_DRAWN_GRID_SIDE: u32 = 1024;

/// Which of the two drawn layers a child entity of a grid is.
#[derive(Component, Reflect, Clone, Copy, Debug, PartialEq, Eq)]
#[reflect(Component)]
pub enum GridLayer {
    /// Solid tiles tinted with each cell's background color.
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
    MissingDirtyCells,
}

impl fmt::Display for LayerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingGlyphFonts => write!(formatter, "the GlyphFonts resource is missing"),
            Self::MissingDirtyCells => {
                write!(formatter, "the grid has no DirtyCells component")
            }
        }
    }
}

impl std::error::Error for LayerError {}

struct LayerSpecification {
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

type ChangedGridData = (
    Entity,
    Ref<'static, TerminalGrid>,
    Mut<'static, DirtyCells>,
    &'static GridFont,
    Option<&'static Children>,
);

type GridOrDirtyCellsChanged = Or<(Changed<TerminalGrid>, Changed<DirtyCells>)>;

/// Rewrites the changed tiles of every grid whose cells changed, without respawning.
///
/// Only a layer that holds a tile that really differs is flagged changed, because Bevy re-uploads
/// a whole layer whenever its tile data is flagged.
///
/// A grid whose layers are missing or sized for other dimensions (it was resized, or could not
/// be drawn before) gets its font re-inserted instead, which triggers a full rebuild.
pub fn sync_changed_grids(
    mut grids: Query<ChangedGridData, GridOrDirtyCellsChanged>,
    mut layers: Query<(&GridLayer, &TilemapChunk, &mut TilemapChunkTileData)>,
    layer_markers: Query<(), With<GridLayer>>,
    glyph_fonts: Res<GlyphFonts>,
    mut commands: Commands,
) {
    for (grid_entity, grid, mut dirty_cells, font, children) in &mut grids {
        let children = children.map(|children| &children[..]).unwrap_or_default();
        // A missing font was reported once when the font was inserted; re-inserting it on every
        // edit would only repeat that warning. The layers of the previous font are removed so the
        // grid shows blank instead of stale glyphs; a later valid font insert rebuilds them.
        let Some(loaded) = glyph_fonts.get(font) else {
            despawn_layers(children, &layer_markers, commands.reborrow());
            continue;
        };
        if !layers_match_grid(children, &grid, &layers) {
            commands.entity(grid_entity).insert(font.clone());
            continue;
        }
        if !grid.is_consistent() {
            warn!(
                "grid has {} cells for a {}x{} size; not redrawn",
                grid.cells().len(),
                grid.width(),
                grid.height()
            );
            continue;
        }
        // Draining the list must not flag it changed, or this would run every frame.
        let taken_cells = dirty_cells.bypass_change_detection().take();
        let dirty_cells =
            effective_dirty_cells(grid.is_changed(), dirty_cells.is_changed(), taken_cells);
        for &child in children {
            // Grids may have children that are not layers.
            let Ok((layer, _, mut tiles)) = layers.get_mut(child) else {
                continue;
            };
            // Writing through the raw data keeps the layer unflagged unless a tile differed.
            let raw_tiles = &mut tiles.bypass_change_detection().0;
            if sync_layer_tiles(&grid, *layer, loaded, &dirty_cells, raw_tiles) {
                tiles.set_changed();
            }
        }
    }
}

fn despawn_layers(
    children: &[Entity],
    layer_markers: &Query<(), With<GridLayer>>,
    mut commands: Commands,
) {
    for &child in children {
        if layer_markers.contains(child) {
            commands.entity(child).despawn();
        }
    }
}

/// Decides which cells to redraw. A grid that changed without its dirty list changing was
/// edited behind the writer's back (replaced, or mutated directly), so the list cannot be trusted.
fn effective_dirty_cells(
    grid_changed: bool,
    dirty_cells_changed: bool,
    taken_cells: PendingCells,
) -> PendingCells {
    if grid_changed && !dirty_cells_changed {
        PendingCells::All
    } else {
        taken_cells
    }
}

/// Brings one layer's tiles up to date and reports whether any tile differed.
fn sync_layer_tiles(
    grid: &TerminalGrid,
    layer: GridLayer,
    loaded: &LoadedFont,
    dirty_cells: &PendingCells,
    current_tiles: &mut Vec<Option<TileData>>,
) -> bool {
    match dirty_cells {
        PendingCells::All => rewrite_all_tiles(grid, layer, loaded, current_tiles),
        PendingCells::Indices(indices) => {
            rewrite_dirty_tiles(grid, layer, loaded, indices, current_tiles)
        }
    }
}

fn rewrite_all_tiles(
    grid: &TerminalGrid,
    layer: GridLayer,
    loaded: &LoadedFont,
    current_tiles: &mut Vec<Option<TileData>>,
) -> bool {
    let Some(new_tiles) = layer_tiles(grid, layer, loaded) else {
        return false;
    };
    let unchanged = new_tiles.0.len() == current_tiles.len()
        && new_tiles
            .0
            .iter()
            .zip(current_tiles.iter())
            .all(|(new_tile, current_tile)| {
                tiles_look_the_same(new_tile.as_ref(), current_tile.as_ref())
            });
    if unchanged {
        return false;
    }
    *current_tiles = new_tiles.0;
    true
}

fn rewrite_dirty_tiles(
    grid: &TerminalGrid,
    layer: GridLayer,
    loaded: &LoadedFont,
    indices: &[usize],
    current_tiles: &mut [Option<TileData>],
) -> bool {
    let mut any_tile_changed = false;
    for &grid_index in indices {
        // Out-of-range indices cannot come from `set`, so they are ignored.
        let (Some(cell), Some(chunk_index)) = (
            grid.cells().get(grid_index),
            chunk_index_of_cell(grid_index, grid.width(), grid.height()),
        ) else {
            continue;
        };
        let Some(current_tile) = current_tiles.get_mut(chunk_index) else {
            continue;
        };
        let wanted_tile = tile_for_cell(layer, cell, loaded);
        if !tiles_look_the_same(Some(&wanted_tile), current_tile.as_ref()) {
            *current_tile = Some(wanted_tile);
            any_tile_changed = true;
        }
    }
    any_tile_changed
}

/// Only the fields the grid sets are compared; `TileData` has no `PartialEq`.
fn tiles_look_the_same(wanted: Option<&TileData>, current: Option<&TileData>) -> bool {
    match (wanted, current) {
        (Some(wanted), Some(current)) => {
            wanted.tileset_index == current.tileset_index && wanted.color == current.color
        }
        (None, None) => true,
        _ => false,
    }
}

fn tile_for_cell(layer: GridLayer, cell: &Cell, loaded: &LoadedFont) -> TileData {
    let (tileset_index, color) = match layer {
        GridLayer::Background => (loaded.background_slot(), cell.background),
        GridLayer::Foreground => (loaded.slot_for(cell.glyph), cell.foreground),
    };
    TileData {
        tileset_index,
        color,
        ..default()
    }
}

/// Maps a top-down row-major grid index to the chunk's bottom-up index, or `None` outside it.
fn chunk_index_of_cell(grid_index: usize, width: u32, height: u32) -> Option<usize> {
    let (width, height) = (width as usize, height as usize);
    let row_from_top = grid_index.checked_div(width)?;
    if row_from_top >= height {
        return None;
    }
    let column = grid_index % width;
    Some((height - 1 - row_from_top) * width + column)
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
        LayerRebuild::KeepCurrentLayers => {
            // The kept layers no longer match the requested font, so a later sync must
            // rewrite every tile rather than only the cells edited since.
            let mut dirty_cells = world
                .get_mut::<DirtyCells>(grid_entity)
                .ok_or(LayerError::MissingDirtyCells)?;
            dirty_cells.bypass_change_detection().mark_all_dirty();
        }
        LayerRebuild::ClearLayers => despawn_layer_children(world, grid_entity),
        LayerRebuild::Replace(specifications) => {
            despawn_layer_children(world, grid_entity);
            for specification in specifications {
                world.spawn((
                    ChildOf(grid_entity),
                    RebuiltChild,
                    specification.layer,
                    specification.chunk,
                    specification.tiles,
                    Transform::from_translation(specification.translation),
                    Visibility::Inherited,
                ));
            }
            // The new layers already show every cell. Bypassing change detection keeps the
            // list from looking edited. The grid's own insert still makes the next sync treat
            // it as All; that only compares identical tiles and uploads nothing.
            let mut dirty_cells = world
                .get_mut::<DirtyCells>(grid_entity)
                .ok_or(LayerError::MissingDirtyCells)?;
            dirty_cells.bypass_change_detection().mark_clean();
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
    Replace([LayerSpecification; 2]),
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
    let Some(loaded) = glyph_fonts.get(font) else {
        warn!(
            "font {} is not loaded; grid {grid_entity} keeps its previous layers",
            font.name()
        );
        return Ok(LayerRebuild::KeepCurrentLayers);
    };
    let specifications = GridLayer::ALL.map(|layer| layer_specification(layer, grid, loaded));
    let [Some(background), Some(foreground)] = specifications else {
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
    if width > MAXIMUM_DRAWN_GRID_SIDE || height > MAXIMUM_DRAWN_GRID_SIDE {
        return Some(format!(
            "its size {width}x{height} exceeds the {MAXIMUM_DRAWN_GRID_SIDE} cell side limit"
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

fn layer_specification(
    layer: GridLayer,
    grid: &TerminalGrid,
    loaded: &LoadedFont,
) -> Option<LayerSpecification> {
    Some(LayerSpecification {
        layer,
        chunk: TilemapChunk {
            chunk_size: UVec2::new(grid.width(), grid.height()),
            tile_display_size: loaded.cell_size(),
            tileset: loaded.tileset().clone(),
            alpha_mode: AlphaMode2d::Blend,
        },
        tiles: layer_tiles(grid, layer, loaded)?,
        translation: layer_translation(grid_pixel_size(grid, loaded.cell_size())?, layer),
    })
}

/// `None` when the size overflows, which only a corrupt savestate can produce.
fn grid_pixel_size(grid: &TerminalGrid, cell_size: UVec2) -> Option<UVec2> {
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
        .map(|cell| Some(tile_for_cell(layer, cell, loaded)))
        .collect();
    Some(TilemapChunkTileData::from_y_down_tiles(
        UVec2::new(grid.width(), grid.height()),
        tiles,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_font() -> LoadedFont {
        let slots = vec![
            Some('a'),
            Some('b'),
            Some('c'),
            Some('d'),
            Some('?'),
            Some('█'),
        ];
        LoadedFont::new(Handle::default(), UVec2::new(8, 16), slots, '?', 5)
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
    fn background_uses_solid_tile_and_cell_background() {
        let background = Color::srgb(1.0, 0.0, 0.0);
        let grid = TerminalGrid::new(1, 1, Cell::new('a', Color::WHITE, background));
        let tiles = layer_tiles(&grid, GridLayer::Background, &test_font()).unwrap();
        let tile = tiles.0[0].unwrap();
        assert_eq!(tile.tileset_index, 5);
        assert_eq!(tile.color, background);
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
        let too_wide = TerminalGrid::new(MAXIMUM_DRAWN_GRID_SIDE + 1, 1, Cell::default());
        assert!(undrawable_grid_problem(&too_wide).is_some());
        let at_limit = TerminalGrid::new(MAXIMUM_DRAWN_GRID_SIDE, 1, Cell::default());
        assert!(undrawable_grid_problem(&at_limit).is_none());
    }

    #[test]
    fn chunk_index_flips_rows_on_a_non_square_grid() {
        // 3 wide, 2 high: grid row 0 is the chunk's last row.
        assert_eq!(chunk_index_of_cell(0, 3, 2), Some(3));
        assert_eq!(chunk_index_of_cell(2, 3, 2), Some(5));
        assert_eq!(chunk_index_of_cell(3, 3, 2), Some(0));
        assert_eq!(chunk_index_of_cell(5, 3, 2), Some(2));
        assert_eq!(chunk_index_of_cell(6, 3, 2), None);
        assert_eq!(chunk_index_of_cell(0, 0, 0), None);
    }

    fn plain_cell(glyph: char) -> Cell {
        Cell::new(glyph, Color::WHITE, Color::BLACK)
    }

    #[test]
    fn grid_with_a_missing_font_loses_its_stale_layers() {
        use bevy::ecs::system::RunSystemOnce;

        let mut world = World::new();
        world.init_resource::<GlyphFonts>();
        let grid = world
            .spawn((
                TerminalGrid::new(2, 2, Cell::default()),
                GridFont::named("not-registered"),
            ))
            .id();
        let layer = world
            .spawn((
                GridLayer::Background,
                ChildOf(grid),
            ))
            .id();
        world.run_system_once(sync_changed_grids).unwrap();
        assert!(world.get_entity(layer).is_err());
        assert!(world.get_entity(grid).is_ok());
    }

    #[test]
    fn foreground_edit_changes_one_foreground_tile_and_no_background_tile() {
        let font = test_font();
        let mut grid = TerminalGrid::new(3, 2, plain_cell('a'));
        let mut background = layer_tiles(&grid, GridLayer::Background, &font).unwrap().0;
        let mut foreground = layer_tiles(&grid, GridLayer::Foreground, &font).unwrap().0;
        let background_before = background.clone();
        grid.set(1, 0, plain_cell('d'));
        let dirty = PendingCells::Indices(vec![1]);

        let background_changed =
            sync_layer_tiles(&grid, GridLayer::Background, &font, &dirty, &mut background);
        let foreground_changed =
            sync_layer_tiles(&grid, GridLayer::Foreground, &font, &dirty, &mut foreground);

        assert!(!background_changed);
        assert!(foreground_changed);
        assert!(
            background
                .iter()
                .zip(&background_before)
                .all(|(now, before)| tiles_look_the_same(now.as_ref(), before.as_ref()))
        );
        let letter_d_count = foreground
            .iter()
            .filter(|tile| tile.is_some_and(|tile| tile.tileset_index == 3))
            .count();
        assert_eq!(letter_d_count, 1);
        // Grid (1, 0) is on the top row, which is the chunk's second row.
        assert_eq!(foreground[4].map(|tile| tile.tileset_index), Some(3));
    }

    #[test]
    fn rewriting_identical_cells_changes_no_tile() {
        let font = test_font();
        let grid = TerminalGrid::new(3, 2, plain_cell('a'));
        let mut foreground = layer_tiles(&grid, GridLayer::Foreground, &font).unwrap().0;
        let some_indices = PendingCells::Indices(vec![0, 4]);
        let layer = GridLayer::Foreground;
        assert!(!sync_layer_tiles(
            &grid,
            layer,
            &font,
            &some_indices,
            &mut foreground
        ));
        assert!(!sync_layer_tiles(
            &grid,
            layer,
            &font,
            &PendingCells::All,
            &mut foreground
        ));
    }

    #[test]
    fn out_of_range_dirty_indices_are_ignored() {
        let font = test_font();
        let grid = TerminalGrid::new(3, 2, plain_cell('a'));
        let mut foreground = layer_tiles(&grid, GridLayer::Foreground, &font).unwrap().0;
        let stray = PendingCells::Indices(vec![6, 99]);
        let layer = GridLayer::Foreground;
        assert!(!sync_layer_tiles(
            &grid,
            layer,
            &font,
            &stray,
            &mut foreground
        ));
    }

    #[test]
    fn full_redraw_replaces_differing_tiles() {
        let font = test_font();
        let mut grid = TerminalGrid::new(3, 2, plain_cell('a'));
        let mut foreground = layer_tiles(&grid, GridLayer::Foreground, &font).unwrap().0;
        grid.set(0, 0, plain_cell('b'));
        let layer = GridLayer::Foreground;
        assert!(sync_layer_tiles(
            &grid,
            layer,
            &font,
            &PendingCells::All,
            &mut foreground
        ));
        assert_eq!(foreground[3].map(|tile| tile.tileset_index), Some(1));
    }

    #[test]
    fn a_changed_grid_with_an_unchanged_list_redraws_everything() {
        let taken = PendingCells::Indices(vec![3]);
        assert_eq!(
            effective_dirty_cells(true, false, taken.clone()),
            PendingCells::All
        );
        assert_eq!(effective_dirty_cells(true, true, taken.clone()), taken);
        assert_eq!(effective_dirty_cells(false, true, taken.clone()), taken);
        assert_eq!(
            effective_dirty_cells(false, false, PendingCells::All),
            PendingCells::All
        );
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
