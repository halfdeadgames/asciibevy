//! Drawing finer than a cell: a sine curve and a circle in Braille dots and in octant blocks on
//! 8x16 cells, then quadrants and round versus square dots on 16x16 cells. The square dots come
//! from a second copy of Saiksistt 16x16 whose layout asks for square dots.

use std::{f32::consts::TAU, path::PathBuf};

use bevy::prelude::*;
use bevy_save_state::Saved;

use crate::{
    demo::{DRAWING_FONT, DemoScene, DemoScreen, DemoScreenContent, SCENE_TOP_LEFT, label},
    terminal::{
        Cell, CellPaint, FontLookupError, GlyphFonts, GlyphSheetAppExt, GlyphSheetSource,
        GridCanvas, GridFont, GridStack, SubCellCanvas, SubCellGrid, SubCellMode, TerminalGrid,
        TextOverlay,
        glyph_sheet::{CharacterOrder, DotShape, GlyphColors, GlyphSheetLayout},
    },
};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::SubCellDrawing);
const SQUARE_DOT_FONT: GridFont = GridFont::named_static("saiksistt-16x16-square-dots");
const SQUARE_DOT_SHEET: &str = "fonts/saiksistt/saiksistt-16x16.png";
const SQUARE_DOT_CHARACTERS: &str = "fonts/saiksistt/saiksistt-16x16.txt";
const TEXT_FONT: GridFont = GridFont::SAIKSISTT_8X16;
const CURVE_FONT: GridFont = GridFont::SAIKSISTT_8X16;

/// Columns and rows of the 16x16 drawing grid that holds the quadrants and the round dots.
const PAIR_COLUMNS: u32 = 25;
const PAIR_ROWS: u32 = 11;
/// Columns and rows of cells of each 16x16 sub-cell canvas, and their dots (2 by 2 per cell).
const SQUARE_CANVAS_CELLS: UVec2 = UVec2::new(12, 8);
const SQUARE_CANVAS_DOTS: UVec2 = UVec2::new(24, 16);
/// Row of the pair where its canvases start, under the labels.
const SQUARE_CANVAS_FIRST_ROW: i32 = 2;
/// Column where the round-dot canvas starts, one column right of the quadrant canvas.
const ROUND_CANVAS_FIRST_COLUMN: i32 = 13;
/// Pixels from the scene's left edge to the square-dot grids, one 16 pixel column past the pair.
const SQUARE_DOT_LEFT_PIXELS: f32 = 416.0;
const SQUARE_CANVAS_TOP_PIXELS: f32 = 32.0;

/// Cells of each 8x16 curve canvas: 40 across by 6 down gives 80 by 24 dots (2 by 4 per cell).
const CURVE_CANVAS_CELLS: UVec2 = UVec2::new(40, 6);
/// Pixels from the top of the scene to the labels over the curve canvases.
const CURVE_LABEL_TOP_PIXELS: f32 = 192.0;
const CURVE_CANVAS_TOP_PIXELS: f32 = 208.0;
const CURVE_NOTE_TOP_PIXELS: f32 = 312.0;
/// Pixels from the scene's left edge to the octant canvas: the Braille canvas is 320 pixels wide.
const OCTANT_LEFT_PIXELS: f32 = 336.0;
const LABEL_COLUMNS: u32 = 40;
const SINE_WIDTH: i32 = 48;
const SINE_PERIOD: f32 = 24.0;
const SINE_AMPLITUDE: f32 = 9.0;
const SINE_CENTER_Y: i32 = 12;
const CURVE_CIRCLE_CENTER: IVec2 = IVec2::new(64, 12);
const CURVE_CIRCLE_RADIUS: i32 = 10;
/// A lone dot in the last cell of the first row: Braille dot 2 and octant dot 3.
const LONE_DOT: IVec2 = IVec2::new(78, 1);

const BRAILLE_FOREGROUND: Color = Color::srgb(0.6, 0.9, 1.0);
const OCTANT_FOREGROUND: Color = Color::srgb(0.9, 0.7, 0.2);
const QUADRANT_FOREGROUND: Color = Color::srgb(0.5, 1.0, 0.6);
const ROUND_FOREGROUND: Color = Color::srgb(1.0, 0.6, 0.6);
const SQUARE_FOREGROUND: Color = Color::srgb(0.8, 0.7, 1.0);

/// Registers the square-dot font and the scene.
pub fn register(app: &mut App) {
    app.register_glyph_sheet(
        SQUARE_DOT_FONT,
        GlyphSheetSource::Layout(square_dot_layout()),
    )
    .add_systems(OnEnter(SCREEN), spawn_subcell_drawing);
}

/// Saiksistt 16x16 again, with the dots of its generated dot glyphs square.
fn square_dot_layout() -> GlyphSheetLayout {
    GlyphSheetLayout {
        image: PathBuf::from(SQUARE_DOT_SHEET),
        cell_size: UVec2::new(16, 16),
        margin: 0,
        spacing: 0,
        character_order: CharacterOrder::CharacterListFile(PathBuf::from(SQUARE_DOT_CHARACTERS)),
        fallback_glyph: '?',
        color_key: None,
        glyph_colors: GlyphColors::AsDrawn,
        dot_shape: DotShape::Square,
    }
}

fn sub_cell_grid(fonts: &GlyphFonts, font: &GridFont) -> Result<SubCellGrid, FontLookupError> {
    Ok(SubCellGrid::for_cell_size(fonts.cell_size(font)?))
}

fn below(pixels: f32) -> Vec3 {
    SCENE_TOP_LEFT - Vec3::new(0.0, pixels, 0.0)
}

fn label_canvas(text: &str) -> GridCanvas {
    let mut canvas = GridCanvas::new(LABEL_COLUMNS, 1, Cell::default());
    label(&mut canvas, IVec2::ZERO, text);
    canvas
}

fn spawn_subcell_drawing(mut commands: Commands, fonts: Res<GlyphFonts>) -> Result {
    let square_grid = sub_cell_grid(&fonts, &DRAWING_FONT)?;
    let mut text = TextOverlay::new(&fonts, &DRAWING_FONT, PAIR_COLUMNS, PAIR_ROWS)?;
    text.label(IVec2::ZERO, "Quadrant blocks");
    text.label(IVec2::new(ROUND_CANVAS_FIRST_COLUMN, 0), "Round dots");
    let drawing = build_pair_drawing(square_grid);
    commands.spawn((
        Name::new("Sub-cell drawing stack"),
        GridStack,
        Transform::from_translation(SCENE_TOP_LEFT),
        DemoScreenContent,
        Saved,
        children![
            (
                Name::new("Sub-cell drawing"),
                TerminalGrid::from(drawing),
                DRAWING_FONT
            ),
            (Name::new("Sub-cell drawing text"), text.into_layer()),
        ],
    ));
    spawn_square_dots(
        commands.reborrow(),
        sub_cell_grid(&fonts, &SQUARE_DOT_FONT)?,
    );
    spawn_curves(commands.reborrow(), sub_cell_grid(&fonts, &CURVE_FONT)?);
    Ok(())
}

/// The shapes drawn in the 2 by 2 canvases: an outline, a circle, a filled bar, and a slanted line.
fn draw_square_cell_shapes(canvas: &mut SubCellCanvas) {
    canvas.rectangle(IVec2::ZERO, SQUARE_CANVAS_DOTS);
    draw_circle(canvas, IVec2::new(12, 8), 5);
    canvas.fill_rectangle(IVec2::new(2, 11), UVec2::new(4, 3));
    canvas.line(IVec2::new(18, 3), IVec2::new(21, 12));
}

fn square_cell_canvas(grid: SubCellGrid) -> SubCellCanvas {
    let mut canvas = SubCellCanvas::new(SQUARE_CANVAS_CELLS, grid);
    draw_square_cell_shapes(&mut canvas);
    canvas
}

/// The 16x16 grid with the quadrant canvas on the left and the round-dot canvas on the right.
fn build_pair_drawing(grid: SubCellGrid) -> GridCanvas {
    let mut drawing = GridCanvas::new(PAIR_COLUMNS, PAIR_ROWS, Cell::default());
    let canvas = square_cell_canvas(grid);
    let first_row = SQUARE_CANVAS_FIRST_ROW;
    canvas.stamp_onto(
        &mut drawing,
        IVec2::new(0, first_row),
        SubCellMode::Blocks,
        CellPaint::new(QUADRANT_FOREGROUND, Color::BLACK),
    );
    canvas.stamp_onto(
        &mut drawing,
        IVec2::new(ROUND_CANVAS_FIRST_COLUMN, first_row),
        SubCellMode::Dots,
        CellPaint::new(ROUND_FOREGROUND, Color::BLACK),
    );
    drawing
}

/// The same shapes again in the font that draws square dots, with a label above.
fn spawn_square_dots(mut commands: Commands, grid: SubCellGrid) {
    let left = Vec3::new(SQUARE_DOT_LEFT_PIXELS, 0.0, 0.0);
    commands.spawn((
        Name::new("Square dots label"),
        TerminalGrid::from(label_canvas("Square dots")),
        TEXT_FONT,
        Transform::from_translation(below(0.0) + left),
        DemoScreenContent,
        Saved,
    ));
    let mut drawing = GridCanvas::new(
        SQUARE_CANVAS_CELLS.x,
        SQUARE_CANVAS_CELLS.y,
        Cell::default(),
    );
    square_cell_canvas(grid).stamp_onto(
        &mut drawing,
        IVec2::ZERO,
        SubCellMode::Dots,
        CellPaint::new(SQUARE_FOREGROUND, Color::BLACK),
    );
    commands.spawn((
        Name::new("Square dots drawing"),
        TerminalGrid::from(drawing),
        SQUARE_DOT_FONT,
        Transform::from_translation(below(SQUARE_CANVAS_TOP_PIXELS) + left),
        DemoScreenContent,
        Saved,
    ));
}

/// The two curve canvases under the 16x16 drawings: Braille dots, then octant blocks.
fn spawn_curves(mut commands: Commands, grid: SubCellGrid) {
    let canvas = curve_canvas(grid);
    let columns = [
        (
            "Braille",
            "Braille dots, 2 by 4 per cell",
            0.0,
            SubCellMode::Dots,
            BRAILLE_FOREGROUND,
        ),
        (
            "Octant",
            "Octant blocks, the same dots",
            OCTANT_LEFT_PIXELS,
            SubCellMode::Blocks,
            OCTANT_FOREGROUND,
        ),
    ];
    for (name, title, left_pixels, mode, foreground) in columns {
        let left = Vec3::new(left_pixels, 0.0, 0.0);
        commands.spawn((
            Name::new(format!("{name} label")),
            TerminalGrid::from(label_canvas(title)),
            TEXT_FONT,
            Transform::from_translation(below(CURVE_LABEL_TOP_PIXELS) + left),
            DemoScreenContent,
            Saved,
        ));
        let mut drawing =
            GridCanvas::new(CURVE_CANVAS_CELLS.x, CURVE_CANVAS_CELLS.y, Cell::default());
        let paint = CellPaint::new(foreground, Color::BLACK);
        canvas.stamp_onto(&mut drawing, IVec2::ZERO, mode, paint);
        commands.spawn((
            Name::new(format!("{name} drawing")),
            TerminalGrid::from(drawing),
            CURVE_FONT,
            Transform::from_translation(below(CURVE_CANVAS_TOP_PIXELS) + left),
            DemoScreenContent,
            Saved,
        ));
        commands.spawn((
            Name::new(format!("{name} note")),
            TerminalGrid::from(label_canvas("Lone dot at the right edge")),
            TEXT_FONT,
            Transform::from_translation(below(CURVE_NOTE_TOP_PIXELS) + left),
            DemoScreenContent,
            Saved,
        ));
    }
}

/// A sine curve, a circle, and one lone dot.
fn curve_canvas(grid: SubCellGrid) -> SubCellCanvas {
    let mut canvas = SubCellCanvas::new(CURVE_CANVAS_CELLS, grid);
    let points: Vec<IVec2> = (0..=SINE_WIDTH).map(sine_point).collect();
    for pair in points.windows(2) {
        canvas.line(pair[0], pair[1]);
    }
    draw_circle(&mut canvas, CURVE_CIRCLE_CENTER, CURVE_CIRCLE_RADIUS);
    canvas.set_dot(LONE_DOT);
    canvas
}

fn sine_point(x: i32) -> IVec2 {
    let phase = x as f32 / SINE_PERIOD * TAU;
    IVec2::new(
        x,
        SINE_CENTER_Y + (phase.sin() * SINE_AMPLITUDE).round() as i32,
    )
}

/// The outline of a circle by the midpoint method, which stays on whole dots.
fn draw_circle(canvas: &mut SubCellCanvas, center: IVec2, radius: i32) {
    let (mut across, mut down, mut error) = (radius, 0, 1 - radius);
    while across >= down {
        for (offset_x, offset_y) in [
            (across, down),
            (down, across),
            (-down, across),
            (-across, down),
            (-across, -down),
            (-down, -across),
            (down, -across),
            (across, -down),
        ] {
            canvas.set_dot(center + IVec2::new(offset_x, offset_y));
        }
        down += 1;
        if error < 0 {
            error += 2 * down + 1;
        } else {
            across -= 1;
            error += 2 * (down - across) + 1;
        }
    }
}
