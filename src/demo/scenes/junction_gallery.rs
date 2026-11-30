//! Every combination of light, double, and heavy arms meeting in one cell.

use std::num::TryFromIntError;

use bevy::prelude::*;
use bevy_save_state::Saved;

use crate::{
    demo::{
        BOX_FOREGROUND, DRAWING_FONT, DemoScene, DemoScreen, DemoScreenContent, SCENE_TOP_LEFT,
    },
    terminal::{
        Cell, CellPaint, DrawTarget, GlyphFonts, GridCanvas, GridStack, LineStyle, TerminalGrid,
        TextOverlay,
    },
};

const STANDARD_SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::StandardJunctions);
const CUSTOM_SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::CustomJunctions);
const SAMPLE_SIZE: u32 = 3;
const SAMPLE_PITCH: u32 = 4;
const SAMPLES_PER_ROW: u32 = 19;
const COLUMNS: u32 = (SAMPLES_PER_ROW - 1) * SAMPLE_PITCH + SAMPLE_SIZE;
const STANDARD_LABEL: &str = "Standard Unicode junctions";
const CUSTOM_LABEL: &str = "Custom private-use junctions (U+F0000 and up)";
const CUSTOM_COLOR: Color = Color::srgb(1.0, 0.7, 0.3);
const CUSTOM_GLYPH_FIRST: u32 = 0xF_0000;
const CUSTOM_GLYPH_LAST: u32 = 0xF_00FF;
/// Combinations of four arms with four weights each.
const COMBINATION_COUNT: u32 = 256;

#[derive(Clone, Copy)]
enum Direction {
    Up,
    Down,
    Left,
    Right,
}

impl Direction {
    /// A light half-line pointing this way, to give the center cell a glyph to join.
    const fn light_half_line(self) -> char {
        match self {
            Self::Up => '╵',
            Self::Down => '╷',
            Self::Left => '╴',
            Self::Right => '╶',
        }
    }
}

/// The weight of each of the four arms: `None` is empty.
#[derive(Clone, Copy)]
struct Sample {
    up: Option<LineStyle>,
    down: Option<LineStyle>,
    left: Option<LineStyle>,
    right: Option<LineStyle>,
}

impl Sample {
    /// The sample whose custom code point is `U+F0000 + code_offset`.
    fn from_code_offset(code_offset: u32) -> Self {
        Self {
            up: style_of_digit(code_offset / 64),
            down: style_of_digit(code_offset / 16),
            left: style_of_digit(code_offset / 4),
            right: style_of_digit(code_offset),
        }
    }

    fn present_arms(self) -> Vec<(Direction, LineStyle)> {
        [
            (Direction::Up, self.up),
            (Direction::Down, self.down),
            (Direction::Left, self.left),
            (Direction::Right, self.right),
        ]
        .into_iter()
        .filter_map(|(direction, style)| style.map(|style| (direction, style)))
        .collect()
    }

    /// Draws the sample into the 3 by 3 cells whose top-left cell is `corner`.
    ///
    /// A line that ends on a blank cell draws a full line there, so the center first gets a light
    /// half-line of one arm. The other arms join it, and that arm is drawn last, so no step holds
    /// a lone double arm, which has no glyph.
    fn draw(self, grid: &mut GridCanvas, corner: IVec2, foreground: Color) {
        let mut arms = self.present_arms();
        let Some(&(seed_direction, _)) = arms.first() else {
            return;
        };
        arms.rotate_left(1);
        grid.set(
            corner + IVec2::ONE,
            Cell::new(seed_direction.light_half_line(), foreground, Color::BLACK),
        );
        for (direction, style) in arms {
            draw_arm(grid, corner, direction, style, foreground);
        }
    }

    fn center_glyph(self) -> Option<char> {
        let mut scratch = GridCanvas::new(SAMPLE_SIZE, SAMPLE_SIZE, Cell::default());
        self.draw(&mut scratch, IVec2::ZERO, BOX_FOREGROUND);
        scratch.get(IVec2::new(1, 1)).map(|cell| cell.glyph)
    }

    fn is_custom(&self) -> bool {
        self.center_glyph().is_some_and(|glyph| {
            (CUSTOM_GLYPH_FIRST..=CUSTOM_GLYPH_LAST).contains(&u32::from(glyph))
        })
    }
}

fn style_of_digit(digit: u32) -> Option<LineStyle> {
    match digit % 4 {
        0 => None,
        1 => Some(LineStyle::Single),
        2 => Some(LineStyle::Double),
        _ => Some(LineStyle::Heavy),
    }
}

fn draw_arm(
    grid: &mut GridCanvas,
    corner: IVec2,
    direction: Direction,
    style: LineStyle,
    foreground: Color,
) {
    let (left, top) = (corner.x, corner.y);
    let (x, y) = (left + 1, top + 1);
    let paint = CellPaint::new(foreground, Color::BLACK);
    match direction {
        Direction::Up => grid.draw_vertical_line(IVec2::new(x, top), 2, style, paint),
        Direction::Down => grid.draw_vertical_line(IVec2::new(x, y), 2, style, paint),
        Direction::Left => grid.draw_horizontal_line(IVec2::new(left, y), 2, style, paint),
        Direction::Right => grid.draw_horizontal_line(IVec2::new(x, y), 2, style, paint),
    }
}

/// One labeled block of samples, shown as one scene.
struct Section {
    title: &'static str,
    samples: Vec<Sample>,
    foreground: Color,
}

impl Section {
    fn band_count(&self) -> Result<u32, TryFromIntError> {
        Ok(u32::try_from(self.samples.len())?.div_ceil(SAMPLES_PER_ROW))
    }

    /// The label row plus every band of samples, each band with a blank row below except the
    /// last.
    fn row_count(&self) -> Result<u32, TryFromIntError> {
        Ok(self.band_count()? * SAMPLE_PITCH)
    }

    fn draw(&self, grid: &mut GridCanvas, text: &mut TextOverlay) {
        text.label(IVec2::ZERO, self.title);
        let (per_row, pitch) = (SAMPLES_PER_ROW.cast_signed(), SAMPLE_PITCH.cast_signed());
        for (index, sample) in (0i32..).zip(&self.samples) {
            let corner = IVec2::new(index % per_row * pitch, 1 + index / per_row * pitch);
            sample.draw(grid, corner, self.foreground);
        }
    }
}

/// The standard and custom sections, each ordered by code point formula value.
fn sections() -> [Section; 2] {
    let (custom, standard): (Vec<Sample>, Vec<Sample>) = (1..COMBINATION_COUNT)
        .map(Sample::from_code_offset)
        .partition(Sample::is_custom);
    [
        Section {
            title: STANDARD_LABEL,
            samples: standard,
            foreground: BOX_FOREGROUND,
        },
        Section {
            title: CUSTOM_LABEL,
            samples: custom,
            foreground: CUSTOM_COLOR,
        },
    ]
}

fn standard_section() -> Section {
    let [standard, _] = sections();
    standard
}

fn custom_section() -> Section {
    let [_, custom] = sections();
    custom
}

/// Registers the standard and custom junction scenes.
pub fn register(app: &mut App) {
    app.add_systems(OnEnter(STANDARD_SCREEN), spawn_standard_junctions)
        .add_systems(OnEnter(CUSTOM_SCREEN), spawn_custom_junctions);
}

fn spawn_standard_junctions(commands: Commands, fonts: Res<GlyphFonts>) -> Result {
    spawn_section(commands, &fonts, "Standard junctions", &standard_section())
}

fn spawn_custom_junctions(commands: Commands, fonts: Res<GlyphFonts>) -> Result {
    spawn_section(commands, &fonts, "Custom junctions", &custom_section())
}

fn spawn_section(
    mut commands: Commands,
    fonts: &GlyphFonts,
    name: &'static str,
    section: &Section,
) -> Result {
    let mut text = TextOverlay::new(fonts, &DRAWING_FONT, COLUMNS, section.row_count()?)?;
    let drawing = build_section(section, &mut text)?;
    commands.spawn((
        Name::new(format!("{name} stack")),
        GridStack,
        Transform::from_translation(SCENE_TOP_LEFT),
        DemoScreenContent,
        Saved,
        children![
            (Name::new(name), TerminalGrid::from(drawing), DRAWING_FONT),
            (Name::new(format!("{name} text")), text.into_layer()),
        ],
    ));
    Ok(())
}

fn build_section(section: &Section, text: &mut TextOverlay) -> Result<GridCanvas, TryFromIntError> {
    let mut grid = GridCanvas::new(COLUMNS, section.row_count()?, Cell::default());
    section.draw(&mut grid, text);
    Ok(grid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::GridFont;

    #[test]
    fn gallery_has_255_samples_and_142_custom_ones() {
        let [standard, custom] = sections();
        assert_eq!(standard.samples.len(), 113);
        assert_eq!(custom.samples.len(), 142);
        assert_eq!(standard.samples.len() + custom.samples.len(), 255);
    }

    #[test]
    fn every_scene_fits_the_space_limits() {
        for section in sections() {
            let rows = section.row_count().unwrap();
            let mut text = TextOverlay::from_text_font(GridFont::SAIKSISTT_8X16, 2, COLUMNS, rows);
            let grid = build_section(&section, &mut text).unwrap();
            assert!(grid.width() <= 79, "{} columns", grid.width());
            assert!(grid.height() <= 43, "{} rows", grid.height());
        }
    }
}
