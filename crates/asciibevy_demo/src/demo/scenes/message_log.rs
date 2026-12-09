//! A roguelike message log as one roguelike writer would build it: a framed 8 by 16 log panel
//! at the bottom of one `Terminal`, with an instruction line above it. Space adds the next combat
//! message and C clears the log. The newest message sits on the bottom row, and old rows scroll
//! off the top.
//!
//! Mocks caller task R1 (the log part: the last few messages, newest at the bottom, colored names
//! and numbers, long messages that wrap, and equal messages in a row merged into "(x2)").
//!
//! Where this differs from the dream code, and why:
//! - The messages come from a fixed list in order, not from combat, so the drive scripts repeat
//!   exactly. A game would call `log.push_or_repeat(...)` from its combat systems.
//! - The panel gets its rectangle from a constant of the 80 by 45 terminal, and no `GridFont` is
//!   set on it because the `Terminal` gives its panels its own font.
//! - `FitToWindow` scales and centers the terminal, because the demo app owns the camera.

use asciibevy::save_state::SaveStateAppExt;
use asciibevy_ui::prelude::*;
use bevy::{input::common_conditions::input_just_pressed, prelude::*};

use crate::demo::{DemoScene, DemoScreen, DemoScreenContent};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::MessageLog);
const NAME: &str = "Message log";
const TEXT_FONT: GridFont = GridFont::SAIKSISTT_8X16;
const TERMINAL_CELLS: UVec2 = UVec2::new(80, 45);
/// The log panel: a frame around five message rows, at the bottom of the terminal.
const LOG_AREA: CellRectangle = CellRectangle::new(1, 37, 78, 7);
/// The messages the log keeps. The panel shows five rows, so wrapped messages scroll older ones
/// off sooner.
const LOG_CAPACITY: usize = 5;
const INSTRUCTIONS: CellRectangle = CellRectangle::new(1, 3, 78, 1);
const INSTRUCTIONS_TEXT: &str = "Space: add a message   C: clear the log   Escape: back";
const BASE_BACKGROUND: Color = Color::srgb(0.05, 0.05, 0.09);
const BASE_FILL: Cell = Cell::new(' ', Color::WHITE, BASE_BACKGROUND);
const INSTRUCTIONS_PAINT: CellPaint = CellPaint::new(Color::srgb(0.7, 0.7, 0.75), BASE_BACKGROUND);
/// The combat messages that Space adds, in this order, then again from the first. The first two
/// are equal, so the log merges them into "(x2)". The sixth is long enough to wrap in the 76 cells
/// inside the frame.
const MESSAGES: [&str; 9] = [
    "[red]Goblin[/] hits you for [yellow]3[/] damage.",
    "[red]Goblin[/] hits you for [yellow]3[/] damage.",
    "You hit the [red]Goblin[/] for [yellow]5[/] damage.",
    "The [red]Goblin[/] dies.",
    "[green]Healing potion[/] restores [yellow]8[/] hit points.",
    "The [red]Orc chieftain[/] roars, swings a spiked club in a wide arc, and hits you for \
     [yellow]12[/] damage; you stagger back against the cold stone wall.",
    "You pick up [yellow]14[/] gold coins.",
    "[red]Bat[/] bites you for [yellow]2[/] damage.",
    "You hit the [red]Bat[/] for [yellow]4[/] damage; it flutters away into the dark corridors of \
     the dungeon and you lose sight of it.",
];

/// Marks the terminal that holds the whole scene.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct Screen;

/// Which message of `MESSAGES` Space adds next. It is the scene's own "random" source: a fixed
/// order, so the drive scripts repeat.
#[derive(Component, Reflect, Default, Debug, PartialEq, Eq)]
#[reflect(Component, Default)]
struct MessageScript {
    next: usize,
}

/// Registers the message log scene.
pub fn register(app: &mut App) {
    app.register_saved_component::<Screen>()
        .register_saved_component::<MessageScript>()
        .add_systems(OnEnter(SCREEN), spawn_message_log)
        .add_systems(
            Update,
            (
                add_next_message.run_if(input_just_pressed(KeyCode::Space)),
                clear_log.run_if(input_just_pressed(KeyCode::KeyC)),
                draw_instructions,
            )
                .chain()
                .run_if(in_state(SCREEN)),
        );
}

fn spawn_message_log(mut commands: Commands) {
    commands.spawn((
        Name::new(NAME),
        Screen,
        MessageScript::default(),
        Terminal::new(TERMINAL_CELLS, TEXT_FONT),
        FitToWindow::new(TERMINAL_CELLS),
        DemoScreenContent,
        Saved,
        children![(
            Name::new(format!("{NAME} text")),
            Panel::new(LOG_AREA).with_frame(LineStyle::Single),
            TextLog::new(LOG_CAPACITY),
        )],
    ));
}

/// Pushes the next message of the list, then moves on to the one after it.
fn add_next_message(mut script: Single<&mut MessageScript>, mut log: Single<&mut TextLog>) {
    log.push_or_repeat(MESSAGES[script.next % MESSAGES.len()]);
    script.next = (script.next + 1) % MESSAGES.len();
}

fn clear_log(mut log: Single<&mut TextLog>) {
    log.clear();
}

/// Draws what is on the terminal itself, under the panel: the background and the instructions.
fn draw_instructions(mut screen: Single<GridWriter, With<Screen>>) {
    screen.clear(BASE_FILL);
    screen.write_row(INSTRUCTIONS, 0, INSTRUCTIONS_TEXT, INSTRUCTIONS_PAINT);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_message_parses_without_problems() {
        for message in MESSAGES {
            assert!(StyledText::new(message).problems().is_empty(), "{message}");
        }
    }

    #[test]
    fn some_messages_wrap_in_the_log_panel() {
        let inner_width = LOG_AREA.width as usize - 2;
        let wrapping = MESSAGES
            .iter()
            .filter(|message| StyledText::new(message).plain_text().chars().count() > inner_width)
            .count();
        assert!(wrapping >= 2);
    }

    #[test]
    fn the_log_panel_fits_in_the_terminal_below_the_instructions() {
        assert!(LOG_AREA.bottom() < TERMINAL_CELLS.y.cast_signed());
        assert!(LOG_AREA.top() > INSTRUCTIONS.bottom());
    }
}
