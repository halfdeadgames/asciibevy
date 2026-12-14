//! A settings screen as a caller would build it: two checkboxes, a name text field, a disabled
//! checkbox, one checkbox with its own skin (its look covers only the mark, while the others
//! color the whole row), and a text field with an 8-column label (the other
//! field takes half of its row), plus a status line that shows the last event.
//!
//! Mocks the checkbox and text field part of caller task U2 (a settings screen; the slider, radio
//! group, and buttons of U2 come with other scenes) and, through the checkbox with its own skin,
//! caller task U5 (a widget restyled with the skin pattern).
//!
//! Where this differs from the dream code, and why:
//! - Values arrive as `ValueChanged<bool>` and `ValueChanged<String>` observers that write the
//!   status line. A game would store the values in its own settings resource instead.
//! - `FitToWindow` scales and centers the terminal, because the demo app owns the camera.

use asciibevy::save_state::SaveStateAppExt;
use asciibevy_ui::prelude::*;
use bevy::prelude::*;

use crate::demo::{DemoScene, DemoScreen, DemoScreenContent};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::SettingsScreen);
const NAME: &str = "Settings screen";
const TEXT_FONT: GridFont = GridFont::SAIKSISTT_8X16;
const TERMINAL_CELLS: UVec2 = UVec2::new(80, 24);
const INSTRUCTIONS: CellRectangle = CellRectangle::new(2, 2, 76, 1);
const INSTRUCTIONS_TEXT: &str =
    "Tab: next control   Space, Enter, or a click: toggle   Escape: back";
const SOUND_ROW: CellRectangle = CellRectangle::new(2, 5, 30, 1);
const FULLSCREEN_ROW: CellRectangle = CellRectangle::new(2, 7, 30, 1);
const NAME_ROW: CellRectangle = CellRectangle::new(2, 9, 40, 1);
const DISABLED_ROW: CellRectangle = CellRectangle::new(2, 11, 30, 1);
const OWN_SKIN_ROW: CellRectangle = CellRectangle::new(2, 13, 30, 1);
const SHORT_LABEL_ROW: CellRectangle = CellRectangle::new(2, 15, 40, 1);
const STATUS_ROW: CellRectangle = CellRectangle::new(2, 18, 76, 1);
const OWN_SKIN_PAINT: CellPaint = CellPaint::new(Color::BLACK, Color::srgb(0.9, 0.7, 0.2));

/// Marks the label that shows the last event.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct StatusLine;

/// Registers the settings screen scene.
pub fn register(app: &mut App) {
    app.register_saved_component::<StatusLine>()
        .add_systems(OnEnter(SCREEN), spawn_settings)
        .add_observer(show_flag_change)
        .add_observer(show_text_change);
}

fn spawn_settings(mut commands: Commands) {
    commands.spawn((
        Name::new(NAME),
        Terminal::new(TERMINAL_CELLS, TEXT_FONT),
        FitToWindow::new(TERMINAL_CELLS),
        DemoScreenContent,
        Saved,
        children![
            (GridLabel::new(INSTRUCTIONS_TEXT), Panel::new(INSTRUCTIONS)),
            (
                Name::new("Sound checkbox"),
                GridCheckbox::new("Sound", true),
                Panel::new(SOUND_ROW),
            ),
            (
                Name::new("Fullscreen checkbox"),
                GridCheckbox::new("Fullscreen", false),
                Panel::new(FULLSCREEN_ROW),
            ),
            (
                Name::new("Name field"),
                GridTextField::new("Name", "Ada"),
                Panel::new(NAME_ROW),
            ),
            (
                Name::new("Disabled checkbox"),
                GridCheckbox::new("Disabled option", true),
                WidgetDisabled,
                Panel::new(DISABLED_ROW),
            ),
            (
                Name::new("Own skin checkbox"),
                GridCheckbox::new("Own skin", true),
                CheckboxSkin::default()
                    .with_checked_mark('X')
                    .with_brackets('(', ')')
                    .with_look_area(CheckboxLookArea::MarkOnly)
                    .with_paint(WidgetLook::Normal, OWN_SKIN_PAINT),
                Panel::new(OWN_SKIN_ROW),
            ),
            (
                Name::new("Short label field"),
                GridTextField::new("ID", "42").with_label_width(8),
                Panel::new(SHORT_LABEL_ROW),
            ),
            (
                Name::new("Status line"),
                GridLabel::new("Last change: none"),
                StatusLine,
                Panel::new(STATUS_ROW),
            ),
        ],
    ));
}

fn show_flag_change(
    changed: On<ValueChanged<bool>>,
    names: Query<&Name>,
    mut status: Query<&mut GridLabel, With<StatusLine>>,
) -> Result {
    if !changed.is_original() {
        return Ok(());
    }
    let name = names.get(changed.widget)?;
    let state = if changed.value { "on" } else { "off" };
    status
        .single_mut()?
        .set_text(format!("Last change: {name} is {state}"));
    Ok(())
}

fn show_text_change(
    changed: On<ValueChanged<String>>,
    names: Query<&Name>,
    mut status: Query<&mut GridLabel, With<StatusLine>>,
) -> Result {
    if !changed.is_original() {
        return Ok(());
    }
    let name = names.get(changed.widget)?;
    status.single_mut()?.set_text(format!(
        "Last change: {name} is now [yellow]{}[/]",
        StyledText::escape(&changed.value)
    ));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_row_fits_in_the_terminal() {
        for row in [
            INSTRUCTIONS,
            SOUND_ROW,
            FULLSCREEN_ROW,
            NAME_ROW,
            DISABLED_ROW,
            OWN_SKIN_ROW,
            SHORT_LABEL_ROW,
            STATUS_ROW,
        ] {
            assert!(row.bottom() < TERMINAL_CELLS.y.cast_signed());
            assert!(row.right() < TERMINAL_CELLS.x.cast_signed());
        }
    }
}
