//! Wide characters: Latin and Chinese or Japanese text on a grid that gives wide characters two
//! cells, drawn in GNU Unifont.
//!
//! Mocks two caller tasks. S2 (scrolling journal): a journal entry that mixes English with
//! Japanese, wrapped inside a framed area, and a title centered with
//! [`DrawTarget::text_width_cells`]. W1 (widget library text field): a one-line field whose caret
//! the Left and Right keys move by character, and a click on either half of a wide character
//! puts the caret there, because picking reports the lead cell. The caret column comes from a
//! [`WrapLayout`] built with the grid's own wide-character setting, so it follows the cells.
//!
//! All words go on the text layer, which has twice as many columns as the drawing under it and
//! uses Unifont's 8 by 16 cells with [`WideCharacters::TwoCells`]; the drawing holds only the
//! frames.

use std::fmt;

use asciibevy::{
    TrueTypeEdges, TrueTypeSettings, WrapAffinity, prelude::*, save_state::SaveStateAppExt,
};
use bevy::prelude::*;

use crate::demo::{
    BOX_FOREGROUND, DRAWING_FONT, DemoScene, DemoScreen, DemoScreenContent, SCENE_TOP_LEFT,
};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::WideCharacters);
const NAME: &str = "Wide characters";
const UNIFONT: GridFont = GridFont::named_static("Unifont");
const UNIFONT_FILE: &str = "fonts/unifont/unifont-18.0.02.otf";
/// Pixels per em; Unifont then makes cells of 8 by 16 pixels.
const UNIFONT_PIXEL_HEIGHT: u32 = 16;
const HARD_EDGE_THRESHOLD: u8 = 128;

const ART_COLUMNS: u32 = 40;
const ROWS: u32 = 13;
const TEXT_COLUMNS_PER_ART_COLUMN: u32 = 2;
const ART_BACKGROUND: Color = Color::srgb(0.07, 0.07, 0.12);
const ART_FILL: Cell = Cell::new(' ', Color::WHITE, ART_BACKGROUND);
const BORDER_PAINT: CellPaint = CellPaint::new(BOX_FOREGROUND, ART_BACKGROUND);
const JOURNAL_BOX: CellRectangle = CellRectangle::new(0, 2, 22, 6);
const FIELD_BOX: CellRectangle = CellRectangle::new(0, 9, 22, 3);

const TITLE_PAINT: CellPaint = CellPaint::new(Color::srgb(1.0, 0.85, 0.3), Color::NONE);
const TEXT_PAINT: CellPaint = CellPaint::new(Color::WHITE, Color::NONE);
const LABEL_PAINT: CellPaint = CellPaint::new(Color::srgb(0.7, 0.7, 0.75), Color::NONE);
const FIELD_PAINT: CellPaint = CellPaint::new(Color::WHITE, Color::srgb(0.12, 0.14, 0.22));
const CARET_PAINT: CellPaint = CellPaint::new(Color::BLACK, Color::srgb(1.0, 0.85, 0.3));

/// Positions on the text layer, in text columns and rows.
const TITLE_ROW: i32 = 0;
const JOURNAL_POSITION: IVec2 = IVec2::new(2, 3);
const JOURNAL_WIDTH: u32 = 40;
const FIELD_POSITION: IVec2 = IVec2::new(2, 10);
const FIELD_WIDTH: u32 = 40;
const STATUS_POSITION: IVec2 = IVec2::new(46, 3);
const STATUS_WIDTH: u32 = 32;
const HINT_POSITION: IVec2 = IVec2::new(2, 12);
const HINT_WIDTH: u32 = 76;

const TITLE: &str = "Journal 日記";
const JOURNAL: &str =
    "Day 3: 今日は雨でした。The road to 北の町 is closed, so we wait at the inn. 旅は明日に続く。";
const FIELD_TEXT: &str = "Rain 雨 and 雪 snow";
const HINT: &str = "Left and Right move the caret, or click a character in the field.";

/// Where the caret of the text field is, as a byte offset into [`FIELD_TEXT`] on a character
/// boundary. It sits on the text layer, which is saved, so a load puts the caret back.
#[derive(Component, Reflect, Default, Debug, PartialEq, Eq)]
#[reflect(Component, Default)]
struct FieldCaret {
    index: usize,
}

/// Why the scene could not place the caret.
#[derive(Debug)]
enum WideCharactersError {
    CaretOutsideText,
}

impl fmt::Display for WideCharactersError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CaretOutsideText => {
                write!(
                    formatter,
                    "the caret is not on a character of the field text"
                )
            }
        }
    }
}

impl std::error::Error for WideCharactersError {}

/// Registers the Unifont font and the wide characters scene.
pub fn register(app: &mut App) {
    app.register_true_type_font(
        UNIFONT,
        UNIFONT_FILE,
        TrueTypeSettings::new(UNIFONT_PIXEL_HEIGHT).with_edges(TrueTypeEdges::Hard {
            threshold: HARD_EDGE_THRESHOLD,
        }),
    )
    .register_saved_component::<FieldCaret>()
    .add_observer(place_caret_on_click)
    .add_systems(OnEnter(SCREEN), spawn_wide_characters)
    .add_systems(
        Update,
        (move_caret, draw_text).chain().run_if(in_state(SCREEN)),
    );
}

fn spawn_wide_characters(mut commands: Commands) {
    let text = TextOverlay::from_text_font(UNIFONT, TEXT_COLUMNS_PER_ART_COLUMN, ART_COLUMNS, ROWS)
        .with_wide_characters(WideCharacters::TwoCells);
    let mut art = GridCanvas::new(ART_COLUMNS, ROWS, ART_FILL);
    art.draw_box(JOURNAL_BOX, LineStyle::Single, BORDER_PAINT);
    art.draw_box(FIELD_BOX, LineStyle::Single, BORDER_PAINT);
    commands.spawn((
        Name::new(format!("{NAME} stack")),
        GridStack,
        Transform::from_translation(SCENE_TOP_LEFT),
        DemoScreenContent,
        Saved,
        children![
            (Name::new(NAME), TerminalGrid::from(art), DRAWING_FONT),
            (
                Name::new(format!("{NAME} text")),
                text.into_layer(),
                FieldCaret::default(),
            ),
        ],
    ));
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CaretMove {
    Left,
    Right,
}

/// The caret position after `caret_move`. At the first or last character the caret stays.
fn moved_index(index: usize, caret_move: CaretMove) -> Result<usize, WideCharactersError> {
    match caret_move {
        CaretMove::Left => {
            let before = FIELD_TEXT
                .get(..index)
                .ok_or(WideCharactersError::CaretOutsideText)?;
            Ok(before
                .char_indices()
                .next_back()
                .map_or(index, |(offset, _)| offset))
        }
        CaretMove::Right => {
            let after = FIELD_TEXT
                .get(index..)
                .ok_or(WideCharactersError::CaretOutsideText)?;
            Ok(after
                .chars()
                .next()
                .map_or(index, |character| index + character.len_utf8()))
        }
    }
}

fn move_caret(keys: Res<ButtonInput<KeyCode>>, mut carets: Query<&mut FieldCaret>) -> Result {
    let mut caret = carets.single_mut()?;
    for (key, caret_move) in [
        (KeyCode::ArrowLeft, CaretMove::Left),
        (KeyCode::ArrowRight, CaretMove::Right),
    ] {
        if keys.just_pressed(key) {
            caret.index = moved_index(caret.index, caret_move)?;
        }
    }
    Ok(())
}

/// Puts the caret on the character that was clicked in the field. Picking reports the lead cell
/// for either half of a wide character, so the click needs no width math here.
fn place_caret_on_click(
    on: On<PointerClick>,
    pointer: GridPointer,
    mut layers: Query<(&mut FieldCaret, &TerminalGrid)>,
) -> Result {
    // Clicks bubble up from every grid and its stack; only the text layer has a caret.
    let Ok((mut caret, grid)) = layers.get_mut(on.entity) else {
        return Ok(());
    };
    // A hit with no cell (the point is off the layer) places no caret.
    let Some(cell) = pointer.cell_at_hit(on.entity, &on.hit) else {
        return Ok(());
    };
    if cell.y != FIELD_POSITION.y {
        return Ok(());
    }
    let mut field = WrapLayout::default();
    field.lay_out_for(grid, FIELD_TEXT, &WrapRules::width(FIELD_WIDTH));
    // A column with no character leaves the caret where it was.
    if let Some(index) = field.index_at(0, cell.x - FIELD_POSITION.x) {
        caret.index = index;
    }
    Ok(())
}

fn draw_text(mut layers: Query<(&FieldCaret, GridWriter)>) -> Result {
    let (caret, mut writer) = layers.single_mut()?;
    draw_scene(&mut writer, caret.index)?;
    Ok(())
}

fn draw_scene(target: &mut impl DrawTarget, caret_index: usize) -> Result<(), WideCharactersError> {
    let title_width = target.text_width_cells(TITLE);
    let title_x = (target.width().saturating_sub(title_width) / 2).cast_signed();
    target.write_truncated_text(
        TextLine::new(IVec2::new(title_x, TITLE_ROW), title_width),
        TITLE,
        TITLE_PAINT,
    );

    let mut journal = WrapLayout::default();
    journal.lay_out_for(&*target, JOURNAL, &WrapRules::width(JOURNAL_WIDTH));
    target.write_wrapped_text(JOURNAL_POSITION, &journal, TEXT_PAINT);

    let mut field = WrapLayout::default();
    field.lay_out_for(&*target, FIELD_TEXT, &WrapRules::width(FIELD_WIDTH));
    // Clear the whole field row first, so a caret drawn on an earlier frame never stays behind.
    target.write_truncated_text(TextLine::new(FIELD_POSITION, FIELD_WIDTH), "", FIELD_PAINT);
    target.write_wrapped_text(FIELD_POSITION, &field, FIELD_PAINT);
    let (caret_column, caret_width) = field
        .cells_of_index(caret_index, WrapAffinity::default())
        .ok_or(WideCharactersError::CaretOutsideText)?;
    // The layout gives the column and the width; the glyph is still needed to draw the character
    // again under the caret. At the end of the text the caret sits on a blank cell.
    let caret_character = FIELD_TEXT
        .get(caret_index..)
        .and_then(|rest| rest.chars().next())
        .unwrap_or(' ')
        .to_string();
    target.write_truncated_text(
        TextLine::new(
            IVec2::new(FIELD_POSITION.x + caret_column, FIELD_POSITION.y),
            caret_width,
        ),
        &caret_character,
        CARET_PAINT,
    );

    let status = format!("Caret: byte {caret_index}, column {caret_column}");
    target.write_truncated_text(
        TextLine::new(STATUS_POSITION, STATUS_WIDTH),
        &status,
        LABEL_PAINT,
    );
    target.write_truncated_text(TextLine::new(HINT_POSITION, HINT_WIDTH), HINT, LABEL_PAINT);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawn(caret_index: usize) -> Result<GridCanvas, WideCharactersError> {
        let mut canvas = GridCanvas::new(
            ART_COLUMNS * TEXT_COLUMNS_PER_ART_COLUMN,
            ROWS,
            Cell::new(' ', Color::WHITE, Color::NONE),
        )
        .with_wide_characters(WideCharacters::TwoCells);
        draw_scene(&mut canvas, caret_index)?;
        Ok(canvas)
    }

    /// The glyphs of a row part, one per cell: a continuation cell reads as a space.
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
    fn the_title_is_centered_by_its_cell_width() -> Result<(), WideCharactersError> {
        let canvas = drawn(0)?;
        assert_eq!(text_at(&canvas, 34, 0, 12), "Journal 日 記 ");
        assert_eq!(text_at(&canvas, 33, 0, 1), " ");
        Ok(())
    }

    #[test]
    fn the_journal_wraps_by_cell_width() -> Result<(), WideCharactersError> {
        let canvas = drawn(0)?;
        assert_eq!(
            text_at(&canvas, 2, 3, 34),
            "Day 3: 今 日 は 雨 で し た 。 The road to"
        );
        assert_eq!(
            text_at(&canvas, 2, 4, 40),
            "北 の 町  is closed, so we wait at the inn."
        );
        assert_eq!(text_at(&canvas, 2, 5, 16), "旅 は 明 日 に 続 く 。 ");
        Ok(())
    }

    #[test]
    fn the_caret_covers_both_cells_of_a_wide_character() -> Result<(), WideCharactersError> {
        // "Rain " is 5 bytes, so byte 5 is 雨, which starts at field column 5.
        let canvas = drawn(5)?;
        let background = |x| canvas.get(IVec2::new(x, 10)).map(Cell::background);
        assert_eq!(background(7), Some(Color::srgb(1.0, 0.85, 0.3)));
        assert_eq!(background(8), Some(Color::srgb(1.0, 0.85, 0.3)));
        assert_ne!(background(9), background(8));
        assert_eq!(text_at(&canvas, 46, 3, 23), "Caret: byte 5, column 5");
        Ok(())
    }

    #[test]
    fn the_caret_at_the_end_sits_on_a_blank_cell() -> Result<(), WideCharactersError> {
        let end = FIELD_TEXT.len();
        let canvas = drawn(end)?;
        let columns = canvas.text_width_cells(FIELD_TEXT).cast_signed();
        let background = canvas
            .get(IVec2::new(FIELD_POSITION.x + columns, FIELD_POSITION.y))
            .map(Cell::background);
        assert_eq!(background, Some(Color::srgb(1.0, 0.85, 0.3)));
        Ok(())
    }

    #[test]
    fn a_caret_left_at_the_end_is_cleared_when_it_moves_away() -> Result<(), WideCharactersError> {
        let mut canvas = GridCanvas::new(
            ART_COLUMNS * TEXT_COLUMNS_PER_ART_COLUMN,
            ROWS,
            Cell::new(' ', Color::WHITE, Color::NONE),
        )
        .with_wide_characters(WideCharacters::TwoCells);
        draw_scene(&mut canvas, FIELD_TEXT.len())?;
        draw_scene(&mut canvas, 0)?;
        let end_column = canvas.text_width_cells(FIELD_TEXT).cast_signed();
        let end_cell = canvas
            .get(IVec2::new(FIELD_POSITION.x + end_column, FIELD_POSITION.y))
            .copied();
        assert_eq!(
            end_cell.map(|cell| cell.background()),
            Some(Color::srgb(0.12, 0.14, 0.22))
        );
        Ok(())
    }

    #[test]
    fn a_caret_inside_a_character_is_an_error() {
        assert!(drawn(6).is_err());
    }

    #[test]
    fn the_caret_moves_by_characters_and_stops_at_the_ends() {
        let rain = "Rain ".len();
        assert_eq!(moved_index(0, CaretMove::Left).ok(), Some(0));
        assert_eq!(moved_index(0, CaretMove::Right).ok(), Some(1));
        assert_eq!(moved_index(rain, CaretMove::Right).ok(), Some(rain + 3));
        assert_eq!(moved_index(rain + 3, CaretMove::Left).ok(), Some(rain));
        let end = FIELD_TEXT.len();
        assert_eq!(moved_index(end, CaretMove::Right).ok(), Some(end));
        assert!(moved_index(rain + 1, CaretMove::Right).is_err());
    }
}
