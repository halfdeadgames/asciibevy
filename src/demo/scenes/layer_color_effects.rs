//! Color effects on one layer, on a whole stack, and on the screen.
//!
//! Key 1 steps the effect on the bottom layer, key 2 the effect on the stack (bottom layer and text layer), and key
//! 3 the effect on the screen (everything, including the header). Key 0 clears all three. Some
//! effects change only the glyphs or only the backgrounds. The words layer shows what each level
//! reaches: only the stack and the screen change it.

use std::fmt;

use bevy::{
    ecs::reflect::ReflectResource, input::common_conditions::input_just_pressed, prelude::*,
};
use bevy_save_state::{SaveStateAppExt, Saved};

use crate::{
    demo::{DRAWING_FONT, DemoScene, DemoScreen, DemoScreenContent, SCENE_TOP_LEFT},
    terminal::{
        Cell, CellPaint, CellRectangle, ColorEffect, DrawTarget, GlyphFonts, GridCanvas, GridStack,
        GridWriter, LayerEffect, ScreenEffect, TerminalGrid, TextLine, TextOverlay,
    },
};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::LayerColorEffects);
const COLUMNS: u32 = 79;
const ROWS: u32 = 43;
const TEXT_ROWS: u32 = 7;
const ART_NAME: &str = "Layer color effects";
const TEXT_NAME: &str = "Layer color effects text";
const HELP_LINE: &str = "Keys: 1 bottom layer, 2 stack, 3 screen, 0 reset all";
const HEADER_COLOR: Color = Color::srgb(0.1, 0.1, 0.15);
const RAINBOW_Y: i32 = 8;
const GRAY_RAMP_Y: i32 = 15;
const PASTEL_Y: i32 = 22;
const BACKGROUND_ROWS: u32 = 6;
const MESSAGE_AREA_Y: i32 = 29;
const MESSAGE_AREA_ROWS: u32 = 5;
const MESSAGE_BACKGROUND: Color = Color::srgb(0.05, 0.1, 0.4);
const MESSAGE_FOREGROUND: Color = Color::srgb(1.0, 0.9, 0.2);
const MESSAGE: &str = "Yellow glyphs (foreground) on a blue background";
const MESSAGE_X: i32 = 2;
const MESSAGE_Y: i32 = 31;
const SWATCH_Y: i32 = 35;
const SWATCH_ROWS: u32 = 6;
const SWATCH_COLUMNS: u32 = 19;
const SWATCH_STEP: i32 = 20;
const SWATCH_COLORS: [Color; 4] = [
    Color::srgb(1.0, 0.0, 0.0),
    Color::srgb(0.0, 1.0, 0.0),
    Color::srgb(0.0, 0.0, 1.0),
    Color::WHITE,
];

/// The effects each key steps through, in order.
static PRESETS: [LayerEffect; 9] = [
    LayerEffect::NEUTRAL,
    LayerEffect::both(ColorEffect::NEUTRAL.with_saturation(0.0)),
    LayerEffect::both(ColorEffect::NEUTRAL.with_saturation(2.0)),
    LayerEffect::both(ColorEffect::NEUTRAL.with_tint(Color::srgb(1.0, 0.2, 0.2), 0.8)),
    LayerEffect::both(ColorEffect::NEUTRAL.with_mix(Color::srgb(0.0, 0.2, 1.0), 0.5)),
    LayerEffect::both(ColorEffect::NEUTRAL.with_invert(1.0)),
    LayerEffect::both(ColorEffect::NEUTRAL.with_alpha(0.5)),
    LayerEffect::NEUTRAL.with_background(ColorEffect::NEUTRAL.with_invert(1.0)),
    LayerEffect::NEUTRAL.with_foreground(ColorEffect::NEUTRAL.with_alpha(0.3)),
];

/// The preset at `index`, wrapped into the list because a savestate may hold an old index.
fn preset_at(index: usize) -> &'static LayerEffect {
    &PRESETS[index % PRESETS.len()]
}

fn next_preset_index(index: usize) -> usize {
    (index + 1) % PRESETS.len()
}

/// Which preset each level of the scene shows.
#[derive(Resource, Reflect, Default, Clone, Debug, PartialEq, Eq)]
#[reflect(Resource, Default)]
pub struct LayerColorEffectsState {
    bottom_layer_preset: usize,
    stack_preset: usize,
    screen_preset: usize,
}

#[derive(Debug)]
enum LayerColorEffectsError {
    GridMissing(&'static str),
}

impl fmt::Display for LayerColorEffectsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::GridMissing(name) => write!(formatter, "the grid {name} is not spawned"),
        }
    }
}

impl std::error::Error for LayerColorEffectsError {}

/// Registers the layer color effects scene.
pub fn register(app: &mut App) {
    app.init_resource::<LayerColorEffectsState>()
        .register_saved_resource::<LayerColorEffectsState>()
        .add_systems(OnEnter(SCREEN), spawn_layer_color_effects)
        .add_systems(OnExit(SCREEN), reset_screen_effect)
        .add_systems(
            Update,
            (
                step_bottom_layer_preset.run_if(input_just_pressed(KeyCode::Digit1)),
                step_stack_preset.run_if(input_just_pressed(KeyCode::Digit2)),
                step_screen_preset.run_if(input_just_pressed(KeyCode::Digit3)),
                clear_presets.run_if(input_just_pressed(KeyCode::Digit0)),
                apply_presets.run_if(resource_changed::<LayerColorEffectsState>),
                refresh_label.run_if(resource_changed::<LayerColorEffectsState>),
            )
                .chain()
                .run_if(in_state(SCREEN)),
        );
}

fn spawn_layer_color_effects(
    mut commands: Commands,
    fonts: Res<GlyphFonts>,
    mut state: ResMut<LayerColorEffectsState>,
) -> Result {
    *state = LayerColorEffectsState::default();
    let text = TextOverlay::new(&fonts, &DRAWING_FONT, COLUMNS, TEXT_ROWS)?;
    let art = build_art();
    commands.spawn((
        Name::new(format!("{ART_NAME} stack")),
        GridStack,
        Transform::from_translation(SCENE_TOP_LEFT),
        DemoScreenContent,
        Saved,
        children![
            (Name::new(ART_NAME), TerminalGrid::from(art), DRAWING_FONT),
            (Name::new(TEXT_NAME), text.into_layer()),
        ],
    ));
    Ok(())
}

/// The screen effect belongs to the scene, so no other scene inherits it.
fn reset_screen_effect(mut screen_effect: ResMut<ScreenEffect>) {
    *screen_effect = ScreenEffect::new(LayerEffect::NEUTRAL);
}

/// Fills `rows` rows from `y` with one color per column, chosen by `color_at`.
fn fill_background_rows(
    canvas: &mut GridCanvas,
    y: i32,
    rows: u32,
    color_at: impl Fn(i32) -> Color,
) {
    for x in 0..COLUMNS.cast_signed() {
        let paint = CellPaint::new(Color::WHITE, color_at(x));
        let column = CellRectangle::new(x, y, 1, rows);
        canvas.fill_rectangle(column, ' ', paint);
    }
}

fn column_progress(x: i32) -> f32 {
    x as f32 / (COLUMNS - 1) as f32
}

fn build_art() -> GridCanvas {
    let mut canvas = GridCanvas::new(COLUMNS, ROWS, Cell::new(' ', Color::WHITE, HEADER_COLOR));
    fill_background_rows(&mut canvas, RAINBOW_Y, BACKGROUND_ROWS, |x| {
        Color::hsl(column_progress(x) * 360.0, 1.0, 0.5)
    });
    fill_background_rows(&mut canvas, GRAY_RAMP_Y, BACKGROUND_ROWS, |x| {
        let level = column_progress(x);
        Color::srgb(level, level, level)
    });
    fill_background_rows(&mut canvas, PASTEL_Y, BACKGROUND_ROWS, |x| {
        Color::hsl(column_progress(x) * 360.0, 0.4, 0.6)
    });
    let message_area = CellRectangle::new(0, MESSAGE_AREA_Y, COLUMNS, MESSAGE_AREA_ROWS);
    canvas.fill_rectangle(
        message_area,
        ' ',
        CellPaint::new(MESSAGE_FOREGROUND, MESSAGE_BACKGROUND),
    );
    canvas.write_text(
        IVec2::new(MESSAGE_X, MESSAGE_Y),
        MESSAGE,
        CellPaint::new(MESSAGE_FOREGROUND, MESSAGE_BACKGROUND),
    );
    for (swatch_index, color) in (0..).zip(SWATCH_COLORS) {
        let swatch = CellRectangle::new(
            swatch_index * SWATCH_STEP,
            SWATCH_Y,
            SWATCH_COLUMNS,
            SWATCH_ROWS,
        );
        canvas.fill_rectangle(swatch, ' ', CellPaint::new(Color::WHITE, color));
    }
    canvas
}

fn step_bottom_layer_preset(mut state: ResMut<LayerColorEffectsState>) {
    state.bottom_layer_preset = next_preset_index(state.bottom_layer_preset);
}

fn step_stack_preset(mut state: ResMut<LayerColorEffectsState>) {
    state.stack_preset = next_preset_index(state.stack_preset);
}

fn step_screen_preset(mut state: ResMut<LayerColorEffectsState>) {
    state.screen_preset = next_preset_index(state.screen_preset);
}

fn clear_presets(mut state: ResMut<LayerColorEffectsState>) {
    *state = LayerColorEffectsState::default();
}

fn apply_presets(
    state: Res<LayerColorEffectsState>,
    layers: Query<(Entity, &Name), With<TerminalGrid>>,
    stacks: Query<Entity, With<GridStack>>,
    mut screen_effect: ResMut<ScreenEffect>,
    mut commands: Commands,
) -> Result {
    let bottom_layer = layers
        .iter()
        .find_map(|(entity, name)| (name.as_str() == ART_NAME).then_some(entity))
        .ok_or(LayerColorEffectsError::GridMissing(ART_NAME))?;
    let stack = stacks.single()?;
    commands
        .entity(bottom_layer)
        .insert(*preset_at(state.bottom_layer_preset));
    commands
        .entity(stack)
        .insert(*preset_at(state.stack_preset));
    screen_effect.set(*preset_at(state.screen_preset));
    Ok(())
}

fn hex(color: Color) -> String {
    Srgba::from(color).to_hex()
}

/// The steps of `effect` that change something, or "none".
fn describe(effect: &ColorEffect) -> String {
    let mut steps = Vec::new();
    if effect.saturation() != 1.0 {
        steps.push(format!("saturation {:.1}", effect.saturation()));
    }
    if effect.tint_strength() > 0.0 {
        steps.push(format!(
            "tint {} x{:.1}",
            hex(effect.tint_color()),
            effect.tint_strength()
        ));
    }
    if effect.mix_amount() > 0.0 {
        steps.push(format!(
            "mix {} x{:.1}",
            hex(effect.mix_color()),
            effect.mix_amount()
        ));
    }
    if effect.invert_amount() > 0.0 {
        steps.push(format!("invert {:.1}", effect.invert_amount()));
    }
    if effect.alpha() != 1.0 {
        steps.push(format!("alpha {:.1}", effect.alpha()));
    }
    if steps.is_empty() {
        "none".to_owned()
    } else {
        steps.join(", ")
    }
}

/// The label rows: the keys, then the glyph and background effects of each level.
fn label_lines(
    state: &LayerColorEffectsState,
    screen_effect: &LayerEffect,
) -> [String; TEXT_ROWS as usize] {
    let layer = preset_at(state.bottom_layer_preset);
    let stack = preset_at(state.stack_preset);
    [
        HELP_LINE.to_owned(),
        format!("Bottom layer foreground: {}", describe(layer.foreground())),
        format!("Bottom layer background: {}", describe(layer.background())),
        format!("Stack foreground: {}", describe(stack.foreground())),
        format!("Stack background: {}", describe(stack.background())),
        format!(
            "Screen foreground: {}",
            describe(screen_effect.foreground())
        ),
        format!(
            "Screen background: {}",
            describe(screen_effect.background())
        ),
    ]
}

fn refresh_label(
    state: Res<LayerColorEffectsState>,
    screen_effect: Res<ScreenEffect>,
    mut grids: Query<(&Name, GridWriter)>,
) -> Result {
    let (_, mut writer) = grids
        .iter_mut()
        .find(|(name, _)| name.as_str() == TEXT_NAME)
        .ok_or(LayerColorEffectsError::GridMissing(TEXT_NAME))?;
    let width = writer.width();
    for (row, line) in (0..).zip(label_lines(&state, screen_effect.effect())) {
        writer.write_truncated_text(
            TextLine::new(IVec2::new(0, row), width),
            &line,
            CellPaint::new(Color::WHITE, Color::BLACK),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stepping_wraps_around_the_preset_list() {
        assert_eq!(next_preset_index(0), 1);
        assert_eq!(next_preset_index(PRESETS.len() - 1), 0);
        assert_eq!(*preset_at(PRESETS.len() + 2), PRESETS[2]);
    }

    #[test]
    fn the_first_preset_changes_nothing() {
        assert_eq!(*preset_at(0), LayerEffect::default());
        assert_eq!(describe(&ColorEffect::NEUTRAL), "none");
    }

    #[test]
    fn label_lines_name_each_part_of_each_level() {
        let state = LayerColorEffectsState {
            bottom_layer_preset: 1,
            stack_preset: 7,
            screen_preset: 0,
        };
        let screen = LayerEffect::NEUTRAL.with_foreground(ColorEffect::NEUTRAL.with_alpha(0.3));
        let lines = label_lines(&state, &screen);
        assert_eq!(lines[1], "Bottom layer foreground: saturation 0.0");
        assert_eq!(lines[2], "Bottom layer background: saturation 0.0");
        assert_eq!(lines[3], "Stack foreground: none");
        assert_eq!(lines[4], "Stack background: invert 1.0");
        assert_eq!(lines[5], "Screen foreground: alpha 0.3");
        assert_eq!(lines[6], "Screen background: none");
    }
}
