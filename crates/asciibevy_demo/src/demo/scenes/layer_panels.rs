//! Layer panels: layers clipped to named rectangles of one stack.
//!
//! The screen is the R1 layout scaled to fit: a map panel on the left, a stats panel on the right,
//! and a log panel across the bottom. The map layer and a text layer over it share the panel named
//! `map` through `InPanel`, so one `StackPanels::set` moves and clips both. The map grid is
//! larger than its panel and scrolls inside the clip by a `LayerOffset`, so the clip stays still
//! while the cells move. The stats grid is in the `stats` panel. The log is a layer with its own
//! `LayerBounds` and no name.
//!
//! The arrow keys move the map panel by one cell (up to three cells right and down), and every
//! press is one step, so a scripted run gives the same values whatever the frame time. The scroll
//! counts fixed steps in a saved resource.
//!
//! Mocks caller tasks R1 (a map window with a stats panel and a log at the bottom) and S1 (a
//! framed text box under other panels).

use asciibevy::{prelude::*, save_state::SaveStateAppExt};
use bevy::{ecs::reflect::ReflectResource, prelude::*};

use crate::demo::{
    BOX_FOREGROUND, DRAWING_FONT, DemoScene, DemoScreen, DemoScreenContent, SCENE_TOP_LEFT, label,
};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::LayerPanels);
const NAME: &str = "Layer panels";
const MAP_PANEL: &str = "map";
const STATS_PANEL: &str = "stats";
/// Panel sizes in stack cells of 16 by 16 pixels.
const MAP_COLUMNS: u32 = 26;
const MAP_ROWS: u32 = 36;
const STATS_COLUMNS: u32 = 13;
const LOG_ROWS: u32 = 5;
/// The map grid has one pattern period (2 cells) more than the panel on each axis, so the scroll
/// never uncovers an edge.
const MAP_GRID_COLUMNS: u32 = MAP_COLUMNS + 2;
const MAP_GRID_ROWS: u32 = MAP_ROWS + 2;
/// The scroll wraps after this many pixels, which is the pattern's period (2 cells).
const SCROLL_PERIOD_PIXELS: u32 = 32;
/// The map panel may move this many cells right and down from its start.
const MAXIMUM_PANEL_STEP: i32 = 3;
/// The log is a text-font layer: 8 by 16 cells, two to a stack cell horizontally.
const LOG_TEXT_COLUMNS: u32 = (MAP_COLUMNS + STATS_COLUMNS) * 2;
const LOG_BOUNDS: LayerBounds = LayerBounds::cells(0, MAP_ROWS.cast_signed(), 39, LOG_ROWS);
const PANEL_BACKGROUND: Color = Color::srgb(0.05, 0.05, 0.1);
const LIGHT_FLOOR: Color = Color::srgb(0.08, 0.1, 0.18);
const DARK_FLOOR: Color = Color::srgb(0.05, 0.06, 0.12);
const FLOOR_FOREGROUND: Color = Color::srgb(0.4, 0.4, 0.55);
const BLACK_PAINT: CellPaint = CellPaint::new(Color::WHITE, Color::BLACK);

/// Marks the map grid layer that scrolls inside its panel.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct PanelsMap;

/// Marks the log layer.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct PanelsLog;

/// The scene's state. It is game state, so savestates keep it.
#[derive(Resource, Reflect, Debug, Clone, Default, PartialEq, Eq)]
#[reflect(Resource, Default)]
struct LayerPanelsDemo {
    /// Where the map panel's corner is, in stack cells from the screen's corner.
    panel_step: IVec2,
    /// Fixed steps the map has scrolled for, wrapped at the pattern's period.
    scroll_ticks: u32,
}

/// Registers the layer panels scene.
pub fn register(app: &mut App) {
    app.init_resource::<LayerPanelsDemo>()
        .register_saved_resource::<LayerPanelsDemo>()
        .register_saved_component::<PanelsMap>()
        .register_saved_component::<PanelsLog>()
        .add_systems(OnEnter(SCREEN), spawn_layer_panels)
        .add_systems(
            Update,
            (step_panel, move_map_panel, write_readout)
                .chain()
                .run_if(in_state(SCREEN)),
        )
        // The fixed step is what the input driver controls, so scripted runs repeat.
        .add_systems(FixedUpdate, scroll_map.run_if(in_state(SCREEN)));
}

fn spawn_layer_panels(mut commands: Commands, fonts: Res<GlyphFonts>) -> Result {
    let mut text = TextOverlay::new(&fonts, &DRAWING_FONT, MAP_COLUMNS, MAP_ROWS)?;
    text.label(IVec2::new(1, 1), "Map panel");
    text.label(IVec2::new(1, 2), "Arrows move it");
    commands.insert_resource(LayerPanelsDemo::default());
    commands.spawn((
        Name::new(format!("{NAME} stack")),
        GridStack,
        Transform::from_translation(SCENE_TOP_LEFT),
        DemoScreenContent,
        Saved,
        StackPanels::new()
            .with(MAP_PANEL, CellRectangle::new(0, 0, MAP_COLUMNS, MAP_ROWS))
            .with(
                STATS_PANEL,
                CellRectangle::new(MAP_COLUMNS.cast_signed(), 0, STATS_COLUMNS, MAP_ROWS),
            ),
        children![
            (
                Name::new(format!("{NAME} map")),
                TerminalGrid::from(build_map()),
                DRAWING_FONT,
                PanelsMap,
                LayerOffset::default(),
                InPanel::new(MAP_PANEL),
            ),
            (
                Name::new(format!("{NAME} map text")),
                text.into_layer(),
                InPanel::new(MAP_PANEL),
            ),
            (
                Name::new(format!("{NAME} stats")),
                TerminalGrid::from(build_stats()),
                DRAWING_FONT,
                InPanel::new(STATS_PANEL),
            ),
            (
                Name::new(format!("{NAME} log")),
                TerminalGrid::from(build_log()),
                GridFont::SAIKSISTT_8X16,
                PanelsLog,
                LOG_BOUNDS,
            ),
        ],
    ));
    Ok(())
}

/// A checkered floor with a pattern that repeats every 2 cells, so the scroll can wrap.
fn build_map() -> GridCanvas {
    let mut canvas = GridCanvas::new(
        MAP_GRID_COLUMNS,
        MAP_GRID_ROWS,
        Cell::new(' ', Color::WHITE, PANEL_BACKGROUND),
    );
    for y in 0..MAP_GRID_ROWS.cast_signed() {
        for x in 0..MAP_GRID_COLUMNS.cast_signed() {
            let background = if (x + y) % 2 == 0 {
                LIGHT_FLOOR
            } else {
                DARK_FLOOR
            };
            let glyph = if x % 2 == 0 && y % 2 == 0 { '+' } else { '.' };
            canvas.set(
                IVec2::new(x, y),
                Cell::new(glyph, FLOOR_FOREGROUND, background),
            );
        }
    }
    canvas
}

/// A boxed panel with a few stat lines.
fn build_stats() -> GridCanvas {
    let mut canvas = GridCanvas::new(
        STATS_COLUMNS,
        MAP_ROWS,
        Cell::new(' ', Color::WHITE, Color::BLACK),
    );
    canvas.draw_box(
        CellRectangle::new(0, 0, STATS_COLUMNS, MAP_ROWS),
        LineStyle::Heavy,
        CellPaint::new(BOX_FOREGROUND, Color::BLACK),
    );
    label(&mut canvas, IVec2::new(1, 1), "Stats");
    label(&mut canvas, IVec2::new(1, 3), "HP    42");
    label(&mut canvas, IVec2::new(1, 4), "Mana   7");
    label(&mut canvas, IVec2::new(1, 5), "Depth  3");
    canvas
}

/// A framed text box for the log.
fn build_log() -> GridCanvas {
    let mut canvas = GridCanvas::new(
        LOG_TEXT_COLUMNS,
        LOG_ROWS,
        Cell::new(' ', Color::WHITE, Color::BLACK),
    );
    canvas.draw_box(
        CellRectangle::new(0, 0, LOG_TEXT_COLUMNS, LOG_ROWS),
        LineStyle::Single,
        CellPaint::new(BOX_FOREGROUND, Color::BLACK),
    );
    canvas
}

/// One step per arrow key press, so the panel moves a cell at a time.
fn step_panel(keys: Res<ButtonInput<KeyCode>>, mut demo: ResMut<LayerPanelsDemo>) {
    let mut step = IVec2::ZERO;
    if keys.just_pressed(KeyCode::ArrowLeft) {
        step.x -= 1;
    }
    if keys.just_pressed(KeyCode::ArrowRight) {
        step.x += 1;
    }
    if keys.just_pressed(KeyCode::ArrowUp) {
        step.y -= 1;
    }
    if keys.just_pressed(KeyCode::ArrowDown) {
        step.y += 1;
    }
    if step != IVec2::ZERO {
        let moved = demo.panel_step + step;
        demo.panel_step = moved.clamp(IVec2::ZERO, IVec2::splat(MAXIMUM_PANEL_STEP));
    }
}

/// Moves the map panel; the map and its text follow because both are in the panel.
fn move_map_panel(demo: Res<LayerPanelsDemo>, mut panels: Single<&mut StackPanels>) {
    let wanted = CellRectangle::new(demo.panel_step.x, demo.panel_step.y, MAP_COLUMNS, MAP_ROWS);
    if panels.get(MAP_PANEL) != Some(wanted) {
        panels.set(MAP_PANEL, wanted);
    }
}

/// Scrolls the map's cells left inside the fixed clip, one pixel per fixed step.
fn scroll_map(
    mut demo: ResMut<LayerPanelsDemo>,
    mut offset: Single<&mut LayerOffset, With<PanelsMap>>,
) {
    demo.scroll_ticks = (demo.scroll_ticks + 1) % SCROLL_PERIOD_PIXELS;
    let wanted = Vec2::new(-(demo.scroll_ticks as f32), 0.0);
    if offset.pixels() != wanted {
        offset.set(wanted);
    }
}

fn write_readout(demo: Res<LayerPanelsDemo>, mut log: Single<GridWriter, With<PanelsLog>>) {
    let width = log.width();
    let text = format!(
        "Map panel at {},{}. Scroll {} pixels. The stats panel and this log stay put.",
        demo.panel_step.x, demo.panel_step.y, demo.scroll_ticks
    );
    log.write_truncated_text(
        TextLine::new(IVec2::new(2, 2), width.saturating_sub(4)),
        &text,
        BLACK_PAINT,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_panels_and_the_log_tile_the_screen() {
        assert_eq!(LOG_TEXT_COLUMNS, 78);
        assert_eq!(MAP_ROWS + LOG_ROWS, 41);
    }

    #[test]
    fn the_scroll_period_is_two_cells() {
        assert_eq!(SCROLL_PERIOD_PIXELS, 2 * 16);
    }
}
