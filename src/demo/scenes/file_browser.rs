//! A two-pane file browser as one caller would build it: two titled boxes, each a `ListView` over
//! a long list of fake file names.
//!
//! Mocks caller tasks T1 (two-pane file browser: two scrolling lists in titled boxes, one focused
//! pane, a selected row, and a rename field) and S1 (a blinking "press a key" prompt). The arrow
//! keys, Page Up, Page Down, Home, and End move the selection in the focused pane, Tab switches
//! pane, and the mouse wheel scrolls the pane under the pointer without moving its selection
//! (`CellScrolled`), and a click selects the row under it (`CellClicked` and `ListView::row_at`).
//! F2 starts renaming the selected file in a one-line field whose caret is a `TextCaret`; Enter or
//! F2 ends it. The prompt and the caret blink through `CellEffectZone`s; the caret's zone moves
//! with the caret and restarts on every key press, so the caret shows while typing. The focused
//! pane's title is highlighted through the title paint of `draw_titled_box`. The health bar at
//! the bottom is only `draw_bar` and a label. Key presses (repeats included) and IME commits come
//! from the `KeyboardInput` and `Ime` messages, so the field also takes CJK text; a click in the
//! field moves the caret with `TextCaret::set_column`.
//!
//! The boxes and the bar sit on the 16 by 16 drawing layer; every word goes on the 8 by 16 text
//! layer above it, which has twice as many columns.

use asciibevy::{TweenClock, ZoneShape, prelude::*, save_state::SaveStateAppExt};
use bevy::{
    input::{
        ButtonState,
        keyboard::{Key, KeyboardInput},
        mouse::MouseScrollUnit,
    },
    prelude::*,
    window::{Ime, PrimaryWindow},
};

use crate::demo::{
    BAR_EMPTY, BAR_FILLED, BOX_FOREGROUND, DRAWING_FONT, DemoScene, DemoScreen, DemoScreenContent,
    SCENE_TOP_LEFT,
};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::FileBrowser);
const NAME: &str = "File browser";
const TEXT_FONT: GridFont = GridFont::SAIKSISTT_8X16;
const TEXT_COLUMNS_PER_ART_COLUMN: u32 = 2;
const ART_COLUMNS: u32 = 60;
const ROWS: u32 = 20;
const ART_BACKGROUND: Color = Color::srgb(0.07, 0.07, 0.12);
const ART_FILL: Cell = Cell::new(' ', Color::WHITE, ART_BACKGROUND);
const BORDER_PAINT: CellPaint = CellPaint::new(BOX_FOREGROUND, ART_BACKGROUND);
const FOCUSED_TITLE_PAINT: CellPaint = CellPaint::new(Color::BLACK, Color::srgb(1.0, 0.85, 0.3));

/// The boxes in drawing cells: each is 30 columns wide with 12 rows inside.
const LEFT_BOX: CellRectangle = CellRectangle::new(0, 0, 30, 14);
const RIGHT_BOX: CellRectangle = CellRectangle::new(30, 0, 30, 14);
const HEALTH_BAR: CellRectangle = CellRectangle::new(6, 19, 12, 1);
const HEALTH_FILL: f32 = 0.7;

/// Positions on the text layer, in text columns and rows.
const VISIBLE_ROWS: usize = 12;
const PANE_WIDTH: u32 = 56;
const LEFT_PANE: IVec2 = IVec2::new(2, 1);
const RIGHT_PANE: IVec2 = IVec2::new(62, 1);
/// The text column where the right box starts; a wheel cell left of it is over the left pane.
const SPLIT_COLUMN: i32 = 60;
const HINT_ROW: i32 = 15;
const STATUS_POSITION: IVec2 = IVec2::new(2, 16);
const STATUS_WIDTH: u32 = 70;
const PROMPT_POSITION: IVec2 = IVec2::new(82, 16);
const PROMPT: &str = "Press Enter to open";
const PROMPT_RECTANGLE: CellRectangle = CellRectangle::new(82, 16, 19, 1);
const PROMPT_BLINK_SECONDS: f32 = 1.0;
const RENAME_LABEL_POSITION: IVec2 = IVec2::new(2, 17);
const RENAME_LABEL: &str = "Rename:";
const RENAME_POSITION: IVec2 = IVec2::new(10, 17);
const RENAME_WIDTH: u32 = 40;
const CARET_BLINK_SECONDS: f32 = 1.0;
const MAXIMUM_RENAME_CHARACTERS: usize = 64;
const HEALTH_LABEL_POSITION: IVec2 = IVec2::new(2, 19);
const HEALTH_LABEL: &str = "HP 7/10";
const BROWSE_HINT: &str = "Up, Down, PageUp, PageDown, Home, End: select   Tab: other pane   \
                           Wheel: scroll   F2: rename";
const EDIT_HINT: &str =
    "Type to edit, Left, Right, Home, End, Backspace, Delete   Enter or F2: done";
/// Pixels that count as one wheel line when the pointer reports pixels.
const PIXELS_PER_WHEEL_LINE: f32 = 16.0;
const MAXIMUM_WHEEL_ROWS: f32 = 8.0;

const PANE_PAINT: CellPaint =
    CellPaint::new(Color::srgb(0.85, 0.85, 0.9), Color::srgb(0.1, 0.1, 0.16));
const FOCUSED_SELECTION_PAINT: CellPaint =
    CellPaint::new(Color::BLACK, Color::srgb(1.0, 0.85, 0.3));
const UNFOCUSED_SELECTION_PAINT: CellPaint =
    CellPaint::new(Color::WHITE, Color::srgb(0.3, 0.32, 0.45));
const LABEL_PAINT: CellPaint = CellPaint::new(Color::srgb(0.7, 0.7, 0.75), Color::NONE);
const PROMPT_PAINT: CellPaint =
    CellPaint::new(Color::srgb(1.0, 0.85, 0.3), Color::srgb(0.2, 0.15, 0.0));
const FIELD_BACKGROUND: Color = Color::srgb(0.12, 0.14, 0.22);
const FIELD_PAINT: CellPaint = CellPaint::new(Color::WHITE, FIELD_BACKGROUND);
const CARET_GLYPH: char = '_';
/// A yellow glyph with no background, so the text layer below shows through.
const CARET_PAINT: CellPaint = CellPaint::new(Color::srgb(1.0, 0.85, 0.3), Color::NONE);
const CARET_CLEAR_PAINT: CellPaint = CellPaint::new(Color::WHITE, Color::NONE);

const LEFT_FILE_COUNT: usize = 40;
const RIGHT_FILE_COUNT: usize = 26;
const STEMS: [&str; 8] = [
    "notes", "report", "archive", "photo", "budget", "readme", "invoice", "backup",
];
const EXTENSIONS: [&str; 5] = ["txt", "md", "zip", "png", "csv"];
const START_RENAME_TEXT: &str = "notes-00.txt";

/// Which of the two panes has the keys.
#[derive(Reflect, Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Pane {
    #[default]
    Left,
    Right,
}

impl Pane {
    const fn other(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }

    const fn directory(self) -> &'static str {
        match self {
            Self::Left => "src",
            Self::Right => "backup",
        }
    }

    const fn origin(self) -> IVec2 {
        match self {
            Self::Left => LEFT_PANE,
            Self::Right => RIGHT_PANE,
        }
    }

    const fn name(self) -> &'static str {
        match self {
            Self::Left => "Left",
            Self::Right => "Right",
        }
    }
}

/// The fake file name at `index` of `pane`'s list.
fn file_name(pane: Pane, index: usize) -> String {
    format!(
        "{}/{}-{index:02}.{}",
        pane.directory(),
        STEMS[index % STEMS.len()],
        EXTENSIONS[index % EXTENSIONS.len()]
    )
}

/// Everything the browser remembers. It sits on the text layer, which is saved.
#[derive(Component, Reflect, Debug, PartialEq)]
#[reflect(Component, Default)]
struct FileBrowser {
    left: ListView,
    right: ListView,
    focus: Pane,
    editing: bool,
    rename: String,
    caret: TextCaret,
}

impl Default for FileBrowser {
    fn default() -> Self {
        Self {
            left: ListView::new(LEFT_FILE_COUNT, VISIBLE_ROWS),
            right: ListView::new(RIGHT_FILE_COUNT, VISIBLE_ROWS),
            focus: Pane::Left,
            editing: false,
            rename: START_RENAME_TEXT.to_owned(),
            caret: TextCaret::new(RENAME_WIDTH),
        }
    }
}

impl FileBrowser {
    const fn list(&self, pane: Pane) -> &ListView {
        match pane {
            Pane::Left => &self.left,
            Pane::Right => &self.right,
        }
    }

    const fn list_mut(&mut self, pane: Pane) -> &mut ListView {
        match pane {
            Pane::Left => &mut self.left,
            Pane::Right => &mut self.right,
        }
    }

    /// A key pressed while browsing: the keys move the selection of the focused pane.
    fn press_browse_key(&mut self, key: KeyCode) {
        let focus = self.focus;
        match key {
            KeyCode::Tab => self.focus = focus.other(),
            KeyCode::ArrowDown => self.list_mut(focus).select_next(),
            KeyCode::ArrowUp => self.list_mut(focus).select_previous(),
            KeyCode::PageDown => self.list_mut(focus).page_down(),
            KeyCode::PageUp => self.list_mut(focus).page_up(),
            KeyCode::Home => self.list_mut(focus).select_first(),
            KeyCode::End => self.list_mut(focus).select_last(),
            KeyCode::F2 => {
                self.editing = true;
                self.caret.end(&self.rename);
            }
            _ => {}
        }
    }

    /// A key pressed while renaming: the keys edit the one-line field.
    fn press_edit_key(&mut self, key: KeyCode) {
        match key {
            KeyCode::ArrowLeft => self.caret.move_left(&self.rename),
            KeyCode::ArrowRight => self.caret.move_right(&self.rename),
            KeyCode::Home => self.caret.home(&self.rename),
            KeyCode::End => self.caret.end(&self.rename),
            KeyCode::Backspace => self.delete_before_caret(),
            KeyCode::Delete => self.delete_after_caret(),
            KeyCode::Enter | KeyCode::F2 => self.editing = false,
            _ => {}
        }
    }

    fn delete_before_caret(&mut self) {
        let index = self.caret.index();
        let before = self
            .rename
            .get(..index)
            .and_then(|text| text.chars().next_back());
        if let Some(character) = before {
            let start = index - character.len_utf8();
            self.rename.remove(start);
            self.caret.set_index(&self.rename, start);
        }
    }

    fn delete_after_caret(&mut self) {
        let index = self.caret.index();
        if index < self.rename.len() {
            self.rename.remove(index);
            self.caret.set_index(&self.rename, index);
        }
    }

    /// Types `text` at the caret, as long as the field stays under its length limit.
    fn insert_text(&mut self, text: &str) {
        let count = self.rename.chars().count() + text.chars().count();
        if count > MAXIMUM_RENAME_CHARACTERS {
            return;
        }
        let index = self.caret.index();
        self.rename.insert_str(index, text);
        self.caret.set_index(&self.rename, index + text.len());
    }

    /// A click on `cell` of the text layer: a click on a file row selects it and gives its pane
    /// the keys. Clicks anywhere else do nothing.
    fn click_cell(&mut self, cell: IVec2) {
        if cell.y == RENAME_POSITION.y {
            // A click in the rename field moves its caret, but only while renaming.
            let column = u32::try_from(cell.x - RENAME_POSITION.x).ok();
            if let (true, Some(column)) = (self.editing, column)
                && column < RENAME_WIDTH
            {
                self.caret.set_column(&self.rename, column);
            }
            return;
        }
        let pane = if cell.x < SPLIT_COLUMN {
            Pane::Left
        } else {
            Pane::Right
        };
        let in_columns = (cell.x - pane.origin().x).cast_unsigned() < PANE_WIDTH;
        let screen_row = usize::try_from(cell.y - pane.origin().y).ok();
        let clicked = screen_row.and_then(|row| self.list(pane).row_at(row));
        if let (true, Some(index)) = (in_columns, clicked) {
            self.focus = pane;
            self.list_mut(pane).select(index);
        }
    }

    /// The name of the selected file of `pane`, or `None` for an empty list.
    fn selected_name(&self, pane: Pane) -> Option<String> {
        self.list(pane)
            .selected()
            .map(|index| file_name(pane, index))
    }
}

/// Marks the drawing layer that holds the boxes and the bar.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct BrowserFrames;

/// Marks the see-through layer that holds the caret of the rename field.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct CaretLayer;

/// Marks the zone that blinks the caret of the rename field.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct CaretZone;

/// Registers the file browser scene.
pub fn register(app: &mut App) {
    app.register_saved_component::<FileBrowser>()
        .register_saved_component::<BrowserFrames>()
        .register_saved_component::<CaretLayer>()
        .register_saved_component::<CaretZone>()
        .add_observer(scroll_pane)
        .add_observer(select_clicked_row)
        .add_systems(OnEnter(SCREEN), spawn_file_browser)
        .add_systems(
            Update,
            (
                handle_input,
                switch_input_method,
                place_caret_zone,
                draw_text,
                draw_caret_layer,
                draw_frame_layer,
            )
                .chain()
                .run_if(in_state(SCREEN)),
        );
}

/// The pane's title paint: highlighted when the pane has the keys.
fn title_paint(browser: &FileBrowser, pane: Pane) -> CellPaint {
    if browser.focus == pane {
        FOCUSED_TITLE_PAINT
    } else {
        BORDER_PAINT
    }
}

/// Draws the two titled boxes; the focused pane's title is highlighted.
fn draw_frames(target: &mut impl DrawTarget, browser: &FileBrowser) {
    target.draw_titled_box(
        LEFT_BOX,
        LineStyle::Double,
        BORDER_PAINT,
        " Source ",
        title_paint(browser, Pane::Left),
    );
    target.draw_titled_box(
        RIGHT_BOX,
        LineStyle::Double,
        BORDER_PAINT,
        " Backup ",
        title_paint(browser, Pane::Right),
    );
}

fn spawn_file_browser(mut commands: Commands) {
    let text =
        TextOverlay::from_text_font(TEXT_FONT, TEXT_COLUMNS_PER_ART_COLUMN, ART_COLUMNS, ROWS);
    let text_font = text.font().clone();
    let text_canvas = text.into_canvas();
    let caret_overlay =
        TextOverlay::from_text_font(TEXT_FONT, TEXT_COLUMNS_PER_ART_COLUMN, ART_COLUMNS, ROWS);
    let caret_font = caret_overlay.font().clone();
    let caret_canvas = caret_overlay.into_canvas();
    let browser = FileBrowser {
        caret: TextCaret::for_grid(&text_canvas, RENAME_WIDTH),
        ..FileBrowser::default()
    };
    let mut art = GridCanvas::new(ART_COLUMNS, ROWS, ART_FILL);
    draw_frames(&mut art, &FileBrowser::default());
    // The health bar needs no model: a fraction, two colors, and a label on the text layer.
    art.draw_bar(
        HEALTH_BAR,
        BarDirection::LeftToRight,
        HEALTH_FILL,
        BAR_FILLED,
        BAR_EMPTY,
    );
    commands.spawn((
        Name::new(format!("{NAME} stack")),
        GridStack,
        Transform::from_translation(SCENE_TOP_LEFT),
        DemoScreenContent,
        Saved,
        children![
            (
                Name::new(NAME),
                TerminalGrid::from(art),
                DRAWING_FONT,
                BrowserFrames,
            ),
            (
                Name::new(format!("{NAME} text")),
                TerminalGrid::from(text_canvas),
                text_font,
                browser,
                children![(
                    Name::new(format!("{NAME} prompt")),
                    CellEffectZone::new(
                        PROMPT_RECTANGLE,
                        [CellEffect::blink(PROMPT_BLINK_SECONDS)]
                    ),
                    Saved,
                )],
            ),
            // A see-through layer above the text that holds only the caret, so hiding the caret
            // never hides the character under it. `OverlayLayer` lets clicks reach the text.
            (
                Name::new(format!("{NAME} caret")),
                TerminalGrid::from(caret_canvas),
                caret_font,
                CaretLayer,
                OverlayLayer,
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
        ],
    ));
}

/// Reads every key press in arrival order, key repeats included, so a held Backspace or arrow
/// keeps working and a character typed right after F2 is not lost. While renaming, Ctrl and Alt
/// chords type nothing, and IME commits (text composed by an input method, such as CJK) are
/// inserted at the caret.
fn handle_input(
    keys: Res<ButtonInput<KeyCode>>,
    mut inputs: MessageReader<KeyboardInput>,
    mut methods: MessageReader<Ime>,
    mut browsers: Query<&mut FileBrowser>,
) -> Result {
    let mut browser = browsers.single_mut()?;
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
        if !browser.editing {
            browser.press_browse_key(input.key_code);
            continue;
        }
        match &input.logical_key {
            Key::Character(text) if !chord => browser.insert_text(text.as_str()),
            Key::Space if !chord => browser.insert_text(" "),
            _ => browser.press_edit_key(input.key_code),
        }
    }
    for method in methods.read() {
        if let Ime::Commit { value, .. } = method
            && browser.editing
        {
            browser.insert_text(value);
        }
    }
    Ok(())
}

/// Turns the window's input method on while the rename field has the keys.
fn switch_input_method(
    browsers: Query<&FileBrowser>,
    mut windows: Query<&mut Window, With<PrimaryWindow>>,
) -> Result {
    let editing = browsers.single()?.editing;
    let mut window = windows.single_mut()?;
    if window.ime_enabled != editing {
        window.ime_enabled = editing;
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

/// Scrolls the pane under the pointer; the selection and the focus stay where they are.
fn scroll_pane(on: On<CellScrolled>, mut browsers: Query<&mut FileBrowser>) {
    // The drawing layer below also gets wheel events where no text cell is hit; it has no
    // browser, and ignoring it is normal.
    let Ok(mut browser) = browsers.get_mut(on.layer) else {
        return;
    };
    let pane = if on.cell.x < SPLIT_COLUMN {
        Pane::Left
    } else {
        Pane::Right
    };
    browser.list_mut(pane).scroll_by(wheel_rows(on.unit, on.y));
}

/// Selects the clicked row and gives its pane the keys.
fn select_clicked_row(on: On<CellClicked>, mut browsers: Query<&mut FileBrowser>) {
    // Clicks on the drawing layer have no browser; ignoring them is normal.
    let Ok(mut browser) = browsers.get_mut(on.layer) else {
        return;
    };
    browser.click_cell(on.cell);
}

/// Moves the caret's blink zone onto the caret cell, and restarts its blink on every key press so
/// the caret is shown while the user types.
fn place_caret_zone(
    keys: Res<ButtonInput<KeyCode>>,
    browsers: Query<&FileBrowser>,
    mut zones: Query<(&mut CellEffectZone, &TweenClock), With<CaretZone>>,
) -> Result {
    let browser = browsers.single()?;
    let (mut zone, clock) = zones.single_mut()?;
    let rectangle = if browser.editing {
        let (_, caret_column) = browser.caret.view(&browser.rename);
        let column = RENAME_POSITION.x + caret_column.cast_signed();
        CellRectangle::new(column, RENAME_POSITION.y, 1, 1)
    } else {
        CellRectangle::new(0, 0, 0, 0)
    };
    let shape = ZoneShape::Rectangle(rectangle);
    if zone.shape() != shape {
        zone.set_shape(shape);
    }
    if keys.get_just_pressed().next().is_some() {
        zone.set_start_seconds(clock.elapsed_seconds());
    }
    Ok(())
}

fn draw_text(mut layers: Query<(&FileBrowser, GridWriter)>) -> Result {
    let (browser, mut writer) = layers.single_mut()?;
    draw_browser(&mut writer, browser);
    Ok(())
}

fn draw_frame_layer(
    browsers: Query<&FileBrowser>,
    mut frames: Query<GridWriter, With<BrowserFrames>>,
) -> Result {
    let browser = browsers.single()?;
    let mut writer = frames.single_mut()?;
    draw_frames(&mut writer, browser);
    Ok(())
}

fn row_position(origin: IVec2, row: usize) -> IVec2 {
    origin + IVec2::new(0, i32::try_from(row).unwrap_or(i32::MAX))
}

fn draw_pane(target: &mut impl DrawTarget, pane: Pane, browser: &FileBrowser) {
    let list = browser.list(pane);
    let selected_row = list.selected().and_then(|index| list.row_of(index));
    let selection_paint = if browser.focus == pane {
        FOCUSED_SELECTION_PAINT
    } else {
        UNFOCUSED_SELECTION_PAINT
    };
    for row in 0..VISIBLE_ROWS {
        let window = TextLine::new(row_position(pane.origin(), row), PANE_WIDTH);
        target.write_truncated_text(window, "", PANE_PAINT);
    }
    for (row, index) in list.visible() {
        let is_selected = selected_row == Some(row);
        let marker = if is_selected { '>' } else { ' ' };
        let window = TextLine::new(row_position(pane.origin(), row), PANE_WIDTH);
        let paint = if is_selected {
            selection_paint
        } else {
            PANE_PAINT
        };
        target.write_truncated_text(
            window,
            &format!("{marker} {}", file_name(pane, index)),
            paint,
        );
    }
}

fn draw_rename_field(target: &mut impl DrawTarget, browser: &FileBrowser) {
    target.write_truncated_text(
        TextLine::new(RENAME_LABEL_POSITION, 7),
        RENAME_LABEL,
        LABEL_PAINT,
    );
    let (visible_text, _) = browser.caret.view(&browser.rename);
    target.write_truncated_text(
        TextLine::new(RENAME_POSITION, RENAME_WIDTH),
        visible_text,
        FIELD_PAINT,
    );
}

/// Draws the caret on its own see-through layer: only the caret cell holds a glyph, so the blink
/// effect, which hides the glyph, never hides the text under it.
fn draw_caret(target: &mut impl DrawTarget, browser: &FileBrowser) {
    // Clear the field's row first, so the caret of an earlier frame never stays behind.
    target.write_truncated_text(
        TextLine::new(RENAME_POSITION, RENAME_WIDTH),
        "",
        CARET_CLEAR_PAINT,
    );
    if !browser.editing {
        return;
    }
    let (_, caret_column) = browser.caret.view(&browser.rename);
    let caret_position = RENAME_POSITION + IVec2::new(caret_column.cast_signed(), 0);
    target.write_truncated_text(
        TextLine::new(caret_position, 1),
        &CARET_GLYPH.to_string(),
        CARET_PAINT,
    );
}

fn draw_caret_layer(
    browsers: Query<&FileBrowser>,
    mut carets: Query<GridWriter, With<CaretLayer>>,
) -> Result {
    let browser = browsers.single()?;
    let mut writer = carets.single_mut()?;
    draw_caret(&mut writer, browser);
    Ok(())
}

fn draw_browser(target: &mut impl DrawTarget, browser: &FileBrowser) {
    draw_pane(target, Pane::Left, browser);
    draw_pane(target, Pane::Right, browser);
    let hint = if browser.editing {
        EDIT_HINT
    } else {
        BROWSE_HINT
    };
    target.write_truncated_text(
        TextLine::new(IVec2::new(2, HINT_ROW), 116),
        hint,
        LABEL_PAINT,
    );
    let selected = browser
        .selected_name(browser.focus)
        .unwrap_or_else(|| "nothing".to_owned());
    let status = format!("{} pane, selected: {selected}", browser.focus.name());
    target.write_truncated_text(
        TextLine::new(STATUS_POSITION, STATUS_WIDTH),
        &status,
        LABEL_PAINT,
    );
    target.write_truncated_text(
        TextLine::new(PROMPT_POSITION, PROMPT_RECTANGLE.width),
        PROMPT,
        PROMPT_PAINT,
    );
    draw_rename_field(target, browser);
    target.write_truncated_text(
        TextLine::new(HEALTH_LABEL_POSITION, 9),
        HEALTH_LABEL,
        LABEL_PAINT,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn canvas() -> GridCanvas {
        GridCanvas::new(
            ART_COLUMNS * TEXT_COLUMNS_PER_ART_COLUMN,
            ROWS,
            Cell::new(' ', Color::WHITE, Color::NONE),
        )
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

    fn drawn(browser: &FileBrowser) -> GridCanvas {
        let mut canvas = canvas();
        draw_browser(&mut canvas, browser);
        canvas
    }

    #[test]
    fn the_selection_scrolls_the_focused_pane_only() {
        let mut browser = FileBrowser::default();
        for _ in 0..14 {
            browser.press_browse_key(KeyCode::ArrowDown);
        }
        assert_eq!(browser.left.selected(), Some(14));
        assert_eq!(browser.left.first_visible(), 3);
        assert_eq!(browser.right.selected(), Some(0));
        browser.press_browse_key(KeyCode::Tab);
        browser.press_browse_key(KeyCode::End);
        assert_eq!(browser.right.selected(), Some(RIGHT_FILE_COUNT - 1));
        assert_eq!(browser.left.selected(), Some(14));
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
    fn the_drawn_pane_marks_the_selected_row_and_scrolls_with_the_list() {
        let mut browser = FileBrowser::default();
        let canvas_at_start = drawn(&browser);
        assert_eq!(text_at(&canvas_at_start, LEFT_PANE, 15), "> src/notes-00.");
        assert_eq!(
            text_at(&canvas_at_start, RIGHT_PANE + IVec2::Y, 6),
            "  back"
        );
        for _ in 0..13 {
            browser.press_browse_key(KeyCode::ArrowDown);
        }
        let scrolled = drawn(&browser);
        assert_eq!(text_at(&scrolled, LEFT_PANE, 3), "  s");
        let last_row = IVec2::new(LEFT_PANE.x, LEFT_PANE.y + 11);
        assert_eq!(text_at(&scrolled, last_row, 2), "> ");
        assert!(text_at(&scrolled, last_row, 20).contains("-13."));
        assert!(text_at(&scrolled, STATUS_POSITION, 40).starts_with("Left pane, selected: src/"));
    }

    #[test]
    fn renaming_edits_the_text_at_the_caret() {
        let mut browser = FileBrowser::default();
        browser.press_browse_key(KeyCode::F2);
        assert!(browser.editing);
        assert_eq!(browser.caret.index(), START_RENAME_TEXT.len());
        browser.press_edit_key(KeyCode::Backspace);
        browser.press_edit_key(KeyCode::Home);
        browser.insert_text("x");
        assert_eq!(browser.rename, "xnotes-00.tx");
        browser.press_edit_key(KeyCode::Delete);
        assert_eq!(browser.rename, "xotes-00.tx");
        browser.press_edit_key(KeyCode::Enter);
        assert!(!browser.editing);
    }

    #[test]
    fn the_caret_cell_is_drawn_only_while_renaming() {
        let mut browser = FileBrowser::default();
        let mut idle_caret = canvas();
        draw_caret(&mut idle_caret, &browser);
        assert_eq!(idle_caret.get(RENAME_POSITION).map(Cell::glyph), Some(' '));
        browser.press_browse_key(KeyCode::F2);
        browser.press_edit_key(KeyCode::Home);
        // The text layer keeps the plain text, even under the caret.
        let text = drawn(&browser);
        assert_eq!(text.get(RENAME_POSITION).map(Cell::glyph), Some('n'));
        let mut overlay = canvas();
        draw_caret(&mut overlay, &browser);
        let caret_cell = overlay.get(RENAME_POSITION).copied();
        assert_eq!(caret_cell.map(|cell| cell.glyph()), Some(CARET_GLYPH));
        assert_eq!(
            caret_cell.map(|cell| cell.foreground()),
            CARET_PAINT.foreground_color()
        );
        // Everywhere else the overlay is empty and see-through.
        let neighbor = overlay.get(RENAME_POSITION + IVec2::X).copied();
        assert_eq!(neighbor.map(|cell| cell.glyph()), Some(' '));
        assert_eq!(neighbor.map(|cell| cell.background()), Some(Color::NONE));
        // Moving the caret leaves no old caret behind.
        browser.press_edit_key(KeyCode::ArrowRight);
        draw_caret(&mut overlay, &browser);
        assert_eq!(overlay.get(RENAME_POSITION).map(Cell::glyph), Some(' '));
        assert_eq!(
            overlay.get(RENAME_POSITION + IVec2::X).map(Cell::glyph),
            Some(CARET_GLYPH)
        );
    }

    #[test]
    fn text_from_an_input_method_is_inserted_at_the_caret() {
        let mut browser = FileBrowser::default();
        browser.press_browse_key(KeyCode::F2);
        browser.press_edit_key(KeyCode::Home);
        browser.insert_text("雨");
        assert_eq!(browser.rename, "雨notes-00.txt");
        assert_eq!(browser.caret.index(), "雨".len());
    }

    #[test]
    fn a_click_in_the_rename_field_moves_the_caret_only_while_renaming() {
        let mut browser = FileBrowser::default();
        let in_field = RENAME_POSITION + IVec2::new(3, 0);
        browser.click_cell(in_field);
        assert_eq!(browser.caret.index(), 0);
        browser.press_browse_key(KeyCode::F2);
        browser.click_cell(in_field);
        assert_eq!(browser.caret.index(), 3);
        browser.click_cell(RENAME_POSITION + IVec2::new(30, 0));
        assert_eq!(browser.caret.index(), START_RENAME_TEXT.len());
        browser.click_cell(RENAME_POSITION + IVec2::new(-1, 0));
        assert_eq!(browser.caret.index(), START_RENAME_TEXT.len());
        assert_eq!(browser.left.selected(), Some(0));
    }

    #[test]
    fn a_click_selects_the_row_under_it_and_focuses_its_pane() {
        let mut browser = FileBrowser::default();
        browser.left.scroll_by(5);
        // Screen row 2 of the right pane, which shows list row 2.
        browser.click_cell(RIGHT_PANE + IVec2::new(3, 2));
        assert_eq!(browser.focus, Pane::Right);
        assert_eq!(browser.right.selected(), Some(2));
        // Screen row 3 of the left pane, scrolled to start at row 5.
        browser.click_cell(LEFT_PANE + IVec2::new(1, 3));
        assert_eq!(browser.focus, Pane::Left);
        assert_eq!(browser.left.selected(), Some(8));
    }

    #[test]
    fn a_click_outside_the_file_rows_changes_nothing() {
        let mut browser = FileBrowser::default();
        let before = FileBrowser::default();
        browser.click_cell(IVec2::new(2, 0));
        browser.click_cell(IVec2::new(2, 13));
        browser.click_cell(IVec2::new(0, 3));
        browser.click_cell(IVec2::new(59, 3));
        assert_eq!(browser, before);
    }

    #[test]
    fn the_title_of_the_focused_pane_is_highlighted() {
        let mut browser = FileBrowser::default();
        assert_eq!(title_paint(&browser, Pane::Left), FOCUSED_TITLE_PAINT);
        assert_eq!(title_paint(&browser, Pane::Right), BORDER_PAINT);
        browser.press_browse_key(KeyCode::Tab);
        assert_eq!(title_paint(&browser, Pane::Left), BORDER_PAINT);
        let mut frames = GridCanvas::new(ART_COLUMNS, ROWS, ART_FILL);
        draw_frames(&mut frames, &browser);
        let title_cell = frames.get(IVec2::new(41, 0)).copied();
        assert_eq!(
            title_cell.map(|cell| cell.background()),
            FOCUSED_TITLE_PAINT.background_color()
        );
    }
}
