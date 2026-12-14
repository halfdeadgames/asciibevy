//! Which widget has the keys, and how Tab and the pointer move that around.

use asciibevy::{CellPressed, PickEmptyCells};
use bevy::{
    ecs::{
        entity::MapEntities,
        reflect::{ReflectComponent, ReflectMapEntities, ReflectResource},
    },
    input::{
        ButtonState,
        keyboard::{Key, KeyboardInput},
    },
    prelude::*,
};

use crate::{looks::WidgetLook, parts::PartOf, save_support::SaveStateAppExt};

/// Which widget has the keys. It is a resource, saved with savestates, and `None` at the start.
///
/// The library moves it for you: a press on an enabled [`Focusable`] takes the focus, a press on
/// anything else clears it (a press on a disabled or hidden [`Focusable`] changes nothing), and
/// Tab and Shift+Tab walk through the enabled, visible focusables. A widget is hidden when it or
/// a parent is set to `Visibility::Hidden`; hidden widgets are skipped, and a focused widget that
/// becomes hidden loses the focus. A custom widget reads it to know whether keys
/// are for it, and reacts to [`FocusGained`] and [`FocusLost`] when it needs to know the moment
/// that changes.
///
/// Parts of a compound widget ([`PartOf`]) never take the focus and are never in the tab order:
/// a press on a part focuses its compound (the nearest [`Focusable`] one along [`PartOf`]), in the
/// same frame, with no [`FocusLost`] or [`FocusGained`] when the compound already had the focus. A
/// part with a focusable compound never keeps the focus itself: after [`Focus::set`] with it, the
/// focus systems move the focus to that compound. A part with no focusable compound above it
/// behaves as any layer does.
///
/// ```ignore
/// // A custom widget that only reads keys while it has the focus.
/// fn read_my_keys(
///     mut keys: MessageReader<KeyboardInput>,
///     focus: Res<Focus>,
///     mut widgets: Query<&mut MyWidget, Without<WidgetDisabled>>,
/// ) -> Result {
///     let Some(widget) = focus.current() else { return Ok(()) };
///     let mut my_widget = widgets.get_mut(widget)?;
///     for key in keys.read().filter(|key| key.state == ButtonState::Pressed) {
///         my_widget.handle(&key.logical_key);
///     }
///     Ok(())
/// }
///
/// // Give the keys to a widget from your own code, such as a dialog that opens on a field.
/// fn open_dialog(mut focus: ResMut<Focus>, field: Single<Entity, With<NameField>>) {
///     focus.set(*field);
/// }
/// ```
#[derive(Resource, Reflect, MapEntities, Clone, Debug, Default, PartialEq, Eq)]
#[reflect(Resource, Default, MapEntities)]
pub struct Focus {
    #[entities]
    current: Option<Entity>,
}

impl Focus {
    /// The widget that has the keys, if any.
    #[must_use]
    pub fn current(&self) -> Option<Entity> {
        self.current
    }

    /// Gives the keys to `widget`. Nothing checks here that it is an enabled [`Focusable`]: if it
    /// is not, the focus systems ([`FocusSystems`]) clear it again when they next run, without
    /// sending any event. Run your system `.before(FocusSystems)` to have the change checked and
    /// announced in the same frame; otherwise that happens in the next frame.
    pub fn set(&mut self, widget: Entity) {
        self.current = Some(widget);
    }

    /// Takes the keys away from every widget.
    pub fn clear(&mut self) {
        self.current = None;
    }

    /// Moves the focus to the next widget of `order`, or the previous one when `backwards` is
    /// true, wrapping around at both ends. When no widget of `order` has the focus, it starts at
    /// the first (or, backwards, the last). An empty `order` leaves no focus.
    ///
    /// The library calls it for Tab with the enabled focusables in tab order; call it yourself
    /// to build other keys, such as arrow keys in a menu.
    ///
    /// ```ignore
    /// focus.move_through(&menu_items, key == Key::ArrowUp);
    /// ```
    pub fn move_through(&mut self, order: &[Entity], backwards: bool) {
        let length = order.len();
        let position = order
            .iter()
            .position(|widget| Some(*widget) == self.current);
        let next = match (position, backwards) {
            (None, false) => 0,
            (None, true) | (Some(0), true) => length.wrapping_sub(1),
            (Some(position), true) => position - 1,
            (Some(position), false) => (position + 1) % length,
        };
        self.current = order.get(next).copied();
    }
}

/// Marks a widget that can take the keys. Tab visits the widgets by `tab_order` (lowest first),
/// and widgets with the same `tab_order` in the order they were spawned. Tab is ignored while
/// Control, Alt, or Super is held, so Ctrl+Tab and similar stay free for your game.
///
/// Tab skips a widget that is hidden, and a press cannot focus it. A widget is hidden when it or
/// a parent (such as its terminal or scene) is set to `Visibility::Hidden`, unless a closer
/// `Visibility::Visible` overrides that, as in Bevy. This works in headless apps too.
///
/// It requires [`WidgetLook`] and `PickEmptyCells`, so the whole widget layer takes presses
/// and hovers, even over its empty cells. The widget should be its own layer (such as a `Panel`),
/// because a press on a layer is what gives it the focus.
///
/// ```ignore
/// // A custom slider widget that joins the Tab order.
/// #[derive(Component)]
/// #[require(Focusable)]
/// struct Slider { value: u8 }
///
/// commands.spawn((
///     Slider { value: 5 },
///     Focusable { tab_order: 2 },
///     Panel::new(CellRectangle::new(2, 6, 20, 1)),
///     ChildOf(terminal),
/// ));
/// ```
///
/// A press on a part of a compound focuses the compound, and parts are never in the tab order,
/// even when they carry `Focusable` (see [`Focus`] and [`PartOf`](crate::PartOf)):
///
/// ```ignore
/// // The drop-down is the focusable; its face button is a part, so a click on the face
/// // gives the keys to the drop-down.
/// let drop_down = commands.spawn((MyDropDown, Panel::new(list_area), ChildOf(terminal))).id();
/// commands.spawn((GridButton::new("Choose"), PartOf(drop_down), Panel::new(face), ChildOf(terminal)));
/// ```
///
/// After a savestate load, widgets with the same `tab_order` may visit in a different order than
/// before the save.
#[derive(Component, Reflect, Clone, Debug, Default, PartialEq, Eq)]
#[reflect(Component, Default)]
#[require(WidgetLook, PickEmptyCells)]
pub struct Focusable {
    /// Tab visits lower numbers first.
    pub tab_order: i32,
}

/// Marks a widget that ignores the pointer and the keys and is drawn grayed out. A disabled
/// [`Focusable`] is skipped by Tab, a press on it leaves the focus unchanged (it neither focuses
/// the widget nor clears the focus), and if it has the focus when you add this, the focus is
/// cleared.
///
/// It is not Bevy's `Disabled`, which hides an entity from every query. A widget with
/// `WidgetDisabled` stays visible and queryable: your own systems check for it.
///
/// ```ignore
/// // Gray out the "Continue" button until a save exists.
/// commands.entity(continue_button).insert(WidgetDisabled);
/// // ... and bring it back.
/// commands.entity(continue_button).remove::<WidgetDisabled>();
/// ```
#[derive(Component, Reflect, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[reflect(Component, Default)]
pub struct WidgetDisabled;

/// Sent to a widget when it gets the focus, once per change. It is triggered on the widget.
///
/// ```ignore
/// // A custom widget that restarts its caret blink when it is focused.
/// fn on_focus(gained: On<FocusGained>, mut fields: Query<&mut MyField>) -> Result {
///     fields.get_mut(gained.widget)?.restart_blink();
///     Ok(())
/// }
/// ```
#[derive(EntityEvent, Clone, Copy, Debug)]
pub struct FocusGained {
    /// The widget that now has the focus. This is the event's target.
    #[event_target]
    pub widget: Entity,
}

/// Sent to a widget when it loses the focus, once per change, before [`FocusGained`] goes to the
/// next widget. It is triggered on the widget, and only when the widget still exists, so it never
/// arrives for a despawned widget. A widget given Bevy's own `Disabled` component, which hides an
/// entity from queries, is treated like a despawned one: the focus clears and no `FocusLost` is
/// sent.
///
/// ```ignore
/// // A custom widget that stops editing when it loses the focus.
/// fn on_blur(lost: On<FocusLost>, mut fields: Query<&mut MyField>) -> Result {
///     fields.get_mut(lost.widget)?.finish_editing();
///     Ok(())
/// }
/// ```
#[derive(EntityEvent, Clone, Copy, Debug)]
pub struct FocusLost {
    /// The widget that no longer has the focus. This is the event's target.
    #[event_target]
    pub widget: Entity,
}

/// The focus systems in `Update`: Tab movement, clearing a focus that is no longer valid, and
/// sending [`FocusLost`] and [`FocusGained`]. Order your own systems against it so they see this
/// frame's focus, or so the library announces a focus they set in the same frame.
///
/// ```ignore
/// // Reads the keys after Tab has moved the focus this frame.
/// app.add_systems(Update, read_minimap_keys.after(FocusSystems));
/// // Sets the focus before the library checks and announces it, so FocusGained comes this frame.
/// app.add_systems(Update, open_name_dialog.before(FocusSystems));
/// ```
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FocusSystems;

/// Counts focusables as they are added.
#[derive(Resource, Default)]
struct FocusableCounter(u64);

/// The number a [`Focusable`] got when it was added, to break ties in `tab_order`.
// Not saved: after a savestate load the components are added in file order, so the order among
// equal `tab_order` values may differ from before the save. That is acceptable.
#[derive(Component)]
struct SpawnSequence(u64);

pub(super) fn add_focus_support(app: &mut App) {
    app.init_resource::<ButtonInput<KeyCode>>()
        .add_message::<KeyboardInput>()
        .init_resource::<Focus>()
        .init_resource::<FocusableCounter>()
        .register_type::<Focus>()
        .register_type::<Focusable>()
        .register_type::<WidgetDisabled>()
        .register_type::<WidgetLook>()
        .register_saved_resource::<Focus>()
        .register_saved_component::<Focusable>()
        .register_saved_component::<WidgetDisabled>()
        .add_observer(stamp_spawn_sequence)
        .add_observer(focus_on_press)
        .add_systems(
            Update,
            (move_focus_with_tab, clear_invalid_focus, announce_focus)
                .chain()
                .in_set(FocusSystems),
        );
}

fn stamp_spawn_sequence(
    add: On<Add<Focusable>>,
    mut counter: ResMut<FocusableCounter>,
    mut commands: Commands,
) {
    counter.0 += 1;
    commands.entity(add.entity).insert(SpawnSequence(counter.0));
}

/// Walks up from `entity` with the same rule as Bevy's visibility propagation, but without
/// needing its systems (headless apps never run them): `Hidden` hides, `Visible` shows whatever
/// the parents say, and `Inherited` or no `Visibility` asks the parent. The root counts as shown.
pub(crate) fn is_shown(
    entity: Entity,
    hierarchy: &Query<(Option<&Visibility>, Option<&ChildOf>)>,
) -> bool {
    let mut current = entity;
    while let Ok((visibility, parent)) = hierarchy.get(current) {
        match visibility {
            Some(Visibility::Hidden) => return false,
            Some(Visibility::Visible) => return true,
            Some(Visibility::Inherited) | None => {}
        }
        match parent {
            Some(parent) => current = parent.parent(),
            None => return true,
        }
    }
    true
}

/// How many `PartOf` links a press walks up before it gives up, which only a cycle can reach.
const MAXIMUM_PART_DEPTH: usize = 32;

/// The entity a press on `layer` gives the focus to: the nearest [`Focusable`] compound above it
/// along [`PartOf`], or `layer` itself when it is no part or has no focusable compound.
fn press_target(
    layer: Entity,
    part_ofs: &Query<&PartOf>,
    focusables: &Query<Has<WidgetDisabled>, With<Focusable>>,
) -> Entity {
    let mut current = layer;
    for _ in 0..MAXIMUM_PART_DEPTH {
        let Ok(part_of) = part_ofs.get(current) else {
            break;
        };
        current = part_of.compound();
        if focusables.contains(current) {
            return current;
        }
    }
    layer
}

fn focus_on_press(
    press: On<CellPressed>,
    widgets: Query<Has<WidgetDisabled>, With<Focusable>>,
    part_ofs: Query<&PartOf>,
    hierarchy: Query<(Option<&Visibility>, Option<&ChildOf>)>,
    mut focus: ResMut<Focus>,
) {
    let target = press_target(press.layer, &part_ofs, &widgets);
    let wanted = match widgets.get(target) {
        // A disabled or hidden widget ignores the press, so the focus stays where it is.
        Ok(true) => return,
        Ok(false) if !is_shown(target, &hierarchy) => return,
        Ok(false) => Some(target),
        // Not a focusable: a press elsewhere takes the focus away.
        Err(_) => None,
    };
    // Comparing first keeps the change tick quiet when nothing changes.
    if focus.current() == wanted {
        return;
    }
    match wanted {
        Some(widget) => focus.set(widget),
        None => focus.clear(),
    }
}

/// Which focusables Tab visits: the enabled ones that are not a part of a compound.
type TabStops = (Without<WidgetDisabled>, Without<PartOf>);

fn move_focus_with_tab(
    mut keys: MessageReader<KeyboardInput>,
    held: Res<ButtonInput<KeyCode>>,
    widgets: Query<(Entity, &Focusable, &SpawnSequence), TabStops>,
    hierarchy: Query<(Option<&Visibility>, Option<&ChildOf>)>,
    mut focus: ResMut<Focus>,
) {
    for key in keys.read() {
        if key.state != ButtonState::Pressed || key.logical_key != Key::Tab {
            continue;
        }
        // Ctrl, Alt, or Super plus Tab belongs to the game or the OS.
        if held.any_pressed([
            KeyCode::ControlLeft,
            KeyCode::ControlRight,
            KeyCode::AltLeft,
            KeyCode::AltRight,
            KeyCode::SuperLeft,
            KeyCode::SuperRight,
        ]) {
            continue;
        }
        let mut sorted: Vec<_> = widgets
            .iter()
            .filter(|(widget, _, _)| is_shown(*widget, &hierarchy))
            .map(|(widget, focusable, sequence)| (focusable.tab_order, sequence.0, widget))
            .collect();
        sorted.sort_unstable();
        let order: Vec<Entity> = sorted.into_iter().map(|(_, _, widget)| widget).collect();
        let backwards = held.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
        let mut moved = focus.clone();
        moved.move_through(&order, backwards);
        if moved != *focus {
            *focus = moved;
        }
    }
}

/// Keeps the focus on something that can have it: a part hands its focus to the nearest focusable
/// compound above it (a part with none is left as it is, like any layer), and a gone, disabled, or
/// hidden widget loses it.
fn clear_invalid_focus(
    focusables: Query<Has<WidgetDisabled>, With<Focusable>>,
    hierarchy: Query<(Option<&Visibility>, Option<&ChildOf>)>,
    part_ofs: Query<&PartOf>,
    mut focus: ResMut<Focus>,
) {
    // No focus is the normal case.
    let Some(focused) = focus.current() else {
        return;
    };
    let widget = press_target(focused, &part_ofs, &focusables);
    // `press_target` gives the part itself back when no focusable compound lies above it.
    if widget != focused {
        focus.set(widget);
    }
    // An error means the entity is gone or is no longer focusable; otherwise it must be enabled
    // and shown.
    let usable = matches!(focusables.get(widget), Ok(false)) && is_shown(widget, &hierarchy);
    if !usable {
        focus.clear();
    }
}

fn announce_focus(
    focus: Res<Focus>,
    existing: Query<()>,
    mut previous: Local<Option<Entity>>,
    mut commands: Commands,
) {
    if focus.current() == *previous {
        return;
    }
    if let Some(widget) = *previous
        && existing.contains(widget)
    {
        commands.trigger(FocusLost { widget });
    }
    if let Some(widget) = focus.current() {
        commands.trigger(FocusGained { widget });
    }
    *previous = focus.current();
}

#[cfg(test)]
mod tests {
    use asciibevy::prelude::HeadlessTerminalPlugin;
    use bevy::picking::pointer::{PointerButton, PointerId};

    use super::*;

    #[derive(Resource, Default)]
    struct FocusLog {
        gained: Vec<Entity>,
        lost: Vec<Entity>,
    }

    fn focus_app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, HeadlessTerminalPlugin));
        add_focus_support(&mut app);
        app.init_resource::<FocusLog>()
            .add_observer(|gained: On<FocusGained>, mut log: ResMut<FocusLog>| {
                log.gained.push(gained.widget);
            })
            .add_observer(|lost: On<FocusLost>, mut log: ResMut<FocusLog>| {
                log.lost.push(lost.widget);
            });
        app.update();
        app
    }

    fn spawn_focusable(app: &mut App, tab_order: i32) -> Entity {
        app.world_mut().spawn(Focusable { tab_order }).id()
    }

    fn press_key(app: &mut App, key_code: KeyCode, logical_key: Key) {
        app.world_mut().write_message(KeyboardInput {
            key_code,
            logical_key,
            state: ButtonState::Pressed,
            text: None,
            repeat: false,
            window: Entity::PLACEHOLDER,
        });
        app.update();
    }

    fn press_tab(app: &mut App) {
        press_key(app, KeyCode::Tab, Key::Tab);
    }

    fn hold_shift(app: &mut App) {
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::ShiftLeft);
    }

    fn press_cell_on(app: &mut App, layer: Entity) {
        app.world_mut().trigger(CellPressed {
            layer,
            cell: IVec2::ZERO,
            pointer: PointerId::Mouse,
            button: PointerButton::Primary,
        });
        app.update();
    }

    fn current(app: &App) -> Option<Entity> {
        app.world().resource::<Focus>().current()
    }

    fn entities(count: usize) -> Vec<Entity> {
        let mut world = World::new();
        (0..count).map(|_| world.spawn_empty().id()).collect()
    }

    #[test]
    fn a_press_on_a_part_focuses_the_compound_in_the_same_frame() {
        let mut app = focus_app();
        let compound = spawn_focusable(&mut app, 0);
        let part = app
            .world_mut()
            .spawn((Focusable::default(), PartOf(compound)))
            .id();
        press_cell_on(&mut app, part);
        assert_eq!(current(&app), Some(compound));
        assert_eq!(app.world().resource::<FocusLog>().gained, [compound]);
    }

    #[test]
    fn a_press_on_a_nested_part_focuses_the_nearest_focusable_compound() {
        let mut app = focus_app();
        let outer = spawn_focusable(&mut app, 0);
        let middle = app.world_mut().spawn(PartOf(outer)).id();
        let inner = app.world_mut().spawn(PartOf(middle)).id();
        press_cell_on(&mut app, inner);
        assert_eq!(current(&app), Some(outer));
    }

    #[test]
    fn setting_the_focus_on_a_part_moves_it_to_the_compound() {
        let mut app = focus_app();
        let compound = spawn_focusable(&mut app, 0);
        let part = app
            .world_mut()
            .spawn((Focusable::default(), PartOf(compound)))
            .id();
        app.world_mut().resource_mut::<Focus>().set(part);
        app.update();
        assert_eq!(current(&app), Some(compound));
    }

    #[test]
    fn a_focusable_part_without_a_focusable_compound_keeps_the_focus() {
        let mut app = focus_app();
        let plain = app.world_mut().spawn_empty().id();
        let part = app
            .world_mut()
            .spawn((Focusable::default(), PartOf(plain)))
            .id();
        press_cell_on(&mut app, part);
        app.update();
        assert_eq!(current(&app), Some(part));
        assert_eq!(app.world().resource::<FocusLog>().gained, [part]);
        assert!(app.world().resource::<FocusLog>().lost.is_empty());
    }

    #[test]
    fn a_press_on_a_part_of_a_disabled_compound_changes_nothing() {
        let mut app = focus_app();
        let other = spawn_focusable(&mut app, 0);
        let compound = app
            .world_mut()
            .spawn((Focusable::default(), WidgetDisabled))
            .id();
        let part = app.world_mut().spawn(PartOf(compound)).id();
        app.world_mut().resource_mut::<Focus>().set(other);
        app.update();
        press_cell_on(&mut app, part);
        assert_eq!(current(&app), Some(other));
    }

    #[test]
    fn tab_skips_a_focusable_part() {
        let mut app = focus_app();
        let compound = spawn_focusable(&mut app, 0);
        let _part = app
            .world_mut()
            .spawn((Focusable::default(), PartOf(compound)))
            .id();
        let last = spawn_focusable(&mut app, 0);
        let mut visited = Vec::new();
        for _ in 0..3 {
            press_tab(&mut app);
            visited.push(current(&app));
        }
        assert_eq!(visited, [Some(compound), Some(last), Some(compound)]);
    }

    #[test]
    fn pressing_a_part_of_the_focused_compound_sends_no_focus_events() {
        let mut app = focus_app();
        let compound = spawn_focusable(&mut app, 0);
        let part = app.world_mut().spawn(PartOf(compound)).id();
        app.world_mut().resource_mut::<Focus>().set(compound);
        app.update();
        press_cell_on(&mut app, part);
        let log = app.world().resource::<FocusLog>();
        assert_eq!(log.gained, [compound]);
        assert!(log.lost.is_empty());
    }

    #[test]
    fn moving_through_an_empty_order_leaves_no_focus() {
        for backwards in [false, true] {
            let mut focus = Focus::default();
            focus.move_through(&[], backwards);
            assert_eq!(focus.current(), None);
        }
    }

    #[test]
    fn moving_with_no_focus_starts_at_the_first_or_the_last() {
        let order = entities(3);
        let mut forward = Focus::default();
        forward.move_through(&order, false);
        assert_eq!(forward.current(), Some(order[0]));
        let mut backward = Focus::default();
        backward.move_through(&order, true);
        assert_eq!(backward.current(), Some(order[2]));
    }

    #[test]
    fn moving_wraps_at_both_ends() {
        let order = entities(3);
        let mut focus = Focus::default();
        focus.set(order[2]);
        focus.move_through(&order, false);
        assert_eq!(focus.current(), Some(order[0]));
        focus.move_through(&order, true);
        assert_eq!(focus.current(), Some(order[2]));
        focus.move_through(&order, true);
        assert_eq!(focus.current(), Some(order[1]));
    }

    #[test]
    fn tab_visits_by_tab_order_and_ties_by_spawn_order() {
        let mut app = focus_app();
        let late = spawn_focusable(&mut app, 5);
        let first_tie = spawn_focusable(&mut app, 1);
        let second_tie = spawn_focusable(&mut app, 1);
        let early = spawn_focusable(&mut app, -3);
        let mut visited = Vec::new();
        for _ in 0..5 {
            press_tab(&mut app);
            visited.push(current(&app));
        }
        assert_eq!(
            visited,
            [early, first_tie, second_tie, late, early].map(Some)
        );
    }

    #[test]
    fn shift_tab_goes_backwards_from_the_last() {
        let mut app = focus_app();
        let first = spawn_focusable(&mut app, 0);
        let second = spawn_focusable(&mut app, 1);
        hold_shift(&mut app);
        press_tab(&mut app);
        assert_eq!(current(&app), Some(second));
        press_tab(&mut app);
        assert_eq!(current(&app), Some(first));
        press_tab(&mut app);
        assert_eq!(current(&app), Some(second));
    }

    #[test]
    fn tab_with_no_focusables_leaves_the_focus_empty() {
        let mut app = focus_app();
        press_tab(&mut app);
        assert_eq!(current(&app), None);
    }

    #[test]
    fn other_keys_do_not_move_the_focus() {
        let mut app = focus_app();
        spawn_focusable(&mut app, 0);
        press_key(&mut app, KeyCode::Enter, Key::Enter);
        assert_eq!(current(&app), None);
    }

    #[test]
    fn a_press_focuses_an_enabled_focusable() {
        let mut app = focus_app();
        spawn_focusable(&mut app, 0);
        let second = spawn_focusable(&mut app, 1);
        press_cell_on(&mut app, second);
        assert_eq!(current(&app), Some(second));
    }

    #[test]
    fn a_press_on_another_layer_clears_the_focus() {
        let mut app = focus_app();
        let widget = spawn_focusable(&mut app, 0);
        let plain_layer = app.world_mut().spawn_empty().id();
        press_cell_on(&mut app, widget);
        press_cell_on(&mut app, plain_layer);
        assert_eq!(current(&app), None);
    }

    #[test]
    fn disabled_widgets_are_skipped_by_tab_and_by_press() {
        let mut app = focus_app();
        let first = spawn_focusable(&mut app, 0);
        let disabled = app
            .world_mut()
            .spawn((Focusable { tab_order: 1 }, WidgetDisabled))
            .id();
        let last = spawn_focusable(&mut app, 2);
        press_tab(&mut app);
        press_tab(&mut app);
        assert_eq!(current(&app), Some(last));
        press_cell_on(&mut app, disabled);
        assert_eq!(current(&app), Some(last));
        press_cell_on(&mut app, first);
        assert_eq!(current(&app), Some(first));
    }

    // MinimalPlugins has no visibility propagation, so the focus code reads `Visibility` and
    // `ChildOf` itself.
    #[test]
    fn hidden_widget_is_skipped_by_tab() {
        let mut app = focus_app();
        app.world_mut()
            .spawn((Focusable::default(), Visibility::Hidden));
        press_tab(&mut app);
        assert_eq!(current(&app), None);
    }

    #[test]
    fn widget_under_a_hidden_parent_is_skipped_by_tab() {
        let mut app = focus_app();
        let parent = app.world_mut().spawn(Visibility::Hidden).id();
        let child = app.world_mut().spawn(ChildOf(parent)).id();
        app.world_mut()
            .spawn((Focusable::default(), Visibility::Inherited, ChildOf(child)));
        press_tab(&mut app);
        assert_eq!(current(&app), None);
    }

    #[test]
    fn visible_widget_under_a_hidden_parent_is_still_shown() {
        let mut app = focus_app();
        let parent = app.world_mut().spawn(Visibility::Hidden).id();
        let widget = app
            .world_mut()
            .spawn((Focusable::default(), Visibility::Visible, ChildOf(parent)))
            .id();
        press_tab(&mut app);
        assert_eq!(current(&app), Some(widget));
    }

    #[test]
    fn widget_with_default_visibility_is_tabbed() {
        let mut app = focus_app();
        let widget = app
            .world_mut()
            .spawn((Focusable::default(), Visibility::default()))
            .id();
        press_tab(&mut app);
        assert_eq!(current(&app), Some(widget));
    }

    #[test]
    fn focus_clears_when_the_widget_becomes_hidden() {
        let mut app = focus_app();
        let widget = spawn_focusable(&mut app, 0);
        press_cell_on(&mut app, widget);
        assert_eq!(current(&app), Some(widget));
        app.world_mut()
            .entity_mut(widget)
            .insert(Visibility::Hidden);
        app.update();
        assert_eq!(current(&app), None);
        let log = app.world().resource::<FocusLog>();
        assert_eq!(log.lost, [widget]);
    }

    #[test]
    fn a_press_on_a_hidden_widget_is_ignored() {
        let mut app = focus_app();
        let visible = spawn_focusable(&mut app, 0);
        let hidden = app
            .world_mut()
            .spawn((Focusable::default(), Visibility::Hidden))
            .id();
        press_cell_on(&mut app, visible);
        press_cell_on(&mut app, hidden);
        assert_eq!(current(&app), Some(visible));
    }

    #[test]
    fn a_press_on_a_disabled_widget_keeps_an_empty_focus_empty() {
        let mut app = focus_app();
        let disabled = app
            .world_mut()
            .spawn((Focusable::default(), WidgetDisabled))
            .id();
        press_cell_on(&mut app, disabled);
        assert_eq!(current(&app), None);
    }

    #[test]
    fn control_alt_or_super_with_tab_leaves_the_focus() {
        for modifier in [KeyCode::ControlLeft, KeyCode::AltRight, KeyCode::SuperLeft] {
            let mut app = focus_app();
            spawn_focusable(&mut app, 0);
            app.world_mut()
                .resource_mut::<ButtonInput<KeyCode>>()
                .press(modifier);
            press_tab(&mut app);
            assert_eq!(current(&app), None, "{modifier:?} plus Tab moved the focus");
        }
    }

    #[test]
    fn focus_clears_when_the_widget_becomes_disabled() {
        let mut app = focus_app();
        let widget = spawn_focusable(&mut app, 0);
        press_cell_on(&mut app, widget);
        app.world_mut().entity_mut(widget).insert(WidgetDisabled);
        app.update();
        assert_eq!(current(&app), None);
        let log = app.world().resource::<FocusLog>();
        assert_eq!(log.lost, [widget]);
    }

    #[test]
    fn focus_clears_when_the_widget_loses_focusable() {
        let mut app = focus_app();
        let widget = spawn_focusable(&mut app, 0);
        press_cell_on(&mut app, widget);
        app.world_mut().entity_mut(widget).remove::<Focusable>();
        app.update();
        assert_eq!(current(&app), None);
        let log = app.world().resource::<FocusLog>();
        assert_eq!(log.lost, [widget]);
    }

    #[test]
    fn focus_clears_without_a_lost_event_when_the_widget_is_despawned() {
        let mut app = focus_app();
        let widget = spawn_focusable(&mut app, 0);
        press_cell_on(&mut app, widget);
        app.world_mut().despawn(widget);
        app.update();
        assert_eq!(current(&app), None);
        let log = app.world().resource::<FocusLog>();
        assert!(log.lost.is_empty());
    }

    #[cfg(feature = "save_state")]
    #[test]
    fn the_focus_is_saved_and_remapped_on_load() {
        use asciibevy::save_state::{SaveStatePlugin, Saved, load_from_string, save_to_string};

        let mut app = App::new();
        app.add_plugins(SaveStatePlugin);
        add_focus_support(&mut app);
        let world = app.world_mut();
        let widget = world.spawn((Saved, Focusable { tab_order: 7 })).id();
        world.resource_mut::<Focus>().set(widget);
        let text = save_to_string(world).expect("the world saves");
        load_from_string(world, &text).expect("the save loads");
        let loaded = world
            .resource::<Focus>()
            .current()
            .expect("the focus is saved");
        assert_ne!(loaded, widget, "the focus was not remapped");
        assert_eq!(
            world.get::<Focusable>(loaded),
            Some(&Focusable { tab_order: 7 })
        );
    }

    #[test]
    fn each_change_sends_one_lost_and_one_gained_and_quiet_frames_send_none() {
        let mut app = focus_app();
        let first = spawn_focusable(&mut app, 0);
        let second = spawn_focusable(&mut app, 1);
        press_tab(&mut app);
        app.update();
        app.update();
        {
            let log = app.world().resource::<FocusLog>();
            assert_eq!(log.gained, [first]);
            assert!(log.lost.is_empty());
        }
        press_tab(&mut app);
        app.update();
        let log = app.world().resource::<FocusLog>();
        assert_eq!(log.gained, [first, second]);
        assert_eq!(log.lost, [first]);
    }
}
