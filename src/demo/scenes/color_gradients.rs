//! Color mixing in sRGB and in Oklab, a hue ring, a gradient with uneven stops, and a gradient
//! snapped to a palette.

use bevy::{color::Mix, prelude::*};
use bevy_save_state::Saved;

use crate::{
    demo::{DRAWING_FONT, DemoScene, DemoScreen, DemoScreenContent, SCENE_TOP_LEFT},
    terminal::{
        Cell, CellColorPart, CellPaint, CellRectangle, ColorPalette, DrawTarget, GlyphFonts,
        GradientDirection, GridCanvas, GridStack, OklabGradient, PerceptualMix, TerminalGrid,
        TextOverlay, oklch_in_srgb_gamut,
    },
};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::ColorGradients);
const COLUMNS: u32 = 60;
const ROWS: u32 = 19;
const STRIP_ROWS: u32 = 2;
const MIX_LABEL_ROW: i32 = 0;
const SRGB_MIX_ROW: i32 = 1;
const OKLAB_MIX_ROW: i32 = 3;
const HUE_LABEL_ROW: i32 = 6;
const HUE_ROW: i32 = 7;
const HUE_COUNT: u32 = 12;
const HUE_SWATCH_COLUMNS: u32 = COLUMNS / HUE_COUNT;
const HUE_LIGHTNESS: f32 = 0.75;
const HUE_CHROMA: f32 = 0.15;
const STOPS_LABEL_ROW: i32 = 10;
const STOPS_ROW: i32 = 11;
const SNAP_LABEL_ROW: i32 = 14;
const SMOOTH_ROW: i32 = 15;
const SNAPPED_ROW: i32 = 17;
const SNAP_COLOR_COUNT: u32 = 6;
const MIX_START: Color = Color::srgb(0.0, 0.0, 1.0);
const MIX_END: Color = Color::srgb(1.0, 1.0, 0.0);

/// Registers the color mixing and gradients scene.
pub fn register(app: &mut App) {
    app.add_systems(OnEnter(SCREEN), spawn_color_gradients);
}

fn spawn_color_gradients(mut commands: Commands, fonts: Res<GlyphFonts>) -> Result {
    let mut text = TextOverlay::new(&fonts, &DRAWING_FONT, COLUMNS, ROWS)?;
    let drawing = build_color_gradients(&mut text);
    commands.spawn((
        Name::new("Color gradients stack"),
        GridStack,
        Transform::from_translation(SCENE_TOP_LEFT),
        DemoScreenContent,
        Saved,
        children![
            (
                Name::new("Color gradients"),
                TerminalGrid::from(drawing),
                DRAWING_FONT
            ),
            (Name::new("Color gradients text"), text.into_layer()),
        ],
    ));
    Ok(())
}

fn build_color_gradients(text: &mut TextOverlay) -> GridCanvas {
    let mut grid = GridCanvas::new(COLUMNS, ROWS, Cell::default());
    text.label(
        IVec2::new(0, MIX_LABEL_ROW),
        "Blue to yellow: sRGB mix, then Oklab mix",
    );
    paint_mix_strips(&mut grid);
    text.label(
        IVec2::new(0, HUE_LABEL_ROW),
        "Hue ring: ColorPalette::hues(12)",
    );
    paint_hue_ring(&mut grid);
    text.label(
        IVec2::new(0, STOPS_LABEL_ROW),
        "Uneven stops at 0, 0.15, 0.7, and 1",
    );
    paint_uneven_stops(&mut grid);
    text.label(
        IVec2::new(0, SNAP_LABEL_ROW),
        "Smooth gradient, then snapped to 6 colors",
    );
    paint_snapped_gradient(&mut grid);
    grid
}

/// The same two colors twice: `Color::mix` on sRGB channels, then the Oklab mix.
fn paint_mix_strips(grid: &mut GridCanvas) {
    for x in 0..COLUMNS.cast_signed() {
        let amount = (x as f32 + 0.5) / COLUMNS as f32;
        let srgb_color = MIX_START.mix(&MIX_END, amount);
        let oklab_color = MIX_START.mix_perceptual(&MIX_END, amount);
        grid.fill_rectangle(
            CellRectangle::new(x, SRGB_MIX_ROW, 1, STRIP_ROWS),
            ' ',
            CellPaint::new(Color::WHITE, srgb_color),
        );
        grid.fill_rectangle(
            CellRectangle::new(x, OKLAB_MIX_ROW, 1, STRIP_ROWS),
            ' ',
            CellPaint::new(Color::WHITE, oklab_color),
        );
    }
}

fn paint_hue_ring(grid: &mut GridCanvas) {
    let palette = ColorPalette::hues(HUE_COUNT, HUE_LIGHTNESS, HUE_CHROMA);
    for (index, color) in (0..HUE_COUNT.cast_signed()).zip(palette.colors()) {
        let x = index * HUE_SWATCH_COLUMNS.cast_signed();
        grid.fill_rectangle(
            CellRectangle::new(x, HUE_ROW, HUE_SWATCH_COLUMNS, STRIP_ROWS),
            ' ',
            CellPaint::new(Color::WHITE, *color),
        );
    }
}

fn uneven_gradient() -> OklabGradient {
    OklabGradient::new([
        (0.0, oklch_in_srgb_gamut(0.35, 0.15, 260.0)),
        (0.15, oklch_in_srgb_gamut(0.65, 0.25, 330.0)),
        (0.7, oklch_in_srgb_gamut(0.9, 0.2, 85.0)),
        (1.0, Color::WHITE),
    ])
}

fn paint_uneven_stops(grid: &mut GridCanvas) {
    grid.paint_gradient(
        CellRectangle::new(0, STOPS_ROW, COLUMNS, STRIP_ROWS),
        &uneven_gradient(),
        GradientDirection::LeftToRight,
        CellColorPart::Background,
    );
}

fn paint_snapped_gradient(grid: &mut GridCanvas) {
    let gradient = uneven_gradient();
    grid.paint_gradient(
        CellRectangle::new(0, SMOOTH_ROW, COLUMNS, STRIP_ROWS),
        &gradient,
        GradientDirection::LeftToRight,
        CellColorPart::Background,
    );
    let palette = ColorPalette::from_gradient(&gradient, SNAP_COLOR_COUNT);
    for x in 0..COLUMNS.cast_signed() {
        let position = (x as f32 + 0.5) / COLUMNS as f32;
        let sampled = gradient.sample(position);
        let snapped = palette.nearest(sampled).unwrap_or(sampled);
        grid.fill_rectangle(
            CellRectangle::new(x, SNAPPED_ROW, 1, STRIP_ROWS),
            ' ',
            CellPaint::new(Color::WHITE, snapped),
        );
    }
}
