//! A custom 12 by 12 glyph sheet whose missing glyphs come from Saiksistt.

use std::path::PathBuf;

use bevy::prelude::*;

use crate::{
    demo::{
        BAR_EMPTY, BAR_FILLED, BOX_FOREGROUND, DemoScene, DemoScreen, SCENE_TOP_LEFT, label,
        spawn_grid,
    },
    terminal::{
        BarDirection, Cell, CellRectangle, DrawTarget, GlyphSheetAppExt, GlyphSheetSource,
        GridCanvas, GridFont, LineStyle,
    },
};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::FallbackSheet);
const FALLBACK_FONT: GridFont = GridFont::named_static("test-12x12");
const FALLBACK_LAYOUT_FILE: &str = "fonts/test-12x12/test-12x12.ron";
// 56 by 22 cells of 12 pixels: 672 by 264 pixels.
const FALLBACK_COLUMNS: u32 = 56;
const FALLBACK_ROWS: u32 = 22;
const FALLBACK_BOX_ROW: i32 = 4;
const FALLBACK_BOX_HEIGHT: u32 = 7;
const FALLBACK_SECOND_ROW: i32 = 13;
const FALLBACK_MISSING_CHARACTER: char = '\u{4E00}';

/// Registers the glyph sheet and the fallback scene.
pub fn register(app: &mut App) {
    app.register_glyph_sheet(
        FALLBACK_FONT,
        GlyphSheetSource::LayoutFile(PathBuf::from(FALLBACK_LAYOUT_FILE)),
    )
    .add_systems(OnEnter(SCREEN), spawn_fallback_demo);
}

fn spawn_fallback_demo(mut commands: Commands) {
    spawn_grid(
        &mut commands,
        "Fallback demo",
        build_fallback_demo(),
        FALLBACK_FONT,
        SCENE_TOP_LEFT,
    );
}

/// Shows the custom sheet: lines it has itself, lines it borrows from Saiksistt, and a character
/// that neither font has.
fn build_fallback_demo() -> GridCanvas {
    let mut grid = GridCanvas::new(FALLBACK_COLUMNS, FALLBACK_ROWS, Cell::default());
    label(
        &mut grid,
        IVec2::ZERO,
        "Test 12x12 sheet: CP437 glyphs from the sheet,",
    );
    label(&mut grid, IVec2::new(0, 1), "the rest from Saiksistt");
    draw_sheet_crossing(&mut grid);
    draw_borrowed_heavy_box(&mut grid);
    draw_custom_joins(&mut grid);
    draw_rounded_box(&mut grid);
    draw_bars(&mut grid);
    draw_missing_character(&mut grid);
    grid
}

/// Single box with a double line across and down: every glyph is in the sheet itself.
fn draw_sheet_crossing(grid: &mut GridCanvas) {
    label(
        grid,
        IVec2::new(0, FALLBACK_BOX_ROW - 1),
        "Single and double",
    );
    let frame = CellRectangle::new(0, FALLBACK_BOX_ROW, 16, FALLBACK_BOX_HEIGHT);
    grid.draw_box(frame, LineStyle::Single, BOX_FOREGROUND, Color::BLACK);
    grid.draw_horizontal_line(
        IVec2::new(frame.x, frame.y + 3),
        frame.width,
        LineStyle::Double,
        BOX_FOREGROUND,
        Color::BLACK,
    );
    grid.draw_vertical_line(
        IVec2::new(frame.x + 7, frame.y),
        frame.height,
        LineStyle::Double,
        BOX_FOREGROUND,
        Color::BLACK,
    );
}

/// Heavy lines are not in code page 437, so every glyph here comes from Saiksistt.
fn draw_borrowed_heavy_box(grid: &mut GridCanvas) {
    label(
        grid,
        IVec2::new(18, FALLBACK_BOX_ROW - 1),
        "Heavy, borrowed",
    );
    let frame = CellRectangle::new(18, FALLBACK_BOX_ROW, 14, FALLBACK_BOX_HEIGHT);
    grid.draw_box(frame, LineStyle::Heavy, BOX_FOREGROUND, Color::BLACK);
}

/// A double box split by heavy and single lines, like the mixed borders scene's custom joins.
fn draw_custom_joins(grid: &mut GridCanvas) {
    label(grid, IVec2::new(34, FALLBACK_BOX_ROW - 1), "Custom joins");
    let frame = CellRectangle::new(34, FALLBACK_BOX_ROW, 14, FALLBACK_BOX_HEIGHT);
    grid.draw_box(frame, LineStyle::Double, BOX_FOREGROUND, Color::BLACK);
    grid.draw_horizontal_line(
        IVec2::new(frame.x, frame.y + 3),
        frame.width,
        LineStyle::Heavy,
        BOX_FOREGROUND,
        Color::BLACK,
    );
    let vertical_lines = [
        (frame.x + 4, LineStyle::Single),
        (frame.x + 9, LineStyle::Heavy),
    ];
    for (x, style) in vertical_lines {
        grid.draw_vertical_line(
            IVec2::new(x, frame.y),
            frame.height,
            style,
            BOX_FOREGROUND,
            Color::BLACK,
        );
    }
}

fn draw_rounded_box(grid: &mut GridCanvas) {
    label(
        grid,
        IVec2::new(0, FALLBACK_SECOND_ROW - 1),
        "Rounded corners",
    );
    let frame = CellRectangle::new(0, FALLBACK_SECOND_ROW, 14, FALLBACK_BOX_HEIGHT);
    grid.draw_box(frame, LineStyle::Rounded, BOX_FOREGROUND, Color::BLACK);
}

fn draw_bars(grid: &mut GridCanvas) {
    label(
        grid,
        IVec2::new(16, FALLBACK_SECOND_ROW - 1),
        "Eighth-block bars",
    );
    let first_bar_row = FALLBACK_SECOND_ROW;
    let bars = [
        (
            CellRectangle::new(16, first_bar_row, 20, 1),
            BarDirection::LeftToRight,
            0.55,
        ),
        (
            CellRectangle::new(16, first_bar_row + 1, 20, 1),
            BarDirection::RightToLeft,
            0.3,
        ),
    ];
    for (rectangle, direction, fill) in bars {
        grid.draw_bar(rectangle, direction, fill, BAR_FILLED, BAR_EMPTY);
    }
}

/// Neither font has this character, so it shows the layout's fallback glyph.
fn draw_missing_character(grid: &mut GridCanvas) {
    let last_row = FALLBACK_ROWS.cast_signed() - 1;
    label(
        grid,
        IVec2::new(0, last_row),
        "In neither font, drawn as the fallback:",
    );
    grid.set(
        IVec2::new(41, last_row),
        Cell::new(FALLBACK_MISSING_CHARACTER, Color::WHITE, Color::BLACK),
    );
}
