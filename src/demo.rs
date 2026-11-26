//! Demo screen: a font test card, a font-cycling box, drawing demos, and a custom font with
//! Saiksistt fallback, plus the keys that change them.
//!
//! Space swaps the colors in the bottom-left panel of the test card, and Tab switches the font of
//! the box on the right.

use std::{fmt, ops::Range, path::PathBuf};

use bevy::{
    ecs::reflect::ReflectComponent, input::common_conditions::input_just_pressed, prelude::*,
};
use bevy_save_state::{SaveStateAppExt, Saved};

use crate::terminal::{
    BarDirection, Cell, CellRectangle, CenteredShape, DistanceMeasure, DrawTarget, GlyphFonts,
    GlyphSheetAppExt, GlyphSheetSource, GridCanvas, GridFont, GridWriter, LineSteps, LineStyle,
    ShapeFill, TerminalGrid, TerminalSystems, line_cells,
};

const CARD_FONT: GridFont = GridFont::SAIKSISTT_8X16;
const CARD_COLUMNS: u32 = 80;
const CARD_ROWS: u32 = 25;
const CARD_TOP_LEFT: Vec3 = Vec3::new(-620.0, 340.0, 0.0);
const GLYPH_DUMP_FIRST_ROW: u32 = 2;
const HUE_BAND_ROWS: Range<u32> = 13..15;
const GRAY_BAND_ROW: u32 = 15;
const SWAP_PANEL_ROWS: Range<u32> = 20..25;
const SWAP_PANEL_COLUMNS: Range<u32> = 0..40;

const BOX_COLUMNS: u32 = 20;
const BOX_ROWS: u32 = 10;
const BOX_TOP_LEFT: Vec3 = Vec3::new(60.0, 340.0, 0.0);

const DRAWING_COLUMNS: u32 = 70;
const DRAWING_ROWS: u32 = 23;
// Below the tallest font box (16x32 glyphs end at y = 20), bottom edge at y = -358, inside the
// default 1280 by 720 window.
const DRAWING_TOP_LEFT: Vec3 = Vec3::new(60.0, 10.0, 0.0);
const FILL_FOREGROUND: Color = Color::srgb(0.4, 0.8, 0.4);
const FILL_BACKGROUND: Color = Color::srgb(0.05, 0.2, 0.05);
const DIM_BACKGROUND: Color = Color::srgb(0.8, 0.3, 0.2);
const BAR_FILLED: Color = Color::srgb(0.9, 0.7, 0.2);
const BAR_EMPTY: Color = Color::srgb(0.15, 0.15, 0.25);

const LINES_COLUMNS: u32 = 80;
const LINES_ROWS: u32 = 18;
// Below the test card, which ends at y = -60, so the grid's bottom edge is at y = -358.
const LINES_TOP_LEFT: Vec3 = Vec3::new(-620.0, -70.0, 0.0);
const LINES_FAN_CENTER_ROW: u32 = 8;
const LINES_DIAGONALS_CENTER: UVec2 = UVec2::new(12, LINES_FAN_CENTER_ROW);
const LINES_SIDES_CENTER: UVec2 = UVec2::new(40, LINES_FAN_CENTER_ROW);
const LINES_DIAGONALS_COLOR: Color = Color::srgb(0.4, 0.9, 1.0);
const LINES_SIDES_COLOR: Color = Color::srgb(1.0, 0.7, 0.3);
const LINES_CENTER_COLOR: Color = Color::srgb(1.0, 1.0, 0.4);
const LINES_MARKER_COLOR: Color = Color::srgb(0.5, 1.0, 0.5);
/// Endpoints of the fan lines, relative to the fan's center: horizontal, vertical, 45-degree,
/// shallow, and steep.
const LINES_FAN_OFFSETS: [IVec2; 8] = [
    IVec2::new(12, 0),
    IVec2::new(-12, 0),
    IVec2::new(0, 6),
    IVec2::new(0, -6),
    IVec2::new(6, 6),
    IVec2::new(-6, -6),
    IVec2::new(12, -4),
    IVec2::new(-3, 6),
];
const DISTANCE_MARKER_A: UVec2 = UVec2::new(57, 4);
const DISTANCE_MARKER_B: UVec2 = UVec2::new(60, 8);
const DISTANCE_TEXT_COLUMN: u32 = 55;
const DISTANCE_TEXT_FIRST_ROW: u32 = 10;

const FALLBACK_FONT: GridFont = GridFont::named_static("test-12x12");
const FALLBACK_LAYOUT_FILE: &str = "fonts/test-12x12/test-12x12.ron";
// 56 by 22 cells of 12 pixels: 672 by 264 pixels.
const FALLBACK_COLUMNS: u32 = 56;
const FALLBACK_ROWS: u32 = 22;
// The 1280 by 720 window is full, so this grid shares the lines demo's spot (ends at x = 52, left
// of the drawing demo at x = 60, bottom at y = -334). It starts hidden; G swaps which of the two
// is visible.
const FALLBACK_TOP_LEFT: Vec3 = LINES_TOP_LEFT;
const FALLBACK_BOX_ROW: u32 = 4;
const FALLBACK_BOX_HEIGHT: u32 = 7;
const FALLBACK_SECOND_ROW: u32 = 13;
const FALLBACK_MISSING_CHARACTER: char = '\u{4E00}';

const SHAPES_FONT: GridFont = GridFont::SAIKSISTT_8X16;
const SHAPES_COLUMNS: u32 = 30;
const SHAPES_ROWS: u32 = 13;
// Right of the font box (which ends at x = 380 even with the 16x32 font) and below the FPS
// overlay, whose graph reaches about y = 238: 240 by 208 pixels, so it spans x = 395 to 635 and
// y = 225 to 17, just above the drawing demo, which starts at y = 10.
const SHAPES_TOP_LEFT: Vec3 = Vec3::new(395.0, 225.0, 0.0);
// A full block reads as a solid shape, where '#' leaves gaps between rows.
const SHAPE_GLYPH: char = '█';
const SHAPE_RADIUS_SMALL: f32 = 2.0;
const SHAPE_RADIUS_LARGE: f32 = 4.0;
const SHAPE_ROUND_CELL_ASPECT: f32 = 1.0;
const SHAPES_UPPER_CENTER_ROW: u32 = 4;
const SHAPES_LOWER_CENTER_ROW: u32 = 10;
const SHAPES_UPPER_LABEL_ROW: u32 = 1;
const SHAPES_LOWER_LABEL_ROW: u32 = 7;
const SHAPES_CIRCLE_COLOR: Color = Color::srgb(0.4, 0.9, 1.0);
const SHAPES_CORRECTED_COLOR: Color = Color::srgb(0.5, 1.0, 0.5);
const SHAPES_DIAMOND_COLOR: Color = Color::srgb(1.0, 0.6, 0.2);
const SHAPES_SQUARE_COLOR: Color = Color::srgb(1.0, 0.4, 0.9);
const SHAPES_OUTLINE_COLOR: Color = Color::srgb(1.0, 1.0, 0.4);

const PANEL_FOREGROUND: Color = Color::srgb(1.0, 0.9, 0.2);
const PANEL_BACKGROUND: Color = Color::srgb(0.1, 0.1, 0.4);
const BOX_FOREGROUND: Color = Color::srgb(0.6, 0.9, 1.0);
const BOX_BACKGROUND: Color = Color::srgb(0.05, 0.1, 0.15);

/// Marks the 80 by 25 test card grid.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
pub struct TestCardGrid;

/// Marks the grid whose font Tab cycles.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
pub struct FontCycleGrid;

/// Marks the grid that shows the drawing helpers.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
pub struct DrawingDemoGrid;

/// Marks the grid that shows line walking and distances.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
pub struct LinesDemoGrid;

/// Marks the grid that shows centered shapes.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
pub struct ShapesDemoGrid;

/// Marks the grid drawn with the custom 12 by 12 sheet and its Saiksistt fallback.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
pub struct FallbackDemoGrid;

/// Spawns the demo grids and handles their keys.
pub struct DemoPlugin;

impl Plugin for DemoPlugin {
    fn build(&self, app: &mut App) {
        app.register_glyph_sheet(
            FALLBACK_FONT,
            GlyphSheetSource::LayoutFile(PathBuf::from(FALLBACK_LAYOUT_FILE)),
        )
        .register_saved_component::<TestCardGrid>()
        .register_saved_component::<FontCycleGrid>()
        .register_saved_component::<DrawingDemoGrid>()
        .register_saved_component::<LinesDemoGrid>()
        .register_saved_component::<ShapesDemoGrid>()
        .register_saved_component::<FallbackDemoGrid>()
        .add_systems(Startup, spawn_demo_grids.after(TerminalSystems::LoadFonts))
        .add_systems(
            Update,
            (
                swap_test_card_panel_colors.run_if(input_just_pressed(KeyCode::Space)),
                cycle_box_font.run_if(input_just_pressed(KeyCode::Tab)),
                swap_lines_and_fallback_demos.run_if(input_just_pressed(KeyCode::KeyG)),
            ),
        );
    }
}

#[derive(Debug)]
enum DemoError {
    FontNotLoaded(GridFont),
    CellOutsideGrid { x: u32, y: u32 },
}

impl fmt::Display for DemoError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FontNotLoaded(font) => write!(formatter, "font {} is not loaded", font.name()),
            Self::CellOutsideGrid { x, y } => {
                write!(formatter, "cell {x},{y} is outside the grid")
            }
        }
    }
}

impl std::error::Error for DemoError {}

fn spawn_demo_grids(mut commands: Commands, glyph_fonts: Res<GlyphFonts>) -> Result {
    let card_font = glyph_fonts
        .get(&CARD_FONT)
        .ok_or(DemoError::FontNotLoaded(CARD_FONT))?;
    let shapes_font = glyph_fonts
        .get(&SHAPES_FONT)
        .ok_or(DemoError::FontNotLoaded(SHAPES_FONT))?;
    commands.spawn((
        TestCardGrid,
        Name::new("Test card"),
        TerminalGrid::from(build_test_card(card_font.slots())?),
        CARD_FONT,
        Transform::from_translation(CARD_TOP_LEFT),
        Visibility::default(),
        Saved,
    ));
    commands.spawn((
        FontCycleGrid,
        Name::new("Font box"),
        TerminalGrid::from(build_box_grid()?),
        GridFont::SAIKSISTT_16X16,
        Transform::from_translation(BOX_TOP_LEFT),
        Visibility::default(),
        Saved,
    ));
    commands.spawn((
        DrawingDemoGrid,
        Name::new("Drawing demo"),
        TerminalGrid::from(build_drawing_demo()),
        GridFont::SAIKSISTT_8X16,
        Transform::from_translation(DRAWING_TOP_LEFT),
        Visibility::default(),
        Saved,
    ));
    commands.spawn((
        LinesDemoGrid,
        Name::new("Lines demo"),
        TerminalGrid::from(build_lines_demo()),
        GridFont::SAIKSISTT_8X16,
        Transform::from_translation(LINES_TOP_LEFT),
        Visibility::default(),
        Saved,
    ));
    commands.spawn((
        ShapesDemoGrid,
        Name::new("Shapes demo"),
        TerminalGrid::from(build_shapes_demo(shapes_font.cell_aspect())),
        SHAPES_FONT,
        Transform::from_translation(SHAPES_TOP_LEFT),
        Visibility::default(),
        Saved,
    ));
    commands.spawn((
        FallbackDemoGrid,
        Name::new("Fallback demo"),
        TerminalGrid::from(build_fallback_demo()),
        FALLBACK_FONT,
        Transform::from_translation(FALLBACK_TOP_LEFT),
        Visibility::Hidden,
        Saved,
    ));
    Ok(())
}

fn swap_test_card_panel_colors(mut grids: Query<GridWriter, With<TestCardGrid>>) -> Result {
    let mut grid = grids.single_mut()?;
    for y in SWAP_PANEL_ROWS {
        for x in SWAP_PANEL_COLUMNS {
            let cell = *grid.get(x, y).ok_or(DemoError::CellOutsideGrid { x, y })?;
            if !grid.set(
                x,
                y,
                Cell::new(cell.glyph, cell.background, cell.foreground),
            ) {
                return Err(DemoError::CellOutsideGrid { x, y }.into());
            }
        }
    }
    Ok(())
}

fn cycle_box_font(
    grids: Query<(Entity, &GridFont), With<FontCycleGrid>>,
    mut commands: Commands,
) -> Result {
    let (entity, font) = grids.single()?;
    // Inserting (not mutating in place) is what makes the layers rebuild for the new cell size.
    commands.entity(entity).insert(next_saiksistt_font(font));
    Ok(())
}

type LinesOrFallbackDemoGrid = Or<(With<LinesDemoGrid>, With<FallbackDemoGrid>)>;

/// Shows whichever of the lines demo and the fallback demo is hidden and hides the other. The
/// layer children follow through normal visibility propagation.
fn swap_lines_and_fallback_demos(mut grids: Query<&mut Visibility, LinesOrFallbackDemoGrid>) {
    for mut visibility in &mut grids {
        *visibility = if *visibility == Visibility::Hidden {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
    }
}

/// The Saiksistt font after `font`, wrapping around. A font outside the list starts the cycle
/// over, which only happens if a savestate holds another font name.
fn next_saiksistt_font(font: &GridFont) -> GridFont {
    let fonts = GridFont::SAIKSISTT_ALL;
    let next_index = fonts
        .iter()
        .position(|candidate| candidate == font)
        .map_or(0, |index| (index + 1) % fonts.len());
    GridFont::SAIKSISTT_ALL[next_index].clone()
}

fn put_cell(grid: &mut GridCanvas, x: u32, y: u32, cell: Cell) -> Result<(), DemoError> {
    if grid.set(x, y, cell) {
        Ok(())
    } else {
        Err(DemoError::CellOutsideGrid { x, y })
    }
}

fn build_test_card(slots: &[Option<char>]) -> Result<GridCanvas, DemoError> {
    let mut grid = GridCanvas::new(CARD_COLUMNS, CARD_ROWS, Cell::default());
    grid.write_text(
        0,
        0,
        "Saiksistt 8x16 test card: The quick brown fox jumps over the lazy dog.",
        Color::WHITE,
        Color::BLACK,
    );
    draw_glyph_dump(&mut grid, slots)?;
    draw_color_bands(&mut grid)?;
    draw_swap_panel(&mut grid)?;
    Ok(grid)
}

/// Draws every slot of the font in slot order, wrapping at the grid width.
fn draw_glyph_dump(grid: &mut GridCanvas, slots: &[Option<char>]) -> Result<(), DemoError> {
    for (index, slot) in (0u32..).zip(slots) {
        let x = index % CARD_COLUMNS;
        let y = GLYPH_DUMP_FIRST_ROW + index / CARD_COLUMNS;
        let glyph = slot.unwrap_or(' ');
        put_cell(grid, x, y, Cell::new(glyph, Color::WHITE, Color::BLACK))?;
    }
    Ok(())
}

fn draw_color_bands(grid: &mut GridCanvas) -> Result<(), DemoError> {
    for x in 0..CARD_COLUMNS {
        let progress = x as f32 / (CARD_COLUMNS - 1) as f32;
        for y in HUE_BAND_ROWS {
            let hue = Color::hsl(progress * 360.0, 1.0, 0.5);
            put_cell(grid, x, y, Cell::new(' ', Color::BLACK, hue))?;
        }
        let gray = Color::srgb(progress, progress, progress);
        let contrast = Color::srgb(1.0 - progress, 1.0 - progress, 1.0 - progress);
        put_cell(grid, x, GRAY_BAND_ROW, Cell::new('#', contrast, gray))?;
    }
    Ok(())
}

fn draw_swap_panel(grid: &mut GridCanvas) -> Result<(), DemoError> {
    for y in SWAP_PANEL_ROWS {
        for x in SWAP_PANEL_COLUMNS {
            put_cell(
                grid,
                x,
                y,
                Cell::new(' ', PANEL_FOREGROUND, PANEL_BACKGROUND),
            )?;
        }
    }
    let first_row = SWAP_PANEL_ROWS.start;
    let lines = [
        "Press Space to swap the colors",
        "of this panel. Press it again",
        "to put them back.",
    ];
    for (row_offset, line) in (1u32..).zip(lines) {
        grid.write_text(
            1,
            first_row + row_offset,
            line,
            PANEL_FOREGROUND,
            PANEL_BACKGROUND,
        );
    }
    Ok(())
}

fn build_box_grid() -> Result<GridCanvas, DemoError> {
    let mut grid = GridCanvas::new(
        BOX_COLUMNS,
        BOX_ROWS,
        Cell::new(' ', BOX_FOREGROUND, BOX_BACKGROUND),
    );
    grid.draw_box(
        CellRectangle::new(0, 0, BOX_COLUMNS, BOX_ROWS),
        LineStyle::Single,
        BOX_FOREGROUND,
        BOX_BACKGROUND,
    );
    grid.write_text(2, 0, " Font cycle ", Color::WHITE, BOX_BACKGROUND);
    grid.write_text(2, 2, "Press Tab to", BOX_FOREGROUND, BOX_BACKGROUND);
    grid.write_text(2, 3, "change the font", BOX_FOREGROUND, BOX_BACKGROUND);
    draw_box_swatches(&mut grid)?;
    Ok(grid)
}

fn build_drawing_demo() -> GridCanvas {
    let mut grid = GridCanvas::new(DRAWING_COLUMNS, DRAWING_ROWS, Cell::default());
    grid.write_text(
        0,
        0,
        "Drawing demo: fill, dim, boxes, crossings, and joins",
        Color::WHITE,
        Color::BLACK,
    );
    draw_fill_and_dim_examples(&mut grid);
    draw_divider_boxes(&mut grid);
    draw_style_boxes(&mut grid);
    draw_crossings(&mut grid);
    draw_custom_joins(&mut grid);
    draw_bars(&mut grid);
    grid
}

fn build_lines_demo() -> GridCanvas {
    let mut grid = GridCanvas::new(LINES_COLUMNS, LINES_ROWS, Cell::default());
    grid.write_text(
        0,
        0,
        "Lines demo: line_cells, draw_line, and distances",
        Color::WHITE,
        Color::BLACK,
    );
    grid.write_text(0, 1, "With diagonals", Color::WHITE, Color::BLACK);
    grid.write_text(28, 1, "Sides only", Color::WHITE, Color::BLACK);
    draw_line_fan(
        &mut grid,
        LINES_DIAGONALS_CENTER,
        LineSteps::WithDiagonals,
        LINES_DIAGONALS_COLOR,
    );
    draw_line_fan(
        &mut grid,
        LINES_SIDES_CENTER,
        LineSteps::SidesOnly,
        LINES_SIDES_COLOR,
    );
    draw_distances_panel(&mut grid);
    grid
}

/// Shows the custom sheet: lines it has itself, lines it borrows from Saiksistt, and a character
/// that neither font has.
fn build_fallback_demo() -> GridCanvas {
    let mut grid = GridCanvas::new(FALLBACK_COLUMNS, FALLBACK_ROWS, Cell::default());
    label(&mut grid, 0, 0, "Test 12x12 sheet: CP437 glyphs from the sheet,");
    label(&mut grid, 0, 1, "the rest from Saiksistt");
    draw_sheet_crossing(&mut grid);
    draw_borrowed_heavy_box(&mut grid);
    draw_fallback_custom_joins(&mut grid);
    draw_rounded_box(&mut grid);
    draw_fallback_bars(&mut grid);
    draw_missing_character(&mut grid);
    grid
}

fn label(grid: &mut GridCanvas, x: u32, y: u32, text: &str) {
    grid.write_text(x, y, text, Color::WHITE, Color::BLACK);
}

/// Single box with a double line across and down: every glyph is in the sheet itself.
fn draw_sheet_crossing(grid: &mut GridCanvas) {
    label(grid, 0, FALLBACK_BOX_ROW - 1, "Single and double");
    let frame = CellRectangle::new(0, FALLBACK_BOX_ROW, 16, FALLBACK_BOX_HEIGHT);
    grid.draw_box(frame, LineStyle::Single, BOX_FOREGROUND, Color::BLACK);
    grid.draw_horizontal_line(
        frame.x,
        frame.y + 3,
        frame.width,
        LineStyle::Double,
        BOX_FOREGROUND,
        Color::BLACK,
    );
    grid.draw_vertical_line(
        frame.x + 7,
        frame.y,
        frame.height,
        LineStyle::Double,
        BOX_FOREGROUND,
        Color::BLACK,
    );
}

/// Heavy lines are not in code page 437, so every glyph here comes from Saiksistt.
fn draw_borrowed_heavy_box(grid: &mut GridCanvas) {
    label(grid, 18, FALLBACK_BOX_ROW - 1, "Heavy, borrowed");
    let frame = CellRectangle::new(18, FALLBACK_BOX_ROW, 14, FALLBACK_BOX_HEIGHT);
    grid.draw_box(frame, LineStyle::Heavy, BOX_FOREGROUND, Color::BLACK);
}

/// A double box split by heavy and single lines, like the drawing demo's custom joins.
fn draw_fallback_custom_joins(grid: &mut GridCanvas) {
    label(grid, 34, FALLBACK_BOX_ROW - 1, "Custom joins");
    let frame = CellRectangle::new(34, FALLBACK_BOX_ROW, 14, FALLBACK_BOX_HEIGHT);
    grid.draw_box(frame, LineStyle::Double, BOX_FOREGROUND, Color::BLACK);
    grid.draw_horizontal_line(
        frame.x,
        frame.y + 3,
        frame.width,
        LineStyle::Heavy,
        BOX_FOREGROUND,
        Color::BLACK,
    );
    let vertical_lines = [(frame.x + 4, LineStyle::Single), (frame.x + 9, LineStyle::Heavy)];
    for (x, style) in vertical_lines {
        grid.draw_vertical_line(x, frame.y, frame.height, style, BOX_FOREGROUND, Color::BLACK);
    }
}

fn draw_rounded_box(grid: &mut GridCanvas) {
    label(grid, 0, FALLBACK_SECOND_ROW - 1, "Rounded corners");
    let frame = CellRectangle::new(0, FALLBACK_SECOND_ROW, 14, FALLBACK_BOX_HEIGHT);
    grid.draw_box(frame, LineStyle::Rounded, BOX_FOREGROUND, Color::BLACK);
}

fn draw_fallback_bars(grid: &mut GridCanvas) {
    label(grid, 16, FALLBACK_SECOND_ROW - 1, "Eighth-block bars");
    let bars = [
        (CellRectangle::new(16, FALLBACK_SECOND_ROW, 20, 1), BarDirection::LeftToRight, 0.55),
        (CellRectangle::new(16, FALLBACK_SECOND_ROW + 1, 20, 1), BarDirection::RightToLeft, 0.3),
    ];
    for (rectangle, direction, fill) in bars {
        grid.draw_bar(rectangle, direction, fill, BAR_FILLED, BAR_EMPTY);
    }
}

/// Neither font has this character, so it shows the layout's fallback glyph.
fn draw_missing_character(grid: &mut GridCanvas) {
    label(grid, 0, FALLBACK_ROWS - 1, "In neither font, drawn as the fallback:");
    grid.set(
        41,
        FALLBACK_ROWS - 1,
        Cell::new(FALLBACK_MISSING_CHARACTER, Color::WHITE, Color::BLACK),
    );
}

/// A labeled shape: the label sits at (`label_x`, `label_y`) and the shape is drawn in `color`.
struct ShapeExample {
    label: &'static str,
    label_x: u32,
    label_y: u32,
    shape: CenteredShape,
    fill: ShapeFill,
    color: Color,
}

fn build_shapes_demo(cell_aspect: f32) -> GridCanvas {
    let mut grid = GridCanvas::new(SHAPES_COLUMNS, SHAPES_ROWS, Cell::default());
    grid.write_text(0, 0, "Shapes demo", Color::WHITE, Color::BLACK);
    for example in shape_examples(cell_aspect) {
        draw_shape_example(&mut grid, &example);
    }
    grid
}

/// The upper pair shows the same circle with and without the font's aspect, and the lower row
/// shows the three measures at the font's aspect.
fn shape_examples(corrected_aspect: f32) -> [ShapeExample; 5] {
    let large = |center_x, measure| {
        CenteredShape::new(
            UVec2::new(center_x, SHAPES_LOWER_CENTER_ROW),
            SHAPE_RADIUS_LARGE,
            corrected_aspect,
            measure,
        )
    };
    [
        ShapeExample {
            label: "Aspect 1",
            label_x: 0,
            label_y: SHAPES_UPPER_LABEL_ROW,
            shape: CenteredShape::circle(
                UVec2::new(2, SHAPES_UPPER_CENTER_ROW),
                SHAPE_RADIUS_SMALL,
                SHAPE_ROUND_CELL_ASPECT,
            ),
            fill: ShapeFill::Filled,
            color: SHAPES_CIRCLE_COLOR,
        },
        ShapeExample {
            label: "Corrected",
            label_x: 12,
            label_y: SHAPES_UPPER_LABEL_ROW,
            shape: CenteredShape::circle(
                UVec2::new(16, SHAPES_UPPER_CENTER_ROW),
                SHAPE_RADIUS_SMALL,
                corrected_aspect,
            ),
            fill: ShapeFill::Filled,
            color: SHAPES_CORRECTED_COLOR,
        },
        ShapeExample {
            label: "Diamond",
            label_x: 0,
            label_y: SHAPES_LOWER_LABEL_ROW,
            shape: large(4, DistanceMeasure::Manhattan),
            fill: ShapeFill::Filled,
            color: SHAPES_DIAMOND_COLOR,
        },
        ShapeExample {
            label: "Square",
            label_x: 10,
            label_y: SHAPES_LOWER_LABEL_ROW,
            shape: large(14, DistanceMeasure::Chebyshev),
            fill: ShapeFill::Filled,
            color: SHAPES_SQUARE_COLOR,
        },
        ShapeExample {
            label: "Outline",
            label_x: 20,
            label_y: SHAPES_LOWER_LABEL_ROW,
            shape: large(24, DistanceMeasure::Euclidean),
            fill: ShapeFill::Outlined,
            color: SHAPES_OUTLINE_COLOR,
        },
    ]
}

fn draw_shape_example(grid: &mut GridCanvas, example: &ShapeExample) {
    grid.write_text(
        example.label_x,
        example.label_y,
        example.label,
        Color::WHITE,
        Color::BLACK,
    );
    grid.draw_shape(
        example.shape,
        example.fill,
        Cell::new(SHAPE_GLYPH, example.color, Color::BLACK),
    );
}

/// Lines from `center` to every endpoint of [`LINES_FAN_OFFSETS`], then a marker on the center.
fn draw_line_fan(grid: &mut GridCanvas, center: UVec2, steps: LineSteps, color: Color) {
    let line_cell = Cell::new('*', color, Color::BLACK);
    for offset in LINES_FAN_OFFSETS {
        let endpoint = (center.as_ivec2() + offset).as_uvec2();
        grid.draw_line(center, endpoint, steps, line_cell);
    }
    grid.set(
        center.x,
        center.y,
        Cell::new('@', LINES_CENTER_COLOR, Color::BLACK),
    );
}

/// Two marked cells and their distance under every [`DistanceMeasure`].
fn draw_distances_panel(grid: &mut GridCanvas) {
    grid.write_text(
        DISTANCE_TEXT_COLUMN,
        1,
        "Distances",
        Color::WHITE,
        Color::BLACK,
    );
    let path_cell = Cell::new('.', LINES_MARKER_COLOR, Color::BLACK);
    for position in line_cells(DISTANCE_MARKER_A, DISTANCE_MARKER_B, LineSteps::SidesOnly) {
        grid.set(position.x, position.y, path_cell);
    }
    for (marker, glyph) in [(DISTANCE_MARKER_A, 'A'), (DISTANCE_MARKER_B, 'B')] {
        grid.set(
            marker.x,
            marker.y,
            Cell::new(glyph, LINES_MARKER_COLOR, Color::BLACK),
        );
    }
    let measures = [
        ("Euclidean", DistanceMeasure::Euclidean, 2),
        ("Manhattan", DistanceMeasure::Manhattan, 0),
        ("Chebyshev", DistanceMeasure::Chebyshev, 0),
    ];
    for (row, (name, measure, decimals)) in (DISTANCE_TEXT_FIRST_ROW..).zip(measures) {
        let value = measure.between(DISTANCE_MARKER_A, DISTANCE_MARKER_B);
        grid.write_text(
            DISTANCE_TEXT_COLUMN,
            row,
            &format!("{name} {value:.decimals$}"),
            Color::WHITE,
            Color::BLACK,
        );
    }
}

/// One bar per direction, in the free area right of the style boxes and the crossings.
fn draw_bars(grid: &mut GridCanvas) {
    grid.write_text(36, 7, "Eighth-block bars", Color::WHITE, Color::BLACK);
    let bars = [
        (
            CellRectangle::new(36, 8, 12, 1),
            BarDirection::LeftToRight,
            0.3,
            (49, 8, "Left to right 0.3"),
        ),
        (
            CellRectangle::new(36, 9, 12, 1),
            BarDirection::RightToLeft,
            0.62,
            (49, 9, "Right to left 0.62"),
        ),
        (
            CellRectangle::new(36, 15, 1, 6),
            BarDirection::BottomToTop,
            0.45,
            (38, 15, "Bottom up 0.45"),
        ),
        (
            CellRectangle::new(53, 15, 1, 6),
            BarDirection::TopToBottom,
            0.8,
            (55, 15, "Top down 0.8"),
        ),
    ];
    for (rectangle, direction, fill, (label_x, label_y, label)) in bars {
        grid.draw_bar(rectangle, direction, fill, BAR_FILLED, BAR_EMPTY);
        grid.write_text(label_x, label_y, label, Color::WHITE, Color::BLACK);
    }
}

fn draw_fill_and_dim_examples(grid: &mut GridCanvas) {
    grid.write_text(0, 1, "Filled rectangle", Color::WHITE, Color::BLACK);
    grid.fill_rectangle(
        CellRectangle::new(0, 2, 16, 3),
        Cell::new('▒', FILL_FOREGROUND, FILL_BACKGROUND),
    );
    grid.write_text(18, 1, "Dimmed area", Color::WHITE, Color::BLACK);
    grid.fill_rectangle(
        CellRectangle::new(18, 2, 17, 3),
        Cell::new(' ', Color::WHITE, DIM_BACKGROUND),
    );
    grid.write_text(18, 3, "Bright and dimmed", Color::WHITE, DIM_BACKGROUND);
    grid.dim_rectangle(CellRectangle::new(25, 2, 10, 3), 0.6);
}

fn draw_divider_boxes(grid: &mut GridCanvas) {
    grid.write_text(36, 1, "Box with divider", Color::WHITE, Color::BLACK);
    let single = CellRectangle::new(36, 2, 20, 5);
    grid.draw_box(single, LineStyle::Single, BOX_FOREGROUND, Color::BLACK);
    grid.draw_horizontal_line(
        single.x,
        single.y + 2,
        single.width,
        LineStyle::Single,
        BOX_FOREGROUND,
        Color::BLACK,
    );
    grid.write_text(58, 1, "Mixed joins", Color::WHITE, Color::BLACK);
    let double = CellRectangle::new(58, 2, 11, 5);
    grid.draw_box(double, LineStyle::Double, BOX_FOREGROUND, Color::BLACK);
    grid.draw_horizontal_line(
        double.x,
        double.y + 2,
        double.width,
        LineStyle::Single,
        BOX_FOREGROUND,
        Color::BLACK,
    );
}

fn draw_style_boxes(grid: &mut GridCanvas) {
    grid.write_text(0, 6, "One box per LineStyle:", Color::WHITE, Color::BLACK);
    let styles = [
        ("Single", LineStyle::Single),
        ("Double", LineStyle::Double),
        ("Heavy", LineStyle::Heavy),
        ("Rounded", LineStyle::Rounded),
    ];
    for (column, (name, style)) in (0u32..).step_by(9).zip(styles) {
        grid.draw_box(
            CellRectangle::new(column, 7, 8, 4),
            style,
            BOX_FOREGROUND,
            Color::BLACK,
        );
        grid.write_text(column, 11, name, Color::WHITE, Color::BLACK);
    }
}

fn draw_crossings(grid: &mut GridCanvas) {
    grid.write_text(
        0,
        12,
        "Crossings: Single, Double, and Heavy lines",
        Color::WHITE,
        Color::BLACK,
    );
    grid.write_text(
        0,
        13,
        "rows: horizontal line, columns: vertical line",
        Color::WHITE,
        Color::BLACK,
    );
    let styles = [LineStyle::Single, LineStyle::Double, LineStyle::Heavy];
    for (top, horizontal) in (14u32..).step_by(3).zip(styles) {
        for (left, vertical) in (0u32..).step_by(8).zip(styles) {
            grid.draw_horizontal_line(left, top + 1, 5, horizontal, BOX_FOREGROUND, Color::BLACK);
            grid.draw_vertical_line(left + 2, top, 3, vertical, BOX_FOREGROUND, Color::BLACK);
        }
    }
}

/// A double box split by heavy lines, so heavy meets double at four tees that only the fonts'
/// custom junction glyphs can draw.
fn draw_custom_joins(grid: &mut GridCanvas) {
    grid.write_text(23, 14, "Custom joins", Color::WHITE, Color::BLACK);
    let frame = CellRectangle::new(23, 15, 12, 7);
    grid.draw_box(frame, LineStyle::Double, BOX_FOREGROUND, Color::BLACK);
    grid.draw_horizontal_line(
        frame.x,
        frame.y + 3,
        frame.width,
        LineStyle::Heavy,
        BOX_FOREGROUND,
        Color::BLACK,
    );
    let vertical_lines = [(frame.x + 4, LineStyle::Single), (frame.x + 8, LineStyle::Heavy)];
    for (x, style) in vertical_lines {
        grid.draw_vertical_line(x, frame.y, frame.height, style, BOX_FOREGROUND, Color::BLACK);
    }
}

/// Two rows of colored cells: tinted blocks, and letters on colored backgrounds.
fn draw_box_swatches(grid: &mut GridCanvas) -> Result<(), DemoError> {
    let swatch_columns = 2..BOX_COLUMNS - 2;
    let swatch_count = swatch_columns.len() as f32;
    for (index, x) in swatch_columns.enumerate() {
        let hue = Color::hsl(index as f32 / swatch_count * 360.0, 0.9, 0.55);
        put_cell(grid, x, 5, Cell::new('█', hue, BOX_BACKGROUND))?;
        let letter = char::from(b'A' + (index % 26) as u8);
        put_cell(grid, x, 6, Cell::new(letter, Color::BLACK, hue))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_font_cycles_through_all_saiksistt_fonts() {
        let fonts = GridFont::SAIKSISTT_ALL;
        let mut font = fonts[0].clone();
        for expected in fonts.iter().cycle().skip(1).take(fonts.len()) {
            font = next_saiksistt_font(&font);
            assert_eq!(&font, expected);
        }
    }

    #[test]
    fn unknown_font_restarts_the_cycle() {
        let font = GridFont::named("somewhere-else");
        assert_eq!(next_saiksistt_font(&font), GridFont::SAIKSISTT_8X8);
    }
}
