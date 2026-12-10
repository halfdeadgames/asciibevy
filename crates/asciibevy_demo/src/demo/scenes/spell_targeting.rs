//! Spell targeting: a roguelike room where the player aims a fireball. The cells inside the
//! spell's radius light up under the pointer, a tooltip beside a hovered goblin names it, a click
//! sends a fireball flying, and on arrival a burst plays, goblins take damage, the log gets a
//! colored line, and a framed popup with a drop shadow reports the result.
//!
//! One `Terminal` holds five layers above its base grid: the map panel (a generated room with
//! goblin and player glyphs), a `HighlightLayer` over the map for the targeting circle, a framed
//! `TextLog` panel in the 8 by 16 font under the map, a tooltip `Popup`, and a help panel in the
//! 8 by 16 font over the two top rows. Keys 1, 2, and 3 set the radius to 2, 3, and 4 (whole radii,
//! because a `CenteredShape` of radius 2.5 fills the same square as radius 2.99). Click a cell and
//! a fireball (`GridSlide::at_speed(...).then_despawn()`) flies from the player glyph to it.
//!
//! Mocks caller task R2 (the player aims a spell: cells in a radius light up, the hovered cell
//! shows a tooltip, a fireball flies, a burst plays, and a popup with a drop shadow reports the
//! result). It differs from the dream code in these places (the labels are the decision names
//! from the design notes):
//! - D1, untyped pointer events: `CellClicked` and `HoveredCell` are not generic, so the dream
//!   code's `CellClicked<MapLayer>` and `HoveredCell<MapLayer>` become one global
//!   `On<CellClicked>` observer that checks that the clicked layer has the scene's `MapLayer`
//!   marker, and a `Single<(Entity, &HoveredCell), With<MapLayer>>` query. The observer is
//!   global, not an entity observer on the map, because entity observers are not saved: a global
//!   one keeps working after a savestate load.
//! - D2, no `tint_circle`: the circle is `tint_shape(CenteredShape::circle(center, radius),
//!   color)`. The damage uses the same `CenteredShape::contains`, so the lit cells and the hit
//!   goblins always agree.
//! - D3, tooltip as a popup: the tooltip is a `Popup` that `show_beside` places next to the
//!   hovered map cell. The library converts the 16 by 16 map cell to the 8 by 16 popup and flips
//!   it at the edges, so the scene does no cell math. The dream code's `overlay.tooltip(...)` had
//!   no popup.
//! - D4 and F1, text-only popups and hidden spawn: `Popup` shows text only. The tooltip is
//!   spawned with `Popup::new("").hidden()`, so nothing shows until a goblin is hovered, and
//!   `hide()` hides it again.
//! - D5, projectile as a glyph: the projectile is a `GridGlyph` with a `GridCell` and
//!   `GridSlide::at_speed(target, 20.0).then_despawn()`, not a `GlyphProjectile` entity.
//! - D6, burst as a zone: the burst is a `CellEffectZone` with `CellEffect::ripple` and a
//!   lifetime of 0.6 seconds, not a `BurstEffect`. The zone's shape is `ZoneShape::Circle { .. }`,
//!   because a `CenteredShape` can also be a square or a diamond, so it has no lossless
//!   conversion to a `ZoneShape` (follow-up: let effect zones take any `CellShape`).
//! - A5, saved payload instead of `OnArrive`: the projectile carries its own saved
//!   `Fireball { target, radius }` component, and one global observer of `GridSlideFinished`
//!   reads it (the glyph is despawned only after the observers ran) to spawn the burst, damage
//!   the goblins, write the log line, and spawn the result popup. Because the observer is global
//!   and the `Fireball` is saved, a fireball that is in flight when a savestate is loaded still
//!   lands.
//! - F3, popup shadow and lifetime in the builder: the popup's shadow is
//!   `with_shadow(DropShadowStyle::new())`, not a `PopupShadow` component, and
//!   `with_lifetime_seconds(2.0)` replaces `PopupLifetime`. The result popup uses the 8 by 16
//!   font and a frame, and it is a layer of the terminal, not a child of a screen entity.
//! - There is no `Position` component: monsters and the player are `GridGlyph`s with a `GridCell`,
//!   and the goblins' `Goblin` component holds only their hit points.
//! - The goblin under the hovered cell is found with `GlyphsOnCells<(&Name, &Goblin)>::top_at` on the map layer, not by
//!   scanning every goblin. The fireball's area damage still tests each goblin against the
//!   `CenteredShape`, which is one pass over all of them, not a lookup by cell.
//! - Every goblin takes 6 damage and has 8 hit points, so one fireball wounds and a second kills.

use asciibevy::{
    CellShape, CenteredShape, DropShadowStyle, ZoneShape, save_state::SaveStateAppExt,
};
use asciibevy_ui::prelude::*;
use bevy::{
    ecs::reflect::{ReflectComponent, ReflectResource},
    prelude::*,
};

use crate::demo::{DRAWING_FONT, DemoScene, DemoScreen, DemoScreenContent};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::SpellTargeting);
const NAME: &str = "Spell targeting";
const TEXT_FONT: GridFont = GridFont::SAIKSISTT_8X16;
/// The terminal: 32 by 24 cells of 16 by 16 pixels.
const TERMINAL_CELLS: UVec2 = UVec2::new(32, 24);
/// The map's size in cells.
const MAP_SIZE: IVec2 = IVec2::new(30, 16);
/// The map panel, in terminal cells: below the two help rows.
const MAP_RECTANGLE: CellRectangle =
    CellRectangle::new(1, 2, MAP_SIZE.x.cast_unsigned(), MAP_SIZE.y.cast_unsigned());
/// The log panel under the map: a frame around four rows of 8 by 16 text.
const LOG_RECTANGLE: CellRectangle = CellRectangle::new(1, 18, 30, 6);
const LOG_CAPACITY: usize = 4;
/// The help panel over the two top rows of the terminal: 60 columns of 8 by 16 text.
const HELP_RECTANGLE: CellRectangle = CellRectangle::new(1, 0, 30, 2);
/// The instruction line and the radius line, in cells of the help panel.
const INSTRUCTION_ROW: CellRectangle = CellRectangle::new(0, 0, 60, 1);
const RADIUS_ROW: CellRectangle = CellRectangle::new(0, 1, 60, 1);
const INSTRUCTIONS_TEXT: &str = "Keys 1, 2, and 3 set the radius. Click to fire.";
/// The radii of the keys 1, 2, and 3: whole numbers, because a cell is inside a
/// `CenteredShape` when its distance is below the radius plus a half.
const RADII: [(KeyCode, f32); 3] = [
    (KeyCode::Digit1, 2.0),
    (KeyCode::Digit2, 3.0),
    (KeyCode::Digit3, 4.0),
];
const DEFAULT_RADIUS: f32 = 2.0;
const FIREBALL_SPEED: f32 = 20.0;
const BURST_SECONDS: f32 = 0.6;
const RESULT_SECONDS: f32 = 2.0;
const RESULT_MAXIMUM_WIDTH: u32 = 48;
const FIREBALL_DAMAGE: i32 = 6;
const GOBLIN_HIT_POINTS: i32 = 8;
const PLAYER_CELL: IVec2 = IVec2::new(3, 8);
const GOBLINS: [(&str, IVec2); 4] = [
    ("Grik", IVec2::new(12, 5)),
    ("Snaga", IVec2::new(14, 6)),
    ("Murg", IVec2::new(13, 9)),
    ("Vrak", IVec2::new(23, 4)),
];
const PILLARS: [IVec2; 4] = [
    IVec2::new(8, 4),
    IVec2::new(8, 11),
    IVec2::new(20, 4),
    IVec2::new(20, 11),
];
const BASE_BACKGROUND: Color = Color::srgb(0.05, 0.05, 0.09);
const BASE_FILL: Cell = Cell::new(' ', Color::WHITE, BASE_BACKGROUND);
const TEXT_PAINT: CellPaint = CellPaint::new(Color::srgb(0.7, 0.7, 0.75), BASE_BACKGROUND);
const FLOOR: Cell = Cell::new(
    '.',
    Color::srgb(0.35, 0.35, 0.4),
    Color::srgb(0.08, 0.08, 0.12),
);
const WALL: Cell = Cell::new(
    '#',
    Color::srgb(0.55, 0.5, 0.45),
    Color::srgb(0.16, 0.14, 0.12),
);
const PLAYER_COLOR: Color = Color::WHITE;
const GOBLIN_COLOR: Color = Color::srgb(0.3, 0.9, 0.3);
const FIREBALL_COLOR: Color = Color::srgb(1.0, 0.5, 0.0);
const TARGETING_TINT: Color = Color::srgba(1.0, 0.4, 0.0, 0.4);

/// Marks the terminal that holds the whole scene.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct Screen;

/// Marks the map layer: clicks land on it, and goblins and the fireball are its children.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct MapLayer;

/// Marks the highlight layer over the map that shows the targeting circle.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct SpellHighlights;

/// Marks the framed panel that holds the message log.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct LogPanel;

/// Marks the panel over the top rows that shows the instructions and the radius.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct HelpPanel;

/// Marks the player's glyph, where the fireball starts.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct Player;

/// Marks the popup that names the hovered goblin.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct MonsterTooltip;

/// A goblin on the map. Its name is the entity's `Name`, and its cell the glyph's `GridCell`.
#[derive(Component, Reflect, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[reflect(Component, Default)]
struct Goblin {
    hit_points: i32,
}

/// The payload of a flying fireball: the cell it lands on and the radius it was fired with.
#[derive(Component, Reflect, Clone, Copy, Debug, Default, PartialEq)]
#[reflect(Component, Default)]
struct Fireball {
    target: IVec2,
    radius: f32,
}

/// The spell the player aims. It is game state, so savestates keep it.
#[derive(Resource, Reflect, Clone, Copy, Debug, PartialEq)]
#[reflect(Resource, Default)]
struct SpellTargeting {
    radius: f32,
}

impl Default for SpellTargeting {
    fn default() -> Self {
        Self {
            radius: DEFAULT_RADIUS,
        }
    }
}

/// Registers the spell targeting scene.
pub fn register(app: &mut App) {
    app.init_resource::<SpellTargeting>()
        .register_saved_resource::<SpellTargeting>()
        .register_saved_component::<Screen>()
        .register_saved_component::<MapLayer>()
        .register_saved_component::<SpellHighlights>()
        .register_saved_component::<LogPanel>()
        .register_saved_component::<HelpPanel>()
        .register_saved_component::<Player>()
        .register_saved_component::<MonsterTooltip>()
        .register_saved_component::<Goblin>()
        .register_saved_component::<Fireball>()
        .add_observer(on_map_clicked)
        .add_observer(on_fireball_finished)
        .add_systems(OnEnter(SCREEN), spawn_spell_targeting)
        .add_systems(
            Update,
            (
                choose_radius,
                tint_targeting_circle,
                show_tooltip,
                draw_help,
            )
                .run_if(in_state(SCREEN)),
        );
}

fn spawn_spell_targeting(mut commands: Commands) {
    commands.insert_resource(SpellTargeting::default());
    let terminal = commands
        .spawn((
            Name::new(NAME),
            Screen,
            Terminal::new(TERMINAL_CELLS, DRAWING_FONT),
            TerminalGrid::from(GridCanvas::new(
                TERMINAL_CELLS.x,
                TERMINAL_CELLS.y,
                BASE_FILL,
            )),
            FitToWindow::new(TERMINAL_CELLS),
            DemoScreenContent,
            Saved,
        ))
        .id();
    let map = commands
        .spawn((
            Name::new(format!("{NAME} map")),
            MapLayer,
            Panel::new(MAP_RECTANGLE),
            TerminalGrid::from(build_room()),
            DRAWING_FONT,
            PickEmptyCells,
            ChildOf(terminal),
            Saved,
        ))
        .id();
    commands.spawn((
        Name::new(format!("{NAME} highlights")),
        SpellHighlights,
        HighlightLayer::over(map),
        ChildOf(terminal),
        Saved,
    ));
    commands.spawn((
        Name::new(format!("{NAME} log")),
        LogPanel,
        Panel::new(LOG_RECTANGLE).with_frame(LineStyle::Single),
        TextLog::new(LOG_CAPACITY),
        TEXT_FONT,
        ChildOf(terminal),
        Saved,
    ));
    commands.spawn((
        Name::new(format!("{NAME} tooltip")),
        MonsterTooltip,
        Popup::new("").hidden(),
        TEXT_FONT,
        ChildOf(terminal),
        Saved,
    ));
    commands.spawn((
        Name::new(format!("{NAME} help")),
        HelpPanel,
        Panel::new(HELP_RECTANGLE),
        TEXT_FONT,
        ChildOf(terminal),
        Saved,
    ));
    commands.spawn((
        Name::new("Player"),
        Player,
        GridGlyph::new('@', PLAYER_COLOR),
        GridCell::at(PLAYER_CELL),
        ChildOf(map),
        Saved,
    ));
    for (name, cell) in GOBLINS {
        commands.spawn((
            Name::new(name),
            Goblin {
                hit_points: GOBLIN_HIT_POINTS,
            },
            GridGlyph::new('g', GOBLIN_COLOR),
            GridCell::at(cell),
            ChildOf(map),
            Saved,
        ));
    }
}

/// The room: a wall around the edge, a floor, and four pillars.
fn build_room() -> GridCanvas {
    let mut canvas = GridCanvas::new(MAP_RECTANGLE.width, MAP_RECTANGLE.height, FLOOR);
    for y in 0..MAP_SIZE.y {
        for x in 0..MAP_SIZE.x {
            let on_edge = x == 0 || y == 0 || x == MAP_SIZE.x - 1 || y == MAP_SIZE.y - 1;
            if on_edge {
                canvas.set(IVec2::new(x, y), WALL);
            }
        }
    }
    for pillar in PILLARS {
        canvas.set(pillar, WALL);
    }
    canvas
}

/// The keys 1, 2, and 3 choose the radius.
fn choose_radius(keys: Res<ButtonInput<KeyCode>>, mut targeting: ResMut<SpellTargeting>) {
    for (key, radius) in RADII {
        if keys.just_pressed(key) && targeting.radius != radius {
            targeting.radius = radius;
        }
    }
}

/// Lights the cells inside the radius around the hovered map cell, and nothing when the pointer
/// is not on the map.
fn tint_targeting_circle(
    targeting: Res<SpellTargeting>,
    map: Single<&HoveredCell, With<MapLayer>>,
    mut highlights: Single<GridWriter, With<SpellHighlights>>,
) {
    highlights.clear(Cell::TRANSPARENT);
    if let Some(center) = map.cell() {
        highlights.tint_shape(
            CenteredShape::circle(center, targeting.radius),
            TARGETING_TINT,
        );
    }
}

/// Shows the tooltip beside a hovered goblin, and hides it everywhere else.
fn show_tooltip(
    map: Single<(Entity, &HoveredCell), With<MapLayer>>,
    goblins: GlyphsOnCells<(&Name, &Goblin)>,
    mut tooltip: Single<&mut Popup, With<MonsterTooltip>>,
) {
    let (layer, hovered) = map.into_inner();
    // The player or a fireball may be on the same cell; only glyphs that are goblins match.
    let goblin = hovered.cell().and_then(|cell| {
        goblins
            .top_at(layer, cell)
            .map(|(name, goblin)| (cell, name, goblin))
    });
    match goblin {
        Some((cell, name, goblin)) => {
            let text = format!(
                "{}: {} hp",
                StyledText::escape(name.as_str()),
                goblin.hit_points
            );
            tooltip.show_beside(layer, cell, text);
        }
        None => tooltip.hide(),
    }
}

/// A click on the map sends a fireball from the player to the clicked cell.
fn on_map_clicked(
    click: On<CellClicked>,
    maps: Query<(), With<MapLayer>>,
    targeting: Res<SpellTargeting>,
    players: Query<&GridCell, With<Player>>,
    mut commands: Commands,
) -> Result {
    // Clicks on every layer of every scene reach this global observer; only the map is ours.
    if !maps.contains(click.layer) {
        return Ok(());
    }
    let player = players.single()?;
    commands.spawn((
        Name::new("Fireball"),
        Fireball {
            target: click.cell,
            radius: targeting.radius,
        },
        GridGlyph::new('*', FIREBALL_COLOR),
        GridCell::at(player.cell()),
        GridSlide::at_speed(click.cell, FIREBALL_SPEED).then_despawn(),
        ChildOf(click.layer),
        Saved,
    ));
    Ok(())
}

/// The fireball landed: a burst plays, goblins inside the radius take damage (and the dead ones
/// go), the log gets a line, and a popup reports the result.
fn on_fireball_finished(
    finished: On<GridSlideFinished>,
    fireballs: Query<&Fireball>,
    mut goblins: Query<(Entity, &GridCell, &Name, &mut Goblin)>,
    maps: Query<Entity, With<MapLayer>>,
    screens: Query<Entity, With<Screen>>,
    mut logs: Query<&mut TextLog, With<LogPanel>>,
    mut commands: Commands,
) -> Result {
    // Every glyph of every scene finishes slides through this global observer; only fireballs
    // are ours.
    let Ok(fireball) = fireballs.get(finished.entity) else {
        return Ok(());
    };
    let map = maps.single()?;
    let terminal = screens.single()?;
    let mut log = logs.single_mut()?;
    commands.spawn((
        Name::new("Fireball burst"),
        CellEffectZone::new(
            ZoneShape::Circle {
                center: fireball.target,
                radius: fireball.radius,
                cell_aspect: 1.0,
            },
            [CellEffect::ripple(
                fireball.target.as_vec2(),
                FIREBALL_COLOR,
            )],
        )
        .with_lifetime_seconds(BURST_SECONDS),
        ChildOf(map),
        Saved,
    ));
    let blast = CenteredShape::circle(fireball.target, fireball.radius);
    let mut hit_count = 0;
    let mut deaths = Vec::new();
    for (entity, cell, name, mut goblin) in &mut goblins {
        // A goblin killed by another fireball in the same frame is still here until the deferred
        // despawn runs, so it must not be hit again.
        if goblin.hit_points <= 0 || !blast.contains(cell.cell()) {
            continue;
        }
        hit_count += 1;
        goblin.hit_points -= FIREBALL_DAMAGE;
        if goblin.hit_points <= 0 {
            commands.entity(entity).despawn();
            deaths.push(StyledText::escape(name.as_str()));
        }
    }
    let damage = FIREBALL_DAMAGE * i32::try_from(hit_count)?;
    log.push(log_line(hit_count, damage));
    for name in deaths {
        log.push(format!("[red]{name}[/] dies."));
    }
    commands.spawn((
        Name::new(format!("{NAME} result")),
        Popup::new(popup_text(hit_count, damage))
            .with_frame(LineStyle::Single)
            .with_shadow(DropShadowStyle::new())
            .with_maximum_width(RESULT_MAXIMUM_WIDTH)
            .with_lifetime_seconds(RESULT_SECONDS),
        TEXT_FONT,
        ChildOf(terminal),
        Saved,
    ));
    Ok(())
}

/// "1 goblin" or "2 goblins".
fn goblin_count(hit_count: usize) -> String {
    if hit_count == 1 {
        "1 goblin".to_owned()
    } else {
        format!("{hit_count} goblins")
    }
}

/// The text of the result popup.
fn popup_text(hit_count: usize, damage: i32) -> String {
    if hit_count == 0 {
        "The fireball hits nothing.".to_owned()
    } else {
        format!(
            "The fireball hits {} for {damage} damage.",
            goblin_count(hit_count)
        )
    }
}

/// The colored line that the log gets.
fn log_line(hit_count: usize, damage: i32) -> String {
    if hit_count == 0 {
        "[orange]Fireball[/] burns out harmlessly.".to_owned()
    } else {
        format!(
            "[orange]Fireball[/] hits [red]{}[/] for [yellow]{damage}[/] damage.",
            goblin_count(hit_count)
        )
    }
}

/// Draws the help panel: the instructions and the radius, in the 8 by 16 font.
fn draw_help(targeting: Res<SpellTargeting>, mut help: Single<GridWriter, With<HelpPanel>>) {
    help.clear(BASE_FILL);
    help.write_row(INSTRUCTION_ROW, 0, INSTRUCTIONS_TEXT, TEXT_PAINT);
    let radius = format!("Radius: {}", targeting.radius);
    help.write_row(RADIUS_ROW, 0, &radius, TEXT_PAINT);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn floor_cell(cell: IVec2) -> bool {
        cell.cmpgt(IVec2::ZERO).all()
            && cell.cmplt(MAP_SIZE - IVec2::ONE).all()
            && !PILLARS.contains(&cell)
    }

    #[test]
    fn the_player_and_the_goblins_stand_on_the_floor() {
        assert!(floor_cell(PLAYER_CELL));
        for (_, cell) in GOBLINS {
            assert!(floor_cell(cell), "{cell}");
            assert_ne!(cell, PLAYER_CELL);
        }
    }

    #[test]
    fn a_fireball_of_the_default_radius_on_the_goblins_hits_two() {
        let blast = CenteredShape::circle(IVec2::new(13, 6), DEFAULT_RADIUS);
        let hit: Vec<&str> = GOBLINS
            .iter()
            .filter(|(_, cell)| blast.contains(*cell))
            .map(|(name, _)| *name)
            .collect();
        assert_eq!(hit, ["Grik", "Snaga"]);
    }

    #[test]
    fn the_result_texts_count_goblins_and_damage() {
        assert_eq!(
            popup_text(2, 12),
            "The fireball hits 2 goblins for 12 damage."
        );
        assert_eq!(popup_text(1, 6), "The fireball hits 1 goblin for 6 damage.");
        assert_eq!(popup_text(0, 0), "The fireball hits nothing.");
        assert_eq!(
            StyledText::new(&log_line(2, 12)).plain_text(),
            "Fireball hits 2 goblins for 12 damage."
        );
        assert_eq!(
            StyledText::new(&log_line(0, 0)).plain_text(),
            "Fireball burns out harmlessly."
        );
        assert!(StyledText::new(&log_line(2, 12)).problems().is_empty());
    }

    #[test]
    fn the_result_fits_one_line_of_the_popup() {
        let text = popup_text(2, 12);
        let inner_width = RESULT_MAXIMUM_WIDTH as usize - 2;
        assert!(text.chars().count() <= inner_width);
    }

    #[test]
    fn the_panels_fit_in_the_terminal_without_overlapping() {
        const { assert!(MAP_RECTANGLE.x + MAP_SIZE.x <= TERMINAL_CELLS.x.cast_signed()) };
        const { assert!(MAP_RECTANGLE.y + MAP_SIZE.y <= LOG_RECTANGLE.y) };
        const {
            assert!(
                LOG_RECTANGLE.y + LOG_RECTANGLE.height.cast_signed()
                    <= TERMINAL_CELLS.y.cast_signed()
            )
        };
        const { assert!(HELP_RECTANGLE.y + HELP_RECTANGLE.height.cast_signed() <= MAP_RECTANGLE.y) };
    }

    #[test]
    fn the_keys_choose_the_three_radii() {
        let radii: Vec<f32> = RADII.iter().map(|(_, radius)| *radius).collect();
        assert_eq!(radii, [2.0, 3.0, 4.0]);
        assert!(radii.contains(&DEFAULT_RADIUS));
    }

    #[test]
    fn the_room_has_walls_and_pillars_and_floor_elsewhere() {
        let room = build_room();
        assert_eq!(room.get(IVec2::ZERO).map(Cell::glyph), Some('#'));
        assert_eq!(room.get(PILLARS[0]).map(Cell::glyph), Some('#'));
        assert_eq!(room.get(PLAYER_CELL).map(Cell::glyph), Some('.'));
    }
}
