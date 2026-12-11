//! Pointer events in cells: [`CellPressed`], [`CellClicked`], [`CellDragEnd`],
//! [`CellDragCancelled`], [`CellReleased`], and [`CellScrolled`] say which cell of a layer the
//! pointer acted on, and [`HoveredCell`] says which cell it rests on.
//!
//! They are built on Bevy's own pointer events, so they follow the same hit rule as the picking
//! backend (see the picking module): a layer that is not hit, an [`OverlayLayer`], and a point
//! outside the layer's `LayerBounds` never produce them. The events target the layer entity and do
//! not propagate to its stack or panel: observe the layer to hear one layer, or add a global
//! observer to hear all.
//!
//! A pointer event that only passes through a grid layer on its way up from a child does not count
//! as an event on that layer. So a pickable child of a grid layer that you add yourself (a sprite,
//! say) no longer produces cell events on its parent layer, and a click on a panel of a
//! [`Terminal`](super::Terminal) is not also a click on the terminal's own grid.
//!
//! # One gesture, one event
//!
//! A press on a cell gives [`CellPressed`]. When the button comes up, the gesture ends with exactly
//! one of three events, all on the layer that was pressed:
//! - released on the press cell: [`CellClicked`], even if the pointer wandered in between;
//! - released on another cell of that layer: [`CellDragEnd`], whose `start_cell` and `end_cell`
//!   always differ;
//! - released anywhere else (off the layer, in a clipped part, or on another layer):
//!   [`CellDragCancelled`].
//!
//! After that event, every gesture ends with [`CellReleased`] on the same layer, so a caller can
//! clear a pressed look in one place. A canceled pointer sends [`CellReleased`] too, with no other
//! end event before it.

use std::collections::{HashMap, HashSet};

use bevy::{
    ecs::system::SystemParam,
    input::mouse::MouseScrollUnit,
    picking::{
        backend::HitData,
        hover::{HoverMap, PreviousHoverMap},
        pointer::{PointerButton, PointerId},
    },
    prelude::*,
};

use super::{OverlayLayer, TerminalGrid, picking::GridPointer};

/// A pointer button went down on a cell of the layer. It is triggered on the layer entity.
///
/// ```ignore
/// commands.spawn(map_bundle).observe(|pressed: On<CellPressed>| {
///     let cell = pressed.cell;
/// });
/// ```
#[derive(EntityEvent, Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellPressed {
    /// The layer that was pressed. This is the event's target.
    #[event_target]
    pub layer: Entity,
    /// The cell that was pressed, in the layer's own cells (x right, y down). On a wide
    /// character the lead (left) cell.
    pub cell: IVec2,
    /// The pointer that pressed: the mouse or a touch.
    pub pointer: PointerId,
    /// The button that went down. A touch counts as the primary button.
    pub button: PointerButton,
}

/// A pointer button went down and came up on the same cell of the layer. It is triggered on the
/// layer entity.
///
/// ```ignore
/// fn on_click(click: On<CellClicked>, maps: Query<(), With<MapLayer>>) {
///     if maps.contains(click.layer) {
///         // Use `click.cell`.
///     }
/// }
/// ```
#[derive(EntityEvent, Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellClicked {
    /// The layer that was clicked. This is the event's target.
    #[event_target]
    pub layer: Entity,
    /// The cell that was pressed and released, in the layer's own cells (x right, y down). On a
    /// wide character the lead (left) cell.
    pub cell: IVec2,
    /// The pointer that clicked: the mouse or a touch.
    pub pointer: PointerId,
    /// The button that was clicked. A touch counts as the primary button.
    pub button: PointerButton,
}

/// A button went down on one cell of the layer and came up on a different cell of the same
/// layer. It is triggered on the layer entity.
///
/// `start_cell` and `end_cell` always differ; a release on the press cell is a [`CellClicked`]
/// instead. A release outside every cell of the layer gives [`CellDragCancelled`]. That includes
/// a release over a different layer: there is no drop cell for another layer yet.
///
/// ```ignore
/// fn on_drag_end(drag: On<CellDragEnd>) {
///     let (from, to) = (drag.start_cell, drag.end_cell);
/// }
/// ```
#[derive(EntityEvent, Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellDragEnd {
    /// The layer where the drag began. This is the event's target.
    #[event_target]
    pub layer: Entity,
    /// The cell where the drag ended, the same as `end_cell`.
    pub cell: IVec2,
    /// The cell the button went down on, recorded at the press.
    pub start_cell: IVec2,
    /// The cell under the pointer when the button came up.
    pub end_cell: IVec2,
    /// The pointer that dragged: the mouse or a touch.
    pub pointer: PointerId,
    /// The button that was held. A touch counts as the primary button.
    pub button: PointerButton,
}

/// A button went down on a cell of the layer and came up outside every cell of that layer: off
/// the layer, in a part clipped by its `LayerBounds`, or over a different layer. It is triggered
/// on the layer entity, so a caller can snap a dragged piece back.
///
/// A drop on a different layer gives this event too, with no drop cell; a later version will
/// report the other layer and its cell.
#[derive(EntityEvent, Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellDragCancelled {
    /// The layer where the drag began. This is the event's target.
    #[event_target]
    pub layer: Entity,
    /// The cell the button went down on, recorded at the press.
    pub start_cell: IVec2,
    /// The pointer that dragged: the mouse or a touch.
    pub pointer: PointerId,
    /// The button that was held. A touch counts as the primary button.
    pub button: PointerButton,
}

/// A press on the layer ended, however it ended. It is triggered on the layer entity.
///
/// Every [`CellPressed`] is followed by exactly one `CellReleased`, after the gesture's own end
/// event ([`CellClicked`], [`CellDragEnd`], or [`CellDragCancelled`]). A canceled pointer sends it
/// with no other end event before it. `cell` is the cell the button went down on, even when it
/// came up on another cell. A layer despawned while it was pressed gets no `CellReleased`.
///
/// One gap is known: when Bevy never delivers a release (the window loses focus, say), the end is
/// only reported when the same pointer and button next press on a grid layer, and then
/// `CellReleased` for the old press comes just before the new [`CellPressed`].
///
/// ```ignore
/// fn release_hold(release: On<CellReleased>, mut commands: Commands) {
///     commands.entity(release.layer).try_remove::<Held>();
/// }
/// ```
#[derive(EntityEvent, Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellReleased {
    /// The layer that was pressed. This is the event's target.
    #[event_target]
    pub layer: Entity,
    /// The cell the button went down on, recorded at the press.
    pub cell: IVec2,
    /// The pointer that pressed: the mouse or a touch.
    pub pointer: PointerId,
    /// The button that was held. A touch counts as the primary button.
    pub button: PointerButton,
}

/// The cell each held button went down on, until its gesture ends. Input state, not saved.
#[derive(Resource, Default, Debug)]
pub(super) struct CellPressStarts(
    HashMap<(PointerId, PointerButton), (Entity, IVec2)>,
    // Presses for which Bevy sent a drag start: only those get a drag end after their click.
    HashSet<(PointerId, PointerButton)>,
);

/// Notes that a drag began for the press, so its click leaves the end to [`trigger_drag_end`].
fn note_drag_started(on: On<PointerDragStart>, mut starts: ResMut<CellPressStarts>) {
    starts.1.insert((on.pointer.id, on.button));
}

/// The wheel or a touch scrolled over a cell of the layer. It is triggered on the layer entity.
#[derive(EntityEvent, Clone, Copy, Debug, PartialEq)]
pub struct CellScrolled {
    /// The layer that was scrolled over. This is the event's target.
    #[event_target]
    pub layer: Entity,
    /// The cell under the pointer, in the layer's own cells (x right, y down).
    pub cell: IVec2,
    /// The pointer that scrolled.
    pub pointer: PointerId,
    /// Whether `x` and `y` count lines or pixels.
    pub unit: MouseScrollUnit,
    /// The horizontal scroll amount, in `unit`. Positive is to the right, as in Bevy's
    /// `MouseWheel`.
    pub x: f32,
    /// The vertical scroll amount, in `unit`. Positive is a wheel turned away from the user
    /// (scrolling up), as in Bevy's `MouseWheel`, so it is the opposite of the grid's y axis.
    pub y: f32,
}

/// The cell of this layer that the mouse, or the first touch, rests on.
///
/// Every [`TerminalGrid`] has one, kept up to date by the library. It is empty when no pointer is
/// over the layer, or the pointer is over a part of the layer that is not hit (see the picking
/// module's hit rule). The first pointer to enter keeps the component until it leaves the layer,
/// so a second finger does not steal it. A finger that lifts is removed by Bevy, which sends
/// `PointerOut` (or `PointerCancel`), and that empties the component.
///
/// It changes only when a pointer event arrives, so a layer that moves or scrolls under a still
/// pointer keeps its old cell until the pointer moves again. It is not saved in savestates:
/// pointers are not part of the game state, and the next pointer event rebuilds it.
///
/// ```ignore
/// fn preview(hovered: Single<&HoveredCell, With<MapLayer>>) {
///     if let Some(cell) = hovered.cell() {
///         // Draw a preview on `cell`.
///     }
/// }
/// ```
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HoveredCell {
    cell: Option<IVec2>,
    pointer: Option<PointerId>,
}

impl HoveredCell {
    /// The cell under the pointer, in the layer's own cells (x right, y down), or `None` when no
    /// pointer rests on the layer.
    pub const fn cell(&self) -> Option<IVec2> {
        self.cell
    }
}

/// The cell of `layer` that `hit` is on, when `layer` is a grid that may produce cell events.
///
/// `None` is normal here: Bevy also sends a layer's pointer events to its ancestors, which are
/// not grids, and an overlay layer or a clipped point has no cell.
fn event_cell(
    pointer: &GridPointer,
    layers: &Query<Has<OverlayLayer>, With<TerminalGrid>>,
    layer: Entity,
    hit: &HitData,
) -> Option<IVec2> {
    let is_overlay = layers.get(layer).ok()?;
    if is_overlay {
        return None;
    }
    pointer.cell_at_hit(layer, hit)
}

fn trigger_pressed(
    on: On<PointerPress>,
    pointer: GridPointer,
    layers: Query<Has<OverlayLayer>, With<TerminalGrid>>,
    mut starts: ResMut<CellPressStarts>,
    mut commands: Commands,
) {
    if on.entity != on.original_event_target() {
        return;
    }
    if layers.contains(on.entity) {
        // An older start for this button never got its release from Bevy: end it now, so a press
        // that is not on a cell does not leave it behind. Starts whose layer was despawned can
        // never end, so they are dropped without a release.
        if let Some((old_layer, old_cell)) = starts.0.remove(&(on.pointer.id, on.button))
            && layers.contains(old_layer)
        {
            commands.trigger(CellReleased {
                layer: old_layer,
                cell: old_cell,
                pointer: on.pointer.id,
                button: on.button,
            });
        }
        starts.0.retain(|_, (layer, _)| layers.contains(*layer));
    }
    if let Some(cell) = event_cell(&pointer, &layers, on.entity, &on.hit) {
        starts.1.remove(&(on.pointer.id, on.button));
        starts
            .0
            .insert((on.pointer.id, on.button), (on.entity, cell));
        commands.trigger(CellPressed {
            layer: on.entity,
            cell,
            pointer: on.pointer.id,
            button: on.button,
        });
    }
}

/// The two hover maps a release reads: this frame's, and the frame before's as a fallback.
#[derive(SystemParam)]
struct ReleaseHover<'w> {
    current: Res<'w, HoverMap>,
    previous: Res<'w, PreviousHoverMap>,
}

/// The cell of `layer` under `pointer_id` at the release, if any.
///
/// Bevy builds the hover map before it sends pointer events, so this frame's map holds where the
/// pointer is at the release. The hit that a click carries is from the frame before, and can be
/// stale. Bevy gives every live pointer an entry, even one over nothing, so a missing entry means
/// the pointer is already gone (a lifted finger whose pointer was despawned before its release was
/// read); then the frame before's map is the last place it was seen.
fn current_hover_cell(
    pointer: &GridPointer,
    hover: &ReleaseHover,
    pointer_id: PointerId,
    layer: Entity,
) -> Option<IVec2> {
    hover
        .current
        .get(&pointer_id)
        .or_else(|| hover.previous.get(&pointer_id))
        .and_then(|hits| hits.get(&layer))
        .and_then(|hit| pointer.cell_at_hit(layer, hit))
}

/// Bevy sends the click before the drag end, and after a drag too. A click on the press cell ends
/// the gesture; a click on another cell is left to [`trigger_drag_end`], which follows it.
fn trigger_clicked(
    on: On<PointerClick>,
    pointer: GridPointer,
    layers: Query<Has<OverlayLayer>, With<TerminalGrid>>,
    hover: ReleaseHover,
    mut starts: ResMut<CellPressStarts>,
    mut commands: Commands,
) {
    if on.entity != on.original_event_target() {
        return;
    }
    let Some(hit_cell) = event_cell(&pointer, &layers, on.entity, &on.hit) else {
        return;
    };
    let key = (on.pointer.id, on.button);
    let Some(&(layer, start_cell)) = starts.0.get(&key) else {
        return;
    };
    // The click's own hit may be a frame old. After a drag began, Bevy sends a drag end that
    // follows this click, so the pointer must also be on the press cell now. Without a drag no
    // drag end comes, and the click's hit decides.
    let cell = if starts.1.contains(&key) {
        let Some(current) = current_hover_cell(&pointer, &hover, on.pointer.id, on.entity) else {
            return;
        };
        current
    } else {
        hit_cell
    };
    if layer != on.entity || start_cell != cell {
        return;
    }
    starts.0.remove(&key);
    starts.1.remove(&key);
    commands.trigger(CellClicked {
        layer,
        cell,
        pointer: on.pointer.id,
        button: on.button,
    });
    commands.trigger(CellReleased {
        layer,
        cell: start_cell,
        pointer: on.pointer.id,
        button: on.button,
    });
}

/// Ends a gesture that a click did not end: the release was on another cell, or off the layer.
/// The end cell comes from this frame's hover map, where the pointer is at the release.
fn trigger_drag_end(
    on: On<PointerDragEnd>,
    pointer: GridPointer,
    layers: Query<(), With<TerminalGrid>>,
    hover: ReleaseHover,
    mut starts: ResMut<CellPressStarts>,
    mut commands: Commands,
) {
    // The event also visits the layer's ancestors, which may be grids (a terminal).
    if on.entity != on.original_event_target() || !layers.contains(on.entity) {
        return;
    }
    // No start means a click already ended the gesture, or the press was not on a cell.
    let Some((layer, start_cell)) = starts.0.remove(&(on.pointer.id, on.button)) else {
        return;
    };
    starts.1.remove(&(on.pointer.id, on.button));
    if layer != on.entity {
        // The start is gone, so the gesture ended: the stored layer is still owed its release.
        if layers.contains(layer) {
            commands.trigger(CellReleased {
                layer,
                cell: start_cell,
                pointer: on.pointer.id,
                button: on.button,
            });
        }
        return;
    }
    let end_cell = current_hover_cell(&pointer, &hover, on.pointer.id, layer);
    match end_cell {
        Some(end_cell) if end_cell == start_cell => commands.trigger(CellClicked {
            layer,
            cell: end_cell,
            pointer: on.pointer.id,
            button: on.button,
        }),
        Some(end_cell) => commands.trigger(CellDragEnd {
            layer,
            cell: end_cell,
            start_cell,
            end_cell,
            pointer: on.pointer.id,
            button: on.button,
        }),
        None => commands.trigger(CellDragCancelled {
            layer,
            start_cell,
            pointer: on.pointer.id,
            button: on.button,
        }),
    }
    commands.trigger(CellReleased {
        layer,
        cell: start_cell,
        pointer: on.pointer.id,
        button: on.button,
    });
}

/// A canceled pointer ends its gestures with no other end event: each start that is still held
/// gets a [`CellReleased`] on its layer, when that layer still exists.
///
/// Bevy sends the cancel to every hovered entity, so this runs several times for one cancel; only
/// the first run finds starts, and each start is reported once.
fn forget_canceled_presses(
    on: On<PointerCancel>,
    layers: Query<(), With<TerminalGrid>>,
    mut starts: ResMut<CellPressStarts>,
    mut commands: Commands,
) {
    let canceled: Vec<_> = starts
        .0
        .keys()
        .filter(|(pointer, _)| *pointer == on.pointer.id)
        .copied()
        .collect();
    for key in canceled {
        let Some((layer, cell)) = starts.0.remove(&key) else {
            continue;
        };
        if layers.contains(layer) {
            commands.trigger(CellReleased {
                layer,
                cell,
                pointer: key.0,
                button: key.1,
            });
        }
    }
}

fn trigger_scrolled(
    on: On<PointerScroll>,
    pointer: GridPointer,
    layers: Query<Has<OverlayLayer>, With<TerminalGrid>>,
    mut commands: Commands,
) {
    if on.entity != on.original_event_target() {
        return;
    }
    if let Some(cell) = event_cell(&pointer, &layers, on.entity, &on.hit) {
        commands.trigger(CellScrolled {
            layer: on.entity,
            cell,
            pointer: on.pointer.id,
            unit: on.unit,
            x: on.x,
            y: on.y,
        });
    }
}

/// Moves the hovered cell of `layer` to `cell` for `pointer`, unless another pointer holds it.
fn follow_pointer(
    mut hovered_cells: Query<&mut HoveredCell>,
    layer: Entity,
    pointer: PointerId,
    cell: Option<IVec2>,
) {
    // The event also visits the layer's ancestors, which have no `HoveredCell`.
    let Ok(mut hovered) = hovered_cells.get_mut(layer) else {
        return;
    };
    if hovered.pointer.is_some_and(|holder| holder != pointer) {
        return;
    }
    if hovered.pointer != Some(pointer) || hovered.cell != cell {
        *hovered = HoveredCell {
            cell,
            pointer: Some(pointer),
        };
    }
}

/// Empties the hovered cell of `layer` when `pointer` is the one that holds it.
fn release_pointer(mut hovered_cells: Query<&mut HoveredCell>, layer: Entity, pointer: PointerId) {
    let Ok(mut hovered) = hovered_cells.get_mut(layer) else {
        return;
    };
    if hovered.pointer == Some(pointer) {
        *hovered = HoveredCell::default();
    }
}

fn hover_on_over(
    on: On<PointerOver>,
    pointer: GridPointer,
    hovered_cells: Query<&mut HoveredCell>,
) {
    if on.entity != on.original_event_target() {
        return;
    }
    let cell = pointer.cell_at_hit(on.entity, &on.hit);
    follow_pointer(hovered_cells, on.entity, on.pointer.id, cell);
}

fn hover_on_move(
    on: On<PointerMove>,
    pointer: GridPointer,
    hovered_cells: Query<&mut HoveredCell>,
) {
    if on.entity != on.original_event_target() {
        return;
    }
    let cell = pointer.cell_at_hit(on.entity, &on.hit);
    follow_pointer(hovered_cells, on.entity, on.pointer.id, cell);
}

fn hover_on_out(on: On<PointerOut>, hovered_cells: Query<&mut HoveredCell>) {
    if on.entity != on.original_event_target() {
        return;
    }
    release_pointer(hovered_cells, on.entity, on.pointer.id);
}

fn hover_on_cancel(on: On<PointerCancel>, hovered_cells: Query<&mut HoveredCell>) {
    release_pointer(hovered_cells, on.entity, on.pointer.id);
}

/// Adds the observers that turn Bevy's pointer events into cell events and keep [`HoveredCell`].
///
/// Each observer ignores a pointer event that only passed through its entity on the way up from a
/// child (`on.entity != on.original_event_target()`). A [`Terminal`](super::Terminal) is a grid
/// that is the parent of its panels, so without this a click on a panel would also be handled as
/// a click on the terminal's own grid, and the terminal would take over the panel's press.
pub(super) fn add_cell_pointer_systems(app: &mut App) {
    app.init_resource::<CellPressStarts>()
        .add_observer(trigger_pressed)
        .add_observer(trigger_clicked)
        .add_observer(note_drag_started)
        .add_observer(trigger_drag_end)
        .add_observer(forget_canceled_presses)
        .add_observer(trigger_scrolled)
        .add_observer(hover_on_over)
        .add_observer(hover_on_move)
        .add_observer(hover_on_out)
        .add_observer(hover_on_cancel);
}

#[cfg(test)]
mod tests {
    use bevy::{
        camera::NormalizedRenderTarget,
        input::touch::TouchPhase,
        picking::{events::Pointer, pointer::Location},
    };

    use super::*;
    use crate::terminal::GridStack;
    use crate::terminal::picking::tests::{
        cell_center, filled_canvas, spawn_layer, world_with_fonts,
    };

    /// What the test observers heard, in order.
    #[derive(Resource, Default, Debug)]
    struct Heard(Vec<HeardEvent>);

    #[derive(Debug, PartialEq)]
    enum HeardEvent {
        Pressed(IVec2),
        Clicked(IVec2),
        DragEnd { start: IVec2, end: IVec2 },
        Cancelled(IVec2),
        Released(IVec2),
        Scrolled(IVec2),
    }

    fn world_with_observers() -> World {
        let mut world = world_with_fonts();
        world.init_resource::<Heard>();
        world.init_resource::<HoverMap>();
        world.init_resource::<PreviousHoverMap>();
        world.init_resource::<CellPressStarts>();
        world.add_observer(trigger_pressed);
        world.add_observer(trigger_clicked);
        world.add_observer(note_drag_started);
        world.add_observer(trigger_drag_end);
        world.add_observer(forget_canceled_presses);
        world.add_observer(trigger_scrolled);
        world.add_observer(hover_on_over);
        world.add_observer(hover_on_move);
        world.add_observer(hover_on_out);
        world.add_observer(hover_on_cancel);
        world.add_observer(|pressed: On<CellPressed>, mut heard: ResMut<Heard>| {
            heard.0.push(HeardEvent::Pressed(pressed.cell));
        });
        world.add_observer(|clicked: On<CellClicked>, mut heard: ResMut<Heard>| {
            heard.0.push(HeardEvent::Clicked(clicked.cell));
        });
        world.add_observer(|ended: On<CellDragEnd>, mut heard: ResMut<Heard>| {
            assert_eq!(ended.cell, ended.end_cell);
            heard.0.push(HeardEvent::DragEnd {
                start: ended.start_cell,
                end: ended.end_cell,
            });
        });
        world.add_observer(
            |cancelled: On<CellDragCancelled>, mut heard: ResMut<Heard>| {
                heard.0.push(HeardEvent::Cancelled(cancelled.start_cell));
            },
        );
        world.add_observer(|released: On<CellReleased>, mut heard: ResMut<Heard>| {
            heard.0.push(HeardEvent::Released(released.cell));
        });
        world.add_observer(|scrolled: On<CellScrolled>, mut heard: ResMut<Heard>| {
            heard.0.push(HeardEvent::Scrolled(scrolled.cell));
        });
        world
    }

    fn board(world: &mut World) -> Entity {
        let stack = world.spawn(GridStack).id();
        spawn_layer(
            world,
            stack,
            filled_canvas(),
            InheritedVisibility::VISIBLE,
            None,
        )
    }

    fn pointer() -> Pointer {
        Pointer::new(
            PointerId::Mouse,
            Location {
                target: NormalizedRenderTarget::None {
                    width: 1280,
                    height: 720,
                },
                position: Vec2::ZERO,
            },
        )
    }

    fn hit_at(x: u32, y: u32) -> HitData {
        HitData::new(
            Entity::PLACEHOLDER,
            0.0,
            Some(cell_center(x, y).extend(0.0)),
            None,
        )
    }

    /// Tells Bevy's hover bookkeeping that the mouse hovers `layer` at cell `x`, `y`, or nothing.
    /// Like Bevy, a live pointer keeps an entry even when it hovers nothing.
    fn hover(world: &mut World, over: Option<(Entity, u32, u32)>) {
        let mut current = world.resource_mut::<HoverMap>();
        current.clear();
        let entry = current.entry(PointerId::Mouse).or_default();
        if let Some((layer, x, y)) = over {
            entry.insert(layer, hit_at(x, y));
        }
    }

    /// Removes the mouse from this frame's hover map, as when Bevy despawned its pointer, and puts
    /// it over `layer` at cell `x`, `y` in the frame before's map.
    fn pointer_gone_after_hovering(world: &mut World, layer: Entity, x: u32, y: u32) {
        world.resource_mut::<HoverMap>().clear();
        let mut previous = world.resource_mut::<PreviousHoverMap>();
        previous.clear();
        previous
            .entry(PointerId::Mouse)
            .or_default()
            .insert(layer, hit_at(x, y));
    }

    // A bare world applies the commands that an observer queues only on `flush`; the app does
    // that after every command it applies, so each helper flushes.
    fn press(world: &mut World, layer: Entity, x: u32, y: u32) {
        world.trigger(PointerPress {
            entity: layer,
            pointer: pointer(),
            button: PointerButton::Primary,
            hit: hit_at(x, y),
            count: 1,
        });
        world.flush();
    }

    fn drag_start(world: &mut World, layer: Entity, x: u32, y: u32) {
        world.trigger(PointerDragStart {
            entity: layer,
            pointer: pointer(),
            button: PointerButton::Primary,
            hit: hit_at(x, y),
        });
        world.flush();
    }

    /// A click whose pointer rests on the same cell now as the click's hit says.
    fn click(world: &mut World, layer: Entity, x: u32, y: u32) {
        hover(world, Some((layer, x, y)));
        click_with_hit(world, layer, x, y);
    }

    fn click_with_hit(world: &mut World, layer: Entity, x: u32, y: u32) {
        world.trigger(PointerClick {
            entity: layer,
            pointer: pointer(),
            button: PointerButton::Primary,
            hit: hit_at(x, y),
            duration: std::time::Duration::ZERO,
            count: 1,
        });
        world.flush();
    }

    fn drag_end(world: &mut World, layer: Entity) {
        world.trigger(PointerDragEnd {
            entity: layer,
            pointer: pointer(),
            button: PointerButton::Primary,
            distance: Vec2::ZERO,
        });
        world.flush();
    }

    fn heard(world: &World) -> &[HeardEvent] {
        &world.resource::<Heard>().0
    }

    #[test]
    fn a_press_and_click_without_a_drag_give_pressed_clicked_and_released() {
        let mut world = world_with_observers();
        let layer = board(&mut world);
        press(&mut world, layer, 2, 1);
        click(&mut world, layer, 2, 1);
        assert_eq!(
            heard(&world),
            [
                HeardEvent::Pressed(IVec2::new(2, 1)),
                HeardEvent::Clicked(IVec2::new(2, 1)),
                HeardEvent::Released(IVec2::new(2, 1))
            ]
        );
    }

    #[test]
    fn a_drag_released_on_another_cell_gives_a_drag_end_then_a_release() {
        let mut world = world_with_observers();
        let layer = board(&mut world);
        press(&mut world, layer, 0, 0);
        drag_start(&mut world, layer, 0, 0);
        hover(&mut world, Some((layer, 3, 2)));
        click(&mut world, layer, 3, 2);
        drag_end(&mut world, layer);
        assert_eq!(
            heard(&world),
            [
                HeardEvent::Pressed(IVec2::new(0, 0)),
                HeardEvent::DragEnd {
                    start: IVec2::new(0, 0),
                    end: IVec2::new(3, 2)
                },
                HeardEvent::Released(IVec2::new(0, 0))
            ]
        );
    }

    #[test]
    fn a_drag_released_on_the_press_cell_gives_a_click_then_a_release() {
        let mut world = world_with_observers();
        let layer = board(&mut world);
        press(&mut world, layer, 1, 1);
        drag_start(&mut world, layer, 1, 1);
        hover(&mut world, Some((layer, 1, 1)));
        click(&mut world, layer, 1, 1);
        drag_end(&mut world, layer);
        assert_eq!(
            heard(&world),
            [
                HeardEvent::Pressed(IVec2::new(1, 1)),
                HeardEvent::Clicked(IVec2::new(1, 1)),
                HeardEvent::Released(IVec2::new(1, 1))
            ]
        );
    }

    #[test]
    fn a_drag_released_off_the_layer_gives_a_cancel_then_a_release() {
        let mut world = world_with_observers();
        let layer = board(&mut world);
        press(&mut world, layer, 1, 1);
        drag_start(&mut world, layer, 1, 1);
        hover(&mut world, None);
        drag_end(&mut world, layer);
        assert_eq!(
            heard(&world),
            [
                HeardEvent::Pressed(IVec2::new(1, 1)),
                HeardEvent::Cancelled(IVec2::new(1, 1)),
                HeardEvent::Released(IVec2::new(1, 1))
            ]
        );
    }

    #[test]
    fn a_release_after_the_pointer_is_gone_ends_the_drag_where_it_was_last_seen() {
        // A lifted finger's pointer can be despawned before its release is read, so this frame's
        // hover map has no entry for it at all; the frame before's map still says where it was.
        let mut world = world_with_observers();
        let layer = board(&mut world);
        press(&mut world, layer, 0, 0);
        drag_start(&mut world, layer, 0, 0);
        pointer_gone_after_hovering(&mut world, layer, 3, 2);
        click_with_hit(&mut world, layer, 0, 0);
        drag_end(&mut world, layer);
        assert_eq!(
            heard(&world),
            [
                HeardEvent::Pressed(IVec2::new(0, 0)),
                HeardEvent::DragEnd {
                    start: IVec2::new(0, 0),
                    end: IVec2::new(3, 2)
                },
                HeardEvent::Released(IVec2::new(0, 0))
            ]
        );
    }

    #[test]
    fn a_move_and_release_in_one_frame_ends_the_drag_on_the_new_cell() {
        let mut world = world_with_observers();
        let layer = board(&mut world);
        press(&mut world, layer, 0, 0);
        drag_start(&mut world, layer, 0, 0);
        // Bevy's click hit is from the frame before; the hover map already has the new cell.
        hover(&mut world, Some((layer, 3, 2)));
        click_with_hit(&mut world, layer, 0, 0);
        drag_end(&mut world, layer);
        assert_eq!(
            heard(&world),
            [
                HeardEvent::Pressed(IVec2::new(0, 0)),
                HeardEvent::DragEnd {
                    start: IVec2::new(0, 0),
                    end: IVec2::new(3, 2)
                },
                HeardEvent::Released(IVec2::new(0, 0))
            ]
        );
    }

    #[test]
    fn a_click_without_a_drag_ends_the_gesture_even_if_the_hover_changed() {
        let mut world = world_with_observers();
        let layer = board(&mut world);
        press(&mut world, layer, 1, 1);
        // The layer moved under a still pointer: no drag events, only the hover map changed.
        hover(&mut world, Some((layer, 3, 2)));
        click_with_hit(&mut world, layer, 1, 1);
        assert_eq!(
            heard(&world),
            [
                HeardEvent::Pressed(IVec2::new(1, 1)),
                HeardEvent::Clicked(IVec2::new(1, 1)),
                HeardEvent::Released(IVec2::new(1, 1))
            ]
        );
        assert!(world.resource::<CellPressStarts>().0.is_empty());
    }

    #[test]
    fn leaving_the_layer_and_releasing_in_one_frame_cancels_the_drag() {
        let mut world = world_with_observers();
        let layer = board(&mut world);
        press(&mut world, layer, 0, 0);
        drag_start(&mut world, layer, 0, 0);
        hover(&mut world, None);
        click_with_hit(&mut world, layer, 0, 0);
        drag_end(&mut world, layer);
        assert_eq!(
            heard(&world),
            [
                HeardEvent::Pressed(IVec2::new(0, 0)),
                HeardEvent::Cancelled(IVec2::new(0, 0)),
                HeardEvent::Released(IVec2::new(0, 0))
            ]
        );
    }

    fn cancel(world: &mut World, layer: Entity) {
        world.trigger(PointerCancel {
            entity: layer,
            pointer: pointer(),
            hit: hit_at(1, 1),
        });
        world.flush();
    }

    #[test]
    fn a_canceled_pointer_releases_once_and_ends_no_other_gesture() {
        let mut world = world_with_observers();
        let layer = board(&mut world);
        press(&mut world, layer, 1, 1);
        cancel(&mut world, layer);
        cancel(&mut world, layer);
        hover(&mut world, None);
        drag_end(&mut world, layer);
        assert_eq!(
            heard(&world),
            [
                HeardEvent::Pressed(IVec2::new(1, 1)),
                HeardEvent::Released(IVec2::new(1, 1))
            ]
        );
    }

    #[test]
    fn a_second_press_without_a_release_releases_the_old_press_first() {
        let mut world = world_with_observers();
        let layer = board(&mut world);
        press(&mut world, layer, 0, 0);
        press(&mut world, layer, 2, 1);
        assert_eq!(
            heard(&world),
            [
                HeardEvent::Pressed(IVec2::new(0, 0)),
                HeardEvent::Released(IVec2::new(0, 0)),
                HeardEvent::Pressed(IVec2::new(2, 1))
            ]
        );
    }

    #[test]
    fn a_press_on_a_despawned_layer_sends_no_release_on_cancel() {
        let mut world = world_with_observers();
        let layer = board(&mut world);
        let other = board(&mut world);
        press(&mut world, layer, 1, 1);
        world.despawn(layer);
        cancel(&mut world, other);
        assert_eq!(heard(&world), [HeardEvent::Pressed(IVec2::new(1, 1))]);
    }

    #[test]
    fn a_drag_end_sent_to_another_layer_still_releases_the_pressed_layer() {
        let mut world = world_with_observers();
        let pressed_layer = board(&mut world);
        let other_layer = board(&mut world);
        press(&mut world, pressed_layer, 1, 1);
        drag_end(&mut world, other_layer);
        assert_eq!(
            heard(&world),
            [
                HeardEvent::Pressed(IVec2::new(1, 1)),
                HeardEvent::Released(IVec2::new(1, 1))
            ]
        );
    }

    #[test]
    fn a_drag_end_sent_to_another_layer_after_a_despawn_sends_no_release() {
        let mut world = world_with_observers();
        let pressed_layer = board(&mut world);
        let other_layer = board(&mut world);
        press(&mut world, pressed_layer, 1, 1);
        world.despawn(pressed_layer);
        drag_end(&mut world, other_layer);
        assert_eq!(heard(&world), [HeardEvent::Pressed(IVec2::new(1, 1))]);
    }

    #[test]
    fn a_cell_event_reaches_its_own_layer_and_not_a_sibling() {
        let mut world = world_with_observers();
        let first = board(&mut world);
        let second = board(&mut world);
        let heard_by_first = world.spawn_empty().id();
        world
            .entity_mut(first)
            .observe(move |_: On<CellPressed>, mut commands: Commands| {
                commands.entity(heard_by_first).insert(Name::new("first"));
            });
        let heard_by_second = world.spawn_empty().id();
        world
            .entity_mut(second)
            .observe(move |_: On<CellPressed>, mut commands: Commands| {
                commands.entity(heard_by_second).insert(Name::new("second"));
            });
        press(&mut world, first, 0, 0);
        assert!(world.entity(heard_by_first).contains::<Name>());
        assert!(!world.entity(heard_by_second).contains::<Name>());
    }

    #[test]
    fn a_click_on_a_panel_is_not_also_a_click_on_the_grid_that_holds_it() {
        let mut world = world_with_observers();
        let parent_grid = board(&mut world);
        let panel = spawn_layer(
            &mut world,
            parent_grid,
            filled_canvas(),
            InheritedVisibility::VISIBLE,
            None,
        );
        press(&mut world, panel, 2, 1);
        click(&mut world, panel, 2, 1);
        assert_eq!(
            heard(&world),
            [
                HeardEvent::Pressed(IVec2::new(2, 1)),
                HeardEvent::Clicked(IVec2::new(2, 1)),
                HeardEvent::Released(IVec2::new(2, 1))
            ]
        );
    }

    #[test]
    fn an_overlay_layer_never_triggers_cell_events() {
        let mut world = world_with_observers();
        let layer = board(&mut world);
        world.entity_mut(layer).insert(OverlayLayer);
        press(&mut world, layer, 1, 1);
        click(&mut world, layer, 1, 1);
        assert!(heard(&world).is_empty());
    }

    #[test]
    fn a_scroll_reports_the_cell() {
        let mut world = world_with_observers();
        let layer = board(&mut world);
        world.trigger(PointerScroll {
            entity: layer,
            pointer: pointer(),
            unit: MouseScrollUnit::Line,
            x: 0.0,
            y: -2.0,
            hit: hit_at(3, 2),
            phase: TouchPhase::Moved,
        });
        world.flush();
        assert_eq!(heard(&world), [HeardEvent::Scrolled(IVec2::new(3, 2))]);
    }

    #[test]
    fn the_hovered_cell_follows_a_move_and_clears_when_the_pointer_leaves() {
        let mut world = world_with_observers();
        let layer = board(&mut world);
        world.trigger(PointerMove {
            entity: layer,
            pointer: pointer(),
            hit: hit_at(1, 2),
            delta: Vec2::ZERO,
        });
        assert_eq!(
            world.get::<HoveredCell>(layer).and_then(HoveredCell::cell),
            Some(IVec2::new(1, 2))
        );
        world.trigger(PointerOut {
            entity: layer,
            pointer: pointer(),
            hit: hit_at(1, 2),
        });
        assert_eq!(
            world.get::<HoveredCell>(layer).and_then(HoveredCell::cell),
            None
        );
    }
}
