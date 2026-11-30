//! Painted text: a gradient across wrapped lines, a gradient on each line, highlights, text that
//! keeps or overwrites the colors behind it, and a typewriter reveal.
//!
//! One saved clock drives the typewriter. Left and Right seek by half a second (backward too), and
//! R restarts. All words go on the text layer, which has twice as many columns as the art layer
//! under it; the art layer only holds a band of colors for the keep-background lines.

use std::fmt;

use bevy::{input::common_conditions::input_just_pressed, prelude::*};
use bevy_save_state::{SaveStateAppExt, Saved};

use crate::{
    demo::{DRAWING_FONT, DemoScene, DemoScreen, DemoScreenContent, SCENE_TOP_LEFT},
    terminal::{
        Cell, CellColorPart, CellPaint, CellRectangle, DrawTarget, GlyphFonts, GradientDirection,
        GradientSpan, GridCanvas, GridStack, GridWriter, OklabGradient, TerminalGrid,
        TextHighlight, TextLine, TextOverlay, TextPaint, TypewriterReveal, WrapLayout, WrapRules,
    },
};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::TextPaint);
const NAME: &str = "Text paint";
const TEXT_NAME: &str = "Text paint text";
const ART_COLUMNS: u32 = 40;
const ROWS: u32 = 16;
const ART_FILL: Cell = Cell::new(' ', Color::WHITE, Color::srgb(0.07, 0.07, 0.12));
const LABEL_PAINT: CellPaint = CellPaint::new(Color::WHITE, Color::BLACK);

const LEFT_START: i32 = 1;
const RIGHT_START: i32 = 41;
const COLUMN_WIDTH: u32 = 38;
const LABEL_WIDTH: u32 = 38;

const WHOLE_LABEL_ROW: i32 = 0;
const WHOLE_ROW: i32 = 1;
const EACH_LABEL_ROW: i32 = 7;
const EACH_ROW: i32 = 8;
const PARAGRAPH_ROWS: u32 = 5;
const HIGHLIGHT_LABEL_ROW: i32 = 0;
const HIGHLIGHT_ROW: i32 = 1;
const KEEP_LABEL_ROW: i32 = 3;
const KEEP_ROW: i32 = 5;
const OVERWRITE_ROW: i32 = 6;
const BAND_FIRST_COLUMN: i32 = 20;
const BAND_FIRST_ROW: i32 = 5;
const BAND_COLUMNS: u32 = 20;
const BAND_ROWS: u32 = 3;
const TYPEWRITER_LABEL_ROW: i32 = 9;
const TYPEWRITER_ROW: i32 = 10;
const TYPEWRITER_ROWS: u32 = 2;
const STATUS_ROW: i32 = 13;
const HELP_ROW: i32 = 14;

const LOOP_SECONDS: f32 = 9.0;
const SEEK_STEP_SECONDS: f32 = 0.5;
const CHARACTERS_PER_SECOND: f32 = 12.0;
const PAUSE_CHARACTERS: &str = ",.";
const PAUSE_SECONDS: f32 = 0.4;

const PARAGRAPH: &str = "Painted text spreads one gradient over every line in reading order, \
                         from the first character to the last.";
const HIGHLIGHT_TEXT: &str = "Foreground only, then background only";
const KEEP_TEXT: &str = "Keeps the colors behind";
const OVERWRITE_TEXT: &str = "Overwrites the colors";
/// The width of `OVERWRITE_TEXT`, which is ASCII, so bytes and cells agree.
const OVERWRITE_WIDTH: u32 = OVERWRITE_TEXT.len() as u32;
const TYPEWRITER_TEXT: &str = "Hello, typewriter. Commas wait, and so do full stops.";
const HELP_TEXT: &str = "Left and Right seek 0.5 s, R restarts";

const HIGHLIGHT_FOREGROUND: Color = Color::srgb(1.0, 0.9, 0.2);
const HIGHLIGHT_BACKGROUND: Color = Color::srgb(0.1, 0.25, 0.8);
const OVERWRITE_BACKGROUND: Color = Color::BLACK;

/// What went wrong while drawing the scene.
#[derive(Debug)]
enum TextPaintSceneError {
    GridMissing,
}

impl fmt::Display for TextPaintSceneError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::GridMissing => write!(formatter, "the text paint text grid is not spawned"),
        }
    }
}

impl std::error::Error for TextPaintSceneError {}

/// The time of the typewriter line, in seconds. Saved, so a load shows the same characters.
#[derive(Component, Reflect, Default, Debug, PartialEq)]
#[reflect(Component, Default)]
struct TextPaintClock {
    seconds: f32,
}

/// The two layouts of the scene, kept between frames so that laying out again reuses their memory.
#[derive(Default)]
struct SceneLayouts {
    paragraph: WrapLayout,
    typewriter: WrapLayout,
}

/// Registers the text paint scene.
pub fn register(app: &mut App) {
    app.register_saved_component::<TextPaintClock>()
        .add_systems(OnEnter(SCREEN), spawn_text_paint)
        .add_systems(FixedUpdate, advance_clock.run_if(in_state(SCREEN)))
        .add_systems(
            Update,
            (
                restart.run_if(input_just_pressed(KeyCode::KeyR)),
                seek_backward.run_if(input_just_pressed(KeyCode::ArrowLeft)),
                seek_forward.run_if(input_just_pressed(KeyCode::ArrowRight)),
                draw_text,
            )
                .chain()
                .run_if(in_state(SCREEN)),
        );
}

fn spawn_text_paint(mut commands: Commands, fonts: Res<GlyphFonts>) -> Result {
    let text = TextOverlay::new(&fonts, &DRAWING_FONT, ART_COLUMNS, ROWS)?;
    let mut art = GridCanvas::new(ART_COLUMNS, ROWS, ART_FILL);
    let band = OklabGradient::new([
        (0.0, Color::srgb(0.1, 0.2, 0.6)),
        (1.0, Color::srgb(0.7, 0.2, 0.3)),
    ]);
    art.paint_gradient(
        CellRectangle::new(BAND_FIRST_COLUMN, BAND_FIRST_ROW, BAND_COLUMNS, BAND_ROWS),
        &band,
        GradientDirection::LeftToRight,
        CellColorPart::Background,
    );
    commands.spawn((
        Name::new("Text paint clock"),
        TextPaintClock::default(),
        DemoScreenContent,
        Saved,
    ));
    commands.spawn((
        Name::new(format!("{NAME} stack")),
        GridStack,
        Transform::from_translation(SCENE_TOP_LEFT),
        DemoScreenContent,
        Saved,
        children![
            (Name::new(NAME), TerminalGrid::from(art), DRAWING_FONT),
            (Name::new(format!("{NAME} text")), text.into_layer()),
        ],
    ));
    Ok(())
}

fn advance_clock(time: Res<Time>, mut clocks: Query<&mut TextPaintClock>) {
    for mut clock in &mut clocks {
        clock.seconds = (clock.seconds + time.delta_secs()).rem_euclid(LOOP_SECONDS);
    }
}

fn restart(mut clocks: Query<&mut TextPaintClock>) -> Result {
    clocks.single_mut()?.seconds = 0.0;
    Ok(())
}

fn seek_by(mut clock: Mut<TextPaintClock>, step_seconds: f32) {
    clock.seconds = (clock.seconds + step_seconds).rem_euclid(LOOP_SECONDS);
}

fn seek_backward(mut clocks: Query<&mut TextPaintClock>) -> Result {
    seek_by(clocks.single_mut()?, -SEEK_STEP_SECONDS);
    Ok(())
}

fn seek_forward(mut clocks: Query<&mut TextPaintClock>) -> Result {
    seek_by(clocks.single_mut()?, SEEK_STEP_SECONDS);
    Ok(())
}

fn draw_text(
    clocks: Query<&TextPaintClock>,
    mut layouts: Local<SceneLayouts>,
    mut grids: Query<(&Name, GridWriter)>,
) -> Result {
    let clock = clocks.single()?;
    let (_, mut writer) = grids
        .iter_mut()
        .find(|(name, _)| name.as_str() == TEXT_NAME)
        .ok_or(TextPaintSceneError::GridMissing)?;
    draw_scene(&mut writer, &mut layouts, clock.seconds)?;
    Ok(())
}

fn label(target: &mut impl DrawTarget, position: IVec2, text: &str) {
    let line = TextLine::new(position, LABEL_WIDTH);
    target.write_truncated_text(line, text, LABEL_PAINT);
}

fn rainbow() -> OklabGradient {
    OklabGradient::new([
        (0.0, Color::srgb(0.3, 0.9, 1.0)),
        (0.5, Color::srgb(1.0, 0.4, 0.9)),
        (1.0, Color::srgb(1.0, 0.9, 0.3)),
    ])
}

fn column_rules() -> WrapRules {
    WrapRules::width(COLUMN_WIDTH)
}

fn draw_scene(target: &mut impl DrawTarget, layouts: &mut SceneLayouts, seconds: f32) -> Result {
    // Both texts are constants and never empty, so no lines means not laid out yet. Doing it here
    // also rebuilds them after a savestate load, which does not restore this local.
    if layouts.paragraph.line_count() == 0 {
        layouts.paragraph.lay_out(PARAGRAPH, &column_rules());
    }
    if layouts.typewriter.line_count() == 0 {
        layouts.typewriter.lay_out(TYPEWRITER_TEXT, &column_rules());
    }
    let empty = CellPaint::new(Color::WHITE, Color::NONE);
    let grid_width = target.width();
    for (first_row, rows) in [
        (WHOLE_ROW, PARAGRAPH_ROWS),
        (EACH_ROW, PARAGRAPH_ROWS),
        (TYPEWRITER_ROW, TYPEWRITER_ROWS),
    ] {
        target.fill_rectangle(
            CellRectangle::new(0, first_row, grid_width, rows),
            ' ',
            empty,
        );
    }

    let left = |row| IVec2::new(LEFT_START, row);
    let right = |row| IVec2::new(RIGHT_START, row);
    label(target, left(WHOLE_LABEL_ROW), "Whole-text gradient");
    let whole = TextPaint::gradient(rainbow(), GradientSpan::WholeText);
    target.write_wrapped_text(left(WHOLE_ROW), &layouts.paragraph, &whole);
    label(target, left(EACH_LABEL_ROW), "Each-line gradient");
    let each = TextPaint::gradient(rainbow(), GradientSpan::EachLine);
    target.write_wrapped_text(left(EACH_ROW), &layouts.paragraph, &each);

    label(target, right(HIGHLIGHT_LABEL_ROW), "Highlights");
    let highlights = TextPaint::solid(Color::WHITE)
        .with_highlight(TextHighlight::new(0..15).with_foreground(HIGHLIGHT_FOREGROUND))
        .with_highlight(TextHighlight::new(22..37).with_background(HIGHLIGHT_BACKGROUND));
    let highlight_line = TextLine::new(right(HIGHLIGHT_ROW), COLUMN_WIDTH);
    target.write_truncated_text(highlight_line, HIGHLIGHT_TEXT, &highlights);

    label(
        target,
        right(KEEP_LABEL_ROW),
        "Keep or overwrite the background",
    );
    let keep = TextPaint::solid(Color::WHITE);
    let keep_line = TextLine::new(right(KEEP_ROW), COLUMN_WIDTH);
    target.write_truncated_text(keep_line, KEEP_TEXT, keep);
    // The window is as wide as the text, so the band behind the row shows past its background.
    let overwrite = TextPaint::solid(Color::WHITE).with_background(OVERWRITE_BACKGROUND);
    let overwrite_line = TextLine::new(right(OVERWRITE_ROW), OVERWRITE_WIDTH);
    target.write_truncated_text(overwrite_line, OVERWRITE_TEXT, overwrite);

    label(target, right(TYPEWRITER_LABEL_ROW), "Typewriter");
    let reveal = TypewriterReveal::new(CHARACTERS_PER_SECOND)?
        .with_pause_after(PAUSE_CHARACTERS, PAUSE_SECONDS)?;
    let visible = reveal.visible_characters_at(TYPEWRITER_TEXT, seconds);
    let typewriter = TextPaint::gradient(rainbow(), GradientSpan::EachLine);
    target.write_revealed_wrapped_text(
        right(TYPEWRITER_ROW),
        &layouts.typewriter,
        &typewriter,
        visible,
    );
    let total = TYPEWRITER_TEXT.chars().count();
    let status = format!("Time {seconds:.1} s, {visible} of {total} characters");
    label(target, right(STATUS_ROW), &status);
    label(target, right(HELP_ROW), HELP_TEXT);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawn(seconds: f32) -> Result<GridCanvas> {
        let mut canvas = GridCanvas::new(80, ROWS, Cell::new(' ', Color::WHITE, Color::NONE));
        draw_scene(&mut canvas, &mut SceneLayouts::default(), seconds)?;
        Ok(canvas)
    }

    fn text_at(canvas: &GridCanvas, x: i32, y: i32, length: i32) -> String {
        (x..x + length)
            .map(|column| {
                canvas
                    .get(IVec2::new(column, y))
                    .map_or('?', |cell| cell.glyph)
            })
            .collect()
    }

    #[test]
    fn the_wrapped_paragraph_fills_both_gradient_blocks() -> Result {
        let canvas = drawn(0.0)?;
        assert_eq!(
            text_at(&canvas, 1, 1, 38),
            "Painted text spreads one gradient over"
        );
        assert_eq!(text_at(&canvas, 1, 3, 28), "first character to the last.");
        assert_eq!(
            text_at(&canvas, 1, 8, 38),
            "Painted text spreads one gradient over"
        );
        Ok(())
    }

    #[test]
    fn the_typewriter_reveals_with_time() -> Result {
        assert_eq!(text_at(&drawn(0.0)?, 41, 10, 5), "     ");
        assert_eq!(text_at(&drawn(0.45)?, 41, 10, 7), "Hello  ");
        assert_eq!(text_at(&drawn(100.0)?, 41, 10, 6), "Hello,");
        Ok(())
    }
}
