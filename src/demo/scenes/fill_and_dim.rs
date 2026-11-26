//! A filled rectangle and a dimmed area.

use bevy::prelude::*;

use crate::{
    demo::{DemoScene, DemoScreen, SCENE_TOP_LEFT, label, spawn_grid},
    terminal::{Cell, CellRectangle, DrawTarget, GridCanvas, GridFont},
};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::FillAndDim);
const COLUMNS: u32 = 35;
const ROWS: u32 = 4;
const FILL_FOREGROUND: Color = Color::srgb(0.4, 0.8, 0.4);
const FILL_BACKGROUND: Color = Color::srgb(0.05, 0.2, 0.05);
const DIM_BACKGROUND: Color = Color::srgb(0.8, 0.3, 0.2);

/// Registers the fill and dim scene.
pub fn register(app: &mut App) {
    app.add_systems(OnEnter(SCREEN), spawn_fill_and_dim);
}

fn spawn_fill_and_dim(mut commands: Commands) {
    spawn_grid(
        &mut commands,
        "Fill and dim",
        build_fill_and_dim(),
        GridFont::SAIKSISTT_8X16,
        SCENE_TOP_LEFT,
    );
}

fn build_fill_and_dim() -> GridCanvas {
    let mut grid = GridCanvas::new(COLUMNS, ROWS, Cell::default());
    label(&mut grid, 0, 0, "Filled rectangle");
    grid.fill_rectangle(
        CellRectangle::new(0, 1, 16, 3),
        Cell::new('▒', FILL_FOREGROUND, FILL_BACKGROUND),
    );
    label(&mut grid, 18, 0, "Dimmed area");
    grid.fill_rectangle(
        CellRectangle::new(18, 1, 17, 3),
        Cell::new(' ', Color::WHITE, DIM_BACKGROUND),
    );
    grid.write_text(18, 2, "Bright and dimmed", Color::WHITE, DIM_BACKGROUND);
    grid.dim_rectangle(CellRectangle::new(25, 1, 10, 3), 0.6);
    grid
}
