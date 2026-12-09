//! A two-pane file browser as one text interface writer would build it: one `Terminal` drawn on
//! directly, two pane `Panel`s that each hold a `ListView` over a long list of fake file names, a
//! status bar `Panel`, a rename field, and a blinking prompt. Everything is in one 8 by 16 font.
//!
//! Mocks caller tasks T1 (two-pane file browser: two scrolling lists in titled boxes, one focused
//! pane, a selected row, and a rename field) and S1 (a blinking "press a key" prompt). The arrow
//! keys, Page Up, Page Down, Home, and End move the selection of the pane that has the keys
//! (`ActivePane`), Tab switches pane, the mouse wheel scrolls the pane under the pointer without
//! moving its selection (`CellScrolled`), and a click selects the row under it (`CellClicked`
//! and `ListView::row_at`). F2 starts renaming the selected file in a one-line field whose caret is
//! a `TextCaret`; Enter or F2 ends it. Key presses (repeats included) and IME commits come from the
//! `KeyboardInput` and `Ime` messages, so the field also takes CJK text, and a click in the field
//! moves the caret with `TextCaret::set_column`. The prompt and the caret blink through
//! `CellEffectZone`s; the caret sits on its own see-through panel, so hiding it never hides the
//! character under it, and its zone moves with the caret and restarts on every key press.
//!
//! The panels have no layout system: the panes are `PanelPlacement::in_stack()` with the header and
//! footer rows skipped and `left_part(1, 2)` or `right_part(1, 2)`, the status bar is the bottom
//! row, and the caret layer is the rename field (`skip_left_columns` past the label), so the
//! browser follows the window: `FitToWindow` with `filling` grows the terminal to every whole cell
//! of the window. A small system only fits what is not a panel: each list's visible rows (from its
//! pane's resolved rectangle) and the prompt's blink zone. The panels move in the same frame as the
//! resize, but the list rows are set in `Update` from the previous frame's rectangle, so they trail
//! a resize by one frame.
//! Text on the terminal's own grid is placed with the `CellRectangle` split helpers. The top two
//! rows stay empty, because the demo header covers them.
//!
//! Where this differs from the accepted dream code, and why:
//! - `Terminal::new(size, font)` takes a size, and `FitToWindow::new(minimum).filling(..)`
//!   replaces `FitWindow`, so the terminal has a minimum that always fits (one constant serves
//!   both). The click handlers read the clicked layer's own grid with `TerminalGrid::area()`.
//! - The panes are `Panel` layers (children of the terminal) with `PickEmptyCells`, not
//!   `GridRegion`s. Each pane draws in its own cells, so the wheel and click events arrive with the
//!   cell inside the pane and no pointer math is needed.
//! - The click and wheel observers are registered once and pick the pane by the event's layer,
//!   not attached to each pane entity: observers on an entity are lost when a savestate loads.
//! - Keys come from `KeyboardInput` messages, not `ButtonInput`, so held keys repeat and a
//!   character typed right after F2 is not lost. Tab moves an `ActivePane` marker.
//! - `ListView` gets its row count and window height with `set_row_count` and `set_visible_rows`
//!   each frame (from the pane's placed rectangle), so its `select_next()` and the other moves
//!   take no length.
//! - `TextStyle::inverted()` is `TextPaint::default().inverted()`. `draw_window` keeps each
//!   cell's colors, so the pane is filled with its colors first, and the pane that has the keys is
//!   framed with double lines and the other with single lines.
//! - The old scene's health bar is gone: with one font and no art layer it had nothing to do in a
//!   file browser.

use asciibevy::{TweenClock, save_state::SaveStateAppExt};
use asciibevy_ui::prelude::*;
use bevy::{
    input::{
        ButtonState,
        keyboard::{Key, KeyboardInput},
        mouse::MouseScrollUnit,
    },
    prelude::*,
    window::{Ime, PrimaryWindow},
};

use crate::demo::{DemoScene, DemoScreen, DemoScreenContent};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::FileBrowser);
const NAME: &str = "File browser";
const TEXT_FONT: GridFont = GridFont::SAIKSISTT_8X16;
/// The smallest terminal that always fits: the layout needs this much room.
const MINIMUM_CELLS: UVec2 = UVec2::new(120, 24);
/// Rows at the top that the demo header covers.
const HEADER_ROWS: u32 = 2;
/// The rows under the panes: hint, status and prompt, rename field, and status bar.
const FOOTER_ROWS: u32 = 4;
const STATUS_COLUMNS: u32 = 70;
const PROMPT: &str = "Press Enter to open";
const PROMPT_COLUMNS: u32 = 19;
const PROMPT_BLINK_SECONDS: f32 = 1.0;
const RENAME_LABEL: &str = "Rename:";
const RENAME_LABEL_COLUMNS: u32 = 8;
const RENAME_WIDTH: u32 = 40;
const CARET_BLINK_SECONDS: f32 = 1.0;
const CARET_TEXT: &str = "_";
const MAXIMUM_RENAME_CHARACTERS: usize = 64;
const BROWSE_HINT: &str = "Up, Down, PageUp, PageDown, Home, End: select   Tab: other pane   \
                           Wheel: scroll   F2: rename";
const EDIT_HINT: &str =
    "Type to edit, Left, Right, Home, End, Backspace, Delete   Enter or F2: done";
const BAR_TEXT: &str = " Files   Tab switch pane   F2 rename   Esc back to the menu";
/// Pixels that count as one wheel line when the pointer reports pixels.
const PIXELS_PER_WHEEL_LINE: f32 = 16.0;
const MAXIMUM_WHEEL_ROWS: f32 = 8.0;

const BASE_BACKGROUND: Color = Color::srgb(0.05, 0.05, 0.09);
const BASE_FILL: Cell = Cell::new(' ', Color::WHITE, BASE_BACKGROUND);
/// The fills for growing: the base grid, then every panel (the last fill repeats).
const FILLS: [Cell; 2] = [BASE_FILL, Cell::new(' ', Color::WHITE, Color::NONE)];
const PANE_PAINT: CellPaint =
    CellPaint::new(Color::srgb(0.85, 0.85, 0.9), Color::srgb(0.1, 0.1, 0.16));
const INACTIVE_SELECTION_PAINT: CellPaint =
    CellPaint::new(Color::WHITE, Color::srgb(0.3, 0.32, 0.45));
const BAR_PAINT: CellPaint =
    CellPaint::new(Color::srgb(0.85, 0.85, 0.9), Color::srgb(0.1, 0.1, 0.3));
const LABEL_PAINT: CellPaint = CellPaint::new(Color::srgb(0.7, 0.7, 0.75), BASE_BACKGROUND);
const PROMPT_PAINT: CellPaint =
    CellPaint::new(Color::srgb(1.0, 0.85, 0.3), Color::srgb(0.2, 0.15, 0.0));
const FIELD_PAINT: CellPaint = CellPaint::new(Color::WHITE, Color::srgb(0.12, 0.14, 0.22));
/// A yellow glyph with no background, so the field below shows through.
const CARET_PAINT: CellPaint = CellPaint::new(Color::srgb(1.0, 0.85, 0.3), Color::NONE);
const CARET_CLEAR_PAINT: CellPaint = CellPaint::new(Color::WHITE, Color::NONE);

const LEFT_FILE_COUNT: usize = 80;
const RIGHT_FILE_COUNT: usize = 50;
const STEMS: [&str; 8] = [
    "notes", "report", "archive", "photo", "budget", "readme", "invoice", "backup",
];
const EXTENSIONS: [&str; 5] = ["txt", "md", "zip", "png", "csv"];
const START_RENAME_TEXT: &str = "notes-00.txt";

/// Marks the terminal that holds the whole browser.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct Screen;

/// Which of the two panes a pane is.
#[derive(Reflect, Clone, Copy, Debug, Default, PartialEq, Eq)]
enum PaneSide {
    #[default]
    Left,
    Right,
}

impl PaneSide {
    const fn directory(self) -> &'static str {
        match self {
            Self::Left => "src",
            Self::Right => "backup",
        }
    }

    const fn name(self) -> &'static str {
        match self {
            Self::Left => "Left",
            Self::Right => "Right",
        }
    }

    const fn title(self) -> &'static str {
        match self {
            Self::Left => " Source ",
            Self::Right => " Backup ",
        }
    }

    const fn file_count(self) -> usize {
        match self {
            Self::Left => LEFT_FILE_COUNT,
            Self::Right => RIGHT_FILE_COUNT,
        }
    }
}

/// The fake file name at `index` of the `side` pane's list.
fn file_name(side: PaneSide, index: usize) -> String {
    format!(
        "{}/{}-{index:02}.{}",
        side.directory(),
        STEMS[index % STEMS.len()],
        EXTENSIONS[index % EXTENSIONS.len()]
    )
}

/// A pane: a list of file names. Its `ListView` keeps the selection and the scroll position.
#[derive(Component, Reflect, Debug)]
#[reflect(Component)]
#[require(ListView)]
struct Pane {
    side: PaneSide,
    entries: Vec<String>,
}

impl Pane {
    fn new(side: PaneSide) -> Self {
        Self {
            side,
            entries: (0..side.file_count())
                .map(|index| file_name(side, index))
                .collect(),
        }
    }
}

/// Marks the pane that has the keys.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct ActivePane;

/// Marks the one-row panel at the bottom.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct StatusBar;

/// Marks the see-through panel that holds only the caret of the rename field.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct CaretLayer;

/// Marks the zone that blinks the caret of the rename field.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct CaretZone;

/// Marks the zone that blinks the prompt.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct PromptZone;

/// The one-line rename field: its text, its caret, and whether it has the keys.
#[derive(Component, Reflect, Debug, PartialEq)]
#[reflect(Component, Default)]
struct RenameField {
    editing: bool,
    text: String,
    caret: TextCaret,
}

impl Default for RenameField {
    fn default() -> Self {
        Self {
            editing: false,
            text: START_RENAME_TEXT.to_owned(),
            caret: TextCaret::new(RENAME_WIDTH),
        }
    }
}

impl RenameField {
    /// F2 while browsing: the keys edit the field, with the caret at the end.
    fn start(&mut self) {
        self.editing = true;
        self.caret.end(&self.text);
    }

    /// A key pressed while renaming that is not a character.
    fn press_key(&mut self, key: KeyCode) {
        match key {
            KeyCode::ArrowLeft => self.caret.move_left(&self.text),
            KeyCode::ArrowRight => self.caret.move_right(&self.text),
            KeyCode::Home => self.caret.home(&self.text),
            KeyCode::End => self.caret.end(&self.text),
            KeyCode::Backspace => self.delete_before_caret(),
            KeyCode::Delete => self.delete_after_caret(),
            KeyCode::Enter | KeyCode::F2 => self.editing = false,
            _ => {}
        }
    }

    fn delete_before_caret(&mut self) {
        let index = self.caret.index();
        let before = self
            .text
            .get(..index)
            .and_then(|text| text.chars().next_back());
        if let Some(character) = before {
            let start = index - character.len_utf8();
            self.text.remove(start);
            self.caret.set_index(&self.text, start);
        }
    }

    fn delete_after_caret(&mut self) {
        let index = self.caret.index();
        if index < self.text.len() {
            self.text.remove(index);
            self.caret.set_index(&self.text, index);
        }
    }

    /// Types `text` at the caret, as long as the field stays under its length limit.
    fn insert_text(&mut self, text: &str) {
        let count = self.text.chars().count() + text.chars().count();
        if count > MAXIMUM_RENAME_CHARACTERS {
            return;
        }
        let index = self.caret.index();
        self.text.insert_str(index, text);
        self.caret.set_index(&self.text, index + text.len());
    }

    /// A click on `column` of the field: moves the caret there, but only while renaming.
    fn click_column(&mut self, column: u32) {
        if self.editing && column < RENAME_WIDTH {
            self.caret.set_column(&self.text, column);
        }
    }
}

/// Where the parts of the browser that are not panels go, in cells of the terminal: text drawn on
/// the terminal's own grid and the prompt's blink zone. The panels (the panes, the status bar, and
/// the caret layer) have a `PanelPlacement` instead.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BrowserLayout {
    hint: CellRectangle,
    status: CellRectangle,
    prompt: CellRectangle,
    rename_label: CellRectangle,
    rename_field: CellRectangle,
}

/// Splits the terminal's `area` into the footer rows under the panes. The rename field is also the
/// rectangle of the caret layer's `PanelPlacement`; the two must stay the same cells.
fn browser_layout(area: CellRectangle) -> BrowserLayout {
    let body = area.split_rows(HEADER_ROWS).1;
    let footer = body.split_rows(body.height.saturating_sub(FOOTER_ROWS)).1;
    let (status, prompt_room) = footer.row(1).split_columns(STATUS_COLUMNS);
    let (rename_label, field_room) = footer.row(2).split_columns(RENAME_LABEL_COLUMNS);
    BrowserLayout {
        hint: footer.row(0),
        status,
        prompt: prompt_room.split_columns(PROMPT_COLUMNS).0,
        rename_label,
        rename_field: field_room.split_columns(RENAME_WIDTH).0,
    }
}

/// The two panes sit side by side between the header and the footer rows.
fn pane_placement(side: PaneSide) -> PanelPlacement {
    let panes = PanelPlacement::in_stack()
        .skip_top_rows(HEADER_ROWS)
        .skip_bottom_rows(FOOTER_ROWS);
    match side {
        PaneSide::Left => panes.left_part(1, 2),
        PaneSide::Right => panes.right_part(1, 2),
    }
}

/// The caret layer covers the rename field: the third footer row, after the label.
fn caret_placement() -> PanelPlacement {
    PanelPlacement::in_stack()
        .skip_top_rows(HEADER_ROWS)
        .bottom_rows(FOOTER_ROWS)
        .skip_top_rows(2)
        .top_rows(1)
        .skip_left_columns(RENAME_LABEL_COLUMNS)
        .left_columns(RENAME_WIDTH)
}

/// Registers the file browser scene.
pub fn register(app: &mut App) {
    app.register_saved_component::<Screen>()
        .register_saved_component::<Pane>()
        .register_saved_component::<ActivePane>()
        .register_saved_component::<StatusBar>()
        .register_saved_component::<CaretLayer>()
        .register_saved_component::<CaretZone>()
        .register_saved_component::<PromptZone>()
        .register_saved_component::<RenameField>()
        .add_observer(scroll_pane)
        .add_observer(select_clicked_row)
        .add_observer(click_rename_field)
        .add_systems(OnEnter(SCREEN), spawn_file_browser)
        .add_systems(
            Update,
            (
                handle_input,
                switch_input_method,
                fit_lists_and_prompt,
                draw_panes,
                draw_status_bar,
                draw_screen,
                draw_caret_layer,
                place_caret_zone,
            )
                .chain()
                .run_if(in_state(SCREEN)),
        );
}

fn spawn_file_browser(mut commands: Commands) {
    commands.spawn((
        Name::new(NAME),
        Screen,
        RenameField::default(),
        Terminal::new(MINIMUM_CELLS, TEXT_FONT),
        FitToWindow::new(MINIMUM_CELLS).filling(&FILLS),
        DemoScreenContent,
        Saved,
        children![
            (
                Name::new(format!("{NAME} left")),
                Pane::new(PaneSide::Left),
                ActivePane,
                PickEmptyCells,
                pane_placement(PaneSide::Left),
            ),
            (
                Name::new(format!("{NAME} right")),
                Pane::new(PaneSide::Right),
                PickEmptyCells,
                pane_placement(PaneSide::Right),
            ),
            (
                Name::new(format!("{NAME} status")),
                StatusBar,
                PanelPlacement::in_stack().bottom_rows(1),
            ),
            // A see-through panel above the rest that holds only the caret, so hiding the caret
            // never hides the character under it. `OverlayLayer` lets clicks reach the terminal.
            (
                Name::new(format!("{NAME} caret")),
                CaretLayer,
                OverlayLayer,
                caret_placement(),
                children![(
                    Name::new(format!("{NAME} caret blink")),
                    // Empty until the rename starts; `place_caret_zone` moves it.
                    CellEffectZone::new(
                        CellRectangle::new(0, 0, 0, 0),
                        [CellEffect::blink(CARET_BLINK_SECONDS)]
                    ),
                    CaretZone,
                    Saved,
                )],
            ),
            (
                Name::new(format!("{NAME} prompt")),
                CellEffectZone::new(
                    CellRectangle::new(0, 0, 0, 0),
                    [CellEffect::blink(PROMPT_BLINK_SECONDS)]
                ),
                PromptZone,
                Saved,
            ),
        ],
    ));
}

/// Moves the selection of a pane for a navigation key.
fn navigate(list: &mut ListView, key: KeyCode) {
    match key {
        KeyCode::ArrowDown => list.select_next(),
        KeyCode::ArrowUp => list.select_previous(),
        KeyCode::PageDown => list.page_down(),
        KeyCode::PageUp => list.page_up(),
        KeyCode::Home => list.select_first(),
        KeyCode::End => list.select_last(),
        _ => {}
    }
}

/// Reads every key press in arrival order, key repeats included, so a held Backspace or arrow
/// keeps working and a character typed right after F2 is not lost. While renaming, Ctrl and Alt
/// chords type nothing, and IME commits (text composed by an input method, such as CJK) are
/// inserted at the caret.
fn handle_input(
    keys: Res<ButtonInput<KeyCode>>,
    mut inputs: MessageReader<KeyboardInput>,
    mut methods: MessageReader<Ime>,
    mut rename: Single<&mut RenameField, With<Screen>>,
    mut panes: Query<(Entity, &mut ListView), With<Pane>>,
    active_pane: Single<Entity, With<ActivePane>>,
    mut commands: Commands,
) -> Result {
    let mut active = *active_pane;
    let chord = keys.any_pressed([
        KeyCode::ControlLeft,
        KeyCode::ControlRight,
        KeyCode::AltLeft,
        KeyCode::AltRight,
    ]);
    for input in inputs.read() {
        if input.state != ButtonState::Pressed {
            continue;
        }
        if rename.editing {
            match &input.logical_key {
                Key::Character(text) if !chord => rename.insert_text(text.as_str()),
                Key::Space if !chord => rename.insert_text(" "),
                _ => rename.press_key(input.key_code),
            }
            continue;
        }
        match input.key_code {
            KeyCode::F2 => rename.start(),
            KeyCode::Tab => {
                // With two panes, the keys go to the one that does not have them.
                let mut next = active;
                for (entity, _) in &panes {
                    if entity == active {
                        commands.entity(entity).remove::<ActivePane>();
                    } else {
                        commands.entity(entity).insert(ActivePane);
                        next = entity;
                    }
                }
                active = next;
            }
            key => {
                let (_, mut list) = panes.get_mut(active)?;
                navigate(&mut list, key);
            }
        }
    }
    for method in methods.read() {
        if let Ime::Commit { value, .. } = method
            && rename.editing
        {
            rename.insert_text(value);
        }
    }
    Ok(())
}

/// Turns the window's input method on while the rename field has the keys.
fn switch_input_method(
    rename: Single<&RenameField, With<Screen>>,
    mut windows: Query<&mut Window, With<PrimaryWindow>>,
) -> Result {
    let mut window = windows.single_mut()?;
    if window.ime_enabled != rename.editing {
        window.ime_enabled = rename.editing;
    }
    Ok(())
}

/// The rows a wheel movement scrolls: a wheel turned away from the user (positive) scrolls up.
fn wheel_rows(unit: MouseScrollUnit, y: f32) -> isize {
    let lines = match unit {
        MouseScrollUnit::Line => y,
        MouseScrollUnit::Pixel => y / PIXELS_PER_WHEEL_LINE,
    };
    // No movement, or one that is not a number, scrolls nothing.
    if !lines.is_finite() || lines == 0.0 {
        return 0;
    }
    // A small movement still scrolls one row.
    let rows = (-lines).round();
    let rows = if rows == 0.0 { -lines.signum() } else { rows };
    rows.clamp(-MAXIMUM_WHEEL_ROWS, MAXIMUM_WHEEL_ROWS) as isize
}

/// Scrolls the pane under the pointer; the selection and the keys stay where they are.
fn scroll_pane(on: On<CellScrolled>, mut panes: Query<&mut ListView, With<Pane>>) {
    // The terminal and the status bar get wheel events too; they are no pane, which is normal.
    let Ok(mut list) = panes.get_mut(on.layer) else {
        return;
    };
    list.scroll_by(wheel_rows(on.unit, on.y));
}

/// Selects the clicked row and gives its pane the keys.
fn select_clicked_row(
    on: On<CellClicked>,
    mut panes: Query<(&TerminalGrid, &mut ListView), With<Pane>>,
    active_pane: Single<Entity, With<ActivePane>>,
    mut commands: Commands,
) {
    // Clicks on the terminal and the status bar are no pane's; ignoring them is normal.
    let Ok((grid, mut list)) = panes.get_mut(on.layer) else {
        return;
    };
    let Some(index) = list.row_at_cell(grid.area().inset(1), on.cell) else {
        return;
    };
    list.select(index);
    if *active_pane != on.layer {
        commands.entity(*active_pane).remove::<ActivePane>();
        commands.entity(on.layer).insert(ActivePane);
    }
}

/// A click in the rename field moves the caret, while renaming.
fn click_rename_field(
    on: On<CellClicked>,
    mut screens: Query<(&mut RenameField, &TerminalGrid), With<Screen>>,
) {
    // Clicks on the panes are not the terminal's; ignoring them is normal.
    let Ok((mut rename, grid)) = screens.get_mut(on.layer) else {
        return;
    };
    let field = browser_layout(grid.area()).rename_field;
    if field.contains(on.cell) {
        rename.click_column((on.cell.x - field.x).cast_unsigned());
    }
}

/// Tells each list how many rows it has and how many fit inside its frame, and moves the prompt's
/// blink zone. The panels place themselves, so this reads each pane's `Panel::rectangle()` as the
/// last `PostUpdate` resolved it. The panels follow a resize in that same `PostUpdate`, but this runs
/// in `Update`, so after a resize the lists' visible rows follow one frame later.
fn fit_lists_and_prompt(
    screen: Single<GridWriter, With<Screen>>,
    mut panes: Query<(&Pane, &Panel, &mut ListView)>,
    mut prompt_zone: Single<&mut CellEffectZone, With<PromptZone>>,
) {
    let layout = browser_layout(screen.area());
    for (pane, panel, mut list) in &mut panes {
        if list.row_count() != pane.entries.len() {
            list.set_row_count(pane.entries.len());
        }
        let visible_rows =
            usize::try_from(panel.rectangle().height.saturating_sub(2)).unwrap_or(usize::MAX);
        if list.visible_rows() != visible_rows {
            list.set_visible_rows(visible_rows);
        }
    }
    if prompt_zone.shape() != layout.prompt.into() {
        prompt_zone.set_shape(layout.prompt);
    }
}

/// Draws one pane on its own grid: a frame (double lines while it has the keys) and one row of
/// text per visible file. The selected row is inverted while the pane has the keys.
fn draw_pane(target: &mut impl DrawTarget, pane: &Pane, list: &ListView, has_keys: bool) {
    let area = target.area();
    target.fill_rectangle(area, ' ', PANE_PAINT);
    let style = if has_keys {
        LineStyle::Double
    } else {
        LineStyle::Single
    };
    target.draw_window(area, style, pane.side.title());
    let inner = area.inset(1);
    for (row, index) in list.visible() {
        let is_selected = list.selected() == Some(index);
        let marker = if is_selected { '>' } else { ' ' };
        let paint = match (is_selected, has_keys) {
            (true, true) => TextPaint::default().inverted(),
            (true, false) => TextPaint::from(INACTIVE_SELECTION_PAINT),
            (false, _) => TextPaint::default(),
        };
        // `fit_lists_and_prompt` keeps the list as long as the entries, so the index is in range.
        let text = format!("{marker} {}", pane.entries[index]);
        target.write_row(inner, row, &text, paint);
    }
}

fn draw_panes(mut panes: Query<(&Pane, &ListView, Has<ActivePane>, GridWriter)>) {
    for (pane, list, has_keys, mut writer) in &mut panes {
        draw_pane(&mut writer, pane, list, has_keys);
    }
}

/// Draws the status bar: its own colors, then the text with the colors swapped.
fn draw_bar(target: &mut impl DrawTarget) {
    let area = target.area();
    target.fill_rectangle(area, ' ', BAR_PAINT);
    target.write_row(area, 0, BAR_TEXT, TextPaint::default().inverted());
}

fn draw_status_bar(mut bar: Single<GridWriter, With<StatusBar>>) {
    draw_bar(&mut *bar);
}

/// The status line: which pane has the keys and which file is selected there.
fn status_text(pane: &Pane, list: &ListView) -> String {
    let selected = list
        .selected()
        .and_then(|index| pane.entries.get(index))
        .map_or("nothing", String::as_str);
    format!("{} pane, selected: {selected}", pane.side.name())
}

/// Draws what is on the terminal itself, under the panels: the hint, the status line, the prompt,
/// and the rename field.
fn draw_base(
    target: &mut impl DrawTarget,
    layout: &BrowserLayout,
    rename: &RenameField,
    status: &str,
) {
    target.clear(BASE_FILL);
    let hint = if rename.editing {
        EDIT_HINT
    } else {
        BROWSE_HINT
    };
    target.write_row(layout.hint, 0, hint, LABEL_PAINT);
    target.write_row(layout.status, 0, status, LABEL_PAINT);
    target.write_row(layout.prompt, 0, PROMPT, PROMPT_PAINT);
    target.write_row(layout.rename_label, 0, RENAME_LABEL, LABEL_PAINT);
    let (visible_text, _) = rename.caret.view(&rename.text);
    target.write_row(layout.rename_field, 0, visible_text, FIELD_PAINT);
}

fn draw_screen(
    mut screen: Single<GridWriter, With<Screen>>,
    rename: Single<&RenameField, With<Screen>>,
    active: Single<(&Pane, &ListView), With<ActivePane>>,
) {
    let layout = browser_layout(screen.area());
    let (pane, list) = *active;
    draw_base(&mut *screen, &layout, &rename, &status_text(pane, list));
}

/// Draws the caret on its own see-through panel: only the caret cell holds a glyph, so the blink
/// effect, which hides the glyph, never hides the text under it.
fn draw_caret(target: &mut impl DrawTarget, rename: &RenameField) {
    // Clear the row first, so the caret of an earlier frame never stays behind.
    target.write_row(target.area(), 0, "", CARET_CLEAR_PAINT);
    if rename.editing {
        let (_, caret_column) = rename.caret.view(&rename.text);
        target.write_truncated_text(
            TextLine::new(IVec2::new(caret_column.cast_signed(), 0), 1),
            CARET_TEXT,
            CARET_PAINT,
        );
    }
}

fn draw_caret_layer(
    rename: Single<&RenameField, With<Screen>>,
    mut caret: Single<GridWriter, With<CaretLayer>>,
) {
    draw_caret(&mut *caret, &rename);
}

/// Moves the caret's blink zone onto the caret cell, and restarts its blink on every key press so
/// the caret is shown while the user types.
fn place_caret_zone(
    keys: Res<ButtonInput<KeyCode>>,
    rename: Single<&RenameField, With<Screen>>,
    mut zone: Single<(&mut CellEffectZone, &TweenClock), With<CaretZone>>,
) {
    let (zone, clock) = &mut *zone;
    let rectangle = if rename.editing {
        let (_, caret_column) = rename.caret.view(&rename.text);
        CellRectangle::new(caret_column.cast_signed(), 0, 1, 1)
    } else {
        CellRectangle::new(0, 0, 0, 0)
    };
    if zone.shape() != rectangle.into() {
        zone.set_shape(rectangle);
    }
    if keys.get_just_pressed().next().is_some() {
        zone.set_start_seconds(clock.elapsed_seconds());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn canvas(width: u32, height: u32) -> GridCanvas {
        GridCanvas::new(width, height, Cell::default())
    }

    fn text_at(canvas: &GridCanvas, position: IVec2, length: i32) -> String {
        (position.x..position.x + length)
            .map(|x| {
                canvas
                    .get(IVec2::new(x, position.y))
                    .map_or('?', |cell| cell.glyph())
            })
            .collect()
    }

    fn list_of(count: usize, visible_rows: usize) -> ListView {
        ListView::new(count, visible_rows)
    }

    #[test]
    fn the_layout_splits_the_footer_rows() {
        let layout = browser_layout(CellRectangle::new(0, 0, 160, 45));
        assert_eq!(layout.hint, CellRectangle::new(0, 41, 160, 1));
        assert_eq!(layout.status, CellRectangle::new(0, 42, 70, 1));
        assert_eq!(layout.prompt, CellRectangle::new(70, 42, 19, 1));
        assert_eq!(layout.rename_label, CellRectangle::new(0, 43, 8, 1));
        assert_eq!(layout.rename_field, CellRectangle::new(8, 43, 40, 1));
    }

    #[test]
    fn a_terminal_too_small_for_the_footer_does_not_panic() {
        let layout = browser_layout(CellRectangle::new(0, 0, 10, 3));
        assert_eq!(layout.rename_field.height, 0);
    }

    #[test]
    fn the_prompt_width_is_the_prompt_length() {
        assert_eq!(PROMPT.chars().count(), PROMPT_COLUMNS as usize);
        assert_eq!(
            RENAME_LABEL.chars().count() + 1,
            RENAME_LABEL_COLUMNS as usize
        );
    }

    #[test]
    fn the_keys_move_the_selection_and_scroll_the_window() {
        let mut list = list_of(80, 37);
        navigate(&mut list, KeyCode::PageDown);
        assert_eq!(list.selected(), Some(37));
        assert_eq!(list.first_visible(), 1);
        navigate(&mut list, KeyCode::End);
        assert_eq!(list.selected(), Some(79));
        navigate(&mut list, KeyCode::Home);
        assert_eq!(list.selected(), Some(0));
        navigate(&mut list, KeyCode::ArrowDown);
        navigate(&mut list, KeyCode::ArrowDown);
        navigate(&mut list, KeyCode::ArrowUp);
        assert_eq!(list.selected(), Some(1));
        navigate(&mut list, KeyCode::KeyA);
        assert_eq!(list.selected(), Some(1));
    }

    #[test]
    fn the_wheel_scrolls_without_moving_the_selection() {
        assert_eq!(wheel_rows(MouseScrollUnit::Line, -3.0), 3);
        assert_eq!(wheel_rows(MouseScrollUnit::Line, 1.0), -1);
        assert_eq!(wheel_rows(MouseScrollUnit::Pixel, -4.0), 1);
        assert_eq!(wheel_rows(MouseScrollUnit::Line, 0.0), 0);
        assert_eq!(wheel_rows(MouseScrollUnit::Line, 100.0), -8);
    }

    #[test]
    fn a_drawn_pane_marks_the_selected_row_and_frames_the_pane_with_the_keys() {
        let pane = Pane::new(PaneSide::Left);
        let mut list = list_of(pane.entries.len(), 4);
        let mut active = canvas(30, 6);
        draw_pane(&mut active, &pane, &list, true);
        assert_eq!(text_at(&active, IVec2::new(1, 1), 15), "> src/notes-00.");
        assert_eq!(text_at(&active, IVec2::new(1, 2), 3), "  s");
        assert_eq!(active.get(IVec2::ZERO).map(Cell::glyph), Some('╔'));
        let mut idle = canvas(30, 6);
        draw_pane(&mut idle, &pane, &list, false);
        assert_eq!(idle.get(IVec2::ZERO).map(Cell::glyph), Some('┌'));
        list.select(5);
        let mut scrolled = canvas(30, 6);
        draw_pane(&mut scrolled, &pane, &list, true);
        assert_eq!(text_at(&scrolled, IVec2::new(1, 4), 16), "> src/readme-05.");
    }

    #[test]
    fn redrawing_an_inverted_selection_gives_the_same_cells() {
        let pane = Pane::new(PaneSide::Right);
        let list = list_of(pane.entries.len(), 4);
        let mut target = canvas(30, 6);
        draw_pane(&mut target, &pane, &list, true);
        let first = target.get(IVec2::new(2, 1)).copied();
        draw_pane(&mut target, &pane, &list, true);
        assert_eq!(target.get(IVec2::new(2, 1)).copied(), first);
        let selected = first.map(|cell| cell.background());
        assert_eq!(selected, PANE_PAINT.foreground_color());
    }

    #[test]
    fn a_click_picks_the_row_inside_the_frame() {
        let mut list = list_of(30, 4);
        list.scroll_by(5);
        let area = CellRectangle::new(0, 0, 20, 6).inset(1);
        assert_eq!(list.row_at_cell(area, IVec2::new(3, 1)), Some(5));
        assert_eq!(list.row_at_cell(area, IVec2::new(3, 4)), Some(8));
        // The frame, the cell under the last row, and cells outside the pane pick nothing.
        assert_eq!(list.row_at_cell(area, IVec2::new(3, 0)), None);
        assert_eq!(list.row_at_cell(area, IVec2::new(0, 2)), None);
        assert_eq!(list.row_at_cell(area, IVec2::new(19, 2)), None);
        assert_eq!(list.row_at_cell(area, IVec2::new(3, 5)), None);
        assert_eq!(list.row_at_cell(area, IVec2::new(25, 2)), None);
    }

    #[test]
    fn renaming_edits_the_text_at_the_caret() {
        let mut rename = RenameField::default();
        rename.start();
        assert!(rename.editing);
        assert_eq!(rename.caret.index(), START_RENAME_TEXT.len());
        rename.press_key(KeyCode::Backspace);
        rename.press_key(KeyCode::Home);
        rename.insert_text("x");
        assert_eq!(rename.text, "xnotes-00.tx");
        rename.press_key(KeyCode::Delete);
        assert_eq!(rename.text, "xotes-00.tx");
        rename.press_key(KeyCode::Enter);
        assert!(!rename.editing);
    }

    #[test]
    fn text_from_an_input_method_is_inserted_at_the_caret() {
        let mut rename = RenameField::default();
        rename.start();
        rename.press_key(KeyCode::Home);
        rename.insert_text("雨");
        assert_eq!(rename.text, "雨notes-00.txt");
        assert_eq!(rename.caret.index(), "雨".len());
    }

    #[test]
    fn a_click_in_the_field_moves_the_caret_only_while_renaming() {
        let mut rename = RenameField::default();
        rename.click_column(3);
        assert_eq!(rename.caret.index(), 0);
        rename.start();
        rename.click_column(3);
        assert_eq!(rename.caret.index(), 3);
        rename.click_column(30);
        assert_eq!(rename.caret.index(), START_RENAME_TEXT.len());
        rename.click_column(RENAME_WIDTH);
        assert_eq!(rename.caret.index(), START_RENAME_TEXT.len());
    }

    #[test]
    fn the_caret_cell_is_drawn_only_while_renaming() {
        let mut rename = RenameField::default();
        let mut overlay = canvas(RENAME_WIDTH, 1);
        draw_caret(&mut overlay, &rename);
        assert_eq!(overlay.get(IVec2::ZERO).map(Cell::glyph), Some(' '));
        rename.start();
        rename.press_key(KeyCode::Home);
        draw_caret(&mut overlay, &rename);
        let caret_cell = overlay.get(IVec2::ZERO).copied();
        assert_eq!(caret_cell.map(|cell| cell.glyph()), Some('_'));
        assert_eq!(
            caret_cell.map(|cell| cell.foreground()),
            CARET_PAINT.foreground_color()
        );
        // The rest of the overlay is empty and see-through.
        let neighbor = overlay.get(IVec2::X).copied();
        assert_eq!(neighbor.map(|cell| cell.glyph()), Some(' '));
        assert_eq!(neighbor.map(|cell| cell.background()), Some(Color::NONE));
        // Moving the caret leaves no old caret behind.
        rename.press_key(KeyCode::ArrowRight);
        draw_caret(&mut overlay, &rename);
        assert_eq!(overlay.get(IVec2::ZERO).map(Cell::glyph), Some(' '));
        assert_eq!(overlay.get(IVec2::X).map(Cell::glyph), Some('_'));
    }

    #[test]
    fn the_base_shows_the_field_text_the_status_and_the_prompt() {
        let layout = browser_layout(CellRectangle::new(0, 0, 160, 45));
        let rename = RenameField::default();
        let mut target = canvas(160, 45);
        draw_base(&mut target, &layout, &rename, "Left pane, selected: x");
        assert_eq!(text_at(&target, IVec2::new(0, 42), 12), "Left pane, s");
        assert_eq!(text_at(&target, IVec2::new(70, 42), 19), PROMPT);
        assert_eq!(text_at(&target, IVec2::new(0, 43), 7), RENAME_LABEL);
        assert_eq!(text_at(&target, IVec2::new(8, 43), 12), START_RENAME_TEXT);
    }

    #[test]
    fn the_status_names_the_pane_and_its_selected_file() {
        let pane = Pane::new(PaneSide::Right);
        let list = list_of(pane.entries.len(), 4);
        assert_eq!(
            status_text(&pane, &list),
            "Right pane, selected: backup/notes-00.txt"
        );
        assert_eq!(
            status_text(&pane, &ListView::new(0, 4)),
            "Right pane, selected: nothing"
        );
    }

    #[test]
    fn the_bar_text_is_drawn_inverted_on_the_bar_colors() {
        let mut target = canvas(40, 1);
        draw_bar(&mut target);
        let cell = target.get(IVec2::new(1, 0)).copied();
        assert_eq!(cell.map(|cell| cell.glyph()), Some('F'));
        assert_eq!(
            cell.map(|cell| cell.background()),
            BAR_PAINT.foreground_color()
        );
    }
}
