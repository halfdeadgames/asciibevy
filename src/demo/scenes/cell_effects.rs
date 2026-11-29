//! Cell effects: animated colors and glyphs over shapes of cells, drawn without changing the cells.
//!
//! Each labeled block shows one built-in effect on its own shape (a rectangle, an oval, a one-row
//! line, a diamond, or a circle). One circle stacks two effects, and one block is anchored to map
//! cells: the grid layer has a map view, and Left and Right move that view so the block's wave
//! stays on the same map cells while the pattern under it scrolls.
//!
//! Space pauses, Comma and Period seek by half a second (backward too), and R restarts. The zones
//! carry their own clocks, which a savestate saves. The grid's cells hold only the plain pattern,
//! so reading them shows no effect. Words go on the text layer, which has twice as many columns as
//! the art layer under it.

use std::fmt;

use bevy::{input::common_conditions::input_just_pressed, prelude::*};
use bevy_save_state::Saved;

use crate::{
    demo::{
        DRAWING_FONT, DemoError, DemoScene, DemoScreen, OverlayFont, TextLayer, spawn_grid_pair,
    },
    terminal::{
        Cell, CellEffect, CellEffectParseError, CellEffectRegistry, CellEffectZone, CellRectangle,
        DrawTarget, GlyphFonts, GridCanvas, GridWriter, MapView, TerminalGrid, TextLine, TextStyle,
        TweenClock, ZoneShape,
    },
};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::CellEffects);
const NAME: &str = "Cell effects";
const TEXT_NAME: &str = "Cell effects text";
const COLUMNS: u32 = 78;
const ROWS: u32 = 34;
const ART_BACKGROUND: Color = Color::srgb(0.08, 0.08, 0.14);
const ART_FILL: Cell = Cell::new(' ', Color::WHITE, ART_BACKGROUND);
const BASE_CELL: Cell = Cell::new('#', Color::srgb(0.35, 0.35, 0.42), ART_BACKGROUND);
const DOT_CELL: Cell = Cell::new('.', Color::srgb(0.8, 0.8, 0.9), ART_BACKGROUND);
const MAP_FOREGROUND: Color = Color::srgb(0.45, 0.6, 0.5);
const STYLE: TextStyle = TextStyle::new(Color::WHITE, Color::BLACK);
const LINE_COLUMN: i32 = 1;
const LINE_WIDTH: u32 = 78;

const BLOCK_WIDTH: u32 = 24;
const BLOCK_HEIGHT: u32 = 7;
const STATUS_TEXT_ROW: i32 = 31;
const MAP_TEXT_ROW: i32 = 32;
const HELP_TEXT_ROW: i32 = 33;

const MAP_START: IVec2 = IVec2::new(1000, 500);
const MAP_BLOCK_COLUMN: u32 = 27;
const MAP_BLOCK_ROW: u32 = 23;

const SEEK_STEP_SECONDS: f32 = 0.5;
const HELP_TEXT: &str = "Space pauses, Comma and Period seek 0.5 s, R restarts, arrows scroll";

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
        shape: ZoneShape::Rectangle {
            x: 1,
            y: 3,
            width: BLOCK_WIDTH,
            height: BLOCK_HEIGHT,
        },
        effects: &["wave speed=6 length=12 color=#ffcc33"],
        map_anchored: false,
        hash_seed: 0,
    },
    BlockDefinition {
        name: "Pulse zone",
        shape: ZoneShape::Oval {
            x: 27,
            y: 3,
            width: BLOCK_WIDTH,
            height: BLOCK_HEIGHT,
        },
        effects: &["pulse period=2 color=#ff4466 strength=0.9"],
        map_anchored: false,
        hash_seed: 1,
    },
    BlockDefinition {
        name: "Flash zone",
        shape: ZoneShape::Rectangle {
            x: 53,
            y: 3,
            width: BLOCK_WIDTH,
            height: BLOCK_HEIGHT,
        },
        effects: &["flash period=1.5 duty=0.25 spread=1 color=#33ddff"],
        map_anchored: false,
        hash_seed: 2,
    },
    BlockDefinition {
        name: "Rainbow line zone",
        shape: ZoneShape::Rectangle {
            x: 1,
            y: 13,
            width: BLOCK_WIDTH,
            height: 1,
        },
        effects: &["rainbow length=12 speed=4"],
        map_anchored: false,
        hash_seed: 3,
    },
    BlockDefinition {
        name: "Rainbow band zone",
        shape: ZoneShape::Rectangle {
            x: 1,
            y: 15,
            width: BLOCK_WIDTH,
            height: 4,
        },
        effects: &[
            "rainbow length=8 speed=-3 direction=90 lightness=0.5 chroma=0.12 background=true",
        ],
        map_anchored: false,
        hash_seed: 4,
    },
    BlockDefinition {
        name: "Glyph cycle zone",
        shape: ZoneShape::Rectangle {
            x: 27,
            y: 13,
            width: BLOCK_WIDTH,
            height: BLOCK_HEIGHT,
        },
        effects: &["glyph_cycle glyphs=.:-=+*#% rate=6 spread=1"],
        map_anchored: false,
        hash_seed: 5,
    },
    BlockDefinition {
        name: "Ripple zone",
        shape: ZoneShape::Diamond {
            x: 53,
            y: 13,
            width: BLOCK_WIDTH,
            height: BLOCK_HEIGHT,
        },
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
        shape: ZoneShape::Rectangle {
            x: MAP_START.x + 31,
            y: MAP_START.y + 23,
            width: 16,
            height: BLOCK_HEIGHT,
        },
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

/// Labels over the blocks: the drawing column, the row, and the words.
const LABELS: [(u32, u32, &str); 12] = [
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
];

/// What went wrong while building or running the scene.
#[derive(Debug)]
enum CellEffectsSceneError {
    GridMissing(&'static str),
    ZonesMissing,
    Effect(CellEffectParseError),
}

impl fmt::Display for CellEffectsSceneError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::GridMissing(name) => write!(formatter, "the {name} grid is not spawned"),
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
    app.add_systems(OnEnter(SCREEN), spawn_scene).add_systems(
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

fn spawn_scene(commands: Commands, fonts: Res<GlyphFonts>) -> Result {
    let overlay_font = OverlayFont::resolve(&fonts, &DRAWING_FONT)?;
    let mut text = TextLayer::new(&overlay_font, COLUMNS, ROWS);
    for (column, row, words) in LABELS {
        text.label(column, row, words);
    }
    spawn_grid_pair(commands, NAME, DRAWING_FONT, build_art()?, text);
    Ok(())
}

fn put(target: &mut impl DrawTarget, x: u32, y: u32, cell: Cell) -> Result<(), DemoError> {
    if target.set(x, y, cell) {
        Ok(())
    } else {
        Err(DemoError::CellOutsideGrid { x, y })
    }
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

fn draw_map_block(target: &mut impl DrawTarget, view: &MapView) -> Result<(), DemoError> {
    for row in 0..BLOCK_HEIGHT {
        for column in 0..BLOCK_WIDTH {
            let (x, y) = (MAP_BLOCK_COLUMN + column, MAP_BLOCK_ROW + row);
            put(
                target,
                x,
                y,
                map_block_cell(view.map_cell(UVec2::new(x, y))),
            )?;
        }
    }
    Ok(())
}

fn build_art() -> Result<GridCanvas, DemoError> {
    let mut canvas = GridCanvas::new(COLUMNS, ROWS, ART_FILL);
    for (x, y) in PLAIN_BLOCKS {
        let rectangle = CellRectangle::new(x, y, BLOCK_WIDTH, BLOCK_HEIGHT);
        let is_glyph_cycle_block = x == 27 && y == 13;
        let cell = if is_glyph_cycle_block {
            DOT_CELL
        } else {
            BASE_CELL
        };
        canvas.fill_rectangle(rectangle, cell);
    }
    draw_map_block(&mut canvas, &MapView::new(MAP_START))?;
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
    grids: Query<(Entity, &Name), With<TerminalGrid>>,
) -> Result {
    let art = grids
        .iter()
        .find(|(_, name)| name.as_str() == NAME)
        .map(|(entity, _)| entity)
        .ok_or(CellEffectsSceneError::GridMissing(NAME))?;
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

fn toggle_pause(mut zones: Query<&mut CellEffectZone>) {
    let paused = zones.iter().next().is_some_and(CellEffectZone::is_paused);
    for mut zone in &mut zones {
        zone.set_paused(!paused);
    }
}

fn restart(mut clocks: Query<&mut TweenClock, With<CellEffectZone>>) -> Result {
    for mut clock in &mut clocks {
        clock.seek(0.0)?;
    }
    Ok(())
}

fn seek_by(mut clocks: Query<&mut TweenClock, With<CellEffectZone>>, step_seconds: f32) -> Result {
    for mut clock in &mut clocks {
        let target = (clock.elapsed_seconds() + step_seconds).max(0.0);
        clock.seek(target)?;
    }
    Ok(())
}

fn seek_backward(mut clocks: Query<&mut TweenClock, With<CellEffectZone>>) -> Result {
    seek_by(clocks.reborrow(), -SEEK_STEP_SECONDS)
}

fn seek_forward(mut clocks: Query<&mut TweenClock, With<CellEffectZone>>) -> Result {
    seek_by(clocks.reborrow(), SEEK_STEP_SECONDS)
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

/// Writes one line of the text layer, padded so it covers what the last frame wrote there.
fn write_line(target: &mut impl DrawTarget, y: i32, text: &str) {
    let padded = format!("{text:<width$}", width = LINE_WIDTH as usize);
    let line = TextLine {
        x: LINE_COLUMN,
        y,
        width_cells: LINE_WIDTH,
    };
    target.write_truncated_text(line, &padded, STYLE);
}

fn draw_status(
    zones: Query<(&CellEffectZone, &TweenClock)>,
    views: Query<&MapView, With<TerminalGrid>>,
    mut grids: Query<(&Name, GridWriter)>,
) -> Result {
    let (zone, clock) = zones
        .iter()
        .next()
        .ok_or(CellEffectsSceneError::ZonesMissing)?;
    let origin = views.single()?.origin();
    let (_, mut text) = grids
        .iter_mut()
        .find(|(name, _)| name.as_str() == TEXT_NAME)
        .ok_or(CellEffectsSceneError::GridMissing(TEXT_NAME))?;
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
    Ok(())
}
