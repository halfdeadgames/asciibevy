//! Fit to window: an 8 by 8 board that `FitToWindow` scales and centers, as a puzzle game would
//! keep its board centered on any phone, and a key that also makes it grow to fill the window.
//!
//! The stack is 8 columns by 10 rows: two label rows above the 8 by 8 board. The labels show the
//! board's cells and the scale from the last `GridFitted` event. Resize the window to see the
//! stack refit: the scale is the largest whole number that fits, and below scale 1 everything
//! shrinks to a fraction. Space switches `.filling(..)` on and off: with it on, the stack also
//! grows to cover every whole cell the window has room for, and the `GridFitted` observer lays the
//! checkerboard out again across all of them, as a caller would.
//!
//! Mocks caller tasks P1 (a board centered on any phone, refitted on rotation), P2 (a fixed
//! board), and T1 (a full-window interface that grows to fill).

use asciibevy::{prelude::*, save_state::SaveStateAppExt};
use bevy::{ecs::reflect::ReflectComponent, prelude::*};

use crate::demo::{DRAWING_FONT, DemoError, DemoScene, DemoScreen, DemoScreenContent};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::FitToWindow);
const NAME: &str = "Fit to window";
const BOARD_SIDE: u32 = 8;
/// Rows above the board that the labels use.
const LABEL_ROWS: u32 = 2;
/// The smallest stack: the label rows and the board.
const MINIMUM_CELLS: UVec2 = UVec2::new(BOARD_SIDE, BOARD_SIDE + LABEL_ROWS);
/// The text layer has twice the columns of the 16 by 16 board layer.
const TEXT_WIDTH: u32 = BOARD_SIDE * 2;
const LIGHT_SQUARE: Color = Color::srgb(0.18, 0.2, 0.28);
const DARK_SQUARE: Color = Color::srgb(0.1, 0.12, 0.2);
const OUTSIDE_BOARD: Color = Color::srgb(0.25, 0.1, 0.1);
const TEXT_PAINT: CellPaint = CellPaint::new(Color::WHITE, Color::BLACK);

/// Marks the stack that `FitToWindow` fits.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct FitDemoStack;

/// Marks the text layer with the label.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct FitDemoText;

/// Marks the layer with the checkerboard.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct FitDemoBoard;

/// Registers the fit to window scene.
pub fn register(app: &mut App) {
    app.register_saved_component::<FitDemoStack>()
        .register_saved_component::<FitDemoText>()
        .register_saved_component::<FitDemoBoard>()
        .add_observer(show_fit)
        .add_systems(OnEnter(SCREEN), spawn_fit_demo)
        .add_systems(Update, toggle_filling.run_if(in_state(SCREEN)));
}

/// The fills for growing: the board's outside is red-brown, and the text layer stays see-through.
fn fills() -> [Cell; 2] {
    [
        Cell::new(' ', Color::WHITE, OUTSIDE_BOARD),
        Cell::new(' ', Color::WHITE, Color::NONE),
    ]
}

fn spawn_fit_demo(mut commands: Commands, fonts: Res<GlyphFonts>) -> Result {
    let text = TextOverlay::new(&fonts, &DRAWING_FONT, MINIMUM_CELLS.x, MINIMUM_CELLS.y)?;
    commands.spawn((
        Name::new(format!("{NAME} stack")),
        FitDemoStack,
        GridStack,
        StackCellFont::new(DRAWING_FONT),
        FitToWindow::new(MINIMUM_CELLS),
        DemoScreenContent,
        Saved,
        children![
            (
                Name::new(format!("{NAME} board")),
                FitDemoBoard,
                TerminalGrid::from(build_board(MINIMUM_CELLS)),
                DRAWING_FONT,
            ),
            (
                Name::new(format!("{NAME} text")),
                FitDemoText,
                text.into_layer(),
            ),
        ],
    ));
    Ok(())
}

/// The cell at `position` of the stack: black under the labels, then the checkered squares.
fn board_cell(position: IVec2) -> Cell {
    let background = if position.y < LABEL_ROWS.cast_signed() {
        Color::BLACK
    } else if (position.x + position.y) % 2 == 0 {
        LIGHT_SQUARE
    } else {
        DARK_SQUARE
    };
    Cell::new(' ', Color::WHITE, background)
}

/// A board of `size` cells.
fn build_board(size: UVec2) -> GridCanvas {
    let mut canvas = GridCanvas::new(size.x, size.y, board_cell(IVec2::ZERO));
    for y in 0..size.y.cast_signed() {
        for x in 0..size.x.cast_signed() {
            let position = IVec2::new(x, y);
            canvas.set(position, board_cell(position));
        }
    }
    canvas
}

/// The two label lines for a fit of `cells` stack cells.
fn label_lines(cells: UVec2, scale: f32, filling: bool) -> [String; 2] {
    let board_rows = cells.y.saturating_sub(LABEL_ROWS);
    [
        format!("{}x{} scale {scale:.2}", cells.x, board_rows),
        format!("fill {}  Space", if filling { "on " } else { "off" }),
    ]
}

/// Lays the scene out again for the cells the stack now covers: the checkerboard over all of them,
/// and the labels.
fn show_fit(
    fitted: On<GridFitted>,
    stacks: Query<&FitToWindow, With<FitDemoStack>>,
    mut boards: Query<GridWriter, (With<FitDemoBoard>, Without<FitDemoText>)>,
    mut texts: Query<GridWriter, (With<FitDemoText>, Without<FitDemoBoard>)>,
) -> Result {
    let Ok(fitting) = stacks.get(fitted.entity) else {
        // Another stack's fit: only this scene's stack reports here.
        return Ok(());
    };
    // The scene's layers are gone for a frame during a savestate load or a state change.
    let (Ok(mut board), Ok(mut text)) = (boards.single_mut(), texts.single_mut()) else {
        return Ok(());
    };
    for y in 0..board.height().cast_signed() {
        for x in 0..board.width().cast_signed() {
            let position = IVec2::new(x, y);
            board
                .set_checked(position, board_cell(position))
                .map_err(DemoError::from)?;
        }
    }
    let lines = label_lines(fitted.cells, fitted.scale, fitting.fills().is_some());
    for (row, line) in (0..).zip(&lines) {
        text.write_truncated_text(
            TextLine::new(IVec2::new(0, row), TEXT_WIDTH),
            line,
            TEXT_PAINT,
        );
    }
    Ok(())
}

/// Space switches between scaling and centering only, and growing to fill the window too.
fn toggle_filling(
    keys: Res<ButtonInput<KeyCode>>,
    mut stacks: Query<&mut FitToWindow, With<FitDemoStack>>,
) -> Result {
    if !keys.just_pressed(KeyCode::Space) {
        return Ok(());
    }
    let mut fitting = stacks.single_mut()?;
    if fitting.fills().is_some() {
        fitting.set_filling(None);
    } else {
        fitting.set_filling(Some(&fills()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn label_lines_show_board_cells_scale_and_fill_mode() {
        assert_eq!(
            label_lines(UVec2::new(16, 11), 5.0, true),
            ["16x9 scale 5.00", "fill on   Space"]
        );
        assert_eq!(
            label_lines(MINIMUM_CELLS, 0.5, false),
            ["8x8 scale 0.50", "fill off  Space"]
        );
    }

    #[test]
    fn the_board_starts_below_the_label_rows_and_alternates() {
        assert_eq!(board_cell(IVec2::new(3, 1)).background(), Color::BLACK);
        let first = board_cell(IVec2::new(0, 2)).background();
        assert_ne!(first, board_cell(IVec2::new(1, 2)).background());
        assert_eq!(first, board_cell(IVec2::new(1, 3)).background());
    }
}
