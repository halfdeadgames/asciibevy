//! A journal page that wraps itself: one layer with a `WrappedText`, hyphenated and colored by
//! tags, whose width the keys change.
//!
//! Left and Right make the page layer narrower or wider by two cells, and the text wraps again
//! with no code in the scene. Space swaps to the other entry, and Up and Down nudge the first
//! drawn line. PageDown and PageUp turn pages (`PagedText`), each page types itself out
//! (`TypewriterRun`), S shows the page at once, and a prompt appears when the page is typed. A
//! separate label layer holds the key hints, a status line, and the prompt, because a
//! `WrappedText` owns its whole layer.
//!
//! Mocks caller task S2 (a story page: styled, hyphenated text on a panel that re-wraps when the
//! panel changes size, and scrolls).

use asciibevy::{
    BreakMode, Hyphenator, PagedTextSystems, TypewriterSystems, WrappedTextSystems, prelude::*,
    save_state::SaveStateAppExt,
};
use bevy::{ecs::reflect::ReflectResource, prelude::*};

use crate::demo::{
    BOX_PAINT, DRAWING_FONT, DemoScene, DemoScreen, DemoScreenContent, SCENE_TOP_LEFT,
};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::WrappedTextPage);
const NAME: &str = "Wrapped text";
const PAGE_NAME: &str = "Wrapped text page";
const LABELS_NAME: &str = "Wrapped text labels";
const ART_COLUMNS: u32 = 40;
const ROWS: u32 = 22;
/// Where the page layer sits in the stack, in drawing cells (the bottom layer's cell size).
const PAGE_CELL: IVec2 = IVec2::new(2, 3);
const PAGE_ROWS: u32 = 10;
const START_WIDTH: u32 = 30;
const MINIMUM_WIDTH: u32 = 12;
const MAXIMUM_WIDTH: u32 = 60;
const WIDTH_STEP: u32 = 2;
const STATUS_ROW: i32 = 15;
const STATUS_WIDTH: u32 = 70;
const PROMPT_ROW: i32 = 14;
const REVEAL_CHARACTERS_PER_SECOND: f32 = 80.0;
const REVEAL_SENTENCE_PAUSE_SECONDS: f32 = 0.2;
const PANEL_BACKGROUND: Color = Color::srgb(0.1, 0.1, 0.18);
const ART_FILL: Cell = Cell::new(' ', Color::WHITE, Color::srgb(0.04, 0.04, 0.08));

const FIRST_ENTRY: &str = "[yellow]Keeper's Journal[/yellow]\nWinter came early. The sea rose \
    higher than anyone remembered, and the [red]extraordinary[/red] storm shook the old \
    lighthouse through the whole night. By morning the keeper had written down every observation \
    in his weathered notebook, hoping that the fortifications had survived.\nThe following day \
    was calm.";
const SECOND_ENTRY: &str = "[green]Second Entry[/green]\nSpring finally arrived with \
    unexpectedly gentle weather, and the keeper repainted the railings, repaired the \
    [green]weathervane[/green], and counted the enormous flocks of migrating birds that \
    gathered on the rocks every single evening until the lamp was lit.\nNothing else happened.";

/// Which of the two journal entries the page shows.
#[derive(Reflect, Default, Clone, Copy, Debug, PartialEq, Eq)]
enum JournalEntry {
    #[default]
    First,
    Second,
}

impl JournalEntry {
    const fn other(self) -> Self {
        match self {
            Self::First => Self::Second,
            Self::Second => Self::First,
        }
    }

    fn markup(self) -> &'static str {
        match self {
            Self::First => FIRST_ENTRY,
            Self::Second => SECOND_ENTRY,
        }
    }

    const fn number(self) -> u32 {
        match self {
            Self::First => 1,
            Self::Second => 2,
        }
    }
}

/// What the keys changed: the page width in text cells, the entry, and the page number. A scroll
/// nudge from Up and Down is not kept.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
#[reflect(Resource, Default)]
struct WrappedTextDemo {
    width: u32,
    entry: JournalEntry,
    page: usize,
}

impl Default for WrappedTextDemo {
    fn default() -> Self {
        Self {
            width: START_WIDTH,
            entry: JournalEntry::First,
            page: 0,
        }
    }
}

/// Marks the page layer, the one that holds the `WrappedText`.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct JournalPage;

/// Marks the layer with the key hints and the status line.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct JournalLabels;

/// Registers the wrapped text scene.
pub fn register(app: &mut App) {
    app.register_type::<JournalEntry>()
        .init_resource::<WrappedTextDemo>()
        .register_saved_resource::<WrappedTextDemo>()
        .register_saved_component::<JournalPage>()
        .register_saved_component::<JournalLabels>()
        .add_observer(show_prompt)
        .add_systems(OnEnter(SCREEN), spawn_wrapped_text_page)
        .add_systems(
            Update,
            (
                change_page
                    .before(PagedTextSystems)
                    .before(TypewriterSystems),
                write_status.after(WrappedTextSystems::Draw),
            )
                .run_if(in_state(SCREEN)),
        );
}

fn spawn_wrapped_text_page(
    mut commands: Commands,
    fonts: Res<GlyphFonts>,
    mut state: ResMut<WrappedTextDemo>,
) -> Result {
    *state = WrappedTextDemo::default();
    let mut art = GridCanvas::new(ART_COLUMNS, ROWS, ART_FILL);
    let panel = CellRectangle::new(PAGE_CELL.x, PAGE_CELL.y, MAXIMUM_WIDTH / 2, PAGE_ROWS);
    art.fill_rectangle(panel, ' ', CellPaint::new(Color::WHITE, PANEL_BACKGROUND));
    art.draw_box(
        CellRectangle::new(
            PAGE_CELL.x - 1,
            PAGE_CELL.y - 1,
            MAXIMUM_WIDTH / 2 + 2,
            PAGE_ROWS + 2,
        ),
        LineStyle::Single,
        BOX_PAINT,
    );
    let page = TextOverlay::new(&fonts, &DRAWING_FONT, START_WIDTH / 2, PAGE_ROWS)?;
    let mut labels = TextOverlay::new(&fonts, &DRAWING_FONT, ART_COLUMNS, ROWS)?;
    labels.label(
        IVec2::new(1, 0),
        "Wrapped text: a journal page that wraps itself",
    );
    labels.label(
        IVec2::new(1, 1),
        "The page is one layer with WrappedText, PagedText, and TypewriterRun.",
    );
    labels.label(IVec2::new(1, 17), "Left and Right: narrower or wider page");
    labels.label(IVec2::new(1, 18), "Up and Down: scroll the page");
    labels.label(IVec2::new(1, 19), "Space: the other entry");
    labels.label(IVec2::new(1, 20), "PageDown and PageUp: turn the page");
    labels.label(IVec2::new(1, 21), "S: show the whole page at once");
    let reveal = TypewriterReveal::new(REVEAL_CHARACTERS_PER_SECOND)?
        .with_pause_after(".", REVEAL_SENTENCE_PAUSE_SECONDS)?;
    let rules = WrapRules::fill()
        .with_break_mode(BreakMode::Hyphenate)
        .with_hyphenator(Hyphenator::english_us());
    let text = WrappedText::new(StyledText::new(FIRST_ENTRY)).with_rules(rules);
    commands.spawn((
        Name::new(format!("{NAME} stack")),
        GridStack,
        Transform::from_translation(SCENE_TOP_LEFT),
        DemoScreenContent,
        Saved,
        children![
            (Name::new(NAME), TerminalGrid::from(art), DRAWING_FONT),
            (
                Name::new(PAGE_NAME),
                JournalPage,
                page.into_layer(),
                text,
                PagedText::new(),
                TypewriterRun::new(reveal),
                LayerPlacement::new().with_offset_in_cells(PAGE_CELL),
                Pickable::IGNORE,
            ),
            (
                Name::new(LABELS_NAME),
                JournalLabels,
                labels.into_layer(),
                Pickable::IGNORE,
            ),
        ],
    ));
    Ok(())
}

/// Applies the keys to the demo state and to the page layer. The page re-wraps and redraws
/// itself: this system never touches the layout.
fn change_page(
    keys: Res<ButtonInput<KeyCode>>,
    mut state: ResMut<WrappedTextDemo>,
    mut pages: Query<
        (
            GridWriter,
            &mut WrappedText,
            &mut PagedText,
            &mut TypewriterRun,
        ),
        With<JournalPage>,
    >,
) -> Result {
    let (mut layer, mut page, mut paging, mut typing) = pages.single_mut()?;
    let mut next = state.clone();
    if keys.just_pressed(KeyCode::ArrowLeft) {
        next.width = next.width.saturating_sub(WIDTH_STEP).max(MINIMUM_WIDTH);
    }
    if keys.just_pressed(KeyCode::ArrowRight) {
        next.width = (next.width + WIDTH_STEP).min(MAXIMUM_WIDTH);
    }
    if keys.just_pressed(KeyCode::Space) {
        next.entry = next.entry.other();
        next.page = 0;
    }
    if keys.just_pressed(KeyCode::PageDown) {
        next.page += 1;
    }
    if keys.just_pressed(KeyCode::PageUp) {
        next.page = next.page.saturating_sub(1);
    }
    if keys.just_pressed(KeyCode::ArrowUp) {
        page.scroll_by(-1);
    }
    if keys.just_pressed(KeyCode::ArrowDown) {
        page.scroll_by(1);
    }
    if keys.just_pressed(KeyCode::KeyS) {
        typing.skip();
    }
    if layer.width() != next.width {
        layer.resize(next.width, PAGE_ROWS, Cell::default());
    }
    if next.entry != state.entry {
        page.set_text(StyledText::new(next.entry.markup()));
    }
    // The page is held to the last one once the layout is known, so read it back.
    if paging.page() != next.page {
        paging.set_page(next.page);
    }
    next.page = paging.page();
    if next != *state {
        *state = next;
    }
    Ok(())
}

/// Shows the prompt under the page when its typing finishes.
fn show_prompt(
    finished: On<TypewriterFinished>,
    mut labels: Query<GridWriter, With<JournalLabels>>,
) -> Result {
    // The observer is global, so it also hears the typewriters of other scenes, such as the
    // Dialogue box; when this scene's labels are not there, the notice is not ours.
    let Ok(mut layer) = labels.single_mut() else {
        return Ok(());
    };
    let prompt = if finished.last_page {
        "Press Space for the other entry"
    } else {
        "Press PageDown for the next page"
    };
    layer.write_truncated_text(
        TextLine::new(IVec2::new(1, PROMPT_ROW), STATUS_WIDTH),
        prompt,
        CellPaint::new(Color::WHITE, Color::BLACK),
    );
    Ok(())
}

fn write_status(
    state: Res<WrappedTextDemo>,
    pages: Query<(&WrappedText, &PagedText, &TypewriterRun), With<JournalPage>>,
    mut labels: Query<GridWriter, With<JournalLabels>>,
) -> Result {
    let (page, paging, typing) = pages.single()?;
    let mut layer = labels.single_mut()?;
    let black = CellPaint::new(Color::WHITE, Color::BLACK);
    let page_text = if paging.page_count() > 0 {
        format!(", page {} of {}", paging.page() + 1, paging.page_count())
    } else {
        String::new()
    };
    let status = format!(
        "Width {} cells, first line {} of {}, entry {}{page_text}",
        state.width,
        page.first_line(),
        page.layout().line_count(),
        state.entry.number(),
    );
    layer.write_truncated_text(
        TextLine::new(IVec2::new(1, STATUS_ROW), STATUS_WIDTH),
        &status,
        black,
    );
    if !typing.is_done() {
        layer.write_truncated_text(
            TextLine::new(IVec2::new(1, PROMPT_ROW), STATUS_WIDTH),
            &" ".repeat(STATUS_WIDTH as usize),
            black,
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_entries_swap_back_and_forth() {
        assert_eq!(JournalEntry::First.other(), JournalEntry::Second);
        assert_eq!(JournalEntry::Second.other(), JournalEntry::First);
        assert_eq!(JournalEntry::Second.number(), 2);
    }

    #[test]
    fn the_page_fits_the_scene() {
        const { assert!(MAXIMUM_WIDTH / 2 + PAGE_CELL.x.cast_unsigned() <= ART_COLUMNS) };
        const { assert!(STATUS_ROW < ROWS.cast_signed()) };
    }
}
