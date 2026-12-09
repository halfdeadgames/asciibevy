//! Text styles: underlined and struck-through text drawn by the cell style flags.
//!
//! Mocks two caller tasks. T1 (two-pane file browser): a menu bar whose hotkey letters are
//! underlined, with one entry highlighted as selected. W1 (widget library text field): typed text
//! whose last few characters, the typing preview, are underlined. The scene also shows a quest log
//! with finished items struck through, and a row with both lines on the same cells.
//!
//! All words go on the text layer, which has twice as many columns as the drawing under it; the
//! drawing holds only the bar and the boxes. A style is part of a [`CellPaint`], so the words go
//! through the normal `write_text` with a styled paint.

use asciibevy::prelude::*;
use bevy::prelude::*;

use crate::demo::{
    BOX_FOREGROUND, DRAWING_FONT, DemoScene, DemoScreen, DemoScreenContent, SCENE_TOP_LEFT,
};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::TextStyles);
const NAME: &str = "Text styles";
const ART_COLUMNS: u32 = 40;
const ROWS: u32 = 14;
const ART_BACKGROUND: Color = Color::srgb(0.07, 0.07, 0.12);
const ART_FILL: Cell = Cell::new(' ', Color::WHITE, ART_BACKGROUND);
const BORDER_PAINT: CellPaint = CellPaint::new(BOX_FOREGROUND, ART_BACKGROUND);
const BAR_PAINT: CellPaint = CellPaint::new(Color::WHITE, Color::srgb(0.2, 0.25, 0.35));

const TEXT_PAINT: CellPaint = CellPaint::new(Color::WHITE, Color::NONE);
const LABEL_PAINT: CellPaint = CellPaint::new(Color::srgb(0.7, 0.7, 0.75), Color::NONE);
const DONE_PAINT: CellPaint = CellPaint::new(Color::srgb(0.55, 0.55, 0.6), Color::NONE);
const SELECTED_PAINT: CellPaint = CellPaint::new(Color::BLACK, Color::srgb(1.0, 0.85, 0.3));

const BAR_RECTANGLE: CellRectangle = CellRectangle::new(0, 0, 40, 1);
const FIELD_BOX: CellRectangle = CellRectangle::new(0, 2, 40, 3);
const QUEST_BOX: CellRectangle = CellRectangle::new(0, 5, 40, 6);
const BOTH_BOX: CellRectangle = CellRectangle::new(0, 11, 40, 3);

/// Positions on the text layer, in text columns and rows.
const MENU_START: IVec2 = IVec2::new(2, 0);
const FIELD_START: IVec2 = IVec2::new(2, 3);
const QUEST_TITLE: IVec2 = IVec2::new(2, 6);
const QUEST_FIRST_ITEM: IVec2 = IVec2::new(2, 7);
const BOTH_START: IVec2 = IVec2::new(2, 12);

const MENU_LABELS: [&str; 4] = ["File", "Edit", "View", "Help"];
const SELECTED_MENU_ENTRY: &str = "Edit";
/// Text columns from one menu label to the next: four letters and a gap of two.
const MENU_STEP: usize = 6;
const TYPED_START: IVec2 = IVec2::new(10, 3);
const PREVIEW_START: IVec2 = IVec2::new(22, 3);
/// Text columns from the "[x]" box of a list item to its title.
const QUEST_TITLE_OFFSET: i32 = 4;
const FIELD_LABEL: &str = "Search:";
const TYPED_TEXT: &str = "dungeon craw";
const TYPING_PREVIEW: &str = "ler";
const QUEST_ITEMS: [(bool, &str); 3] = [
    (true, "Find the lantern"),
    (false, "Ask Mira about the key"),
    (true, "Cross the bridge"),
];
const BOTH_TEXT: &str = "Both lines on the same cells";

/// Registers the text styles scene.
pub fn register(app: &mut App) {
    app.add_systems(OnEnter(SCREEN), spawn_text_styles);
}

fn spawn_text_styles(mut commands: Commands, fonts: Res<GlyphFonts>) -> Result {
    let text = TextOverlay::new(&fonts, &DRAWING_FONT, ART_COLUMNS, ROWS)?;
    let text_font = text.font().clone();
    let mut text_canvas = text.into_canvas();
    draw_words(&mut text_canvas);

    let mut art = GridCanvas::new(ART_COLUMNS, ROWS, ART_FILL);
    art.fill_rectangle(BAR_RECTANGLE, ' ', BAR_PAINT);
    art.draw_box(FIELD_BOX, LineStyle::Single, BORDER_PAINT);
    art.draw_box(QUEST_BOX, LineStyle::Single, BORDER_PAINT);
    art.draw_box(BOTH_BOX, LineStyle::Single, BORDER_PAINT);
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
                TerminalGrid::from(text_canvas),
                text_font
            ),
        ],
    ));
    Ok(())
}

/// Writes a menu label whose first letter, the hotkey, is underlined.
fn write_hotkey_label(canvas: &mut GridCanvas, position: IVec2, label: &str, paint: CellPaint) {
    let (hotkey, rest) = label.split_at(1);
    canvas.write_text(position, hotkey, paint.with_style(CellStyle::UNDERLINE));
    canvas.write_text(position + IVec2::X, rest, paint);
}

fn draw_words(canvas: &mut GridCanvas) {
    for (label, x) in MENU_LABELS
        .into_iter()
        .zip((MENU_START.x..).step_by(MENU_STEP))
    {
        let paint = if label == SELECTED_MENU_ENTRY {
            SELECTED_PAINT
        } else {
            TEXT_PAINT
        };
        write_hotkey_label(canvas, IVec2::new(x, MENU_START.y), label, paint);
    }

    canvas.write_text(FIELD_START, FIELD_LABEL, LABEL_PAINT);
    canvas.write_text(TYPED_START, TYPED_TEXT, TEXT_PAINT);
    canvas.write_text(
        PREVIEW_START,
        TYPING_PREVIEW,
        TEXT_PAINT.with_style_added(CellStyle::UNDERLINE),
    );

    canvas.write_text(QUEST_TITLE, "Quest log", LABEL_PAINT);
    let mut item_start = QUEST_FIRST_ITEM;
    for (finished, title) in QUEST_ITEMS {
        let title_start = item_start + IVec2::new(QUEST_TITLE_OFFSET, 0);
        if finished {
            canvas.write_text(item_start, "[x]", DONE_PAINT);
            canvas.write_text(
                title_start,
                title,
                DONE_PAINT.with_style(CellStyle::STRIKETHROUGH),
            );
        } else {
            canvas.write_text(item_start, "[ ]", TEXT_PAINT);
            canvas.write_text(title_start, title, TEXT_PAINT);
        }
        item_start.y += 1;
    }

    canvas.write_text(
        BOTH_START,
        BOTH_TEXT,
        TEXT_PAINT.with_style(CellStyle::UNDERLINE | CellStyle::STRIKETHROUGH),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawn() -> GridCanvas {
        let see_through = Cell::new(' ', Color::WHITE, Color::NONE);
        let mut canvas = GridCanvas::new(ART_COLUMNS * 2, ROWS, see_through);
        draw_words(&mut canvas);
        canvas
    }

    fn style_at(canvas: &GridCanvas, x: i32, y: i32) -> Option<CellStyle> {
        canvas.get(IVec2::new(x, y)).map(Cell::style)
    }

    #[test]
    fn only_the_menu_hotkeys_are_underlined() {
        let canvas = drawn();
        assert_eq!(style_at(&canvas, 2, 0), Some(CellStyle::UNDERLINE));
        assert_eq!(style_at(&canvas, 3, 0), Some(CellStyle::NONE));
        assert_eq!(style_at(&canvas, 8, 0), Some(CellStyle::UNDERLINE));
    }

    #[test]
    fn the_typing_preview_is_underlined_and_the_typed_text_is_not() {
        let canvas = drawn();
        assert_eq!(style_at(&canvas, 21, 3), Some(CellStyle::NONE));
        assert_eq!(style_at(&canvas, 22, 3), Some(CellStyle::UNDERLINE));
        assert_eq!(style_at(&canvas, 24, 3), Some(CellStyle::UNDERLINE));
    }

    #[test]
    fn finished_items_are_struck_through() {
        let canvas = drawn();
        assert_eq!(style_at(&canvas, 6, 7), Some(CellStyle::STRIKETHROUGH));
        assert_eq!(style_at(&canvas, 6, 8), Some(CellStyle::NONE));
    }

    #[test]
    fn the_last_row_has_both_lines() {
        let canvas = drawn();
        let both = CellStyle::UNDERLINE | CellStyle::STRIKETHROUGH;
        assert_eq!(style_at(&canvas, 2, 12), Some(both));
    }
}
