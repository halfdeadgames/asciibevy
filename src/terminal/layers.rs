//! Drawing: every grid gets one `Mesh2d` child that a `GridMaterial` paints from the font's atlas
//! and a per-cell data texture.

use std::fmt;

use bevy::{
    asset::AssetMut,
    ecs::{lifecycle::Insert, reflect::ReflectComponent, system::SystemParam},
    prelude::*,
    sprite_render::Material2d,
};

use super::{
    atlas::AtlasLayout,
    cell_data::{cell_data_image, pack_cells, rewrite_cell},
    cell_style::CellWidth,
    effects::effects_in_world,
    font::{FontStatus, GlyphFonts, GridFont, LoadedFont},
    font_atlas::{FontAtlas, FontAtlases},
    grid::{Cell, DirtyCells, PendingCells, TerminalGrid},
    grid_material::GridMaterial,
    highlight::HighlightLayer,
    panel::Panel,
};
use crate::save_support::{SaveStateAppExt, rebuilt_child};

/// Largest width or height, in cells, that a grid may have and still be drawn.
pub const MAXIMUM_DRAWN_GRID_SIDE: u32 = 1024;

/// Marks the child entity that draws its parent grid.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component)]
pub(super) struct GridDrawing;

/// A pixel offset for the drawing of one grid layer, so the layer's cells can sit between whole
/// cell positions.
///
/// `x` grows right and `y` grows down, like layer points. The offset moves only the drawn mesh,
/// never the layer entity's own `Transform`, so a [`GridStack`](super::GridStack) keeps placing
/// the layer. Picking subtracts it, so the pointer still finds the cell it is over. A layer
/// without this component has no offset.
///
/// An offset uncovers up to one cell at the edges of the layer, where nothing is drawn. Give the
/// layer a [`LayerBounds`](super::LayerBounds) or an [`InPanel`](super::InPanel) to clip it to the
/// visible area, and make the grid one cell larger than that area on every side so the clip never
/// shows an empty edge. A non-finite offset counts as no offset.
#[derive(Component, Reflect, Clone, Copy, Debug, Default, PartialEq)]
#[reflect(Component, Default)]
pub struct LayerOffset {
    pixels: Vec2,
}

impl LayerOffset {
    /// An offset of `pixels`, x right and y down.
    pub const fn new(pixels: Vec2) -> Self {
        Self { pixels }
    }

    /// The offset in pixels, x right and y down.
    pub const fn pixels(&self) -> Vec2 {
        self.pixels
    }

    /// Replaces the offset with `pixels`, x right and y down.
    pub const fn set(&mut self, pixels: Vec2) {
        self.pixels = pixels;
    }

    /// The offset that drawing and picking use: zero when it is not finite.
    pub(crate) fn effective_pixels(&self) -> Vec2 {
        if self.pixels.is_finite() {
            self.pixels
        } else {
            Vec2::ZERO
        }
    }
}

/// The world z the renderer last sorted a drawing at.
///
/// Bevy 0.20.1 records a see-through mesh's sort depth only when the mesh first shows or its
/// material or mesh changes, so a drawing whose z later changes keeps drawing at its old depth.
/// Remembering the recorded z lets [`refresh_moved_drawing_depths`] touch the material only when
/// the depth really changed. Glyph drawings carry it too.
#[derive(Component, Debug)]
pub(super) struct DrawnDepth(f32);

impl Default for DrawnDepth {
    fn default() -> Self {
        Self(f32::NAN)
    }
}

/// The cell data texture a grid's drawing child is painted from.
#[derive(Component, Debug)]
pub(super) struct CellDataImage(Handle<Image>);

/// A part a grid's drawing needs that was not found while rebuilding or updating it.
#[derive(Debug)]
enum MissingDrawingPart {
    GlyphFonts,
    FontAtlases,
    Grid,
    DirtyCells,
    Assets { asset_type: &'static str },
    CellDataImage,
    CellData,
    Material,
    ScreenEffect,
}

impl fmt::Display for MissingDrawingPart {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::GlyphFonts => write!(formatter, "the GlyphFonts resource is missing"),
            Self::FontAtlases => write!(formatter, "the FontAtlases resource is missing"),
            Self::Grid => write!(formatter, "the entity has no TerminalGrid component"),
            Self::DirtyCells => {
                write!(formatter, "the grid has no DirtyCells component")
            }
            Self::Assets { asset_type } => {
                write!(formatter, "the Assets<{asset_type}> resource is missing")
            }
            Self::CellDataImage => {
                write!(
                    formatter,
                    "a drawing's cell data image is not in Assets<Image>"
                )
            }
            Self::CellData => {
                write!(formatter, "a drawing's cell data image has no pixel data")
            }
            Self::Material => {
                write!(
                    formatter,
                    "a drawing's material is not in Assets<GridMaterial>"
                )
            }
            Self::ScreenEffect => write!(formatter, "the ScreenEffect resource is missing"),
        }
    }
}

impl std::error::Error for MissingDrawingPart {}

/// Everything needed to spawn one drawing child, gathered before the world is changed.
struct DrawingSpecification {
    pixel_size: UVec2,
    cell_data: Image,
    atlas: Handle<Image>,
    atlas_layout: AtlasLayout,
    glyph_count: u32,
}

/// Queues a drawing rebuild when a grid gets its font or its cells.
///
/// The work runs as a world command so that a second trigger for the same insert sees the first
/// one's child and replaces it instead of adding a duplicate.
pub fn queue_drawing_rebuild(on: On<Insert<(GridFont, TerminalGrid)>>, mut commands: Commands) {
    let grid_entity = on.entity;
    commands.queue(move |world: &mut World| rebuild_grid_drawing(world, grid_entity));
}

type ChangedGridData = (
    Entity,
    Ref<'static, TerminalGrid>,
    Mut<'static, DirtyCells>,
    Ref<'static, GridFont>,
    Option<&'static Children>,
);

type GridOrDirtyCellsChanged = Or<(
    Changed<TerminalGrid>,
    Changed<DirtyCells>,
    Changed<GridFont>,
)>;

/// The fonts a drawing reads glyph slots from and the atlases it adds first-drawn glyphs to.
#[derive(SystemParam)]
pub(super) struct DrawingFonts<'w> {
    glyph_fonts: Res<'w, GlyphFonts>,
    font_atlases: ResMut<'w, FontAtlases>,
}

type DrawingHandles = (
    &'static CellDataImage,
    &'static MeshMaterial2d<GridMaterial>,
);

/// Rewrites the changed cells of every grid whose cells changed, without respawning.
///
/// The cell data image and the material are flagged changed only when at least one byte really
/// differs, because Bevy re-uploads the whole texture whenever the image is flagged.
///
/// A grid whose drawing is missing or sized for other dimensions (it was resized, or could not
/// be drawn before) gets a full rebuild queued instead.
///
/// A glyph drawn for the first time is added to the font's atlas here.
///
/// # Errors
///
/// Returns an error when a drawing's image or material is gone from its asset collection.
pub(super) fn sync_changed_grids(
    mut grids: Query<ChangedGridData, GridOrDirtyCellsChanged>,
    drawings: Query<DrawingHandles, With<GridDrawing>>,
    drawing_markers: Query<(), With<GridDrawing>>,
    mut fonts: DrawingFonts,
    mut images: ResMut<Assets<Image>>,
    mut materials: ResMut<Assets<GridMaterial>>,
    mut commands: Commands,
) -> Result {
    for (grid_entity, grid, mut dirty_cells, font, children) in &mut grids {
        let children = children.map(|children| &children[..]).unwrap_or_default();
        // The rebuild already cleared the drawing and warned when the missing font was set, and
        // this removes any drawing that is left, so the grid never shows stale glyphs. Not
        // rebuilding here avoids repeating the warning on every edit; a later
        // insert of a loaded font rebuilds the drawing.
        let (Some(loaded), Some(font_atlas)) = (
            fonts.glyph_fonts.get(&font),
            fonts.font_atlases.get_mut(&font),
        ) else {
            despawn_drawings(children, &drawing_markers, commands.reborrow());
            continue;
        };
        // Same reasoning for a grid that cannot be drawn: the rebuild already warned once, and
        // rebuilding would warn again on every edit. Resizing it to a drawable size changes the
        // grid, which passes this check and queues a rebuild below.
        if undrawable_grid_problem(&grid).is_some() {
            despawn_drawings(children, &drawing_markers, commands.reborrow());
            continue;
        }
        // A font replaced in place fires no Insert, so rebuild here. A newly added font is
        // already covered by the Insert observer.
        if font.is_changed() && !font.is_added() {
            commands.queue(move |world: &mut World| rebuild_grid_drawing(world, grid_entity));
            continue;
        }
        let Some((cell_data, material)) = matching_drawing(children, &grid, &drawings, &images)
        else {
            commands.queue(move |world: &mut World| rebuild_grid_drawing(world, grid_entity));
            continue;
        };
        // Draining the list must not flag it changed, or this would run every frame.
        let grid_replaced = dirty_cells.drawn_grid_serial() != grid.serial();
        let taken_cells = dirty_cells.bypass_change_detection().take();
        dirty_cells
            .bypass_change_detection()
            .set_drawn_grid_serial(grid.serial());
        let dirty_cells = effective_dirty_cells(
            grid.is_changed(),
            dirty_cells.is_changed(),
            grid_replaced,
            taken_cells,
        );
        let written = write_cell_data(
            &grid,
            loaded,
            font_atlas,
            &dirty_cells,
            &cell_data.0,
            &mut images,
        )?;
        if written {
            flag_modified(&mut images, &cell_data.0, MissingDrawingPart::CellDataImage)?;
            flag_modified(&mut materials, &material.0, MissingDrawingPart::Material)?;
        }
    }
    Ok(())
}

fn despawn_drawings(
    children: &[Entity],
    drawing_markers: &Query<(), With<GridDrawing>>,
    mut commands: Commands,
) {
    for &child in children {
        if drawing_markers.contains(child) {
            commands.entity(child).despawn();
        }
    }
}

/// The grid's only drawing child, if it exists and its cell data has the grid's size.
///
/// Grids may have children that are not drawings.
fn matching_drawing<'a>(
    children: &[Entity],
    grid: &TerminalGrid,
    drawings: &'a Query<DrawingHandles, With<GridDrawing>>,
    images: &Assets<Image>,
) -> Option<(&'a CellDataImage, &'a MeshMaterial2d<GridMaterial>)> {
    let mut found = children
        .iter()
        .filter_map(|&child| drawings.get(child).ok());
    let drawing = found.next()?;
    if found.next().is_some() {
        return None;
    }
    let image = images.get(&drawing.0.0)?;
    let drawn_size = UVec2::new(image.width(), image.height());
    (drawn_size == UVec2::new(grid.width(), grid.height())).then_some(drawing)
}

/// Writes the wanted cells into the cell data image without flagging it changed.
///
/// Returns whether any byte differed.
fn write_cell_data(
    grid: &TerminalGrid,
    loaded: &LoadedFont,
    font_atlas: &mut FontAtlas,
    dirty_cells: &PendingCells,
    cell_data: &Handle<Image>,
    images: &mut Assets<Image>,
) -> Result<bool, MissingDrawingPart> {
    let image = images
        .get_mut_untracked(cell_data)
        .ok_or(MissingDrawingPart::CellDataImage)?;
    let data = image.data.as_mut().ok_or(MissingDrawingPart::CellData)?;
    Ok(sync_cell_data(grid, loaded, font_atlas, dirty_cells, data))
}

/// One cell to draw in place of the grid's own cell at `index`.
///
/// The grid keeps its own cell; only the GPU copy differs. `index` counts cells row by row from
/// the top left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct CellPatch {
    pub(super) index: usize,
    pub(super) cell: super::grid::Cell,
}

/// The seam between grid cells and the GPU copy that lets code draw a cell other than the one the
/// grid holds, with nothing to undo in the grid.
///
/// [`patch`](Self::patch) packs the given cells into the drawing's cell data exactly like normal
/// drawing does (so a patched glyph still gets its atlas spot), and flags the texture for upload
/// only when a byte really changed. To undo a patch, patch the same index with the grid's own
/// cell. A patch is not remembered: a later redraw of that cell (the cell was edited, or the
/// drawing was rebuilt) writes the grid's own value again, so a caller that wants a patch to stay
/// patches every frame, after [`TerminalSystems::SyncGrids`](super::TerminalSystems::SyncGrids)
/// in `PostUpdate`. The cell effects use this; a later per-cell
/// overrides feature can reuse it.
///
/// This is visible across the terminal module only, because its fields use module-private types.
#[derive(SystemParam)]
pub(super) struct CellPatcher<'w, 's> {
    glyph_fonts: Res<'w, GlyphFonts>,
    font_atlases: ResMut<'w, FontAtlases>,
    images: ResMut<'w, Assets<Image>>,
    materials: ResMut<'w, Assets<GridMaterial>>,
    drawings: Query<'w, 's, DrawingHandles, With<GridDrawing>>,
}

impl CellPatcher<'_, '_> {
    /// Draws each patch's cell at its index on the drawing of `grid`, which has the font `font`
    /// and the entity children `children`. Returns whether any byte changed.
    ///
    /// A grid with no drawing that matches its size yet, or whose font is not loaded, has nothing
    /// to patch: the plain redraw (which logs its own warning for a missing font) comes first, and
    /// the caller patches again on the next frame. Indices past the grid's cells are ignored.
    ///
    /// # Errors
    ///
    /// Returns an error when the drawing's image or material is gone from its asset collection.
    pub(super) fn patch(
        &mut self,
        grid: &TerminalGrid,
        font: &GridFont,
        children: Option<&Children>,
        patches: &[CellPatch],
    ) -> Result<bool> {
        let (Some(loaded), Some(font_atlas)) =
            (self.glyph_fonts.get(font), self.font_atlases.get_mut(font))
        else {
            return Ok(false);
        };
        let children = children.map(|children| &children[..]).unwrap_or_default();
        let Some((cell_data, material)) =
            matching_drawing(children, grid, &self.drawings, &self.images)
        else {
            return Ok(false);
        };
        let image = self
            .images
            .get_mut_untracked(&cell_data.0)
            .ok_or(MissingDrawingPart::CellDataImage)?;
        let data = image.data.as_mut().ok_or(MissingDrawingPart::CellData)?;
        let mut any_byte_changed = false;
        // A wide continuation draws the right half of the glyph of the cell to its left, so it
        // needs the patched lead when there is one. An effect that swaps a lead's glyph thus
        // swaps both halves together.
        let grid_cells = grid.cells();
        let row_width = grid.width() as usize;
        // Only patches of wide cells need a look at their neighbors, so a layer without wide
        // pairs takes no extra work.
        let has_wide_patch = patches
            .iter()
            .any(|patch| patch.cell.width() != CellWidth::Single);
        for patch in patches {
            let grid_left = left_of(grid_cells, patch.index, row_width);
            let left = match grid_left {
                Some(_) if has_wide_patch && patch.cell.width() == CellWidth::WideContinuation => {
                    patch_cell_at(patches, patch.index - 1).or(grid_left)
                }
                other => other,
            };
            any_byte_changed |=
                rewrite_cell(data, patch.index, &patch.cell, left, loaded, font_atlas);
        }
        if has_wide_patch {
            // A patched lead whose continuation is not patched still moves the continuation's
            // half, so it is repacked from the grid's own cell.
            for lead_patch in patches
                .iter()
                .filter(|patch| patch.cell.width() == CellWidth::WideLead)
            {
                let next_index = lead_patch.index + 1;
                let in_row = row_width != 0 && next_index % row_width != 0;
                if !in_row || patch_cell_at(patches, next_index).is_some() {
                    continue;
                }
                if let Some(next) = grid_cells.get(next_index) {
                    any_byte_changed |= rewrite_cell(
                        data,
                        next_index,
                        next,
                        Some(&lead_patch.cell),
                        loaded,
                        font_atlas,
                    );
                }
            }
        }
        if any_byte_changed {
            flag_modified(
                &mut self.images,
                &cell_data.0,
                MissingDrawingPart::CellDataImage,
            )?;
            flag_modified(
                &mut self.materials,
                &material.0,
                MissingDrawingPart::Material,
            )?;
        }
        Ok(any_byte_changed)
    }
}

/// Flags the asset changed so the renderer picks it up (see Bevy's `TilemapChunk`, which does
/// the same for its tile data image and material).
fn flag_modified<AssetType: Asset>(
    assets: &mut Assets<AssetType>,
    handle: &Handle<AssetType>,
    missing: MissingDrawingPart,
) -> Result<(), MissingDrawingPart> {
    assets
        .get_mut(handle)
        .map(AssetMut::into_inner)
        .map(|_| ())
        .ok_or(missing)
}

/// Decides which cells to redraw. A grid that changed without its dirty list changing was
/// edited behind the writer's back (replaced, or mutated directly), so the list cannot be trusted.
/// A grid that is not the one last drawn (`grid_replaced`, from the serials) was assigned a new
/// grid, so the list is wrong even when a writer also edited it in the same frame.
fn effective_dirty_cells(
    grid_changed: bool,
    dirty_cells_changed: bool,
    grid_replaced: bool,
    taken_cells: PendingCells,
) -> PendingCells {
    if grid_replaced || (grid_changed && !dirty_cells_changed) {
        PendingCells::All
    } else {
        taken_cells
    }
}

/// Brings the cell data bytes up to date and reports whether any byte differed.
fn sync_cell_data(
    grid: &TerminalGrid,
    loaded: &LoadedFont,
    font_atlas: &mut FontAtlas,
    dirty_cells: &PendingCells,
    data: &mut Vec<u8>,
) -> bool {
    match dirty_cells {
        PendingCells::All => replace_all_cell_data(grid, loaded, font_atlas, data),
        PendingCells::Indices(indices) => {
            rewrite_dirty_cell_data(grid, loaded, font_atlas, indices, data)
        }
    }
}

fn replace_all_cell_data(
    grid: &TerminalGrid,
    loaded: &LoadedFont,
    font_atlas: &mut FontAtlas,
    data: &mut Vec<u8>,
) -> bool {
    let wanted = pack_cells(grid.cells(), grid.width() as usize, loaded, font_atlas);
    if wanted == *data {
        return false;
    }
    *data = wanted;
    true
}

fn rewrite_dirty_cell_data(
    grid: &TerminalGrid,
    loaded: &LoadedFont,
    font_atlas: &mut FontAtlas,
    indices: &[usize],
    data: &mut [u8],
) -> bool {
    let mut any_byte_changed = false;
    for &cell_index in indices {
        // Out-of-range indices cannot come from `set`, so they are ignored.
        let Some(cell) = grid.cells().get(cell_index) else {
            continue;
        };
        let row_width = grid.width() as usize;
        let left = left_of(grid.cells(), cell_index, row_width);
        any_byte_changed |= rewrite_cell(data, cell_index, cell, left, loaded, font_atlas);
        // A wide lead and its continuation draw two halves of one glyph, so the next cell is
        // repacked when this one is a lead, and also when it is a stored continuation, so a stale
        // right half never stays. A cell in the last column has no next cell in its row.
        let next_index = cell_index + 1;
        if row_width != 0
            && next_index % row_width != 0
            && let Some(next) = grid.cells().get(next_index)
            && (cell.width() == CellWidth::WideLead || next.width() == CellWidth::WideContinuation)
        {
            any_byte_changed |=
                rewrite_cell(data, next_index, next, Some(cell), loaded, font_atlas);
        }
    }
    any_byte_changed
}

/// The cell left of `index` in the same row of a grid `row_width` cells wide, or `None` at the
/// start of a row, where the previous cell belongs to the row above.
fn left_of(cells: &[Cell], index: usize, row_width: usize) -> Option<&Cell> {
    if row_width == 0 || index.is_multiple_of(row_width) {
        return None;
    }
    cells.get(index - 1)
}

/// The cell of the patch for `index`, if the patches have one.
fn patch_cell_at(patches: &[CellPatch], index: usize) -> Option<&Cell> {
    patches
        .iter()
        .find(|patch| patch.index == index)
        .map(|patch| &patch.cell)
}

/// Rebuilds the drawing of every grid that uses one of `fonts`, after those fonts finished
/// loading. Grids that waited for a pending font get their drawing now; grids of a failed font
/// warn once. Every grid is tried, and the first error is returned.
pub(super) fn rebuild_grids_with_fonts(world: &mut World, fonts: &[GridFont]) -> Result {
    let grids: Vec<Entity> = world
        .query_filtered::<(Entity, &GridFont), With<TerminalGrid>>()
        .iter(world)
        .filter(|(_, font)| fonts.contains(font))
        .map(|(grid_entity, _)| grid_entity)
        .collect();
    let mut first_error = None;
    for grid_entity in grids {
        if let Err(error) = rebuild_grid_drawing(world, grid_entity) {
            first_error.get_or_insert(error);
        }
    }
    first_error.map_or(Ok(()), Err)
}

/// Counts drawing rebuilds when a test registers it, so tests can see a rebuild that leaves no
/// visible trace (an undrawable grid has no drawing).
#[cfg(test)]
#[derive(Resource, Default)]
struct RebuildCount(u32);

fn rebuild_grid_drawing(world: &mut World, grid_entity: Entity) -> Result {
    #[cfg(test)]
    if let Some(mut count) = world.get_resource_mut::<RebuildCount>() {
        count.0 += 1;
    }
    match plan_drawing_rebuild(world, grid_entity)? {
        DrawingRebuild::ClearDrawing => despawn_drawing_children(world, grid_entity),
        DrawingRebuild::Replace(specification) => {
            despawn_drawing_children(world, grid_entity);
            spawn_drawing(world, grid_entity, *specification)?;
            // The new drawing already shows every cell. Bypassing change detection keeps the
            // list from looking edited. The grid's own insert still makes the next sync treat
            // it as All; that only compares identical bytes and uploads nothing.
            let grid_serial = world
                .get::<TerminalGrid>(grid_entity)
                .ok_or(MissingDrawingPart::Grid)?
                .serial();
            let mut dirty_cells = world
                .get_mut::<DirtyCells>(grid_entity)
                .ok_or(MissingDrawingPart::DirtyCells)?;
            dirty_cells
                .bypass_change_detection()
                .mark_clean_for(grid_serial);
        }
    }
    Ok(())
}

fn assets_mut<AssetType: Asset>(
    world: &mut World,
) -> Result<Mut<'_, Assets<AssetType>>, MissingDrawingPart> {
    world
        .get_resource_mut::<Assets<AssetType>>()
        .ok_or(MissingDrawingPart::Assets {
            asset_type: std::any::type_name::<AssetType>(),
        })
}

fn spawn_drawing(
    world: &mut World,
    grid_entity: Entity,
    specification: DrawingSpecification,
) -> Result<(), MissingDrawingPart> {
    let cell_data = assets_mut::<Image>(world)?.add(specification.cell_data);
    let effects = effects_in_world(world, grid_entity).ok_or(MissingDrawingPart::ScreenEffect)?;
    let material = assets_mut::<GridMaterial>(world)?.add(
        GridMaterial::new(
            specification.atlas,
            cell_data.clone(),
            &specification.atlas_layout,
            specification.glyph_count,
        )
        .with_effects(effects),
    );
    let mesh =
        assets_mut::<Mesh>(world)?.add(Rectangle::from_size(specification.pixel_size.as_vec2()));
    let offset = world
        .get::<LayerOffset>(grid_entity)
        .map_or(Vec2::ZERO, LayerOffset::effective_pixels);
    world.spawn((
        ChildOf(grid_entity),
        rebuilt_child(),
        GridDrawing,
        // The grid entity is what picking reports; the mesh must not be hit by mesh picking.
        Pickable::IGNORE,
        DrawnDepth::default(),
        CellDataImage(cell_data),
        Mesh2d(mesh),
        MeshMaterial2d(material),
        Transform::from_translation(offset_drawing_translation(specification.pixel_size, offset)),
        Visibility::Inherited,
    ));
    Ok(())
}

fn despawn_drawing_children(world: &mut World, grid_entity: Entity) {
    let Some(children) = world.get::<Children>(grid_entity) else {
        return;
    };
    let mut drawing_children = Vec::new();
    for &child in children {
        if world.get::<GridDrawing>(child).is_some() {
            drawing_children.push(child);
        }
    }
    for child in drawing_children {
        world.despawn(child);
    }
}

enum DrawingRebuild {
    Replace(Box<DrawingSpecification>),
    /// The grid cannot be drawn at all, so a stale drawing must not stay on screen.
    ClearDrawing,
}

/// Decides what a rebuild does with the grid's drawing.
///
/// Packing the grid's cells adds any glyph the font's atlas does not hold yet.
fn plan_drawing_rebuild(
    world: &mut World,
    grid_entity: Entity,
) -> Result<DrawingRebuild, MissingDrawingPart> {
    world
        .try_resource_scope::<FontAtlases, _>(|world, mut font_atlases| {
            plan_with_atlases(world, grid_entity, &mut font_atlases)
        })
        .ok_or(MissingDrawingPart::FontAtlases)?
}

/// A grid missing its font or cells component is normal while components arrive one at a time
/// (savestate load), because the later insert triggers another rebuild.
fn plan_with_atlases(
    world: &World,
    grid_entity: Entity,
    font_atlases: &mut FontAtlases,
) -> Result<DrawingRebuild, MissingDrawingPart> {
    let glyph_fonts = world
        .get_resource::<GlyphFonts>()
        .ok_or(MissingDrawingPart::GlyphFonts)?;
    let (Some(grid), Some(font)) = (
        world.get::<TerminalGrid>(grid_entity),
        world.get::<GridFont>(grid_entity),
    ) else {
        return Ok(DrawingRebuild::ClearDrawing);
    };
    if let Some(problem) = undrawable_grid_problem(grid) {
        if !awaits_sizing(world, grid_entity, grid) {
            warn!("grid {grid_entity} is not drawn: {problem}");
        }
        return Ok(DrawingRebuild::ClearDrawing);
    }
    let (Some(loaded), Some(font_atlas)) = (glyph_fonts.get(font), font_atlases.get_mut(font))
    else {
        // A font that is still loading is normal at startup; the grid is rebuilt when it is ready.
        if glyph_fonts.status(font) != FontStatus::Pending {
            warn!(
                "font {} is not loaded; grid {grid_entity} is not drawn",
                font.name()
            );
        }
        return Ok(DrawingRebuild::ClearDrawing);
    };
    let Some(specification) = drawing_specification(grid, loaded, font_atlas) else {
        warn!("grid {grid_entity} is not drawn: its pixel size overflows");
        return Ok(DrawingRebuild::ClearDrawing);
    };
    Ok(DrawingRebuild::Replace(Box::new(specification)))
}

/// Whether a zero-sided grid is a panel or highlight layer that starts empty on purpose.
///
/// Those layers are sized in `PostUpdate`, after the rebuild queued at spawn, so the zero side is
/// expected and a later rebuild draws them. A bare zero-sized grid is still a caller mistake.
fn awaits_sizing(world: &World, grid_entity: Entity, grid: &TerminalGrid) -> bool {
    let has_zero_side = grid.width() == 0 || grid.height() == 0;
    has_zero_side
        && (world.get::<Panel>(grid_entity).is_some()
            || world.get::<HighlightLayer>(grid_entity).is_some())
}

/// Why a grid cannot be drawn, or `None` if it can.
///
/// The GPU rejects zero-sized textures, and the side cap keeps a corrupt savestate from
/// allocating a huge cell data texture.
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

/// `None` when the pixel size overflows, which only a corrupt savestate can produce, or when
/// the grid's cell count does not match its size.
fn drawing_specification(
    grid: &TerminalGrid,
    loaded: &LoadedFont,
    font_atlas: &mut FontAtlas,
) -> Option<DrawingSpecification> {
    let pixel_size = grid_pixel_size(grid, loaded.cell_size())?;
    let packed_data = packed_cell_data(grid, loaded, font_atlas)?;
    // Read after packing: packing may have grown the atlas.
    Some(DrawingSpecification {
        pixel_size,
        cell_data: cell_data_image(grid.width(), grid.height(), packed_data),
        atlas: font_atlas.image().clone(),
        atlas_layout: *font_atlas.layout(),
        glyph_count: font_atlas.glyph_capacity(),
    })
}

fn grid_pixel_size(grid: &TerminalGrid, cell_size: UVec2) -> Option<UVec2> {
    Some(UVec2::new(
        grid.width().checked_mul(cell_size.x)?,
        grid.height().checked_mul(cell_size.y)?,
    ))
}

/// Marks the material of every drawing whose world z changed, so the renderer sorts it again at
/// its new depth (see [`DrawnDepth`]). One instance runs for each material that has drawings:
/// the grid material and the glyph material.
pub(super) fn refresh_moved_drawing_depths<MaterialType: Material2d>(
    mut drawings: Query<
        (
            &GlobalTransform,
            &mut DrawnDepth,
            &MeshMaterial2d<MaterialType>,
        ),
        Changed<GlobalTransform>,
    >,
    mut materials: ResMut<Assets<MaterialType>>,
) {
    for (global_transform, mut drawn_depth, material) in &mut drawings {
        let depth = global_transform.translation().z;
        if drawn_depth.0 == depth {
            continue;
        }
        let first_sight = drawn_depth.0.is_nan();
        drawn_depth.0 = depth;
        // A new drawing's material is queued fresh at its first depth.
        if first_sight {
            continue;
        }
        // Only the Modified event matters; the material's contents stay the same.
        if let Some(material_asset) = materials.get_mut(&material.0) {
            material_asset.into_inner();
        }
    }
}

/// A mesh is centered on its entity, so the drawing sits half the grid size right of and below
/// the grid entity, which marks the grid's top-left corner.
fn drawing_translation(pixel_size: UVec2) -> Vec3 {
    let half = pixel_size.as_vec2() / 2.0;
    Vec3::new(half.x, -half.y, 0.0)
}

/// [`drawing_translation`] moved by a layer's pixel offset (x right, y down).
fn offset_drawing_translation(pixel_size: UVec2, offset: Vec2) -> Vec3 {
    drawing_translation(pixel_size) + Vec3::new(offset.x, -offset.y, 0.0)
}

/// Keeps every drawing child at its layer's [`LayerOffset`], and at the right place for the
/// layer's current pixel size. Runs before transform propagation. Writes only when the wanted
/// translation differs, so unchanged drawings are not flagged changed.
pub(super) fn apply_layer_offsets(
    layers: Query<(&TerminalGrid, &GridFont, Option<&LayerOffset>)>,
    mut drawings: Query<(&ChildOf, &mut Transform), With<GridDrawing>>,
    fonts: Res<GlyphFonts>,
) {
    for (parent, mut transform) in &mut drawings {
        let Ok((grid, font, offset)) = layers.get(parent.parent()) else {
            continue;
        };
        let Some(pixel_size) = fonts
            .get(font)
            .and_then(|loaded| grid_pixel_size(grid, loaded.cell_size()))
        else {
            continue;
        };
        let offset = offset.map_or(Vec2::ZERO, LayerOffset::effective_pixels);
        let wanted = offset_drawing_translation(pixel_size, offset);
        if transform.translation != wanted {
            transform.translation = wanted;
        }
    }
}

/// Registers the copy of changed cells to the drawings in `PostUpdate`, in
/// [`TerminalSystems::SyncGrids`](super::TerminalSystems::SyncGrids).
pub(super) fn add_grid_sync_systems(app: &mut App) {
    app.add_systems(
        PostUpdate,
        sync_changed_grids.in_set(super::TerminalSystems::SyncGrids),
    );
}

/// Saves [`LayerOffset`] with savestates and keeps drawings at their layer's offset.
pub(super) fn add_layer_offset_systems(app: &mut App) {
    app.register_saved_component::<LayerOffset>().add_systems(
        PostUpdate,
        apply_layer_offsets.before(bevy::transform::TransformSystems::Propagate),
    );
}

/// The cell data bytes of the whole grid, rows top-down, or `None` if the grid's cell count does
/// not match its size.
fn packed_cell_data(
    grid: &TerminalGrid,
    loaded: &LoadedFont,
    font_atlas: &mut FontAtlas,
) -> Option<Vec<u8>> {
    grid.is_consistent()
        .then(|| pack_cells(grid.cells(), grid.width() as usize, loaded, font_atlas))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::{cell_data::CELL_BYTES, font::roomy_test_font_with_atlas, grid::Cell};

    #[test]
    fn the_left_neighbor_stops_at_the_start_of_a_row() {
        let cells = [Cell::default(); 6];
        assert!(left_of(&cells, 0, 3).is_none());
        assert!(left_of(&cells, 3, 3).is_none());
        assert!(left_of(&cells, 4, 3).is_some());
        assert!(left_of(&cells, 1, 0).is_none());
    }

    struct WideOnly;

    impl crate::terminal::glyph_generator::GlyphGenerator for WideOnly {
        fn draw_glyph(
            &self,
            character: char,
            pixels: &mut crate::terminal::glyph_generator::GlyphPixels,
        ) -> bool {
            if character == '中' {
                pixels.rgba_bytes_mut().fill(9);
            }
            character == '中'
        }
    }

    #[test]
    fn marking_only_a_wide_lead_dirty_repacks_its_continuation_too() {
        use crate::terminal::{cell_style::WideCharacters, grid::GridCanvas};

        let limits = crate::terminal::atlas::AtlasLimits {
            maximum_dimension: 64,
            maximum_layers: 2,
        };
        let (font, mut atlas) = crate::terminal::font::test_generated_font_with_atlas(
            UVec2::new(2, 2),
            &[Some('a'), Some('?')],
            std::sync::Arc::new(WideOnly),
            limits,
            None,
        );
        let blank_cell = Cell::new(' ', Color::WHITE, Color::BLACK);
        let mut canvas =
            GridCanvas::new(2, 1, blank_cell).with_wide_characters(WideCharacters::TwoCells);
        canvas.set(IVec2::ZERO, Cell::new('中', Color::WHITE, Color::BLACK));
        let grid = TerminalGrid::from(canvas);
        // The bytes start as if the pair were two blanks, so both halves are stale.
        let mut data = pack_cells(&[blank_cell, blank_cell], 2, &font, &mut atlas);
        assert!(rewrite_dirty_cell_data(
            &grid,
            &font,
            &mut atlas,
            &[0],
            &mut data
        ));
        let right = atlas.spot_for_half(&font, '中', crate::terminal::font_atlas::GlyphHalf::Right);
        assert_eq!(data[CELL_BYTES], u8::try_from(right).unwrap());
    }

    /// The fallback glyph '?' is sheet slot 4 and atlas spot 0; other glyphs get spots in the
    /// order a test first draws them.
    fn test_font() -> (LoadedFont, FontAtlas) {
        let slots = [
            Some('a'),
            Some('b'),
            Some('c'),
            Some('d'),
            Some('?'),
            Some('█'),
        ];
        roomy_test_font_with_atlas(&slots, '?')
    }

    fn plain_cell(glyph: char) -> Cell {
        Cell::new(glyph, Color::WHITE, Color::BLACK)
    }

    fn glyph_spots(data: &[u8]) -> Vec<u8> {
        data.chunks(CELL_BYTES).map(|texel| texel[0]).collect()
    }

    fn background_bytes(data: &[u8]) -> Vec<&[u8]> {
        data.chunks(CELL_BYTES).map(|texel| &texel[8..12]).collect()
    }

    #[test]
    fn cells_keep_the_grids_top_down_order() {
        let mut grid = TerminalGrid::new(2, 2, Cell::default());
        grid.set(IVec2::new(0, 0), plain_cell('a'));
        grid.set(IVec2::new(1, 0), plain_cell('b'));
        grid.set(IVec2::new(0, 1), plain_cell('c'));
        grid.set(IVec2::new(1, 1), plain_cell('d'));
        let (font, mut atlas) = test_font();
        let data = packed_cell_data(&grid, &font, &mut atlas).unwrap();
        assert_eq!(glyph_spots(&data), vec![1, 2, 3, 4]);
    }

    #[test]
    fn cells_carry_their_foreground_and_background_bytes() {
        let cell = Cell::new(
            'a',
            Color::srgba_u8(1, 2, 3, 4),
            Color::srgba_u8(5, 6, 7, 8),
        );
        let grid = TerminalGrid::new(1, 1, cell);
        let (font, mut atlas) = test_font();
        let data = packed_cell_data(&grid, &font, &mut atlas).unwrap();
        assert_eq!(&data[4..8], &[1, 2, 3, 4]);
        assert_eq!(&data[8..12], &[5, 6, 7, 8]);
    }

    #[test]
    fn inconsistent_grid_draws_nothing() {
        let mut grid = TerminalGrid::new(2, 2, Cell::default());
        grid.truncate_cells_for_test();
        let (font, mut atlas) = test_font();
        assert!(packed_cell_data(&grid, &font, &mut atlas).is_none());
        assert!(drawing_specification(&grid, &font, &mut atlas).is_none());
        assert!(undrawable_grid_problem(&grid).is_some());
    }

    #[test]
    fn zero_sized_grids_are_not_drawn() {
        assert!(undrawable_grid_problem(&TerminalGrid::new(0, 5, Cell::default())).is_some());
        assert!(undrawable_grid_problem(&TerminalGrid::new(5, 0, Cell::default())).is_some());
    }

    #[test]
    fn only_empty_panel_and_highlight_layers_await_sizing() {
        let mut world = World::new();
        let empty = || TerminalGrid::new(0, 0, Cell::default());
        let panel = world.spawn((Panel::default(), empty())).id();
        let highlight = world.spawn((HighlightLayer::over(panel), empty())).id();
        let plain = world.spawn(empty()).id();
        let oversized_panel = world
            .spawn((
                Panel::default(),
                TerminalGrid::new(MAXIMUM_DRAWN_GRID_SIDE + 1, 1, Cell::default()),
            ))
            .id();
        let awaits = |entity: Entity| {
            let grid = world.get::<TerminalGrid>(entity).expect("grid was spawned");
            awaits_sizing(&world, entity, grid)
        };
        assert!(awaits(panel));
        assert!(awaits(highlight));
        assert!(!awaits(plain));
        assert!(!awaits(oversized_panel));
    }

    #[test]
    fn grids_over_the_side_limit_are_not_drawn() {
        let too_wide = TerminalGrid::new(MAXIMUM_DRAWN_GRID_SIDE + 1, 1, Cell::default());
        assert!(undrawable_grid_problem(&too_wide).is_some());
        let at_limit = TerminalGrid::new(MAXIMUM_DRAWN_GRID_SIDE, 1, Cell::default());
        assert!(undrawable_grid_problem(&at_limit).is_none());
    }

    #[test]
    fn grid_with_a_missing_font_loses_its_stale_drawing() {
        use bevy::ecs::system::RunSystemOnce;

        let mut world = World::new();
        world.init_resource::<GlyphFonts>();
        world.init_resource::<FontAtlases>();
        world.init_resource::<Assets<Image>>();
        world.init_resource::<Assets<GridMaterial>>();
        let grid = world
            .spawn((
                TerminalGrid::new(2, 2, Cell::default()),
                GridFont::named("not-registered"),
            ))
            .id();
        let drawing = world.spawn((GridDrawing, ChildOf(grid))).id();
        let sync_result: Result = world.run_system_once(sync_changed_grids).unwrap();
        assert!(sync_result.is_ok());
        assert!(world.get_entity(drawing).is_err());
        assert!(world.get_entity(grid).is_ok());
    }

    #[test]
    fn a_layer_offset_moves_the_drawing_right_and_down() {
        let size = UVec2::new(640, 400);
        let base = drawing_translation(size);
        assert_eq!(offset_drawing_translation(size, Vec2::ZERO), base);
        assert_eq!(
            offset_drawing_translation(size, Vec2::new(-5.0, 3.0)),
            base + Vec3::new(-5.0, -3.0, 0.0)
        );
    }

    #[test]
    fn a_non_finite_layer_offset_counts_as_none() {
        assert_eq!(
            LayerOffset::new(Vec2::new(f32::NAN, 1.0)).effective_pixels(),
            Vec2::ZERO
        );
        assert_eq!(
            LayerOffset::new(Vec2::new(2.0, -1.0)).effective_pixels(),
            Vec2::new(2.0, -1.0)
        );
    }

    #[test]
    fn the_drawing_child_is_ignored_by_picking() {
        let mut world = World::new();
        world.init_resource::<Assets<Image>>();
        world.init_resource::<Assets<GridMaterial>>();
        world.init_resource::<Assets<Mesh>>();
        world.init_resource::<crate::terminal::ScreenEffect>();
        let grid = TerminalGrid::new(2, 2, Cell::default());
        let (font, mut atlas) = test_font();
        let specification = drawing_specification(&grid, &font, &mut atlas).unwrap();
        let grid_entity = world.spawn(grid).id();
        spawn_drawing(&mut world, grid_entity, specification).unwrap();
        let mut drawings = world.query_filtered::<&Pickable, With<GridDrawing>>();
        let pickable = drawings.single(&world).unwrap();
        assert_eq!(*pickable, Pickable::IGNORE);
    }

    #[test]
    fn rebuild_with_a_missing_font_clears_the_drawing() {
        let mut world = World::new();
        world.init_resource::<GlyphFonts>();
        world.init_resource::<FontAtlases>();
        let grid = world
            .spawn((
                TerminalGrid::new(2, 2, Cell::default()),
                GridFont::named("not-registered"),
            ))
            .id();
        let plan = plan_drawing_rebuild(&mut world, grid);
        assert!(matches!(plan, Ok(DrawingRebuild::ClearDrawing)));
    }

    #[test]
    fn a_grid_of_a_pending_font_appears_once_the_font_loads() {
        let mut world = World::new();
        world.init_resource::<GlyphFonts>();
        world.init_resource::<FontAtlases>();
        world.init_resource::<Assets<Image>>();
        world.init_resource::<Assets<GridMaterial>>();
        world.init_resource::<Assets<Mesh>>();
        world.init_resource::<crate::terminal::ScreenEffect>();
        let font = GridFont::named("late-font");
        let other_font = GridFont::named("other-font");
        let grid = world
            .spawn((TerminalGrid::new(2, 2, Cell::default()), font.clone()))
            .id();
        let other_grid = world
            .spawn((TerminalGrid::new(2, 2, Cell::default()), other_font))
            .id();
        world
            .resource_mut::<GlyphFonts>()
            .mark_pending_for_test(font.clone());
        assert!(matches!(
            plan_drawing_rebuild(&mut world, grid),
            Ok(DrawingRebuild::ClearDrawing)
        ));
        let drawing_count = |world: &mut World| {
            world
                .query_filtered::<(), With<GridDrawing>>()
                .iter(world)
                .count()
        };
        assert_eq!(drawing_count(&mut world), 0);

        let (loaded, atlas) = test_font();
        world
            .resource_mut::<GlyphFonts>()
            .insert_loaded_for_test(font.clone(), loaded);
        world
            .resource_mut::<FontAtlases>()
            .insert(font.clone(), atlas);
        rebuild_grids_with_fonts(&mut world, &[font]).unwrap();

        assert_eq!(drawing_count(&mut world), 1);
        let drawn_children = world.get::<Children>(grid).map(|children| children.len());
        assert_eq!(drawn_children, Some(1));
        assert!(world.get::<Children>(other_grid).is_none());
    }

    fn app_with_a_drawn_grid() -> App {
        let mut app = App::new();
        app.init_resource::<GlyphFonts>()
            .init_resource::<FontAtlases>()
            .init_resource::<Assets<Image>>()
            .init_resource::<Assets<GridMaterial>>()
            .init_resource::<Assets<Mesh>>()
            .init_resource::<crate::terminal::ScreenEffect>();
        add_grid_sync_systems(&mut app);
        let font = GridFont::named("sync-font");
        app.world_mut()
            .spawn((TerminalGrid::new(2, 1, plain_cell('a')), font.clone()));
        let (loaded, atlas) = test_font();
        app.world_mut()
            .resource_mut::<GlyphFonts>()
            .insert_loaded_for_test(font.clone(), loaded);
        app.world_mut()
            .resource_mut::<FontAtlases>()
            .insert(font.clone(), atlas);
        rebuild_grids_with_fonts(app.world_mut(), &[font]).unwrap();
        app.update();
        app
    }

    fn drawn_glyph_spots(app: &mut App) -> Vec<u8> {
        let world = app.world_mut();
        let handle = world
            .query::<&CellDataImage>()
            .single(world)
            .unwrap()
            .0
            .clone();
        let image = world.resource::<Assets<Image>>().get(&handle).unwrap();
        glyph_spots(image.data.as_ref().unwrap())
    }

    fn write_second_cell(mut grids: Query<&mut TerminalGrid>) {
        for mut grid in &mut grids {
            grid.set(IVec2::new(1, 0), plain_cell('d'));
        }
    }

    #[test]
    fn a_cell_written_in_update_is_drawn_after_one_update() {
        let mut app = app_with_a_drawn_grid();
        let before = drawn_glyph_spots(&mut app);
        app.add_systems(Update, write_second_cell);
        app.update();
        let after = drawn_glyph_spots(&mut app);
        assert_eq!(after[0], before[0]);
        assert_ne!(after[1], before[1]);
    }

    #[test]
    fn a_cell_written_in_post_update_before_the_sync_is_drawn_after_one_update() {
        let mut app = app_with_a_drawn_grid();
        let before = drawn_glyph_spots(&mut app);
        app.add_systems(
            PostUpdate,
            write_second_cell.before(crate::terminal::TerminalSystems::SyncGrids),
        );
        app.update();
        let after = drawn_glyph_spots(&mut app);
        assert_eq!(after[0], before[0]);
        assert_ne!(after[1], before[1]);
    }

    #[test]
    fn foreground_edit_changes_exactly_one_cell() {
        let (font, mut atlas) = test_font();
        let mut grid = TerminalGrid::new(3, 2, plain_cell('a'));
        let mut data = packed_cell_data(&grid, &font, &mut atlas).unwrap();
        let before = data.clone();
        grid.set(IVec2::new(1, 0), plain_cell('d'));

        let changed = sync_cell_data(
            &grid,
            &font,
            &mut atlas,
            &PendingCells::Indices(vec![1]),
            &mut data,
        );

        assert!(changed);
        let differing_cells: Vec<usize> = data
            .chunks(CELL_BYTES)
            .zip(before.chunks(CELL_BYTES))
            .enumerate()
            .filter(|(_, (now, then))| now != then)
            .map(|(cell_index, _)| cell_index)
            .collect();
        assert_eq!(differing_cells, vec![1]);
        assert_eq!(background_bytes(&data), background_bytes(&before));
        assert_eq!(glyph_spots(&data)[1], 2);
    }

    #[test]
    fn rewriting_identical_cells_changes_nothing() {
        let (font, mut atlas) = test_font();
        let grid = TerminalGrid::new(3, 2, plain_cell('a'));
        let mut data = packed_cell_data(&grid, &font, &mut atlas).unwrap();
        let some_indices = PendingCells::Indices(vec![0, 4]);
        assert!(!sync_cell_data(
            &grid,
            &font,
            &mut atlas,
            &some_indices,
            &mut data
        ));
        assert!(!sync_cell_data(
            &grid,
            &font,
            &mut atlas,
            &PendingCells::All,
            &mut data
        ));
    }

    #[test]
    fn out_of_range_dirty_indices_are_ignored() {
        let (font, mut atlas) = test_font();
        let grid = TerminalGrid::new(3, 2, plain_cell('a'));
        let mut data = packed_cell_data(&grid, &font, &mut atlas).unwrap();
        let before = data.clone();
        let stray = PendingCells::Indices(vec![6, 99]);
        assert!(!sync_cell_data(&grid, &font, &mut atlas, &stray, &mut data));
        assert_eq!(data, before);
    }

    #[test]
    fn full_redraw_replaces_differing_cells() {
        let (font, mut atlas) = test_font();
        let mut grid = TerminalGrid::new(3, 2, plain_cell('a'));
        let mut data = packed_cell_data(&grid, &font, &mut atlas).unwrap();
        grid.set(IVec2::ZERO, plain_cell('b'));
        assert!(sync_cell_data(
            &grid,
            &font,
            &mut atlas,
            &PendingCells::All,
            &mut data
        ));
        assert_eq!(glyph_spots(&data), vec![2, 1, 1, 1, 1, 1]);
    }

    #[test]
    fn a_changed_grid_with_an_unchanged_list_redraws_everything() {
        let taken = PendingCells::Indices(vec![3]);
        assert_eq!(
            effective_dirty_cells(true, false, false, taken.clone()),
            PendingCells::All
        );
        assert_eq!(
            effective_dirty_cells(true, true, false, taken.clone()),
            taken
        );
        assert_eq!(
            effective_dirty_cells(false, true, false, taken.clone()),
            taken
        );
        assert_eq!(
            effective_dirty_cells(false, false, false, PendingCells::All),
            PendingCells::All
        );
    }

    #[test]
    fn a_replaced_grid_redraws_everything_even_after_a_writer_edit() {
        let drawn = TerminalGrid::new(4, 4, plain_cell('a'));
        let mut dirty_cells = DirtyCells::default();
        dirty_cells.mark_clean_for(drawn.serial());
        // `*grid = other` and a writer edit in the same frame: the list holds one cell and
        // looks edited, but the grid is a different one.
        let mut replacement = TerminalGrid::new(4, 4, plain_cell('b'));
        replacement.set(IVec2::ZERO, plain_cell('c'));
        dirty_cells.record(0, 16);
        let grid_replaced = dirty_cells.drawn_grid_serial() != replacement.serial();
        assert!(grid_replaced);
        assert_eq!(
            effective_dirty_cells(true, true, grid_replaced, dirty_cells.take()),
            PendingCells::All
        );
        let copy = drawn.clone();
        let original_serial = drawn.serial();
        let copy_serial = copy.serial();
        assert_ne!(original_serial, copy_serial);
    }

    fn mesh_handle_ids(app: &mut App) -> Vec<AssetId<Mesh>> {
        let world = app.world_mut();
        world
            .query::<&Mesh2d>()
            .iter(world)
            .map(|mesh| mesh.0.id())
            .collect()
    }

    fn replace_font_in_place(mut fonts: Query<&mut GridFont>) {
        for mut font in &mut fonts {
            *font = GridFont::named("replacement-font");
        }
    }

    fn register_test_font(app: &mut App, font: &GridFont) {
        let (loaded, atlas) = test_font();
        app.world_mut()
            .resource_mut::<GlyphFonts>()
            .insert_loaded_for_test(font.clone(), loaded);
        app.world_mut()
            .resource_mut::<FontAtlases>()
            .insert(font.clone(), atlas);
    }

    #[test]
    fn a_font_replaced_in_place_rebuilds_the_drawing() {
        let mut app = app_with_a_drawn_grid();
        register_test_font(&mut app, &GridFont::named("replacement-font"));
        let before = mesh_handle_ids(&mut app);
        assert_eq!(before.len(), 1);
        app.add_systems(Update, replace_font_in_place);
        for _ in 0..3 {
            app.update();
        }
        let after = mesh_handle_ids(&mut app);
        assert_eq!(after.len(), 1);
        assert_ne!(before, after);
    }

    fn app_with_an_undrawable_grid() -> (App, Entity) {
        let mut app = App::new();
        app.init_resource::<GlyphFonts>()
            .init_resource::<FontAtlases>()
            .init_resource::<Assets<Image>>()
            .init_resource::<Assets<GridMaterial>>()
            .init_resource::<Assets<Mesh>>()
            .init_resource::<crate::terminal::ScreenEffect>()
            .init_resource::<RebuildCount>();
        add_grid_sync_systems(&mut app);
        app.add_observer(queue_drawing_rebuild);
        let font = GridFont::named("sync-font");
        register_test_font(&mut app, &font);
        let too_wide = MAXIMUM_DRAWN_GRID_SIDE + 1;
        let grid = app
            .world_mut()
            .spawn((TerminalGrid::new(too_wide, 1, plain_cell('a')), font))
            .id();
        app.update();
        (app, grid)
    }

    fn drawing_count(app: &mut App) -> usize {
        let world = app.world_mut();
        world
            .query_filtered::<(), With<GridDrawing>>()
            .iter(world)
            .count()
    }

    #[test]
    fn an_undrawable_grid_edited_every_frame_is_not_rebuilt_every_frame() {
        let (mut app, _) = app_with_an_undrawable_grid();
        let rebuilds_at_spawn = app.world().resource::<RebuildCount>().0;
        app.add_systems(Update, write_second_cell);
        for _ in 0..5 {
            app.update();
        }
        assert_eq!(app.world().resource::<RebuildCount>().0, rebuilds_at_spawn);
        assert_eq!(drawing_count(&mut app), 0);
    }

    // Regression guard: a grid that becomes drawable again must still get drawn.
    #[test]
    fn a_grid_resized_back_to_a_drawable_size_is_drawn() {
        let (mut app, grid) = app_with_an_undrawable_grid();
        app.add_systems(Update, write_second_cell);
        app.update();
        assert_eq!(drawing_count(&mut app), 0);
        *app.world_mut()
            .get_mut::<TerminalGrid>(grid)
            .expect("the grid still exists") = TerminalGrid::new(2, 1, plain_cell('a'));
        for _ in 0..3 {
            app.update();
        }
        assert_eq!(drawing_count(&mut app), 1);
        let drawn_mesh = mesh_handle_ids(&mut app);
        app.update();
        assert_eq!(mesh_handle_ids(&mut app), drawn_mesh);
    }

    // Regression guard: fix 1 and fix 2 together must not loop on an undrawable grid.
    #[test]
    fn a_font_replaced_in_place_on_an_undrawable_grid_does_not_loop() {
        let (mut app, _) = app_with_an_undrawable_grid();
        register_test_font(&mut app, &GridFont::named("replacement-font"));
        let rebuilds_at_spawn = app.world().resource::<RebuildCount>().0;
        app.add_systems(Update, replace_font_in_place);
        for _ in 0..5 {
            app.update();
        }
        assert_eq!(app.world().resource::<RebuildCount>().0, rebuilds_at_spawn);
        assert_eq!(drawing_count(&mut app), 0);
    }

    #[test]
    fn the_drawing_is_offset_to_the_top_left_corner() {
        assert_eq!(
            drawing_translation(UVec2::new(640, 400)),
            Vec3::new(320.0, -200.0, 0.0)
        );
    }

    #[test]
    fn pixel_size_multiplies_cells_by_cell_size() {
        let grid = TerminalGrid::new(80, 25, Cell::default());
        assert_eq!(
            grid_pixel_size(&grid, UVec2::new(8, 16)),
            Some(UVec2::new(640, 400))
        );
    }
}
