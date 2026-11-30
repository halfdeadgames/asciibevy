//! Line walking, line drawing, and distance measures.

use bevy::prelude::*;
use bevy_save_state::Saved;

use crate::{
    demo::{DRAWING_FONT, DemoScene, DemoScreen, DemoScreenContent, SCENE_TOP_LEFT},
    terminal::{
        Cell, CellPaint, DistanceMeasure, DrawTarget, GlyphFonts, GridCanvas, GridStack, LineSteps,
        TerminalGrid, TextOverlay, line_cells,
    },
};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::LinesAndDistances);
const COLUMNS: u32 = 64;
const ROWS: u32 = 18;
const FAN_CENTER_ROW: i32 = 8;
const DIAGONALS_CENTER: IVec2 = IVec2::new(12, FAN_CENTER_ROW);
const SIDES_CENTER: IVec2 = IVec2::new(40, FAN_CENTER_ROW);
const DIAGONALS_COLOR: Color = Color::srgb(0.4, 0.9, 1.0);
const SIDES_COLOR: Color = Color::srgb(1.0, 0.7, 0.3);
const CENTER_COLOR: Color = Color::srgb(1.0, 1.0, 0.4);
const MARKER_COLOR: Color = Color::srgb(0.5, 1.0, 0.5);
/// Endpoints of the fan lines, relative to the fan's center: horizontal, vertical, 45-degree,
/// shallow, and steep.
const FAN_OFFSETS: [IVec2; 8] = [
    IVec2::new(12, 0),
    IVec2::new(-12, 0),
    IVec2::new(0, 6),
    IVec2::new(0, -6),
    IVec2::new(6, 6),
    IVec2::new(-6, -6),
    IVec2::new(12, -4),
    IVec2::new(-3, 6),
];
const DISTANCE_MARKER_A: IVec2 = IVec2::new(57, 4);
const DISTANCE_MARKER_B: IVec2 = IVec2::new(60, 8);
const DISTANCE_TEXT_COLUMN: i32 = 55;
const DISTANCE_TEXT_FIRST_ROW: i32 = 10;

/// Registers the lines and distances scene.
pub fn register(app: &mut App) {
    app.add_systems(OnEnter(SCREEN), spawn_lines_demo);
}

fn spawn_lines_demo(mut commands: Commands, fonts: Res<GlyphFonts>) -> Result {
    let mut text = TextOverlay::new(&fonts, &DRAWING_FONT, COLUMNS, ROWS)?;
    let drawing = build_lines_demo(&mut text);
    commands.spawn((
        Name::new("Lines demo stack"),
        GridStack,
        Transform::from_translation(SCENE_TOP_LEFT),
        DemoScreenContent,
        Saved,
        children![
            (
                Name::new("Lines demo"),
                TerminalGrid::from(drawing),
                DRAWING_FONT
            ),
            (Name::new("Lines demo text"), text.into_layer()),
        ],
    ));
    Ok(())
}

fn build_lines_demo(text: &mut TextOverlay) -> GridCanvas {
    let mut grid = GridCanvas::new(COLUMNS, ROWS, Cell::default());
    text.label(
        IVec2::ZERO,
        "Lines demo: line_cells, draw_line, and distances",
    );
    text.label(IVec2::new(0, 1), "With diagonals");
    text.label(IVec2::new(28, 1), "Sides only");
    draw_line_fan(
        &mut grid,
        DIAGONALS_CENTER,
        LineSteps::WithDiagonals,
        DIAGONALS_COLOR,
    );
    draw_line_fan(&mut grid, SIDES_CENTER, LineSteps::SidesOnly, SIDES_COLOR);
    draw_distances_panel(&mut grid, text);
    grid
}

/// Lines from `center` to every endpoint of [`FAN_OFFSETS`], then a marker on the center.
fn draw_line_fan(grid: &mut GridCanvas, center: IVec2, steps: LineSteps, color: Color) {
    let line_paint = CellPaint::new(color, Color::BLACK);
    for offset in FAN_OFFSETS {
        grid.draw_line(center, center + offset, steps, '*', line_paint);
    }
    grid.set(center, Cell::new('@', CENTER_COLOR, Color::BLACK));
}

/// Two marked cells and their distance under every [`DistanceMeasure`].
fn draw_distances_panel(grid: &mut GridCanvas, text: &mut TextOverlay) {
    text.label(IVec2::new(DISTANCE_TEXT_COLUMN, 1), "Distances");
    let path_cell = Cell::new('.', MARKER_COLOR, Color::BLACK);
    for position in line_cells(DISTANCE_MARKER_A, DISTANCE_MARKER_B, LineSteps::SidesOnly) {
        grid.set(position, path_cell);
    }
    for (marker, glyph) in [(DISTANCE_MARKER_A, 'A'), (DISTANCE_MARKER_B, 'B')] {
        grid.set(marker, Cell::new(glyph, MARKER_COLOR, Color::BLACK));
    }
    let measures = [
        ("Euclidean", DistanceMeasure::Euclidean, 2),
        ("Manhattan", DistanceMeasure::Manhattan, 0),
        ("Chebyshev", DistanceMeasure::Chebyshev, 0),
    ];
    for (row, (name, measure, decimals)) in (DISTANCE_TEXT_FIRST_ROW..).zip(measures) {
        let value = measure.between(DISTANCE_MARKER_A, DISTANCE_MARKER_B);
        text.label(
            IVec2::new(DISTANCE_TEXT_COLUMN, row),
            &format!("{name} {value:.decimals$}"),
        );
    }
}
