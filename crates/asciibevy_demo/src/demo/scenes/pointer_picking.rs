//! Pointer picking: the layer and cell under the mouse or a finger, read two ways.
//!
//! The "Helper" line comes from `GridPointer::topmost_layer_at` every frame. The "Event" and
//! "Click" lines come from observers on the layers: the "Event" line from `PointerOver` and
//! `PointerMove` with the cell from `GridPointer::cell_at_hit`, the "Click" line from the library's
//! `CellClicked` event, which already carries the cell. The "Drag" line shows the last
//! `CellDragEnd` ("Drag: bottom 6,5 to 8,4") or `CellDragCancelled` ("Drag: bottom 6,5 cancelled").
//! The top layer draws
//! a magenta box but has `Pickable::IGNORE`, so neither way ever reports it, and the "Ignored" line
//! shows its cell under the pointer and that it is not pickable. Spaces in the words, and cells
//! with no glyph and no background, are not hit either, so the layer below shows through.

use asciibevy::{FontLookupError, prelude::*, save_state::SaveStateAppExt};
use bevy::{
    ecs::{query::QuerySingleError, reflect::ReflectComponent, system::SystemParam},
    input::common_conditions::input_just_pressed,
    picking::backend::HitData,
    prelude::*,
};

use crate::demo::{DRAWING_FONT, DemoScene, DemoScreen, DemoScreenContent, SCENE_TOP_LEFT};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::PointerPicking);
const STACK_COLUMNS: u32 = 40;
const STACK_ROWS: u32 = 22;
const LAYER_NAME_PREFIX: &str = "Pointer picking ";
const HELPER_ROW: i32 = 16;
const EVENT_ROW: i32 = 17;
const CLICK_ROW: i32 = 18;
const IGNORED_ROW: i32 = 19;
const BLOCKING_ROW: i32 = 20;
const DRAG_ROW: i32 = 21;
const EVENT_LABEL: &str = "Event:";
const CLICK_LABEL: &str = "Click:";
const INITIAL_READOUT: [(i32, &str); 6] = [
    (HELPER_ROW, "Helper: none"),
    (EVENT_ROW, "Event: none"),
    (CLICK_ROW, "Click: none"),
    (IGNORED_ROW, "Ignored: none"),
    (BLOCKING_ROW, "Blocking: on (B toggles)"),
    (DRAG_ROW, "Drag: none"),
];
/// The bottom layer cells that draw a dot over the sprite: two cells wide, one tall.
const SPRITE_CELLS: CellRectangle = CellRectangle::new(16, 13, 2, 1);
/// The sprite's size in pixels: `SPRITE_CELLS` at 16 pixels a drawing cell.
const SPRITE_SIZE: Vec2 = Vec2::new(32.0, 16.0);
/// The middle of `SPRITE_CELLS` in pixels from the stack's top-left corner, y down.
const SPRITE_CENTER_IN_PIXELS: Vec2 = Vec2::new(272.0, 216.0);
/// The sprite's world z relative to the stack: behind the bottom layer, which sits at 0.
const SPRITE_Z_OFFSET: f32 = -0.5;
const SPRITE_COLOR: Color = Color::srgb(1.0, 0.6, 0.1);
const FILLED_BLOCKS: [(CellRectangle, Color); 3] = [
    (CellRectangle::new(2, 2, 8, 6), Color::srgb(0.15, 0.3, 0.6)),
    (
        CellRectangle::new(14, 4, 10, 8),
        Color::srgb(0.15, 0.5, 0.25),
    ),
    (
        CellRectangle::new(28, 2, 8, 12),
        Color::srgb(0.55, 0.2, 0.2),
    ),
];
const IGNORED_BLOCK: CellRectangle = CellRectangle::new(26, 3, 6, 5);
const IGNORED_COLOR: Color = Color::srgba(0.9, 0.2, 0.8, 0.85);
/// Words as drawing column, row, and text. The space inside the last one is not hit.
const WORDS: [(i32, i32, &str); 3] = [
    (0, 0, "Move or click the pointer"),
    (3, 3, "Hello"),
    (14, 6, "pointer picking"),
];
const WORDS_FOREGROUND: Color = Color::srgb(1.0, 1.0, 0.3);

/// Marks the stack of the pointer picking scene.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
pub struct PointerPickingStack;

/// Marks every layer of the pointer picking scene, so its observers ignore other grids.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
pub struct PointerPickingLayer;

/// Marks the text layer, which holds the readout rows.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
pub struct PointerPickingText;

/// Marks the layer that has `Pickable::IGNORE`.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
pub struct PointerPickingIgnored;

/// Marks the bottom layer, the one over the sprite, whose blocking the B key toggles.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
pub struct PointerPickingBlocker;

/// Registers the pointer picking scene.
pub fn register(app: &mut App) {
    app.register_saved_component::<PointerPickingStack>()
        .register_saved_component::<PointerPickingBlocker>()
        .register_saved_component::<PointerPickingLayer>()
        .register_saved_component::<PointerPickingText>()
        .register_saved_component::<PointerPickingIgnored>()
        .add_message::<ReadoutRow>()
        .add_observer(show_over)
        .add_observer(show_move)
        .add_observer(show_click)
        .add_observer(show_drag_end)
        .add_observer(show_drag_cancelled)
        .add_systems(OnEnter(SCREEN), spawn_pointer_picking_demo)
        .add_systems(
            Update,
            (show_helper_readout, write_readout_rows)
                .chain()
                .run_if(in_state(SCREEN)),
        )
        .add_systems(
            Update,
            toggle_blocking.run_if(in_state(SCREEN).and_then(input_just_pressed(KeyCode::KeyB))),
        );
}

fn spawn_pointer_picking_demo(mut commands: Commands, fonts: Res<GlyphFonts>) -> Result {
    let text = build_text_layer(&fonts)?;
    commands.spawn((
        Name::new("Pointer picking stack"),
        GridStack,
        Transform::from_translation(SCENE_TOP_LEFT),
        DemoScreenContent,
        Saved,
        PointerPickingStack,
        children![
            (
                Name::new(format!("{LAYER_NAME_PREFIX}bottom")),
                TerminalGrid::from(build_bottom_layer()),
                DRAWING_FONT,
                PointerPickingLayer,
                PointerPickingBlocker,
            ),
            (
                Name::new(format!("{LAYER_NAME_PREFIX}text")),
                text.into_layer(),
                PointerPickingLayer,
                PointerPickingText,
            ),
            (
                Name::new(format!("{LAYER_NAME_PREFIX}ignored")),
                TerminalGrid::from(build_ignored_layer()),
                DRAWING_FONT,
                PointerPickingLayer,
                PointerPickingIgnored,
                Pickable::IGNORE,
            ),
        ],
    ));
    // Not Saved: `Sprite` is not registered for savestates, and the scene respawns it on entry.
    commands.spawn((
        Name::new("Pointer picking sprite"),
        Sprite::from_color(SPRITE_COLOR, SPRITE_SIZE),
        Transform::from_translation(sprite_center()),
        Pickable::default(),
        DemoScreenContent,
    ));
    Ok(())
}

/// The world position of the sprite's center: the middle of its cells, a little behind the stack.
fn sprite_center() -> Vec3 {
    Vec3::new(
        SCENE_TOP_LEFT.x + SPRITE_CENTER_IN_PIXELS.x,
        SCENE_TOP_LEFT.y - SPRITE_CENTER_IN_PIXELS.y,
        SCENE_TOP_LEFT.z + SPRITE_Z_OFFSET,
    )
}

/// Toggles whether the bottom layer blocks the layers and sprites below it.
fn toggle_blocking(
    mut commands: Commands,
    layers: Query<(Entity, Option<&Pickable>), With<PointerPickingBlocker>>,
    mut rows: MessageWriter<ReadoutRow>,
) -> Result {
    let (layer, pickable) = layers.single()?;
    let was_blocking = pickable.is_none_or(|pickable| pickable.should_block_lower);
    let now_blocking = !was_blocking;
    commands.entity(layer).insert(Pickable {
        should_block_lower: now_blocking,
        is_hoverable: true,
    });
    rows.write(ReadoutRow {
        row: BLOCKING_ROW,
        text: blocking_text(now_blocking),
    });
    Ok(())
}

fn blocking_text(is_blocking: bool) -> String {
    format!(
        "Blocking: {} (B toggles)",
        if is_blocking { "on" } else { "off" }
    )
}

fn transparent_canvas() -> GridCanvas {
    GridCanvas::new(
        STACK_COLUMNS,
        STACK_ROWS,
        Cell::new(' ', Color::WHITE, Color::NONE),
    )
}

/// Filled blocks on a layer that is otherwise empty, so some cells are hit and some are not.
fn build_bottom_layer() -> GridCanvas {
    let mut canvas = transparent_canvas();
    for (rectangle, color) in FILLED_BLOCKS {
        canvas.fill_rectangle(rectangle, ' ', CellPaint::new(Color::WHITE, color));
    }
    // A glyph without a background is hit by picking but lets the sprite behind it show.
    canvas.fill_rectangle(SPRITE_CELLS, '.', CellPaint::new(Color::WHITE, Color::NONE));
    canvas
}

fn build_ignored_layer() -> GridCanvas {
    let mut canvas = transparent_canvas();
    canvas.fill_rectangle(
        IGNORED_BLOCK,
        ' ',
        CellPaint::new(Color::WHITE, IGNORED_COLOR),
    );
    canvas
}

fn build_text_layer(fonts: &GlyphFonts) -> Result<TextOverlay, FontLookupError> {
    let mut text = TextOverlay::new(fonts, &DRAWING_FONT, STACK_COLUMNS, STACK_ROWS)?;
    for (drawing_column, row, words) in WORDS {
        text.write(
            IVec2::new(drawing_column, row),
            words,
            CellPaint::new(WORDS_FOREGROUND, Color::NONE),
        );
    }
    let width = STACK_COLUMNS * text.columns_per_drawing_column();
    for (row, readout) in INITIAL_READOUT {
        text.write_line(
            IVec2::new(0, row),
            width,
            readout,
            CellPaint::new(Color::WHITE, Color::BLACK),
        );
    }
    Ok(text)
}

fn layer_label(layer_name: &str) -> &str {
    layer_name
        .strip_prefix(LAYER_NAME_PREFIX)
        .unwrap_or(layer_name)
}

/// The helper readout line; `hit` is the layer's name, its index in the stack, and the cell.
fn helper_text(hit: Option<(&str, usize, IVec2)>) -> String {
    match hit {
        Some((layer_name, layer_index, cell)) => format!(
            "Helper: {} {},{} layer {}",
            layer_label(layer_name),
            cell.x,
            cell.y,
            layer_index
        ),
        None => "Helper: none".to_owned(),
    }
}

fn event_text(label: &str, layer_name: &str, cell: Option<IVec2>) -> String {
    match cell {
        Some(cell) => format!("{label} {} {},{}", layer_label(layer_name), cell.x, cell.y),
        None => format!("{label} {} outside", layer_label(layer_name)),
    }
}

/// The drag readout line: from `start` to `end`, or cancelled when the drag ended off the layer.
fn drag_text(layer_name: &str, start: IVec2, end: Option<IVec2>) -> String {
    let layer = layer_label(layer_name);
    match end {
        Some(end) => format!(
            "Drag: {layer} {},{} to {},{}",
            start.x, start.y, end.x, end.y
        ),
        None => format!("Drag: {layer} {},{} cancelled", start.x, start.y),
    }
}

fn ignored_text(pointer: &GridPointer, layer: Entity, position: Option<Vec2>) -> String {
    let Some(point) = position else {
        return "Ignored: none".to_owned();
    };
    match (
        pointer.cell_at(layer, point),
        pointer.layer_point(layer, point),
    ) {
        (Some(cell), Some(pixels)) => format!(
            "Ignored: cell {},{} at {:.0},{:.0} px, pickable {}",
            cell.x,
            cell.y,
            pixels.x,
            pixels.y,
            if pointer.is_pickable_at(layer, point) {
                "yes"
            } else {
                "no"
            }
        ),
        _ => "Ignored: outside".to_owned(),
    }
}

/// The new text of one readout row. The readers cannot write the grid themselves: `GridPointer`
/// reads every grid, which a `GridWriter` query in the same system would conflict with.
#[derive(Message, Debug)]
struct ReadoutRow {
    row: i32,
    text: String,
}

fn write_readout_rows(
    mut rows: MessageReader<ReadoutRow>,
    mut text_layers: Query<GridWriter, With<PointerPickingText>>,
) -> Result {
    for readout in rows.read() {
        let mut text_layer = match text_layers.single_mut() {
            Ok(text_layer) => text_layer,
            // The scene is gone for a frame during a savestate load or a state change.
            Err(QuerySingleError::NoEntities(_)) => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        let line = TextLine::new(IVec2::new(0, readout.row), text_layer.width());
        text_layer.write_truncated_text(
            line,
            &readout.text,
            CellPaint::new(Color::WHITE, Color::BLACK),
        );
    }
    Ok(())
}

fn show_helper_readout(
    pointer: GridPointer,
    stacks: Query<Entity, With<PointerPickingStack>>,
    ignored_layers: Query<Entity, With<PointerPickingIgnored>>,
    names: Query<&Name>,
    mut rows: MessageWriter<ReadoutRow>,
) -> Result {
    let (Ok(stack), Ok(ignored_layer)) = (stacks.single(), ignored_layers.single()) else {
        return Ok(());
    };
    let position = pointer.main_pointer_position();
    let hit = pointer.topmost_layer_under_main_pointer(stack);
    let hit_with_name = hit
        .map(|hit| {
            names
                .get(hit.layer)
                .map(|name| (name.as_str(), hit.layer_index, hit.cell))
        })
        .transpose()?;
    rows.write(ReadoutRow {
        row: HELPER_ROW,
        text: helper_text(hit_with_name),
    });
    rows.write(ReadoutRow {
        row: IGNORED_ROW,
        text: ignored_text(&pointer, ignored_layer, position),
    });
    Ok(())
}

/// What an observer of a pointer event on a layer needs to report its cell.
#[derive(SystemParam)]
struct EventReadout<'w, 's> {
    pointer: GridPointer<'w, 's>,
    layers: Query<'w, 's, &'static Name, With<PointerPickingLayer>>,
    rows: MessageWriter<'w, ReadoutRow>,
}

impl EventReadout<'_, '_> {
    fn show(&mut self, layer: Entity, hit: &HitData, row: i32, label: &str) {
        // Pointer events bubble up through the stack and the window, which are not layers of
        // this scene, and other scenes' grids send events to this observer too.
        let Ok(layer_name) = self.layers.get(layer) else {
            return;
        };
        let text = event_text(label, layer_name, self.pointer.cell_at_hit(layer, hit));
        self.rows.write(ReadoutRow { row, text });
    }

    fn show_drag(&mut self, layer: Entity, start: IVec2, end: Option<IVec2>) {
        // Other scenes' grids send cell events to this observer too.
        let Ok(layer_name) = self.layers.get(layer) else {
            return;
        };
        let text = drag_text(layer_name, start, end);
        self.rows.write(ReadoutRow {
            row: DRAG_ROW,
            text,
        });
    }

    fn show_cell(&mut self, layer: Entity, cell: IVec2, row: i32, label: &str) {
        // Other scenes' grids send cell events to this observer too.
        let Ok(layer_name) = self.layers.get(layer) else {
            return;
        };
        let text = event_text(label, layer_name, Some(cell));
        self.rows.write(ReadoutRow { row, text });
    }
}

fn show_over(on: On<PointerOver>, mut readout: EventReadout) {
    readout.show(on.entity, &on.hit, EVENT_ROW, EVENT_LABEL);
}

fn show_move(on: On<PointerMove>, mut readout: EventReadout) {
    readout.show(on.entity, &on.hit, EVENT_ROW, EVENT_LABEL);
}

fn show_click(click: On<CellClicked>, mut readout: EventReadout) {
    // A cell event comes only from a layer that was hit, so the cell is always known.
    readout.show_cell(click.layer, click.cell, CLICK_ROW, CLICK_LABEL);
}

fn show_drag_end(drag: On<CellDragEnd>, mut readout: EventReadout) {
    readout.show_drag(drag.layer, drag.start_cell, Some(drag.end_cell));
}

fn show_drag_cancelled(drag: On<CellDragCancelled>, mut readout: EventReadout) {
    readout.show_drag(drag.layer, drag.start_cell, None);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_drag_line_names_both_cells_or_says_cancelled() {
        let start = IVec2::new(2, 3);
        assert_eq!(
            drag_text("Pointer picking bottom", start, Some(IVec2::new(5, 4))),
            "Drag: bottom 2,3 to 5,4"
        );
        assert_eq!(
            drag_text("Pointer picking bottom", start, None),
            "Drag: bottom 2,3 cancelled"
        );
    }

    #[test]
    fn layer_names_lose_the_scene_prefix() {
        assert_eq!(layer_label("Pointer picking text"), "text");
        assert_eq!(layer_label("Other grid"), "Other grid");
    }

    #[test]
    fn the_helper_line_names_layer_cell_and_index() {
        assert_eq!(
            helper_text(Some(("Pointer picking text", 1, IVec2::new(7, 3)))),
            "Helper: text 7,3 layer 1"
        );
        assert_eq!(helper_text(None), "Helper: none");
    }

    #[test]
    fn the_event_line_names_layer_and_cell() {
        let cell = Some(IVec2::new(6, 5));
        assert_eq!(
            event_text(EVENT_LABEL, "Pointer picking bottom", cell),
            "Event: bottom 6,5"
        );
        assert_eq!(
            event_text(CLICK_LABEL, "Pointer picking bottom", None),
            "Click: bottom outside"
        );
    }

    #[test]
    fn readout_rows_fit_the_layers() {
        const { assert!(DRAG_ROW < STACK_ROWS.cast_signed()) };
        for (rectangle, _) in FILLED_BLOCKS {
            let bottom = rectangle.y.saturating_add_unsigned(rectangle.height);
            assert!(bottom <= HELPER_ROW);
        }
    }
}
