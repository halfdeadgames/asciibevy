//! Every combination of light, double, and heavy arms meeting in one cell.

use std::num::TryFromIntError;

use bevy::prelude::*;

use crate::{
    demo::{BOX_FOREGROUND, DemoScene, DemoScreen, SCENE_TOP_LEFT, label, spawn_grid},
    terminal::{Cell, DrawTarget, GridCanvas, GridFont, LineStyle},
};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::JunctionGallery);
const SAMPLE_SIZE: u32 = 3;
const SAMPLE_PITCH: u32 = 4;
const SAMPLES_PER_ROW: u32 = 33;
const COLUMNS: u32 = (SAMPLES_PER_ROW - 1) * SAMPLE_PITCH + SAMPLE_SIZE;
const TITLE: &str = "Junction gallery: every way light, double, and heavy lines meet in one cell";
const STANDARD_LABEL: &str = "Standard Unicode junctions";
const CUSTOM_LABEL: &str = "Custom private-use junctions (U+F0000 and up)";
const CUSTOM_COLOR: Color = Color::srgb(1.0, 0.7, 0.3);
const CUSTOM_GLYPH_FIRST: u32 = 0xF_0000;
const CUSTOM_GLYPH_LAST: u32 = 0xF_00FF;
/// The title row and the blank row under it.
const TITLE_ROWS: u32 = 2;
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

    /// Draws the sample into the 3 by 3 cells at `left`, `top`.
    ///
    /// A line that ends on a blank cell draws a full line there, so the center first gets a light
    /// half-line of one arm. The other arms join it, and that arm is drawn last, so no step holds
    /// a lone double arm, which has no glyph.
    fn draw(self, grid: &mut GridCanvas, left: u32, top: u32, foreground: Color) {
        let mut arms = self.present_arms();
        let Some(&(seed_direction, _)) = arms.first() else {
            return;
        };
        arms.rotate_left(1);
        grid.set(
            left + 1,
            top + 1,
            Cell::new(seed_direction.light_half_line(), foreground, Color::BLACK),
        );
        for (direction, style) in arms {
            draw_arm(grid, left, top, direction, style, foreground);
        }
    }

    fn center_glyph(self) -> Option<char> {
        let mut scratch = GridCanvas::new(SAMPLE_SIZE, SAMPLE_SIZE, Cell::default());
        self.draw(&mut scratch, 0, 0, BOX_FOREGROUND);
        scratch.get(1, 1).map(|cell| cell.glyph)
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
    left: u32,
    top: u32,
    direction: Direction,
    style: LineStyle,
    foreground: Color,
) {
    let (x, y) = (left + 1, top + 1);
    match direction {
        Direction::Up => {
            grid.draw_vertical_line(x, top, 2, style, foreground, Color::BLACK);
        }
        Direction::Down => {
            grid.draw_vertical_line(x, y, 2, style, foreground, Color::BLACK);
        }
        Direction::Left => {
            grid.draw_horizontal_line(left, y, 2, style, foreground, Color::BLACK);
        }
        Direction::Right => {
            grid.draw_horizontal_line(x, y, 2, style, foreground, Color::BLACK);
        }
    }
}

/// One labeled block of samples.
struct Section {
    title: &'static str,
    samples: Vec<Sample>,
    foreground: Color,
}

impl Section {
    fn band_count(&self) -> Result<u32, TryFromIntError> {
        Ok(u32::try_from(self.samples.len())?.div_ceil(SAMPLES_PER_ROW))
    }

    /// The label row plus every band of samples, each band with a blank row below.
    fn row_count(&self) -> Result<u32, TryFromIntError> {
        Ok(1 + self.band_count()? * SAMPLE_PITCH)
    }

    /// Draws the section starting at `top` and returns the row after it.
    fn draw(&self, grid: &mut GridCanvas, top: u32) -> Result<u32, TryFromIntError> {
        label(grid, 0, top, self.title);
        for (index, sample) in (0u32..).zip(&self.samples) {
            let left = index % SAMPLES_PER_ROW * SAMPLE_PITCH;
            let sample_top = top + 1 + index / SAMPLES_PER_ROW * SAMPLE_PITCH;
            sample.draw(grid, left, sample_top, self.foreground);
        }
        Ok(top + self.row_count()?)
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

/// Registers the junction gallery scene.
pub fn register(app: &mut App) {
    app.add_systems(OnEnter(SCREEN), spawn_junction_gallery);
}

fn spawn_junction_gallery(mut commands: Commands) -> Result {
    spawn_grid(
        &mut commands,
        "Junction gallery",
        build_junction_gallery(&sections())?,
        GridFont::SAIKSISTT_8X16,
        SCENE_TOP_LEFT,
    );
    Ok(())
}

fn build_junction_gallery(sections: &[Section]) -> Result<GridCanvas, TryFromIntError> {
    let mut rows = TITLE_ROWS;
    for section in sections {
        rows += section.row_count()?;
    }
    // The last band's blank spacing row is not drawn.
    let mut grid = GridCanvas::new(COLUMNS, rows - 1, Cell::default());
    label(&mut grid, 0, 0, TITLE);
    let mut top = TITLE_ROWS;
    for section in sections {
        top = section.draw(&mut grid, top)?;
    }
    Ok(grid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gallery_has_255_samples_and_142_custom_ones() {
        let [standard, custom] = sections();
        assert_eq!(standard.samples.len() + custom.samples.len(), 255);
        assert_eq!(custom.samples.len(), 142);
    }

    #[test]
    fn gallery_fits_the_space_limits() {
        let grid = build_junction_gallery(&sections()).unwrap();
        assert!(grid.width() <= 134, "{} columns", grid.width());
        assert!(grid.height() <= 43, "{} rows", grid.height());
    }
}
