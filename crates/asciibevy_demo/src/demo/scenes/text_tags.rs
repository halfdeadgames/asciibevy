//! Text tags: colored, highlighted, and paused text written from tags in one string.
//!
//! A shouted line under the loot line fades from gold to red with a `[gradient]` tag (S1).
//!
//! Mocks four caller tasks. T1 (menu hotkeys): a menu line under the loot line whose hotkey letters
//! are underlined with `[underline]` and whose sold-out entry is struck through with
//! `[strikethrough]`. S1 (dialogue box): a placeholder portrait panel, the speaker's name in
//! gold, and typewriter text that highlights a key word and pauses at a `[wait]` spot; Space
//! restarts the reveal. R1 (map window and HUD): a message log of five lines with red names and
//! yellow numbers, plus a line whose bad tag stays visible as text. R2 (targeting and effects): a
//! loot line whose word "Sunblade" carries an `[effect=rainbow target=background]` tag, parsed with
//! a [`StyledTextParser`], so the word's cells run a rainbow behind the letters. The log box has no
//! free row, so that line sits under the dialogue.
//!
//! All words go on the text layer, which has twice as many columns as the drawing under it; the
//! drawing holds only the boxes and the portrait panel.

use asciibevy::{prelude::*, save_state::SaveStateAppExt};
use bevy::{input::common_conditions::input_just_pressed, prelude::*};

use crate::demo::{
    BOX_FOREGROUND, DRAWING_FONT, DemoScene, DemoScreen, DemoScreenContent, SCENE_TOP_LEFT,
};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::TextTags);
const NAME: &str = "Text tags";
const ART_COLUMNS: u32 = 40;
const ROWS: u32 = 18;
const ART_BACKGROUND: Color = Color::srgb(0.07, 0.07, 0.12);
const ART_FILL: Cell = Cell::new(' ', Color::WHITE, ART_BACKGROUND);
const BORDER_PAINT: CellPaint = CellPaint::new(BOX_FOREGROUND, ART_BACKGROUND);
const PORTRAIT_PAINT: CellPaint = CellPaint::new(Color::WHITE, Color::srgb(0.2, 0.25, 0.35));
const TEXT_COLOR: Color = Color::WHITE;
const HIGHLIGHT_STYLE: CellPaint = CellPaint::new(Color::BLACK, Color::srgb(1.0, 0.85, 0.3));

const DIALOGUE_BOX: CellRectangle = CellRectangle::new(0, 0, 40, 8);
const PORTRAIT_PANEL: CellRectangle = CellRectangle::new(1, 1, 8, 6);
const LOG_BOX: CellRectangle = CellRectangle::new(0, 9, 40, 7);

/// Positions on the text layer, in text columns and rows.
const PORTRAIT_LABEL: IVec2 = IVec2::new(6, 3);
const DIALOGUE_POSITION: IVec2 = IVec2::new(20, 1);
const LOOT_POSITION: IVec2 = IVec2::new(20, 4);
const CRY_POSITION: IVec2 = IVec2::new(20, 5);
const MENU_POSITION: IVec2 = IVec2::new(20, 6);
const DIALOGUE_WIDTH: u32 = 58;
const LOG_LABEL: IVec2 = IVec2::new(2, 8);
const LOG_FIRST_LINE: IVec2 = IVec2::new(2, 10);
const LOG_WIDTH: u32 = 76;
const BAD_TAG_LINE: IVec2 = IVec2::new(2, 16);
const STATUS_LINE: IVec2 = IVec2::new(2, 17);

const CHARACTERS_PER_SECOND: f32 = 30.0;
const DIALOGUE: &str = "[gold]Mira[/gold]\nThe [highlight]lantern[/highlight] is [wait=0.5]gone. \
                        Someone took it before we woke.";
const LOG_LINES: [&str; 4] = [
    "[red]Goblin[/red] takes [yellow]12[/yellow] damage",
    "You hit [red]Goblin[/red] for [yellow]12[/yellow]",
    "[red]Goblin[/red] is dead",
    "You find [yellow]7[/yellow] gold",
];
/// A name with brackets, to show that escaping keeps it as written.
const BITER_NAME: &str = "[Bat]";
const BAD_TAG_MARKUP: &str = "A bad tag stays visible: [colr=red]oops[/colr]";
/// The effect tag registers a rainbow behind the word; the black glyphs stay readable on it.
const LOOT_MARKUP: &str = "You found the [effect=rainbow length=8 speed=4 target=background]\
                           [black]Sunblade[/black][/effect]!";

/// A shouted line whose words fade from gold to red.
const CRY_MARKUP: &str = "Mira cries: [gradient=gold red]Run, now![/gradient]";

/// Menu entries with the hotkey letter underlined, and a struck-through entry that is sold out.
const MENU_MARKUP: &str = "[underline]O[/underline]pen   [underline]T[/underline]alk   \
                           [strikethrough]Buy[/strikethrough]";

/// The time of the dialogue reveal, in seconds. Saved, so a load shows the same characters.
#[derive(Component, Reflect, Default, Debug, PartialEq)]
#[reflect(Component, Default)]
struct TextTagsClock {
    seconds: f32,
}

/// Marks the text layer that the scene writes its words on.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct TextTagsLayer;

/// The parsed texts of the scene. Parsing once is enough: the texts never change.
struct SceneText {
    dialogue: StyledText,
    dialogue_layout: WrapLayout,
    log_lines: Vec<StyledText>,
    bad_tag_line: StyledText,
    loot_line: StyledText,
    menu_line: StyledText,
    cry_line: StyledText,
}

impl SceneText {
    fn new(parser: &mut StyledTextParser<'_>) -> Self {
        let dialogue = parser.parse(DIALOGUE);
        let mut dialogue_layout = WrapLayout::default();
        dialogue_layout.lay_out(dialogue.plain_text(), &WrapRules::width(DIALOGUE_WIDTH));
        Self {
            dialogue,
            dialogue_layout,
            log_lines: LOG_LINES
                .into_iter()
                .map(StyledText::new)
                .chain([StyledText::new(&format!(
                    "[red]{}[/red] bites you for [yellow]3[/yellow]",
                    StyledText::escape(BITER_NAME)
                ))])
                .collect(),
            bad_tag_line: parser.parse(BAD_TAG_MARKUP),
            loot_line: parser.parse(LOOT_MARKUP),
            menu_line: parser.parse(MENU_MARKUP),
            cry_line: parser.parse(CRY_MARKUP),
        }
    }
}

/// Registers the text tags scene.
pub fn register(app: &mut App) {
    app.register_saved_component::<TextTagsClock>()
        .register_saved_component::<TextTagsLayer>()
        .add_systems(OnEnter(SCREEN), spawn_text_tags)
        .add_systems(FixedUpdate, advance_clock.run_if(in_state(SCREEN)))
        .add_systems(
            Update,
            (
                restart.run_if(input_just_pressed(KeyCode::Space)),
                draw_text,
            )
                .chain()
                .run_if(in_state(SCREEN)),
        );
}

fn spawn_text_tags(
    mut commands: Commands,
    fonts: Res<GlyphFonts>,
    mut styles: ResMut<TextStyles>,
) -> Result {
    styles.add("highlight", HIGHLIGHT_STYLE);
    let text = TextOverlay::new(&fonts, &DRAWING_FONT, ART_COLUMNS, ROWS)?;
    let mut art = GridCanvas::new(ART_COLUMNS, ROWS, ART_FILL);
    art.draw_box(DIALOGUE_BOX, LineStyle::Single, BORDER_PAINT);
    art.fill_rectangle(PORTRAIT_PANEL, ' ', PORTRAIT_PAINT);
    art.draw_box(LOG_BOX, LineStyle::Single, BORDER_PAINT);
    commands.spawn((
        Name::new("Text tags clock"),
        TextTagsClock::default(),
        DemoScreenContent,
        Saved,
    ));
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
                TextTagsLayer
            ),
        ],
    ));
    Ok(())
}

fn advance_clock(time: Res<Time>, mut clocks: Query<&mut TextTagsClock>) {
    for mut clock in &mut clocks {
        clock.seconds += time.delta_secs();
    }
}

fn restart(mut clocks: Query<&mut TextTagsClock>) -> Result {
    clocks.single_mut()?.seconds = 0.0;
    Ok(())
}

fn draw_text(
    mut parser: StyledTextParser,
    clocks: Query<&TextTagsClock>,
    mut layers: Query<GridWriter, With<TextTagsLayer>>,
) -> Result {
    let clock = clocks.single()?;
    let mut writer = layers.single_mut()?;
    // Parsed every frame on purpose: the effect ids it holds name entries of the saved effect store,
    // and a savestate load can change that store, so a cached text could point at other effects.
    // An equal effect is found in the store again, so this adds nothing after the first frame.
    let scene_text = SceneText::new(&mut parser);
    draw_scene(&mut writer, &scene_text, clock.seconds)
}

fn draw_scene(target: &mut impl DrawTarget, scene_text: &SceneText, seconds: f32) -> Result {
    target.write_truncated_text(TextLine::new(PORTRAIT_LABEL, 8), "Portrait", PORTRAIT_PAINT);

    let dialogue = &scene_text.dialogue;
    let reveal = dialogue.typewriter(TypewriterReveal::new(CHARACTERS_PER_SECOND)?);
    let visible = reveal.visible_characters_at(dialogue.plain_text(), seconds);
    target.write_revealed_wrapped_text(
        DIALOGUE_POSITION,
        &scene_text.dialogue_layout,
        dialogue.paint(TEXT_COLOR),
        visible,
    );

    target.write_styled_wrapped_text(
        LOOT_POSITION,
        &scene_text.loot_line,
        WrapRules::width(DIALOGUE_WIDTH),
        TEXT_COLOR,
    );

    target.write_styled_wrapped_text(
        CRY_POSITION,
        &scene_text.cry_line,
        WrapRules::width(DIALOGUE_WIDTH),
        TEXT_COLOR,
    );

    target.write_styled_wrapped_text(
        MENU_POSITION,
        &scene_text.menu_line,
        WrapRules::width(DIALOGUE_WIDTH),
        TEXT_COLOR,
    );

    target.write_truncated_text(
        TextLine::new(LOG_LABEL, LOG_WIDTH),
        "Message log",
        TEXT_COLOR,
    );
    let mut line_position = LOG_FIRST_LINE;
    for line in &scene_text.log_lines {
        target.write_styled_wrapped_text(
            line_position,
            line,
            WrapRules::width(LOG_WIDTH),
            TEXT_COLOR,
        );
        line_position.y += 1;
    }
    target.write_styled_wrapped_text(
        BAD_TAG_LINE,
        &scene_text.bad_tag_line,
        WrapRules::width(LOG_WIDTH),
        TEXT_COLOR,
    );

    let total = dialogue.plain_text().chars().count();
    let problems = scene_text.bad_tag_line.problems().len();
    let status = format!(
        "Time {seconds:.1} s, {visible} of {total} shown, {problems} problems. Space restarts."
    );
    target.write_truncated_text(TextLine::new(STATUS_LINE, LOG_WIDTH), &status, TEXT_COLOR);
    Ok(())
}

#[cfg(test)]
mod tests {
    use asciibevy::{CellEffectRegistry, CellEffects};
    use bevy::ecs::system::RunSystemOnce;

    use super::*;

    fn drawn(seconds: f32) -> Result<GridCanvas> {
        let mut world = World::new();
        let mut styles = TextStyles::default();
        styles.add("highlight", HIGHLIGHT_STYLE);
        world.insert_resource(styles);
        world.init_resource::<CellEffectRegistry>();
        world.init_resource::<CellEffects>();
        let scene_text = world
            .run_system_once(|mut parser: StyledTextParser| SceneText::new(&mut parser))
            .expect("the scene text parser runs once in a plain world");
        let mut canvas = GridCanvas::new(80, ROWS, Cell::new(' ', Color::WHITE, Color::NONE));
        draw_scene(&mut canvas, &scene_text, seconds)?;
        Ok(canvas)
    }

    #[test]
    fn the_effect_tag_marks_exactly_the_word_sunblade() -> Result {
        let canvas = drawn(0.0)?;
        assert_eq!(text_at(&canvas, 20, 4, 23), "You found the Sunblade!");
        let effects: Vec<bool> = (20..43)
            .map(|x| {
                canvas
                    .get(IVec2::new(x, 4))
                    .is_some_and(|cell| cell.effect().is_some())
            })
            .collect();
        let expected: Vec<bool> = (20..43).map(|x| (34..42).contains(&x)).collect();
        assert_eq!(effects, expected);
        Ok(())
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
    fn the_speaker_name_is_gold_and_the_key_word_is_highlighted() -> Result {
        let canvas = drawn(100.0)?;
        assert_eq!(text_at(&canvas, 20, 1, 4), "Mira");
        let name_cell = canvas.get(IVec2::new(20, 1)).copied().unwrap_or_default();
        assert_eq!(
            name_cell.foreground(),
            Color::from(bevy::color::palettes::css::GOLD)
        );
        assert_eq!(text_at(&canvas, 20, 2, 11), "The lantern");
        let key_cell = canvas.get(IVec2::new(24, 2)).copied().unwrap_or_default();
        assert_eq!(key_cell.background(), Color::srgb(1.0, 0.85, 0.3));
        Ok(())
    }

    #[test]
    fn the_bad_tag_stays_visible() -> Result {
        let canvas = drawn(0.0)?;
        assert_eq!(text_at(&canvas, 27, 16, 21), "[colr=red]oops[/colr]");
        Ok(())
    }

    #[test]
    fn the_reveal_pauses_at_the_wait_spot() -> Result {
        // "Mira\nThe lantern is " is 20 characters, so the pause comes before "gone.".
        let before = drawn(0.7)?;
        assert_eq!(text_at(&before, 20, 2, 15), "The lantern is ");
        assert_eq!(text_at(&before, 35, 2, 1), " ");
        Ok(())
    }
}
