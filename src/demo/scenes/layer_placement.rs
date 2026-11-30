//! Layer placement: parallax, zoom, and rotation of whole layers.
//!
//! Four layers share one stack. The bottom dotted layer follows the camera at half speed
//! (parallax 0.5), the subject box moves with the world and is rotated and zoomed around its
//! pivot, a small cross marks that pivot, and the text layer has parallax 0 so it stays fixed on
//! screen while the camera moves.
//!
//! Arrow keys move the real window camera by 32 pixels a press, Q and E turn the subject by 15
//! degrees counterclockwise and clockwise, X and Z zoom in and out by a quarter, N switches
//! whole-number zoom, and W, A, S, and D move the pivot by one cell without moving the picture.
//! Every press is one step, so a scripted run gives the same values whatever the frame time.
//!
//! The layers are placed in cells with `LayerPlacement::with_offset_in_cells`; only the pivot and
//! the half-cell nudge of the marker are pixels.
//!
//! Mocks caller tasks R1 (layers at cells of a screen) and W1 (a widget that is one layer at a
//! cell).

use std::{f32::consts::PI, fmt};

use bevy::{
    ecs::{query::QuerySingleError, reflect::ReflectResource},
    prelude::*,
};
use bevy_save_state::{SaveStateAppExt, Saved};

use crate::{
    demo::{
        BOX_FOREGROUND, DRAWING_FONT, DemoError, DemoScene, DemoScreen, DemoScreenContent,
        SCENE_TOP_LEFT, label, put_cell,
    },
    terminal::{
        Cell, CellPaint, CellRectangle, DrawTarget, GlyphFonts, GridCanvas, GridCellSize,
        GridStack, GridWriter, LayerPlacement, LineStyle, TerminalGrid, TextLine, TextOverlay,
    },
};

/// The subject layer, kept apart from the pivot marker so both can hold a `LayerPlacement`.
type SubjectOnly = (With<PlacementSubject>, Without<PlacementPivotMarker>);

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::LayerPlacement);
const NAME: &str = "Layer placement";
const SUBJECT_NAME: &str = "Layer placement subject";
const MARKER_NAME: &str = "Layer placement pivot";
const TEXT_NAME: &str = "Layer placement text";
/// The `Name` that `src/main.rs` gives the window camera.
const CAMERA_NAME: &str = "Main camera";
const COLUMNS: u32 = 78;
const ROWS: u32 = 40;
const SUBJECT_COLUMNS: u32 = 20;
const SUBJECT_ROWS: u32 = 10;
/// Where the subject's top-left cell sits in the stack, in cells.
const SUBJECT_CELL: IVec2 = IVec2::new(30, 15);
const START_PIVOT_CELL: IVec2 = IVec2::new(10, 5);
const BACKGROUND_PARALLAX: f32 = 0.5;
/// Extra background cells on every side: the camera's full travel (5 steps of 32 pixels), so the
/// window stays covered at every camera position.
const BACKGROUND_MARGIN_CELLS: u32 = 10;
const BACKGROUND_COLUMNS: u32 = COLUMNS + 2 * BACKGROUND_MARGIN_CELLS;
const BACKGROUND_ROWS: u32 = ROWS + 2 * BACKGROUND_MARGIN_CELLS;
/// The `Name` of the scene header grid that the menu code spawns.
const HEADER_NAME: &str = "Scene header";
const CAMERA_STEP_PIXELS: f32 = 32.0;
const CAMERA_STEP_LIMIT: i32 = 5;
const ROTATION_STEP_COUNT: i32 = 24;
const ROTATION_STEP_RADIANS: f32 = 2.0 * PI / 24.0;
const ZOOM_STEP: f32 = 0.25;
const ZOOM_STEP_MINIMUM: i32 = -3;
const ZOOM_STEP_MAXIMUM: i32 = 12;
const READOUT_COLUMN: i32 = 2;
const READOUT_WIDTH: u32 = 80;
const CAMERA_ROW: i32 = 36;
const ROTATION_ROW: i32 = 37;
const ZOOM_ROW: i32 = 38;
const PIVOT_ROW: i32 = 39;
const DOT_BACKGROUND: Color = Color::srgb(0.04, 0.04, 0.1);
const DOT_FOREGROUND: Color = Color::srgb(0.3, 0.3, 0.45);
const CROSS_FOREGROUND: Color = Color::srgb(0.6, 0.6, 0.9);
const SUBJECT_BACKGROUND: Color = Color::srgb(0.1, 0.35, 0.4);
const MARKER_FOREGROUND: Color = Color::srgb(1.0, 0.6, 0.1);
/// Distance in cells between the crosses of the background.
const CROSS_SPACING: i32 = 6;

/// Marks the layer that is rotated and zoomed.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct PlacementSubject;

/// Marks the layer with the cross on the subject's pivot.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct PlacementPivotMarker;

/// Marks the text layer that is fixed on screen.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct PlacementText;

/// The key-driven steps of the scene. It is game state, so savestates keep it.
#[derive(Resource, Reflect, Debug, Clone, PartialEq)]
#[reflect(Resource, Default)]
struct LayerPlacementDemo {
    /// The camera position in steps of [`CAMERA_STEP_PIXELS`], x right and y up (world axes).
    camera_steps: IVec2,
    /// Counterclockwise turns of 15 degrees, from 0 to 23.
    rotation_steps: i32,
    /// Zoom quarters above or below 1.
    zoom_steps: i32,
    whole_number_zoom: bool,
    /// The pivot in cells from the subject's top-left corner, x right and y down.
    pivot_cell: IVec2,
}

impl Default for LayerPlacementDemo {
    fn default() -> Self {
        Self {
            camera_steps: IVec2::ZERO,
            rotation_steps: 0,
            zoom_steps: 0,
            whole_number_zoom: false,
            pivot_cell: START_PIVOT_CELL,
        }
    }
}

/// What can go wrong in this scene besides the shared demo errors.
#[derive(Debug)]
enum LayerPlacementSceneError {
    /// The window camera with [`CAMERA_NAME`] does not exist.
    CameraMissing,
    /// The subject layer's font is not loaded, so its cell size is not known.
    CellSizeUnknown,
}

impl fmt::Display for LayerPlacementSceneError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CameraMissing => write!(formatter, "no Camera2d is named {CAMERA_NAME}"),
            Self::CellSizeUnknown => write!(formatter, "the subject layer's cell size is unknown"),
        }
    }
}

impl std::error::Error for LayerPlacementSceneError {}

/// The cell size of a layer, or the scene error when its font is not loaded.
fn known_cell_size(cell_size: &GridCellSize) -> Result<UVec2, LayerPlacementSceneError> {
    cell_size
        .get()
        .ok_or(LayerPlacementSceneError::CellSizeUnknown)
}

/// Registers the layer placement scene.
pub fn register(app: &mut App) {
    app.init_resource::<LayerPlacementDemo>()
        .register_saved_resource::<LayerPlacementDemo>()
        .register_saved_component::<PlacementSubject>()
        .register_saved_component::<PlacementPivotMarker>()
        .register_saved_component::<PlacementText>()
        .add_systems(OnEnter(SCREEN), spawn_layer_placement)
        .add_systems(
            Update,
            (
                pin_header,
                step_camera,
                step_rotation_and_zoom,
                step_pivot,
                follow_pivot_marker,
                write_readout,
            )
                .chain()
                .run_if(in_state(SCREEN)),
        )
        .add_systems(Update, move_window_camera);
}

fn spawn_layer_placement(mut commands: Commands, fonts: Res<GlyphFonts>) -> Result {
    let mut text = TextOverlay::new(&fonts, &DRAWING_FONT, COLUMNS, ROWS)?;
    text.label(
        IVec2::new(1, 0),
        "Arrows: camera   Q and E: rotate   Z and X: zoom   N: whole-number zoom   \
         W A S D: pivot",
    );
    text.label(
        IVec2::new(1, 1),
        "Background: parallax 0.5. Subject: moves with the world. This text: parallax 0, \
         fixed on screen.",
    );
    commands.insert_resource(LayerPlacementDemo::default());
    // The pivot is in pixels, so it needs the cell size once. The marker's cell part follows the
    // subject; its pixel part (the pivot and the half-cell nudge) is set every frame by
    // `follow_pivot_marker`, and starts at the same value here.
    let cell_size = fonts.cell_size(&DRAWING_FONT)?.as_vec2();
    let start_pivot = START_PIVOT_CELL.as_vec2() * cell_size;
    let background = build_background()?;
    let marker = GridCanvas::new(1, 1, Cell::new('+', MARKER_FOREGROUND, Color::NONE));
    commands.spawn((
        Name::new(format!("{NAME} stack")),
        GridStack,
        Transform::from_translation(SCENE_TOP_LEFT),
        DemoScreenContent,
        Saved,
        children![
            (
                Name::new(NAME),
                TerminalGrid::from(background),
                DRAWING_FONT,
                LayerPlacement::new()
                    .with_offset_in_cells(IVec2::splat(-BACKGROUND_MARGIN_CELLS.cast_signed()))
                    .with_parallax(Vec2::splat(BACKGROUND_PARALLAX), CAMERA_NAME),
            ),
            (
                Name::new(SUBJECT_NAME),
                TerminalGrid::from(build_subject()),
                DRAWING_FONT,
                PlacementSubject,
                LayerPlacement::new()
                    .with_offset_in_cells(SUBJECT_CELL)
                    .with_pivot(start_pivot),
            ),
            (
                Name::new(MARKER_NAME),
                TerminalGrid::from(marker),
                DRAWING_FONT,
                PlacementPivotMarker,
                LayerPlacement::new()
                    .with_offset_in_cells(SUBJECT_CELL)
                    .with_pixel_offset(start_pivot - cell_size / 2.0),
                Pickable::IGNORE,
            ),
            (
                Name::new(TEXT_NAME),
                text.into_layer(),
                PlacementText,
                LayerPlacement::new().with_parallax(Vec2::ZERO, CAMERA_NAME),
                Pickable::IGNORE,
            ),
        ],
    ));
    Ok(())
}

/// Dots with a brighter cross every few cells, so a shifted layer is easy to see.
fn build_background() -> Result<GridCanvas, DemoError> {
    let mut canvas = GridCanvas::new(
        BACKGROUND_COLUMNS,
        BACKGROUND_ROWS,
        Cell::new(' ', Color::WHITE, DOT_BACKGROUND),
    );
    for y in 0..BACKGROUND_ROWS.cast_signed() {
        for x in 0..BACKGROUND_COLUMNS.cast_signed() {
            let cell = if x % CROSS_SPACING == 0 && y % CROSS_SPACING == 0 {
                Cell::new('+', CROSS_FOREGROUND, DOT_BACKGROUND)
            } else {
                Cell::new('.', DOT_FOREGROUND, DOT_BACKGROUND)
            };
            put_cell(&mut canvas, IVec2::new(x, y), cell)?;
        }
    }
    label(
        &mut canvas,
        IVec2::new(2, 30) + IVec2::splat(BACKGROUND_MARGIN_CELLS.cast_signed()),
        "Background layer, parallax 0.5",
    );
    Ok(canvas)
}

/// A boxed panel whose words show which way it is turned.
fn build_subject() -> GridCanvas {
    let mut canvas = GridCanvas::new(
        SUBJECT_COLUMNS,
        SUBJECT_ROWS,
        Cell::new(' ', Color::WHITE, SUBJECT_BACKGROUND),
    );
    canvas.draw_box(
        CellRectangle::new(0, 0, SUBJECT_COLUMNS, SUBJECT_ROWS),
        LineStyle::Heavy,
        CellPaint::new(BOX_FOREGROUND, SUBJECT_BACKGROUND),
    );
    for (column, row, text) in [
        (2, 1, "^ TOP"),
        (3, 4, "SUBJECT LAYER"),
        (1, 6, "rotates and zooms"),
        (2, 8, "v BOTTOM"),
    ] {
        let position = IVec2::new(column, row);
        canvas.write_text(
            position,
            text,
            CellPaint::new(Color::WHITE, SUBJECT_BACKGROUND),
        );
    }
    canvas
}

/// Gives the scene header, which the menu code spawns on entering the scene, a parallax of 0 so it
/// stays fixed on screen while the camera moves. Its offset is its spawn position, because the
/// placement writes the whole x and y. The menu code despawns the header with the scene (it is
/// `DemoScreenContent`) and spawns a fresh one on the next entry, so nothing needs removing.
fn pin_header(
    mut commands: Commands,
    headers: Query<(Entity, &Name, &Transform), Without<LayerPlacement>>,
) {
    for (header, name, transform) in &headers {
        if name.as_str() == HEADER_NAME {
            let corner = transform.translation.truncate();
            commands.entity(header).insert(
                LayerPlacement::new()
                    .with_pixel_offset(Vec2::new(corner.x, -corner.y))
                    .with_parallax(Vec2::ZERO, CAMERA_NAME),
            );
        }
    }
}

/// The result of a single-entity query, with a missing entity (the scene is gone for a frame
/// during a savestate load or a state change) as `None`.
fn present<T>(result: Result<T, QuerySingleError>) -> Result<Option<T>> {
    match result {
        Ok(found) => Ok(Some(found)),
        Err(QuerySingleError::NoEntities(_)) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn step_camera(keys: Res<ButtonInput<KeyCode>>, mut demo: ResMut<LayerPlacementDemo>) {
    let mut step = IVec2::ZERO;
    if keys.just_pressed(KeyCode::ArrowLeft) {
        step.x -= 1;
    }
    if keys.just_pressed(KeyCode::ArrowRight) {
        step.x += 1;
    }
    if keys.just_pressed(KeyCode::ArrowDown) {
        step.y -= 1;
    }
    if keys.just_pressed(KeyCode::ArrowUp) {
        step.y += 1;
    }
    if step != IVec2::ZERO {
        let limit = IVec2::splat(CAMERA_STEP_LIMIT);
        demo.camera_steps = (demo.camera_steps + step).clamp(-limit, limit);
    }
}

/// The rotation in radians after `steps` turns of 15 degrees.
fn rotation_for_steps(steps: i32) -> f32 {
    steps as f32 * ROTATION_STEP_RADIANS
}

/// The zoom after `steps` quarters above or below 1.
fn zoom_for_steps(steps: i32) -> f32 {
    1.0 + steps as f32 * ZOOM_STEP
}

fn step_rotation_and_zoom(
    keys: Res<ButtonInput<KeyCode>>,
    mut demo: ResMut<LayerPlacementDemo>,
    mut subjects: Query<&mut LayerPlacement, With<PlacementSubject>>,
) -> Result {
    let mut next = demo.clone();
    if keys.just_pressed(KeyCode::KeyQ) {
        next.rotation_steps += 1;
    }
    if keys.just_pressed(KeyCode::KeyE) {
        next.rotation_steps -= 1;
    }
    next.rotation_steps = next.rotation_steps.rem_euclid(ROTATION_STEP_COUNT);
    if keys.just_pressed(KeyCode::KeyX) {
        next.zoom_steps += 1;
    }
    if keys.just_pressed(KeyCode::KeyZ) {
        next.zoom_steps -= 1;
    }
    next.zoom_steps = next.zoom_steps.clamp(ZOOM_STEP_MINIMUM, ZOOM_STEP_MAXIMUM);
    if keys.just_pressed(KeyCode::KeyN) {
        next.whole_number_zoom = !next.whole_number_zoom;
    }
    if next == *demo {
        return Ok(());
    }
    let Some(mut subject) = present(subjects.single_mut())? else {
        return Ok(());
    };
    subject.set_rotation(rotation_for_steps(next.rotation_steps));
    subject.set_zoom(zoom_for_steps(next.zoom_steps));
    subject.set_whole_number_zoom(next.whole_number_zoom);
    *demo = next;
    Ok(())
}

fn step_pivot(
    keys: Res<ButtonInput<KeyCode>>,
    mut demo: ResMut<LayerPlacementDemo>,
    mut subjects: Query<(&mut LayerPlacement, &GridCellSize), With<PlacementSubject>>,
) -> Result {
    let mut step = IVec2::ZERO;
    if keys.just_pressed(KeyCode::KeyA) {
        step.x -= 1;
    }
    if keys.just_pressed(KeyCode::KeyD) {
        step.x += 1;
    }
    if keys.just_pressed(KeyCode::KeyW) {
        step.y -= 1;
    }
    if keys.just_pressed(KeyCode::KeyS) {
        step.y += 1;
    }
    if step == IVec2::ZERO {
        return Ok(());
    }
    let highest = IVec2::new(SUBJECT_COLUMNS.cast_signed(), SUBJECT_ROWS.cast_signed());
    let pivot_cell = (demo.pivot_cell + step).clamp(IVec2::ZERO, highest);
    if pivot_cell == demo.pivot_cell {
        return Ok(());
    }
    let Some((mut subject, cell_size)) = present(subjects.single_mut())? else {
        return Ok(());
    };
    let cell_size = known_cell_size(cell_size)?;
    subject.move_pivot(pivot_cell.as_vec2() * cell_size.as_vec2());
    demo.pivot_cell = pivot_cell;
    Ok(())
}

/// Puts the cross where the subject's pivot is drawn: the pivot plus the offset, whatever the
/// rotation and zoom. The marker shares the subject's cell offset, and its pixel offset adds the
/// pivot and moves the cross half a cell back, so its center, not its corner, is on the pivot.
fn follow_pivot_marker(
    subjects: Query<(&LayerPlacement, &GridCellSize), SubjectOnly>,
    mut markers: Query<&mut LayerPlacement, With<PlacementPivotMarker>>,
) -> Result {
    let Some((subject, cell_size)) = present(subjects.single())? else {
        return Ok(());
    };
    let Some(mut marker) = present(markers.single_mut())? else {
        return Ok(());
    };
    let half_cell = known_cell_size(cell_size)?.as_vec2() / 2.0;
    let cells = subject.offset_in_cells();
    let pixels = subject.pixel_offset() + subject.pivot() - half_cell;
    if marker.offset_in_cells() != cells {
        marker.set_offset_in_cells(cells);
    }
    if marker.pixel_offset() != pixels {
        marker.set_pixel_offset(pixels);
    }
    Ok(())
}

/// Moves the window camera to the demo's camera steps while the scene shows, and back to the
/// origin once it has been left (also after a savestate load that skipped the exit).
fn move_window_camera(
    state: Res<State<DemoScreen>>,
    demo: Res<LayerPlacementDemo>,
    mut cameras: Query<(&Name, &mut Transform), With<Camera2d>>,
    mut shifted: Local<bool>,
) -> Result {
    let in_scene = *state.get() == SCREEN;
    if !in_scene && !*shifted {
        return Ok(());
    }
    let target = if in_scene {
        demo.camera_steps.as_vec2() * CAMERA_STEP_PIXELS
    } else {
        Vec2::ZERO
    };
    let (_, mut transform) = cameras
        .iter_mut()
        .find(|(name, _)| name.as_str() == CAMERA_NAME)
        .ok_or(LayerPlacementSceneError::CameraMissing)?;
    if transform.translation.truncate() != target {
        transform.translation.x = target.x;
        transform.translation.y = target.y;
    }
    *shifted = in_scene;
    Ok(())
}

fn camera_text(camera_steps: IVec2) -> String {
    let pixels = camera_steps.as_vec2() * CAMERA_STEP_PIXELS;
    format!("Camera {}, {} px", pixels.x as i32, pixels.y as i32)
}

fn rotation_text(placement: &LayerPlacement) -> String {
    format!(
        "Rotation {} deg",
        placement.rotation().to_degrees().round() as i32
    )
}

fn zoom_text(placement: &LayerPlacement) -> String {
    let whole = if placement.whole_number_zoom() {
        "on"
    } else {
        "off"
    };
    format!(
        "Zoom {:.2}, drawn {:.2}, whole-number zoom {whole}",
        placement.zoom(),
        placement.drawn_zoom()
    )
}

fn pivot_text(placement: &LayerPlacement, cell_size: UVec2) -> String {
    let (pivot, offset) = (placement.pivot(), placement.total_pixel_offset(cell_size));
    format!(
        "Pivot {:.0}, {:.0} px, offset {:.1}, {:.1} px",
        pivot.x, pivot.y, offset.x, offset.y
    )
}

fn write_readout(
    demo: Res<LayerPlacementDemo>,
    subjects: Query<(&LayerPlacement, &GridCellSize), With<PlacementSubject>>,
    mut text_layers: Query<GridWriter, With<PlacementText>>,
) -> Result {
    let Some((subject, cell_size)) = present(subjects.single())? else {
        return Ok(());
    };
    let cell_size = known_cell_size(cell_size)?;
    let Some(mut text_layer) = present(text_layers.single_mut())? else {
        return Ok(());
    };
    for (row, line) in [
        (CAMERA_ROW, camera_text(demo.camera_steps)),
        (ROTATION_ROW, rotation_text(subject)),
        (ZOOM_ROW, zoom_text(subject)),
        (PIVOT_ROW, pivot_text(subject, cell_size)),
    ] {
        text_layer.write_truncated_text(
            TextLine::new(IVec2::new(READOUT_COLUMN, row), READOUT_WIDTH),
            &line,
            CellPaint::new(Color::WHITE, Color::BLACK),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_turn_into_degrees_and_zoom() {
        assert!((rotation_for_steps(6) - PI / 2.0).abs() < 1e-5);
        assert_eq!(zoom_for_steps(ZOOM_STEP_MINIMUM), 0.25);
        assert_eq!(zoom_for_steps(2), 1.5);
    }

    #[test]
    fn readout_lines_have_the_expected_text() {
        assert_eq!(camera_text(IVec2::new(1, 1)), "Camera 32, 32 px");
        let mut placement = LayerPlacement::new().with_pivot(Vec2::new(176.0, 80.0));
        placement.set_rotation(rotation_for_steps(1));
        placement.set_zoom(1.5);
        assert_eq!(rotation_text(&placement), "Rotation 15 deg");
        assert_eq!(
            zoom_text(&placement),
            "Zoom 1.50, drawn 1.50, whole-number zoom off"
        );
        placement.set_whole_number_zoom(true);
        assert_eq!(
            zoom_text(&placement),
            "Zoom 1.50, drawn 2.00, whole-number zoom on"
        );
        let with_cells = placement.with_offset_in_cells(IVec2::new(1, 2));
        assert_eq!(
            pivot_text(&with_cells, UVec2::new(16, 16)),
            "Pivot 176, 80 px, offset 16.0, 32.0 px"
        );
    }

    #[test]
    fn the_readout_fits_the_text_layer() {
        const { assert!(PIVOT_ROW < ROWS.cast_signed()) };
        const { assert!(READOUT_COLUMN.cast_unsigned() + READOUT_WIDTH <= COLUMNS * 2) };
    }
}
