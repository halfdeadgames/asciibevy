//! Pointer picking: the layer and cell under the mouse or a finger, read two ways.
//!
//! The "Helper" line comes from `GridPointer::topmost_layer_at` every frame. The "Event" and
//! "Click" lines come from observers of the picking events `PointerOver`, `PointerMove`, and
//! `PointerClick` on the layers, with the cell from `GridPointer::cell_at_hit`. The top layer draws
//! a magenta box but has `Pickable::IGNORE`, so neither way ever reports it, and the "Ignored" line
//! shows its cell under the pointer and that it is not pickable. Spaces in the words, and cells
//! with no glyph and no background, are not hit either, so the layer below shows through.

use bevy::{
    ecs::{query::QuerySingleError, reflect::ReflectComponent, system::SystemParam},
    input::common_conditions::input_just_pressed,
    picking::{
        backend::HitData,
        pointer::{PointerId, PointerLocation},
    },
    prelude::*,
};
use bevy_save_state::{SaveStateAppExt, Saved};

use crate::{
    demo::{
        DRAWING_FONT, DemoScene, DemoScreen, DemoScreenContent, OverlayFont, SCENE_TOP_LEFT,
        TextLayer, stack_layer,
    },
    terminal::{
        Cell, CellPaint, CellRectangle, DrawTarget, GlyphFonts, GridCanvas, GridPointer, GridStack,
        GridStackCommands, GridWriter, LayerHit,
    },
};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::PointerPicking);
const STACK_COLUMNS: u32 = 40;
const STACK_ROWS: u32 = 21;
const LAYER_NAME_PREFIX: &str = "Pointer picking ";
const HELPER_ROW: i32 = 16;
const EVENT_ROW: i32 = 17;
const CLICK_ROW: i32 = 18;
const IGNORED_ROW: i32 = 19;
const BLOCKING_ROW: i32 = 20;
const EVENT_LABEL: &str = "Event:";
const CLICK_LABEL: &str = "Click:";
const INITIAL_READOUT: [(i32, &str); 5] = [
    (HELPER_ROW, "Helper: none"),
    (EVENT_ROW, "Event: none"),
    (CLICK_ROW, "Click: none"),
    (IGNORED_ROW, "Ignored: none"),
    (BLOCKING_ROW, "Blocking: on (B toggles)"),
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
    let overlay_font = OverlayFont::resolve(&fonts, &DRAWING_FONT)?;
    let text = build_text_layer(&overlay_font);
    let mut stack = commands.spawn((
        Name::new("Pointer picking stack"),
        GridStack,
        Transform::from_translation(SCENE_TOP_LEFT),
        DemoScreenContent,
        Saved,
        PointerPickingStack,
    ));
    stack.push_layer((
        stack_layer(
            format!("{LAYER_NAME_PREFIX}bottom"),
            build_bottom_layer(),
            DRAWING_FONT,
        ),
        PointerPickingLayer,
        PointerPickingBlocker,
    ));
    stack.push_layer((
        stack_layer(format!("{LAYER_NAME_PREFIX}text"), text.canvas, text.font),
        PointerPickingLayer,
        PointerPickingText,
    ));
    stack.push_layer((
        stack_layer(
            format!("{LAYER_NAME_PREFIX}ignored"),
            build_ignored_layer(),
            DRAWING_FONT,
        ),
        PointerPickingLayer,
        PointerPickingIgnored,
        Pickable::IGNORE,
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

fn build_text_layer(overlay_font: &OverlayFont) -> TextLayer {
    let mut text = TextLayer::new(overlay_font, STACK_COLUMNS, STACK_ROWS);
    for (drawing_column, row, words) in WORDS {
        text.write(
            IVec2::new(drawing_column, row),
            words,
            WORDS_FOREGROUND,
            Color::NONE,
        );
    }
    let width = STACK_COLUMNS * overlay_font.column_scale();
    for (row, readout) in INITIAL_READOUT {
        text.write(
            IVec2::new(0, row),
            &readout_line(readout, width),
            Color::WHITE,
            Color::BLACK,
        );
    }
    text
}

/// `text` padded with spaces to `width` columns, so a readout row always covers the old one.
fn readout_line(text: &str, width: u32) -> String {
    format!("{text:<width$}", width = width as usize)
}

fn layer_label(layer_name: &str) -> &str {
    layer_name
        .strip_prefix(LAYER_NAME_PREFIX)
        .unwrap_or(layer_name)
}

fn helper_text(hit: Option<(&str, LayerHit)>) -> String {
    match hit {
        Some((layer_name, hit)) => format!(
            "Helper: {} {},{} layer {}",
            layer_label(layer_name),
            hit.cell.x,
            hit.cell.y,
            hit.layer_index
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
        let line = readout_line(&readout.text, text_layer.width());
        let position = IVec2::new(0, readout.row);
        text_layer.write_text(position, &line, Color::WHITE, Color::BLACK);
    }
    Ok(())
}

/// The position of the touch pointer if one is down, else the mouse, in logical window pixels.
fn latest_pointer_position(pointers: &Query<(&PointerId, &PointerLocation)>) -> Option<Vec2> {
    preferred_position(pointers.iter().filter_map(|(id, pointer_location)| {
        pointer_location
            .location()
            .map(|location| (id.is_touch(), location.position))
    }))
}

/// The position of a touch pointer when there is one, else the first other pointer's.
fn preferred_position(pointers: impl Iterator<Item = (bool, Vec2)>) -> Option<Vec2> {
    pointers
        .max_by_key(|(is_touch, _)| *is_touch)
        .map(|(_, position)| position)
}

fn show_helper_readout(
    pointers: Query<(&PointerId, &PointerLocation)>,
    pointer: GridPointer,
    stacks: Query<Entity, With<PointerPickingStack>>,
    ignored_layers: Query<Entity, With<PointerPickingIgnored>>,
    names: Query<&Name>,
    mut rows: MessageWriter<ReadoutRow>,
) -> Result {
    let (Ok(stack), Ok(ignored_layer)) = (stacks.single(), ignored_layers.single()) else {
        return Ok(());
    };
    let position = latest_pointer_position(&pointers);
    let hit = position.and_then(|point| pointer.topmost_layer_at(stack, point));
    let hit_with_name = hit
        .map(|hit| names.get(hit.layer).map(|name| (name.as_str(), hit)))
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
}

fn show_over(on: On<PointerOver>, mut readout: EventReadout) {
    readout.show(on.entity, &on.hit, EVENT_ROW, EVENT_LABEL);
}

fn show_move(on: On<PointerMove>, mut readout: EventReadout) {
    readout.show(on.entity, &on.hit, EVENT_ROW, EVENT_LABEL);
}

fn show_click(on: On<PointerClick>, mut readout: EventReadout) {
    readout.show(on.entity, &on.hit, CLICK_ROW, CLICK_LABEL);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readout_rows_are_padded_to_the_layer_width() {
        assert_eq!(readout_line("Event: none", 14), "Event: none   ");
        assert_eq!(readout_line("too long for it", 4), "too long for it");
    }

    #[test]
    fn layer_names_lose_the_scene_prefix() {
        assert_eq!(layer_label("Pointer picking text"), "text");
        assert_eq!(layer_label("Other grid"), "Other grid");
    }

    #[test]
    fn the_helper_line_names_layer_cell_and_index() {
        let hit = LayerHit {
            layer: Entity::PLACEHOLDER,
            layer_index: 1,
            cell: IVec2::new(7, 3),
        };
        assert_eq!(
            helper_text(Some(("Pointer picking text", hit))),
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
    fn a_touch_pointer_wins_over_the_mouse() {
        let mouse = (false, Vec2::new(1.0, 2.0));
        let touch = (true, Vec2::new(3.0, 4.0));
        assert_eq!(
            preferred_position([mouse, touch].into_iter()),
            Some(touch.1)
        );
        assert_eq!(
            preferred_position([touch, mouse].into_iter()),
            Some(touch.1)
        );
        assert_eq!(preferred_position([mouse].into_iter()), Some(mouse.1));
        assert_eq!(preferred_position(std::iter::empty()), None);
    }

    #[test]
    fn readout_rows_fit_the_layers() {
        const { assert!(BLOCKING_ROW < STACK_ROWS.cast_signed()) };
        for (rectangle, _) in FILLED_BLOCKS {
            let bottom = rectangle.y.saturating_add_unsigned(rectangle.height);
            assert!(bottom <= HELPER_ROW);
        }
    }
}
