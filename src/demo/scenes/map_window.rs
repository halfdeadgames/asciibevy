//! A grid as a window onto a large generated map.
//!
//! The map is not stored: [`map_cell_content`] gives the cell of any map coordinate. The arrow keys
//! move a camera point in pixels, and `follow_camera` turns it into a whole-cell origin plus a
//! sub-cell `LayerOffset`, so the map scrolls smoothly. Each frame the scene fills only the grid
//! cells that the scroll uncovered. The grid is one cell larger than the view on every side,
//! because the offset uncovers up to one cell at the edges and no clipping exists yet. The text
//! layer shows the origin, the offset, and the map cell under the pointer (`map_cell_at`).

use bevy::{
    ecs::{query::QuerySingleError, reflect::ReflectResource},
    picking::pointer::{PointerId, PointerLocation},
    prelude::*,
};
use bevy_save_state::{SaveStateAppExt, Saved};

use crate::{
    demo::{
        DRAWING_FONT, DemoError, DemoScene, DemoScreen, DemoScreenContent, OverlayFont,
        SCENE_TOP_LEFT, TextLayer, stack_layer,
    },
    terminal::{
        Cell, CellPaint, CellRectangle, DrawTarget, GlyphFonts, GridCanvas, GridPointer, GridStack,
        GridStackCommands, GridWriter, LayerOffset, LineStyle, MapView, MapViewWriter, PendingFill,
    },
};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::MapWindow);
const NAME: &str = "Map window";
const VIEW_COLUMNS: u32 = 40;
const VIEW_ROWS: u32 = 20;
/// Extra cells the grid has on each side of the view, for the sub-cell offset to slide over.
const MARGIN_CELLS: u32 = 1;
const GRID_COLUMNS: u32 = VIEW_COLUMNS + 2 * MARGIN_CELLS;
const GRID_ROWS: u32 = VIEW_ROWS + 2 * MARGIN_CELLS;
/// The map draws up to two cells beyond the view (the margin plus the offset's leftover). The
/// stack sits that far right of and below the scene's corner, so no map pixel reaches the scene
/// header.
const STACK_SHIFT: Vec3 = Vec3::new(32.0, -32.0, 0.0);
/// Cells the frame covers around the view: the map's margin and sub-cell edges, with the box
/// border on the innermost one.
const FRAME_MARGIN_CELLS: u32 = 2;
const FRAME_COLUMNS: u32 = VIEW_COLUMNS + 2 * FRAME_MARGIN_CELLS;
const FRAME_ROWS: u32 = VIEW_ROWS + 2 * FRAME_MARGIN_CELLS;
/// Moves the frame's top-left corner out to the margin: two cells of 16 pixels.
const FRAME_OFFSET: Vec2 = Vec2::splat(-32.0);
const FRAME_COLOR: Color = Color::srgb(0.6, 0.9, 1.0);
const PANEL_COLOR: Color = Color::BLACK;
/// How fast the arrow keys move the camera, in map pixels per second.
const CAMERA_SPEED: f32 = 160.0;
const BLANK: Cell = Cell::new(' ', Color::WHITE, Color::BLACK);
/// Map cells per block side: the lattice lines and the block numbers repeat at this period.
const BLOCK_SIZE: i64 = 8;
/// The cell inside a block that shows the block's number.
const NUMBER_POSITION: i64 = 4;
const LINE_FOREGROUND: Color = Color::srgb(0.6, 0.85, 1.0);
const NUMBER_FOREGROUND: Color = Color::WHITE;
const FLOOR_FOREGROUND: Color = Color::srgb(0.45, 0.45, 0.5);
const ORIGIN_ROW: i32 = VIEW_ROWS.cast_signed() - 2;
const POINTER_ROW: i32 = VIEW_ROWS.cast_signed() - 1;

/// Marks the grid layer that shows the map.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
pub struct MapWindowGrid;

/// Marks the text layer over the map.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
pub struct MapWindowText;

/// The camera point the arrow keys move, in map pixels from the corner of map cell 0, 0 with y
/// down. It is game state, so savestates keep it.
#[derive(Resource, Reflect, Default, Debug, Clone, Copy, PartialEq)]
#[reflect(Resource, Default)]
pub struct MapCamera {
    /// The map pixel shown at the top-left corner of the view.
    pub position: Vec2,
}

/// The map cell under the pointer, or `None` when the pointer is off the map or absent. It is sent
/// every frame because `GridPointer` reads every grid, which a `GridWriter` query in the same
/// system would conflict with.
#[derive(Message, Debug)]
struct PointerMapCell(Option<IVec2>);

/// Registers the map window scene.
pub fn register(app: &mut App) {
    app.init_resource::<MapCamera>()
        .register_saved_resource::<MapCamera>()
        .register_saved_component::<MapWindowGrid>()
        .register_saved_component::<MapWindowText>()
        .add_message::<PointerMapCell>()
        .add_systems(OnEnter(SCREEN), spawn_map_window)
        .add_systems(
            Update,
            (
                move_camera,
                follow_camera,
                fill_pending_cells,
                read_pointer,
                write_readout,
            )
                .chain()
                .run_if(in_state(SCREEN)),
        );
}

fn spawn_map_window(mut commands: Commands, fonts: Res<GlyphFonts>) -> Result {
    let overlay_font = OverlayFont::resolve(&fonts, &DRAWING_FONT)?;
    let text = TextLayer::new(&overlay_font, VIEW_COLUMNS, VIEW_ROWS);
    commands.insert_resource(MapCamera::default());
    let mut stack = commands.spawn((
        Name::new(format!("{NAME} stack")),
        GridStack,
        Transform::from_translation(SCENE_TOP_LEFT + STACK_SHIFT),
        DemoScreenContent,
        Saved,
    ));
    stack.push_layer((
        stack_layer(
            NAME,
            GridCanvas::new(GRID_COLUMNS, GRID_ROWS, BLANK),
            DRAWING_FONT,
        ),
        MapWindowGrid,
        MapView::new(IVec2::ZERO),
    ));
    // Not hoverable and not blocking, so `map_cell_at` and picking still reach the map below.
    stack.push_layer((
        stack_layer(format!("{NAME} frame"), build_frame(), DRAWING_FONT),
        LayerOffset::new(FRAME_OFFSET),
        Pickable::IGNORE,
    ));
    stack.push_layer((
        stack_layer(format!("{NAME} text"), text.canvas, text.font),
        MapWindowText,
    ));
    Ok(())
}

/// An opaque panel with a clear hole over the view and a box line around the hole. Its layer is
/// offset so the hole lines up with the view, and it hides the map's margin cells and edges.
fn build_frame() -> GridCanvas {
    let mut canvas = GridCanvas::new(
        FRAME_COLUMNS,
        FRAME_ROWS,
        Cell::new(' ', Color::WHITE, PANEL_COLOR),
    );
    let margin = FRAME_MARGIN_CELLS.cast_signed();
    let border = CellRectangle::new(margin - 1, margin - 1, VIEW_COLUMNS + 2, VIEW_ROWS + 2);
    canvas.fill_rectangle(
        border.inset(1),
        ' ',
        CellPaint::new(Color::WHITE, Color::NONE),
    );
    canvas.draw_box(
        border,
        LineStyle::Heavy,
        CellPaint::new(FRAME_COLOR, PANEL_COLOR),
    );
    canvas
}

/// The content of one map cell, from its coordinate alone. The map is an endless lattice of
/// 8 by 8 blocks: `+` at each block corner, `-` and `|` along the lines, the block's number
/// (the sum of its block coordinates, modulo 10) in the middle, and `.` elsewhere. Each block has
/// its own background hue. Negative coordinates continue the pattern.
pub fn map_cell_content(map_cell: IVec2) -> Cell {
    let (x, y) = (i64::from(map_cell.x), i64::from(map_cell.y));
    let (column, row) = (x.rem_euclid(BLOCK_SIZE), y.rem_euclid(BLOCK_SIZE));
    let (block_x, block_y) = (x.div_euclid(BLOCK_SIZE), y.div_euclid(BLOCK_SIZE));
    let hue = (block_x * 37 + block_y * 91).rem_euclid(360);
    let background = Color::hsl(hue as f32, 0.45, 0.16);
    let number = (block_x + block_y).rem_euclid(10);
    let number_glyph = char::from(b'0' + number as u8);
    let (glyph, foreground) = match (column, row) {
        (0, 0) => ('+', LINE_FOREGROUND),
        (0, _) => ('|', LINE_FOREGROUND),
        (_, 0) => ('-', LINE_FOREGROUND),
        (NUMBER_POSITION, NUMBER_POSITION) => (number_glyph, NUMBER_FOREGROUND),
        _ => ('.', FLOOR_FOREGROUND),
    };
    Cell::new(glyph, foreground, background)
}

fn arrow_direction(keys: &ButtonInput<KeyCode>) -> Vec2 {
    let mut direction = Vec2::ZERO;
    if keys.pressed(KeyCode::ArrowLeft) {
        direction.x -= 1.0;
    }
    if keys.pressed(KeyCode::ArrowRight) {
        direction.x += 1.0;
    }
    if keys.pressed(KeyCode::ArrowUp) {
        direction.y -= 1.0;
    }
    if keys.pressed(KeyCode::ArrowDown) {
        direction.y += 1.0;
    }
    direction.normalize_or_zero()
}

fn move_camera(keys: Res<ButtonInput<KeyCode>>, time: Res<Time>, mut camera: ResMut<MapCamera>) {
    let direction = arrow_direction(&keys);
    if direction != Vec2::ZERO {
        camera.position += direction * CAMERA_SPEED * time.delta_secs();
    }
}

fn follow_camera(
    camera: Res<MapCamera>,
    fonts: Res<GlyphFonts>,
    mut views: Query<MapViewWriter, With<MapWindowGrid>>,
) -> Result {
    let cell_size = fonts
        .get(&DRAWING_FONT)
        .ok_or(DemoError::FontNotLoaded(DRAWING_FONT))?
        .cell_size();
    let mut view = match views.single_mut() {
        Ok(view) => view,
        // The scene is gone for a frame during a savestate load or a state change.
        Err(QuerySingleError::NoEntities(_)) => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    view.follow_camera(camera.position, cell_size, MARGIN_CELLS, BLANK);
    Ok(())
}

fn fill_pending_cells(mut views: Query<MapViewWriter, With<MapWindowGrid>>) -> Result {
    let mut view = match views.single_mut() {
        Ok(view) => view,
        Err(QuerySingleError::NoEntities(_)) => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    for PendingFill {
        grid_cell,
        map_cell,
    } in view.drain_pending()
    {
        view.set(grid_cell, map_cell_content(map_cell));
    }
    Ok(())
}

/// The position of a touch pointer when there is one, else of the mouse, in logical window
/// pixels.
fn pointer_position(pointers: &Query<(&PointerId, &PointerLocation)>) -> Option<Vec2> {
    pointers
        .iter()
        .filter_map(|(id, pointer_location)| {
            pointer_location
                .location()
                .map(|location| (id.is_touch(), location.position))
        })
        .max_by_key(|(is_touch, _)| *is_touch)
        .map(|(_, position)| position)
}

fn read_pointer(
    pointers: Query<(&PointerId, &PointerLocation)>,
    pointer: GridPointer,
    grids: Query<Entity, With<MapWindowGrid>>,
    mut cells: MessageWriter<PointerMapCell>,
) -> Result {
    let grid = match grids.single() {
        Ok(grid) => grid,
        Err(QuerySingleError::NoEntities(_)) => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    let map_cell = pointer_position(&pointers).and_then(|point| pointer.map_cell_at(grid, point));
    cells.write(PointerMapCell(map_cell));
    Ok(())
}

fn origin_text(origin: IVec2, offset: Vec2) -> String {
    format!(
        "Origin {},{}  Offset {:.1},{:.1}",
        origin.x, origin.y, offset.x, offset.y
    )
}

fn pointer_text(map_cell: Option<IVec2>) -> String {
    match map_cell {
        Some(cell) => format!("Pointer map cell {},{}", cell.x, cell.y),
        None => "Pointer map cell none".to_owned(),
    }
}

/// `text` padded with spaces to `width` columns, so a readout row always covers the old one.
fn padded(text: &str, width: u32) -> String {
    format!("{text:<width$}", width = width as usize)
}

fn write_readout(
    mut cells: MessageReader<PointerMapCell>,
    views: Query<(&MapView, &LayerOffset), With<MapWindowGrid>>,
    mut text_layers: Query<GridWriter, With<MapWindowText>>,
) -> Result {
    let mut text_layer = match text_layers.single_mut() {
        Ok(text_layer) => text_layer,
        Err(QuerySingleError::NoEntities(_)) => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    let width = text_layer.width();
    let (view, offset) = match views.single() {
        Ok(found) => found,
        Err(QuerySingleError::NoEntities(_)) => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    let origin_line = padded(&origin_text(view.origin(), offset.pixels()), width);
    let origin_position = IVec2::new(0, ORIGIN_ROW);
    text_layer.write_text(origin_position, &origin_line, Color::WHITE, Color::BLACK);
    if let Some(PointerMapCell(map_cell)) = cells.read().last() {
        let pointer_line = padded(&pointer_text(*map_cell), width);
        let pointer_position = IVec2::new(0, POINTER_ROW);
        text_layer.write_text(pointer_position, &pointer_line, Color::WHITE, Color::BLACK);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn glyph_at(x: i32, y: i32) -> char {
        map_cell_content(IVec2::new(x, y)).glyph
    }

    #[test]
    fn the_lattice_has_corners_lines_numbers_and_floor() {
        assert_eq!(glyph_at(0, 0), '+');
        assert_eq!(glyph_at(8, 16), '+');
        assert_eq!(glyph_at(0, 3), '|');
        assert_eq!(glyph_at(3, 0), '-');
        assert_eq!(glyph_at(1, 1), '.');
        assert_eq!(glyph_at(4, 4), '0');
        assert_eq!(glyph_at(12, 12), '2');
        assert_eq!(glyph_at(20, 12), '3');
    }

    #[test]
    fn negative_coordinates_continue_the_pattern() {
        assert_eq!(glyph_at(-8, -8), '+');
        assert_eq!(glyph_at(-1, -1), '.');
        assert_eq!(glyph_at(-4, -4), '8');
        assert_eq!(glyph_at(-4, 4), '9');
        assert_eq!(map_cell_content(IVec2::MIN).glyph, '+');
    }

    #[test]
    fn a_cell_depends_on_its_coordinate_only() {
        let first = map_cell_content(IVec2::new(13, -27));
        assert_eq!(first, map_cell_content(IVec2::new(13, -27)));
        assert_eq!(glyph_at(13, -27), glyph_at(13 + 8, -27 - 8));
    }

    #[test]
    fn readout_rows_are_padded_and_fit_the_text_layer() {
        assert_eq!(padded("ab", 4), "ab  ");
        assert_eq!(padded("too long", 3), "too long");
        const { assert!(POINTER_ROW < VIEW_ROWS.cast_signed()) };
        assert_eq!(
            origin_text(IVec2::new(9, -9), Vec2::new(-12.5, -3.0)),
            "Origin 9,-9  Offset -12.5,-3.0"
        );
        assert_eq!(
            pointer_text(Some(IVec2::new(-1, 2))),
            "Pointer map cell -1,2"
        );
        assert_eq!(pointer_text(None), "Pointer map cell none");
    }
}
