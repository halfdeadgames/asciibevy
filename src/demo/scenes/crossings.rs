//! Crosses and tees for every ordered pair of Single, Double, and Heavy lines.

use bevy::prelude::*;
use bevy_save_state::Saved;

use super::{JUNCTION_STYLES, draw_scene_horizontal_line, draw_scene_vertical_line};
use crate::{
    demo::{DRAWING_FONT, DemoScene, DemoScreen, DemoScreenContent, SCENE_TOP_LEFT},
    terminal::{Cell, GlyphFonts, GridCanvas, GridStack, LineStyle, TerminalGrid, TextOverlay},
};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::Crossings);
const SAMPLE_WIDTH: u32 = 5;
const SAMPLE_HEIGHT: u32 = 3;
const SAMPLE_COLUMN_PITCH: i32 = 6;
const SAMPLE_ROW_PITCH: i32 = 4;
// Room for the longest row label, "Heavy across, double down" (13 drawing columns).
const FIRST_SAMPLE_COLUMN: i32 = 14;
const HEADER_ROW: i32 = 2;
const FIRST_SAMPLE_ROW: i32 = 3;
const COLUMNS: u32 = (FIRST_SAMPLE_COLUMN + 5 * SAMPLE_COLUMN_PITCH).cast_unsigned();
const ROWS: u32 = (FIRST_SAMPLE_ROW + 8 * SAMPLE_ROW_PITCH).cast_unsigned() + SAMPLE_HEIGHT;
const TITLE: &str = "Crossings and tees: every pair of Single, Double, and Heavy";

/// One way two lines meet.
#[derive(Clone, Copy)]
enum Junction {
    Cross,
    TeeDown,
    TeeUp,
    TeeRight,
    TeeLeft,
}

impl Junction {
    const ALL: [Self; 5] = [
        Self::Cross,
        Self::TeeDown,
        Self::TeeUp,
        Self::TeeRight,
        Self::TeeLeft,
    ];

    const fn header(self) -> &'static str {
        match self {
            Self::Cross => "Cross",
            Self::TeeDown => "Tee down",
            Self::TeeUp => "Tee up",
            Self::TeeRight => "Tee right",
            Self::TeeLeft => "Tee left",
        }
    }

    /// Draws the through line first so the stub's end finds a glyph to join.
    fn draw(
        self,
        grid: &mut GridCanvas,
        left: i32,
        top: i32,
        horizontal: LineStyle,
        vertical: LineStyle,
    ) {
        let middle_column = left + (SAMPLE_WIDTH / 2).cast_signed();
        let middle_row = top + (SAMPLE_HEIGHT / 2).cast_signed();
        let draw_through_horizontal = |grid: &mut GridCanvas| {
            draw_scene_horizontal_line(
                grid,
                IVec2::new(left, middle_row),
                SAMPLE_WIDTH,
                horizontal,
            );
        };
        let draw_through_vertical = |grid: &mut GridCanvas| {
            draw_scene_vertical_line(
                grid,
                IVec2::new(middle_column, top),
                SAMPLE_HEIGHT,
                vertical,
            );
        };
        match self {
            Self::Cross => {
                draw_through_horizontal(grid);
                draw_through_vertical(grid);
            }
            Self::TeeDown => {
                draw_through_horizontal(grid);
                draw_scene_vertical_line(grid, IVec2::new(middle_column, middle_row), 2, vertical);
            }
            Self::TeeUp => {
                draw_through_horizontal(grid);
                draw_scene_vertical_line(grid, IVec2::new(middle_column, top), 2, vertical);
            }
            Self::TeeRight => {
                draw_through_vertical(grid);
                draw_scene_horizontal_line(
                    grid,
                    IVec2::new(middle_column, middle_row),
                    3,
                    horizontal,
                );
            }
            Self::TeeLeft => {
                draw_through_vertical(grid);
                draw_scene_horizontal_line(grid, IVec2::new(left, middle_row), 3, horizontal);
            }
        }
    }
}

/// Registers the crossings scene.
pub fn register(app: &mut App) {
    app.add_systems(OnEnter(SCREEN), spawn_crossings);
}

fn spawn_crossings(mut commands: Commands, fonts: Res<GlyphFonts>) -> Result {
    let mut text = TextOverlay::new(&fonts, &DRAWING_FONT, COLUMNS, ROWS)?;
    let drawing = build_crossings(&mut text);
    commands.spawn((
        Name::new("Crossings stack"),
        GridStack,
        Transform::from_translation(SCENE_TOP_LEFT),
        DemoScreenContent,
        Saved,
        children![
            (
                Name::new("Crossings"),
                TerminalGrid::from(drawing),
                DRAWING_FONT
            ),
            (Name::new("Crossings text"), text.into_layer()),
        ],
    ));
    Ok(())
}

fn build_crossings(text: &mut TextOverlay) -> GridCanvas {
    let mut grid = GridCanvas::new(COLUMNS, ROWS, Cell::default());
    text.label(IVec2::ZERO, TITLE);
    draw_headers(text);
    let pairs = JUNCTION_STYLES.into_iter().flat_map(|horizontal| {
        JUNCTION_STYLES
            .into_iter()
            .map(move |vertical| (horizontal, vertical))
    });
    for (row_index, ((horizontal_name, horizontal), (vertical_name, vertical))) in
        (0i32..).zip(pairs)
    {
        let top = FIRST_SAMPLE_ROW + row_index * SAMPLE_ROW_PITCH;
        let row_label = format!(
            "{horizontal_name} across, {} down",
            vertical_name.to_lowercase()
        );
        text.label(IVec2::new(0, top + 1), &row_label);
        draw_row(&mut grid, top, horizontal, vertical);
    }
    grid
}

fn draw_headers(text: &mut TextOverlay) {
    for (column, junction) in sample_columns().zip(Junction::ALL) {
        text.label(IVec2::new(column, HEADER_ROW), junction.header());
    }
}

fn draw_row(grid: &mut GridCanvas, top: i32, horizontal: LineStyle, vertical: LineStyle) {
    for (left, junction) in sample_columns().zip(Junction::ALL) {
        junction.draw(grid, left, top, horizontal, vertical);
    }
}

fn sample_columns() -> impl Iterator<Item = i32> {
    (0i32..).map(|index| FIRST_SAMPLE_COLUMN + index * SAMPLE_COLUMN_PITCH)
}
