//! Drop-downs as a caller would use them: a short list, a long list that scrolls, and one at the
//! bottom edge of the terminal whose list opens upward, with a status line that shows the last
//! choice the user made.
//!
//! Mocks the settings screen of caller task U2 (a labeled choice among a few options, here a
//! language) and the voice tuner of caller task U5 (a custom screen that lists voices and reacts to
//! `ValueChanged<usize>`).
//!
//! Where this differs from the dream code, and why:
//! - The status line is updated by one global observer of `ValueChanged<usize>`, because the
//!   drop-downs are spawned with `children!` and carry no observer of their own.
//! - Escape closes an open list first: the menu's go-back system waits while any widget has
//!   `WantsEscape`.
//! - `FitToWindow` scales and centers the terminal, because the demo app owns the camera.

use asciibevy::save_state::SaveStateAppExt;
use asciibevy_ui::prelude::*;
use bevy::prelude::*;

use crate::demo::{DemoScene, DemoScreen, DemoScreenContent};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::DropDowns);
const NAME: &str = "Drop-downs";
const TEXT_FONT: GridFont = GridFont::SAIKSISTT_8X16;
const TERMINAL_CELLS: UVec2 = UVec2::new(80, 24);
const INSTRUCTIONS: CellRectangle = CellRectangle::new(2, 2, 76, 1);
const INSTRUCTIONS_TEXT: &str =
    "Click or Enter: open   Up, Down, Enter: pick   Escape: close, then back";
const LANGUAGE: CellRectangle = CellRectangle::new(2, 5, 40, 1);
const VOICE: CellRectangle = CellRectangle::new(2, 8, 40, 1);
const QUALITY: CellRectangle = CellRectangle::new(2, 22, 40, 1);
const STATUS: CellRectangle = CellRectangle::new(2, 12, 76, 1);
const LANGUAGES: [&str; 4] = ["English", "Mumble", "Elvish", "Orcish"];
const VOICES: [&str; 14] = [
    "Alto",
    "Baritone",
    "Bass",
    "Contralto",
    "Falsetto",
    "Mezzo",
    "Soprano",
    "Tenor",
    "Treble",
    "Whisper",
    "Growl",
    "Squeak",
    "Drone",
    "Chime",
];
const QUALITIES: [&str; 3] = ["Low", "Medium", "High"];

/// Marks the label that shows the last choice.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct StatusLine;

/// Registers the drop-downs scene.
pub fn register(app: &mut App) {
    app.register_saved_component::<StatusLine>()
        .add_systems(OnEnter(SCREEN), spawn_drop_downs)
        .add_observer(show_choice);
}

fn spawn_drop_downs(mut commands: Commands) {
    commands.spawn((
        Name::new(NAME),
        Terminal::new(TERMINAL_CELLS, TEXT_FONT),
        FitToWindow::new(TERMINAL_CELLS),
        DemoScreenContent,
        Saved,
        children![
            (GridLabel::new(INSTRUCTIONS_TEXT), Panel::new(INSTRUCTIONS)),
            (
                // Prefers up, but there is no room above row 5, so the list flips below.
                GridDropDown::new("Language", LANGUAGES, 0).with_open_direction(OpenDirection::Up),
                Panel::new(LANGUAGE),
            ),
            (
                GridDropDown::new("Voice", VOICES, 3).with_maximum_visible_rows(6),
                Panel::new(VOICE),
            ),
            (
                GridDropDown::new("Quality", QUALITIES, 1),
                Panel::new(QUALITY),
            ),
            (
                GridLabel::new("Nothing chosen yet"),
                StatusLine,
                Panel::new(STATUS),
            ),
        ],
    ));
}

/// Writes the user's choice on the status line. A global observer hears every drop-down, so a
/// widget that is not one of ours (or a scene without a status line) is simply not its business.
fn show_choice(
    changed: On<ValueChanged<usize>>,
    drop_downs: Query<&GridDropDown>,
    mut status: Query<&mut GridLabel, With<StatusLine>>,
) {
    let Ok(drop_down) = drop_downs.get(changed.widget) else {
        return;
    };
    let text = format!(
        "{} is now [yellow]{}[/] (number {})",
        drop_down.label(),
        drop_down.selected_text().unwrap_or(""),
        changed.value
    );
    for mut label in &mut status {
        label.set_text(text.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_widgets_fit_in_the_terminal_and_the_last_one_has_no_room_below() {
        for row in [LANGUAGE, VOICE, QUALITY, STATUS] {
            assert!(row.bottom() < TERMINAL_CELLS.y.cast_signed());
        }
        assert!(QUALITY.y + 1 + 3 + 2 > TERMINAL_CELLS.y.cast_signed());
        assert_eq!(VOICES.len(), 14);
    }
}
