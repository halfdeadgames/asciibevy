//! Game state for automated tests: the `grid_text` and `loaded_fonts` driver checks and their
//! `game/grid_text` and `game/loaded_fonts` BRP methods. Built only with the `input_driver`
//! feature.
//!
//! `{"command":"expect","check":"loaded_fonts","arguments":{"font":"test-12x12"},"equals":705}` checks a
//! font's slot count and fails, listing the loaded fonts, when that font did not load.
//!
//! A drive script checks text with
//! `{"command":"expect","check":"grid_text","arguments":{"grid":"Test card","row":0,"column":0,"length":9},"equals":"Saiksistt"}`.
//! `column` defaults to 0 and `length` to the rest of the row. Grids are found by their `Name`.
//!
//! `{"command":"wait_until","check":"fonts_loaded"}` waits until every registered font has loaded
//! or failed; fonts with files load in the background for a few frames after startup.
//!
//! `{"command":"expect","check":"drawn_cells","arguments":{"grid":"Test card","row":0,"column":0,"length":9,"part":"foreground"},"equals":["#ff0000ff"]}`
//! reads cells as drawn after cell effects (also as the `game/drawn_cells` BRP method). `part` is
//! `glyphs` (default, a string), `foreground`, or `background` (lists of `#rrggbbaa`: lowercase
//! sRGB, 8 bits per channel, rounded). `column` and `length` default as in `grid_text`. The cells
//! are recomputed from the running zones at the time of the call. Whole-layer `LayerEffect` shader
//! tints are not included.
//!
//! `{"command":"expect","check":"stack_layers","arguments":{"stack":"Layer stack"},"equals":["Layer stack sky z=0.000000 visible","Layer stack box z=0.000977 hidden"]}`
//! lists a grid stack's layers bottom first, each as `name z=<world z> visible|hidden`. The z and
//! visibility come from the drawing child that the renderer really sorts and draws.
//!
//! `{"command":"expect","check":"atlas_stats","arguments":{"font":"atlas-noise-16x16","field":"gpu_matches"},"equals":true}`
//! reads one field of a font's glyph atlas. Without `field` the whole object is returned: `glyphs`,
//! `capacity`, `columns`, `rows_per_layer`, `layers`, `resizes`, `texture`, `gpu_texture`,
//! `waiting_writes`, `dropped_writes`, and `gpu_matches`. `waiting_writes` counts glyph writes
//! recorded and not yet on the GPU, in either world; `dropped_writes` counts writes the render
//! world gave up on. The render numbers are one frame old, and without a render app `gpu_texture`
//! is null and the render-world parts of `waiting_writes` and `dropped_writes` are 0.
//!
//! `{"command":"click","at":{"target":"grid_cell","grid":"Demo menu","row":6,"column":3}}` clicks
//! the screen center of that cell.

use asciibevy::{
    dev::{
        CellEffectZoneData, FontAtlas, FontAtlases, RenderedAtlasStates, TextureSize, drawn_cells,
        layer_offset_effective_pixels,
    },
    prelude::*,
};
use bevy::{
    color::ColorToPacked as _,
    prelude::*,
    remote::{BrpError, BrpResult, error_codes},
};
use bevy_input_driver::{DriverAppExt as _, DriverDescribe as _};
use serde::Deserialize;
use serde_json::{Value, json};

/// Registers the grid text check and BRP method with the input driver.
pub struct DriveChecksPlugin;

impl Plugin for DriveChecksPlugin {
    fn build(&self, app: &mut App) {
        app.add_check(
            "grid_text",
            grid_text_check.described("Text of one row of a grid found by name, or part of it"),
        )
        .add_remote_method(
            "game/grid_text",
            grid_text_method.described("Every grid as name, width, height, and rows of text"),
        )
        .add_check(
            "drawn_cells",
            drawn_cells_check
                .described("Glyphs or colors of a row range as drawn after cell effects"),
        )
        .add_remote_method(
            "game/drawn_cells",
            drawn_cells_method
                .described("The drawn_cells check with the parameters as its arguments"),
        )
        .add_target(
            "grid_cell",
            grid_cell_target.described("Window position of the center of one cell of a grid"),
        )
        .add_check(
            "loaded_fonts",
            loaded_fonts_check
                .described("Slot count of one loaded font, or the names of every loaded font"),
        )
        .add_remote_method(
            "game/loaded_fonts",
            loaded_fonts_method
                .described("Every loaded font as name, slots, cell_width, and cell_height"),
        )
        .add_check(
            "fonts_loaded",
            fonts_loaded_check
                .described("True once every registered font has loaded or failed to load"),
        )
        .add_check(
            "stack_layers",
            stack_layers_check
                .described("Layers of a grid stack, bottom first, with z and visibility"),
        )
        .add_remote_method(
            "game/stack_layers",
            stack_layers_method.described("Every grid stack as its name and its layer lines"),
        )
        .add_check(
            "atlas_stats",
            atlas_stats_check
                .described("One statistic of a font's glyph atlas, or all of them without field"),
        )
        .add_remote_method(
            "game/atlas_stats",
            atlas_stats_method.described("Every font's atlas statistics, sorted by font name"),
        );
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AtlasStatsArguments {
    font: String,
    field: Option<String>,
}

/// The field names of an atlas stats object, in the order they are listed in errors.
const ATLAS_STATS_FIELDS: [&str; 11] = [
    "glyphs",
    "capacity",
    "columns",
    "rows_per_layer",
    "layers",
    "resizes",
    "texture",
    "gpu_texture",
    "waiting_writes",
    "dropped_writes",
    "gpu_matches",
];

/// The numbers of one font's atlas, as the main world and the render world see them.
#[derive(Debug, Clone, PartialEq, Eq)]
struct AtlasStats {
    glyphs: u32,
    capacity: u32,
    columns: u32,
    rows_per_layer: u32,
    layers: u32,
    resizes: u32,
    texture: TextureSize,
    gpu_texture: Option<TextureSize>,
    /// Glyph writes recorded in either world and not yet on the GPU.
    waiting_writes: u32,
    /// Glyph writes the render world gave up on.
    dropped_writes: u32,
}

impl AtlasStats {
    /// Whether the GPU holds the texture the atlas should have, no write is still waiting, and
    /// none was dropped.
    fn gpu_matches(&self) -> bool {
        self.gpu_texture == Some(self.texture)
            && self.waiting_writes == 0
            && self.dropped_writes == 0
    }

    fn to_json(&self) -> Value {
        json!({
            "glyphs": self.glyphs,
            "capacity": self.capacity,
            "columns": self.columns,
            "rows_per_layer": self.rows_per_layer,
            "layers": self.layers,
            "resizes": self.resizes,
            "texture": texture_json(Some(self.texture)),
            "gpu_texture": texture_json(self.gpu_texture),
            "waiting_writes": self.waiting_writes,
            "dropped_writes": self.dropped_writes,
            "gpu_matches": self.gpu_matches(),
        })
    }

    /// One field's value, or the whole object when `field` is `None`.
    fn select(&self, field: Option<&str>) -> Result<Value, String> {
        let object = self.to_json();
        let Some(field) = field else {
            return Ok(object);
        };
        object.get(field).cloned().ok_or_else(|| {
            format!(
                "unknown field \"{field}\"; fields are: {}",
                ATLAS_STATS_FIELDS.join(", ")
            )
        })
    }
}

fn texture_json(size: Option<TextureSize>) -> Value {
    size.map_or(
        Value::Null,
        |size| json!({"width": size.width, "height": size.height, "layers": size.layers}),
    )
}

fn atlas_stats_of(atlas: &FontAtlas, rendered: Option<&RenderedAtlasStates>) -> AtlasStats {
    let layout = atlas.layout();
    let state = rendered.and_then(|states| states.get(atlas.image().id()));
    AtlasStats {
        glyphs: atlas.glyph_count(),
        capacity: atlas.glyph_capacity(),
        columns: layout.columns(),
        rows_per_layer: layout.rows_per_layer(),
        layers: layout.layer_count(),
        resizes: atlas.resize_count(),
        texture: TextureSize::of_layout(layout),
        gpu_texture: state.and_then(|state| state.texture),
        waiting_writes: atlas
            .pending_upload_count()
            .saturating_add(state.map_or(0, |state| state.waiting_writes)),
        dropped_writes: state.map_or(0, |state| state.dropped_writes),
    }
}

fn sorted_atlas_fonts(font_atlases: &FontAtlases) -> Vec<&str> {
    let mut names: Vec<&str> = font_atlases.iter().map(|(font, _)| font.name()).collect();
    names.sort_unstable();
    names
}

/// One atlas statistic of the named font, or the whole object without `field`.
fn atlas_stats_check(
    In(arguments): In<AtlasStatsArguments>,
    font_atlases: Res<FontAtlases>,
    rendered: Option<Res<RenderedAtlasStates>>,
) -> Result<Value> {
    let (_, atlas) = font_atlases
        .iter()
        .find(|(font, _)| font.name() == arguments.font)
        .ok_or_else(|| {
            format!(
                "font \"{}\" has no atlas; fonts with an atlas are: {}",
                arguments.font,
                sorted_atlas_fonts(&font_atlases).join(", ")
            )
        })?;
    Ok(atlas_stats_of(atlas, rendered.as_deref()).select(arguments.field.as_deref())?)
}

/// Every atlas as its stats object plus a `font` name, sorted by font name.
fn atlas_stats_method(
    In(_parameters): In<Option<Value>>,
    font_atlases: Res<FontAtlases>,
    rendered: Option<Res<RenderedAtlasStates>>,
) -> BrpResult {
    let mut entries: Vec<(&str, Value)> = font_atlases
        .iter()
        .map(|(font, atlas)| {
            let mut object = atlas_stats_of(atlas, rendered.as_deref()).to_json();
            object["font"] = json!(font.name());
            (font.name(), object)
        })
        .collect();
    entries.sort_unstable_by(|first, second| first.0.cmp(second.0));
    Ok(Value::Array(
        entries.into_iter().map(|(_, entry)| entry).collect(),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StackLayersArguments {
    stack: String,
}

/// The layers of the named stack, bottom first, as `name z=<world z> visible|hidden` strings.
fn stack_layers_check(
    In(arguments): In<StackLayersArguments>,
    stacks: Query<(&Name, &Children), With<GridStack>>,
    layers: Query<(&Name, &Children), With<TerminalGrid>>,
    drawings: Query<(&GlobalTransform, &InheritedVisibility), With<Mesh2d>>,
) -> Result<Value> {
    let mut matches = stacks
        .iter()
        .filter(|(name, _)| name.as_str() == arguments.stack);
    let (Some((_, children)), None) = (matches.next(), matches.next()) else {
        let mut names: Vec<&str> = stacks.iter().map(|(name, _)| name.as_str()).collect();
        names.sort_unstable();
        return Err(format!(
            "not exactly one stack named \"{}\"; stacks are: {}",
            arguments.stack,
            names.join(", ")
        )
        .into());
    };
    let lines = describe_layers(children, &layers, &drawings)?;
    Ok(json!(lines))
}

/// Every stack as `{name, layers}`, with the layers as in the `stack_layers` check.
fn stack_layers_method(
    In(_parameters): In<Option<Value>>,
    stacks: Query<(&Name, &Children), With<GridStack>>,
    layers: Query<(&Name, &Children), With<TerminalGrid>>,
    drawings: Query<(&GlobalTransform, &InheritedVisibility), With<Mesh2d>>,
) -> BrpResult {
    stacks
        .iter()
        .map(|(name, children)| {
            let lines =
                describe_layers(children, &layers, &drawings).map_err(|message| BrpError {
                    code: error_codes::INTERNAL_ERROR,
                    message,
                    data: None,
                })?;
            Ok(json!({ "name": name.as_str(), "layers": lines }))
        })
        .collect::<Result<Vec<Value>, BrpError>>()
        .map(Value::Array)
}

fn describe_layers(
    stack_children: &Children,
    layers: &Query<(&Name, &Children), With<TerminalGrid>>,
    drawings: &Query<(&GlobalTransform, &InheritedVisibility), With<Mesh2d>>,
) -> Result<Vec<String>, String> {
    stack_children
        .iter()
        .filter_map(|child| layers.get(child).ok())
        .map(|(name, layer_children)| {
            let (transform, visibility) = layer_children
                .iter()
                .find_map(|child| drawings.get(child).ok())
                .ok_or_else(|| format!("layer \"{name}\" has no drawing yet"))?;
            let shown = if visibility.get() {
                "visible"
            } else {
                "hidden"
            };
            Ok(format!("{name} z={:.6} {shown}", transform.translation().z))
        })
        .collect()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LoadedFontsArguments {
    font: Option<String>,
}

/// With `font`, that font's slot count; without it, the sorted names of every loaded font.
fn loaded_fonts_check(
    In(arguments): In<Option<LoadedFontsArguments>>,
    fonts: Res<GlyphFonts>,
) -> Result<Value> {
    let Some(wanted) = arguments.and_then(|arguments| arguments.font) else {
        return Ok(json!(sorted_font_names(&fonts)));
    };
    let loaded = fonts
        .iter()
        .find(|(font, _)| font.name() == wanted)
        .map(|(_, loaded)| json!(loaded.slots().len()))
        .ok_or_else(|| {
            format!(
                "font \"{wanted}\" is not loaded; loaded fonts are: {}",
                sorted_font_names(&fonts).join(", ")
            )
        })?;
    Ok(loaded)
}

/// True once no font is still loading. A font that failed counts as finished, so a script that
/// waits on this goes on and then reads `loaded_fonts` to see which fonts are really there.
fn fonts_loaded_check(fonts: Res<GlyphFonts>) -> bool {
    fonts.all_settled()
}

fn sorted_font_names(fonts: &GlyphFonts) -> Vec<&str> {
    let mut names: Vec<&str> = fonts.iter().map(|(font, _)| font.name()).collect();
    names.sort_unstable();
    names
}

/// Every loaded font as `{name, slots, cell_width, cell_height}`, sorted by name.
fn loaded_fonts_method(In(_parameters): In<Option<Value>>, fonts: Res<GlyphFonts>) -> BrpResult {
    let mut entries: Vec<(&str, Value)> = fonts
        .iter()
        .map(|(font, loaded)| {
            let entry = json!({
                "name": font.name(),
                "slots": loaded.slots().len(),
                "cell_width": loaded.cell_size().x,
                "cell_height": loaded.cell_size().y,
            });
            (font.name(), entry)
        })
        .collect();
    entries.sort_unstable_by(|first, second| first.0.cmp(second.0));
    Ok(Value::Array(
        entries.into_iter().map(|(_, entry)| entry).collect(),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GridTextArguments {
    grid: String,
    row: u32,
    #[serde(default)]
    column: u32,
    length: Option<u32>,
}

fn grid_text_check(
    In(arguments): In<GridTextArguments>,
    names: Query<(Entity, &Name), With<TerminalGrid>>,
    grids: Query<&TerminalGrid>,
) -> Result<Value> {
    let entity = find_grid_by_name(&names, &arguments.grid)?;
    let grid = grids
        .get(entity)
        .map_err(|problem| format!("grid \"{}\" cannot be read: {problem}", arguments.grid))?;
    let row = row_text(grid, arguments.row).ok_or_else(|| {
        format!(
            "row {} is outside grid \"{}\" (height {}) or the grid is inconsistent",
            arguments.row,
            arguments.grid,
            grid.height()
        )
    })?;
    let row_width = grid.width();
    let length = arguments
        .length
        .unwrap_or_else(|| row_width.saturating_sub(arguments.column));
    let end = arguments
        .column
        .checked_add(length)
        .filter(|end| *end <= row_width);
    let Some(end) = end else {
        return Err(format!(
            "column {} with length {length} goes past the row (width {row_width})",
            arguments.column
        )
        .into());
    };
    let text: String = row[arguments.column as usize..end as usize]
        .iter()
        .collect();
    Ok(Value::String(text))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DrawnCellsArguments {
    grid: String,
    row: u32,
    #[serde(default)]
    column: u32,
    length: Option<u32>,
    part: Option<String>,
}

/// The values of `part` that `drawn_cells` accepts.
const DRAWN_CELLS_PARTS: [&str; 3] = ["glyphs", "foreground", "background"];

type DrawnCellsGrids<'world, 'state> = Query<
    'world,
    'state,
    (
        Entity,
        &'static Name,
        &'static TerminalGrid,
        Option<&'static MapView>,
    ),
>;

/// A color as `#rrggbbaa`: lowercase hexadecimal sRGB, 8 bits per channel, rounded.
fn color_hex(color: Color) -> String {
    let [red, green, blue, alpha] = Srgba::from(color).to_u8_array();
    format!("#{red:02x}{green:02x}{blue:02x}{alpha:02x}")
}

/// The drawn cells of one row range as the `part` asks: a string of glyphs, or a list of colors.
fn drawn_cells_value(
    arguments: &DrawnCellsArguments,
    grids: &DrawnCellsGrids,
    zones: &Query<CellEffectZoneData>,
    cell_effects: &CellEffects,
) -> Result<Value, String> {
    let part = arguments.part.as_deref().unwrap_or("glyphs");
    if !DRAWN_CELLS_PARTS.contains(&part) {
        return Err(format!(
            "unknown part \"{part}\"; valid parts are: {}",
            DRAWN_CELLS_PARTS.join(", ")
        ));
    }
    let mut matches = grids
        .iter()
        .filter(|(_, name, _, _)| name.as_str() == arguments.grid);
    let (entity, grid, map_view) = match (matches.next(), matches.next()) {
        (Some((entity, _, grid, map_view)), None) => (entity, grid, map_view),
        (found, _) => {
            let mut names: Vec<&str> = grids.iter().map(|(_, name, _, _)| name.as_str()).collect();
            names.sort_unstable();
            let count = if found.is_some() { "several" } else { "no" };
            return Err(format!(
                "{count} grids named \"{}\"; grids are: {}",
                arguments.grid,
                names.join(", ")
            ));
        }
    };
    if !grid.is_consistent() || arguments.row >= grid.height() {
        return Err(format!(
            "row {} is outside grid \"{}\" (height {}) or the grid is inconsistent",
            arguments.row,
            arguments.grid,
            grid.height()
        ));
    }
    let row_width = grid.width();
    let length = arguments
        .length
        .unwrap_or_else(|| row_width.saturating_sub(arguments.column));
    if arguments
        .column
        .checked_add(length)
        .is_none_or(|end| end > row_width)
    {
        return Err(format!(
            "column {} with length {length} goes past the row (width {row_width})",
            arguments.column
        ));
    }
    let cells = drawn_cells(
        zones,
        cell_effects,
        entity,
        grid,
        map_view.map(MapView::origin),
        arguments.row,
        arguments.column,
        length,
    )
    .ok_or_else(|| format!("cells of grid \"{}\" cannot be read", arguments.grid))?;
    Ok(match part {
        "foreground" => json!(
            cells
                .iter()
                .map(|cell| color_hex(cell.foreground()))
                .collect::<Vec<String>>()
        ),
        "background" => json!(
            cells
                .iter()
                .map(|cell| color_hex(cell.background()))
                .collect::<Vec<String>>()
        ),
        _ => Value::String(cells.iter().map(|cell| cell.glyph()).collect()),
    })
}

/// Driver check `drawn_cells`: the cells of a row range as drawn after cell effects, recomputed
/// from the running zones and the effects that cells carry. Whole-layer shader effects
/// (`LayerEffect`) are not included.
fn drawn_cells_check(
    In(arguments): In<DrawnCellsArguments>,
    grids: DrawnCellsGrids,
    zones: Query<CellEffectZoneData>,
    cell_effects: Res<CellEffects>,
) -> Result<Value> {
    Ok(drawn_cells_value(
        &arguments,
        &grids,
        &zones,
        &cell_effects,
    )?)
}

/// BRP method `game/drawn_cells`: the same as the check, with the arguments as the parameters.
fn drawn_cells_method(
    In(parameters): In<Option<Value>>,
    grids: DrawnCellsGrids,
    zones: Query<CellEffectZoneData>,
    cell_effects: Res<CellEffects>,
) -> BrpResult {
    let invalid_params = |message: String| BrpError {
        code: error_codes::INVALID_PARAMS,
        message,
        data: None,
    };
    let arguments: DrawnCellsArguments = serde_json::from_value(parameters.unwrap_or(Value::Null))
        .map_err(|problem| {
            invalid_params(format!(
                "bad arguments ({problem}); expected {{\"grid\", \"row\", \"column\"?, \
                 \"length\"?, \"part\"?}}"
            ))
        })?;
    drawn_cells_value(&arguments, &grids, &zones, &cell_effects).map_err(invalid_params)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GridCellArguments {
    grid: String,
    row: u32,
    column: u32,
    /// The `Name` of the 2D camera to project through; without it there must be exactly one.
    camera: Option<String>,
}

/// Driver target `grid_cell`: the window position of the center of one cell of the named grid.
///
/// Scale and rotation of the grid's transform are honored, and so is the grid's [`LayerOffset`],
/// the same way picking reads it. Fails when the grid, the cell, the font, or the 2D camera is
/// missing. Without the optional `camera` argument there must be exactly one 2D camera; with it,
/// the 2D camera of that `Name` is used.
fn grid_cell_target(
    In(arguments): In<GridCellArguments>,
    names: Query<(Entity, &Name), With<TerminalGrid>>,
    grids: Query<(
        &TerminalGrid,
        &GridFont,
        &GlobalTransform,
        Option<&LayerOffset>,
    )>,
    fonts: Res<GlyphFonts>,
    cameras: Query<(&Camera, &GlobalTransform, Option<&Name>), With<Camera2d>>,
) -> Result<Vec2> {
    let entity = find_grid_by_name(&names, &arguments.grid)?;
    let (grid, font, grid_transform, offset) = grids
        .get(entity)
        .map_err(|problem| format!("grid \"{}\" cannot be located: {problem}", arguments.grid))?;
    if arguments.row >= grid.height() || arguments.column >= grid.width() {
        return Err(format!(
            "cell (row {}, column {}) is outside grid \"{}\" ({} columns by {} rows)",
            arguments.row,
            arguments.column,
            arguments.grid,
            grid.width(),
            grid.height()
        )
        .into());
    }
    let loaded = fonts
        .get(font)
        .ok_or_else(|| format!("font \"{}\" is not loaded yet", font.name()))?;
    // The offset is x right and y down, while the grid's local space has y up.
    let offset = offset.map_or(Vec2::ZERO, layer_offset_effective_pixels);
    let local = cell_center_offset(loaded.cell_size(), arguments.row, arguments.column)
        + Vec3::new(offset.x, -offset.y, 0.0);
    let world = grid_transform.transform_point(local);
    let (camera, camera_transform) = find_camera(&cameras, arguments.camera.as_deref())?;
    let position = camera
        .world_to_viewport(camera_transform, world)
        .map_err(|problem| format!("cell center is not on screen: {problem}"))?;
    Ok(position)
}

/// The 2D camera named `wanted`, or the only 2D camera when no name is given.
fn find_camera<'a>(
    cameras: &'a Query<(&Camera, &GlobalTransform, Option<&Name>), With<Camera2d>>,
    wanted: Option<&str>,
) -> Result<(&'a Camera, &'a GlobalTransform), String> {
    let Some(wanted) = wanted else {
        return cameras
            .single()
            .map(|(camera, transform, _)| (camera, transform))
            .map_err(|problem| {
                format!("need exactly one Camera2d, or a \"camera\" argument naming one: {problem}")
            });
    };
    let mut matches = cameras
        .iter()
        .filter(|(_, _, name)| name.is_some_and(|name| name.as_str() == wanted));
    match (matches.next(), matches.next()) {
        (Some((camera, transform, _)), None) => Ok((camera, transform)),
        (found, _) => {
            let mut names: Vec<&str> = cameras
                .iter()
                .filter_map(|(_, _, name)| name.map(Name::as_str))
                .collect();
            names.sort_unstable();
            let count = if found.is_some() { "several" } else { "no" };
            Err(format!(
                "{count} Camera2d named \"{wanted}\"; named cameras are: {}",
                names.join(", ")
            ))
        }
    }
}

/// Offset from the grid's top-left corner to the center of a cell; rows run down, so y is negative.
fn cell_center_offset(cell_size: UVec2, row: u32, column: u32) -> Vec3 {
    Vec3::new(
        (column as f32 + 0.5) * cell_size.x as f32,
        -(row as f32 + 0.5) * cell_size.y as f32,
        0.0,
    )
}

fn find_grid_by_name(
    grids: &Query<(Entity, &Name), With<TerminalGrid>>,
    wanted: &str,
) -> Result<Entity, String> {
    let mut matches = grids.iter().filter(|(_, name)| name.as_str() == wanted);
    match (matches.next(), matches.next()) {
        (Some((entity, _)), None) => Ok(entity),
        (found, _) => {
            let mut names: Vec<&str> = grids.iter().map(|(_, name)| name.as_str()).collect();
            names.sort_unstable();
            let count = if found.is_some() { "several" } else { "no" };
            Err(format!(
                "{count} grids named \"{wanted}\"; grids are: {}",
                names.join(", ")
            ))
        }
    }
}

/// The glyphs of one row, or `None` when the row is outside the grid or the cell count is wrong.
fn row_text(grid: &TerminalGrid, row: u32) -> Option<Vec<char>> {
    if !grid.is_consistent() || row >= grid.height() {
        return None;
    }
    let width = grid.width() as usize;
    let start = row as usize * width;
    let cells = grid.cells().get(start..start + width)?;
    Some(cells.iter().map(|cell| cell.glyph()).collect())
}

/// Every grid as `{name, width, height, rows}`, with each row as one string.
fn grid_text_method(
    In(_parameters): In<Option<Value>>,
    grids: Query<(&TerminalGrid, Option<&Name>)>,
) -> BrpResult {
    grids
        .iter()
        .map(|(grid, name)| grid_as_json(grid, name.map(Name::as_str)))
        .collect::<Result<Vec<Value>, BrpError>>()
        .map(Value::Array)
}

fn grid_as_json(grid: &TerminalGrid, name: Option<&str>) -> Result<Value, BrpError> {
    let rows = (0..grid.height())
        .map(|row| row_text(grid, row).map(|glyphs| glyphs.into_iter().collect::<String>()))
        .collect::<Option<Vec<String>>>()
        .ok_or_else(|| BrpError {
            code: error_codes::INTERNAL_ERROR,
            message: format!(
                "grid {name:?} has {} cells, expected {} x {}",
                grid.cells().len(),
                grid.width(),
                grid.height()
            ),
            data: None,
        })?;
    Ok(json!({
        "name": name,
        "width": grid.width(),
        "height": grid.height(),
        "rows": rows,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_are_written_as_lowercase_rrggbbaa() {
        assert_eq!(color_hex(Color::srgb(1.0, 0.0, 0.0)), "#ff0000ff");
        assert_eq!(color_hex(Color::srgba(0.0, 1.0, 0.2, 0.5)), "#00ff3380");
        assert_eq!(color_hex(Color::srgb_u8(171, 205, 239)), "#abcdefff");
    }

    const fn size(width: u32, height: u32, layers: u32) -> TextureSize {
        TextureSize {
            width,
            height,
            layers,
        }
    }

    fn stats(gpu_texture: Option<TextureSize>, waiting_writes: u32) -> AtlasStats {
        stats_with_drops(gpu_texture, waiting_writes, 0)
    }

    fn stats_with_drops(
        gpu_texture: Option<TextureSize>,
        waiting_writes: u32,
        dropped_writes: u32,
    ) -> AtlasStats {
        AtlasStats {
            glyphs: 5,
            capacity: 8,
            columns: 4,
            rows_per_layer: 2,
            layers: 1,
            resizes: 1,
            texture: size(8, 4, 1),
            gpu_texture,
            waiting_writes,
            dropped_writes,
        }
    }

    #[test]
    fn the_gpu_matches_only_with_the_same_texture_and_no_waiting_writes() {
        assert!(stats(Some(size(8, 4, 1)), 0).gpu_matches());
        assert!(!stats(Some(size(8, 4, 1)), 1).gpu_matches());
        assert!(!stats(Some(size(8, 2, 1)), 0).gpu_matches());
        assert!(!stats(None, 0).gpu_matches());
        assert!(!stats_with_drops(Some(size(8, 4, 1)), 0, 1).gpu_matches());
    }

    #[test]
    fn a_field_selects_one_value() {
        let selected = stats(None, 0).select(Some("layers"));
        assert_eq!(selected, Ok(json!(1)));
        let selected = stats(None, 0).select(Some("gpu_texture"));
        assert_eq!(selected, Ok(Value::Null));
        let selected = stats(Some(size(8, 4, 1)), 0).select(Some("gpu_matches"));
        assert_eq!(selected, Ok(json!(true)));
    }

    #[test]
    fn no_field_returns_every_named_field() {
        let object = stats(None, 2).select(None).unwrap();
        for field in ATLAS_STATS_FIELDS {
            assert!(object.get(field).is_some(), "missing {field}");
        }
        assert_eq!(object.as_object().unwrap().len(), ATLAS_STATS_FIELDS.len());
        assert_eq!(
            object["texture"],
            json!({"width": 8, "height": 4, "layers": 1})
        );
    }

    #[test]
    fn an_unknown_field_lists_the_valid_ones() {
        let problem = stats(None, 0).select(Some("glyph")).unwrap_err();
        assert!(problem.contains("unknown field \"glyph\""));
        assert!(problem.contains("rows_per_layer"));
    }
}
