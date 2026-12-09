//! Cell effects: animated colors and glyphs over shapes of cells, drawn without changing the cells.
//!
//! Mocks caller task R2 (targeting and effects): zones for the area effects, and a few single cells
//! around a target that glow with `Cell::with_effect`, with no zone at all.
//!
//! Each labeled block shows one built-in effect on its own shape (a rectangle, an oval, a one-row
//! line, a diamond, or a circle). One circle stacks two effects, and one block is anchored to map
//! cells: the grid layer has a map view, and Left and Right move that view so the block's wave
//! stays on the same map cells while the pattern under it scrolls. Below the "About" words, four
//! cells around an `@` pulse their background and the `@` itself runs a rainbow on its glyph; those
//! cells carry an effect id from the [`CellEffects`] store.
//!
//! A click on the art layer spawns a zone over the 3 by 3 cells around the click, with a short
//! flash and a lifetime of 0.6 s, so it removes itself (caller task R2, a burst plays).
//!
//! Space pauses, Comma and Period seek by half a second (backward too), and R restarts; each key
//! moves the zones and the store's clock together, so the single cells follow the zones. The zones
//! carry their own clocks, which a savestate saves, and the store with its clock is saved too. The
//! grid's cells hold only the plain pattern and the effect ids, so reading them shows no color
//! change. Words go on the text layer, which has twice as many columns as the art layer under it.

use std::fmt;

use asciibevy::{
    CellEffectParseError, CellEffectRegistry, TweenClock, ZoneShape, prelude::*,
    save_state::SaveStateAppExt,
};
use bevy::{input::common_conditions::input_just_pressed, prelude::*};

use crate::demo::{
    DRAWING_FONT, DemoError, DemoScene, DemoScreen, DemoScreenContent, SCENE_TOP_LEFT,
};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::CellEffects);
const NAME: &str = "Cell effects";
const TEXT_NAME: &str = "Cell effects text";
const COLUMNS: u32 = 78;
const ROWS: u32 = 34;
const ART_BACKGROUND: Color = Color::srgb(0.08, 0.08, 0.14);
const ART_FILL: Cell = Cell::new(' ', Color::WHITE, ART_BACKGROUND);
const BASE_GLYPH: char = '#';
const BASE_PAINT: CellPaint = CellPaint::new(Color::srgb(0.35, 0.35, 0.42), ART_BACKGROUND);
const DOT_GLYPH: char = '.';
const DOT_PAINT: CellPaint = CellPaint::new(Color::srgb(0.8, 0.8, 0.9), ART_BACKGROUND);
const MAP_FOREGROUND: Color = Color::srgb(0.45, 0.6, 0.5);
const TEXT_PAINT: CellPaint = CellPaint::new(Color::WHITE, Color::BLACK);
const LINE_COLUMN: i32 = 1;
const LINE_WIDTH: u32 = 78;

const BLOCK_WIDTH: u32 = 24;
const BLOCK_HEIGHT: u32 = 7;
const STATUS_TEXT_ROW: i32 = 31;
const MAP_TEXT_ROW: i32 = 32;
const HELP_TEXT_ROW: i32 = 33;

const MAP_START: IVec2 = IVec2::new(1000, 500);
const MAP_BLOCK_START: IVec2 = IVec2::new(27, 23);

const SEEK_STEP_SECONDS: f32 = 0.5;
const HELP_TEXT: &str = "Space pauses, Comma and Period seek 0.5 s, R restarts, arrows scroll";

const CLICK_HELP_TEXT: &str = "Click the grid for a burst";
const CLICK_HELP_COLUMN: i32 = 90;
const CLICK_HELP_WIDTH: u32 = 40;
const BURST_PERIOD_SECONDS: f32 = 0.3;
const BURST_LIFETIME_SECONDS: f32 = 0.6;
const BURST_COLOR: Color = Color::srgb(1.0, 0.9, 0.2);
const BURST_ORDER: i32 = 100;

/// A block's zone: its shape, its effect texts for the registry, and its hash seed.
struct BlockDefinition {
    name: &'static str,
    shape: ZoneShape,
    effects: &'static [&'static str],
    map_anchored: bool,
    hash_seed: u32,
}

static BLOCKS: [BlockDefinition; 9] = [
    BlockDefinition {
        name: "Wave zone",
        shape: ZoneShape::Rectangle(CellRectangle::new(1, 3, BLOCK_WIDTH, BLOCK_HEIGHT)),
        effects: &["wave speed=6 length=12 color=#ffcc33"],
        map_anchored: false,
        hash_seed: 0,
    },
    BlockDefinition {
        name: "Pulse zone",
        shape: ZoneShape::Oval(CellRectangle::new(27, 3, BLOCK_WIDTH, BLOCK_HEIGHT)),
        effects: &["pulse period=2 color=#ff4466 strength=0.9"],
        map_anchored: false,
        hash_seed: 1,
    },
    BlockDefinition {
        name: "Flash zone",
        shape: ZoneShape::Rectangle(CellRectangle::new(53, 3, BLOCK_WIDTH, BLOCK_HEIGHT)),
        effects: &["flash period=1.5 duty=0.25 spread=1 color=#33ddff"],
        map_anchored: false,
        hash_seed: 2,
    },
    BlockDefinition {
        name: "Rainbow line zone",
        shape: ZoneShape::Rectangle(CellRectangle::new(1, 13, BLOCK_WIDTH, 1)),
        effects: &["rainbow length=12 speed=4"],
        map_anchored: false,
        hash_seed: 3,
    },
    BlockDefinition {
        name: "Rainbow band zone",
        shape: ZoneShape::Rectangle(CellRectangle::new(1, 15, BLOCK_WIDTH, 4)),
        effects: &[
            "rainbow length=8 speed=-3 direction=90 lightness=0.5 chroma=0.12 target=background",
        ],
        map_anchored: false,
        hash_seed: 4,
    },
    BlockDefinition {
        name: "Glyph cycle zone",
        shape: ZoneShape::Rectangle(CellRectangle::new(27, 13, BLOCK_WIDTH, BLOCK_HEIGHT)),
        effects: &["glyph_cycle glyphs=.:-=+*#% rate=6 spread=1"],
        map_anchored: false,
        hash_seed: 5,
    },
    BlockDefinition {
        name: "Ripple zone",
        shape: ZoneShape::Diamond(CellRectangle::new(53, 13, BLOCK_WIDTH, BLOCK_HEIGHT)),
        effects: &["ripple center_x=65 center_y=16 speed=5 spacing=8 width=2 color=#ffffff"],
        map_anchored: false,
        hash_seed: 6,
    },
    BlockDefinition {
        name: "Stacked zone",
        shape: ZoneShape::Circle {
            center: IVec2::new(4, 26),
            radius: 3.0,
            cell_aspect: 1.0,
        },
        effects: &[
            "pulse period=3 color=#4488ff strength=0.8",
            "glyph_cycle glyphs=o0O rate=3 spread=1",
        ],
        map_anchored: false,
        hash_seed: 7,
    },
    BlockDefinition {
        name: "Map-anchored zone",
        shape: ZoneShape::Rectangle(CellRectangle::new(
            MAP_START.x + 31,
            MAP_START.y + 23,
            16,
            BLOCK_HEIGHT,
        )),
        effects: &["wave speed=-5 length=8 color=#66ff99"],
        map_anchored: true,
        hash_seed: 8,
    },
];

/// The top-left cell of each block that starts as the plain pattern, as a column and a row.
const PLAIN_BLOCKS: [(i32, i32); 7] = [
    (1, 3),
    (27, 3),
    (53, 3),
    (1, 13),
    (27, 13),
    (53, 13),
    (1, 23),
];

/// The `@` that the single-cell effects surround, in drawing cells.
const TARGET_CELL: IVec2 = IVec2::new(65, 28);
/// The four cells next to the target that glow.
const GLOW_OFFSETS: [IVec2; 4] = [IVec2::NEG_X, IVec2::X, IVec2::NEG_Y, IVec2::Y];
const GLOW_COLOR: Color = Color::srgb(1.0, 0.55, 0.2);
const TARGET_FOREGROUND: Color = Color::WHITE;
const RING_FOREGROUND: Color = Color::srgb(0.9, 0.9, 0.95);

/// Labels over the blocks: the drawing column, the row, and the words.
const LABELS: [(i32, i32, &str); 13] = [
    (1, 2, "Wave"),
    (27, 2, "Pulse (oval)"),
    (53, 2, "Flash"),
    (1, 12, "Rainbow line and band"),
    (27, 12, "Glyph cycle"),
    (53, 12, "Ripple (diamond)"),
    (1, 22, "Two stacked effects (circle)"),
    (27, 22, "Map-anchored wave"),
    (53, 22, "About"),
    (53, 23, "Cells keep their plain"),
    (53, 24, "values. Effects only change"),
    (53, 25, "how they are drawn."),
    (53, 26, "Single cells with effects"),
];

/// Marks the art layer that holds the effect blocks.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct EffectsArt;

/// Marks the text layer with the labels and the status lines.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct EffectsText;

/// What went wrong while building or running the scene.
#[derive(Debug)]
enum CellEffectsSceneError {
    ZonesMissing,
    Effect(CellEffectParseError),
}

impl fmt::Display for CellEffectsSceneError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ZonesMissing => write!(formatter, "the scene has no effect zones"),
            Self::Effect(error) => write!(formatter, "an effect text is wrong: {error}"),
        }
    }
}

impl std::error::Error for CellEffectsSceneError {}

impl From<CellEffectParseError> for CellEffectsSceneError {
    fn from(error: CellEffectParseError) -> Self {
        Self::Effect(error)
    }
}

/// Registers the cell effects scene.
pub fn register(app: &mut App) {
    app.register_saved_component::<EffectsArt>()
        .register_saved_component::<EffectsText>()
        .add_observer(burst_on_click)
        .add_systems(OnEnter(SCREEN), spawn_scene)
        .add_systems(
            Update,
            (
                spawn_zones.run_if(zones_missing),
                toggle_pause.run_if(input_just_pressed(KeyCode::Space)),
                restart.run_if(input_just_pressed(KeyCode::KeyR)),
                seek_backward.run_if(input_just_pressed(KeyCode::Comma)),
                seek_forward.run_if(input_just_pressed(KeyCode::Period)),
                scroll_map_left.run_if(input_just_pressed(KeyCode::ArrowLeft)),
                scroll_map_right.run_if(input_just_pressed(KeyCode::ArrowRight)),
                redraw_map_block,
                draw_status,
            )
                .chain()
                .run_if(in_state(SCREEN)),
        );
}

fn spawn_scene(
    mut commands: Commands,
    fonts: Res<GlyphFonts>,
    mut effects: ResMut<CellEffects>,
) -> Result {
    let mut text = TextOverlay::new(&fonts, &DRAWING_FONT, COLUMNS, ROWS)?;
    for (column, row, words) in LABELS {
        text.label(IVec2::new(column, row), words);
    }
    let art = build_art(&mut effects)?;
    commands.spawn((
        Name::new(format!("{NAME} stack")),
        GridStack,
        Transform::from_translation(SCENE_TOP_LEFT),
        DemoScreenContent,
        Saved,
        children![
            (
                Name::new(NAME),
                EffectsArt,
                TerminalGrid::from(art),
                DRAWING_FONT
            ),
            (Name::new(TEXT_NAME), EffectsText, text.into_layer()),
        ],
    ));
    Ok(())
}

/// The plain pattern of the map block: a plus on every fourth map cell along the diagonals.
fn map_block_cell(map_cell: IVec2) -> Cell {
    let glyph = if map_cell.x.wrapping_add(map_cell.y).rem_euclid(4) == 0 {
        '+'
    } else {
        '.'
    };
    Cell::new(glyph, MAP_FOREGROUND, ART_BACKGROUND)
}

fn draw_map_block(target: &mut impl DrawTarget, view: &MapView) -> Result<(), GridError> {
    for row in 0..BLOCK_HEIGHT.cast_signed() {
        for column in 0..BLOCK_WIDTH.cast_signed() {
            let position = MAP_BLOCK_START + IVec2::new(column, row);
            target.set_checked(position, map_block_cell(view.map_cell(position)))?;
        }
    }
    Ok(())
}

/// Draws the `@` and the four cells around it, each carrying the id of an effect from the store.
/// The grid keeps the plain cells and the ids; the effects only change how they are drawn.
fn draw_single_cell_effects(
    canvas: &mut GridCanvas,
    effects: &mut CellEffects,
) -> Result<(), GridError> {
    let glow = effects.add(CellEffect::Pulse {
        period_seconds: 1.5,
        color: GLOW_COLOR,
        strength: 0.8,
        target: CellColorPart::Background,
    });
    let sparkle = effects.add(CellEffect::Rainbow {
        speed: 6.0,
        length: 4.0,
        direction_degrees: 0.0,
        lightness: 0.85,
        chroma: 0.15,
        target: CellColorPart::Foreground,
    });
    for offset in GLOW_OFFSETS {
        let ring = Cell::new('+', RING_FOREGROUND, ART_BACKGROUND).with_effect(glow);
        canvas.set_checked(TARGET_CELL + offset, ring)?;
    }
    let target = Cell::new('@', TARGET_FOREGROUND, ART_BACKGROUND).with_effect(sparkle);
    canvas.set_checked(TARGET_CELL, target)
}

fn build_art(effects: &mut CellEffects) -> Result<GridCanvas, DemoError> {
    let mut canvas = GridCanvas::new(COLUMNS, ROWS, ART_FILL);
    for (x, y) in PLAIN_BLOCKS {
        let rectangle = CellRectangle::new(x, y, BLOCK_WIDTH, BLOCK_HEIGHT);
        let is_glyph_cycle_block = x == 27 && y == 13;
        let (glyph, paint) = if is_glyph_cycle_block {
            (DOT_GLYPH, DOT_PAINT)
        } else {
            (BASE_GLYPH, BASE_PAINT)
        };
        canvas.fill_rectangle(rectangle, glyph, paint);
    }
    draw_map_block(&mut canvas, &MapView::new(MAP_START))?;
    draw_single_cell_effects(&mut canvas, effects)?;
    Ok(canvas)
}

fn zones_missing(zones: Query<(), With<CellEffectZone>>) -> bool {
    zones.is_empty()
}

fn parse_effects(
    registry: &CellEffectRegistry,
    texts: &[&str],
) -> Result<Vec<CellEffect>, CellEffectParseError> {
    texts.iter().map(|text| registry.parse(text)).collect()
}

/// Gives the art layer its map view and spawns every zone as its child. A savestate restores the
/// zones itself, so this runs only while there are none.
fn spawn_zones(
    mut commands: Commands,
    registry: Res<CellEffectRegistry>,
    art: Query<Entity, With<EffectsArt>>,
) -> Result {
    let art = art.single()?;
    commands.entity(art).insert(MapView::new(MAP_START));
    for (index, block) in BLOCKS.iter().enumerate() {
        let effects =
            parse_effects(&registry, block.effects).map_err(CellEffectsSceneError::from)?;
        // Distinct orders keep the application order the same after a savestate load.
        let zone = CellEffectZone::new(block.shape, effects)
            .with_order(i32::try_from(index)?)
            .with_map_anchored(block.map_anchored)
            .with_hash_seed(block.hash_seed);
        commands.spawn((Name::new(block.name), zone, ChildOf(art), Saved));
    }
    Ok(())
}

/// Pauses or resumes the zones and the single cells together.
fn toggle_pause(mut zones: Query<&mut CellEffectZone>, mut effects: ResMut<CellEffects>) {
    let paused = zones.iter().next().is_some_and(CellEffectZone::is_paused);
    for mut zone in &mut zones {
        zone.set_paused(!paused);
    }
    if paused {
        effects.resume();
    } else {
        effects.pause();
    }
}

fn restart(
    mut clocks: Query<&mut TweenClock, With<CellEffectZone>>,
    mut effects: ResMut<CellEffects>,
) -> Result {
    for mut clock in &mut clocks {
        clock.seek(0.0)?;
    }
    effects.restart();
    Ok(())
}

fn seek_by(
    mut clocks: Query<&mut TweenClock, With<CellEffectZone>>,
    mut effects: ResMut<CellEffects>,
    step_seconds: f32,
) -> Result {
    for mut clock in &mut clocks {
        let target = (clock.elapsed_seconds() + step_seconds).max(0.0);
        clock.seek(target)?;
    }
    let target = (effects.elapsed_seconds() + step_seconds).max(0.0);
    effects.seek(target)?;
    Ok(())
}

fn seek_backward(
    mut clocks: Query<&mut TweenClock, With<CellEffectZone>>,
    effects: ResMut<CellEffects>,
) -> Result {
    seek_by(clocks.reborrow(), effects, -SEEK_STEP_SECONDS)
}

fn seek_forward(
    mut clocks: Query<&mut TweenClock, With<CellEffectZone>>,
    effects: ResMut<CellEffects>,
) -> Result {
    seek_by(clocks.reborrow(), effects, SEEK_STEP_SECONDS)
}

/// Replaces the view with one moved by `step` columns. The layer's cells stay where they are, and
/// [`redraw_map_block`] writes the map block's pattern for the new origin.
fn scroll_map_by(
    mut commands: Commands,
    views: &Query<(Entity, &MapView), With<TerminalGrid>>,
    step: i32,
) -> Result {
    let (entity, view) = views.single()?;
    let origin = view.origin();
    let moved = IVec2::new(origin.x.saturating_add(step), origin.y);
    commands.entity(entity).insert(MapView::new(moved));
    Ok(())
}

fn scroll_map_left(
    mut commands: Commands,
    views: Query<(Entity, &MapView), With<TerminalGrid>>,
) -> Result {
    scroll_map_by(commands.reborrow(), &views, -1)
}

fn scroll_map_right(
    mut commands: Commands,
    views: Query<(Entity, &MapView), With<TerminalGrid>>,
) -> Result {
    scroll_map_by(commands.reborrow(), &views, 1)
}

fn redraw_map_block(mut grids: Query<(&MapView, GridWriter), Changed<MapView>>) -> Result {
    for (view, mut writer) in &mut grids {
        draw_map_block(&mut writer, view)?;
    }
    Ok(())
}

/// Writes one line of the text layer, covering what the last frame wrote there.
fn write_line(target: &mut impl DrawTarget, y: i32, text: &str) {
    let line = TextLine::new(IVec2::new(LINE_COLUMN, y), LINE_WIDTH);
    target.write_truncated_text(line, text, TEXT_PAINT);
}

fn draw_status(
    zones: Query<(&CellEffectZone, &TweenClock)>,
    views: Query<&MapView, With<TerminalGrid>>,
    mut text_layers: Query<GridWriter, With<EffectsText>>,
) -> Result {
    let (zone, clock) = zones
        .iter()
        .next()
        .ok_or(CellEffectsSceneError::ZonesMissing)?;
    let origin = views.single()?.origin();
    let mut text = text_layers.single_mut()?;
    let state = if zone.is_paused() {
        "paused"
    } else {
        "playing"
    };
    let status = format!("Time {:.1} s, {state}", clock.elapsed_seconds());
    write_line(&mut text, STATUS_TEXT_ROW, &status);
    let map = format!("Map origin {}, {}", origin.x, origin.y);
    write_line(&mut text, MAP_TEXT_ROW, &map);
    write_line(&mut text, HELP_TEXT_ROW, HELP_TEXT);
    let click_line = TextLine::new(
        IVec2::new(CLICK_HELP_COLUMN, HELP_TEXT_ROW),
        CLICK_HELP_WIDTH,
    );
    text.write_truncated_text(click_line, CLICK_HELP_TEXT, TEXT_PAINT);
    Ok(())
}

/// Plays a short burst on the cells around a click on the art layer, as a caller would: a zone
/// that despawns itself.
fn burst_on_click(
    on: On<PointerClick>,
    pointer: GridPointer,
    art: Query<(), With<EffectsArt>>,
    mut commands: Commands,
) {
    // Clicks bubble up from every grid and its stack; only the art layer takes a burst.
    if !art.contains(on.entity) {
        return;
    }
    // A hit with no cell (the point is off the layer) plays no burst.
    let Some(cell) = pointer.cell_at_hit(on.entity, &on.hit) else {
        return;
    };
    commands.spawn((
        Name::new("Click burst"),
        CellEffectZone::new(
            CellRectangle::new(cell.x - 1, cell.y - 1, 3, 3),
            // The shortcut's 1 s period would light each cell once at a random moment within
            // 0.6 s, so a burst needs a shorter period.
            [CellEffect::Flash {
                period_seconds: BURST_PERIOD_SECONDS,
                duty: 0.8,
                spread: 0.5,
                color: BURST_COLOR,
                target: CellColorPart::Background,
            }],
        )
        .with_order(BURST_ORDER)
        .with_lifetime_seconds(BURST_LIFETIME_SECONDS),
        ChildOf(on.entity),
        Saved,
    ));
}
