//! Camera framing on a finite map.
//!
//! The arrow keys move a marker (`@`) over a map of 120 by 80 cells, in map cells. The map layer's
//! `MapView` has the map's bounds, and `follow_point` keeps the marker centered while the map
//! edges never show. `+` and `-` zoom in and out by whole numbers (1, 2, and 3) with the
//! `LayerPlacement` zoom of the map layer, so the text keeps its size; the view reads that zoom
//! itself. `M` cycles the map: the large one, then a small map (20 by 10 cells, smaller than the
//! view) aligned to the start, the center, and the end of the view, which the scene sets on the
//! view with `set_map_bounds` and `set_alignment`.
//!
//! A layer zoomed past 1 draws farther right and down than the view, so a `LayerBounds` on the map
//! clips it to the view. The view sits `HOLE_CELLS` cells in from the scene's corner, and the map
//! and its text are put there by their bounds, so the scene does no pixel math for the layout. A
//! black frame with a see-through window draws the border box and covers the rest of the screen.
//! Only the camera readout converts back to map pixels, to print the map pixel at the view's
//! top-left corner. The view snaps its offset to whole screen pixels at the layer's zoom by
//! itself, so the scene needs no `snap_to_pixels` call.
//!
//! Mocks caller task R1 (a scrolling map window with a text readout). It differs from the dream
//! code in that the grid is built by hand and clipped by bounds instead of being a `Panel`,
//! because the frame and text layers share the view's bounds.

use asciibevy::{prelude::*, save_state::SaveStateAppExt};
use bevy::{
    ecs::{query::QuerySingleError, reflect::ReflectResource},
    prelude::*,
};

use crate::demo::{DRAWING_FONT, DemoScene, DemoScreen, DemoScreenContent, SCENE_TOP_LEFT};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::CameraFraming);
const NAME: &str = "Camera framing";
const VIEW_COLUMNS: u32 = 48;
const VIEW_ROWS: u32 = 24;
/// Extra cells the grid has on each side of the view, for the sub-cell offset to slide over.
const MARGIN_CELLS: u32 = 1;
const GRID_COLUMNS: u32 = VIEW_COLUMNS + 2 * MARGIN_CELLS;
const GRID_ROWS: u32 = VIEW_ROWS + 2 * MARGIN_CELLS;
/// Cells from the scene's corner to the view.
const HOLE_CELLS: u32 = 6;
/// The view's bounds in stack cells: the map shows only here.
const VIEW_BOUNDS: LayerBounds = LayerBounds::cells(
    HOLE_CELLS.cast_signed(),
    HOLE_CELLS.cast_signed(),
    VIEW_COLUMNS,
    VIEW_ROWS,
);
/// The text's bounds: the view and the readout rows below it.
const TEXT_BOUNDS: LayerBounds = LayerBounds::cells(
    HOLE_CELLS.cast_signed(),
    HOLE_CELLS.cast_signed(),
    VIEW_COLUMNS,
    TEXT_ROWS,
);
/// The frame panel is larger than the window so zoomed cells never show past its edges.
const PANEL_COLUMNS: u32 = 80;
const PANEL_ROWS: u32 = 45;
const FRAME_COLOR: Color = Color::srgb(0.6, 0.9, 1.0);
const PANEL_COLOR: Color = Color::BLACK;
/// How fast the arrow keys move the marker, in map cells per second.
const MARKER_SPEED: f32 = 20.0;
const MINIMUM_ZOOM: u32 = 1;
const MAXIMUM_ZOOM: u32 = 3;
const BLANK: Cell = Cell::new(' ', Color::WHITE, Color::BLACK);
const LARGE_MAP_CELLS: UVec2 = UVec2::new(120, 80);
const SMALL_MAP_CELLS: UVec2 = UVec2::new(20, 10);
const BORDER_FOREGROUND: Color = Color::srgb(1.0, 0.65, 0.2);
const BORDER_BACKGROUND: Color = Color::srgb(0.3, 0.1, 0.05);
const LANDMARK_FOREGROUND: Color = Color::srgb(0.5, 1.0, 0.6);
const LABEL_FOREGROUND: Color = Color::srgb(0.6, 0.85, 1.0);
const FLOOR_FOREGROUND: Color = Color::srgb(0.45, 0.45, 0.5);
const MARKER_FOREGROUND: Color = Color::srgb(1.0, 0.95, 0.3);
const MARKER_ROW: i32 = VIEW_ROWS.cast_signed() + 1;
const CAMERA_ROW: i32 = VIEW_ROWS.cast_signed() + 2;
const ZOOM_ROW: i32 = VIEW_ROWS.cast_signed() + 3;
const MAP_ROW: i32 = VIEW_ROWS.cast_signed() + 4;
const HELP_ROW: i32 = VIEW_ROWS.cast_signed() + 5;
const TEXT_ROWS: u32 = VIEW_ROWS + 6;

/// Marks the grid layer that shows the map.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
pub struct CameraFramingGrid;

/// Marks the text layer with the readout.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
pub struct CameraFramingText;

/// Which map is shown and how a map smaller than the view is aligned.
#[derive(Reflect, Default, Clone, Copy, Debug, PartialEq, Eq)]
#[reflect(Default)]
enum FramingMode {
    /// The large map, which is bigger than the view.
    #[default]
    Large,
    /// The small map at the view's top-left.
    SmallStart,
    /// The small map centered in the view.
    SmallCenter,
    /// The small map at the view's bottom-right.
    SmallEnd,
}

impl FramingMode {
    const fn next(self) -> Self {
        match self {
            Self::Large => Self::SmallStart,
            Self::SmallStart => Self::SmallCenter,
            Self::SmallCenter => Self::SmallEnd,
            Self::SmallEnd => Self::Large,
        }
    }

    const fn map_cells(self) -> UVec2 {
        match self {
            Self::Large => LARGE_MAP_CELLS,
            _ => SMALL_MAP_CELLS,
        }
    }

    const fn alignment(self) -> MapAlignment {
        match self {
            Self::Large | Self::SmallCenter => MapAlignment::Center,
            Self::SmallStart => MapAlignment::Start,
            Self::SmallEnd => MapAlignment::End,
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::Large => "large",
            _ => "small",
        }
    }
}

/// The scene's state. It is game state, so savestates keep it.
#[derive(Resource, Reflect, Debug, Clone, PartialEq)]
#[reflect(Resource, Default)]
pub struct CameraFramingDemo {
    mode: FramingMode,
    /// The whole-number zoom of the map layer, from 1 to 3.
    zoom: u32,
    /// The marker's center in map cells from the map's top-left corner, y down.
    marker_position: Vec2,
    /// The mode the grid cells were last fully drawn for.
    drawn_mode: FramingMode,
    /// The map cell where the grid cells last drew the marker.
    drawn_marker_cell: IVec2,
}

impl Default for CameraFramingDemo {
    fn default() -> Self {
        let center = LARGE_MAP_CELLS.as_vec2() / 2.0;
        Self {
            mode: FramingMode::Large,
            zoom: MINIMUM_ZOOM,
            marker_position: center,
            drawn_mode: FramingMode::Large,
            drawn_marker_cell: IVec2::new(60, 40),
        }
    }
}

impl CameraFramingDemo {
    fn marker_cell(&self) -> IVec2 {
        self.marker_position.floor().as_ivec2()
    }
}

/// The bounds of the map that `mode` shows, in map cells.
fn map_bounds(mode: FramingMode) -> CellRectangle {
    let cells = mode.map_cells();
    CellRectangle::new(0, 0, cells.x, cells.y)
}

/// Registers the camera framing scene.
pub fn register(app: &mut App) {
    app.init_resource::<CameraFramingDemo>()
        .register_saved_resource::<CameraFramingDemo>()
        .register_saved_component::<CameraFramingGrid>()
        .register_saved_component::<CameraFramingText>()
        .add_systems(OnEnter(SCREEN), spawn_camera_framing)
        .add_systems(
            Update,
            (
                step_keys,
                move_marker,
                apply_zoom,
                follow_marker,
                fill_pending_cells,
                refresh_cells,
                write_readout,
            )
                .chain()
                .run_if(in_state(SCREEN)),
        );
}

fn spawn_camera_framing(mut commands: Commands, fonts: Res<GlyphFonts>) -> Result {
    let mut text = TextOverlay::new(&fonts, &DRAWING_FONT, VIEW_COLUMNS, TEXT_ROWS)?;
    text.label(
        IVec2::new(0, HELP_ROW),
        "Arrows: move   + and -: zoom   M: map and alignment",
    );
    commands.insert_resource(CameraFramingDemo::default());
    let mut placement = LayerPlacement::new();
    placement.set_whole_number_zoom(true);
    let mode = FramingMode::default();
    let view = MapView::new(IVec2::ZERO)
        .with_margin(MARGIN_CELLS)
        .with_blank(BLANK)
        .with_map_bounds(map_bounds(mode))
        .with_alignment(mode.alignment(), mode.alignment());
    commands.spawn((
        Name::new(format!("{NAME} stack")),
        GridStack,
        Transform::from_translation(SCENE_TOP_LEFT),
        DemoScreenContent,
        Saved,
        children![
            (
                Name::new(NAME),
                TerminalGrid::from(GridCanvas::new(GRID_COLUMNS, GRID_ROWS, BLANK)),
                DRAWING_FONT,
                CameraFramingGrid,
                view,
                placement,
                VIEW_BOUNDS,
            ),
            (
                Name::new(format!("{NAME} frame")),
                TerminalGrid::from(build_frame()),
                DRAWING_FONT,
            ),
            (
                Name::new(format!("{NAME} text")),
                text.into_layer(),
                CameraFramingText,
                TEXT_BOUNDS,
            ),
        ],
    ));
    Ok(())
}

/// An opaque black panel with a see-through window over the view and a box line around the
/// window. The panel is larger than the screen so nothing shows past its edges.
fn build_frame() -> GridCanvas {
    let mut canvas = GridCanvas::new(
        PANEL_COLUMNS,
        PANEL_ROWS,
        Cell::new(' ', Color::WHITE, PANEL_COLOR),
    );
    let hole = HOLE_CELLS.cast_signed();
    let border = CellRectangle::new(hole - 1, hole - 1, VIEW_COLUMNS + 2, VIEW_ROWS + 2);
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

/// The content of one map cell: a border, coordinate labels every 10 cells, landmarks, a checkered
/// floor, and the marker. Cells outside the map are blank.
fn framing_cell(mode: FramingMode, marker_cell: IVec2, map_cell: IVec2) -> Cell {
    let size = mode.map_cells().as_ivec2();
    if map_cell.x < 0 || map_cell.y < 0 || map_cell.x >= size.x || map_cell.y >= size.y {
        return BLANK;
    }
    let (x, y) = (map_cell.x, map_cell.y);
    let checker = (x / 4 + y / 4) % 2 == 0;
    let floor_background = if checker {
        Color::srgb(0.06, 0.07, 0.12)
    } else {
        Color::srgb(0.1, 0.12, 0.18)
    };
    let on_border = x == 0 || y == 0 || x == size.x - 1 || y == size.y - 1;
    let (glyph, foreground, background) = if on_border {
        ('#', BORDER_FOREGROUND, BORDER_BACKGROUND)
    } else if y == 1 && x % 10 == 0 {
        (digit_glyph(x / 10), LABEL_FOREGROUND, floor_background)
    } else if x == 1 && y % 10 == 0 {
        (digit_glyph(y / 10), LABEL_FOREGROUND, floor_background)
    } else if let Some(landmark) = landmark_glyph(map_cell, size) {
        (landmark, LANDMARK_FOREGROUND, floor_background)
    } else {
        ('.', FLOOR_FOREGROUND, floor_background)
    };
    if map_cell == marker_cell {
        return Cell::new('@', MARKER_FOREGROUND, background);
    }
    Cell::new(glyph, foreground, background)
}

/// The last digit of `number`, as a glyph.
fn digit_glyph(number: i32) -> char {
    char::from(b'0' + number.rem_euclid(10) as u8)
}

/// The letter of the landmark at `map_cell` in a map of `size` cells: A to D four cells in from
/// the corners and X in the middle.
fn landmark_glyph(map_cell: IVec2, size: IVec2) -> Option<char> {
    let (left, top, right, bottom) = (2, 2, size.x - 3, size.y - 3);
    let landmarks = [
        ((left, top), 'A'),
        ((right, top), 'B'),
        ((left, bottom), 'C'),
        ((right, bottom), 'D'),
        ((size.x / 2, size.y / 2), 'X'),
    ];
    landmarks
        .into_iter()
        .find(|(position, _)| *position == (map_cell.x, map_cell.y))
        .map(|(_, glyph)| glyph)
}

fn present<T>(result: Result<T, QuerySingleError>) -> Result<Option<T>> {
    match result {
        Ok(found) => Ok(Some(found)),
        // The scene is gone for a frame during a savestate load or a state change.
        Err(QuerySingleError::NoEntities(_)) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn step_keys(keys: Res<ButtonInput<KeyCode>>, mut demo: ResMut<CameraFramingDemo>) {
    let zoom_in = keys.just_pressed(KeyCode::Equal) || keys.just_pressed(KeyCode::NumpadAdd);
    let zoom_out = keys.just_pressed(KeyCode::Minus) || keys.just_pressed(KeyCode::NumpadSubtract);
    if zoom_in {
        demo.zoom = (demo.zoom + 1).min(MAXIMUM_ZOOM);
    }
    if zoom_out {
        demo.zoom = demo.zoom.saturating_sub(1).max(MINIMUM_ZOOM);
    }
    if keys.just_pressed(KeyCode::KeyM) {
        demo.mode = demo.mode.next();
    }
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

/// Moves the marker and keeps its center inside the current map, one half cell from each edge.
fn move_marker(
    keys: Res<ButtonInput<KeyCode>>,
    time: Res<Time>,
    mut demo: ResMut<CameraFramingDemo>,
) {
    let moved = demo.marker_position + arrow_direction(&keys) * MARKER_SPEED * time.delta_secs();
    let half_cell = Vec2::splat(0.5);
    let clamped = moved.clamp(half_cell, demo.mode.map_cells().as_vec2() - half_cell);
    if clamped != demo.marker_position {
        demo.marker_position = clamped;
    }
}

fn apply_zoom(
    demo: Res<CameraFramingDemo>,
    mut grids: Query<&mut LayerPlacement, With<CameraFramingGrid>>,
) -> Result {
    let Some(mut placement) = present(grids.single_mut())? else {
        return Ok(());
    };
    let zoom = demo.zoom as f32;
    if placement.zoom() != zoom {
        placement.set_zoom(zoom);
    }
    Ok(())
}

/// Gives the view the bounds and alignment of the current map, and keeps the marker centered.
fn follow_marker(
    demo: Res<CameraFramingDemo>,
    mut views: Query<MapViewWriter, With<CameraFramingGrid>>,
) -> Result {
    let Some(mut view) = present(views.single_mut())? else {
        return Ok(());
    };
    view.set_map_bounds(Some(map_bounds(demo.mode)));
    view.set_alignment(demo.mode.alignment(), demo.mode.alignment());
    view.follow_point(demo.marker_position);
    Ok(())
}

fn fill_pending_cells(
    demo: Res<CameraFramingDemo>,
    mut views: Query<MapViewWriter, With<CameraFramingGrid>>,
) -> Result {
    let marker_cell = demo.marker_cell();
    let Some(mut view) = present(views.single_mut())? else {
        return Ok(());
    };
    view.fill_pending(|map_cell| framing_cell(demo.mode, marker_cell, map_cell));
    Ok(())
}

/// Redraws every grid cell after a map switch, and moves the marker's glyph when it changed cell.
/// The map keys change what is shown without moving the window, so no cells become pending.
#[expect(
    clippy::type_complexity,
    reason = "a ParamSet of a read and a write query on the same grid reads clearest inline"
)]
fn refresh_cells(
    mut demo: ResMut<CameraFramingDemo>,
    mut views: ParamSet<(
        Query<&MapView, With<CameraFramingGrid>>,
        Query<MapViewWriter, With<CameraFramingGrid>>,
    )>,
) -> Result {
    let marker_cell = demo.marker_cell();
    if demo.drawn_mode == demo.mode && demo.drawn_marker_cell == marker_cell {
        return Ok(());
    }
    let Some(map_view) = present(views.p0().single())?.copied() else {
        return Ok(());
    };
    let mut writers = views.p1();
    let Some(mut view) = present(writers.single_mut())? else {
        return Ok(());
    };
    let (width, height) = (view.width(), view.height());
    if demo.drawn_mode == demo.mode {
        for map_cell in [demo.drawn_marker_cell, marker_cell] {
            // The marker's old or new cell may lie outside the grid, where nothing needs drawing.
            if let Some(grid_cell) = map_view.grid_cell(map_cell, width, height) {
                let cell = framing_cell(demo.mode, marker_cell, map_cell);
                view.set(grid_cell, cell);
            }
        }
    } else {
        for y in 0..height.cast_signed() {
            for x in 0..width.cast_signed() {
                let grid_cell = IVec2::new(x, y);
                let map_cell = map_view.map_cell(grid_cell);
                view.set(grid_cell, framing_cell(demo.mode, marker_cell, map_cell));
            }
        }
    }
    demo.drawn_mode = demo.mode;
    demo.drawn_marker_cell = marker_cell;
    Ok(())
}

fn map_text(mode: FramingMode) -> String {
    let cells = mode.map_cells();
    format!(
        "Map {} {}x{} cells  Alignment {:?} {:?}",
        mode.label(),
        cells.x,
        cells.y,
        mode.alignment(),
        mode.alignment()
    )
}

/// The map pixel at the view's top-left corner. The view's origin includes its margin, and the
/// layer offset slides the grid back by the leftover and the margin, so the corner is the origin
/// in pixels minus the offset.
fn camera_pixels(view: &MapView, offset: &LayerOffset, cell_size: UVec2) -> Vec2 {
    view.origin().as_vec2() * cell_size.as_vec2() - offset.pixels()
}

fn write_readout(
    demo: Res<CameraFramingDemo>,
    fonts: Res<GlyphFonts>,
    views: Query<(&MapView, &LayerOffset), With<CameraFramingGrid>>,
    mut text_layers: Query<GridWriter, With<CameraFramingText>>,
) -> Result {
    let cell_size = fonts.cell_size(&DRAWING_FONT)?;
    let Some(mut text_layer) = present(text_layers.single_mut())? else {
        return Ok(());
    };
    let Some((view, offset)) = present(views.single())? else {
        return Ok(());
    };
    let width = text_layer.width();
    let marker_cell = demo.marker_cell();
    let camera = camera_pixels(view, offset, cell_size);
    let lines = [
        (
            MARKER_ROW,
            format!("Marker map cell {},{}", marker_cell.x, marker_cell.y),
        ),
        (
            CAMERA_ROW,
            format!("Camera {:.1},{:.1}", camera.x, camera.y),
        ),
        (ZOOM_ROW, format!("Zoom {}", demo.zoom)),
        (MAP_ROW, map_text(demo.mode)),
    ];
    for (row, line) in lines {
        text_layer.write_truncated_text(
            TextLine::new(IVec2::new(0, row), width),
            &line,
            CellPaint::new(Color::WHITE, Color::BLACK),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn glyph_at(mode: FramingMode, x: i32, y: i32) -> char {
        framing_cell(mode, IVec2::new(-1, -1), IVec2::new(x, y)).glyph()
    }

    #[test]
    fn the_map_has_a_border_labels_landmarks_and_blank_outside() {
        assert_eq!(glyph_at(FramingMode::Large, 0, 5), '#');
        assert_eq!(glyph_at(FramingMode::Large, 119, 79), '#');
        assert_eq!(glyph_at(FramingMode::Large, 120, 5), ' ');
        assert_eq!(glyph_at(FramingMode::Large, -1, 5), ' ');
        assert_eq!(glyph_at(FramingMode::Large, 30, 1), '3');
        assert_eq!(glyph_at(FramingMode::Large, 1, 20), '2');
        assert_eq!(glyph_at(FramingMode::Large, 2, 2), 'A');
        assert_eq!(glyph_at(FramingMode::Large, 60, 40), 'X');
        assert_eq!(glyph_at(FramingMode::SmallStart, 17, 7), 'D');
    }

    #[test]
    fn the_marker_replaces_the_glyph_of_its_cell() {
        let cell = framing_cell(FramingMode::Large, IVec2::new(5, 5), IVec2::new(5, 5));
        assert_eq!(cell.glyph(), '@');
    }

    #[test]
    fn the_modes_cycle_through_all_four_alignments() {
        let mut mode = FramingMode::Large;
        let mut seen = Vec::new();
        for _ in 0..4 {
            seen.push((mode.map_cells(), mode.alignment()));
            mode = mode.next();
        }
        assert_eq!(mode, FramingMode::Large);
        assert_eq!(seen[1], (SMALL_MAP_CELLS, MapAlignment::Start));
        assert_eq!(seen[2], (SMALL_MAP_CELLS, MapAlignment::Center));
        assert_eq!(seen[3], (SMALL_MAP_CELLS, MapAlignment::End));
    }

    #[test]
    fn readout_rows_fit_the_text_layer() {
        const { assert!(HELP_ROW < TEXT_ROWS.cast_signed()) };
        let demo = CameraFramingDemo::default();
        assert_eq!(
            map_text(demo.mode),
            "Map large 120x80 cells  Alignment Center Center"
        );
    }

    #[test]
    fn the_marker_starts_in_the_middle_of_the_large_map() {
        let demo = CameraFramingDemo::default();
        assert_eq!(demo.marker_cell(), IVec2::new(60, 40));
        assert_eq!(
            map_bounds(FramingMode::SmallEnd),
            CellRectangle::new(0, 0, 20, 10)
        );
    }
}
