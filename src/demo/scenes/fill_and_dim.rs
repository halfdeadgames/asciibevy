//! A filled rectangle and a dimmed area.

use bevy::prelude::*;
use bevy_save_state::Saved;

use crate::{
    demo::{DRAWING_FONT, DemoScene, DemoScreen, DemoScreenContent, SCENE_TOP_LEFT},
    terminal::{
        Cell, CellPaint, CellRectangle, DrawTarget, GlyphFonts, GridCanvas, GridStack,
        TerminalGrid, TextOverlay,
    },
};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::FillAndDim);
const COLUMNS: u32 = 18;
const ROWS: u32 = 4;
const DIM_COLUMN: i32 = 9;
const FILL_FOREGROUND: Color = Color::srgb(0.4, 0.8, 0.4);
const FILL_BACKGROUND: Color = Color::srgb(0.05, 0.2, 0.05);
const DIM_BACKGROUND: Color = Color::srgb(0.8, 0.3, 0.2);

/// Registers the fill and dim scene.
pub fn register(app: &mut App) {
    app.add_systems(OnEnter(SCREEN), spawn_fill_and_dim);
}

fn spawn_fill_and_dim(mut commands: Commands, fonts: Res<GlyphFonts>) -> Result {
    let mut text = TextOverlay::new(&fonts, &DRAWING_FONT, COLUMNS, ROWS)?;
    let drawing = build_fill_and_dim(&mut text);
    commands.spawn((
        Name::new("Fill and dim stack"),
        GridStack,
        Transform::from_translation(SCENE_TOP_LEFT),
        DemoScreenContent,
        Saved,
        children![
            (
                Name::new("Fill and dim"),
                TerminalGrid::from(drawing),
                DRAWING_FONT
            ),
            (Name::new("Fill and dim text"), text.into_layer()),
        ],
    ));
    Ok(())
}

fn build_fill_and_dim(text: &mut TextOverlay) -> GridCanvas {
    let mut grid = GridCanvas::new(COLUMNS, ROWS, Cell::default());
    text.label(IVec2::ZERO, "Filled rectangle");
    grid.fill_rectangle(
        CellRectangle::new(0, 1, 8, 3),
        '▒',
        CellPaint::new(FILL_FOREGROUND, FILL_BACKGROUND),
    );
    text.label(IVec2::new(DIM_COLUMN, 0), "Dimmed area");
    grid.fill_rectangle(
        CellRectangle::new(DIM_COLUMN, 1, 9, 3),
        ' ',
        CellPaint::new(Color::WHITE, DIM_BACKGROUND),
    );
    // No text background, so the dimmed part of the area shows behind the words.
    text.write(
        IVec2::new(DIM_COLUMN, 2),
        "Bright and dimmed",
        CellPaint::new(Color::WHITE, Color::NONE),
    );
    let dimmed_area = CellRectangle::new(12, 1, 6, 3);
    grid.dim_rectangle(dimmed_area, 0.6);
    text.dim_rectangle(dimmed_area, 0.6);
    grid
}
