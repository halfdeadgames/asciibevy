//! One box per line style, and a box with a divider.

use bevy::prelude::*;
use bevy_save_state::Saved;

use crate::{
    demo::{BOX_PAINT, DRAWING_FONT, DemoScene, DemoScreen, DemoScreenContent, SCENE_TOP_LEFT},
    terminal::{
        Cell, CellRectangle, DrawTarget, GlyphFonts, GridCanvas, GridStack, LineStyle,
        TerminalGrid, TextOverlay,
    },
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
    let mut text = TextOverlay::new(&fonts, &DRAWING_FONT, COLUMNS, ROWS)?;
    let drawing = build_line_styles(&mut text);
    commands.spawn((
        Name::new("Line styles stack"),
        GridStack,
        Transform::from_translation(SCENE_TOP_LEFT),
        DemoScreenContent,
        Saved,
        children![
            (
                Name::new("Line styles"),
                TerminalGrid::from(drawing),
                DRAWING_FONT
            ),
            (Name::new("Line styles text"), text.into_layer()),
        ],
    ));
    Ok(())
}

fn build_line_styles(text: &mut TextOverlay) -> GridCanvas {
    let mut grid = GridCanvas::new(COLUMNS, ROWS, Cell::default());
    draw_style_boxes(&mut grid, text);
    draw_divider_box(&mut grid, text);
    grid
}

fn draw_style_boxes(grid: &mut GridCanvas, text: &mut TextOverlay) {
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
            BOX_PAINT,
        );
        text.label(IVec2::new(column, 5), name);
    }
}

fn draw_divider_box(grid: &mut GridCanvas, text: &mut TextOverlay) {
    text.label(IVec2::new(DIVIDER_BOX_COLUMN, 0), "Box with divider");
    let single = CellRectangle::new(DIVIDER_BOX_COLUMN, 1, 10, 5);
    grid.draw_box(single, LineStyle::Single, BOX_PAINT);
    grid.draw_horizontal_line(
        IVec2::new(single.x, single.y + 2),
        single.width,
        LineStyle::Single,
        BOX_PAINT,
    );
}
