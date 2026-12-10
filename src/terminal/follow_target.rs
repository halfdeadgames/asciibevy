//! A map view that follows a moving target: an entity with a [`MapPosition`], or a fixed cell.
//!
//! [`FollowTarget`] on a [`MapView`] layer replaces the per-frame `follow_cell` call of a
//! caller's system. The library eases the view toward the target in cells, with the time passed
//! since the last frame, and keeps the sub-cell pixels hidden.

use bevy::{
    ecs::{entity::EntityHashSet, reflect::ReflectComponent},
    prelude::*,
};

use super::{MapView, MapViewWriter, PanelSystems, TerminalSystems, layers};
use crate::save_support::SaveStateAppExt;

/// How many times the remaining distance shrinks by a factor of `e` per smoothing time, chosen so
/// that about 95 percent of a distance is covered in the smoothing time (1 - e^-3 is 0.95).
const SETTLE_RATE: f32 = 3.0;

/// A point this close to its goal (in map cells) counts as arrived, so the easing ends exactly.
const ARRIVED_DISTANCE_CELLS: f32 = 0.001;

/// The position of an entity on the game's map, in map cells. A [`FollowTarget::new`] reads it
/// from the entity it follows.
///
/// Map cells are `IVec2`s with y growing downward, like the cells of a [`MapView`]. A caller that
/// keeps its own position type (a grid component of a physics or turn engine, say) does not need
/// this component: it passes the cell itself with [`FollowTarget::cell`] and
/// [`FollowTarget::set_cell`] instead.
///
/// ```ignore
/// commands.spawn((Player, MapPosition(IVec2::new(12, 7))));
/// ```
#[derive(Component, Reflect, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[reflect(Component, Default)]
pub struct MapPosition(pub IVec2);

/// Makes a [`MapView`] layer follow a target: an entity with a [`MapPosition`], or a fixed map
/// cell. The view centers the target and eases toward it, so a target that jumps one cell glides.
///
/// The library does the work every frame in `PostUpdate`, before the grids are copied to the
/// screen, so a move made in `Update` is followed in the same frame. Give the [`MapView`] a margin
/// of at least 1 ([`MapView::with_margin`]): the cells that a move uncovers are then drawn
/// (through the view's pending fills) before they scroll into sight.
///
/// ```ignore
/// commands.spawn((
///     MapLayer,
///     Panel::new(CellRectangle::new(0, 0, 60, 40)),
///     MapView::default().with_margin(1),
///     FollowTarget::new(player).smoothing_seconds(0.15),
///     ChildOf(screen),
/// ));
/// ```
///
/// The smoothing time is the time in which the view covers about 95 percent of the distance to the
/// target, whatever the frame rate. A time of 0 (the default) or less snaps the view to the target
/// at once. The first frame after the component is added also snaps, so the view does not slide in
/// from the map's corner.
///
/// At zoom 1 the view rests on whole cells, as [`MapViewWriterItem::follow_cell`] does: the
/// target cell lands at visible column `floor(visible_width / 2)` and row
/// `floor(visible_height / 2)` (the middle for an odd size) and the layer's offset is zero. A
/// fractional layer zoom cannot rest on whole cells. While the view eases, it may sit between
/// cells.
///
/// A target is either an entity ([`new`](Self::new)) or a cell ([`cell`](Self::cell)); the last
/// call of [`set_target`](Self::set_target) or [`set_cell`](Self::set_cell) wins.
///
/// A jump larger than the margin (a teleport, a very long frame, the first snap after a load)
/// shows the blank of cells that are still waiting to be filled for one frame; use a margin of 2
/// or more for fast targets. A layer that must scroll in step with the map (a hover overlay over
/// it) is a [`HighlightLayer`](super::HighlightLayer) over the map: it mirrors the map's view
/// and needs no `FollowTarget` of its own.
///
/// A target entity that has no [`MapPosition`], or no longer exists, logs one warning and leaves
/// the view where it is until the position is back. A `FollowTarget` on a layer without a
/// [`MapView`] logs one warning and does nothing. The component is saved with savestates,
/// including the point the view has reached, so a loaded game does not slide.
#[derive(Component, Reflect, Clone, Copy, Debug, Default, PartialEq)]
#[reflect(Component, Default)]
pub struct FollowTarget {
    #[entities]
    target: Option<Entity>,
    #[reflect(default)]
    cell: Option<IVec2>,
    #[reflect(default)]
    smoothing_seconds: f32,
    /// The map point at the center of the view now, in map cells; `None` until the first frame.
    #[reflect(default)]
    current: Option<Vec2>,
}

impl FollowTarget {
    /// Follows the entity `target`, which needs a [`MapPosition`]. The view snaps; add
    /// [`smoothing_seconds`](Self::smoothing_seconds) to ease it.
    #[must_use]
    pub const fn new(target: Entity) -> Self {
        Self {
            target: Some(target),
            cell: None,
            smoothing_seconds: 0.0,
            current: None,
        }
    }

    /// Follows the fixed map cell `cell`, for a caller that keeps its own position type and moves
    /// the cell with [`set_cell`](Self::set_cell).
    #[must_use]
    pub const fn cell(cell: IVec2) -> Self {
        Self {
            target: None,
            cell: Some(cell),
            smoothing_seconds: 0.0,
            current: None,
        }
    }

    /// This follow with an easing time: the view covers about 95 percent of the distance to the
    /// target in `seconds`, whatever the frame rate. 0, a negative time, or NaN snaps.
    #[must_use]
    pub const fn smoothing_seconds(mut self, seconds: f32) -> Self {
        self.smoothing_seconds = seconds;
        self
    }

    /// The entity that is followed, if the target is an entity.
    pub const fn target(&self) -> Option<Entity> {
        self.target
    }

    /// The map cell that is followed, if the target is a cell.
    pub const fn target_cell(&self) -> Option<IVec2> {
        self.cell
    }

    /// The easing time in seconds, as [`smoothing_seconds`](Self::smoothing_seconds) sets it.
    pub const fn smoothing(&self) -> f32 {
        self.smoothing_seconds
    }

    /// Follows the entity `target` from now on and drops a cell target. The last call of
    /// `set_target` and [`set_cell`](Self::set_cell) wins.
    ///
    /// ```ignore
    /// // A cutscene pans to the throne, then the camera returns to the player.
    /// follow.set_cell(throne_cell);
    /// // ... later:
    /// follow.set_target(player);
    /// ```
    pub const fn set_target(&mut self, target: Entity) {
        self.target = Some(target);
        self.cell = None;
    }

    /// Follows the map cell `cell` from now on and drops an entity target. The last call of
    /// [`set_target`](Self::set_target) and `set_cell` wins.
    pub const fn set_cell(&mut self, cell: IVec2) {
        self.cell = Some(cell);
        self.target = None;
    }

    /// Replaces the easing time. See [`smoothing_seconds`](Self::smoothing_seconds).
    pub const fn set_smoothing_seconds(&mut self, seconds: f32) {
        self.smoothing_seconds = seconds;
    }
}

/// The point after one frame of easing from `current` toward `goal`: the goal itself on the first
/// frame (`current` is `None`), without smoothing, or when close enough.
fn eased_point(
    current: Option<Vec2>,
    goal: Vec2,
    smoothing_seconds: f32,
    delta_seconds: f32,
) -> Vec2 {
    let Some(current) = current.filter(|point| point.is_finite()) else {
        return goal;
    };
    if smoothing_seconds.is_nan() || smoothing_seconds <= 0.0 {
        return goal;
    }
    let factor = 1.0 - (-SETTLE_RATE * delta_seconds.max(0.0) / smoothing_seconds).exp();
    let next = current + (goal - current) * factor;
    if next.distance(goal) <= ARRIVED_DISTANCE_CELLS {
        goal
    } else {
        next
    }
}

/// Orders systems after the one that moves followed map views; a highlight layer's mirror runs
/// after it so its view scrolls in the same frame.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct FollowTargetSystems;

/// Moves each followed [`MapView`] toward its target with the frame's time.
fn follow_targets(
    time: Res<Time>,
    positions: Query<&MapPosition>,
    mut layers: Query<(Entity, &mut FollowTarget, MapViewWriter)>,
    mut warned: Local<EntityHashSet>,
) {
    warned.retain(|&layer| layers.contains(layer));
    for (layer, mut follow, mut view) in &mut layers {
        // Until the font and the grid size are known the view cannot move, so the stored point
        // must not advance: the first ready frame snaps to the target.
        if !view.can_follow() {
            continue;
        }
        let goal_cell = match (follow.target, follow.cell) {
            (Some(target), _) => {
                if let Ok(position) = positions.get(target) {
                    warned.remove(&layer);
                    position.0
                } else {
                    if warned.insert(layer) {
                        warn!(
                            "FollowTarget on {layer} follows {target}, which has no MapPosition \
                             (or is gone), so the view stays where it is"
                        );
                    }
                    continue;
                }
            }
            (None, Some(cell)) => cell,
            (None, None) => continue,
        };
        let goal = view.whole_cell_point(goal_cell);
        let point = eased_point(
            follow.current,
            goal,
            follow.smoothing_seconds,
            time.delta_secs(),
        );
        if follow.current != Some(point) {
            follow.current = Some(point);
        }
        view.follow_point(point);
    }
}

/// Warns once per entity that has a [`FollowTarget`] but no [`MapView`] to move.
fn warn_about_follow_without_map_view(
    orphans: Query<Entity, (With<FollowTarget>, Without<MapView>)>,
    mut warned: Local<EntityHashSet>,
) {
    warned.retain(|&layer| orphans.contains(layer));
    for layer in &orphans {
        if warned.insert(layer) {
            warn!("Entity {layer} has a FollowTarget but no MapView, so nothing follows");
        }
    }
}

/// Saves [`MapPosition`] and [`FollowTarget`] and registers the follow system, which runs after the
/// panels are sized (the view needs its size) and before the layer offsets and the grid copy.
pub(super) fn add_follow_target_systems(app: &mut App) {
    app.register_saved_component::<MapPosition>()
        .register_saved_component::<FollowTarget>()
        .add_systems(Update, warn_about_follow_without_map_view)
        .add_systems(
            PostUpdate,
            follow_targets
                .in_set(FollowTargetSystems)
                .after(PanelSystems::Sizing)
                .before(layers::apply_layer_offsets)
                .before(TerminalSystems::SyncGrids),
        );
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use bevy::{ecs::entity::EntityHashMap, time::TimeUpdateStrategy};

    use super::*;
    use crate::terminal::{
        CellRectangle, GridFont, HeadlessTerminalPlugin, LayerOffset, Panel, Terminal,
        wrapped_text::reflect_round_trip,
    };

    const FRAME: Duration = Duration::from_millis(100);

    fn app_with_map() -> (App, Entity, Entity) {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, HeadlessTerminalPlugin))
            .insert_resource(TimeUpdateStrategy::ManualDuration(FRAME));
        let terminal = app
            .world_mut()
            .spawn(Terminal::new(UVec2::new(20, 10), GridFont::SAIKSISTT_16X16))
            .id();
        let player = app.world_mut().spawn(MapPosition(IVec2::new(50, 50))).id();
        let layer = app
            .world_mut()
            .spawn((
                Panel::new(CellRectangle::new(0, 0, 10, 6)),
                MapView::default(),
                FollowTarget::new(player).smoothing_seconds(0.5),
                ChildOf(terminal),
            ))
            .id();
        // The first updates load the fonts, size the panel, and snap the view to the player.
        for _ in 0..4 {
            app.update();
        }
        (app, layer, player)
    }

    fn view_origin(app: &App, layer: Entity) -> IVec2 {
        app.world()
            .get::<MapView>(layer)
            .map(MapView::origin)
            .unwrap_or_default()
    }

    fn reached_point(app: &App, layer: Entity) -> Vec2 {
        app.world()
            .get::<FollowTarget>(layer)
            .and_then(|follow| follow.current)
            .unwrap_or_default()
    }

    #[test]
    fn the_first_frame_snaps_to_the_target() {
        let (app, layer, _) = app_with_map();
        assert_eq!(reached_point(&app, layer), Vec2::new(50.0, 50.0));
        // The 10 by 6 visible area puts the player at column 5, row 3: it starts at 45, 47, less
        // the margin of 1, and the layer offset is only the margin.
        assert_eq!(view_origin(&app, layer), IVec2::new(44, 46));
        let offset = app
            .world()
            .get::<LayerOffset>(layer)
            .map(LayerOffset::pixels)
            .unwrap_or_default();
        assert_eq!(offset, Vec2::new(-16.0, -16.0));
    }

    #[test]
    fn nothing_moves_until_the_view_is_ready_and_then_the_first_ready_frame_snaps() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, HeadlessTerminalPlugin))
            .insert_resource(TimeUpdateStrategy::ManualDuration(FRAME));
        let terminal = app
            .world_mut()
            .spawn(Terminal::new(UVec2::new(20, 10), GridFont::SAIKSISTT_16X16))
            .id();
        let player = app.world_mut().spawn(MapPosition(IVec2::new(50, 50))).id();
        let layer = app
            .world_mut()
            .spawn((
                // An empty panel: the view has no visible cells, so it cannot follow yet.
                Panel::new(CellRectangle::new(0, 0, 0, 0)),
                MapView::default(),
                FollowTarget::new(player).smoothing_seconds(0.5),
                ChildOf(terminal),
            ))
            .id();
        for _ in 0..3 {
            app.update();
        }
        let stored = |app: &App| {
            app.world()
                .get::<FollowTarget>(layer)
                .and_then(|f| f.current)
        };
        assert_eq!(stored(&app), None);
        app.world_mut()
            .get_mut::<MapPosition>(player)
            .expect("the player has a position")
            .0 = IVec2::new(60, 50);
        app.world_mut()
            .get_mut::<Panel>(layer)
            .expect("the layer has a panel")
            .set_rectangle(CellRectangle::new(0, 0, 10, 6));
        for _ in 0..4 {
            app.update();
        }
        assert_eq!(stored(&app), Some(Vec2::new(60.0, 50.0)));
    }

    #[test]
    fn the_last_of_set_cell_and_set_target_wins() {
        let (mut app, layer, player) = app_with_map();
        let mut follow = app
            .world_mut()
            .get_mut::<FollowTarget>(layer)
            .expect("the layer follows");
        follow.set_smoothing_seconds(0.0);
        follow.set_cell(IVec2::new(3, 4));
        assert_eq!(follow.target(), None);
        app.update();
        assert_eq!(reached_point(&app, layer), Vec2::new(3.0, 4.0));
        app.world_mut()
            .get_mut::<FollowTarget>(layer)
            .expect("the layer follows")
            .set_target(player);
        app.update();
        assert_eq!(reached_point(&app, layer), Vec2::new(50.0, 50.0));
        let follow = app.world().get::<FollowTarget>(layer).expect("follows");
        assert_eq!(follow.target_cell(), None);
    }

    #[test]
    fn the_view_covers_most_of_the_distance_in_the_smoothing_time_and_then_arrives() {
        let (mut app, layer, player) = app_with_map();
        app.world_mut()
            .get_mut::<MapPosition>(player)
            .expect("the player has a position")
            .0 = IVec2::new(60, 50);
        // 0.5 seconds are five frames of 0.1 seconds: about 95 percent of the 10 cells.
        for _ in 0..5 {
            app.update();
        }
        let covered = reached_point(&app, layer).x - 50.0;
        assert!(covered > 9.0 && covered < 10.0, "{covered}");
        for _ in 0..40 {
            app.update();
        }
        assert_eq!(reached_point(&app, layer), Vec2::new(60.0, 50.0));
    }

    #[test]
    fn zero_seconds_snaps_at_once() {
        let (mut app, layer, player) = app_with_map();
        app.world_mut()
            .get_mut::<FollowTarget>(layer)
            .expect("the layer follows")
            .set_smoothing_seconds(0.0);
        app.world_mut()
            .get_mut::<MapPosition>(player)
            .expect("the player has a position")
            .0 = IVec2::new(70, 40);
        app.update();
        assert_eq!(reached_point(&app, layer), Vec2::new(70.0, 40.0));
    }

    #[test]
    fn a_cell_target_is_followed_without_a_position_component() {
        let (mut app, layer, _) = app_with_map();
        app.world_mut()
            .entity_mut(layer)
            .insert(FollowTarget::cell(IVec2::new(3, 4)));
        app.update();
        assert_eq!(reached_point(&app, layer), Vec2::new(3.0, 4.0));
    }

    #[test]
    fn a_target_without_a_position_keeps_the_view_where_it_is() {
        let (mut app, layer, player) = app_with_map();
        let origin = view_origin(&app, layer);
        app.world_mut().entity_mut(player).remove::<MapPosition>();
        for _ in 0..3 {
            app.update();
        }
        assert_eq!(view_origin(&app, layer), origin);
        assert_eq!(reached_point(&app, layer), Vec2::new(50.0, 50.0));
        app.world_mut().despawn(player);
        app.update();
        assert_eq!(view_origin(&app, layer), origin);
    }

    #[test]
    fn a_follow_target_round_trips_and_maps_its_entity() {
        let (app, layer, _) = app_with_map();
        let saved = *app
            .world()
            .get::<FollowTarget>(layer)
            .expect("the layer follows");
        let mut loaded = reflect_round_trip(&app, &saved);
        assert_eq!(loaded, saved);
        let mut other_world = World::new();
        let new_target = other_world.spawn_empty().id();
        let old_target = saved.target().expect("the follow has an entity");
        let mut mapper = EntityHashMap::<Entity>::default();
        mapper.insert(old_target, new_target);
        <FollowTarget as Component>::map_entities(&mut loaded, &mut mapper);
        assert_eq!(loaded.target(), Some(new_target));
        assert_eq!(loaded.current, saved.current);
    }

    #[test]
    fn the_builders_and_setters_agree_with_the_getters() {
        let entity = World::new().spawn_empty().id();
        let mut follow = FollowTarget::cell(IVec2::new(1, 2)).smoothing_seconds(0.25);
        assert_eq!(follow.target(), None);
        assert_eq!(follow.target_cell(), Some(IVec2::new(1, 2)));
        assert!((follow.smoothing() - 0.25).abs() < f32::EPSILON);
        follow.set_target(entity);
        assert_eq!(follow.target(), Some(entity));
        assert_eq!(FollowTarget::new(entity).target_cell(), None);
    }

    #[test]
    fn easing_ignores_a_stopped_clock_and_a_bad_smoothing_time() {
        let goal = Vec2::new(10.0, 0.0);
        let start = Some(Vec2::ZERO);
        assert_eq!(eased_point(start, goal, 1.0, 0.0), Vec2::ZERO);
        assert_eq!(eased_point(start, goal, f32::NAN, 0.1), goal);
        assert_eq!(eased_point(start, goal, -1.0, 0.1), goal);
        assert_eq!(eased_point(None, goal, 1.0, 0.1), goal);
        assert_eq!(eased_point(Some(Vec2::NAN), goal, 1.0, 0.1), goal);
    }
}
