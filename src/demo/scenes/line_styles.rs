//! One box per line style, and a box with a divider.

use bevy::prelude::*;

use crate::{
    demo::{
        BOX_FOREGROUND, DRAWING_FONT, DemoScene, DemoScreen, OverlayFont, TextLayer,
        spawn_grid_pair,
    },
    terminal::{Cell, CellRectangle, DrawTarget, GlyphFonts, GridCanvas, LineStyle},
};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::LineStyles);
const COLUMNS: u32 = 30;
const ROWS: u32 = 6;
const STYLE_BOX_PITCH: i32 = 5;
const STYLE_BOX_WIDTH: u32 = 4;
const DIVIDER_BOX_COLUMN: i32 = 20;

/// Registers the line styles scene.
pub fn register(app: &mut App) {
    app.add_systems(OnEnter(SCREEN), spawn_line_styles);
}

fn spawn_line_styles(mut commands: Commands, fonts: Res<GlyphFonts>) -> Result {
    let overlay_font = OverlayFont::resolve(&fonts, &DRAWING_FONT)?;
    let mut text = TextLayer::new(&overlay_font, COLUMNS, ROWS);
    let drawing = build_line_styles(&mut text);
    spawn_grid_pair(
        commands.reborrow(),
        "Line styles",
        DRAWING_FONT,
        drawing,
        text,
    );
    Ok(())
}

fn build_line_styles(text: &mut TextLayer) -> GridCanvas {
    let mut grid = GridCanvas::new(COLUMNS, ROWS, Cell::default());
    draw_style_boxes(&mut grid, text);
    draw_divider_box(&mut grid, text);
    grid
}

fn draw_style_boxes(grid: &mut GridCanvas, text: &mut TextLayer) {
    text.label(IVec2::ZERO, "One box per LineStyle:");
    let styles = [
        ("Single", LineStyle::Single),
        ("Double", LineStyle::Double),
        ("Heavy", LineStyle::Heavy),
        ("Rounded", LineStyle::Rounded),
    ];
    for (index, (name, style)) in (0i32..).zip(styles) {
        let column = index * STYLE_BOX_PITCH;
        grid.draw_box(
            CellRectangle::new(column, 1, STYLE_BOX_WIDTH, 4),
            style,
            BOX_FOREGROUND,
            Color::BLACK,
        );
        text.label(IVec2::new(column, 5), name);
    }
}

fn draw_divider_box(grid: &mut GridCanvas, text: &mut TextLayer) {
    text.label(IVec2::new(DIVIDER_BOX_COLUMN, 0), "Box with divider");
    let single = CellRectangle::new(DIVIDER_BOX_COLUMN, 1, 10, 5);
    grid.draw_box(single, LineStyle::Single, BOX_FOREGROUND, Color::BLACK);
    grid.draw_horizontal_line(
        IVec2::new(single.x, single.y + 2),
        single.width,
        LineStyle::Single,
        BOX_FOREGROUND,
        Color::BLACK,
    );
}
