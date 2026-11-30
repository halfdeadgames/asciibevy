//! The font test card: every glyph of the font, color bands, and a panel Space recolors.

use std::ops::Range;

use bevy::{
    ecs::{reflect::ReflectComponent, schedule::SystemCondition as _},
    input::common_conditions::input_just_pressed,
    prelude::*,
};
use bevy_save_state::{SaveStateAppExt, Saved};

use crate::{
    demo::{DemoError, DemoScene, DemoScreen, DemoScreenContent, SCENE_TOP_LEFT, label, put_cell},
    terminal::{
        Cell, CellPaint, GlyphFonts, GridCanvas, GridError, GridFont, GridWriter, TerminalGrid,
    },
};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::TestCard);
const CARD_FONT: GridFont = GridFont::SAIKSISTT_8X16;
const CARD_COLUMNS: u32 = 80;
const CARD_ROWS: u32 = 25;
const GLYPH_DUMP_FIRST_ROW: i32 = 2;
const HUE_BAND_ROWS: Range<i32> = 13..15;
const GRAY_BAND_ROW: i32 = 15;
const SWAP_PANEL_ROWS: Range<i32> = 20..25;
const SWAP_PANEL_COLUMNS: Range<i32> = 0..40;
const PANEL_FOREGROUND: Color = Color::srgb(1.0, 0.9, 0.2);
const PANEL_BACKGROUND: Color = Color::srgb(0.1, 0.1, 0.4);

/// Marks the 80 by 25 test card grid.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
pub struct TestCardGrid;

/// Registers the test card scene.
pub fn register(app: &mut App) {
    app.register_saved_component::<TestCardGrid>()
        .add_systems(OnEnter(SCREEN), spawn_test_card)
        .add_systems(
            Update,
            swap_panel_colors.run_if(in_state(SCREEN).and_then(input_just_pressed(KeyCode::Space))),
        );
}

fn spawn_test_card(mut commands: Commands, glyph_fonts: Res<GlyphFonts>) -> Result {
    let canvas = build_test_card(glyph_fonts.loaded(&CARD_FONT)?.slots())?;
    commands.spawn((
        Name::new("Test card"),
        TerminalGrid::from(canvas),
        CARD_FONT,
        Transform::from_translation(SCENE_TOP_LEFT),
        TestCardGrid,
        DemoScreenContent,
        Saved,
    ));
    Ok(())
}

fn swap_panel_colors(mut grids: Query<GridWriter, With<TestCardGrid>>) -> Result {
    let mut grid = grids.single_mut()?;
    for y in SWAP_PANEL_ROWS {
        for x in SWAP_PANEL_COLUMNS {
            let position = IVec2::new(x, y);
            let cell = *grid.get(position).ok_or_else(|| GridError::OutsideGrid {
                position,
                size: UVec2::new(grid.width(), grid.height()),
            })?;
            grid.set_checked(
                position,
                Cell::new(cell.glyph, cell.background, cell.foreground),
            )?;
        }
    }
    Ok(())
}

fn build_test_card(slots: &[Option<char>]) -> Result<GridCanvas, DemoError> {
    let mut grid = GridCanvas::new(CARD_COLUMNS, CARD_ROWS, Cell::default());
    label(
        &mut grid,
        IVec2::ZERO,
        "Saiksistt 8x16 test card: The quick brown fox jumps over the lazy dog.",
    );
    draw_glyph_dump(&mut grid, slots)?;
    draw_color_bands(&mut grid)?;
    draw_swap_panel(&mut grid)?;
    Ok(grid)
}

/// Draws every slot of the font in slot order, wrapping at the grid width.
fn draw_glyph_dump(grid: &mut GridCanvas, slots: &[Option<char>]) -> Result<(), DemoError> {
    let columns = CARD_COLUMNS.cast_signed();
    for (index, slot) in (0i32..).zip(slots) {
        let position = IVec2::new(index % columns, GLYPH_DUMP_FIRST_ROW + index / columns);
        let glyph = slot.unwrap_or(' ');
        put_cell(grid, position, Cell::new(glyph, Color::WHITE, Color::BLACK))?;
    }
    Ok(())
}

fn draw_color_bands(grid: &mut GridCanvas) -> Result<(), DemoError> {
    for x in 0..CARD_COLUMNS.cast_signed() {
        let progress = x as f32 / (CARD_COLUMNS - 1) as f32;
        for y in HUE_BAND_ROWS {
            let hue = Color::hsl(progress * 360.0, 1.0, 0.5);
            put_cell(grid, IVec2::new(x, y), Cell::new(' ', Color::BLACK, hue))?;
        }
        let gray = Color::srgb(progress, progress, progress);
        let contrast = Color::srgb(1.0 - progress, 1.0 - progress, 1.0 - progress);
        put_cell(
            grid,
            IVec2::new(x, GRAY_BAND_ROW),
            Cell::new('#', contrast, gray),
        )?;
    }
    Ok(())
}

fn draw_swap_panel(grid: &mut GridCanvas) -> Result<(), DemoError> {
    for y in SWAP_PANEL_ROWS {
        for x in SWAP_PANEL_COLUMNS {
            put_cell(
                grid,
                IVec2::new(x, y),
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
    for (row_offset, line) in (1i32..).zip(lines) {
        grid.write_text(
            IVec2::new(1, first_row + row_offset),
            line,
            CellPaint::new(PANEL_FOREGROUND, PANEL_BACKGROUND),
        );
    }
    Ok(())
}
