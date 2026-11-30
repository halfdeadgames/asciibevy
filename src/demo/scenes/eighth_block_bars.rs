//! One eighth-block bar per direction.

use bevy::prelude::*;
use bevy_save_state::Saved;

use crate::{
    demo::{
        BAR_EMPTY, BAR_FILLED, DRAWING_FONT, DemoScene, DemoScreen, DemoScreenContent,
        SCENE_TOP_LEFT,
    },
    terminal::{
        BarDirection, Cell, CellRectangle, DrawTarget, GlyphFonts, GridCanvas, GridStack,
        TerminalGrid, TextOverlay,
    },
};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::EighthBlockBars);
const COLUMNS: u32 = 17;
const ROWS: u32 = 10;

/// Registers the eighth-block bars scene.
pub fn register(app: &mut App) {
    app.add_systems(OnEnter(SCREEN), spawn_bars);
}

fn spawn_bars(mut commands: Commands, fonts: Res<GlyphFonts>) -> Result {
    let mut text = TextOverlay::new(&fonts, &DRAWING_FONT, COLUMNS, ROWS)?;
    let drawing = build_bars(&mut text);
    commands.spawn((
        Name::new("Eighth-block bars stack"),
        GridStack,
        Transform::from_translation(SCENE_TOP_LEFT),
        DemoScreenContent,
        Saved,
        children![
            (
                Name::new("Eighth-block bars"),
                TerminalGrid::from(drawing),
                DRAWING_FONT,
            ),
            (Name::new("Eighth-block bars text"), text.into_layer()),
        ],
    ));
    Ok(())
}

fn build_bars(text: &mut TextOverlay) -> GridCanvas {
    let mut grid = GridCanvas::new(COLUMNS, ROWS, Cell::default());
    text.label(IVec2::ZERO, "Eighth-block bars");
    let bars = [
        (
            CellRectangle::new(0, 1, 6, 1),
            BarDirection::LeftToRight,
            0.3,
            (7, 1, "Left to right 0.3"),
        ),
        (
            CellRectangle::new(0, 2, 6, 1),
            BarDirection::RightToLeft,
            0.62,
            (7, 2, "Right to left 0.62"),
        ),
        (
            CellRectangle::new(0, 4, 1, 6),
            BarDirection::BottomToTop,
            0.45,
            (1, 4, "Bottom up 0.45"),
        ),
        (
            CellRectangle::new(9, 4, 1, 6),
            BarDirection::TopToBottom,
            0.8,
            (10, 4, "Top down 0.8"),
        ),
    ];
    for (rectangle, direction, fill, (label_column, label_row, label_text)) in bars {
        grid.draw_bar(rectangle, direction, fill, BAR_FILLED, BAR_EMPTY);
        text.label(IVec2::new(label_column, label_row), label_text);
    }
    grid
}
