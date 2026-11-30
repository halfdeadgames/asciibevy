//! Shapes that run off the grid's left and top edges, and ovals fitted into rectangles.
//!
//! Cells outside the grid are skipped, so a box, a line, or a circle with negative coordinates
//! shows only the part that lies on the grid.

use bevy::prelude::*;
use bevy_save_state::Saved;

use crate::{
    demo::{DRAWING_FONT, DemoScene, DemoScreen, DemoScreenContent, SCENE_TOP_LEFT},
    terminal::{
        Cell, CellPaint, CellRectangle, CellShape, CenteredShape, DistanceMeasure, DrawTarget,
        FittedShape, GlyphFonts, GridCanvas, GridStack, LineStyle, ShapeFill, TerminalGrid,
        TextOverlay,
    },
};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::OffEdgeAndOvals);
const COLUMNS: u32 = 30;
const ROWS: u32 = 14;
// A full block reads as a solid shape, where '#' leaves gaps between rows.
const SHAPE_GLYPH: char = '█';
const CIRCLE_RADIUS: f32 = 3.0;
const CIRCLE_CENTER: IVec2 = IVec2::new(-1, 9);
const BOX_COLOR: Color = Color::srgb(0.4, 0.9, 1.0);
const LINE_COLOR: Color = Color::srgb(1.0, 0.6, 0.2);
const CIRCLE_COLOR: Color = Color::srgb(0.5, 1.0, 0.5);
const FILLED_OVAL_COLOR: Color = Color::srgb(1.0, 0.4, 0.9);
const OUTLINED_OVAL_COLOR: Color = Color::srgb(1.0, 1.0, 0.4);
const OFF_EDGE_LABEL: (i32, i32, &str) = (6, 1, "Off the left and top edges");
const OVALS_LABEL: (i32, i32, &str) = (8, 3, "Ovals fitted in rectangles");
const SMALL_SHAPES_LABEL: (i32, i32, &str) = (8, 10, "3x3 oval, 5x3 diamond, 1x3, 4x3 square");

/// Registers the off-edge and ovals scene.
pub fn register(app: &mut App) {
    app.add_systems(OnEnter(SCREEN), spawn_off_edge_demo);
}

fn spawn_off_edge_demo(mut commands: Commands, fonts: Res<GlyphFonts>) -> Result {
    let aspect = fonts.cell_aspect(&DRAWING_FONT)?;
    let mut text = TextOverlay::new(&fonts, &DRAWING_FONT, COLUMNS, ROWS)?;
    for (column, row, words) in [OFF_EDGE_LABEL, OVALS_LABEL, SMALL_SHAPES_LABEL] {
        text.label(IVec2::new(column, row), words);
    }
    commands.spawn((
        Name::new("Off-edge demo stack"),
        GridStack,
        Transform::from_translation(SCENE_TOP_LEFT),
        DemoScreenContent,
        Saved,
        children![
            (
                Name::new("Off-edge demo"),
                TerminalGrid::from(build_off_edge_demo(aspect)),
                DRAWING_FONT,
            ),
            (Name::new("Off-edge demo text"), text.into_layer()),
        ],
    ));
    Ok(())
}

fn build_off_edge_demo(aspect: f32) -> GridCanvas {
    let mut grid = GridCanvas::new(COLUMNS, ROWS, Cell::default());
    draw_off_edge_parts(&mut grid, aspect);
    draw_large_ovals(&mut grid);
    draw_small_shapes(&mut grid);
    grid
}

fn draw_off_edge_parts(grid: &mut GridCanvas, aspect: f32) {
    grid.draw_box(
        CellRectangle::new(-4, -2, 9, 6),
        LineStyle::Double,
        CellPaint::new(BOX_COLOR, Color::BLACK),
    );
    grid.draw_horizontal_line(
        IVec2::new(-5, 4),
        9,
        LineStyle::Heavy,
        CellPaint::new(LINE_COLOR, Color::BLACK),
    );
    draw_solid(
        grid,
        CenteredShape::circle(CIRCLE_CENTER, CIRCLE_RADIUS).with_cell_aspect(aspect),
        ShapeFill::Filled,
        CIRCLE_COLOR,
    );
}

fn draw_large_ovals(grid: &mut GridCanvas) {
    draw_solid(
        grid,
        FittedShape::oval(CellRectangle::new(8, 4, 10, 6)),
        ShapeFill::Filled,
        FILLED_OVAL_COLOR,
    );
    draw_solid(
        grid,
        FittedShape::oval(CellRectangle::new(19, 4, 10, 6)),
        ShapeFill::Outlined,
        OUTLINED_OVAL_COLOR,
    );
}

fn draw_small_shapes(grid: &mut GridCanvas) {
    draw_solid(
        grid,
        FittedShape::oval(CellRectangle::new(8, 11, 3, 3)),
        ShapeFill::Filled,
        BOX_COLOR,
    );
    draw_solid(
        grid,
        FittedShape::new(CellRectangle::new(12, 11, 5, 3), DistanceMeasure::Manhattan),
        ShapeFill::Filled,
        CIRCLE_COLOR,
    );
    draw_solid(
        grid,
        FittedShape::oval(CellRectangle::new(18, 11, 1, 3)),
        ShapeFill::Filled,
        LINE_COLOR,
    );
    draw_solid(
        grid,
        FittedShape::new(CellRectangle::new(20, 11, 4, 3), DistanceMeasure::Chebyshev),
        ShapeFill::Filled,
        FILLED_OVAL_COLOR,
    );
}

fn draw_solid<S: CellShape>(grid: &mut GridCanvas, shape: S, fill: ShapeFill, color: Color) {
    let paint = CellPaint::new(color, Color::BLACK);
    grid.draw_shape(shape, fill, SHAPE_GLYPH, paint);
}
