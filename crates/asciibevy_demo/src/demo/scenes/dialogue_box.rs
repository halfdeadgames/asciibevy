//! A story dialogue box as one story writer would build it: one `Terminal` with a portrait panel
//! on the left, a framed dialogue panel whose text types itself out, and a small panel over the
//! bottom rows of the frame that shows a blinking prompt and then two choices. Everything is in
//! one 8 by 16 font.
//!
//! Mocks caller task S1 (a dialogue box: styled, hyphenated text that types out beside a portrait,
//! then a "press a key" prompt and a choice). The text is `[color=gold]Mira[/color]` and a line
//! with a built-in `[highlight]` tag and a `[wait=0.5]` pause. When the reveal ends, a
//! `TypewriterFinished` observer shows the prompt. Any key then shows the choices: the arrow keys
//! move, Enter or a click on a row chooses, and the result line replaces the choices. Space or R
//! plays the dialogue again.
//!
//! The panels are laid out every frame from `area()` of the terminal with the `CellRectangle`
//! split helpers, and the prompt panel sits on `Panel::content_area` of the framed dialogue panel,
//! so it follows the frame. The top two rows stay empty, because the demo header covers them.
//!
//! Where this differs from the accepted dream code (`todo-344`), and why:
//! - `Terminal::new(size, font)` takes a `UVec2` and no `Camera2d` sits on the terminal entity,
//!   because the demo app owns the camera. `FitToWindow` scales and centers the terminal.
//! - `TypewriterRun::per_second(30.0)?` replaces `Typewriter::new(30.0)`, and it returns a
//!   `Result` because a bad speed (zero, negative, or not a number) is an error the library
//!   reports; the spawn system returns `Result` to use `?`.
//! - `WrapRules::hyphenated()` replaces `WrapLayout::hyphenated()`: the rules say how to wrap, and
//!   the text component keeps its own layout.
//! - There is no `BlinkingPrompt` and no `ChoiceMenu` in the library (they belong to a separate
//!   widget library). The scene draws the prompt itself and blinks it with a `CellEffectZone`, and
//!   it draws the choices as a `ListView` with `write_row`, with the arrow keys, Enter, and a
//!   click (`CellClicked`) as its own input code.
//! - The finished reveal is an `EntityEvent`, so the scene reacts with `On<TypewriterFinished>`
//!   instead of a `MessageReader`, and the choice is the scene's own `DialogueState`, not a
//!   `ChoiceChosen` message.
//! - The dialogue panel is `Panel::with_frame(LineStyle::Double)` with a gold frame paint
//!   (`with_frame_paint`), which the dream code did not have; the text, the wrap width, and the
//!   prompt all stay inside the frame.
//! - The portrait is the journal map from `assets/art`, because the repository has no portrait
//!   image, and it is not saved: `GlyphArt` holds an asset handle.
//! - The dream code puts fixed rectangles on the panels (`CellRectangle::new(18, 30, 60, 12)`).
//!   Here `layout_panels` sets every rectangle each frame from `area()`, so the scene follows the
//!   terminal and the prompt panel follows the frame; the panels spawn with `Panel::default()`.
//! - The dream code spawns a `StyledText` component. Here the text is a `WrappedText` with
//!   `.with_rules(WrapRules::hyphenated())`, which is the library's one text component.
//! - The scene adds what the dream code left out: a `FitToWindow` on the terminal, `GlyphArtFit`
//!   and `GlyphArtAnchor` on the portrait (so it keeps its shape and sits in the middle),
//!   `PickEmptyCells` on the choices panel (so a click reaches its empty cells), a hint row, a
//!   result line ("You chose: ..."), and the Space and R keys that play the dialogue again.
//! - The choices are a separate `ChoicesPanel` entity with a blink zone child, not a `ChoiceMenu`
//!   inserted on the dialogue entity: the dialogue text layer clears itself on every redraw, so
//!   anything drawn on it would be wiped.
//! - `TweenClock` is a root import of `asciibevy`, not in the prelude; the blink zone's clock is
//!   read from it.

use asciibevy::{TweenClock, save_state::SaveStateAppExt};
use asciibevy_ui::prelude::*;
use bevy::prelude::*;

use crate::demo::{DemoScene, DemoScreen, DemoScreenContent};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::DialogueBox);
const NAME: &str = "Dialogue box";
const TEXT_FONT: GridFont = GridFont::SAIKSISTT_8X16;
const TERMINAL_CELLS: UVec2 = UVec2::new(80, 45);
const PORTRAIT_PATH: &str = "art/journal-map.png";
/// Rows at the top that the demo header covers.
const HEADER_ROWS: u32 = 2;
const HINT_ROWS: u32 = 1;
/// The dialogue panel and the empty row above the hint, in rows.
const DIALOGUE_ROWS: u32 = 14;
const PORTRAIT_COLUMNS: u32 = 30;
/// The bottom inner rows of the dialogue frame that the prompt and choices use.
const CHOICE_ROWS: u32 = 4;
const TYPEWRITER_RATE: f32 = 30.0;
const PROMPT_BLINK_SECONDS: f32 = 1.0;
const DIALOGUE: &str = "[color=gold]Mira[/color]\nThe [highlight]lantern[/highlight] is \
                        [wait=0.5]gone.";
const PROMPT: &str = "press a key";
const PROMPT_COLUMNS: u32 = 11;
const CHOICES: [&str; 2] = ["Ask about the lantern", "Leave"];
const HINT: &str = "Any key: choices   Up, Down, Enter, or click: choose   Space or R: replay";

const BASE_BACKGROUND: Color = Color::srgb(0.05, 0.05, 0.09);
const BASE_FILL: Cell = Cell::new(' ', Color::WHITE, BASE_BACKGROUND);
const LABEL_PAINT: CellPaint = CellPaint::new(Color::srgb(0.7, 0.7, 0.75), BASE_BACKGROUND);
const CHOICES_PAINT: CellPaint = CellPaint::new(Color::WHITE, BASE_BACKGROUND);
const PROMPT_PAINT: CellPaint = CellPaint::new(Color::srgb(1.0, 0.85, 0.3), BASE_BACKGROUND);
const FRAME_PAINT: CellPaint = CellPaint::foreground(Color::srgb(1.0, 0.84, 0.0));
/// The dialogue panel without a rectangle: the layout system gives it one every frame.
const DIALOGUE_PANEL: Panel = Panel::new(CellRectangle::new(0, 0, 0, 0))
    .with_frame(LineStyle::Double)
    .with_frame_paint(FRAME_PAINT);

/// Marks the terminal that holds the whole scene.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct Screen;

/// Marks the panel with the portrait art.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct PortraitPanel;

/// Marks the framed panel with the typed-out dialogue.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct DialogueBox;

/// Marks the small panel over the dialogue frame's bottom rows that shows the prompt and choices.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct ChoicesPanel;

/// Marks the zone that blinks the prompt.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct PromptZone;

/// Where the dialogue is.
#[derive(Reflect, Clone, Copy, Debug, Default, PartialEq, Eq)]
enum DialoguePhase {
    /// The text is typing itself out.
    #[default]
    Typing,
    /// The text is complete and the prompt blinks.
    WaitingForKey,
    /// The two choices show.
    Choosing,
    /// A choice was made and the result line shows.
    Chosen,
}

/// The dialogue's phase and the choice made, kept on the terminal.
#[derive(Component, Reflect, Default, Debug, PartialEq, Eq)]
#[reflect(Component, Default)]
struct DialogueState {
    phase: DialoguePhase,
    chosen: Option<usize>,
}

impl DialogueState {
    /// Handles one key press. Returns whether the dialogue should play again.
    fn press(&mut self, list: &mut ListView, key: KeyCode) -> bool {
        let replay = matches!(key, KeyCode::Space | KeyCode::KeyR);
        match self.phase {
            DialoguePhase::Typing | DialoguePhase::Chosen => replay,
            DialoguePhase::WaitingForKey => {
                self.phase = DialoguePhase::Choosing;
                false
            }
            DialoguePhase::Choosing => {
                match key {
                    KeyCode::ArrowDown => list.select_next(),
                    KeyCode::ArrowUp => list.select_previous(),
                    KeyCode::Enter => self.choose(list.selected()),
                    _ => {}
                }
                replay
            }
        }
    }

    /// Chooses `index` while the choices show; a missing index (a click beside the rows) and any
    /// other phase change nothing.
    fn choose(&mut self, index: Option<usize>) {
        if self.phase == DialoguePhase::Choosing
            && let Some(index) = index
        {
            self.phase = DialoguePhase::Chosen;
            self.chosen = Some(index);
        }
    }

    fn restart(&mut self) {
        *self = Self::default();
    }
}

/// Where each part of the scene goes, in cells of the terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DialogueLayout {
    portrait: CellRectangle,
    dialogue: CellRectangle,
    choices: CellRectangle,
    hint: CellRectangle,
}

/// Splits the terminal's `area` into the portrait, the framed dialogue panel, the hint row, and
/// the choices panel over the bottom rows inside the dialogue frame (`frame` is the dialogue panel
/// that says how thick its frame is).
fn dialogue_layout(area: CellRectangle, frame: &Panel) -> DialogueLayout {
    let body = area.split_rows(HEADER_ROWS).1;
    let (scene, hint) = body.split_rows(body.height.saturating_sub(HINT_ROWS));
    let (art_room, dialogue_room) = scene.split_rows(scene.height.saturating_sub(DIALOGUE_ROWS));
    let dialogue = dialogue_room.inset(1);
    let inner = frame.content_area(dialogue);
    DialogueLayout {
        portrait: art_room.split_columns(PORTRAIT_COLUMNS).0.inset(1),
        dialogue,
        choices: inner.split_rows(inner.height.saturating_sub(CHOICE_ROWS)).1,
        hint,
    }
}

/// Registers the dialogue box scene.
pub fn register(app: &mut App) {
    app.register_saved_component::<Screen>()
        .register_saved_component::<PortraitPanel>()
        .register_saved_component::<DialogueBox>()
        .register_saved_component::<ChoicesPanel>()
        .register_saved_component::<PromptZone>()
        .register_saved_component::<DialogueState>()
        .add_observer(show_prompt_when_finished)
        .add_observer(choose_clicked_row)
        .add_systems(OnEnter(SCREEN), spawn_dialogue_box)
        .add_systems(
            Update,
            (
                handle_keys,
                layout_panels,
                draw_choices_panel,
                draw_screen,
                place_prompt_zone,
            )
                .chain()
                .run_if(in_state(SCREEN)),
        );
}

fn spawn_dialogue_box(mut commands: Commands) -> Result {
    let typewriter = TypewriterRun::per_second(TYPEWRITER_RATE)?;
    commands.spawn((
        Name::new(NAME),
        Screen,
        DialogueState::default(),
        Terminal::new(TERMINAL_CELLS, TEXT_FONT),
        FitToWindow::new(TERMINAL_CELLS),
        DemoScreenContent,
        Saved,
        children![
            (
                Name::new(format!("{NAME} portrait")),
                PortraitPanel,
                Panel::default(),
                GlyphArt::from_image(PORTRAIT_PATH)
                    .with_fit(GlyphArtFit::Fit)
                    .with_anchor(GlyphArtAnchor::Center),
            ),
            (
                Name::new(format!("{NAME} text")),
                DialogueBox,
                DIALOGUE_PANEL,
                WrappedText::new(DIALOGUE).with_rules(WrapRules::hyphenated()),
                typewriter,
            ),
            (
                Name::new(format!("{NAME} choices")),
                ChoicesPanel,
                ListView::new(CHOICES.len(), CHOICES.len()),
                Panel::default(),
                PickEmptyCells,
                children![(
                    Name::new(format!("{NAME} prompt blink")),
                    // Empty until the prompt shows; `place_prompt_zone` moves it.
                    CellEffectZone::new(
                        CellRectangle::new(0, 0, 0, 0),
                        [CellEffect::blink(PROMPT_BLINK_SECONDS)]
                    ),
                    PromptZone,
                    Saved,
                )],
            ),
        ],
    ));
    Ok(())
}

/// The text finished typing: the prompt shows.
fn show_prompt_when_finished(
    _finished: On<TypewriterFinished>,
    mut state: Single<&mut DialogueState, With<Screen>>,
) {
    if state.phase == DialoguePhase::Typing {
        state.phase = DialoguePhase::WaitingForKey;
    }
}

/// Reads the key presses of this frame: any key after the text, then the arrows and Enter, and
/// Space or R to play again.
fn handle_keys(
    keys: Res<ButtonInput<KeyCode>>,
    mut state: Single<&mut DialogueState, With<Screen>>,
    mut list: Single<&mut ListView, With<ChoicesPanel>>,
    mut typewriter: Single<&mut TypewriterRun, With<DialogueBox>>,
) {
    for key in keys.get_just_pressed() {
        if state.press(&mut list, *key) {
            state.restart();
            list.select(0);
            typewriter.restart();
        }
    }
}

/// A click on a choice row chooses it.
fn choose_clicked_row(
    on: On<CellClicked>,
    choices: Query<(&TerminalGrid, &ListView), With<ChoicesPanel>>,
    mut state: Single<&mut DialogueState, With<Screen>>,
) {
    // Clicks on the terminal and the other panels are not the choices'; ignoring them is normal.
    let Ok((grid, list)) = choices.get(on.layer) else {
        return;
    };
    state.choose(list.row_at_cell(grid.area(), on.cell));
}

/// The portrait panel only, kept apart from the other two panels so their `&mut Panel` borrows
/// do not overlap.
type PortraitOnly = (
    With<PortraitPanel>,
    Without<DialogueBox>,
    Without<ChoicesPanel>,
);

/// The dialogue panel only, kept apart from the other two panels.
type DialogueOnly = (
    With<DialogueBox>,
    Without<PortraitPanel>,
    Without<ChoicesPanel>,
);

/// The choices panel only, kept apart from the other two panels.
type ChoicesOnly = (
    With<ChoicesPanel>,
    Without<PortraitPanel>,
    Without<DialogueBox>,
);

/// Lays the panels out for the terminal's size this frame. The frame of the dialogue panel stays.
fn layout_panels(
    screen: Single<GridWriter, With<Screen>>,
    mut portrait: Single<&mut Panel, PortraitOnly>,
    mut dialogue: Single<&mut Panel, DialogueOnly>,
    mut choices: Single<&mut Panel, ChoicesOnly>,
) {
    let layout = dialogue_layout(screen.area(), &dialogue);
    let mut framed = **dialogue;
    framed.set_rectangle(layout.dialogue);
    dialogue.set_if_neq(framed);
    portrait.set_if_neq(Panel::new(layout.portrait));
    choices.set_if_neq(Panel::new(layout.choices));
}

/// Draws the prompt, the choices, or the result onto the choices panel. The panel has the colors
/// of the terminal under it, so it hides nothing, and the selected row is drawn inverted.
fn draw_choices(target: &mut impl DrawTarget, state: &DialogueState, list: &ListView) {
    let area = target.area();
    target.fill_rectangle(area, ' ', CHOICES_PAINT);
    match state.phase {
        DialoguePhase::Typing => {}
        DialoguePhase::WaitingForKey => target.write_row(area, 0, PROMPT, PROMPT_PAINT),
        DialoguePhase::Choosing => {
            for (row, index) in list.visible() {
                let is_selected = list.selected() == Some(index);
                let marker = if is_selected { '>' } else { ' ' };
                let paint = if is_selected {
                    TextPaint::default().inverted()
                } else {
                    TextPaint::default()
                };
                let choice = CHOICES.get(index).copied().unwrap_or_default();
                target.write_row(area, row, &format!("{marker} {choice}"), paint);
            }
        }
        DialoguePhase::Chosen => {
            let choice = state
                .chosen
                .and_then(|index| CHOICES.get(index))
                .copied()
                .unwrap_or("nothing");
            target.write_row(
                area,
                0,
                &format!("You chose: {choice}"),
                TextPaint::default(),
            );
        }
    }
}

fn draw_choices_panel(
    state: Single<&DialogueState, With<Screen>>,
    mut panel: Single<(GridWriter, &ListView), With<ChoicesPanel>>,
) {
    let (writer, list) = &mut *panel;
    draw_choices(writer, &state, list);
}

/// Draws what is on the terminal itself, under the panels: the background and the hint.
fn draw_screen(
    mut screen: Single<GridWriter, With<Screen>>,
    dialogue: Single<&Panel, With<DialogueBox>>,
) {
    let layout = dialogue_layout(screen.area(), &dialogue);
    screen.clear(BASE_FILL);
    screen.write_row(layout.hint, 0, HINT, LABEL_PAINT);
}

/// Moves the blink zone onto the prompt while it shows, and restarts the blink when it appears.
fn place_prompt_zone(
    state: Single<Ref<DialogueState>, With<Screen>>,
    mut zone: Single<(&mut CellEffectZone, &TweenClock), With<PromptZone>>,
) {
    let (zone, clock) = &mut *zone;
    let showing = state.phase == DialoguePhase::WaitingForKey;
    let rectangle = if showing {
        CellRectangle::new(0, 0, PROMPT_COLUMNS, 1)
    } else {
        CellRectangle::new(0, 0, 0, 0)
    };
    if zone.shape() != rectangle.into() {
        zone.set_shape(rectangle);
    }
    if showing && state.is_changed() {
        zone.set_start_seconds(clock.elapsed_seconds());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn canvas(width: u32, height: u32) -> GridCanvas {
        GridCanvas::new(width, height, Cell::default())
    }

    fn row_text(canvas: &GridCanvas, row: i32, length: i32) -> String {
        (0..length)
            .map(|x| {
                canvas
                    .get(IVec2::new(x, row))
                    .map_or('?', |cell| cell.glyph())
            })
            .collect()
    }

    fn state_in(phase: DialoguePhase) -> DialogueState {
        DialogueState {
            phase,
            chosen: None,
        }
    }

    #[test]
    fn the_dialogue_markup_has_no_problems_and_one_pause() {
        let text = StyledText::new(DIALOGUE);
        assert!(text.problems().is_empty());
        assert_eq!(text.plain_text(), "Mira\nThe lantern is gone.");
        assert_eq!(text.pauses().len(), 1);
        assert_eq!(text.highlights().len(), 2);
    }

    #[test]
    fn the_typewriter_speed_is_accepted() {
        assert!(TypewriterRun::per_second(TYPEWRITER_RATE).is_ok());
    }

    #[test]
    fn the_prompt_width_is_the_prompt_length() {
        assert_eq!(PROMPT.chars().count(), PROMPT_COLUMNS as usize);
    }

    #[test]
    fn the_layout_puts_the_choices_inside_the_dialogue_frame() {
        let layout = dialogue_layout(CellRectangle::new(0, 0, 80, 45), &DIALOGUE_PANEL);
        assert_eq!(layout.hint, CellRectangle::new(0, 44, 80, 1));
        assert_eq!(layout.dialogue, CellRectangle::new(1, 31, 78, 12));
        assert_eq!(layout.portrait, CellRectangle::new(1, 3, 28, 26));
        assert_eq!(layout.choices, CellRectangle::new(2, 38, 76, 4));
        let inner = DIALOGUE_PANEL.content_area(layout.dialogue);
        assert!(inner.contains(layout.choices.position()));
        assert_eq!(layout.choices.bottom(), inner.bottom());
    }

    #[test]
    fn a_terminal_too_small_for_the_scene_does_not_panic() {
        let layout = dialogue_layout(CellRectangle::new(0, 0, 10, 3), &DIALOGUE_PANEL);
        assert_eq!(layout.choices.height, 0);
    }

    #[test]
    fn any_key_after_the_text_shows_the_choices() {
        let mut list = ListView::new(2, 2);
        let mut state = state_in(DialoguePhase::Typing);
        assert!(!state.press(&mut list, KeyCode::KeyA));
        assert_eq!(state.phase, DialoguePhase::Typing);
        state.phase = DialoguePhase::WaitingForKey;
        // Even a replay key only shows the choices at the prompt.
        assert!(!state.press(&mut list, KeyCode::Space));
        assert_eq!(state.phase, DialoguePhase::Choosing);
    }

    #[test]
    fn the_arrows_and_enter_choose_and_space_replays() {
        let mut list = ListView::new(2, 2);
        let mut state = state_in(DialoguePhase::Choosing);
        state.press(&mut list, KeyCode::ArrowDown);
        assert_eq!(list.selected(), Some(1));
        state.press(&mut list, KeyCode::ArrowUp);
        assert_eq!(list.selected(), Some(0));
        state.press(&mut list, KeyCode::ArrowDown);
        state.press(&mut list, KeyCode::Enter);
        assert_eq!(state.phase, DialoguePhase::Chosen);
        assert_eq!(state.chosen, Some(1));
        assert!(state.press(&mut list, KeyCode::KeyR));
        state.restart();
        assert_eq!(state, DialogueState::default());
    }

    #[test]
    fn a_click_beside_the_rows_or_outside_the_choices_chooses_nothing() {
        let mut state = state_in(DialoguePhase::Choosing);
        state.choose(None);
        assert_eq!(state.phase, DialoguePhase::Choosing);
        let mut typing = state_in(DialoguePhase::Typing);
        typing.choose(Some(0));
        assert_eq!(typing.phase, DialoguePhase::Typing);
        state.choose(Some(0));
        assert_eq!(state.chosen, Some(0));
    }

    #[test]
    fn the_panel_shows_the_prompt_then_the_choices_then_the_result() {
        let mut list = ListView::new(2, 2);
        let mut target = canvas(30, 4);
        draw_choices(&mut target, &state_in(DialoguePhase::WaitingForKey), &list);
        assert_eq!(row_text(&target, 0, 11), PROMPT);
        draw_choices(&mut target, &state_in(DialoguePhase::Choosing), &list);
        assert_eq!(row_text(&target, 0, 23), "> Ask about the lantern");
        assert_eq!(row_text(&target, 1, 7), "  Leave");
        list.select(1);
        let chosen = DialogueState {
            phase: DialoguePhase::Chosen,
            chosen: Some(1),
        };
        draw_choices(&mut target, &chosen, &list);
        assert_eq!(row_text(&target, 0, 16), "You chose: Leave");
        assert_eq!(row_text(&target, 1, 5), "     ");
    }
}
