//! A TrueType font drawn into glyph cells, once with smooth and once with hard edges. Characters
//! the font file lacks, such as box lines and accents, come from Saiksistt.

use bevy::prelude::*;

use bevy_save_state::Saved;

use crate::{
    demo::{DemoScene, DemoScreen, DemoScreenContent, SCENE_TOP_LEFT, label},
    terminal::{
        Cell, GlyphFonts, GlyphSheetAppExt, GridCanvas, GridFont, TerminalGrid, TrueTypeEdges,
        TrueTypeSettings,
    },
};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::TrueTypeFont);
const SMOOTH_FONT: GridFont = GridFont::named_static("Fira Mono smooth");
const HARD_FONT: GridFont = GridFont::named_static("Fira Mono hard");
const FONT_FILE: &str = "fonts/fira-mono/FiraMono-subset.ttf";
/// Pixels per em; Fira Mono then makes cells close to 8 by 16 pixels.
const PIXEL_HEIGHT: u32 = 13;
const HARD_EDGE_THRESHOLD: u8 = 128;
const CAPTION_FONT: GridFont = GridFont::SAIKSISTT_8X16;
const CAPTION_COLUMNS: u32 = 100;
const CAPTION_HEIGHT: f32 = 16.0;
const SAMPLE_COLUMNS: u32 = 48;
const SAMPLE_ROWS: u32 = 6;
const SAMPLE_LINES: [&str; SAMPLE_ROWS as usize] = [
    "!\"#$%&'()*+,-./0123456789:;<=>?@",
    "ABCDEFGHIJKLMNOPQRSTUVWXYZ[\\]^_`",
    "abcdefghijklmnopqrstuvwxyz{|}~",
    "The quick brown fox jumps over the lazy dog.",
    "Saiksistt box: ┌─┬─┐│├─┼─┤└─┴─┘ ░▒▓█",
    "Saiksistt accents: é ñ ü ß ¿ ½ Ω",
];

/// Registers the TrueType fonts and the scene.
pub fn register(app: &mut App) {
    app.register_true_type_font(SMOOTH_FONT, FONT_FILE, TrueTypeSettings::new(PIXEL_HEIGHT))
        .register_true_type_font(
            HARD_FONT,
            FONT_FILE,
            TrueTypeSettings::new(PIXEL_HEIGHT).with_edges(TrueTypeEdges::Hard {
                threshold: HARD_EDGE_THRESHOLD,
            }),
        )
        .add_systems(OnEnter(SCREEN), spawn_true_type_demo);
}

fn spawn_true_type_demo(mut commands: Commands, fonts: Res<GlyphFonts>) -> Result {
    let mut top = SCENE_TOP_LEFT.y;
    let sections = [
        (
            "TrueType smooth",
            "Fira Mono from a .ttf, smooth edges (alpha follows coverage)",
            SMOOTH_FONT,
        ),
        (
            "TrueType hard",
            "The same file, hard edges (coverage 128 or more is opaque)",
            HARD_FONT,
        ),
    ];
    for (name, caption, font) in sections {
        let sample_height = fonts.pixel_size(&font, UVec2::new(1, SAMPLE_ROWS))?.y as f32;
        let mut caption_canvas = GridCanvas::new(CAPTION_COLUMNS, 1, Cell::default());
        label(&mut caption_canvas, IVec2::ZERO, caption);
        commands.spawn((
            Name::new(format!("{name} caption")),
            TerminalGrid::from(caption_canvas),
            CAPTION_FONT,
            Transform::from_translation(Vec3::new(SCENE_TOP_LEFT.x, top, SCENE_TOP_LEFT.z)),
            DemoScreenContent,
            Saved,
        ));
        top -= CAPTION_HEIGHT;
        commands.spawn((
            Name::new(name),
            TerminalGrid::from(sample_canvas()),
            font,
            Transform::from_translation(Vec3::new(SCENE_TOP_LEFT.x, top, SCENE_TOP_LEFT.z)),
            DemoScreenContent,
            Saved,
        ));
        top -= sample_height + CAPTION_HEIGHT;
    }
    Ok(())
}

fn sample_canvas() -> GridCanvas {
    let mut canvas = GridCanvas::new(SAMPLE_COLUMNS, SAMPLE_ROWS, Cell::default());
    for (row, line) in (0..SAMPLE_ROWS.cast_signed()).zip(SAMPLE_LINES) {
        label(&mut canvas, IVec2::new(0, row), line);
    }
    canvas
}
