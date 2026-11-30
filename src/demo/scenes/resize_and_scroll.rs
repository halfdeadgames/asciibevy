//! A numbered, colored pattern that the keys scroll, clear, and resize with their stack.
//!
//! The arrow keys scroll the bottom layer by one cell, B and S make the whole stack one cell
//! bigger or smaller in each direction (`resize_layers_in_cells`), C clears the bottom layer, and R
//! builds the starting state again. The text layer shows the current size.

use std::fmt;

use bevy::{input::common_conditions::input_just_pressed, prelude::*};
use bevy_save_state::Saved;

use crate::{
    demo::{
        DRAWING_FONT, DemoError, DemoScene, DemoScreen, DemoScreenContent, SCENE_TOP_LEFT, put_cell,
    },
    terminal::{
        Cell, CellPaint, DrawTarget, GlyphFonts, GridCanvas, GridStack, GridStackCommands,
        GridWriter, TerminalGrid, TextLine, TextOverlay,
    },
};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::ResizeAndScroll);
const NAME: &str = "Resize and scroll";
const START_COLUMNS: u32 = 40;
const START_ROWS: u32 = 24;
/// The stack's size in cells grows and shrinks by this much in both directions.
const RESIZE_STEP: UVec2 = UVec2::splat(1);
const SMALLEST_SIZE: UVec2 = UVec2::splat(4);
/// The largest drawing the demo area holds, in stack cells.
const LARGEST_SIZE: UVec2 = UVec2::new(79, 43);
const BOTTOM_FILL: Cell = Cell::new(' ', Color::WHITE, Color::BLACK);
const TEXT_FILL: Cell = Cell::new(' ', Color::WHITE, Color::NONE);
const DIGITS: [char; 10] = ['0', '1', '2', '3', '4', '5', '6', '7', '8', '9'];
const TEXT_COLUMN: i32 = 8;
const FIRST_TEXT_ROW: i32 = 1;
const TEXT_WIDTH: u32 = 34;
const HELP_LINES: [&str; 5] = [
    "Arrows: scroll the pattern",
    "B / S: bigger / smaller",
    "C: clear the pattern",
    "R: start again",
    "Escape: back to the menu",
];

/// The bottom layer and the text layer were not both in the scene's stack.
#[derive(Debug)]
struct StackLayersMissing;

impl fmt::Display for StackLayersMissing {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "the resize scene's stack does not have two layers"
        )
    }
}

impl std::error::Error for StackLayersMissing {}

/// Registers the resize and scroll scene.
pub fn register(app: &mut App) {
    app.add_systems(OnEnter(SCREEN), spawn_resize_and_scroll)
        .add_systems(
            Update,
            (
                scroll_with_arrows,
                resize_with_keys,
                clear_bottom_layer.run_if(input_just_pressed(KeyCode::KeyC)),
                restart.run_if(input_just_pressed(KeyCode::KeyR)),
                refresh_status,
            )
                .chain()
                .run_if(in_state(SCREEN)),
        );
}

fn spawn_resize_and_scroll(commands: Commands, fonts: Res<GlyphFonts>) -> Result {
    spawn_scene(commands, &fonts)
}

fn spawn_scene(mut commands: Commands, fonts: &GlyphFonts) -> Result {
    let text = TextOverlay::new(fonts, &DRAWING_FONT, START_COLUMNS, START_ROWS)?;
    commands.spawn((
        Name::new(format!("{NAME} stack")),
        GridStack,
        Transform::from_translation(SCENE_TOP_LEFT),
        DemoScreenContent,
        Saved,
        children![
            (
                Name::new(NAME),
                TerminalGrid::from(build_pattern()?),
                DRAWING_FONT
            ),
            (Name::new(format!("{NAME} text")), text.into_layer()),
        ],
    ));
    Ok(())
}

fn digit(number: i32) -> char {
    DIGITS[number.unsigned_abs() as usize % DIGITS.len()]
}

/// Column numbers along the top row and row numbers down the left column, so a scroll or a cut
/// is easy to read; every cell has its own background.
fn build_pattern() -> Result<GridCanvas, DemoError> {
    let mut canvas = GridCanvas::new(START_COLUMNS, START_ROWS, BOTTOM_FILL);
    for y in 0..START_ROWS.cast_signed() {
        for x in 0..START_COLUMNS.cast_signed() {
            let glyph = match (x, y) {
                (_, 0) => digit(x),
                (0, _) => digit(y),
                _ => ' ',
            };
            let hue = ((x * 12 + y * 7) % 360) as f32;
            let background = Color::hsl(hue, 0.5, 0.25);
            put_cell(
                &mut canvas,
                IVec2::new(x, y),
                Cell::new(glyph, Color::WHITE, background),
            )?;
        }
    }
    Ok(canvas)
}

/// The bottom layer and the text layer of the scene's stack.
fn layer_pair(children: &Children) -> Result<[Entity; 2], StackLayersMissing> {
    let layers: &[Entity] = children;
    match layers {
        [bottom, text] => Ok([*bottom, *text]),
        _ => Err(StackLayersMissing),
    }
}

fn arrow_shift(keys: &ButtonInput<KeyCode>) -> IVec2 {
    let mut shift = IVec2::ZERO;
    if keys.just_pressed(KeyCode::ArrowLeft) {
        shift.x -= 1;
    }
    if keys.just_pressed(KeyCode::ArrowRight) {
        shift.x += 1;
    }
    if keys.just_pressed(KeyCode::ArrowUp) {
        shift.y -= 1;
    }
    if keys.just_pressed(KeyCode::ArrowDown) {
        shift.y += 1;
    }
    shift
}

fn scroll_with_arrows(
    keys: Res<ButtonInput<KeyCode>>,
    stacks: Query<&Children, With<GridStack>>,
    mut grids: Query<GridWriter>,
) -> Result {
    let shift = arrow_shift(&keys);
    if shift == IVec2::ZERO {
        return Ok(());
    }
    let [bottom, _] = layer_pair(stacks.single()?)?;
    grids.get_mut(bottom)?.scroll(shift, BOTTOM_FILL);
    Ok(())
}

fn resize_with_keys(
    keys: Res<ButtonInput<KeyCode>>,
    mut commands: Commands,
    stacks: Query<(Entity, &Children), With<GridStack>>,
    grids: Query<&TerminalGrid>,
) -> Result {
    let (stack, children) = stacks.single()?;
    let [bottom, _] = layer_pair(children)?;
    let bottom_layer = grids.get(bottom)?;
    let current = UVec2::new(bottom_layer.width(), bottom_layer.height());
    let resized = if keys.just_pressed(KeyCode::KeyB) {
        current.saturating_add(RESIZE_STEP).min(LARGEST_SIZE)
    } else if keys.just_pressed(KeyCode::KeyS) {
        current.saturating_sub(RESIZE_STEP).max(SMALLEST_SIZE)
    } else {
        return Ok(());
    };
    if resized != current {
        commands
            .entity(stack)
            .resize_layers_in_cells(resized, &[BOTTOM_FILL, TEXT_FILL]);
    }
    Ok(())
}

fn clear_bottom_layer(
    stacks: Query<&Children, With<GridStack>>,
    mut grids: Query<GridWriter>,
) -> Result {
    let [bottom, _] = layer_pair(stacks.single()?)?;
    grids.get_mut(bottom)?.clear(BOTTOM_FILL);
    Ok(())
}

fn restart(
    mut commands: Commands,
    fonts: Res<GlyphFonts>,
    stacks: Query<Entity, With<GridStack>>,
) -> Result {
    for stack in &stacks {
        commands.entity(stack).despawn();
    }
    spawn_scene(commands, &fonts)
}

/// The text rows: the size of the bottom layer in cells and pixels, then the key help.
fn status_lines(columns: u32, rows: u32, cell_size: UVec2) -> Vec<String> {
    let mut lines = vec![format!(
        "Size {columns}x{rows} cells, {}x{} pixels",
        columns * cell_size.x,
        rows * cell_size.y
    )];
    lines.extend(HELP_LINES.map(str::to_owned));
    lines
}

fn refresh_status(
    fonts: Res<GlyphFonts>,
    stacks: Query<&Children, With<GridStack>>,
    mut grids: Query<GridWriter>,
) -> Result {
    let cell_size = fonts.cell_size(&DRAWING_FONT)?;
    let [bottom, text] = layer_pair(stacks.single()?)?;
    let [bottom_layer, mut text_layer] = grids.get_many_mut([bottom, text])?;
    let lines = status_lines(bottom_layer.width(), bottom_layer.height(), cell_size);
    for (row, line) in (FIRST_TEXT_ROW..).zip(lines) {
        text_layer.write_truncated_text(
            TextLine::new(IVec2::new(TEXT_COLUMN, row), TEXT_WIDTH),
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
    fn the_pattern_numbers_the_top_row_and_the_left_column() {
        let canvas = build_pattern().expect("the pattern fits its canvas");
        let glyph_at = |x, y| canvas.get(IVec2::new(x, y)).map(|cell| cell.glyph);
        assert_eq!(glyph_at(7, 0), Some('7'));
        assert_eq!(glyph_at(12, 0), Some('2'));
        assert_eq!(glyph_at(0, 13), Some('3'));
        assert_eq!(glyph_at(5, 5), Some(' '));
    }

    #[test]
    fn the_status_names_the_size_in_cells_and_pixels() {
        let lines = status_lines(40, 24, UVec2::new(16, 16));
        assert_eq!(lines[0], "Size 40x24 cells, 640x384 pixels");
        assert_eq!(lines.len(), 1 + HELP_LINES.len());
    }

    #[test]
    fn the_smallest_size_is_below_the_start_and_the_largest_above() {
        let start = UVec2::new(START_COLUMNS, START_ROWS);
        assert!(SMALLEST_SIZE.cmplt(start).all());
        assert!(LARGEST_SIZE.cmpgt(start).all());
    }
}
