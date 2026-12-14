//! A button: a framed label that Enter, Space, or a click presses.

use std::collections::HashMap;

use asciibevy::{CellClicked, CellDragEnd, prelude::*};
use bevy::{
    input::{
        ButtonState,
        keyboard::{Key, KeyboardInput},
    },
    picking::pointer::PointerButton,
    prelude::*,
};

use crate::{
    focus::{Focus, Focusable, WidgetDisabled},
    looks::{WidgetLook, WidgetLookSystems, WidgetTheme},
    parts::PartOf,
    save_support::SaveStateAppExt,
    skin::{
        CustomDrawAppExt, CustomDrawSystems, CustomDrawn, DefaultSkin, DefaultSkinAppExt,
        LookPaints, RedrawRequested, SkinQuery,
    },
};

/// A button with a label, drawn on its own layer: a frame and the label centered inside it. Push it
/// with a `Panel`, so a click hits only its cells. Choose an app-wide look with
/// `app.insert_default_skin(ButtonSkin::default())` (see [`ButtonSkin`]).
///
/// A panel three rows tall or more gets a frame, and the label sits in the middle row (a button
/// of several rows works like one of three). A panel one or two rows tall gets the label between
/// brackets, as `[ Label ]`. The label counts one column for each character (wide CJK labels are
/// not measured yet).
///
/// Enter or Space presses the button while it has the focus (see [`Focus`]). A click presses it
/// when the pointer comes up over the button; a press that drags to another cell of the same
/// button and comes up there presses it too, and dragging off the button cancels. A disabled button
/// ([`WidgetDisabled`]) does nothing. Pressing sends [`ButtonPressed`] to the button.
///
/// ```ignore
/// commands.entity(terminal).push_layer((
///     GridButton::new("Reset"),
///     Panel::new(CellRectangle::new(2, 8, 12, 3)),
/// ));
/// app.add_observer(|pressed: On<ButtonPressed>| {
///     // `pressed.widget` is the button.
/// });
/// ```
///
/// # Using a button as a part of a compound
///
/// A drop-down, or any widget of your own, can build its face from a `GridButton` and put
/// [`PartOf`] on it. The contract:
///
/// - A `GridButton` with [`PartOf`] is not focusable on its own: the library removes its
///   [`Focusable`] (whichever of the two components is added last). The compound is the focusable.
///   A press on the part focuses the compound (see [`Focus`]), and the part is never in the tab
///   order.
/// - A part button handles only its own pointer clicks and sends [`ButtonPressed`]. It never reads
///   keys: the compound handles Enter and Space itself, when the compound has the focus.
/// - A part button keeps the look in its [`WidgetLook`] component, which the library no longer
///   updates for it (the component stays at `Normal`). The compound may insert its own
///   `WidgetLook` on the part, and the button draws it.
/// - [`ButtonPressed`] bubbles from the part to the compound along [`PartOf`]. A compound that
///   sends its own event instead calls `pressed.propagate(false)` in an observer on the compound.
///   That stops only the hops above the compound: a global observer still runs at the part and
///   at the compound, so it sees the press twice (`is_original()` is true at the part and false
///   at the compound), while an observer on the compound entity runs once, there.
///
/// ```ignore
/// commands.entity(terminal).push_layer((
///     GridButton::new("Choose"),
///     PartOf(drop_down),
///     Panel::new(face_rectangle),
/// ));
/// commands.entity(drop_down).observe(|mut pressed: On<ButtonPressed>| {
///     pressed.propagate(false);
///     // Open the list.
/// });
/// ```
///
/// To draw the button yourself, add [`CustomDrawn`] and read [`label`](Self::label) and
/// [`WidgetLook`].
#[derive(Component, Reflect, Clone, Debug, Default, PartialEq, Eq)]
#[reflect(Component, Default)]
#[require(Focusable)]
pub struct GridButton {
    label: String,
}

impl GridButton {
    /// A button labeled `label`.
    ///
    /// ```ignore
    /// GridButton::new("Reset")
    /// ```
    #[must_use]
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
        }
    }

    /// This button labeled `label`.
    #[must_use]
    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.label = label.into();
        self
    }

    /// The label.
    #[must_use]
    pub fn label(&self) -> &str {
        &self.label
    }

    /// Replaces the label. Sends nothing. Returns whether the label changed. To sync it every frame
    /// without marking the button changed, use [`SetIfChanged`](crate::SetIfChanged):
    ///
    /// ```ignore
    /// button.set_if_changed(|button| button.set_label(format!("Count {count}")));
    /// ```
    pub fn set_label(&mut self, label: impl Into<String>) -> bool {
        let label = label.into();
        if label == self.label {
            return false;
        }
        self.label = label;
        true
    }
}

/// Sent to a [`GridButton`] when the user presses it: Enter or Space while it has the focus, or a
/// click released over it. It is not sent for a disabled button. It is triggered on the button.
///
/// ```ignore
/// app.add_observer(|pressed: On<ButtonPressed>, mut names: Query<&mut Name>| {
///     // `pressed.widget` is the button that was pressed.
/// });
/// ```
///
/// # Parts of a compound
///
/// The event bubbles from a part to its compound along [`PartOf`], automatically, like
/// [`ValueChanged`](crate::ValueChanged). A global observer that acts on every press starts with
/// `if !pressed.is_original() { return; }` ([`PropagatedEventExt`](crate::PropagatedEventExt)). A
/// one-control compound (a drop-down) calls `pressed.propagate(false)` in an observer on the
/// compound, so observers on entities above the compound never hear the press; a global
/// observer still sees it at the part and at the compound, which the `is_original()` check
/// above filters.
///
/// In an observer, `widget` is the entity of the hop being run (the compound at the compound's
/// hop). Ask `pressed.original_event_target()` for the part that was really pressed, and
/// `pressed.is_original()` whether this hop is that part.
#[derive(EntityEvent, Clone, Debug)]
#[entity_event(propagate = &'static PartOf, auto_propagate)]
pub struct ButtonPressed {
    /// The button that was pressed. This is the event's target at the hop being run: the part
    /// first, then each compound above it.
    #[event_target]
    pub widget: Entity,
}

/// How buttons look: the corners and edges of the frame, the brackets of a short button, and a
/// paint for each look. Make it app-wide with `app.insert_default_skin(skin)` (see
/// [`DefaultSkinAppExt`](crate::DefaultSkinAppExt)), or put it on one button to restyle that
/// button only. A look without a paint falls back to the [`WidgetTheme`].
///
/// ```ignore
/// app.insert_default_skin(
///     ButtonSkin::default()
///         .with_corners('╔', '╗', '╚', '╝')
///         .with_edges('═', '║')
///         .with_brackets('<', '>')
///         .with_paint(WidgetLook::Pressed, CellPaint::new(Color::BLACK, Color::WHITE)),
/// );
/// ```
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default)]
pub struct ButtonSkin {
    top_left: char,
    top_right: char,
    bottom_left: char,
    bottom_right: char,
    horizontal: char,
    vertical: char,
    bracket_left: char,
    bracket_right: char,
    paints: LookPaints,
}

impl Default for ButtonSkin {
    fn default() -> Self {
        Self {
            top_left: '┌',
            top_right: '┐',
            bottom_left: '└',
            bottom_right: '┘',
            horizontal: '─',
            vertical: '│',
            bracket_left: '[',
            bracket_right: ']',
            paints: LookPaints::default(),
        }
    }
}

impl ButtonSkin {
    /// This skin with these corner glyphs of the frame.
    #[must_use]
    pub const fn with_corners(
        mut self,
        top_left: char,
        top_right: char,
        bottom_left: char,
        bottom_right: char,
    ) -> Self {
        self.top_left = top_left;
        self.top_right = top_right;
        self.bottom_left = bottom_left;
        self.bottom_right = bottom_right;
        self
    }

    /// This skin with `horizontal` for the top and bottom edges of the frame and `vertical` for
    /// the left and right edges.
    #[must_use]
    pub const fn with_edges(mut self, horizontal: char, vertical: char) -> Self {
        self.horizontal = horizontal;
        self.vertical = vertical;
        self
    }

    /// This skin with these brackets around the label of a button one or two rows tall.
    #[must_use]
    pub const fn with_brackets(mut self, left: char, right: char) -> Self {
        self.bracket_left = left;
        self.bracket_right = right;
        self
    }

    /// This skin painting the button in `look` with `paint`.
    #[must_use]
    pub fn with_paint(mut self, look: WidgetLook, paint: CellPaint) -> Self {
        self.paints = self.paints.with(look, paint);
        self
    }

    /// The glyph of the top-left corner.
    #[must_use]
    pub const fn top_left(&self) -> char {
        self.top_left
    }

    /// The glyph of the top-right corner.
    #[must_use]
    pub const fn top_right(&self) -> char {
        self.top_right
    }

    /// The glyph of the bottom-left corner.
    #[must_use]
    pub const fn bottom_left(&self) -> char {
        self.bottom_left
    }

    /// The glyph of the bottom-right corner.
    #[must_use]
    pub const fn bottom_right(&self) -> char {
        self.bottom_right
    }

    /// The glyph of the top and bottom edges.
    #[must_use]
    pub const fn horizontal(&self) -> char {
        self.horizontal
    }

    /// The glyph of the left and right edges.
    #[must_use]
    pub const fn vertical(&self) -> char {
        self.vertical
    }

    /// The left bracket of a short button.
    #[must_use]
    pub const fn bracket_left(&self) -> char {
        self.bracket_left
    }

    /// The right bracket of a short button.
    #[must_use]
    pub const fn bracket_right(&self) -> char {
        self.bracket_right
    }

    /// The paints, with the theme as the fallback through
    /// [`LookPaints::resolve`](crate::LookPaints::resolve).
    #[must_use]
    pub const fn paints(&self) -> &LookPaints {
        &self.paints
    }
}

/// The button systems in `Update`: the keys. Clicks arrive through observers, outside this set, so
/// react to a press with an observer on [`ButtonPressed`], not with a system ordered against this
/// set. The drawing runs in `PostUpdate` inside [`CustomDrawSystems`](crate::CustomDrawSystems),
/// after the panels are sized.
///
/// ```ignore
/// app.add_observer(|pressed: On<ButtonPressed>, mut counter: ResMut<PressCount>| {
///     counter.0 += 1;
/// });
/// // A system that must see a key press's effect orders itself after the set:
/// app.add_systems(Update, show_state.after(ButtonSystems));
/// ```
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ButtonSystems;

/// A button that is a part of a compound is not focusable on its own.
fn release_part_buttons_added(
    added: On<Add<GridButton>>,
    parts: Query<(), With<PartOf>>,
    mut commands: Commands,
) {
    if parts.contains(added.entity) {
        commands.entity(added.entity).try_remove::<Focusable>();
    }
}

/// A button that becomes a part of a compound is not focusable on its own.
fn release_buttons_made_parts(
    added: On<Add<PartOf>>,
    buttons: Query<(), With<GridButton>>,
    mut commands: Commands,
) {
    if buttons.contains(added.entity) {
        commands.entity(added.entity).try_remove::<Focusable>();
    }
}

/// A click released over the button presses it.
fn press_on_click(
    click: On<CellClicked>,
    buttons: Query<Has<WidgetDisabled>, With<GridButton>>,
    mut commands: Commands,
) {
    if click.button == PointerButton::Primary {
        send_press(click.layer, &buttons, commands.reborrow());
    }
}

/// A press that moved to another cell of the same button and came up there presses it too.
fn press_on_drag_end(
    drag: On<CellDragEnd>,
    buttons: Query<Has<WidgetDisabled>, With<GridButton>>,
    mut commands: Commands,
) {
    if drag.button == PointerButton::Primary {
        send_press(drag.layer, &buttons, commands.reborrow());
    }
}

fn send_press(
    layer: Entity,
    buttons: &Query<Has<WidgetDisabled>, With<GridButton>>,
    mut commands: Commands,
) {
    // Most layers are not buttons; a disabled button does nothing.
    if matches!(buttons.get(layer), Ok(false)) {
        commands.trigger(ButtonPressed { widget: layer });
    }
}

/// Buttons that read keys: enabled ones that are not a part of a compound.
type KeyableButtonFilter = (With<GridButton>, Without<WidgetDisabled>, Without<PartOf>);

/// Enter and Space press the focused button, unless it is a part of a compound.
fn read_button_keys(
    mut keys: MessageReader<KeyboardInput>,
    focus: Res<Focus>,
    buttons: Query<(), KeyableButtonFilter>,
    mut commands: Commands,
) {
    // Most of the time the focus is on something else, or nothing.
    let Some(widget) = focus.current() else {
        return;
    };
    if !buttons.contains(widget) {
        return;
    }
    for key in keys.read() {
        let pressed = key.state == ButtonState::Pressed
            && !key.repeat
            && (matches!(key.logical_key, Key::Enter | Key::Space)
                || matches!(
                    key.key_code,
                    KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Space
                ));
        if pressed {
            commands.trigger(ButtonPressed { widget });
        }
    }
}

/// What the drawing reads from a button, and its grid.
type ButtonDrawData = (
    Entity,
    Ref<'static, GridButton>,
    Ref<'static, WidgetLook>,
    Option<Ref<'static, Panel>>,
    Has<RedrawRequested>,
    GridWriter,
);

/// Draws every button that changed: the frame (or brackets) and the centered label.
fn draw_buttons(
    skins: SkinQuery<ButtonSkin>,
    theme: Res<WidgetTheme>,
    mut buttons: Query<ButtonDrawData, Without<CustomDrawn>>,
    still_buttons: Query<(), With<GridButton>>,
    mut drawn_sizes: Local<HashMap<Entity, UVec2>>,
) {
    drawn_sizes.retain(|entity, _| still_buttons.contains(*entity));
    for (entity, button, look, panel, redraw_requested, mut grid) in &mut buttons {
        let size = UVec2::new(grid.width(), grid.height());
        // The panel has not sized the layer yet; nothing written now would stay.
        if size.x == 0 || size.y == 0 {
            continue;
        }
        let changed = drawn_sizes.get(&entity) != Some(&size)
            || redraw_requested
            || button.is_changed()
            || look.is_changed()
            || panel.as_ref().is_some_and(DetectChanges::is_changed)
            || skins.is_changed(entity)
            || theme.is_changed();
        if !changed {
            continue;
        }
        drawn_sizes.insert(entity, size);
        let Some(skin) = skins.get(entity) else {
            warn_once!(
                "A GridButton has no ButtonSkin and no DefaultSkin<ButtonSkin> resource exists; \
                 insert one with `app.insert_default_skin(ButtonSkin::default())`"
            );
            continue;
        };
        let paint = skin.paints().resolve(*look, &theme);
        let whole = CellRectangle::new(0, 0, size.x, size.y);
        let area = panel
            .as_deref()
            .map_or(whole, |panel| panel.content_area(whole));
        grid.fill_rectangle(area, ' ', paint);
        if area.height >= 3 {
            draw_frame(&mut grid, area, skin, paint);
            draw_label(&mut grid, area.inset(1), button.label(), paint);
        } else {
            let (left, right) = (skin.bracket_left(), skin.bracket_right());
            let last = area.x + area.width.saturating_sub(1).cast_signed();
            let row = area.y + (area.height / 2).cast_signed();
            grid.fill_rectangle(CellRectangle::new(area.x, row, 1, 1), left, paint);
            grid.fill_rectangle(CellRectangle::new(last, row, 1, 1), right, paint);
            let between = CellRectangle::new(area.x + 1, row, area.width.saturating_sub(2), 1);
            draw_label(&mut grid, between, button.label(), paint);
        }
    }
}

/// The frame glyphs on the edge cells of `area`.
fn draw_frame(
    target: &mut impl DrawTarget,
    area: CellRectangle,
    skin: &ButtonSkin,
    paint: CellPaint,
) {
    let (left, top, right, bottom) = (area.x, area.y, area.right(), area.bottom());
    let width = area.width.saturating_sub(2);
    let height = area.height.saturating_sub(2);
    let (horizontal, vertical) = (skin.horizontal(), skin.vertical());
    for (edge, glyph) in [
        (CellRectangle::new(left + 1, top, width, 1), horizontal),
        (CellRectangle::new(left + 1, bottom, width, 1), horizontal),
        (CellRectangle::new(left, top + 1, 1, height), vertical),
        (CellRectangle::new(right, top + 1, 1, height), vertical),
    ] {
        target.fill_rectangle(edge, glyph, paint);
    }
    for (column, row, glyph) in [
        (left, top, skin.top_left()),
        (right, top, skin.top_right()),
        (left, bottom, skin.bottom_left()),
        (right, bottom, skin.bottom_right()),
    ] {
        target.fill_rectangle(CellRectangle::new(column, row, 1, 1), glyph, paint);
    }
}

/// The columns left of a label of `used` columns centered in `width` columns. When the leftover
/// is odd, the extra column goes on the right. Framed and one-row buttons share this rule.
fn centered_offset(width: u32, used: u32) -> u32 {
    width.saturating_sub(used) / 2
}

/// The label centered in `inner`, on its middle row, cut to the width.
fn draw_label(target: &mut impl DrawTarget, inner: CellRectangle, label: &str, paint: CellPaint) {
    if inner.is_empty() {
        return;
    }
    let width = inner.width as usize;
    let shown: String = label.chars().take(width).collect();
    let used = u32::try_from(shown.chars().count()).unwrap_or(inner.width);
    let start = inner.x + centered_offset(inner.width, used).cast_signed();
    let row = inner.y + (inner.height / 2).cast_signed();
    let line = CellRectangle::new(start, row, used, 1);
    target.write_row(line, 0, &shown, paint);
}

pub(super) fn add_button_support(app: &mut App) {
    app.insert_default_skin(ButtonSkin::default())
        .register_type::<GridButton>()
        .register_type::<ButtonSkin>()
        .register_type::<DefaultSkin<ButtonSkin>>()
        .register_saved_component::<GridButton>()
        .register_saved_component::<ButtonSkin>()
        .register_saved_resource::<DefaultSkin<ButtonSkin>>()
        .mark_custom_redraw_on::<GridButton, ButtonSkin>()
        .add_observer(release_part_buttons_added)
        .add_observer(release_buttons_made_parts)
        .add_observer(press_on_click)
        .add_observer(press_on_drag_end)
        .configure_sets(Update, ButtonSystems.after(WidgetLookSystems))
        .add_systems(Update, read_button_keys.in_set(ButtonSystems))
        .add_systems(PostUpdate, draw_buttons.in_set(CustomDrawSystems));
}

#[cfg(test)]
mod tests {
    use asciibevy::{CellDragCancelled, prelude::HeadlessTerminalPlugin};
    use bevy::picking::pointer::PointerId;

    use super::*;
    use crate::{
        focus::add_focus_support,
        looks::add_looks_support,
        parts::{PropagatedEventExt, add_parts_support},
    };

    #[derive(Resource, Default)]
    struct Presses(Vec<Entity>);

    fn button_app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, HeadlessTerminalPlugin));
        add_focus_support(&mut app);
        add_looks_support(&mut app);
        add_parts_support(&mut app);
        add_button_support(&mut app);
        app.init_resource::<Presses>().add_observer(
            |pressed: On<ButtonPressed>, mut log: ResMut<Presses>| {
                if pressed.is_original() {
                    log.0.push(pressed.widget);
                }
            },
        );
        app.update();
        app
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

    fn presses(app: &App) -> usize {
        app.world().resource::<Presses>().0.len()
    }

    fn click(app: &mut App, layer: Entity) {
        app.world_mut().trigger(CellClicked {
            layer,
            cell: IVec2::ZERO,
            pointer: PointerId::Mouse,
            button: PointerButton::Primary,
        });
        app.update();
    }

    #[test]
    fn enter_and_space_press_a_focused_button() {
        let mut app = button_app();
        let button = app.world_mut().spawn(GridButton::new("Go")).id();
        app.world_mut().resource_mut::<Focus>().set(button);
        app.update();
        press_key(&mut app, KeyCode::Enter, Key::Enter);
        press_key(&mut app, KeyCode::Space, Key::Space);
        assert_eq!(presses(&app), 2);
        press_key(&mut app, KeyCode::KeyA, Key::Character("a".into()));
        assert_eq!(presses(&app), 2);
    }

    #[test]
    fn an_unfocused_or_disabled_button_ignores_the_keys() {
        let mut app = button_app();
        let unfocused = app.world_mut().spawn(GridButton::new("A")).id();
        let disabled = app
            .world_mut()
            .spawn((GridButton::new("B"), WidgetDisabled))
            .id();
        press_key(&mut app, KeyCode::Enter, Key::Enter);
        app.world_mut().resource_mut::<Focus>().set(disabled);
        app.update();
        press_key(&mut app, KeyCode::Enter, Key::Enter);
        click(&mut app, disabled);
        assert_eq!(presses(&app), 0);
        click(&mut app, unfocused);
        assert_eq!(presses(&app), 1);
    }

    #[test]
    fn a_click_and_a_drag_that_ends_on_the_button_press_it_but_a_cancel_does_not() {
        let mut app = button_app();
        let button = app.world_mut().spawn(GridButton::new("Go")).id();
        click(&mut app, button);
        app.world_mut().trigger(CellDragEnd {
            layer: button,
            cell: IVec2::new(2, 0),
            start_cell: IVec2::ZERO,
            end_cell: IVec2::new(2, 0),
            pointer: PointerId::Mouse,
            button: PointerButton::Primary,
        });
        app.update();
        assert_eq!(presses(&app), 2);
        app.world_mut().trigger(CellDragCancelled {
            layer: button,
            start_cell: IVec2::ZERO,
            pointer: PointerId::Mouse,
            button: PointerButton::Primary,
        });
        app.update();
        assert_eq!(presses(&app), 2);
    }

    #[test]
    fn a_secondary_click_does_not_press() {
        let mut app = button_app();
        let button = app.world_mut().spawn(GridButton::new("Go")).id();
        app.world_mut().trigger(CellClicked {
            layer: button,
            cell: IVec2::ZERO,
            pointer: PointerId::Mouse,
            button: PointerButton::Secondary,
        });
        app.update();
        assert_eq!(presses(&app), 0);
    }

    #[test]
    fn a_part_button_is_not_focusable_and_ignores_the_keys_but_bubbles_its_press() {
        let mut app = button_app();
        let compound = app.world_mut().spawn_empty().id();
        let part = app
            .world_mut()
            .spawn((GridButton::new("Face"), PartOf(compound)))
            .id();
        app.update();
        assert!(app.world().get::<Focusable>(part).is_none());
        app.world_mut().resource_mut::<Focus>().set(part);
        app.update();
        press_key(&mut app, KeyCode::Enter, Key::Enter);
        assert_eq!(presses(&app), 0);
        click(&mut app, part);
        assert_eq!(app.world().resource::<Presses>().0, [part]);
    }

    #[test]
    fn a_button_made_a_part_later_loses_its_focusable() {
        let mut app = button_app();
        let compound = app.world_mut().spawn_empty().id();
        let button = app.world_mut().spawn(GridButton::new("Face")).id();
        assert!(app.world().get::<Focusable>(button).is_some());
        app.world_mut().entity_mut(button).insert(PartOf(compound));
        app.update();
        assert!(app.world().get::<Focusable>(button).is_none());
    }

    #[test]
    fn a_label_is_centered_with_the_extra_column_on_the_right() {
        assert_eq!(centered_offset(12, 6), 3);
        assert_eq!(centered_offset(12, 5), 3);
        assert_eq!(centered_offset(5, 5), 0);
        assert_eq!(centered_offset(3, 9), 0);
    }

    #[test]
    fn the_label_and_the_skin_have_getters_and_setters() {
        let mut button = GridButton::new("A").with_label("B");
        button.set_label("C");
        assert_eq!(button.label(), "C");
        let skin = ButtonSkin::default().with_brackets('<', '>');
        assert_eq!((skin.bracket_left(), skin.bracket_right()), ('<', '>'));
    }
}
