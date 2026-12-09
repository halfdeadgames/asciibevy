//! Popups with drop shadows on a finer layer that the keys change.
//!
//! A background pattern, an 8 by 8 shadow layer, 16 by 16 popups, and an 8 by 16 text layer share
//! one stack. The popups are counted in 16 by 16 cells, and `DropShadowWriter` turns them into the
//! shadow layer's 8 by 8 cells, so each shadow is a ring one fine cell (half a stack cell) thick
//! around its popup. O cycles the result popup's sides through right and bottom, all (a halo), and
//! left and bottom. C switches the corners between notched and flush, and G switches the shadow
//! glyph between a plain see-through space and a dithered shading block. M moves the result popup,
//! whose shadow follows because the scene clears the layer and draws the shadows again.
//!
//! Mocks caller tasks R2 (a popup with a drop shadow reports the result of an attack) and T2 (a
//! confirm dialog with a shadow in a settings form).

use asciibevy::{DropShadowCorners, DropShadowSides, DropShadowStyle, save_state::SaveStateAppExt};
use asciibevy_ui::prelude::*;
use bevy::{
    ecs::reflect::ReflectComponent, input::common_conditions::input_just_pressed, prelude::*,
};

use crate::demo::{DRAWING_FONT, DemoScene, DemoScreen, DemoScreenContent, SCENE_TOP_LEFT};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::DropShadows);
const COLUMNS: u32 = 38;
const ROWS: u32 = 20;
/// Text columns of the 8 by 16 text layer across one stack cell.
const TEXT_COLUMNS_PER_CELL: i32 = 2;
/// The sides the O key cycles the result popup's shadow through.
const RESULT_SIDES: [DropShadowSides; 3] = [
    DropShadowSides::RIGHT.union(DropShadowSides::BOTTOM),
    DropShadowSides::ALL,
    DropShadowSides::LEFT.union(DropShadowSides::BOTTOM),
];
const RESULT_POPUP_COLUMN: i32 = 3;
const MOVED_RESULT_POPUP_COLUMN: i32 = 17;
const PATTERN_FOREGROUND: Color = Color::srgb(0.25, 0.3, 0.5);
const PATTERN_BACKGROUND: Color = Color::srgb(0.08, 0.1, 0.18);
const RESULT_FILL: Color = Color::srgb(0.12, 0.35, 0.18);
const RESULT_BORDER: Color = Color::srgb(0.7, 1.0, 0.7);
const CONFIRM_FILL: Color = Color::srgb(0.2, 0.2, 0.45);
const CONFIRM_BORDER: Color = Color::srgb(0.8, 0.85, 1.0);
const HELP_LINES: [&str; 3] = [
    "O: result popup sides (right and bottom, all, left and bottom)",
    "C: notched or flush corners, G: plain or dither glyph",
    "M: move the result popup",
];
/// The shading block that the G key puts in shadow cells.
const DITHER_GLYPH: char = '\u{2591}';
const DITHER_FOREGROUND: Color = Color::srgba(0.0, 0.0, 0.0, 0.6);
const HELP_COLUMN: i32 = 1;
/// Text columns the help lines may use.
const HELP_WIDTH: u32 = 70;

/// What the keys of the drop shadows scene have changed.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
pub struct DropShadowsState {
    /// Which of the result popup's side sets is showing, counted from the first.
    pub result_sides_index: usize,
    /// Whether the shadows have flush corners instead of notched ones.
    pub flush_corners: bool,
    /// Whether the shadows use the dither glyph instead of a plain see-through background.
    pub dithered: bool,
    /// Whether the result popup is at its second position.
    pub result_popup_moved: bool,
}

/// Marks the layer that holds the popup boxes.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
pub struct PopupLayer;

/// Marks the text layer over the popups.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
pub struct PopupTextLayer;

/// Registers the drop shadows scene.
pub fn register(app: &mut App) {
    app.register_saved_component::<DropShadowsState>()
        .register_saved_component::<PopupLayer>()
        .register_saved_component::<PopupTextLayer>()
        .add_systems(OnEnter(SCREEN), spawn_drop_shadows)
        .add_systems(
            Update,
            (
                cycle_sides.run_if(input_just_pressed(KeyCode::KeyO)),
                toggle_corners.run_if(input_just_pressed(KeyCode::KeyC)),
                toggle_glyph.run_if(input_just_pressed(KeyCode::KeyG)),
                move_result_popup.run_if(input_just_pressed(KeyCode::KeyM)),
                redraw_popups,
                draw_shadows,
            )
                .chain()
                .run_if(in_state(SCREEN)),
        );
}

/// One popup: where it is in stack cells, its colors, and its lines of text.
struct Popup {
    rectangle: CellRectangle,
    fill: Color,
    border: Color,
    lines: &'static [&'static str],
}

fn popups(state: &DropShadowsState) -> [Popup; 2] {
    let result_column = if state.result_popup_moved {
        MOVED_RESULT_POPUP_COLUMN
    } else {
        RESULT_POPUP_COLUMN
    };
    [
        Popup {
            rectangle: CellRectangle::new(result_column, 3, 18, 5),
            fill: RESULT_FILL,
            border: RESULT_BORDER,
            lines: &["Hit for 12 damage", "The goblin staggers"],
        },
        Popup {
            rectangle: CellRectangle::new(12, 9, 22, 7),
            fill: CONFIRM_FILL,
            border: CONFIRM_BORDER,
            lines: &["Apply these settings?", "", "   [ Yes ]     [ No ]"],
        },
    ]
}

fn transparent_cell() -> Cell {
    Cell::new(' ', Color::WHITE, Color::NONE)
}

/// Draws the popup boxes on `popup_layer` and their words, and the key help, on `text_layer`.
fn draw_scene(
    popup_layer: &mut impl DrawTarget,
    text_layer: &mut impl DrawTarget,
    state: &DropShadowsState,
) {
    for popup in popups(state) {
        let rectangle = popup.rectangle;
        popup_layer.fill_rectangle(rectangle, ' ', CellPaint::new(Color::WHITE, popup.fill));
        popup_layer.draw_box(
            rectangle,
            LineStyle::Double,
            CellPaint::new(popup.border, popup.fill),
        );
        let text_paint = CellPaint::new(Color::WHITE, popup.fill);
        let text_width = rectangle.width.saturating_sub(2) * TEXT_COLUMNS_PER_CELL.cast_unsigned();
        for (row, line) in (1..).zip(popup.lines) {
            let position = IVec2::new((rectangle.x + 1) * TEXT_COLUMNS_PER_CELL, rectangle.y + row);
            text_layer.write_truncated_text(TextLine::new(position, text_width), line, text_paint);
        }
    }
    let help_row = (ROWS - 3).cast_signed();
    let help_paint = CellPaint::new(Color::WHITE, Color::NONE);
    for (row, line) in (help_row..).zip(HELP_LINES) {
        let position = IVec2::new(HELP_COLUMN, row);
        text_layer.write_truncated_text(TextLine::new(position, HELP_WIDTH), line, help_paint);
    }
}

fn spawn_drop_shadows(mut commands: Commands, fonts: Res<GlyphFonts>) -> Result {
    let state = DropShadowsState::default();
    let text_font = fonts.text_font_for(&DRAWING_FONT)?;
    let mut pattern = GridCanvas::new(COLUMNS, ROWS, Cell::default());
    pattern.fill_rectangle(
        CellRectangle::new(0, 0, COLUMNS, ROWS),
        '░',
        CellPaint::new(PATTERN_FOREGROUND, PATTERN_BACKGROUND),
    );
    let mut popup_canvas = GridCanvas::new(COLUMNS, ROWS, transparent_cell());
    let text_columns = COLUMNS * TEXT_COLUMNS_PER_CELL.cast_unsigned();
    let mut text_canvas = GridCanvas::new(text_columns, ROWS, transparent_cell());
    draw_scene(&mut popup_canvas, &mut text_canvas, &state);
    // The shadow layer starts tiny; the resize below gives it the stack's size in its own cells.
    let shadow_canvas = GridCanvas::new(1, 1, transparent_cell());
    commands
        .spawn((
            Name::new("Drop shadows stack"),
            GridStack,
            StackCellFont::new(DRAWING_FONT),
            Transform::from_translation(SCENE_TOP_LEFT),
            DemoScreenContent,
            Saved,
            state,
            children![
                (
                    Name::new("Drop shadows pattern"),
                    TerminalGrid::from(pattern),
                    DRAWING_FONT,
                ),
                (
                    Name::new("Drop shadows shadow layer"),
                    DropShadowLayer,
                    TerminalGrid::from(shadow_canvas),
                    GridFont::SAIKSISTT_8X8,
                ),
                (
                    Name::new("Drop shadows popups"),
                    PopupLayer,
                    TerminalGrid::from(popup_canvas),
                    DRAWING_FONT,
                ),
                (
                    Name::new("Drop shadows text"),
                    PopupTextLayer,
                    TerminalGrid::from(text_canvas),
                    text_font,
                ),
            ],
        ))
        .resize_layers_in_cells(UVec2::new(COLUMNS, ROWS), &[transparent_cell()]);
    Ok(())
}

fn cycle_sides(mut state: Single<&mut DropShadowsState>) {
    state.result_sides_index = (state.result_sides_index + 1) % RESULT_SIDES.len();
}

fn toggle_glyph(mut state: Single<&mut DropShadowsState>) {
    state.dithered = !state.dithered;
}

fn toggle_corners(mut state: Single<&mut DropShadowsState>) {
    state.flush_corners = !state.flush_corners;
}

fn move_result_popup(mut state: Single<&mut DropShadowsState>) {
    state.result_popup_moved = !state.result_popup_moved;
}

/// Draws the popups and their words again after a key changed the state, because a popup that
/// moved leaves its old cells behind.
fn redraw_popups(
    state: Single<Ref<DropShadowsState>>,
    mut popup_layer: Single<GridWriter, (With<PopupLayer>, Without<PopupTextLayer>)>,
    mut text_layer: Single<GridWriter, (With<PopupTextLayer>, Without<PopupLayer>)>,
) {
    if !state.is_changed() {
        return;
    }
    popup_layer.clear(transparent_cell());
    text_layer.clear(transparent_cell());
    draw_scene(&mut *popup_layer, &mut *text_layer, &state);
}

/// Draws a shadow around every popup each frame. A call before the layer is ready is remembered
/// and drawn as soon as it is. A changed state clears the layer first, and drawing the same
/// shadow again changes no cell.
fn draw_shadows(state: Single<Ref<DropShadowsState>>, mut shadow: Single<DropShadowWriter>) {
    if state.is_changed() {
        shadow.clear();
    }
    let corners = if state.flush_corners {
        DropShadowCorners::Flush
    } else {
        DropShadowCorners::Notched
    };
    let style = DropShadowStyle::new().with_corners(corners);
    let style = if state.dithered {
        style
            .with_glyph(DITHER_GLYPH)
            .with_paint(CellPaint::foreground(DITHER_FOREGROUND))
    } else {
        style
    };
    let [result, confirm] = popups(&state);
    let result_sides = RESULT_SIDES[state.result_sides_index % RESULT_SIDES.len()];
    shadow.drop_shadow(result.rectangle, style.with_sides(result_sides));
    shadow.drop_shadow(confirm.rectangle, style);
}
