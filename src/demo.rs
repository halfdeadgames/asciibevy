//! Demo screen: a font test card, a font-cycling box, and the keys that change them.
//!
//! Space swaps the colors in the bottom-left panel of the test card, and Tab switches the font of
//! the box on the right.

use std::{fmt, ops::Range};

use bevy::{
    ecs::reflect::ReflectComponent, input::common_conditions::input_just_pressed, prelude::*,
};
use bevy_save_state::{SaveStateAppExt, Saved};

use crate::terminal::{
    Cell, GlyphFonts, GridCanvas, GridFont, GridWriter, TerminalGrid, TerminalSystems,
};

const CARD_FONT: GridFont = GridFont::Saiksistt8x16;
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

const PANEL_FG: Color = Color::srgb(1.0, 0.9, 0.2);
const PANEL_BG: Color = Color::srgb(0.1, 0.1, 0.4);
const BOX_FG: Color = Color::srgb(0.6, 0.9, 1.0);
const BOX_BG: Color = Color::srgb(0.05, 0.1, 0.15);

/// Marks the 80 by 25 test card grid.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
pub struct TestCardGrid;

/// Marks the grid whose font Tab cycles.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
pub struct FontCycleGrid;

/// Spawns the demo grids and handles their keys.
pub struct DemoPlugin;

impl Plugin for DemoPlugin {
    fn build(&self, app: &mut App) {
        app.register_saved_component::<TestCardGrid>()
            .register_saved_component::<FontCycleGrid>()
            .add_systems(Startup, spawn_demo_grids.after(TerminalSystems::LoadFonts))
            .add_systems(
                Update,
                (
                    swap_test_card_panel_colors.run_if(input_just_pressed(KeyCode::Space)),
                    cycle_box_font.run_if(input_just_pressed(KeyCode::Tab)),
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
            Self::FontNotLoaded(font) => write!(formatter, "font {font:?} is not loaded"),
            Self::CellOutsideGrid { x, y } => {
                write!(formatter, "cell {x},{y} is outside the grid")
            }
        }
    }
}

impl std::error::Error for DemoError {}

fn spawn_demo_grids(mut commands: Commands, glyph_fonts: Res<GlyphFonts>) -> Result {
    let card_font = glyph_fonts
        .get(CARD_FONT)
        .ok_or(DemoError::FontNotLoaded(CARD_FONT))?;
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
        GridFont::Saiksistt16x16,
        Transform::from_translation(BOX_TOP_LEFT),
        Visibility::default(),
        Saved,
    ));
    Ok(())
}

fn swap_test_card_panel_colors(mut grids: Query<GridWriter, With<TestCardGrid>>) -> Result {
    let mut grid = grids.single_mut()?;
    for y in SWAP_PANEL_ROWS {
        for x in SWAP_PANEL_COLUMNS {
            let cell = *grid.get(x, y).ok_or(DemoError::CellOutsideGrid { x, y })?;
            if !grid.set(x, y, Cell::new(cell.glyph, cell.bg, cell.fg)) {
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
    commands.entity(entity).insert(font.next());
    Ok(())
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
            put_cell(grid, x, y, Cell::new(' ', PANEL_FG, PANEL_BG))?;
        }
    }
    let first_row = SWAP_PANEL_ROWS.start;
    let lines = [
        "Press Space to swap the colors",
        "of this panel. Press it again",
        "to put them back.",
    ];
    for (row_offset, line) in (1u32..).zip(lines) {
        grid.write_text(1, first_row + row_offset, line, PANEL_FG, PANEL_BG);
    }
    Ok(())
}

fn build_box_grid() -> Result<GridCanvas, DemoError> {
    let mut grid = GridCanvas::new(BOX_COLUMNS, BOX_ROWS, Cell::new(' ', BOX_FG, BOX_BG));
    draw_box_border(&mut grid)?;
    grid.write_text(2, 0, " Font cycle ", Color::WHITE, BOX_BG);
    grid.write_text(2, 2, "Press Tab to", BOX_FG, BOX_BG);
    grid.write_text(2, 3, "change the font", BOX_FG, BOX_BG);
    draw_box_swatches(&mut grid)?;
    Ok(grid)
}

fn draw_box_border(grid: &mut GridCanvas) -> Result<(), DemoError> {
    let (last_x, last_y) = (BOX_COLUMNS - 1, BOX_ROWS - 1);
    for x in 1..last_x {
        put_cell(grid, x, 0, Cell::new('─', BOX_FG, BOX_BG))?;
        put_cell(grid, x, last_y, Cell::new('─', BOX_FG, BOX_BG))?;
    }
    for y in 1..last_y {
        put_cell(grid, 0, y, Cell::new('│', BOX_FG, BOX_BG))?;
        put_cell(grid, last_x, y, Cell::new('│', BOX_FG, BOX_BG))?;
    }
    for (x, y, corner) in [
        (0, 0, '┌'),
        (last_x, 0, '┐'),
        (0, last_y, '└'),
        (last_x, last_y, '┘'),
    ] {
        put_cell(grid, x, y, Cell::new(corner, BOX_FG, BOX_BG))?;
    }
    Ok(())
}

/// Two rows of colored cells: tinted blocks, and letters on colored backgrounds.
fn draw_box_swatches(grid: &mut GridCanvas) -> Result<(), DemoError> {
    let swatch_columns = 2..BOX_COLUMNS - 2;
    let swatch_count = swatch_columns.len() as f32;
    for (index, x) in swatch_columns.enumerate() {
        let hue = Color::hsl(index as f32 / swatch_count * 360.0, 0.9, 0.55);
        put_cell(grid, x, 5, Cell::new('█', hue, BOX_BG))?;
        let letter = char::from(b'A' + (index % 26) as u8);
        put_cell(grid, x, 6, Cell::new(letter, Color::BLACK, hue))?;
    }
    Ok(())
}
