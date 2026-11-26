//! One box per line style, and a box with a divider.

use bevy::prelude::*;

use crate::{
    demo::{BOX_FOREGROUND, DemoScene, DemoScreen, SCENE_TOP_LEFT, label, spawn_grid},
    terminal::{Cell, CellRectangle, DrawTarget, GridCanvas, GridFont, LineStyle},
};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::LineStyles);
const COLUMNS: u32 = 56;
const ROWS: u32 = 6;

/// Registers the line styles scene.
pub fn register(app: &mut App) {
    app.add_systems(OnEnter(SCREEN), spawn_line_styles);
}

fn spawn_line_styles(mut commands: Commands) {
    spawn_grid(
        &mut commands,
        "Line styles",
        build_line_styles(),
        GridFont::SAIKSISTT_8X16,
        SCENE_TOP_LEFT,
    );
}

fn build_line_styles() -> GridCanvas {
    let mut grid = GridCanvas::new(COLUMNS, ROWS, Cell::default());
    draw_style_boxes(&mut grid);
    draw_divider_box(&mut grid);
    grid
}

fn draw_style_boxes(grid: &mut GridCanvas) {
    label(grid, 0, 0, "One box per LineStyle:");
    let styles = [
        ("Single", LineStyle::Single),
        ("Double", LineStyle::Double),
        ("Heavy", LineStyle::Heavy),
        ("Rounded", LineStyle::Rounded),
    ];
    for (column, (name, style)) in (0u32..).step_by(9).zip(styles) {
        grid.draw_box(
            CellRectangle::new(column, 1, 8, 4),
            style,
            BOX_FOREGROUND,
            Color::BLACK,
        );
        label(grid, column, 5, name);
    }
}

fn draw_divider_box(grid: &mut GridCanvas) {
    label(grid, 36, 0, "Box with divider");
    let single = CellRectangle::new(36, 1, 20, 5);
    grid.draw_box(single, LineStyle::Single, BOX_FOREGROUND, Color::BLACK);
    grid.draw_horizontal_line(
        single.x,
        single.y + 2,
        single.width,
        LineStyle::Single,
        BOX_FOREGROUND,
        Color::BLACK,
    );
}
