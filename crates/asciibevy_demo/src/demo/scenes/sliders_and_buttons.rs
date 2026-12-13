//! Sliders and buttons as a caller would use them: a slider with a step and snap points, one with
//! a fine step, one with a skin of its own, a three-row button, and a one-row button.
//!
//! Mocks caller task U4 (a puzzle or board game writer's small settings and action buttons, one
//! of them several rows tall) and the slider and button rows of caller task U2 (a settings
//! screen).
//!
//! Where this differs from the dream code, and why:
//! - The status line is a plain label that observers rewrite; a game would feed the values to its
//!   own state instead.
//! - Reset sets the first slider with `set_value`, which sends no `ValueChanged`, so the scene
//!   triggers the event itself and the status line follows as for a drag.
//! - `FitToWindow` scales and centers the terminal, because the demo app owns the camera.

use asciibevy::save_state::SaveStateAppExt;
use asciibevy_ui::prelude::*;
use bevy::prelude::*;

use crate::demo::{DemoScene, DemoScreen, DemoScreenContent};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::SlidersAndButtons);
const NAME: &str = "Sliders and buttons";
const TEXT_FONT: GridFont = GridFont::SAIKSISTT_8X16;
const TERMINAL_CELLS: UVec2 = UVec2::new(80, 24);
const INSTRUCTIONS: CellRectangle = CellRectangle::new(2, 2, 76, 1);
const INSTRUCTIONS_TEXT: &str = "Tab: next   Arrows, Page keys, Home, End: move   Escape: back";
const PITCH: CellRectangle = CellRectangle::new(2, 5, 60, 1);
const GAIN: CellRectangle = CellRectangle::new(2, 7, 60, 1);
const MIX: CellRectangle = CellRectangle::new(2, 9, 60, 1);
const RESET_BUTTON: CellRectangle = CellRectangle::new(2, 12, 14, 3);
const COUNT_BUTTON: CellRectangle = CellRectangle::new(20, 13, 14, 1);
const STATUS: CellRectangle = CellRectangle::new(2, 18, 76, 1);
const PITCH_START: f32 = 120.0;

/// Marks the first slider, which Reset sets.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct PitchSlider;

/// Marks the status line and counts the presses of the Count button.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct StatusLine {
    count_presses: u32,
}

/// Marks the Reset button.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct ResetButton;

/// Registers the sliders and buttons scene.
pub fn register(app: &mut App) {
    app.register_saved_component::<PitchSlider>()
        .register_saved_component::<StatusLine>()
        .register_saved_component::<ResetButton>()
        .add_systems(OnEnter(SCREEN), spawn_widgets)
        .add_observer(show_slider_value)
        .add_observer(react_to_button);
}

/// The Mix slider's own skin: a diamond handle in orange, so it stands out from the track in
/// every look.
fn mix_skin() -> SliderSkin {
    let orange = CellPaint::foreground(Color::srgb(1.0, 0.55, 0.1));
    SliderSkin::default()
        .with_handle('♦')
        .with_snap_pull(1.5)
        .with_handle_paint(WidgetLook::Normal, orange)
        .with_handle_paint(WidgetLook::Hovered, orange)
        .with_handle_paint(WidgetLook::Pressed, orange)
        .with_handle_paint(WidgetLook::Focused, orange)
}

fn spawn_widgets(mut commands: Commands) {
    commands.spawn((
        Name::new(NAME),
        Terminal::new(TERMINAL_CELLS, TEXT_FONT),
        FitToWindow::new(TERMINAL_CELLS),
        DemoScreenContent,
        Saved,
        children![
            (GridLabel::new(INSTRUCTIONS_TEXT), Panel::new(INSTRUCTIONS)),
            (
                PitchSlider,
                GridSlider::new("Pitch", 0.0..=200.0, PITCH_START)
                    .with_step(1.0)
                    .with_snap_points([0.0, 100.0]),
                Panel::new(PITCH),
            ),
            (
                Name::new("Gain slider"),
                GridSlider::new("Gain", 0.0..=1.0, 0.25)
                    .with_step(0.01)
                    .with_snap_points([0.5]),
                Panel::new(GAIN),
            ),
            (
                GridSlider::new("Mix (own skin)", 0.0..=1.0, 0.5),
                mix_skin(),
                Panel::new(MIX),
            ),
            (
                ResetButton,
                GridButton::new("Reset pitch"),
                Panel::new(RESET_BUTTON),
            ),
            (GridButton::new("Count"), Panel::new(COUNT_BUTTON)),
            (
                Name::new("Status line"),
                StatusLine::default(),
                GridLabel::new("Move a slider or press a button."),
                Panel::new(STATUS),
            ),
        ],
    ));
}

/// Shows the value a slider reports, once per change.
fn show_slider_value(
    changed: On<ValueChanged<f32>>,
    sliders: Query<&GridSlider>,
    mut status: Query<&mut GridLabel, With<StatusLine>>,
) {
    if !changed.is_original() {
        return;
    }
    let Ok(slider) = sliders.get(changed.widget) else {
        return;
    };
    for mut label in &mut status {
        label.set_text(format!("{} is now {}", slider.label(), slider.readout()));
    }
}

/// Reset sets the pitch back; Count counts. Both are buttons, told apart by their markers.
fn react_to_button(
    pressed: On<ButtonPressed>,
    resets: Query<(), With<ResetButton>>,
    mut pitch: Query<(Entity, &mut GridSlider), With<PitchSlider>>,
    mut status: Query<(&mut GridLabel, &mut StatusLine)>,
    mut commands: Commands,
) {
    if !pressed.is_original() {
        return;
    }
    if resets.contains(pressed.widget) {
        // `set_value` is silent, so the reset tells the observers itself.
        for (entity, mut slider) in &mut pitch {
            slider.set_value(PITCH_START);
            commands.trigger(ValueChanged {
                widget: entity,
                value: slider.value(),
            });
        }
        return;
    }
    for (mut label, mut line) in &mut status {
        line.count_presses += 1;
        let times = if line.count_presses == 1 {
            "time"
        } else {
            "times"
        };
        label.set_text(format!("Count pressed {} {times}.", line.count_presses));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_widgets_fit_in_the_terminal() {
        for rectangle in [PITCH, GAIN, MIX, RESET_BUTTON, COUNT_BUTTON, STATUS] {
            assert!(rectangle.bottom() < TERMINAL_CELLS.y.cast_signed());
            assert!(rectangle.right() < TERMINAL_CELLS.x.cast_signed());
        }
    }
}
