//! Viewport picking: two cameras over one grid, and which one a pointer hit comes from.
//!
//! The main camera fills the window. A second camera with a higher order draws the right half of
//! the window at 2x zoom, on top. The picking events report the hit of the higher camera wherever
//! both see the pointer, and name it. `GridPointer` picks the camera the same way (the highest
//! order whose viewport holds the pointer), so its row shows the layer and cell that
//! `topmost_layer_under_main_pointer` finds, which agrees with the events here.

use asciibevy::{FontLookupError, prelude::*, save_state::SaveStateAppExt};
use bevy::{
    camera::Viewport, ecs::system::SystemParam, picking::backend::HitData, prelude::*,
    window::PrimaryWindow,
};

use crate::demo::{DRAWING_FONT, DemoScene, DemoScreen, DemoScreenContent, SCENE_TOP_LEFT};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::ViewportPicking);
const GRID_NAME: &str = "Viewport picking";
const TEXT_NAME: &str = "Viewport picking text";
const CAMERA_NAME: &str = "Viewport picking camera";
const GRID_COLUMNS: u32 = 40;
const GRID_ROWS: u32 = 20;
/// The drawing grid's size in pixels: 40 by 20 cells of 16 by 16.
const GRID_SIZE_PIXELS: Vec2 = Vec2::new(640.0, 320.0);
/// The second camera draws above the main camera, whose order is 0.
const CAMERA_ORDER: isize = 1;
/// Orthographic scale of the second camera: 0.5 shows half as much world, which is 2x zoom.
const ZOOM_SCALE: f32 = 0.5;
/// The world point the second camera is centered on: the middle of the grid.
const FOCUS: Vec2 = Vec2::new(
    SCENE_TOP_LEFT.x + GRID_SIZE_PIXELS.x / 2.0,
    SCENE_TOP_LEFT.y - GRID_SIZE_PIXELS.y / 2.0,
);
const HIT_ROW: i32 = 16;
const POINTER_ROW: i32 = 17;
const HINT_ROWS: [(i32, &str); 2] = [
    (
        18,
        "Left half: main camera. Right half: second camera, 2x zoom.",
    ),
    (
        19,
        "Where both see the pointer, the higher camera order wins.",
    ),
];
const INITIAL_READOUT: [(i32, &str); 2] = [
    (HIT_ROW, "Hit: none"),
    (POINTER_ROW, "GridPointer: no pointer"),
];
const BLOCKS: [(CellRectangle, Color); 3] = [
    (CellRectangle::new(2, 2, 8, 6), Color::srgb(0.15, 0.3, 0.6)),
    (CellRectangle::new(12, 3, 8, 6), Color::srgb(0.1, 0.5, 0.2)),
    (CellRectangle::new(24, 2, 6, 8), Color::srgb(0.5, 0.2, 0.2)),
];
const TITLE: &str = "Hover or click the grid";
const TITLE_FOREGROUND: Color = Color::srgb(1.0, 1.0, 0.3);

/// Marks the second camera, whose viewport follows the right half of the window.
#[derive(Component, Debug)]
struct ViewportPickingCamera;

/// Marks the drawing layer of the scene.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct ViewportPickingDrawing;

/// Marks the text layer of the scene.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct ViewportPickingText;

/// The new text of one readout row. `GridPointer` reads every grid, which a `GridWriter` query
/// in the same system would conflict with, so the readers send rows to a writer system.
#[derive(Message, Debug)]
struct ReadoutRow {
    row: i32,
    text: String,
}

/// Registers the viewport picking scene.
pub fn register(app: &mut App) {
    app.add_message::<ReadoutRow>()
        .register_saved_component::<ViewportPickingDrawing>()
        .register_saved_component::<ViewportPickingText>()
        .add_observer(show_over)
        .add_observer(show_move)
        .add_observer(show_click)
        .add_systems(OnEnter(SCREEN), spawn_viewport_picking_demo)
        .add_systems(
            Update,
            (fit_viewport, show_pointer_readout, write_readout_rows)
                .chain()
                .run_if(in_state(SCREEN)),
        );
}

fn spawn_viewport_picking_demo(
    mut commands: Commands,
    fonts: Res<GlyphFonts>,
    windows: Query<&Window, With<PrimaryWindow>>,
) -> Result {
    let text = build_text_layer(&fonts)?;
    commands.spawn((
        Name::new(format!("{GRID_NAME} stack")),
        GridStack,
        Transform::from_translation(SCENE_TOP_LEFT),
        DemoScreenContent,
        Saved,
        children![
            (
                Name::new(GRID_NAME),
                ViewportPickingDrawing,
                TerminalGrid::from(build_drawing()),
                DRAWING_FONT
            ),
            (Name::new(TEXT_NAME), ViewportPickingText, text.into_layer()),
        ],
    ));
    let viewport = right_half_viewport(windows.single()?.physical_size());
    commands.spawn((
        Name::new(CAMERA_NAME),
        Camera2d,
        Camera {
            order: CAMERA_ORDER,
            viewport: Some(viewport),
            clear_color: ClearColorConfig::None,
            ..default()
        },
        Projection::Orthographic(OrthographicProjection {
            scale: ZOOM_SCALE,
            ..OrthographicProjection::default_2d()
        }),
        Transform::from_translation(FOCUS.extend(0.0)),
        ViewportPickingCamera,
        DemoScreenContent,
    ));
    Ok(())
}

fn build_drawing() -> GridCanvas {
    let mut canvas = GridCanvas::new(
        GRID_COLUMNS,
        GRID_ROWS,
        Cell::new(' ', Color::WHITE, Color::NONE),
    );
    for (rectangle, color) in BLOCKS {
        canvas.fill_rectangle(rectangle, ' ', CellPaint::new(Color::WHITE, color));
    }
    canvas
}

fn build_text_layer(fonts: &GlyphFonts) -> Result<TextOverlay, FontLookupError> {
    let mut text = TextOverlay::new(fonts, &DRAWING_FONT, GRID_COLUMNS, GRID_ROWS)?;
    text.write(
        IVec2::ZERO,
        TITLE,
        CellPaint::new(TITLE_FOREGROUND, Color::NONE),
    );
    let width = GRID_COLUMNS * text.columns_per_drawing_column();
    for (row, readout) in INITIAL_READOUT.into_iter().chain(HINT_ROWS) {
        text.write_line(
            IVec2::new(0, row),
            width,
            readout,
            CellPaint::new(Color::WHITE, Color::BLACK),
        );
    }
    Ok(text)
}

/// The viewport that covers the right half of a window of `window_size` physical pixels. An odd
/// width gives the extra pixel to the right half, and the size is never zero.
fn right_half_viewport(window_size: UVec2) -> Viewport {
    let left_width = window_size.x / 2;
    Viewport {
        physical_position: UVec2::new(left_width, 0),
        physical_size: UVec2::new(window_size.x - left_width, window_size.y).max(UVec2::ONE),
        depth: 0.0..1.0,
    }
}

/// Keeps the second camera on the right half of the window when the window resizes.
fn fit_viewport(
    windows: Query<&Window, With<PrimaryWindow>>,
    mut cameras: Query<&mut Camera, With<ViewportPickingCamera>>,
) -> Result {
    let wanted = right_half_viewport(windows.single()?.physical_size());
    for mut camera in &mut cameras {
        let is_current = camera.viewport.as_ref().is_some_and(|current| {
            current.physical_position == wanted.physical_position
                && current.physical_size == wanted.physical_size
        });
        if !is_current {
            camera.viewport = Some(wanted.clone());
        }
    }
    Ok(())
}

fn layer_label(layer_name: &str) -> &str {
    let label = layer_name
        .strip_prefix(GRID_NAME)
        .map_or(layer_name, str::trim);
    if label.is_empty() { "bottom" } else { label }
}

fn hit_text(layer_name: &str, cell: Option<IVec2>, camera_name: &str) -> String {
    let label = layer_label(layer_name);
    match cell {
        Some(cell) => format!("Hit: {label} {},{} by {camera_name}", cell.x, cell.y),
        None => format!("Hit: {label} outside by {camera_name}"),
    }
}

/// The "GridPointer:" row: the layer and cell under the main pointer, "none" when nothing is hit,
/// or "no pointer" without a pointer on the window.
fn pointer_text(has_pointer: bool, hit: Option<(&str, IVec2)>) -> String {
    match (has_pointer, hit) {
        (false, _) => "GridPointer: no pointer".to_owned(),
        (true, None) => "GridPointer: none".to_owned(),
        (true, Some((layer_name, cell))) => {
            format!(
                "GridPointer: {} {},{}",
                layer_label(layer_name),
                cell.x,
                cell.y
            )
        }
    }
}

fn show_pointer_readout(
    pointer: GridPointer,
    drawings: Query<&ChildOf, With<ViewportPickingDrawing>>,
    names: Query<&Name>,
    mut rows: MessageWriter<ReadoutRow>,
) -> Result {
    // The scene's grids are gone for a frame during a savestate load or a state change.
    let Ok(drawing_child) = drawings.single() else {
        return Ok(());
    };
    let hit = pointer
        .topmost_layer_under_main_pointer(drawing_child.parent())
        .and_then(|hit| {
            names
                .get(hit.layer)
                .ok()
                .map(|name| (name.as_str(), hit.cell))
        });
    rows.write(ReadoutRow {
        row: POINTER_ROW,
        text: pointer_text(pointer.main_pointer_position().is_some(), hit),
    });
    Ok(())
}

fn write_readout_rows(
    mut rows: MessageReader<ReadoutRow>,
    mut text_layers: Query<GridWriter, With<ViewportPickingText>>,
) {
    // The scene is gone for a frame during a savestate load or a state change.
    let Some(mut text_layer) = text_layers.iter_mut().next() else {
        return;
    };
    for readout in rows.read() {
        let line = TextLine::new(IVec2::new(0, readout.row), text_layer.width());
        text_layer.write_truncated_text(
            line,
            &readout.text,
            CellPaint::new(Color::WHITE, Color::BLACK),
        );
    }
}

/// Matches the two grid layers of this scene.
type SceneLayerFilter = Or<(With<ViewportPickingDrawing>, With<ViewportPickingText>)>;

/// What an observer of a pointer event needs to report the layer, the cell, and the camera.
#[derive(SystemParam)]
struct HitReadout<'w, 's> {
    pointer: GridPointer<'w, 's>,
    names: Query<'w, 's, &'static Name>,
    scene_layers: Query<'w, 's, (), SceneLayerFilter>,
    rows: MessageWriter<'w, ReadoutRow>,
}

impl HitReadout<'_, '_> {
    fn show(&mut self, layer: Entity, hit: &HitData) -> Result {
        // Events bubble through the stack and the window, and other scenes' grids send events to
        // these observers too: only this scene's two layers report.
        if !self.scene_layers.contains(layer) {
            return Ok(());
        }
        let layer_name = self.names.get(layer)?;
        let camera_name = self.names.get(hit.camera)?;
        let text = hit_text(
            layer_name,
            self.pointer.cell_at_hit(layer, hit),
            camera_name,
        );
        self.rows.write(ReadoutRow { row: HIT_ROW, text });
        Ok(())
    }
}

fn show_over(on: On<PointerOver>, mut readout: HitReadout) -> Result {
    readout.show(on.entity, &on.hit)
}

fn show_move(on: On<PointerMove>, mut readout: HitReadout) -> Result {
    readout.show(on.entity, &on.hit)
}

fn show_click(on: On<PointerClick>, mut readout: HitReadout) -> Result {
    readout.show(on.entity, &on.hit)
}
