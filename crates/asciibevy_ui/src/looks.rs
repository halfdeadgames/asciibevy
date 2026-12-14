//! How a widget looks, as one value that widgets read when they draw.

use asciibevy::{CellPaint, CellPressed, CellReleased, HoveredCell};
use bevy::{
    ecs::reflect::{ReflectComponent, ReflectResource},
    picking::pointer::{PointerButton, PointerId},
    prelude::*,
};

use crate::{
    focus::{Focus, FocusSystems, Focusable, WidgetDisabled},
    motion::WidgetMotion,
    parts::PartOf,
};

/// The five looks of a widget. The library computes it for every [`Focusable`](crate::Focusable)
/// from the pointer, the focus, and [`WidgetDisabled`](crate::WidgetDisabled), and your widget
/// only reads it when it draws.
///
/// When several things are true at once, the first of these wins: [`Disabled`](Self::Disabled),
/// then [`Pressed`](Self::Pressed), then [`Hovered`](Self::Hovered), then
/// [`Focused`](Self::Focused), then [`Normal`](Self::Normal).
///
/// It is computed in [`WidgetLookSystems`]; draw `.after(WidgetLookSystems)` to show a new look
/// in the same frame. A press and release within one frame never shows `Pressed`.
///
/// When [`Focusable`](crate::Focusable) is removed from an entity, its look goes back to
/// [`Normal`](Self::Normal) and stays there.
///
/// ```ignore
/// fn draw_my_widget(mut widgets: Query<(&WidgetLook, GridWriter), Changed<WidgetLook>>) {
///     for (look, mut grid) in &mut widgets {
///         let background = match look {
///             WidgetLook::Disabled => Color::srgb(0.08, 0.08, 0.1),
///             WidgetLook::Pressed => Color::srgb(0.8, 0.8, 0.9),
///             _ => Color::srgb(0.1, 0.1, 0.16),
///         };
///         // Fill the grid with `background` and write the widget's text.
///     }
/// }
/// ```
#[derive(Component, Reflect, Default, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[reflect(Component, Default)]
pub enum WidgetLook {
    /// Nothing special is going on.
    #[default]
    Normal,
    /// The pointer is over the widget.
    Hovered,
    /// A pointer button is down on the widget.
    Pressed,
    /// The widget has the keys.
    Focused,
    /// The widget carries [`WidgetDisabled`](crate::WidgetDisabled).
    Disabled,
}

/// Present while any pointer button is down on the widget. The library adds it when a press lands
/// on a [`Focusable`](crate::Focusable) and removes it when the last press ends, even if the
/// pointer has moved off the widget by then. It is input state, so savestates do not keep it. A press and
/// release within one frame adds and removes it before any `Update` system sees it.
///
/// Most widgets read [`WidgetLook`] instead; this marker is for a widget that needs to know about
/// the press itself, such as a slider that follows the pointer while it is held.
#[derive(Component, Reflect, Default, Clone, Copy, Debug, PartialEq, Eq)]
#[reflect(Component, Default)]
pub struct PointerHeld;

/// The colors every widget of the library uses for its looks, one [`CellPaint`] for each
/// [`WidgetLook`] and one for the text caret. Replace the resource to restyle all widgets, and read
/// it from your own widgets to match them. It is setup rather than game state, so savestates do
/// not keep it. Build one with `..default()`, so a field added later does not break your code:
///
/// ```ignore
/// app.insert_resource(WidgetTheme {
///     focused: CellPaint::new(Color::WHITE, Color::srgb(0.1, 0.3, 0.6)),
///     motion: WidgetMotion::spring(3.0, 0.6),
///     ..default()
/// });
///
/// fn draw_my_widget(
///     theme: Res<WidgetTheme>,
///     mut widgets: Query<(&WidgetLook, GridWriter), Changed<WidgetLook>>,
/// ) {
///     for (look, mut grid) in &mut widgets {
///         let paint = theme.paint(*look);
///         // Fill the grid with `paint` and write the widget's text.
///     }
/// }
/// ```
#[derive(Resource, Reflect, Clone, Debug)]
#[reflect(Resource, Default)]
pub struct WidgetTheme {
    /// The paint for [`WidgetLook::Normal`].
    pub normal: CellPaint,
    /// The paint for [`WidgetLook::Hovered`].
    pub hovered: CellPaint,
    /// The paint for [`WidgetLook::Pressed`].
    pub pressed: CellPaint,
    /// The paint for [`WidgetLook::Focused`].
    pub focused: CellPaint,
    /// The paint for [`WidgetLook::Disabled`].
    pub disabled: CellPaint,
    /// The paint for the text caret.
    pub caret: CellPaint,
    /// How widgets glide when the keys, the wheel, a click, or a setter moves something (a
    /// scrollbar thumb, a slider handle). A widget's skin can override it (`with_motion`).
    pub motion: WidgetMotion,
}

impl WidgetTheme {
    /// The paint to use for `look`.
    #[must_use]
    pub fn paint(&self, look: WidgetLook) -> CellPaint {
        match look {
            WidgetLook::Normal => self.normal,
            WidgetLook::Hovered => self.hovered,
            WidgetLook::Pressed => self.pressed,
            WidgetLook::Focused => self.focused,
            WidgetLook::Disabled => self.disabled,
        }
    }

    /// The motion in force for a widget: `skin_motion` when its skin sets one, else this theme's.
    ///
    /// ```ignore
    /// let motion = theme.motion_or(skin.motion());
    /// ```
    #[must_use]
    pub fn motion_or(&self, skin_motion: Option<WidgetMotion>) -> WidgetMotion {
        skin_motion.unwrap_or(self.motion)
    }
}

impl Default for WidgetTheme {
    fn default() -> Self {
        Self {
            normal: CellPaint::new(Color::srgb(0.85, 0.85, 0.9), Color::srgb(0.1, 0.1, 0.16)),
            hovered: CellPaint::new(Color::WHITE, Color::srgb(0.2, 0.22, 0.34)),
            pressed: CellPaint::new(Color::BLACK, Color::srgb(0.8, 0.8, 0.9)),
            focused: CellPaint::new(Color::WHITE, Color::srgb(0.12, 0.2, 0.45)),
            disabled: CellPaint::new(Color::srgb(0.4, 0.4, 0.4), Color::srgb(0.08, 0.08, 0.1)),
            caret: CellPaint::foreground(Color::srgb(1.0, 0.85, 0.3)),
            motion: WidgetMotion::default(),
        }
    }
}

/// Sent to a widget when its value changes by user input, such as a click on a checkbox or a key
/// typed into a text field. It is not sent when your code sets the value. It is triggered on the
/// widget.
///
/// ```ignore
/// // React to any checkbox the player toggles.
/// app.add_observer(|changed: On<ValueChanged<bool>>, names: Query<&Name>| {
///     // `changed.widget` is the checkbox and `changed.value` is its new state.
/// });
/// ```
///
/// # Parts of a compound
///
/// The event bubbles from a part to its compound along [`PartOf`](crate::PartOf), automatically.
/// A widget without `PartOf` sends it once, to itself, exactly as above. For a compound:
///
/// - An observer on the compound hears every part's event, and `original_event_target()` names
///   the part. At each hop Bevy sets `widget` to the entity being visited, so at the compound
///   `widget` is the compound.
/// - A global observer runs once per hop, so it sees one user change of a part twice: at the part
///   and at the compound. A global observer that acts on every event starts with this line:
///   `if !changed.is_original() { return; }` ([`PropagatedEventExt`](crate::PropagatedEventExt)).
///   A global observer that checks a marker on `changed.widget` (such as a `Query<&MyField>`
///   `get`) already ignores the compound hop.
/// - A one-control compound (a drop-down) calls `changed.propagate(false)` in an observer on the
///   compound, then triggers its own event. Global observers still saw the part's event once, at
///   the part hop, before the compound could stop it.
///
/// ```ignore
/// // A global observer that acts on every change once, whatever the widget is made of.
/// app.add_observer(|changed: On<ValueChanged<f32>>| {
///     if !changed.is_original() {
///         return;
///     }
///     // Act on `changed.value`.
/// });
/// ```
#[derive(EntityEvent, Clone, Debug)]
#[entity_event(propagate = &'static PartOf, auto_propagate)]
pub struct ValueChanged<T: Send + Sync + 'static> {
    /// The widget whose value changed. This is the event's target at the hop being run: the part
    /// first, then each compound above it.
    #[event_target]
    pub widget: Entity,
    /// The new value.
    pub value: T,
}

/// The system in `Update` that computes every [`WidgetLook`]. It runs after
/// [`FocusSystems`](crate::FocusSystems), so ordering after this set also sees this frame's focus.
/// Draw your widgets `.after(WidgetLookSystems)` so a new look shows in the same frame.
///
/// ```ignore
/// app.add_systems(Update, draw_minimap.after(WidgetLookSystems));
/// ```
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WidgetLookSystems;

/// What the look of a [`Focusable`] is computed from.
type LookInputs = (
    Entity,
    &'static mut WidgetLook,
    Option<&'static HoveredCell>,
    Has<WidgetDisabled>,
    Has<PointerHeld>,
);

pub(super) fn add_looks_support(app: &mut App) {
    app.init_resource::<WidgetTheme>()
        .register_type::<PointerHeld>()
        .register_type::<WidgetTheme>()
        .register_type::<WidgetMotion>()
        .add_observer(hold_on_press)
        .add_observer(release_hold)
        .add_observer(reset_look_on_focusable_removed)
        .configure_sets(Update, WidgetLookSystems.after(FocusSystems))
        .add_systems(Update, update_looks.in_set(WidgetLookSystems));
}

/// The pointer buttons that are down on a widget, so [`PointerHeld`] stays until the last one
/// comes up. Private: widgets read [`PointerHeld`].
#[derive(Component, Default)]
struct HeldPresses(Vec<(PointerId, PointerButton)>);

fn hold_on_press(
    press: On<CellPressed>,
    mut widgets: Query<Option<&mut HeldPresses>, With<Focusable>>,
    mut commands: Commands,
) {
    // Most layers are not widgets, so most presses end here.
    let Ok(held_presses) = widgets.get_mut(press.layer) else {
        return;
    };
    let pair = (press.pointer, press.button);
    match held_presses {
        Some(mut held_presses) => {
            if !held_presses.0.contains(&pair) {
                held_presses.0.push(pair);
            }
        }
        None => {
            commands.entity(press.layer).insert(HeldPresses(vec![pair]));
        }
    }
    commands.entity(press.layer).insert(PointerHeld);
}

fn release_hold(
    release: On<CellReleased>,
    mut widgets: Query<&mut HeldPresses>,
    mut commands: Commands,
) {
    // A layer without held presses has nothing to release, such as a plain layer or a widget that
    // lost its `Focusable`.
    let Ok(mut held_presses) = widgets.get_mut(release.layer) else {
        return;
    };
    let pair = (release.pointer, release.button);
    held_presses.0.retain(|held| *held != pair);
    if held_presses.0.is_empty() {
        commands
            .entity(release.layer)
            .try_remove::<(PointerHeld, HeldPresses)>();
    }
}

/// A widget that stops being a [`Focusable`] goes back to a plain look with no held press.
fn reset_look_on_focusable_removed(remove: On<Remove<Focusable>>, mut commands: Commands) {
    // The entity may be despawning, so every command is a `try_` one.
    commands
        .entity(remove.entity)
        .try_insert(WidgetLook::Normal)
        .try_remove::<(PointerHeld, HeldPresses)>();
}

/// The look for one widget; the first true condition wins.
fn choose_look(disabled: bool, held: bool, hovered: bool, focused: bool) -> WidgetLook {
    if disabled {
        WidgetLook::Disabled
    } else if held {
        WidgetLook::Pressed
    } else if hovered {
        WidgetLook::Hovered
    } else if focused {
        WidgetLook::Focused
    } else {
        WidgetLook::Normal
    }
}

fn update_looks(focus: Res<Focus>, mut widgets: Query<LookInputs, With<Focusable>>) {
    for (widget, mut look, hovered_cell, disabled, held) in &mut widgets {
        let hovered = hovered_cell.is_some_and(|hovered| hovered.cell().is_some());
        let focused = focus.current() == Some(widget);
        look.set_if_neq(choose_look(disabled, held, hovered, focused));
    }
}

#[cfg(test)]
mod tests {
    use asciibevy::prelude::HeadlessTerminalPlugin;
    use bevy::picking::pointer::{PointerButton, PointerId};

    use super::*;
    use crate::focus::add_focus_support;

    #[derive(Resource, Default)]
    struct ChangeLog {
        flags: Vec<(Entity, bool)>,
        texts: Vec<(Entity, String)>,
    }

    fn looks_app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, HeadlessTerminalPlugin));
        add_focus_support(&mut app);
        add_looks_support(&mut app);
        app.init_resource::<ChangeLog>()
            .add_observer(
                |changed: On<ValueChanged<bool>>, mut log: ResMut<ChangeLog>| {
                    log.flags.push((changed.widget, changed.value));
                },
            )
            .add_observer(
                |changed: On<ValueChanged<String>>, mut log: ResMut<ChangeLog>| {
                    log.texts.push((changed.widget, changed.value.clone()));
                },
            );
        app.update();
        app
    }

    fn spawn_widget(app: &mut App) -> Entity {
        app.world_mut().spawn(Focusable::default()).id()
    }

    fn look_of(app: &App, widget: Entity) -> WidgetLook {
        *app.world()
            .get::<WidgetLook>(widget)
            .expect("the widget has a look")
    }

    fn is_held(app: &App, widget: Entity) -> bool {
        app.world().get::<PointerHeld>(widget).is_some()
    }

    fn press(app: &mut App, layer: Entity) {
        app.world_mut().trigger(CellPressed {
            layer,
            cell: IVec2::ZERO,
            pointer: PointerId::Mouse,
            button: PointerButton::Primary,
        });
        app.update();
    }

    fn release(app: &mut App, layer: Entity) {
        release_button(app, layer, PointerId::Mouse, PointerButton::Primary);
    }

    fn press_button(app: &mut App, layer: Entity, pointer: PointerId, button: PointerButton) {
        app.world_mut().trigger(CellPressed {
            layer,
            cell: IVec2::ZERO,
            pointer,
            button,
        });
        app.update();
    }

    fn release_button(app: &mut App, layer: Entity, pointer: PointerId, button: PointerButton) {
        app.world_mut().trigger(CellReleased {
            layer,
            cell: IVec2::ZERO,
            pointer,
            button,
        });
        app.update();
    }

    #[test]
    fn two_buttons_down_keep_the_hold_until_both_are_released() {
        let mut app = looks_app();
        let widget = spawn_widget(&mut app);
        press_button(&mut app, widget, PointerId::Mouse, PointerButton::Primary);
        press_button(&mut app, widget, PointerId::Mouse, PointerButton::Secondary);
        release_button(&mut app, widget, PointerId::Mouse, PointerButton::Primary);
        assert!(is_held(&app, widget));
        assert_eq!(look_of(&app, widget), WidgetLook::Pressed);
        release_button(&mut app, widget, PointerId::Mouse, PointerButton::Secondary);
        assert!(!is_held(&app, widget));
        assert_ne!(look_of(&app, widget), WidgetLook::Pressed);
    }

    #[test]
    fn two_presses_queued_in_one_frame_both_count() {
        // The engine triggers cell events through commands, so both presses can arrive in one
        // batch, before the first one's held-press record has been applied.
        let mut app = looks_app();
        let widget = spawn_widget(&mut app);
        let world = app.world_mut();
        let mut commands = world.commands();
        for button in [PointerButton::Primary, PointerButton::Secondary] {
            commands.trigger(CellPressed {
                layer: widget,
                cell: IVec2::ZERO,
                pointer: PointerId::Mouse,
                button,
            });
        }
        world.flush();
        app.update();
        release_button(&mut app, widget, PointerId::Mouse, PointerButton::Primary);
        assert!(is_held(&app, widget), "the second press was lost");
        release_button(&mut app, widget, PointerId::Mouse, PointerButton::Secondary);
        assert!(!is_held(&app, widget));
    }

    #[test]
    fn two_pointers_down_keep_the_hold_until_both_are_released() {
        let mut app = looks_app();
        let widget = spawn_widget(&mut app);
        press_button(&mut app, widget, PointerId::Mouse, PointerButton::Primary);
        press_button(
            &mut app,
            widget,
            PointerId::Touch(1),
            PointerButton::Primary,
        );
        release_button(&mut app, widget, PointerId::Mouse, PointerButton::Primary);
        assert!(is_held(&app, widget));
        release_button(
            &mut app,
            widget,
            PointerId::Touch(1),
            PointerButton::Primary,
        );
        assert!(!is_held(&app, widget));
    }

    #[test]
    fn the_same_press_twice_needs_only_one_release() {
        let mut app = looks_app();
        let widget = spawn_widget(&mut app);
        press(&mut app, widget);
        press(&mut app, widget);
        release(&mut app, widget);
        assert!(!is_held(&app, widget));
    }

    #[test]
    fn removing_focusable_while_pressed_resets_the_look_and_the_hold() {
        let mut app = looks_app();
        let widget = spawn_widget(&mut app);
        press(&mut app, widget);
        assert_eq!(look_of(&app, widget), WidgetLook::Pressed);
        app.world_mut().entity_mut(widget).remove::<Focusable>();
        release(&mut app, widget);
        assert_eq!(look_of(&app, widget), WidgetLook::Normal);
        assert!(!is_held(&app, widget));
    }

    #[test]
    fn removing_focusable_while_focused_resets_the_look() {
        let mut app = looks_app();
        let widget = spawn_widget(&mut app);
        app.world_mut().resource_mut::<Focus>().set(widget);
        app.update();
        assert_eq!(look_of(&app, widget), WidgetLook::Focused);
        app.world_mut().entity_mut(widget).remove::<Focusable>();
        app.update();
        assert_eq!(look_of(&app, widget), WidgetLook::Normal);
    }

    #[test]
    fn an_untouched_widget_looks_normal() {
        let mut app = looks_app();
        let widget = spawn_widget(&mut app);
        app.update();
        assert_eq!(look_of(&app, widget), WidgetLook::Normal);
    }

    #[test]
    fn a_disabled_widget_looks_disabled() {
        let mut app = looks_app();
        let widget = spawn_widget(&mut app);
        app.world_mut().entity_mut(widget).insert(WidgetDisabled);
        app.update();
        assert_eq!(look_of(&app, widget), WidgetLook::Disabled);
    }

    #[test]
    fn a_held_widget_looks_pressed_and_goes_back_after_the_release() {
        let mut app = looks_app();
        let widget = spawn_widget(&mut app);
        press(&mut app, widget);
        assert_eq!(look_of(&app, widget), WidgetLook::Pressed);
        release(&mut app, widget);
        assert_ne!(look_of(&app, widget), WidgetLook::Pressed);
    }

    #[test]
    fn the_focused_widget_looks_focused_and_the_others_stay_normal() {
        let mut app = looks_app();
        let first = spawn_widget(&mut app);
        let second = spawn_widget(&mut app);
        app.world_mut().resource_mut::<Focus>().set(second);
        app.update();
        assert_eq!(look_of(&app, second), WidgetLook::Focused);
        assert_eq!(look_of(&app, first), WidgetLook::Normal);
    }

    #[test]
    fn a_press_focuses_then_the_release_leaves_it_focused() {
        let mut app = looks_app();
        let widget = spawn_widget(&mut app);
        press(&mut app, widget);
        release(&mut app, widget);
        assert_eq!(look_of(&app, widget), WidgetLook::Focused);
    }

    #[test]
    fn a_pressed_look_beats_a_focused_one() {
        let mut app = looks_app();
        let widget = spawn_widget(&mut app);
        app.world_mut().resource_mut::<Focus>().set(widget);
        app.world_mut().entity_mut(widget).insert(PointerHeld);
        app.update();
        assert_eq!(look_of(&app, widget), WidgetLook::Pressed);
    }

    #[test]
    fn disabled_beats_pressed() {
        let mut app = looks_app();
        let widget = app
            .world_mut()
            .spawn((Focusable::default(), WidgetDisabled))
            .id();
        press(&mut app, widget);
        assert!(is_held(&app, widget));
        assert_eq!(look_of(&app, widget), WidgetLook::Disabled);
    }

    // `HoveredCell` can only be set by real pointer events, which need a camera and a drawn grid,
    // so the hover rules are checked on the function that decides the look.
    #[test]
    fn the_first_true_condition_decides_the_look() {
        let cases = [
            ((true, true, true, true), WidgetLook::Disabled),
            ((false, true, true, true), WidgetLook::Pressed),
            ((false, false, true, true), WidgetLook::Hovered),
            ((false, false, false, true), WidgetLook::Focused),
            ((false, false, false, false), WidgetLook::Normal),
        ];
        for ((disabled, held, hovered, focused), expected) in cases {
            assert_eq!(choose_look(disabled, held, hovered, focused), expected);
        }
    }

    #[test]
    fn a_widget_with_an_empty_hovered_cell_is_not_hovered() {
        let mut app = looks_app();
        let widget = app
            .world_mut()
            .spawn((Focusable::default(), HoveredCell::default()))
            .id();
        app.update();
        assert_eq!(look_of(&app, widget), WidgetLook::Normal);
    }

    #[test]
    fn a_press_then_a_release_adds_then_removes_the_hold() {
        let mut app = looks_app();
        let widget = spawn_widget(&mut app);
        press(&mut app, widget);
        assert!(is_held(&app, widget));
        release(&mut app, widget);
        assert!(!is_held(&app, widget));
    }

    #[test]
    fn a_release_targets_the_pressed_layer_even_when_the_press_ended_elsewhere() {
        let mut app = looks_app();
        let widget = spawn_widget(&mut app);
        let other = spawn_widget(&mut app);
        press(&mut app, widget);
        // The pointer moved over `other` before the button came up; the event still names `widget`.
        release(&mut app, widget);
        assert!(!is_held(&app, widget));
        assert!(!is_held(&app, other));
    }

    #[test]
    fn a_press_on_a_plain_layer_adds_no_hold() {
        let mut app = looks_app();
        let plain_layer = app.world_mut().spawn_empty().id();
        press(&mut app, plain_layer);
        assert!(!is_held(&app, plain_layer));
    }

    #[test]
    fn a_release_on_a_despawned_layer_is_harmless() {
        let mut app = looks_app();
        let widget = spawn_widget(&mut app);
        press(&mut app, widget);
        app.world_mut().despawn(widget);
        release(&mut app, widget);
    }

    #[test]
    fn the_theme_paints_each_look_from_its_field() {
        let theme = WidgetTheme::default();
        assert_eq!(theme.paint(WidgetLook::Normal), theme.normal);
        assert_eq!(theme.paint(WidgetLook::Hovered), theme.hovered);
        assert_eq!(theme.paint(WidgetLook::Pressed), theme.pressed);
        assert_eq!(theme.paint(WidgetLook::Focused), theme.focused);
        assert_eq!(theme.paint(WidgetLook::Disabled), theme.disabled);
    }

    #[derive(Resource, Default)]
    struct SeenLooks(Vec<WidgetLook>);

    #[test]
    fn a_system_after_the_look_set_sees_the_new_look_in_the_same_frame() {
        let mut app = looks_app();
        app.init_resource::<SeenLooks>().add_systems(
            Update,
            (|looks: Query<&WidgetLook>, mut seen: ResMut<SeenLooks>| {
                seen.0.extend(looks.iter().copied());
            })
            .after(WidgetLookSystems),
        );
        let widget = spawn_widget(&mut app);
        app.world_mut().resource_mut::<Focus>().set(widget);
        app.update();
        assert_eq!(
            app.world().resource::<SeenLooks>().0.last(),
            Some(&WidgetLook::Focused)
        );
    }

    #[test]
    fn a_custom_theme_field_replaces_only_its_look() {
        let custom = CellPaint::new(Color::WHITE, Color::srgb(0.1, 0.3, 0.6));
        let theme = WidgetTheme {
            focused: custom,
            ..default()
        };
        assert_eq!(theme.paint(WidgetLook::Focused), custom);
        assert_eq!(
            theme.paint(WidgetLook::Normal),
            WidgetTheme::default().normal
        );
    }

    #[test]
    fn value_changes_reach_observers_with_the_widget_and_value() {
        let mut app = looks_app();
        let checkbox = spawn_widget(&mut app);
        let field = spawn_widget(&mut app);
        app.world_mut().trigger(ValueChanged {
            widget: checkbox,
            value: true,
        });
        app.world_mut().trigger(ValueChanged {
            widget: field,
            value: String::from("Ada"),
        });
        app.update();
        let log = app.world().resource::<ChangeLog>();
        assert_eq!(log.flags, [(checkbox, true)]);
        assert_eq!(log.texts, [(field, String::from("Ada"))]);
    }

    /// The `(widget, original target)` pair an observer saw at each hop.
    #[derive(Resource, Default)]
    struct HopLog(Vec<(Entity, Entity)>);

    fn compound_with_part(app: &mut App) -> (Entity, Entity) {
        let compound = app.world_mut().spawn_empty().id();
        let part = app.world_mut().spawn(PartOf(compound)).id();
        (compound, part)
    }

    #[test]
    fn a_standalone_widget_reaches_a_global_observer_exactly_once() {
        let mut app = looks_app();
        let widget = spawn_widget(&mut app);
        app.world_mut().trigger(ValueChanged {
            widget,
            value: true,
        });
        app.update();
        assert_eq!(app.world().resource::<ChangeLog>().flags, [(widget, true)]);
    }

    #[test]
    fn a_compound_observer_hears_its_part_and_can_tell_which_one() {
        let mut app = looks_app();
        app.init_resource::<HopLog>();
        let (compound, part) = compound_with_part(&mut app);
        app.world_mut().entity_mut(compound).observe(
            |changed: On<ValueChanged<bool>>, mut hops: ResMut<HopLog>| {
                hops.0
                    .push((changed.widget, changed.original_event_target()));
            },
        );
        app.world_mut().trigger(ValueChanged {
            widget: part,
            value: true,
        });
        app.update();
        assert_eq!(app.world().resource::<HopLog>().0, [(compound, part)]);
    }

    #[test]
    fn a_global_observer_sees_a_part_change_at_each_hop_and_the_filter_keeps_one() {
        let mut app = looks_app();
        app.init_resource::<HopLog>();
        let (compound, part) = compound_with_part(&mut app);
        app.add_observer(|changed: On<ValueChanged<u8>>, mut hops: ResMut<HopLog>| {
            if changed.widget != changed.original_event_target() {
                return;
            }
            hops.0
                .push((changed.widget, changed.original_event_target()));
        });
        app.world_mut().trigger(ValueChanged {
            widget: part,
            value: 3_u8,
        });
        app.update();
        assert_eq!(app.world().resource::<HopLog>().0, [(part, part)]);
        assert!(app.world().get_entity(compound).is_ok());
    }

    #[test]
    fn a_global_observer_without_the_filter_runs_at_the_part_then_the_compound() {
        let mut app = looks_app();
        let (compound, part) = compound_with_part(&mut app);
        app.world_mut().trigger(ValueChanged {
            widget: part,
            value: true,
        });
        app.update();
        let flags = &app.world().resource::<ChangeLog>().flags;
        assert_eq!(flags, &[(part, true), (compound, true)]);
    }

    #[test]
    fn a_one_control_compound_stops_the_part_event_and_sends_its_own() {
        let mut app = looks_app();
        app.init_resource::<HopLog>();
        let (compound, part) = compound_with_part(&mut app);
        let outer = app.world_mut().spawn_empty().id();
        app.world_mut().entity_mut(compound).insert(PartOf(outer));
        app.world_mut()
            .entity_mut(outer)
            .observe(|_changed: On<ValueChanged<bool>>| {
                panic!("the compound stops the event before it reaches the outer widget");
            });
        app.world_mut().entity_mut(compound).observe(
            |mut changed: On<ValueChanged<bool>>, mut commands: Commands| {
                changed.propagate(false);
                commands.trigger(ValueChanged {
                    widget: changed.widget,
                    value: 7_u8,
                });
            },
        );
        app.add_observer(|changed: On<ValueChanged<u8>>, mut hops: ResMut<HopLog>| {
            if changed.widget == changed.original_event_target() {
                hops.0
                    .push((changed.widget, changed.original_event_target()));
            }
        });
        app.world_mut().trigger(ValueChanged {
            widget: part,
            value: true,
        });
        app.update();
        // The global bool observer saw the part, then the compound (where propagation stopped),
        // and the compound's own event reached the u8 observer once.
        let flags = &app.world().resource::<ChangeLog>().flags;
        assert_eq!(flags, &[(part, true), (compound, true)]);
        assert_eq!(app.world().resource::<HopLog>().0, [(compound, compound)]);
    }

    #[test]
    fn despawning_a_compound_despawns_its_parts() {
        let mut app = looks_app();
        let (compound, part) = compound_with_part(&mut app);
        app.world_mut().despawn(compound);
        assert!(app.world().get_entity(part).is_err());
    }
}
