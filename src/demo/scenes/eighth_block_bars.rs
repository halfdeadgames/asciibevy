//! One eighth-block bar per direction.

use bevy::prelude::*;

use crate::{
    demo::{BAR_EMPTY, BAR_FILLED, DemoScene, DemoScreen, SCENE_TOP_LEFT, label, spawn_grid},
    terminal::{BarDirection, Cell, CellRectangle, DrawTarget, GridCanvas, GridFont},
};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::EighthBlockBars);
const COLUMNS: u32 = 32;
const ROWS: u32 = 14;

/// Registers the eighth-block bars scene.
pub fn register(app: &mut App) {
    app.add_systems(OnEnter(SCREEN), spawn_bars);
}

fn spawn_bars(mut commands: Commands) {
    spawn_grid(
        &mut commands,
        "Eighth-block bars",
        build_bars(),
        GridFont::SAIKSISTT_8X16,
        SCENE_TOP_LEFT,
    );
}

fn build_bars() -> GridCanvas {
    let mut grid = GridCanvas::new(COLUMNS, ROWS, Cell::default());
    label(&mut grid, 0, 0, "Eighth-block bars");
    let bars = [
        (
            CellRectangle::new(0, 1, 12, 1),
            BarDirection::LeftToRight,
            0.3,
            (13, 1, "Left to right 0.3"),
        ),
        (
            CellRectangle::new(0, 2, 12, 1),
            BarDirection::RightToLeft,
            0.62,
            (13, 2, "Right to left 0.62"),
        ),
        (
            CellRectangle::new(0, 8, 1, 6),
            BarDirection::BottomToTop,
            0.45,
            (2, 8, "Bottom up 0.45"),
        ),
        (
            CellRectangle::new(17, 8, 1, 6),
            BarDirection::TopToBottom,
            0.8,
            (19, 8, "Top down 0.8"),
        ),
    ];
    for (rectangle, direction, fill, (label_x, label_y, text)) in bars {
        grid.draw_bar(rectangle, direction, fill, BAR_FILLED, BAR_EMPTY);
        label(&mut grid, label_x, label_y, text);
    }
    grid
}
