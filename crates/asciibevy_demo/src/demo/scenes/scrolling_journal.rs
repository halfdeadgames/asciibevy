//! A scrolling story journal as one caller would build it: a `GridStack` with two panel layers.
//!
//! The left layer is a `Panel` holding hyphenated `WrappedText` and `PagedText`; its chapter
//! headings use a `heading` style that the scene registers in `TextStyles`, and the day names use
//! color tags. Both page panels are as tall as the scene allows. The right layer is a `Panel` with a `GlyphArt` of the journal map. Neither layer
//! builds a grid: each panel sizes its own to its rectangle of stack cells. PageDown and PageUp
//! turn the pages. A third panel layer holds the key hints and the page number.
//!
//! Mocks caller task S2 (a story page: styled, hyphenated text that pages, beside an art panel).
//! The scene has no save code of its own: `WrappedText`, `PagedText`, and `GlyphArt` are saved by
//! the engine, so a load brings back the same page with its map.

use asciibevy::{PagedTextSystems, WrappedTextSystems, prelude::*, save_state::SaveStateAppExt};
use bevy::{ecs::reflect::ReflectComponent, prelude::*};

use crate::demo::{DemoScene, DemoScreen, DemoScreenContent, SCENE_TOP_LEFT};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::ScrollingJournal);
const NAME: &str = "Scrolling journal";
const JOURNAL_NAME: &str = "Scrolling journal text";
const MAP_NAME: &str = "Scrolling journal map";
const LABELS_NAME: &str = "Scrolling journal labels";
const MAP_PATH: &str = "art/journal-map.png";
/// The stack counts cells of the text font, so the rectangles below are in text cells.
const TEXT_FONT: GridFont = GridFont::SAIKSISTT_8X16;
/// The scene is 43 rows tall: the page panels, one gap row, and the three label rows.
const PAGE_ROWS: u32 = 39;
const JOURNAL_COLUMNS: u32 = 70;
/// The rest of the screen's 158 text columns after the journal and the gap.
const MAP_COLUMNS: u32 = 86;
const GAP_COLUMNS: u32 = 2;
const LABEL_ROWS: u32 = 3;
const LABEL_GAP_ROWS: u32 = 1;
const JOURNAL_RECTANGLE: CellRectangle = CellRectangle::new(0, 0, JOURNAL_COLUMNS, PAGE_ROWS);
const MAP_RECTANGLE: CellRectangle = CellRectangle::new(
    (JOURNAL_COLUMNS + GAP_COLUMNS).cast_signed(),
    0,
    MAP_COLUMNS,
    PAGE_ROWS,
);
const LABELS_RECTANGLE: CellRectangle = CellRectangle::new(
    0,
    (PAGE_ROWS + LABEL_GAP_ROWS).cast_signed(),
    JOURNAL_COLUMNS + GAP_COLUMNS + MAP_COLUMNS,
    LABEL_ROWS,
);
const HEADING_PAINT: CellPaint = CellPaint::new(Color::BLACK, Color::srgb(1.0, 0.85, 0.3));
const LABEL_PAINT: CellPaint = CellPaint::new(Color::WHITE, Color::BLACK);
const TITLE_ROW: i32 = 0;
const HELP_ROW: i32 = 1;
const PAGE_ROW: i32 = 2;

/// Two chapters of prose, long enough for at least three pages of 39 lines at 70 columns. The
/// scene does not break the text to the page size: paging follows the wrapped lines.
const STORY: &str = "[heading]Chapter one[/]\n\
    [skyblue]Monday.[/] Winter came early. The sea rose higher than anyone remembered, and the \
    [red]extraordinary[/] storm shook the old lighthouse through the whole night. By morning the \
    keeper had written down every observation in his weathered notebook, hoping that the \
    fortifications had survived, and that the supply boat would still find the harbor channel \
    open when the weather finally turned.\n\
    [skyblue]Tuesday.[/] The following day was calm, and the keeper walked the entire gallery \
    with a lantern and a ball of twine, testing every railing and every bolt. Several of the \
    brackets had loosened, and the westernmost window of the lamp room had cracked from corner \
    to corner, though the glass held together and the lamp itself burned without a flicker.\n\
    [skyblue]Wednesday.[/] A gull has built an untidy nest on the sill of the lamp room, \
    using seaweed, string, and a single page torn from last year's almanac. The keeper decided \
    that the bird could stay until the eggs hatched, since the disturbance of moving it would \
    probably cause more trouble than the nest itself, and the company was not unwelcome during \
    the long evenings.\n\
    [skyblue]Thursday.[/] Fog again, thick and motionless. The fog bell rang every minute from \
    dusk until dawn, and the keeper counted the strokes aloud to keep himself awake, losing his \
    place twice somewhere past four thousand. Nothing was seen of any ship, but toward morning \
    a deep horn answered faintly from the south, and he rang the bell a little harder.\n\
    [skyblue]Friday.[/] The fog lifted at noon like a curtain drawn back from a window, and \
    there, less than a mile off the rocks, lay a small grey steamer with her anchor down and \
    her crew leaning on the rail. The keeper signaled with the flag lamp, and after a long \
    pause a lantern blinked back an apology for the trouble and a request for fresh water.\n\
    [skyblue]Saturday.[/] Two sailors rowed ashore at first light, thin and sunburned, carrying \
    empty casks between them. The keeper filled the casks from the cistern, refused any payment, \
    and was rewarded instead with a handful of strange dried fruit and an astonishing story \
    about a harbor where the tide came in twice a day and went out only once.\n\
    [skyblue]Sunday.[/] A quiet day of rest. The steamer was gone before breakfast, leaving \
    only a smear of coal smoke on the horizon. The keeper wrote a long letter to his sister, \
    describing the gull, the fog, and the sailors, then burned the first draft in the stove \
    because it sounded far too cheerful for a man who claimed to enjoy solitude.\n\
    [skyblue]Monday.[/] The barometer fell all morning, slowly at first and then with a sudden \
    lurch, and by afternoon the sky had turned the color of a bruise. The keeper lit the lamp \
    early, checked the shutters, filled every bucket in the tower, and sat by the window with \
    his notebook, waiting for the storm that every instrument in the house had promised.\n\
    [heading]Chapter two[/]\n\
    The supply boat brought more than the letter. Behind the crates of provisions came an \
    extraordinary collection of instruments: a brass barometer, a new fog signal, and a \
    [seagreen]weathervane[/] that the lighthouse authority insisted upon, though nobody could \
    explain why a lighthouse needed one.\n\
    Installing the equipment occupied the whole of the following week. The keeper discovered that \
    the original fortifications had been undermined by the winter storms, and that the \
    foundation required considerable reinforcement before the new signal could be mounted safely \
    above the gallery.\n\
    By the end of the month the work was finished. [orange]The lamp burned brighter than \
    ever[/], and the keeper, exhausted but satisfied, wrote one final observation in his \
    weathered notebook before blowing out the candle and climbing the long spiral staircase to \
    bed.\n\
    The winter that followed was uncharacteristically mild, and the keeper spent the long \
    evenings copying the old logbooks into a new ledger, because the oldest volumes had begun \
    to crumble at the edges. Reading the handwriting of his predecessors, he found remarks about \
    storms, shipwrecks, and unexplained lights far out on the water, each recorded in the same \
    patient and unhurried manner, as though the sea had always behaved in exactly this way.\n\
    In the spring a surveyor arrived with a tripod, a chain, and a great deal of paper. He \
    measured the island from end to end, argued politely about the position of the \
    [seagreen]northern reef[/], and drew a map so careful that the keeper pinned it above the \
    stove and studied it every night, finding in its small, exact lines a quiet kind of company.\n\
    Summer brought visitors, which the keeper had not expected. A party of [orange]botanists[/] \
    spent three weeks on the island cataloguing the tiny flowers that grew in the cracks of \
    the cliffs, and they filled the kitchen every evening with pressed specimens, loud \
    arguments about Latin names, and an unreasonable quantity of strong tea.\n\
    One of them, a quiet woman with ink-stained fingers, climbed the tower every night to \
    watch the lamp turn. She asked how the lens was ground, how the clockwork was wound, and \
    how a person could bear to sleep through the day, and the keeper, who had never been asked \
    such questions, found that he had answers for all of them.\n\
    When the botanists left, the island seemed larger and emptier than before. The keeper \
    swept the kitchen, oiled the hinges of the great door, and discovered a forgotten \
    [seagreen]sprig of sea thrift[/] pressed between the pages of the logbook, pale and \
    brittle, marking the entry for the night of the first storm.\n\
    Autumn returned with the old routine of fog, wind, and lamplight. The keeper no longer \
    minded. He had learned to read the weather in the color of the water and the temper of the \
    gulls, and he trusted the lamp to find its own way across the dark, as it had done \
    every night for more than a hundred years, long before he arrived.\n\
    On the last page of the ledger he wrote a single line, [orange]All lights burning[/], \
    and underlined it twice. Then he closed the book, banked the stove, and climbed the stairs \
    one more time to look at the sea, which was calm, and silver, and utterly indifferent to \
    the small flame that watched over it.";

/// The journal's text, as a caller would load it from a file or a story crate.
#[derive(Resource, Debug)]
struct StoryText {
    markup: String,
}

/// Marks the layer that holds the journal text.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct Journal;

/// Marks the layer that holds the map art.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct MapLayer;

/// Marks the layer with the key hints and the page number.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct JournalLabels;

/// Registers the scrolling journal scene.
pub fn register(app: &mut App) {
    app.insert_resource(StoryText {
        markup: STORY.to_owned(),
    })
    .register_saved_component::<Journal>()
    .register_saved_component::<MapLayer>()
    .register_saved_component::<JournalLabels>()
    .add_systems(OnEnter(SCREEN), (setup_styles, spawn_journal))
    .add_systems(
        Update,
        (
            turn_pages.before(PagedTextSystems),
            write_labels.after(WrappedTextSystems::Draw),
        )
            .run_if(in_state(SCREEN)),
    );
}

fn setup_styles(mut styles: ResMut<TextStyles>) {
    styles.add("heading", HEADING_PAINT);
}

fn spawn_journal(mut commands: Commands, story: Res<StoryText>) {
    let mut screen = commands.spawn((
        Name::new(NAME),
        GridStack,
        StackCellFont::new(TEXT_FONT),
        Transform::from_translation(SCENE_TOP_LEFT),
        DemoScreenContent,
        Saved,
    ));
    screen.push_layer((
        Name::new(JOURNAL_NAME),
        Journal,
        Panel::new(JOURNAL_RECTANGLE),
        WrappedText::new(story.markup.clone()).with_rules(WrapRules::hyphenated()),
        PagedText::new(),
        OverlayLayer,
    ));
    screen.push_layer((
        Name::new(MAP_NAME),
        MapLayer,
        Panel::new(MAP_RECTANGLE),
        GlyphArt::from_image(MAP_PATH)
            .with_fit(GlyphArtFit::Fit)
            .with_anchor(GlyphArtAnchor::Center),
        OverlayLayer,
    ));
    screen.push_layer((
        Name::new(LABELS_NAME),
        JournalLabels,
        Panel::new(LABELS_RECTANGLE),
        OverlayLayer,
    ));
}

fn turn_pages(
    keys: Res<ButtonInput<KeyCode>>,
    mut journals: Query<&mut PagedText, With<Journal>>,
) -> Result {
    let mut journal = journals.single_mut()?;
    if keys.just_pressed(KeyCode::PageDown) {
        journal.next_page();
    }
    if keys.just_pressed(KeyCode::PageUp) {
        journal.previous_page();
    }
    Ok(())
}

/// The page line: "Page 2 of 3", or a placeholder until the first layout pass has counted pages.
fn page_line(page: usize, page_count: usize) -> String {
    if page_count == 0 {
        "Page 1 of ?".to_owned()
    } else {
        format!("Page {} of {page_count}", page + 1)
    }
}

fn write_labels(
    journals: Query<&PagedText, With<Journal>>,
    mut labels: Query<GridWriter, With<JournalLabels>>,
) -> Result {
    let journal = journals.single()?;
    let mut layer = labels.single_mut()?;
    let width = layer.width();
    // The panel sizes its grid in the first frame after the scene opens; until then there is
    // nothing to write on.
    if width == 0 {
        return Ok(());
    }
    let page = page_line(journal.page(), journal.page_count());
    let lines = [
        (TITLE_ROW, "Scrolling journal: a story page in one stack"),
        (HELP_ROW, "PageDown and PageUp: turn the page"),
        (PAGE_ROW, page.as_str()),
    ];
    for (row, text) in lines {
        layer.write_truncated_text(
            TextLine::new(IVec2::new(0, row), width),
            &format!("{text:<width$}", width = width as usize),
            LABEL_PAINT,
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use asciibevy::BreakMode;

    use super::*;

    #[test]
    fn the_story_parses_cleanly_and_fills_at_least_three_pages() {
        let mut styles = TextStyles::default();
        styles.add("heading", HEADING_PAINT);
        let parsed = styles.parse(STORY);
        assert!(parsed.problems().is_empty());
        assert!(parsed.plain_text().starts_with("Chapter one"));
        assert!(parsed.plain_text().contains("\nChapter two\n"));
        let rules = WrapRules::width(JOURNAL_COLUMNS).with_break_mode(BreakMode::Hyphenate);
        let mut layout = WrapLayout::default();
        layout.lay_out(parsed.plain_text(), &rules);
        let lines = layout.line_count();
        assert!(
            lines > 2 * PAGE_ROWS as usize,
            "the story wraps to {lines} lines, but three pages need more than {}",
            2 * PAGE_ROWS
        );
    }

    #[test]
    fn the_panels_fit_the_scene_in_text_cells() {
        // The demo screen is 79 wide cells of 16 pixels, which is twice as many text cells.
        const { assert!(LABELS_RECTANGLE.width <= 79 * 2) };
        const { assert!(LABELS_RECTANGLE.y.cast_unsigned() + LABEL_ROWS <= 43) };
        assert_eq!(
            MAP_RECTANGLE.x.cast_unsigned(),
            JOURNAL_COLUMNS + GAP_COLUMNS
        );
    }

    #[test]
    fn the_page_line_counts_from_one() {
        assert_eq!(page_line(0, 0), "Page 1 of ?");
        assert_eq!(page_line(1, 3), "Page 2 of 3");
    }
}
