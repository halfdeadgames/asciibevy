//! Wrapped, cut-off, and scrolling text: word and character mode side by side, a line limit that
//! ends in an ellipsis, a hanging indent, two scrolling lines, and a caret that the arrow keys move
//! through a wrapped paragraph. A toggles the caret's affinity at a soft wrap.
//!
//! All words go on the text layer, which has twice as many columns as the art layer under it.

use std::fmt;

use asciibevy::{
    BreakMode, DEFAULT_ELLIPSIS, TextScroll, WrapAffinity, WrappedLine, prelude::*,
    save_state::SaveStateAppExt,
};
use bevy::{input::common_conditions::input_just_pressed, prelude::*};

use crate::demo::{DRAWING_FONT, DemoScene, DemoScreen, DemoScreenContent, SCENE_TOP_LEFT};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::WordWrap);
const NAME: &str = "Word wrap";
const TEXT_NAME: &str = "Word wrap text";
const ART_COLUMNS: u32 = 40;
const ROWS: u32 = 26;
const ART_FILL: Cell = Cell::new(' ', Color::WHITE, Color::srgb(0.07, 0.07, 0.12));
const PANEL_BACKGROUND: Color = Color::BLACK;
const TEXT_PAINT: CellPaint = CellPaint::new(Color::WHITE, PANEL_BACKGROUND);

const LEFT_START: i32 = 1;
const RIGHT_START: i32 = 41;
const COLUMN_WIDTH: u32 = 28;
const HANGING_INDENT: u32 = 4;
const CARET_WIDTH: u32 = 24;
const LABEL_WIDTH: u32 = 38;
const SCROLL_WIDTH: u32 = 40;
const STATUS_WIDTH: u32 = 70;

const MODE_LABEL_ROW: i32 = 1;
const MODE_TOP_ROW: i32 = 2;
const LIMIT_LABEL_ROW: i32 = 6;
const LIMIT_TOP_ROW: i32 = 7;
const BACK_LABEL_ROW: i32 = 11;
const BACK_ROW: i32 = 12;
const LOOP_LABEL_ROW: i32 = 13;
const LOOP_ROW: i32 = 14;
const CARET_LABEL_ROW: i32 = 16;
const CARET_TOP_ROW: i32 = 17;
const STATUS_ROW: i32 = 22;
const LINE_ROW: i32 = 23;
const HELP_ROW: i32 = 24;

const WORD_TEXT: &str = "The quick brown fox jumps over the lazy dog and keeps running far away.";
const SCROLL_TEXT: &str = "Scrolling text that is wider than its window moves back and forth.";
const CARET_TEXT: &str =
    "Pack my box with five dozen liquor jugs and then wave goodbye to the old town.";
/// The start of the second line of the caret paragraph, a soft wrap where the affinity shows.
const CARET_START: usize = 22;
const LIMIT_LINES: usize = 2;
const SCROLL_CELLS_PER_SECOND: f32 = 6.0;
const SCROLL_PAUSE_SECONDS: f32 = 1.0;
const LOOP_GAP_CELLS: u32 = 6;
const LOOP_ELLIPSIS: char = '~';
const HELP_TEXT: &str = "Left, Right, Up, and Down move the caret. A toggles the affinity.";

/// What went wrong while drawing the scene.
#[derive(Debug)]
enum WordWrapError {
    GridMissing,
    CaretOutsideText,
}

impl fmt::Display for WordWrapError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::GridMissing => write!(formatter, "the word wrap text grid is not spawned"),
            Self::CaretOutsideText => {
                write!(
                    formatter,
                    "the caret is not on a character of its paragraph"
                )
            }
        }
    }
}

impl std::error::Error for WordWrapError {}

/// Where the caret is, which line it prefers at a soft wrap, and how long the scene has run.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
#[reflect(Resource, Default)]
struct WordWrapState {
    /// Byte offset of the caret in the caret paragraph.
    caret_index: usize,
    affinity: WrapAffinity,
    /// Seconds since the scene opened, which drives the scrolling lines. Fixed time, so a
    /// savestate restores the same scroll offsets.
    elapsed_seconds: f32,
}

impl Default for WordWrapState {
    fn default() -> Self {
        Self {
            caret_index: CARET_START,
            affinity: WrapAffinity::default(),
            elapsed_seconds: 0.0,
        }
    }
}

/// The five layouts of the scene, kept between frames so that laying out again reuses their
/// memory.
#[derive(Default)]
struct SceneLayouts {
    word: WrapLayout,
    character: WrapLayout,
    limited: WrapLayout,
    hanging: WrapLayout,
    caret: WrapLayout,
}

fn word_rules() -> WrapRules {
    WrapRules::width(COLUMN_WIDTH)
}

fn character_rules() -> WrapRules {
    WrapRules::width(COLUMN_WIDTH).with_break_mode(BreakMode::Character)
}

fn limited_rules() -> WrapRules {
    WrapRules::width(COLUMN_WIDTH)
        .with_maximum_lines(LIMIT_LINES)
        .with_ellipsis(DEFAULT_ELLIPSIS)
}

fn hanging_rules() -> WrapRules {
    WrapRules::width(COLUMN_WIDTH).with_wrapped_line_indent(HANGING_INDENT)
}

fn caret_rules() -> WrapRules {
    WrapRules::width(CARET_WIDTH)
}

/// Registers the word wrap scene.
pub fn register(app: &mut App) {
    app.register_type::<WrapAffinity>()
        .init_resource::<WordWrapState>()
        .register_saved_resource::<WordWrapState>()
        .add_systems(OnEnter(SCREEN), spawn_word_wrap)
        .add_systems(FixedUpdate, advance_clock.run_if(in_state(SCREEN)))
        .add_systems(
            Update,
            (
                move_caret,
                toggle_affinity.run_if(input_just_pressed(KeyCode::KeyA)),
                draw_text,
            )
                .chain()
                .run_if(in_state(SCREEN)),
        );
}

fn spawn_word_wrap(
    mut commands: Commands,
    fonts: Res<GlyphFonts>,
    mut state: ResMut<WordWrapState>,
) -> Result {
    *state = WordWrapState::default();
    let art = GridCanvas::new(ART_COLUMNS, ROWS, ART_FILL);
    let text = TextOverlay::new(&fonts, &DRAWING_FONT, ART_COLUMNS, ROWS)?;
    commands.spawn((
        Name::new(format!("{NAME} stack")),
        GridStack,
        Transform::from_translation(SCENE_TOP_LEFT),
        DemoScreenContent,
        Saved,
        children![
            (Name::new(NAME), TerminalGrid::from(art), DRAWING_FONT),
            (Name::new(TEXT_NAME), text.into_layer()),
        ],
    ));
    Ok(())
}

fn advance_clock(time: Res<Time>, mut state: ResMut<WordWrapState>) {
    state.elapsed_seconds += time.delta_secs();
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CaretMove {
    Left,
    Right,
    Up,
    Down,
}

fn requested_move(keys: &ButtonInput<KeyCode>) -> Option<CaretMove> {
    [
        (KeyCode::ArrowLeft, CaretMove::Left),
        (KeyCode::ArrowRight, CaretMove::Right),
        (KeyCode::ArrowUp, CaretMove::Up),
        (KeyCode::ArrowDown, CaretMove::Down),
    ]
    .into_iter()
    .find(|(key, _)| keys.just_pressed(*key))
    .map(|(_, caret_move)| caret_move)
}

fn move_caret(
    keys: Res<ButtonInput<KeyCode>>,
    mut state: ResMut<WordWrapState>,
    grids: Query<(&Name, &TerminalGrid)>,
) -> Result {
    let Some(caret_move) = requested_move(&keys) else {
        return Ok(());
    };
    let (_, grid) = grids
        .iter()
        .find(|(name, _)| name.as_str() == TEXT_NAME)
        .ok_or(WordWrapError::GridMissing)?;
    let mut layout = WrapLayout::default();
    layout.lay_out_for(grid, CARET_TEXT, &caret_rules());
    state.caret_index = moved_index(state.caret_index, state.affinity, caret_move, &layout)?;
    Ok(())
}

/// The caret position after `caret_move`, with lines taken from `layout` of the caret text. At the
/// first or last character, or the first or last line, the caret stays.
fn moved_index(
    index: usize,
    affinity: WrapAffinity,
    caret_move: CaretMove,
    layout: &WrapLayout,
) -> Result<usize, WordWrapError> {
    match caret_move {
        CaretMove::Left => {
            let before = CARET_TEXT
                .get(..index)
                .ok_or(WordWrapError::CaretOutsideText)?;
            Ok(before
                .char_indices()
                .next_back()
                .map_or(index, |(offset, _)| offset))
        }
        CaretMove::Right => {
            let after = CARET_TEXT
                .get(index..)
                .ok_or(WordWrapError::CaretOutsideText)?;
            Ok(after
                .chars()
                .next()
                .map_or(index, |character| index + character.len_utf8()))
        }
        CaretMove::Up | CaretMove::Down => {
            let line = layout
                .line_of_index(index, affinity)
                .ok_or(WordWrapError::CaretOutsideText)?;
            let column = layout
                .column_of_index(index, affinity)
                .ok_or(WordWrapError::CaretOutsideText)?;
            let target_line = if caret_move == CaretMove::Up {
                line.checked_sub(1)
            } else {
                (line + 1 < layout.line_count()).then_some(line + 1)
            };
            let Some(target_line) = target_line else {
                return Ok(index);
            };
            layout
                .index_at(target_line, column)
                .ok_or(WordWrapError::CaretOutsideText)
        }
    }
}

fn toggle_affinity(mut state: ResMut<WordWrapState>) {
    state.affinity = match state.affinity {
        WrapAffinity::NextLineStart => WrapAffinity::LineEnd,
        WrapAffinity::LineEnd => WrapAffinity::NextLineStart,
    };
}

fn draw_text(
    state: Res<WordWrapState>,
    mut layouts: Local<SceneLayouts>,
    mut grids: Query<(&Name, GridWriter)>,
) -> Result {
    let (_, mut writer) = grids
        .iter_mut()
        .find(|(name, _)| name.as_str() == TEXT_NAME)
        .ok_or(WordWrapError::GridMissing)?;
    draw_scene(&mut writer, &mut layouts, &state)?;
    Ok(())
}

fn label(target: &mut impl DrawTarget, position: IVec2, width_cells: u32, text: &str) {
    target.write_truncated_text(TextLine::new(position, width_cells), text, TEXT_PAINT);
}

fn draw_scene(
    target: &mut impl DrawTarget,
    layouts: &mut SceneLayouts,
    state: &WordWrapState,
) -> Result<(), WordWrapError> {
    layouts.word.lay_out(WORD_TEXT, &word_rules());
    layouts.character.lay_out(WORD_TEXT, &character_rules());
    layouts.limited.lay_out(WORD_TEXT, &limited_rules());
    layouts.hanging.lay_out(WORD_TEXT, &hanging_rules());
    layouts
        .caret
        .lay_out_for(&*target, CARET_TEXT, &caret_rules());

    let left = |row| IVec2::new(LEFT_START, row);
    let right = |row| IVec2::new(RIGHT_START, row);
    label(target, left(MODE_LABEL_ROW), LABEL_WIDTH, "Word mode");
    label(target, right(MODE_LABEL_ROW), LABEL_WIDTH, "Character mode");
    target.write_wrapped_text(left(MODE_TOP_ROW), &layouts.word, TEXT_PAINT);
    target.write_wrapped_text(right(MODE_TOP_ROW), &layouts.character, TEXT_PAINT);

    let cut_off = if layouts.limited.is_truncated() {
        "yes"
    } else {
        "no"
    };
    let limit_label = format!("Two lines at most, cut off: {cut_off}");
    label(target, left(LIMIT_LABEL_ROW), LABEL_WIDTH, &limit_label);
    label(
        target,
        right(LIMIT_LABEL_ROW),
        LABEL_WIDTH,
        "Hanging indent",
    );
    target.write_wrapped_text(left(LIMIT_TOP_ROW), &layouts.limited, TEXT_PAINT);
    target.write_wrapped_text(right(LIMIT_TOP_ROW), &layouts.hanging, TEXT_PAINT);

    draw_scrolling_lines(target, state.elapsed_seconds);
    draw_caret_paragraph(target, layouts, state)
}

fn draw_scrolling_lines(target: &mut impl DrawTarget, elapsed_seconds: f32) {
    let back_and_forth = TextScroll::back_and_forth(SCROLL_CELLS_PER_SECOND, SCROLL_PAUSE_SECONDS);
    let looping = TextScroll::looping(
        SCROLL_CELLS_PER_SECOND,
        SCROLL_PAUSE_SECONDS,
        LOOP_GAP_CELLS,
    );
    let left = |row| IVec2::new(LEFT_START, row);
    label(target, left(BACK_LABEL_ROW), LABEL_WIDTH, "Back and forth");
    label(target, left(LOOP_LABEL_ROW), LABEL_WIDTH, "Looping");
    let back_line = TextLine::new(left(BACK_ROW), SCROLL_WIDTH);
    let loop_line = TextLine::new(left(LOOP_ROW), SCROLL_WIDTH).with_ellipsis(LOOP_ELLIPSIS);
    target.write_scrolling_text(
        back_line,
        SCROLL_TEXT,
        &back_and_forth,
        elapsed_seconds,
        TEXT_PAINT,
    );
    target.write_scrolling_text(
        loop_line,
        SCROLL_TEXT,
        &looping,
        elapsed_seconds,
        TEXT_PAINT,
    );
}

fn draw_caret_paragraph(
    target: &mut impl DrawTarget,
    layouts: &SceneLayouts,
    state: &WordWrapState,
) -> Result<(), WordWrapError> {
    let left = |row| IVec2::new(LEFT_START, row);
    label(
        target,
        left(CARET_LABEL_ROW),
        STATUS_WIDTH,
        "Caret in a wrapped paragraph",
    );
    let paragraph_position = left(CARET_TOP_ROW);
    target.write_wrapped_text(paragraph_position, &layouts.caret, TEXT_PAINT);
    let line = layouts
        .caret
        .line_of_index(state.caret_index, state.affinity)
        .ok_or(WordWrapError::CaretOutsideText)?;
    let column = layouts
        .caret
        .column_of_index(state.caret_index, state.affinity)
        .ok_or(WordWrapError::CaretOutsideText)?;
    // Layout columns count from the paragraph's left edge, so the grid column adds its position.
    let grid_column = paragraph_position.x.saturating_add(column);
    let row = i32::try_from(line).map_or(i32::MAX, |line| CARET_TOP_ROW.saturating_add(line));
    invert_cell(target, IVec2::new(grid_column, row));
    let status = format!(
        "Caret byte {}, line {line}, column {grid_column}, affinity {:?}",
        state.caret_index, state.affinity
    );
    label(target, left(STATUS_ROW), STATUS_WIDTH, &status);
    let WrappedLine {
        start,
        end,
        start_column,
        end_column,
        ..
    } = layouts
        .caret
        .line(line)
        .ok_or(WordWrapError::CaretOutsideText)?;
    let (first_grid_column, last_grid_column) = (
        paragraph_position.x.saturating_add(start_column),
        paragraph_position.x.saturating_add(end_column),
    );
    let line_text = format!(
        "Caret line: bytes {start} to {end}, columns {first_grid_column} to {last_grid_column}"
    );
    label(target, left(LINE_ROW), STATUS_WIDTH, &line_text);
    label(target, left(HELP_ROW), STATUS_WIDTH, HELP_TEXT);
    Ok(())
}

/// Swaps the colors of the cell at `position`, which is how the caret shows. A cell off the grid
/// stays as it is.
fn invert_cell(target: &mut impl DrawTarget, position: IVec2) {
    target.update(position, |cell| {
        cell.with_foreground(Color::BLACK)
            .with_background(Color::WHITE)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawn(state: &WordWrapState) -> GridCanvas {
        let mut canvas = GridCanvas::new(80, ROWS, Cell::default());
        let mut layouts = SceneLayouts::default();
        draw_scene(&mut canvas, &mut layouts, state).expect("the caret is on the paragraph");
        canvas
    }

    fn text_at(canvas: &GridCanvas, x: i32, y: i32, length: i32) -> String {
        (x..x + length)
            .map(|column| {
                canvas
                    .get(IVec2::new(column, y))
                    .map_or('?', |cell| cell.glyph())
            })
            .collect()
    }

    #[test]
    fn word_and_character_mode_wrap_the_same_text_differently() {
        let canvas = drawn(&WordWrapState::default());
        assert_eq!(text_at(&canvas, 1, 2, 25), "The quick brown fox jumps");
        assert_eq!(text_at(&canvas, 1, 3, 27), "over the lazy dog and keeps");
        assert_eq!(text_at(&canvas, 1, 4, 17), "running far away.");
        assert_eq!(text_at(&canvas, 41, 2, 28), "The quick brown fox jumps ov");
        assert_eq!(text_at(&canvas, 41, 3, 28), "er the lazy dog and keeps ru");
        assert_eq!(text_at(&canvas, 41, 4, 15), "nning far away.");
    }

    #[test]
    fn the_line_limit_ends_in_an_ellipsis() {
        let canvas = drawn(&WordWrapState::default());
        assert_eq!(text_at(&canvas, 1, 7, 25), "The quick brown fox jumps");
        assert_eq!(text_at(&canvas, 1, 8, 28), "over the lazy dog and keeps…");
        assert_eq!(
            text_at(&canvas, 1, 6, 31),
            "Two lines at most, cut off: yes"
        );
    }

    #[test]
    fn wrapped_lines_of_the_hanging_indent_start_further_right() {
        let canvas = drawn(&WordWrapState::default());
        assert_eq!(text_at(&canvas, 41, 7, 25), "The quick brown fox jumps");
        assert_eq!(text_at(&canvas, 45, 8, 21), "over the lazy dog and");
        assert_eq!(text_at(&canvas, 45, 9, 23), "keeps running far away.");
    }

    #[test]
    fn the_caret_at_a_soft_wrap_follows_the_affinity() {
        let next = drawn(&WordWrapState::default());
        assert_eq!(
            text_at(&next, 1, STATUS_ROW, 55),
            "Caret byte 22, line 1, column 1, affinity NextLineStart"
        );
        let end = drawn(&WordWrapState {
            affinity: WrapAffinity::LineEnd,
            ..WordWrapState::default()
        });
        assert_eq!(
            text_at(&end, 1, STATUS_ROW, 50),
            "Caret byte 22, line 0, column 22, affinity LineEnd"
        );
    }

    #[test]
    fn the_caret_cell_has_inverted_colors() {
        let canvas = drawn(&WordWrapState::default());
        let caret = canvas.get(IVec2::new(1, CARET_TOP_ROW + 1));
        assert_eq!(caret.map(|cell| cell.glyph()), Some('d'));
        assert_eq!(caret.map(|cell| cell.background()), Some(Color::WHITE));
    }

    #[test]
    fn a_caret_outside_the_paragraph_is_an_error() {
        let mut canvas = GridCanvas::new(80, ROWS, Cell::default());
        let state = WordWrapState {
            caret_index: CARET_TEXT.len() + 1,
            ..WordWrapState::default()
        };
        let result = draw_scene(&mut canvas, &mut SceneLayouts::default(), &state);
        assert!(matches!(result, Err(WordWrapError::CaretOutsideText)));
    }

    #[test]
    fn the_caret_moves_by_characters_and_lines() {
        let next = WrapAffinity::NextLineStart;
        let mut layout = WrapLayout::default();
        layout.lay_out(CARET_TEXT, &caret_rules());
        let moved = |index, caret_move| moved_index(index, next, caret_move, &layout).ok();
        assert_eq!(moved(22, CaretMove::Right), Some(23));
        assert_eq!(moved(22, CaretMove::Left), Some(21));
        assert_eq!(moved(0, CaretMove::Left), Some(0));
        let last = CARET_TEXT.len();
        assert_eq!(moved(last, CaretMove::Right), Some(last));
        assert_eq!(moved(23, CaretMove::Up), Some(1));
        assert_eq!(moved(23, CaretMove::Down), Some(45));
        assert_eq!(moved(2, CaretMove::Up), Some(2));
        assert_eq!(moved(last, CaretMove::Down), Some(last));
    }
}
