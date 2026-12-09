//! Wrapped, cut-off, and scrolling text: word and character mode side by side, a line limit that
//! ends in an ellipsis, a hanging indent, two scrolling lines, and a caret that the arrow keys move
//! through a wrapped paragraph. A toggles the caret's affinity at a soft wrap.
//!
//! The art layer is 16 by 16 cells. Each wrapped paragraph is a `Panel` layer with a
//! `WrappedText`, in the 8 by 16 text font, which has twice as many columns as the art layer under
//! it, so no layout is kept in a `Local`. The labels, the scrolling lines, and the caret are drawn
//! every frame on a last text layer, which reads the layouts of the limited and the caret
//! paragraphs from their `WrappedText`.
//!
//! Mocks the wrapping part of caller task S2 (wrapped paragraphs that follow their layer) and the
//! caret part of T2 (a caret that moves through wrapped text). It differs from the dream code in
//! one place: the caret is a cell drawn on the labels layer, because a `WrappedText` layer owns
//! every cell of its layer.

use std::fmt;

use asciibevy::{
    BreakMode, DEFAULT_ELLIPSIS, TextScroll, WrapAffinity, WrappedLine, WrappedTextSystems,
    prelude::*, save_state::SaveStateAppExt,
};
use bevy::{input::common_conditions::input_just_pressed, prelude::*};

use crate::demo::{DRAWING_FONT, DemoScene, DemoScreen, DemoScreenContent, SCENE_TOP_LEFT};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::WordWrap);
const NAME: &str = "Word wrap";
const TEXT_NAME: &str = "Word wrap text";
/// The stack counts cells of the text font, so the paragraph rectangles are in text cells.
const TEXT_FONT: GridFont = GridFont::SAIKSISTT_8X16;
/// The rows of each wrapped paragraph layer: enough for the text, up to the next label.
const PARAGRAPH_ROWS: u32 = 4;
const CARET_PARAGRAPH_ROWS: u32 = 5;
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
    CaretOutsideText,
}

impl fmt::Display for WordWrapError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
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

/// Marks the text layer that holds the labels, the scrolling lines, and the caret.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct WordWrapText;

/// Marks the paragraph with the line limit, whose layout says whether it was cut off.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct LimitedParagraph;

/// Marks the paragraph that the caret moves through.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct CaretParagraph;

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
        .register_saved_component::<WordWrapText>()
        .register_saved_component::<LimitedParagraph>()
        .register_saved_component::<CaretParagraph>()
        .add_systems(OnEnter(SCREEN), spawn_word_wrap)
        .add_systems(FixedUpdate, advance_clock.run_if(in_state(SCREEN)))
        .add_systems(
            Update,
            (
                move_caret,
                toggle_affinity.run_if(input_just_pressed(KeyCode::KeyA)),
                draw_text.after(WrappedTextSystems::Layout),
            )
                .chain()
                .run_if(in_state(SCREEN)),
        );
}

/// One wrapped paragraph of the scene: a panel layer over `rectangle` of the text font's cells.
fn paragraph(
    name: &'static str,
    text: &'static str,
    rectangle: CellRectangle,
    rules: WrapRules,
) -> impl Bundle {
    (
        Name::new(format!("{NAME} {name}")),
        Panel::new(rectangle),
        WrappedText::new(text)
            .with_rules(rules)
            .with_paint(TEXT_PAINT),
        OverlayLayer,
    )
}

fn spawn_word_wrap(
    mut commands: Commands,
    fonts: Res<GlyphFonts>,
    mut state: ResMut<WordWrapState>,
) -> Result {
    *state = WordWrapState::default();
    let art = GridCanvas::new(ART_COLUMNS, ROWS, ART_FILL);
    let labels = TextOverlay::new(&fonts, &DRAWING_FONT, ART_COLUMNS, ROWS)?;
    let mut stack = commands.spawn((
        Name::new(format!("{NAME} stack")),
        GridStack,
        StackCellFont::new(TEXT_FONT),
        Transform::from_translation(SCENE_TOP_LEFT),
        DemoScreenContent,
        Saved,
    ));
    stack.push_layer((Name::new(NAME), TerminalGrid::from(art), DRAWING_FONT));
    let block = |column, row| CellRectangle::new(column, row, COLUMN_WIDTH, PARAGRAPH_ROWS);
    let word = paragraph(
        "word",
        WORD_TEXT,
        block(LEFT_START, MODE_TOP_ROW),
        word_rules(),
    );
    let character = paragraph(
        "character",
        WORD_TEXT,
        block(RIGHT_START, MODE_TOP_ROW),
        character_rules(),
    );
    let limited = paragraph(
        "limited",
        WORD_TEXT,
        block(LEFT_START, LIMIT_TOP_ROW),
        limited_rules(),
    );
    let hanging = paragraph(
        "hanging",
        WORD_TEXT,
        block(RIGHT_START, LIMIT_TOP_ROW),
        hanging_rules(),
    );
    let caret_rectangle =
        CellRectangle::new(LEFT_START, CARET_TOP_ROW, CARET_WIDTH, CARET_PARAGRAPH_ROWS);
    let caret = paragraph("caret", CARET_TEXT, caret_rectangle, caret_rules());
    stack.push_layer(word);
    stack.push_layer(character);
    stack.push_layer((LimitedParagraph, limited));
    stack.push_layer(hanging);
    stack.push_layer((CaretParagraph, caret));
    stack.push_layer((Name::new(TEXT_NAME), WordWrapText, labels.into_layer()));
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
    paragraphs: Query<&WrappedText, With<CaretParagraph>>,
) -> Result {
    let Some(caret_move) = requested_move(&keys) else {
        return Ok(());
    };
    let paragraph = paragraphs.single()?;
    state.caret_index = moved_index(
        state.caret_index,
        state.affinity,
        caret_move,
        paragraph.layout(),
    )?;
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

/// What `draw_text` reads from the caret paragraph layer: its text and the cells it shows.
type CaretParagraphData = (&'static WrappedText, &'static TerminalGrid);

/// The caret paragraph layer, never the labels layer.
type CaretParagraphOnly = (With<CaretParagraph>, Without<WordWrapText>);

/// Redraws the labels layer every frame. The paragraphs draw themselves, so this waits for the
/// layout pass of the first frame: until the caret paragraph has lines, there is nothing to say
/// about the caret.
fn draw_text(
    state: Res<WordWrapState>,
    limited: Query<&WrappedText, With<LimitedParagraph>>,
    // The labels layer and the caret paragraph are different entities; the filters say so, since
    // both queries reach a `TerminalGrid`.
    caret: Query<CaretParagraphData, CaretParagraphOnly>,
    mut text_layers: Query<GridWriter, (With<WordWrapText>, Without<CaretParagraph>)>,
) -> Result {
    let limited = limited.single()?;
    let (caret, caret_grid) = caret.single()?;
    if caret.layout().line_count() == 0 {
        return Ok(());
    }
    let mut writer = text_layers.single_mut()?;
    let area = writer.area();
    writer.fill_rectangle(area, ' ', CellPaint::new(Color::WHITE, Color::NONE));
    draw_labels(
        &mut writer,
        &state,
        limited.layout().is_truncated(),
        caret.layout(),
        &|cell| caret_grid.get(cell).map_or(' ', |found| found.glyph()),
    )?;
    Ok(())
}

fn label(target: &mut impl DrawTarget, position: IVec2, width_cells: u32, text: &str) {
    target.write_truncated_text(TextLine::new(position, width_cells), text, TEXT_PAINT);
}

fn draw_labels(
    target: &mut impl DrawTarget,
    state: &WordWrapState,
    limited_is_truncated: bool,
    caret_layout: &WrapLayout,
    paragraph_glyph: &impl Fn(IVec2) -> char,
) -> Result<(), WordWrapError> {
    let left = |row| IVec2::new(LEFT_START, row);
    let right = |row| IVec2::new(RIGHT_START, row);
    label(target, left(MODE_LABEL_ROW), LABEL_WIDTH, "Word mode");
    label(target, right(MODE_LABEL_ROW), LABEL_WIDTH, "Character mode");

    let cut_off = if limited_is_truncated { "yes" } else { "no" };
    let limit_label = format!("Two lines at most, cut off: {cut_off}");
    label(target, left(LIMIT_LABEL_ROW), LABEL_WIDTH, &limit_label);
    label(
        target,
        right(LIMIT_LABEL_ROW),
        LABEL_WIDTH,
        "Hanging indent",
    );

    draw_scrolling_lines(target, state.elapsed_seconds);
    draw_caret_status(target, caret_layout, paragraph_glyph, state)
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

fn draw_caret_status(
    target: &mut impl DrawTarget,
    caret_layout: &WrapLayout,
    paragraph_glyph: &impl Fn(IVec2) -> char,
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
    let line = caret_layout
        .line_of_index(state.caret_index, state.affinity)
        .ok_or(WordWrapError::CaretOutsideText)?;
    let column = caret_layout
        .column_of_index(state.caret_index, state.affinity)
        .ok_or(WordWrapError::CaretOutsideText)?;
    // Layout columns count from the paragraph's left edge, so the grid column adds its position.
    let grid_column = paragraph_position.x.saturating_add(column);
    let row = i32::try_from(line).map_or(i32::MAX, |line| CARET_TOP_ROW.saturating_add(line));
    // The paragraph layer's own cells start at its top left, so its cell is (column, line).
    let paragraph_cell = IVec2::new(column, i32::try_from(line).unwrap_or(i32::MAX));
    draw_caret_cell(
        target,
        IVec2::new(grid_column, row),
        paragraph_glyph(paragraph_cell),
    );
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
    } = caret_layout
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

/// Draws the caret as `glyph`, the glyph the paragraph layer shows at the caret's cell, in
/// inverted colors on the labels layer, over the paragraph layer below. At a line end that is a
/// blank cell, and at a soft wrap with next-line-start affinity it is the next line's first
/// character.
fn draw_caret_cell(target: &mut impl DrawTarget, position: IVec2, glyph: char) {
    target.update(position, |_| Cell::new(glyph, Color::BLACK, Color::WHITE));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caret_layout() -> WrapLayout {
        let mut layout = WrapLayout::default();
        layout.lay_out(CARET_TEXT, &caret_rules());
        layout
    }

    /// What the caret paragraph layer shows, from the layer's top left.
    fn caret_paragraph() -> GridCanvas {
        let mut canvas = GridCanvas::new(CARET_WIDTH, CARET_PARAGRAPH_ROWS, Cell::default());
        canvas.write_wrapped_text(IVec2::ZERO, &caret_layout(), TEXT_PAINT);
        canvas
    }

    fn drawn(state: &WordWrapState) -> GridCanvas {
        let mut canvas = GridCanvas::new(80, ROWS, Cell::default());
        let paragraph = caret_paragraph();
        let glyph = |cell| paragraph.get(cell).map_or(' ', |found| found.glyph());
        draw_labels(&mut canvas, state, true, &caret_layout(), &glyph)
            .expect("the caret is on the paragraph");
        canvas
    }

    /// What a paragraph layer shows: the text wrapped with `rules`, from the layer's top left.
    fn wrapped(rules: &WrapRules) -> (GridCanvas, WrapLayout) {
        let mut canvas = GridCanvas::new(COLUMN_WIDTH, PARAGRAPH_ROWS, Cell::default());
        let mut layout = WrapLayout::default();
        layout.lay_out(WORD_TEXT, rules);
        canvas.write_wrapped_text(IVec2::ZERO, &layout, TEXT_PAINT);
        (canvas, layout)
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
        let (word, _) = wrapped(&word_rules());
        assert_eq!(text_at(&word, 0, 0, 25), "The quick brown fox jumps");
        assert_eq!(text_at(&word, 0, 1, 27), "over the lazy dog and keeps");
        assert_eq!(text_at(&word, 0, 2, 17), "running far away.");
        let (character, _) = wrapped(&character_rules());
        assert_eq!(
            text_at(&character, 0, 0, 28),
            "The quick brown fox jumps ov"
        );
        assert_eq!(
            text_at(&character, 0, 1, 28),
            "er the lazy dog and keeps ru"
        );
        assert_eq!(text_at(&character, 0, 2, 15), "nning far away.");
    }

    #[test]
    fn the_line_limit_ends_in_an_ellipsis() {
        let (limited, layout) = wrapped(&limited_rules());
        assert!(layout.is_truncated());
        assert_eq!(text_at(&limited, 0, 0, 25), "The quick brown fox jumps");
        assert_eq!(text_at(&limited, 0, 1, 28), "over the lazy dog and keeps…");
        let labels = drawn(&WordWrapState::default());
        assert_eq!(
            text_at(&labels, 1, LIMIT_LABEL_ROW, 31),
            "Two lines at most, cut off: yes"
        );
    }

    #[test]
    fn wrapped_lines_of_the_hanging_indent_start_further_right() {
        let (hanging, _) = wrapped(&hanging_rules());
        assert_eq!(text_at(&hanging, 0, 0, 25), "The quick brown fox jumps");
        assert_eq!(text_at(&hanging, 4, 1, 21), "over the lazy dog and");
        assert_eq!(text_at(&hanging, 4, 2, 23), "keeps running far away.");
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
    fn the_caret_shows_the_glyph_of_its_own_cell_for_both_affinities() {
        // Line end: the status says grid column 22, the blank cell after "five " (paragraph
        // column 21), not the "d" at byte 22.
        let end = drawn(&WordWrapState {
            affinity: WrapAffinity::LineEnd,
            ..WordWrapState::default()
        });
        let cell = end.get(IVec2::new(22, CARET_TOP_ROW));
        assert_eq!(cell.map(|found| found.glyph()), Some(' '));
        assert_eq!(cell.map(|found| found.background()), Some(Color::WHITE));
        // Next line start at byte 43: the "t" of "then".
        let next = drawn(&WordWrapState {
            caret_index: 43,
            ..WordWrapState::default()
        });
        let cell = next.get(IVec2::new(1, CARET_TOP_ROW + 2));
        assert_eq!(cell.map(|found| found.glyph()), Some('t'));
        assert_eq!(cell.map(|found| found.background()), Some(Color::WHITE));
        assert_eq!(cell.map(|found| found.foreground()), Some(Color::BLACK));
    }

    #[test]
    fn a_caret_outside_the_paragraph_is_an_error() {
        let mut canvas = GridCanvas::new(80, ROWS, Cell::default());
        let state = WordWrapState {
            caret_index: CARET_TEXT.len() + 1,
            ..WordWrapState::default()
        };
        let result = draw_labels(&mut canvas, &state, true, &caret_layout(), &|_| ' ');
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
