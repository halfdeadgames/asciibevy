//! Scrollbars as a caller would use them: a long log in a window, a vertical bar that scrolls its
//! rows and a horizontal bar that scrolls its columns. Their thumbs glide by pixels; the list
//! itself steps by whole rows and columns.
//!
//! Mocks caller task U1 (a roguelike writer's long message log that scrolls, with a scrollbar
//! beside it) and caller task U5 (a custom widget writer who builds a compound out of the
//! library's pieces: the log window below is a small compound that owns its vertical bar as a
//! `PartOf` part, handles the keys itself, pushes its first row into the bar, and hears the
//! bar's drags, wheel turns, and clicks through the compound's `ValueChanged<usize>` path).
//!
//! Where this differs from the dream code, and why:
//! - The log lines are made up from their row number instead of a real message list. The log
//!   window keeps the first row, the horizontal bar keeps the first column, and a savestate keeps
//!   both.
//! - `FitToWindow` scales and centers the terminal, because the demo app owns the camera.

use asciibevy::save_state::SaveStateAppExt;
use asciibevy_ui::prelude::*;
use bevy::{
    input::{
        ButtonState,
        keyboard::{Key, KeyboardInput},
    },
    prelude::*,
};

use crate::demo::{DemoScene, DemoScreen, DemoScreenContent};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::Scrollbars);
const NAME: &str = "Scrollbars";
const TEXT_FONT: GridFont = GridFont::SAIKSISTT_8X16;
const TERMINAL_CELLS: UVec2 = UVec2::new(80, 24);
const INSTRUCTIONS: CellRectangle = CellRectangle::new(2, 2, 76, 1);
const INSTRUCTIONS_TEXT: &str = "Drag a thumb, click a track, use the wheel, or Tab then keys";
const LOG_LEFT: i32 = 2;
const LOG_TOP: i32 = 4;
const VISIBLE_ROWS: u32 = 12;
const VISIBLE_COLUMNS: u32 = 60;
const TOTAL_ROWS: usize = 200;
const TOTAL_COLUMNS: usize = 140;
const LOG_WINDOW: CellRectangle =
    CellRectangle::new(LOG_LEFT, LOG_TOP, VISIBLE_COLUMNS, VISIBLE_ROWS);
const VERTICAL_BAR: CellRectangle = CellRectangle::new(63, 4, 1, VISIBLE_ROWS);
const HORIZONTAL_BAR: CellRectangle = CellRectangle::new(2, 16, VISIBLE_COLUMNS, 1);
const STATUS: CellRectangle = CellRectangle::new(2, 19, 76, 1);
const FILLER: &str = " the quick brown fox jumps over the lazy dog |";

/// The compound: a log window that keeps the first visible row, takes the focus, and handles its
/// own keys. Its vertical scrollbar is a part of it.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
#[require(Focusable)]
struct LogWindow {
    first_row: usize,
}

impl LogWindow {
    /// The first row after `rows` further on (negative for back), kept inside the log.
    fn moved_by(&self, rows: isize) -> usize {
        self.first_row
            .saturating_add_signed(rows)
            .min(TOTAL_ROWS - VISIBLE_ROWS as usize)
    }
}

/// Marks the vertical bar, the part of the log window.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct VerticalBar;

/// Marks the horizontal bar, a bar on its own.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct HorizontalBar;

/// Marks the status line.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct StatusLine;

/// Marks one row of the log window, counted from the top of the window.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct LogRow(usize);

/// Registers the scrollbars scene.
pub fn register(app: &mut App) {
    app.register_saved_component::<LogWindow>()
        .register_saved_component::<VerticalBar>()
        .register_saved_component::<HorizontalBar>()
        .register_saved_component::<StatusLine>()
        .register_saved_component::<LogRow>()
        .add_systems(OnEnter(SCREEN), spawn_widgets)
        .add_observer(hear_the_bar)
        .add_systems(
            Update,
            (read_log_keys, push_first_row)
                .chain()
                .before(ScrollbarSystems)
                .run_if(in_state(SCREEN)),
        )
        .add_systems(
            Update,
            show_log.after(ScrollbarSystems).run_if(in_state(SCREEN)),
        );
}

fn spawn_widgets(mut commands: Commands) {
    let terminal = commands
        .spawn((
            Name::new(NAME),
            Terminal::new(TERMINAL_CELLS, TEXT_FONT),
            FitToWindow::new(TERMINAL_CELLS),
            DemoScreenContent,
            Saved,
            children![
                (GridLabel::new(INSTRUCTIONS_TEXT), Panel::new(INSTRUCTIONS)),
                (
                    Name::new("Horizontal bar"),
                    HorizontalBar,
                    GridScrollbar::horizontal(TOTAL_COLUMNS, VISIBLE_COLUMNS as usize),
                    Panel::new(HORIZONTAL_BAR),
                ),
                (
                    Name::new("Status line"),
                    StatusLine,
                    GridLabel::new(""),
                    Panel::new(STATUS),
                ),
            ],
        ))
        .id();
    let log = commands
        .spawn((
            Name::new("Log window"),
            LogWindow::default(),
            Panel::new(LOG_WINDOW),
            Saved,
            ChildOf(terminal),
        ))
        .id();
    commands.spawn((
        Name::new("Vertical bar"),
        VerticalBar,
        GridScrollbar::vertical(TOTAL_ROWS, VISIBLE_ROWS as usize),
        PartOf(log),
        Panel::new(VERTICAL_BAR),
        Saved,
        ChildOf(terminal),
    ));
    for row in 0..VISIBLE_ROWS {
        let top = LOG_TOP + row.cast_signed();
        commands.spawn((
            Name::new(format!("Log row {row}")),
            LogRow(row as usize),
            GridLabel::new(""),
            Panel::new(CellRectangle::new(LOG_LEFT, top, VISIBLE_COLUMNS, 1)),
            ChildOf(terminal),
        ));
    }
}

/// The log window hears its bar: the event bubbles from the part to the compound along `PartOf`,
/// and at the compound's hop `widget` is the log window and `original_event_target()` is the bar
/// that changed. The horizontal bar is no part of it, so its events are none of the window's
/// business.
fn hear_the_bar(
    changed: On<ValueChanged<usize>>,
    mut logs: Query<&mut LogWindow>,
    vertical_bars: Query<(), With<VerticalBar>>,
) {
    let Ok(mut log) = logs.get_mut(changed.widget) else {
        // The part's own hop, or another widget altogether.
        return;
    };
    if vertical_bars.contains(changed.original_event_target()) && log.first_row != changed.value {
        log.first_row = changed.value;
    }
}

/// The keys of the focused log window: the bar is a part, so it never reads keys itself.
fn read_log_keys(
    mut keys: MessageReader<KeyboardInput>,
    focus: Res<Focus>,
    mut logs: Query<&mut LogWindow, Without<WidgetDisabled>>,
) {
    // Most of the time the focus is on something else, or nothing.
    let Some(widget) = focus.current() else {
        return;
    };
    let Ok(mut log) = logs.get_mut(widget) else {
        return;
    };
    let page = VISIBLE_ROWS as isize;
    for key in keys.read() {
        if key.state != ButtonState::Pressed {
            continue;
        }
        let target = match key.logical_key {
            Key::ArrowUp => log.moved_by(-1),
            Key::ArrowDown => log.moved_by(1),
            Key::PageUp => log.moved_by(-page),
            Key::PageDown => log.moved_by(page),
            Key::Home => 0,
            Key::End => log.moved_by(isize::MAX),
            _ => continue,
        };
        if target != log.first_row {
            log.first_row = target;
        }
    }
}

/// Pushes the window's first row into its bar. While the thumb is dragged, `set_position` does
/// nothing, so this cannot fight the pointer.
fn push_first_row(
    logs: Query<(&LogWindow, &Parts)>,
    mut bars: Query<&mut GridScrollbar, With<VerticalBar>>,
) {
    for (log, parts) in &logs {
        for part in parts.iter() {
            if let Ok(mut bar) = bars.get_mut(part) {
                bar.set_if_changed(|bar| bar.set_position(log.first_row));
            }
        }
    }
}

/// One line of the log, cut to the window that starts at `first_column`.
fn log_line(row: usize, first_column: usize) -> String {
    format!("Line {:03} |", row + 1)
        .chars()
        .chain(FILLER.chars().cycle())
        .skip(first_column)
        .take(VISIBLE_COLUMNS as usize)
        .collect()
}

/// Shows the part of the log that the window and the horizontal bar point at, and says which
/// part it is.
fn show_log(
    log: Query<Ref<LogWindow>>,
    horizontal: Query<Ref<GridScrollbar>, With<HorizontalBar>>,
    mut rows: Query<(&LogRow, &mut GridLabel), Without<StatusLine>>,
    mut status: Query<&mut GridLabel, With<StatusLine>>,
) -> Result {
    let log = log.single()?;
    let horizontal = horizontal.single()?;
    if !(log.is_changed() || horizontal.is_changed()) {
        return Ok(());
    }
    let (first_row, first_column) = (log.first_row, horizontal.position());
    for (row, mut label) in &mut rows {
        label.set_if_changed(|label| label.set_text(log_line(first_row + row.0, first_column)));
    }
    for mut label in &mut status {
        label.set_if_changed(|label| {
            label.set_text(format!(
                "Rows {} to {} of {}   Columns {} to {} of {}",
                first_row + 1,
                first_row + VISIBLE_ROWS as usize,
                TOTAL_ROWS,
                first_column + 1,
                first_column + VISIBLE_COLUMNS as usize,
                TOTAL_COLUMNS,
            ))
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_widgets_fit_in_the_terminal() {
        for rectangle in [LOG_WINDOW, VERTICAL_BAR, HORIZONTAL_BAR, STATUS] {
            assert!(rectangle.bottom() < TERMINAL_CELLS.y.cast_signed());
            assert!(rectangle.right() < TERMINAL_CELLS.x.cast_signed());
        }
    }

    #[test]
    fn a_log_line_is_one_window_wide_and_starts_at_its_column() {
        assert!(log_line(103, 0).starts_with("Line 104 |"));
        assert_eq!(log_line(0, 0).chars().count(), VISIBLE_COLUMNS as usize);
        assert!(log_line(0, 10).starts_with(&FILLER[..1]));
    }

    #[test]
    fn the_window_stays_inside_the_log() {
        let window = LogWindow { first_row: 5 };
        assert_eq!(window.moved_by(-10), 0);
        assert_eq!(
            window.moved_by(isize::MAX),
            TOTAL_ROWS - VISIBLE_ROWS as usize
        );
    }
}
