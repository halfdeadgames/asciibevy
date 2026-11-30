//! A box whose font Tab cycles through the Saiksistt fonts.

use bevy::{
    ecs::{reflect::ReflectComponent, schedule::SystemCondition as _},
    input::common_conditions::input_just_pressed,
    prelude::*,
};
use bevy_save_state::{SaveStateAppExt, Saved};

use crate::{
    demo::{
        BOX_FOREGROUND, DemoError, DemoScene, DemoScreen, DemoScreenContent, SCENE_TOP_LEFT,
        put_cell,
    },
    terminal::{
        Cell, CellPaint, CellRectangle, DrawTarget, GridCanvas, GridFont, LineStyle, TerminalGrid,
    },
};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::FontCycle);
const BOX_COLUMNS: u32 = 20;
const BOX_ROWS: u32 = 10;
const BOX_BACKGROUND: Color = Color::srgb(0.05, 0.1, 0.15);

/// Marks the grid whose font Tab cycles.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
pub struct FontCycleGrid;

/// Registers the font cycle scene.
pub fn register(app: &mut App) {
    app.register_saved_component::<FontCycleGrid>()
        .add_systems(OnEnter(SCREEN), spawn_font_box)
        .add_systems(
            Update,
            cycle_box_font.run_if(in_state(SCREEN).and_then(input_just_pressed(KeyCode::Tab))),
        );
}

fn spawn_font_box(mut commands: Commands) -> Result {
    let canvas = build_box_grid()?;
    commands.spawn((
        Name::new("Font box"),
        TerminalGrid::from(canvas),
        GridFont::SAIKSISTT_16X16,
        Transform::from_translation(SCENE_TOP_LEFT),
        DemoScreenContent,
        Saved,
        FontCycleGrid,
    ));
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

fn build_box_grid() -> Result<GridCanvas, DemoError> {
    let mut grid = GridCanvas::new(
        BOX_COLUMNS,
        BOX_ROWS,
        Cell::new(' ', BOX_FOREGROUND, BOX_BACKGROUND),
    );
    grid.draw_box(
        CellRectangle::new(0, 0, BOX_COLUMNS, BOX_ROWS),
        LineStyle::Single,
        CellPaint::new(BOX_FOREGROUND, BOX_BACKGROUND),
    );
    let body_paint = CellPaint::new(BOX_FOREGROUND, BOX_BACKGROUND);
    grid.write_text(
        IVec2::new(2, 0),
        " Font cycle ",
        CellPaint::new(Color::WHITE, BOX_BACKGROUND),
    );
    grid.write_text(IVec2::new(2, 2), "Press Tab to", body_paint);
    grid.write_text(IVec2::new(2, 3), "change the font", body_paint);
    draw_box_swatches(&mut grid)?;
    Ok(grid)
}

/// Two rows of colored cells: tinted blocks, and letters on colored backgrounds.
fn draw_box_swatches(grid: &mut GridCanvas) -> Result<(), DemoError> {
    let swatch_columns = 2..BOX_COLUMNS.cast_signed() - 2;
    let swatch_count = swatch_columns.len() as f32;
    for (index, x) in swatch_columns.enumerate() {
        let hue = Color::hsl(index as f32 / swatch_count * 360.0, 0.9, 0.55);
        put_cell(grid, IVec2::new(x, 5), Cell::new('█', hue, BOX_BACKGROUND))?;
        let letter = char::from(b'A' + (index % 26) as u8);
        put_cell(grid, IVec2::new(x, 6), Cell::new(letter, Color::BLACK, hue))?;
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
