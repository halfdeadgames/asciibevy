//! Map and HUD: a roguelike screen. A seeded dungeon scrolls under the player (the map follows the
//! `@` with smoothing), a framed stats panel shows hit points with a bar, the depth, and the turn
//! count, and a message log at the bottom takes colored lines. The arrow keys and WASD move one
//! cell per press. Moving into a monster hits it: the hit is a `DamageDealt` message, the log gets
//! a `[red]name[/red] takes [yellow]amount[/yellow] damage` line, and a monster at 0 hit points
//! vanishes. A hovered map cell is tinted on an overlay panel, and a click on a map cell adds a
//! "You see a wall." style line to the log (through `MapView::map_cell`).
//!
//! Mocks caller task R1 (a map window that scrolls with the player, with a stats panel and a
//! colored message log). It differs from the dream code in these places:
//! - Screen setup: `TerminalScreen::new(80, 45, font)` is `Terminal::new(size, font)` with
//!   `FitToWindow::new(size)`, and `LayerBounds::cells(..)` is `Panel::new(CellRectangle::new(..))`
//!   with `ChildOf(screen)`. The scene header covers the top row of the window, so the HUD starts
//!   on row 1: the map is 60 by 39 cells and the stats panel 20 by 39.
//! - `MessageLog::with_capacity(5)` is `TextLog::new(5)`, and `FollowTarget` needs a
//!   `MapPosition` on the player (a caller with its own position type uses `FollowTarget::cell`).
//!   The map view also gets `with_map_bounds`, so the view stops at the dungeon's edge.
//! - `draw_map` does not write every visible tile each frame: the `MapView` records the cells that
//!   scrolled into view or changed (`mark_cell`), and `fill_pending` writes only those.
//! - The stats panel uses the real drawing names: `clear(Cell::BLANK)`, `write_row` with a
//!   `TextPaint`, and `draw_bar(.., BarDirection::LeftToRight, fraction, filled, empty)`. The
//!   library redraws the panel's frame after these writes. The text lines and the bar sit in
//!   `area().inset(1)`, the cells inside the frame.
//! - `OverlayLayer` plus `LayerBounds` is a second `Panel` with the same `MapView` and
//!   `FollowTarget` as the map, so it scrolls in step, and the hovered grid cell of the map is
//!   the overlay's cell with no math. (A `HighlightLayer` copies a map layer's size but not its
//!   scroll offset, so it would be a margin off.)
//! - Monsters are letters in the map cells (not `GridGlyph`s) and stand still. The first room is
//!   fixed (the player in its middle and a rat two cells to the right) so a drive script can rely
//!   on it; the other rooms, corridors, and monsters come from the seeded `General` random stream.

use asciibevy::save_state::SaveStateAppExt;
use asciibevy_ui::prelude::*;
use bevy::{
    ecs::reflect::{ReflectComponent, ReflectResource},
    prelude::*,
};
use rand::{Rng as _, rngs::ChaCha8Rng};

use crate::{
    demo::{DRAWING_FONT, DemoScene, DemoScreen, DemoScreenContent},
    seeded_random::{RandomStream, RandomStreams},
};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::MapAndHud);
const NAME: &str = "Map and HUD";
const TEXT_FONT: GridFont = GridFont::SAIKSISTT_8X16;
/// The terminal: 80 by 45 cells of 16 by 16 pixels, the whole window.
const TERMINAL_CELLS: UVec2 = UVec2::new(80, 45);
/// The map panel, one row down because the scene header covers the window's top row.
const MAP_RECTANGLE: CellRectangle = CellRectangle::new(0, 1, 60, 39);
const STATS_RECTANGLE: CellRectangle = CellRectangle::new(60, 1, 20, 39);
const LOG_RECTANGLE: CellRectangle = CellRectangle::new(0, 40, 80, 5);
const LOG_CAPACITY: usize = 5;
const MAP_COLUMNS: i32 = 120;
const MAP_ROWS: i32 = 80;
const MAP_CELL_COUNT: usize = 9600;
const MAP_BOUNDS: CellRectangle = CellRectangle::new(0, 0, 120, 80);
const MAP_MARGIN_CELLS: u32 = 1;
const FOLLOW_SMOOTHING_SECONDS: f32 = 0.15;
/// The fixed first room: 13 by 11 cells around the player's start cell.
const START_ROOM: Room = Room {
    min: IVec2::new(54, 35),
    size: IVec2::new(13, 11),
};
const PLAYER_START: IVec2 = IVec2::new(60, 40);
const RAT_START: IVec2 = IVec2::new(62, 40);
const ROOM_ATTEMPTS: u32 = 80;
const MAXIMUM_ROOMS: usize = 16;
const PLAYER_HEALTH: u16 = 20;
/// A bump hits for 1 to this many hit points.
const PLAYER_DAMAGE_RANGE: u32 = 4;
const MOVE_KEYS: [(KeyCode, IVec2); 8] = [
    (KeyCode::ArrowLeft, IVec2::NEG_X),
    (KeyCode::KeyA, IVec2::NEG_X),
    (KeyCode::ArrowRight, IVec2::X),
    (KeyCode::KeyD, IVec2::X),
    (KeyCode::ArrowUp, IVec2::NEG_Y),
    (KeyCode::KeyW, IVec2::NEG_Y),
    (KeyCode::ArrowDown, IVec2::Y),
    (KeyCode::KeyS, IVec2::Y),
];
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
const BAR_FILLED: Color = Color::srgb(0.8, 0.1, 0.1);
const BAR_EMPTY: Color = Color::srgb(0.25, 0.25, 0.28);
const HOVER_TINT: Color = Color::srgba(1.0, 1.0, 0.0, 0.4);

/// One kind of monster: its name, its letter on the map, and its hit points.
#[derive(Clone, Copy)]
struct MonsterKind {
    name: &'static str,
    glyph: char,
    color: Color,
    health: u16,
}

const KIND_COUNT: u32 = 4;
const MONSTER_KINDS: [MonsterKind; 4] = [
    MonsterKind {
        name: "Rat",
        glyph: 'r',
        color: Color::srgb(0.7, 0.55, 0.4),
        // More than the strongest hit (`PLAYER_DAMAGE_RANGE`), so the first bump on the fixed rat
        // never kills it.
        health: 5,
    },
    MonsterKind {
        name: "Goblin",
        glyph: 'g',
        color: Color::srgb(0.3, 0.9, 0.3),
        health: 6,
    },
    MonsterKind {
        name: "Kobold",
        glyph: 'k',
        color: Color::srgb(0.9, 0.5, 0.2),
        health: 5,
    },
    MonsterKind {
        name: "Snake",
        glyph: 's',
        color: Color::srgb(0.4, 0.8, 0.8),
        health: 3,
    },
];

/// Marks the terminal that holds the whole scene.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct Screen;

/// Marks the map layer: the dungeon the player walks, followed with smoothing.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct MapLayer;

/// Marks the overlay layer that tints the hovered map cell.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct HoverLayer;

/// Marks the framed panel with the player's stats.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct StatsPanel;

/// Marks the panel that holds the message log.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct LogPanel;

/// Marks the player.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct Player;

/// A monster, drawn as its letter in the map cell it stands on.
#[derive(Component, Reflect, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[reflect(Component, Default)]
struct Monster {
    glyph: char,
}

/// Hit points of the player or a monster.
#[derive(Component, Reflect, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[reflect(Component, Default)]
struct Stats {
    health: u16,
    maximum_health: u16,
}

impl Stats {
    fn full(maximum_health: u16) -> Self {
        Self {
            health: maximum_health,
            maximum_health,
        }
    }

    fn health_fraction(&self) -> f32 {
        f32::from(self.health) / f32::from(self.maximum_health.max(1))
    }
}

/// The turns the player has taken: the scene's game time.
#[derive(Resource, Reflect, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[reflect(Resource, Default)]
struct TurnCounter(u32);

/// The dungeon's floor plan, one flag per map cell (`true` is floor), row by row. It is game
/// state, so savestates keep it.
#[derive(Resource, Reflect, Clone, Debug, PartialEq, Eq)]
#[reflect(Resource, Default)]
struct Dungeon {
    floor: Vec<bool>,
    depth: u32,
}

impl Default for Dungeon {
    /// A dungeon of solid wall.
    fn default() -> Self {
        Self {
            floor: vec![false; MAP_CELL_COUNT],
            depth: 1,
        }
    }
}

impl Dungeon {
    fn index(cell: IVec2) -> Option<usize> {
        let inside = (0..MAP_COLUMNS).contains(&cell.x) && (0..MAP_ROWS).contains(&cell.y);
        if inside {
            usize::try_from(cell.y * MAP_COLUMNS + cell.x).ok()
        } else {
            None
        }
    }

    /// Whether `cell` is floor. Cells outside the dungeon are wall.
    fn is_floor(&self, cell: IVec2) -> bool {
        Self::index(cell)
            .and_then(|index| self.floor.get(index))
            .copied()
            .unwrap_or(false)
    }

    fn carve(&mut self, cell: IVec2) {
        if let Some(flag) = Self::index(cell).and_then(|index| self.floor.get_mut(index)) {
            *flag = true;
        }
    }

    fn carve_room(&mut self, room: &Room) {
        for y in room.min.y..room.min.y + room.size.y {
            for x in room.min.x..room.min.x + room.size.x {
                self.carve(IVec2::new(x, y));
            }
        }
    }

    /// Carves an L-shaped corridor: along x from `from`, then along y to `to`.
    fn carve_corridor(&mut self, from: IVec2, to: IVec2) {
        let mut cell = from;
        let step_x = (to.x - from.x).signum();
        while cell.x != to.x {
            self.carve(cell);
            cell.x += step_x;
        }
        let step_y = (to.y - from.y).signum();
        while cell.y != to.y {
            self.carve(cell);
            cell.y += step_y;
        }
        self.carve(to);
    }
}

/// A rectangular room of the dungeon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Room {
    min: IVec2,
    size: IVec2,
}

impl Room {
    fn center(&self) -> IVec2 {
        self.min + self.size / 2
    }

    /// Whether the rooms overlap or are closer than one wall cell.
    fn touches(&self, other: &Self) -> bool {
        self.min.x <= other.min.x + other.size.x
            && other.min.x <= self.min.x + self.size.x
            && self.min.y <= other.min.y + other.size.y
            && other.min.y <= self.min.y + self.size.y
    }
}

/// A freshly generated level: the floor plan and where the monsters stand.
struct Level {
    dungeon: Dungeon,
    monsters: Vec<(MonsterKind, IVec2)>,
}

/// A number from 0 up to, not including, `bound`. `bound` must not be 0.
fn below(generator: &mut ChaCha8Rng, bound: u32) -> i32 {
    (generator.next_u32() % bound).cast_signed()
}

/// Builds the fixed first room with a rat in it, then adds rooms at random places that do not touch
/// each other, joined by corridors, each with one random monster.
fn generate_level(generator: &mut ChaCha8Rng) -> Level {
    let mut dungeon = Dungeon::default();
    dungeon.carve_room(&START_ROOM);
    let mut rooms = vec![START_ROOM];
    let mut monsters = vec![(MONSTER_KINDS[0], RAT_START)];
    for _ in 0..ROOM_ATTEMPTS {
        if rooms.len() >= MAXIMUM_ROOMS {
            break;
        }
        let size = IVec2::new(4 + below(generator, 7), 4 + below(generator, 5));
        let min = IVec2::new(
            1 + below(generator, (MAP_COLUMNS - size.x - 2).cast_unsigned()),
            1 + below(generator, (MAP_ROWS - size.y - 2).cast_unsigned()),
        );
        let room = Room { min, size };
        if rooms.iter().any(|other| room.touches(other)) {
            continue;
        }
        dungeon.carve_room(&room);
        if let Some(previous) = rooms.last() {
            dungeon.carve_corridor(previous.center(), room.center());
        }
        let kind = MONSTER_KINDS[(generator.next_u32() % KIND_COUNT) as usize];
        let cell = room.min
            + IVec2::new(
                below(generator, size.x.cast_unsigned()),
                below(generator, size.y.cast_unsigned()),
            );
        monsters.push((kind, cell));
        rooms.push(room);
    }
    Level { dungeon, monsters }
}

/// The player hit a monster.
#[derive(Message, Debug)]
struct DamageDealt {
    target: Entity,
    target_name: String,
    amount: u16,
}

/// The player walked from one cell to another.
#[derive(Message, Debug)]
struct PlayerMoved {
    from: IVec2,
    to: IVec2,
}

/// Registers the map and HUD scene.
pub fn register(app: &mut App) {
    app.init_resource::<Dungeon>()
        .init_resource::<TurnCounter>()
        .register_saved_resource::<Dungeon>()
        .register_saved_resource::<TurnCounter>()
        .register_saved_component::<Screen>()
        .register_saved_component::<MapLayer>()
        .register_saved_component::<HoverLayer>()
        .register_saved_component::<StatsPanel>()
        .register_saved_component::<LogPanel>()
        .register_saved_component::<Player>()
        .register_saved_component::<Monster>()
        .register_saved_component::<Stats>()
        .add_message::<DamageDealt>()
        .add_message::<PlayerMoved>()
        .add_observer(on_map_clicked)
        .add_systems(OnEnter(SCREEN), spawn_map_and_hud)
        .add_systems(
            Update,
            (
                move_player,
                count_turns,
                append_damage_messages,
                apply_damage,
                draw_map,
                draw_stats_panel,
                tint_hovered_cell,
            )
                .chain()
                .run_if(in_state(SCREEN)),
        );
}

fn spawn_map_and_hud(mut commands: Commands, mut streams: ResMut<RandomStreams>) {
    let level = generate_level(streams.stream(RandomStream::General));
    commands.insert_resource(level.dungeon);
    commands.insert_resource(TurnCounter::default());
    let player = commands
        .spawn((
            Name::new("Player"),
            Player,
            MapPosition(PLAYER_START),
            Stats::full(PLAYER_HEALTH),
            DemoScreenContent,
            Saved,
        ))
        .id();
    for (kind, cell) in level.monsters {
        commands.spawn((
            Name::new(kind.name),
            Monster { glyph: kind.glyph },
            MapPosition(cell),
            Stats::full(kind.health),
            DemoScreenContent,
            Saved,
        ));
    }
    let screen = commands
        .spawn((
            Name::new(NAME),
            Screen,
            Terminal::new(TERMINAL_CELLS, DRAWING_FONT),
            FitToWindow::new(TERMINAL_CELLS),
            DemoScreenContent,
            Saved,
        ))
        .id();
    let map_view = MapView::default()
        .with_margin(MAP_MARGIN_CELLS)
        .with_map_bounds(MAP_BOUNDS);
    commands.spawn((
        Name::new(format!("{NAME} map")),
        MapLayer,
        Panel::new(MAP_RECTANGLE),
        map_view,
        FollowTarget::new(player).smoothing_seconds(FOLLOW_SMOOTHING_SECONDS),
        PickEmptyCells,
        ChildOf(screen),
        Saved,
    ));
    commands.spawn((
        Name::new(format!("{NAME} hover")),
        HoverLayer,
        OverlayLayer,
        Panel::new(MAP_RECTANGLE),
        map_view.with_blank(Cell::TRANSPARENT),
        FollowTarget::new(player).smoothing_seconds(FOLLOW_SMOOTHING_SECONDS),
        ChildOf(screen),
        Saved,
    ));
    commands.spawn((
        Name::new(format!("{NAME} stats")),
        StatsPanel,
        Panel::new(STATS_RECTANGLE).with_frame(LineStyle::Single),
        TEXT_FONT,
        ChildOf(screen),
        Saved,
    ));
    commands.spawn((
        Name::new(format!("{NAME} log")),
        LogPanel,
        Panel::new(LOG_RECTANGLE),
        TextLog::new(LOG_CAPACITY),
        TEXT_FONT,
        ChildOf(screen),
        Saved,
    ));
}

/// The direction of the movement key that was pressed this frame, if any.
fn pressed_direction(keys: &ButtonInput<KeyCode>) -> Option<IVec2> {
    MOVE_KEYS
        .iter()
        .find(|(key, _)| keys.just_pressed(*key))
        .map(|(_, direction)| *direction)
}

/// Monsters, kept apart from the player so both can hold a `MapPosition` in one system.
type MonsterFilter = (With<Monster>, Without<Player>);

/// One cell per key press: walks onto a floor cell, hits a monster standing there, and does
/// nothing against a wall.
fn move_player(
    keys: Res<ButtonInput<KeyCode>>,
    mut streams: ResMut<RandomStreams>,
    dungeon: Res<Dungeon>,
    mut player: Single<&mut MapPosition, With<Player>>,
    monsters: Query<(Entity, &MapPosition, &Name), MonsterFilter>,
    mut damage: MessageWriter<DamageDealt>,
    mut moved: MessageWriter<PlayerMoved>,
) -> Result {
    let Some(direction) = pressed_direction(&keys) else {
        return Ok(());
    };
    let target = player.0 + direction;
    if let Some((monster, _, name)) = monsters
        .iter()
        .find(|(_, position, _)| position.0 == target)
    {
        let roll = below(streams.stream(RandomStream::General), PLAYER_DAMAGE_RANGE);
        damage.write(DamageDealt {
            target: monster,
            target_name: name.to_string(),
            amount: u16::try_from(1 + roll)?,
        });
    } else if dungeon.is_floor(target) {
        moved.write(PlayerMoved {
            from: player.0,
            to: target,
        });
        player.0 = target;
    }
    Ok(())
}

/// A turn passes for every move and every hit.
fn count_turns(
    mut moves: MessageReader<PlayerMoved>,
    mut hits: MessageReader<DamageDealt>,
    mut turns: ResMut<TurnCounter>,
) -> Result {
    let actions = u32::try_from(moves.read().count() + hits.read().count())?;
    if actions > 0 {
        turns.0 += actions;
    }
    Ok(())
}

fn append_damage_messages(
    mut damage: MessageReader<DamageDealt>,
    mut log: Single<&mut TextLog, With<LogPanel>>,
) {
    for event in damage.read() {
        // Styled tags, wrapped and scrolled by the log.
        log.push(format!(
            "[red]{}[/red] takes [yellow]{}[/yellow] damage",
            StyledText::escape(&event.target_name),
            event.amount
        ));
    }
}

/// Takes the hit points off a monster; a monster at 0 hit points vanishes from the map.
fn apply_damage(
    mut damage: MessageReader<DamageDealt>,
    mut monsters: Query<(&mut Stats, &MapPosition), With<Monster>>,
    mut view: Single<MapViewWriter, With<MapLayer>>,
    mut log: Single<&mut TextLog, With<LogPanel>>,
    mut commands: Commands,
) -> Result {
    for event in damage.read() {
        let (mut stats, position) = monsters.get_mut(event.target)?;
        stats.health = stats.health.saturating_sub(event.amount);
        if stats.health == 0 {
            commands.entity(event.target).despawn();
            view.mark_cell(position.0);
            log.push(format!(
                "[red]{}[/red] dies.",
                StyledText::escape(&event.target_name)
            ));
        }
    }
    Ok(())
}

/// The content of one map cell: the player, a monster, or the dungeon's floor or wall.
fn map_cell_content(
    dungeon: &Dungeon,
    player: IVec2,
    monsters: &[(IVec2, Monster)],
    map_cell: IVec2,
) -> Cell {
    if map_cell == player {
        return FLOOR.with_glyph('@').with_foreground(PLAYER_COLOR);
    }
    if let Some((_, monster)) = monsters.iter().find(|(position, _)| *position == map_cell) {
        let color = MONSTER_KINDS
            .iter()
            .find(|kind| kind.glyph == monster.glyph)
            .map_or(Color::WHITE, |kind| kind.color);
        return FLOOR.with_glyph(monster.glyph).with_foreground(color);
    }
    if dungeon.is_floor(map_cell) {
        FLOOR
    } else {
        WALL
    }
}

/// Marks the cells the player left and entered, then fills every cell that scrolled into view or
/// changed from the dungeon, the monsters, and the player.
fn draw_map(
    mut moves: MessageReader<PlayerMoved>,
    dungeon: Res<Dungeon>,
    player: Single<&MapPosition, With<Player>>,
    monsters: Query<(&MapPosition, &Monster)>,
    mut view: Single<MapViewWriter, With<MapLayer>>,
) {
    for moved in moves.read() {
        view.mark_cell(moved.from);
        view.mark_cell(moved.to);
    }
    let monsters: Vec<(IVec2, Monster)> = monsters
        .iter()
        .map(|(position, monster)| (position.0, *monster))
        .collect();
    view.fill_pending(|map_cell| map_cell_content(&dungeon, player.0, &monsters, map_cell));
}

/// Draws the hit points with a bar, the depth, and the turn count. The library redraws the frame.
fn draw_stats_panel(
    mut panel: Single<GridWriter, With<StatsPanel>>,
    stats: Single<&Stats, With<Player>>,
    dungeon: Res<Dungeon>,
    turns: Res<TurnCounter>,
) {
    panel.clear(Cell::BLANK);
    let inside = panel.area().inset(1);
    let text = TextPaint::default();
    panel.write_row(
        inside,
        0,
        &format!("HP {}/{}", stats.health, stats.maximum_health),
        text.clone(),
    );
    panel.draw_bar(
        inside.row(1),
        BarDirection::LeftToRight,
        stats.health_fraction(),
        BAR_FILLED,
        BAR_EMPTY,
    );
    panel.write_row(inside, 3, &format!("Depth {}", dungeon.depth), text.clone());
    panel.write_row(inside, 4, &format!("Turn {}", turns.0), text);
}

/// Tints the map cell under the pointer on the overlay, which scrolls with the map, so the map's
/// hovered grid cell is the overlay's cell.
fn tint_hovered_cell(
    map: Single<&HoveredCell, With<MapLayer>>,
    mut overlay: Single<MapViewWriter, With<HoverLayer>>,
) {
    overlay.clear(Cell::TRANSPARENT);
    if let Some(cell) = map.cell() {
        overlay.set_background(cell, HOVER_TINT);
    }
}

/// A click on the map says what is on that map cell.
fn on_map_clicked(
    click: On<CellClicked>,
    maps: Query<&MapView, With<MapLayer>>,
    dungeon: Res<Dungeon>,
    players: Query<&MapPosition, With<Player>>,
    monsters: Query<(&MapPosition, &Name), With<Monster>>,
    mut logs: Query<&mut TextLog, With<LogPanel>>,
) -> Result {
    // Clicks on every layer of every scene reach this global observer; only the map is ours.
    let Ok(view) = maps.get(click.layer) else {
        return Ok(());
    };
    let map_cell = view.map_cell(click.cell);
    let player = players.single()?;
    let mut log = logs.single_mut()?;
    let monster = monsters.iter().find(|(position, _)| position.0 == map_cell);
    let line = if player.0 == map_cell {
        "You see yourself.".to_owned()
    } else if let Some((_, name)) = monster {
        format!("You see a {}.", name.to_lowercase())
    } else if dungeon.is_floor(map_cell) {
        "You see a floor.".to_owned()
    } else {
        "You see a wall.".to_owned()
    };
    log.push(line);
    Ok(())
}

#[cfg(test)]
mod tests {
    use rand::SeedableRng;

    use super::*;

    fn level_for(seed: u64) -> Level {
        generate_level(&mut ChaCha8Rng::seed_from_u64(seed))
    }

    #[test]
    fn the_same_seed_builds_the_same_level() {
        let first = level_for(42);
        let second = level_for(42);
        assert_eq!(first.dungeon, second.dungeon);
        let cells = |level: &Level| -> Vec<IVec2> {
            level.monsters.iter().map(|(_, cell)| *cell).collect()
        };
        assert_eq!(cells(&first), cells(&second));
        assert_ne!(level_for(43).dungeon, first.dungeon);
    }

    #[test]
    fn the_start_room_is_fixed_with_the_player_and_a_rat_on_the_floor() {
        for seed in [1, 2, 3] {
            let level = level_for(seed);
            assert!(level.dungeon.is_floor(PLAYER_START));
            assert!(level.dungeon.is_floor(RAT_START));
            assert_eq!(level.monsters[0].1, RAT_START);
            assert_eq!(START_ROOM.center(), PLAYER_START);
        }
    }

    #[test]
    fn every_monster_stands_on_floor_and_never_on_the_player() {
        let level = level_for(7);
        assert!(level.monsters.len() > 1);
        for (_, cell) in &level.monsters {
            assert!(level.dungeon.is_floor(*cell), "{cell}");
            assert_ne!(*cell, PLAYER_START);
        }
    }

    #[test]
    fn cells_outside_the_dungeon_are_wall() {
        let dungeon = Dungeon::default();
        assert!(!dungeon.is_floor(IVec2::new(-1, 0)));
        assert!(!dungeon.is_floor(IVec2::new(MAP_COLUMNS, 0)));
        assert!(!dungeon.is_floor(IVec2::new(0, MAP_ROWS)));
        assert_eq!(dungeon.floor.len(), MAP_CELL_COUNT);
    }

    #[test]
    fn the_map_shows_the_player_then_a_monster_then_the_dungeon() {
        let level = level_for(5);
        let monsters = [(RAT_START, Monster { glyph: 'r' })];
        let at = |cell: IVec2| map_cell_content(&level.dungeon, PLAYER_START, &monsters, cell);
        assert_eq!(at(PLAYER_START).glyph(), '@');
        assert_eq!(at(RAT_START).glyph(), 'r');
        assert_eq!(at(PLAYER_START + IVec2::NEG_X).glyph(), '.');
        assert_eq!(at(IVec2::ZERO).glyph(), '#');
    }

    #[test]
    fn the_panels_fit_in_the_terminal_without_overlapping() {
        const { assert!(MAP_RECTANGLE.width + STATS_RECTANGLE.width == TERMINAL_CELLS.x) };
        const { assert!(STATS_RECTANGLE.x == MAP_RECTANGLE.width.cast_signed()) };
        const { assert!(LOG_RECTANGLE.y == MAP_RECTANGLE.y + MAP_RECTANGLE.height.cast_signed()) };
        const {
            assert!(
                LOG_RECTANGLE.y + LOG_RECTANGLE.height.cast_signed()
                    == TERMINAL_CELLS.y.cast_signed()
            )
        };
        const { assert!(MAP_CELL_COUNT == 120 * 80) };
        const { assert!(MAP_BOUNDS.width == MAP_COLUMNS.cast_unsigned()) };
        const { assert!(MAP_BOUNDS.height == MAP_ROWS.cast_unsigned()) };
        const { assert!(MONSTER_KINDS.len() == KIND_COUNT as usize) };
    }

    #[test]
    fn the_health_bar_fraction_follows_the_hit_points() {
        let mut stats = Stats::full(20);
        assert!((stats.health_fraction() - 1.0).abs() < f32::EPSILON);
        stats.health = 5;
        assert!((stats.health_fraction() - 0.25).abs() < f32::EPSILON);
        assert!(Stats::default().health_fraction().abs() < f32::EPSILON);
    }

    #[test]
    fn the_damage_line_has_valid_markup() {
        let line = format!(
            "[red]{}[/red] takes [yellow]{}[/yellow] damage",
            StyledText::escape("Rat"),
            3
        );
        let styled = StyledText::new(&line);
        assert_eq!(styled.plain_text(), "Rat takes 3 damage");
        assert!(styled.problems().is_empty());
    }
}
