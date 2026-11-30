//! Glyph sheets with a color key: one converted to white so it can be tinted, one that keeps
//! its own colors. The words are in the standard 8x16 text font; only the samples use the test
//! sheets, whose 12 pixel rows do not line up with the text rows, so each label and sample is a
//! grid of its own. The grid API has no whole-number scale, so the samples stay at 1x.

use std::path::PathBuf;

use bevy::prelude::*;
use bevy_save_state::Saved;

use crate::{
    demo::{DemoScene, DemoScreen, DemoScreenContent, SCENE_TOP_LEFT, label},
    terminal::{
        Cell, GlyphSheetAppExt, GlyphSheetSource, GlyphTint, GridCanvas, GridFont, TerminalGrid,
    },
};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::ColorKeyedSheets);
const KEYED_FONT: GridFont = GridFont::named_static("test-12x12-keyed");
const KEYED_LAYOUT_FILE: &str = "fonts/test-12x12-keyed/test-12x12-keyed.ron";
const COLORS_FONT: GridFont = GridFont::named_static("test-12x12-colors");
const COLORS_LAYOUT_FILE: &str = "fonts/test-12x12-colors/test-12x12-colors.ron";
const TEXT_FONT: GridFont = GridFont::SAIKSISTT_8X16;
const SAMPLE_TEXT: &str = "Hello, World! 0123";
const LABEL_COLUMNS: u32 = 60;
const LABEL_HEIGHT: f32 = 16.0;
const SAMPLE_HEIGHT: f32 = 12.0;
const BLOCK_GAP: f32 = 8.0;
const KEYED_SAMPLE_COUNT: u32 = 5;
// Five rows of 12 pixels.
const KEYED_HEIGHT: f32 = 60.0;
const GRAY_BACKGROUND: Color = Color::srgb(0.5, 0.5, 0.5);
const FADE_FOREGROUND: Color = Color::srgba(1.0, 1.0, 1.0, 0.5);
const FADE_BACKGROUND: Color = Color::srgb(0.38, 0.38, 0.38);

/// One sample of the colors sheet: its label, grid names, and how its cells are colored.
struct ColorsSample {
    title: &'static str,
    label_name: &'static str,
    sample_name: &'static str,
    foreground: Color,
    background: Color,
    tint: GlyphTint,
}

const COLORS_SAMPLES: [ColorsSample; 4] = [
    ColorsSample {
        title: "Own colors, red foreground:",
        label_name: "Colors label red",
        sample_name: "Colors sample red",
        foreground: Color::srgb(1.0, 0.0, 0.0),
        background: GRAY_BACKGROUND,
        tint: GlyphTint::OwnColors,
    },
    ColorsSample {
        title: "Own colors, green foreground (looks the same):",
        label_name: "Colors label green",
        sample_name: "Colors sample green",
        foreground: Color::srgb(0.0, 1.0, 0.0),
        background: GRAY_BACKGROUND,
        tint: GlyphTint::OwnColors,
    },
    ColorsSample {
        title: "Own colors, half-alpha foreground (fade):",
        label_name: "Colors label fade",
        sample_name: "Colors sample fade",
        foreground: FADE_FOREGROUND,
        background: FADE_BACKGROUND,
        tint: GlyphTint::OwnColors,
    },
    ColorsSample {
        title: "Foreground tint, white foreground (comparison):",
        label_name: "Colors label comparison",
        sample_name: "Colors sample comparison",
        foreground: Color::WHITE,
        background: GRAY_BACKGROUND,
        tint: GlyphTint::Foreground,
    },
];

/// Registers the two sheets and the scene.
pub fn register(app: &mut App) {
    app.register_glyph_sheet(
        KEYED_FONT,
        GlyphSheetSource::LayoutFile(PathBuf::from(KEYED_LAYOUT_FILE)),
    )
    .register_glyph_sheet(
        COLORS_FONT,
        GlyphSheetSource::LayoutFile(PathBuf::from(COLORS_LAYOUT_FILE)),
    )
    .add_systems(OnEnter(SCREEN), spawn_color_keyed_demo);
}

/// A label grid of one text row, in the text font.
fn label_canvas(text: &str) -> GridCanvas {
    let mut grid = GridCanvas::new(LABEL_COLUMNS, 1, Cell::default());
    label(&mut grid, IVec2::ZERO, text);
    grid
}

fn below(top_left: Vec3, pixels: f32) -> Vec3 {
    top_left - Vec3::new(0.0, pixels, 0.0)
}

/// One grid of this scene: owned by the screen, saved, with its top-left corner at `top_left`.
fn sheet_grid(
    name: &'static str,
    canvas: GridCanvas,
    font: GridFont,
    top_left: Vec3,
) -> impl Bundle {
    (
        Name::new(name),
        TerminalGrid::from(canvas),
        font,
        Transform::from_translation(top_left),
        DemoScreenContent,
        Saved,
    )
}

fn spawn_color_keyed_demo(mut commands: Commands) {
    commands.spawn(sheet_grid(
        "Keyed sheet label",
        label_canvas("Keyed sheet, white glyphs tinted:"),
        TEXT_FONT,
        SCENE_TOP_LEFT,
    ));
    let keyed_top = below(SCENE_TOP_LEFT, LABEL_HEIGHT);
    commands.spawn(sheet_grid(
        "Keyed sheet demo",
        build_keyed_demo(),
        KEYED_FONT,
        keyed_top,
    ));
    let mut block_top = below(keyed_top, KEYED_HEIGHT + BLOCK_GAP);
    for sample in &COLORS_SAMPLES {
        commands.spawn(sheet_grid(
            sample.label_name,
            label_canvas(sample.title),
            TEXT_FONT,
            block_top,
        ));
        commands.spawn(sheet_grid(
            sample.sample_name,
            build_sample(sample.foreground, sample.background, sample.tint),
            COLORS_FONT,
            below(block_top, LABEL_HEIGHT),
        ));
        block_top = below(block_top, LABEL_HEIGHT + SAMPLE_HEIGHT + BLOCK_GAP);
    }
}

/// One row of sample text with one tint for every cell.
fn build_sample(foreground: Color, background: Color, tint: GlyphTint) -> GridCanvas {
    let mut grid = GridCanvas::new(SAMPLE_SIZE_COLUMNS, 1, Cell::default());
    write_tinted(&mut grid, 0, SAMPLE_TEXT, foreground, background, tint);
    grid
}

const SAMPLE_SIZE_COLUMNS: u32 = 18;

/// Writes `text` on row `y` from column 0 with one tint for every cell.
fn write_tinted(
    grid: &mut GridCanvas,
    y: i32,
    text: &str,
    foreground: Color,
    background: Color,
    tint: GlyphTint,
) {
    for (column, glyph) in (0..).zip(text.chars()) {
        grid.set(
            IVec2::new(column, y),
            Cell::new(glyph, foreground, background).with_tint(tint),
        );
    }
}

/// The magenta-keyed sheet, whitened at load, in several foreground colors.
fn build_keyed_demo() -> GridCanvas {
    let mut grid = GridCanvas::new(SAMPLE_SIZE_COLUMNS, KEYED_SAMPLE_COUNT, Cell::default());
    let colors = [
        Color::srgb(1.0, 0.3, 0.3),
        Color::srgb(0.3, 1.0, 0.3),
        Color::srgb(0.4, 0.6, 1.0),
        Color::srgb(1.0, 0.9, 0.2),
        Color::WHITE,
    ];
    for (y, color) in (0..).zip(colors) {
        write_tinted(
            &mut grid,
            y,
            SAMPLE_TEXT,
            color,
            Color::BLACK,
            GlyphTint::Foreground,
        );
    }
    grid
}
