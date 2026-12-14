//! A checkbox: `[x] Label`, toggled by a click, Space, or Enter.

use asciibevy::{TerminalSystems, prelude::*};
use bevy::{
    input::{
        ButtonState,
        keyboard::{Key, KeyboardInput},
    },
    picking::pointer::PointerButton,
    prelude::*,
};

use crate::{
    focus::{Focus, FocusSystems, Focusable, WidgetDisabled},
    label::{GridLabel, LabelSkin, LabelSyncSystems},
    label_part::{
        DrawnSize, add_part_saving_support, find_part, follow_disabled, follow_visibility,
        is_hidden, update_label_part,
    },
    looks::{ValueChanged, WidgetLook, WidgetLookSystems, WidgetTheme},
    parts::{PartOf, Parts},
    save_support::SaveStateAppExt,
    skin::{
        CustomDrawAppExt, CustomDrawn, DefaultSkin, DefaultSkinAppExt, LookPaints, RedrawRequested,
        SkinQuery,
    },
};

/// The cells of the mark: the left bracket, the mark, and the right bracket.
const MARK_WIDTH: u32 = 3;

/// The cells between the mark and the label.
const GAP_WIDTH: u32 = 1;

/// A box that is checked or not, with a label: `[x] Sound`.
///
/// Push it as a layer with a `Panel`, one row tall, so a click hits only its cells. It is
/// [`Focusable`]: Tab reaches it, and while it has the focus Space and Enter toggle it. Tab and
/// Escape stay free for the focus system and your screen. A click anywhere on its row toggles it
/// too, the label included. A [`WidgetDisabled`] checkbox ignores both and is drawn grayed out.
/// Hiding the checkbox (`Visibility::Hidden`) hides its label too.
///
/// The label is a [`GridLabel`] layer that the checkbox builds and keeps beside itself (it is a
/// part of the checkbox, linked with [`PartOf`]), so [`LabelSkin`](crate::LabelSkin) restyles it
/// like every other label. The label part ignores the pointer, so the checkbox layer gets every
/// click and hover over its row. A saved checkbox saves its label part with it.
///
/// The checkbox sends [`ValueChanged<bool>`] when the user toggles it, and nothing when your code
/// calls [`set_checked`](Self::set_checked). The event is triggered on the checkbox and bubbles
/// along [`PartOf`] like every widget event.
///
/// The label text is stored as given; markup is parsed when it is drawn. Text that the user or a
/// file supplied should go through [`StyledText::escape`](asciibevy::StyledText::escape) first.
///
/// # Label width
///
/// The mark `[x]` takes 3 cells and a gap 1 cell, then the label. The label's width is the first
/// that is set of: the checkbox's own ([`with_label_width`](Self::with_label_width)), then the
/// [`CheckboxSkin`]'s, then the rest of the row. A width is clamped to the rest of the row, and
/// `Some(0)` gives the label no columns, so only the mark shows. This differs from the text
/// field, where the label comes first and takes half of the row by default. The layout counts one
/// cell per character of the skin's marks and brackets; wide (CJK) skin glyphs are not measured
/// yet.
///
/// # Skins and drawing
///
/// Settings win in this order: the checkbox's own, then a [`CheckboxSkin`] component on it, then the
/// app-wide skin (the `DefaultSkin<CheckboxSkin>` resource). Add [`CustomDrawn`] to draw the
/// checkbox yourself: it still handles keys, focus, and events, and `checked()`, `label()`, and
/// [`WidgetLook`] tell you what to draw. Removing `CustomDrawn` makes the library draw it again.
///
/// ```ignore
/// commands.entity(terminal).push_layer((
///     GridCheckbox::new("Sound", true),
///     Panel::new(CellRectangle::new(2, 4, 24, 1)),
/// ));
///
/// app.add_observer(|changed: On<ValueChanged<bool>>| {
///     if changed.is_original() {
///         // `changed.widget` is the checkbox and `changed.value` is the new state.
///     }
/// });
/// ```
#[derive(Component, Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(Component, Default)]
#[require(Focusable)]
pub struct GridCheckbox {
    label: String,
    checked: bool,
    #[reflect(default)]
    label_width: Option<u32>,
}

impl GridCheckbox {
    /// A checkbox with `label`, checked or not. The label is stored as given and may use the markup
    /// of [`WrappedText`], such as `[yellow]Sound[/]`, which is parsed when it is drawn.
    ///
    /// ```ignore
    /// GridCheckbox::new("Fullscreen", false)
    /// ```
    #[must_use]
    pub fn new(label: impl Into<String>, checked: bool) -> Self {
        Self {
            label: label.into(),
            checked,
            label_width: None,
        }
    }

    /// This checkbox giving its label `cells` columns after the mark, instead of the skin's width
    /// or the rest of the row (see the type's "Label width" section). `0` hides the label.
    ///
    /// ```ignore
    /// GridCheckbox::new("Sound", true).with_label_width(8)
    /// ```
    #[must_use]
    pub const fn with_label_width(mut self, cells: u32) -> Self {
        self.label_width = Some(cells);
        self
    }

    /// Whether the box is checked.
    #[must_use]
    pub const fn checked(&self) -> bool {
        self.checked
    }

    /// Checks or unchecks the box. Sends nothing: [`ValueChanged`] is for the user's input, and
    /// setting the state it already has changes nothing. To reset the box and tell the observers
    /// that listen for changes, trigger the event yourself:
    ///
    /// ```ignore
    /// checkbox.set_checked(false);
    /// commands.trigger(ValueChanged { widget: checkbox_entity, value: false });
    /// ```
    ///
    /// Returns whether the state changed. To sync it every frame without marking the checkbox
    /// changed, use [`SetIfChanged`](crate::SetIfChanged):
    ///
    /// ```ignore
    /// checkbox.set_if_changed(|checkbox| checkbox.set_checked(settings.sound));
    /// ```
    pub const fn set_checked(&mut self, checked: bool) -> bool {
        if self.checked == checked {
            return false;
        }
        self.checked = checked;
        true
    }

    /// The label, as given (markup not parsed).
    #[must_use]
    pub fn label(&self) -> &str {
        &self.label
    }

    /// Replaces the label. Sends nothing, and the same label changes nothing. The text is stored
    /// as given and parsed as markup when drawn; pass user-supplied text through
    /// [`StyledText::escape`](asciibevy::StyledText::escape) first. Returns whether the label
    /// changed (see [`SetIfChanged`](crate::SetIfChanged)).
    pub fn set_label(&mut self, label: impl Into<String>) -> bool {
        let label = label.into();
        if self.label == label {
            return false;
        }
        self.label = label;
        true
    }

    /// Replaces the label width set on this checkbox: `Some(cells)` as for
    /// [`with_label_width`](Self::with_label_width), `None` to let the skin decide. Sends nothing,
    /// and the same width changes nothing. Returns whether it changed.
    pub fn set_label_width(&mut self, label_width: Option<u32>) -> bool {
        if self.label_width == label_width {
            return false;
        }
        self.label_width = label_width;
        true
    }

    /// The label width set on this checkbox, or `None` when the skin decides.
    #[must_use]
    pub const fn label_width(&self) -> Option<u32> {
        self.label_width
    }
}

/// How checkboxes look: the mark glyphs, the brackets, the label width, and a paint for each look.
/// Make it app-wide with `app.insert_default_skin(skin)` (see
/// [`DefaultSkinAppExt`](crate::DefaultSkinAppExt)), or put it on one checkbox to restyle that
/// checkbox only. Looks without a paint use the [`WidgetTheme`].
///
/// ```ignore
/// app.insert_default_skin(
///     CheckboxSkin::default()
///         .with_checked_mark('X')
///         .with_brackets('(', ')')
///         .with_paint(WidgetLook::Focused, CellPaint::new(Color::WHITE, Color::BLACK)),
/// );
/// ```
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default)]
pub struct CheckboxSkin {
    checked_mark: char,
    unchecked_mark: char,
    left_bracket: char,
    right_bracket: char,
    #[reflect(default)]
    label_width: Option<u32>,
    #[reflect(default)]
    look_area: CheckboxLookArea,
    paints: LookPaints,
}

impl Default for CheckboxSkin {
    fn default() -> Self {
        Self {
            checked_mark: 'x',
            unchecked_mark: ' ',
            left_bracket: '[',
            right_bracket: ']',
            label_width: None,
            look_area: CheckboxLookArea::default(),
            paints: LookPaints::default(),
        }
    }
}

/// How much of a checkbox's row its look (hover, focus, pressed, and disabled colors) covers. Set
/// it with [`CheckboxSkin::with_look_area`].
///
/// ```ignore
/// let skin = CheckboxSkin::default().with_look_area(CheckboxLookArea::MarkOnly);
/// ```
#[derive(Reflect, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CheckboxLookArea {
    /// The whole row, label included: the label is drawn with the checkbox's current look paint,
    /// since a click anywhere on the row toggles the box. The label keeps the text style (such as
    /// the alignment) of the [`LabelSkin`](crate::LabelSkin) in use. A [`LabelSkin`] that you put
    /// on the label part yourself is left alone.
    #[default]
    WholeRow,
    /// Only the mark `[x]` follows the look. The label keeps its own normal paint.
    MarkOnly,
}

impl CheckboxSkin {
    /// This skin drawing `mark` in a checked box.
    #[must_use]
    pub const fn with_checked_mark(mut self, mark: char) -> Self {
        self.checked_mark = mark;
        self
    }

    /// This skin drawing `mark` in an unchecked box.
    #[must_use]
    pub const fn with_unchecked_mark(mut self, mark: char) -> Self {
        self.unchecked_mark = mark;
        self
    }

    /// This skin drawing `left` and `right` around the mark.
    #[must_use]
    pub const fn with_brackets(mut self, left: char, right: char) -> Self {
        self.left_bracket = left;
        self.right_bracket = right;
        self
    }

    /// This skin giving the label `cells` columns after the mark, instead of the rest of the row.
    #[must_use]
    pub const fn with_label_width(mut self, cells: u32) -> Self {
        self.label_width = Some(cells);
        self
    }

    /// This skin painting `look` with `paint`. Other looks keep the [`WidgetTheme`].
    #[must_use]
    pub fn with_paint(mut self, look: WidgetLook, paint: CellPaint) -> Self {
        self.paints = self.paints.with(look, paint);
        self
    }

    /// This skin applying the look to `area`: the whole row (the default) or only the mark.
    ///
    /// ```ignore
    /// CheckboxSkin::default().with_look_area(CheckboxLookArea::MarkOnly)
    /// ```
    #[must_use]
    pub const fn with_look_area(mut self, area: CheckboxLookArea) -> Self {
        self.look_area = area;
        self
    }

    /// How much of the row the look covers.
    #[must_use]
    pub const fn look_area(&self) -> CheckboxLookArea {
        self.look_area
    }

    /// The mark of a checked box.
    #[must_use]
    pub const fn checked_mark(&self) -> char {
        self.checked_mark
    }

    /// The mark of an unchecked box.
    #[must_use]
    pub const fn unchecked_mark(&self) -> char {
        self.unchecked_mark
    }

    /// The left and the right bracket.
    #[must_use]
    pub const fn brackets(&self) -> (char, char) {
        (self.left_bracket, self.right_bracket)
    }

    /// The label width in columns, or `None` for the rest of the row.
    #[must_use]
    pub const fn label_width(&self) -> Option<u32> {
        self.label_width
    }

    /// The paints, with the theme as the fallback through
    /// [`LookPaints::resolve`](crate::LookPaints::resolve).
    #[must_use]
    pub const fn paints(&self) -> &LookPaints {
        &self.paints
    }
}

/// The checkbox systems. Order your own systems against it: its `Update` systems are
/// `toggle_on_keys` (Space and Enter on the focused box) and `sync_checkbox_labels` (builds and
/// places the label part), and its `PostUpdate` system `draw_checkboxes` draws the mark. The click
/// handler is an observer, and observers are not in this set, so a click toggles the box at the
/// moment the pointer event is processed, before or after these systems.
///
/// ```ignore
/// app.add_systems(Update, read_checked_boxes.after(CheckboxSystems));
/// ```
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CheckboxSystems;

/// The mark's cells and the label's cells of a checkbox row. The label starts one cell after the
/// mark, and takes `label_width` columns, or the rest of the row.
fn checkbox_areas(area: CellRectangle, label_width: Option<u32>) -> (CellRectangle, CellRectangle) {
    let (mark, rest) = area.split_columns(MARK_WIDTH);
    let (_, label_area) = rest.split_columns(GAP_WIDTH);
    let label = label_width.map_or(label_area, |width| {
        CellRectangle::new(
            label_area.x,
            label_area.y,
            width.min(label_area.width),
            label_area.height,
        )
    });
    (mark, label)
}

/// Toggles the keys' checkbox on Space or Enter, once per press (not for a held key's repeats).
fn toggle_on_keys(
    mut keys: MessageReader<KeyboardInput>,
    focus: Res<Focus>,
    mut checkboxes: Query<&mut GridCheckbox, Without<WidgetDisabled>>,
    mut commands: Commands,
) {
    // Read the messages even when nobody wants them, so an old press cannot toggle a box that
    // gets the focus a frame later.
    let toggles = keys
        .read()
        .filter(|key| {
            key.state == ButtonState::Pressed
                && !key.repeat
                && matches!(key.logical_key, Key::Space | Key::Enter)
        })
        .count();
    // No focus, a focus on another kind of widget, or a disabled box is the normal case.
    let Some(widget) = focus.current() else {
        return;
    };
    let Ok(mut checkbox) = checkboxes.get_mut(widget) else {
        return;
    };
    for _ in 0..toggles {
        checkbox.checked = !checkbox.checked;
        commands.trigger(ValueChanged {
            widget,
            value: checkbox.checked,
        });
    }
}

/// Toggles a checkbox that was clicked with the main button.
fn toggle_on_click(
    click: On<CellClicked>,
    mut checkboxes: Query<&mut GridCheckbox, Without<WidgetDisabled>>,
    mut commands: Commands,
) {
    if click.button != PointerButton::Primary {
        return;
    }
    // Most layers are not checkboxes, and a disabled checkbox ignores the pointer.
    let Ok(mut checkbox) = checkboxes.get_mut(click.layer) else {
        return;
    };
    checkbox.checked = !checkbox.checked;
    commands.trigger(ValueChanged {
        widget: click.layer,
        value: checkbox.checked,
    });
}

/// What the label part of a checkbox is placed from.
type CheckboxLayout = (
    Entity,
    Ref<'static, GridCheckbox>,
    &'static Panel,
    Option<&'static ChildOf>,
    Has<WidgetDisabled>,
    Option<&'static Visibility>,
    Option<&'static Parts>,
    &'static WidgetLook,
);

/// Marks a [`LabelSkin`] on a label part that the checkbox put there to paint the label with the
/// checkbox's look. A `LabelSkin` without it was put there by the caller and is left alone. Saved,
/// so a loaded checkbox keeps managing the skin it made.
#[derive(Component, Reflect, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[reflect(Component, Default)]
struct OwnedLabelSkin;

/// The label part of a checkbox: a label layer that is a part of some widget.
type LabelPartQuery<'world, 'state> = Query<
    'world,
    'state,
    (
        Mut<'static, GridLabel>,
        Mut<'static, Panel>,
        Mut<'static, Visibility>,
        Has<WidgetDisabled>,
        Option<Mut<'static, LabelSkin>>,
        Has<OwnedLabelSkin>,
    ),
    (With<PartOf>, Without<GridCheckbox>),
>;

/// The label skin that paints the label with the checkbox's current look: the app-wide label
/// skin's text style, with `paint` for the looks a label can have.
fn whole_row_label_skin(default: Option<&DefaultSkin<LabelSkin>>, paint: CellPaint) -> LabelSkin {
    default
        .map(|default| default.0.clone())
        .unwrap_or_default()
        .with_paint(WidgetLook::Normal, paint)
        .with_paint(WidgetLook::Disabled, paint)
}

/// Builds the label part of a new checkbox, and keeps its text, place, visibility, disabled state,
/// and (for [`CheckboxLookArea::WholeRow`]) its paint current. It runs before the label sync, so
/// a new look shows in the same frame.
fn sync_checkbox_labels(
    skins: SkinQuery<CheckboxSkin>,
    theme: Res<WidgetTheme>,
    default_label_skin: Option<Res<DefaultSkin<LabelSkin>>>,
    checkboxes: Query<CheckboxLayout>,
    mut label_parts: LabelPartQuery,
    mut commands: Commands,
) -> Result {
    for (widget, checkbox, panel, child_of, disabled, visibility, parts, look) in &checkboxes {
        let Some(skin) = skins.get(widget) else {
            warn_once!(
                "A GridCheckbox has no CheckboxSkin and no DefaultSkin<CheckboxSkin> resource \
                 exists; insert one with `app.insert_default_skin(CheckboxSkin::default())`"
            );
            continue;
        };
        let area = panel.content_area(panel.rectangle());
        let (_, label_area) = checkbox_areas(area, checkbox.label_width().or(skin.label_width()));
        let hidden = is_hidden(visibility);
        let wanted_skin = (skin.look_area() == CheckboxLookArea::WholeRow).then(|| {
            whole_row_label_skin(
                default_label_skin.as_deref(),
                skin.paints().resolve(*look, &theme),
            )
        });
        let existing = find_part(parts, |part| label_parts.contains(part));
        let Some(part) = existing else {
            // Tried again each frame, so adding the parent later works.
            let Some(child_of) = child_of else {
                warn_once!(
                    "A GridCheckbox is not a layer of a stack, so its label is not drawn; push \
                     it with `commands.entity(terminal).push_layer((GridCheckbox::new(..), \
                     Panel::new(..)))`"
                );
                continue;
            };
            let mut spawned = commands.spawn((
                Name::new("Checkbox label"),
                GridLabel::new(checkbox.label()),
                Panel::new(label_area),
                OverlayLayer,
                if hidden {
                    Visibility::Hidden
                } else {
                    Visibility::Inherited
                },
                PartOf(widget),
                ChildOf(child_of.parent()),
            ));
            if let Some(label_skin) = wanted_skin {
                spawned.insert((label_skin, OwnedLabelSkin));
            }
            continue;
        };
        // `find_part` just found it in the same query.
        let (mut label, mut part_panel, mut part_visibility, part_disabled, part_skin, owned) =
            label_parts.get_mut(part)?;
        match (wanted_skin, part_skin, owned) {
            (Some(wanted), Some(mut current), true) => {
                if *current != wanted {
                    *current = wanted;
                }
            }
            (Some(wanted), None, _) => {
                commands.entity(part).try_insert((wanted, OwnedLabelSkin));
            }
            (None, Some(_), true) => {
                commands
                    .entity(part)
                    .try_remove::<(LabelSkin, OwnedLabelSkin)>();
            }
            // A skin the caller put on the label part, or nothing to change.
            _ => {}
        }
        update_label_part(
            label.reborrow(),
            part_panel.reborrow(),
            checkbox.label(),
            label_area,
        );
        follow_visibility(part_visibility.reborrow(), hidden);
        follow_disabled(commands.reborrow(), part, part_disabled, disabled);
    }
    Ok(())
}

/// What a checkbox is drawn from.
type CheckboxDrawQuery<'world, 'state> = Query<
    'world,
    'state,
    (
        Entity,
        Ref<'static, GridCheckbox>,
        Ref<'static, WidgetLook>,
        Option<Ref<'static, Panel>>,
        Option<&'static mut DrawnSize>,
        Has<RedrawRequested>,
        GridWriter,
    ),
    Without<CustomDrawn>,
>;

/// Draws the mark of every checkbox that changed, or whose grid was just sized.
fn draw_checkboxes(
    skins: SkinQuery<CheckboxSkin>,
    theme: Res<WidgetTheme>,
    mut checkboxes: CheckboxDrawQuery,
    mut commands: Commands,
) {
    for (widget, checkbox, look, panel, drawn, redraw_requested, mut grid) in &mut checkboxes {
        let size = UVec2::new(grid.width(), grid.height());
        // The panel has not sized the layer yet; nothing written now would stay.
        if size.x == 0 || size.y == 0 {
            continue;
        }
        let sized_before = drawn.as_deref().is_some_and(|drawn| drawn.0 == size);
        let changed = checkbox.is_changed()
            || look.is_changed()
            || panel.as_ref().is_some_and(DetectChanges::is_changed)
            || skins.is_changed(widget)
            || theme.is_changed()
            || redraw_requested;
        if sized_before && !changed {
            continue;
        }
        let Some(skin) = skins.get(widget) else {
            warn_once!(
                "A GridCheckbox has no CheckboxSkin and no DefaultSkin<CheckboxSkin> resource \
                 exists; insert one with `app.insert_default_skin(CheckboxSkin::default())`"
            );
            continue;
        };
        match drawn {
            Some(mut drawn) => drawn.0 = size,
            None => {
                commands.entity(widget).try_insert(DrawnSize(size));
            }
        }
        let area = panel
            .as_deref()
            .map_or_else(|| grid.area(), |panel| panel.content_area(grid.area()));
        let paint = skin.paints().resolve(*look, &theme);
        grid.fill_rectangle(area, ' ', paint);
        let (mark_area, _) = checkbox_areas(area, checkbox.label_width().or(skin.label_width()));
        let (left, right) = skin.brackets();
        let mark = if checkbox.checked() {
            skin.checked_mark()
        } else {
            skin.unchecked_mark()
        };
        grid.write_row(mark_area, 0, &format!("{left}{mark}{right}"), paint);
    }
}

pub(super) fn add_checkbox_support(app: &mut App) {
    add_part_saving_support(app);
    app.insert_default_skin(CheckboxSkin::default())
        .register_type::<GridCheckbox>()
        .register_type::<CheckboxSkin>()
        .register_type::<CheckboxLookArea>()
        .register_type::<OwnedLabelSkin>()
        .register_type::<DefaultSkin<CheckboxSkin>>()
        .register_saved_component::<GridCheckbox>()
        .register_saved_component::<CheckboxSkin>()
        .register_saved_component::<OwnedLabelSkin>()
        .register_saved_resource::<DefaultSkin<CheckboxSkin>>()
        .mark_custom_redraw_on::<GridCheckbox, CheckboxSkin>()
        .add_observer(toggle_on_click)
        .add_systems(
            Update,
            (
                toggle_on_keys,
                sync_checkbox_labels.before(LabelSyncSystems),
            )
                .after(FocusSystems)
                .after(WidgetLookSystems)
                .in_set(CheckboxSystems),
        )
        .add_systems(
            PostUpdate,
            draw_checkboxes
                .after(GridDrawSystems)
                .before(TerminalSystems::SyncGrids)
                .in_set(CheckboxSystems),
        );
}

#[cfg(test)]
mod tests {
    use asciibevy::prelude::HeadlessTerminalPlugin;

    use super::*;

    #[derive(Resource, Default)]
    struct Changes(Vec<(Entity, bool)>);

    fn checkbox_app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, HeadlessTerminalPlugin));
        crate::focus::add_focus_support(&mut app);
        crate::looks::add_looks_support(&mut app);
        crate::label::add_label_support(&mut app);
        add_checkbox_support(&mut app);
        app.init_resource::<Changes>().add_observer(
            |changed: On<ValueChanged<bool>>, mut log: ResMut<Changes>| {
                log.0.push((changed.widget, changed.value));
            },
        );
        app.update();
        app
    }

    fn press(app: &mut App, key_code: KeyCode, logical_key: Key, repeat: bool) {
        app.world_mut().write_message(KeyboardInput {
            key_code,
            logical_key,
            state: ButtonState::Pressed,
            text: None,
            repeat,
            window: Entity::PLACEHOLDER,
        });
        app.update();
    }

    fn click(app: &mut App, layer: Entity, button: PointerButton) {
        app.world_mut().trigger(CellClicked {
            layer,
            cell: IVec2::ZERO,
            pointer: bevy::picking::pointer::PointerId::Mouse,
            button,
        });
        app.update();
    }

    fn focused_checkbox(app: &mut App, checked: bool) -> Entity {
        let checkbox = app
            .world_mut()
            .spawn(GridCheckbox::new("Sound", checked))
            .id();
        app.world_mut().resource_mut::<Focus>().set(checkbox);
        app.update();
        checkbox
    }

    fn checked(app: &App, checkbox: Entity) -> bool {
        app.world()
            .get::<GridCheckbox>(checkbox)
            .is_some_and(GridCheckbox::checked)
    }

    #[test]
    fn space_and_enter_toggle_the_focused_checkbox_and_send_the_new_value() {
        let mut app = checkbox_app();
        let checkbox = focused_checkbox(&mut app, false);
        press(&mut app, KeyCode::Space, Key::Space, false);
        assert!(checked(&app, checkbox));
        press(&mut app, KeyCode::Enter, Key::Enter, false);
        assert!(!checked(&app, checkbox));
        assert_eq!(
            app.world().resource::<Changes>().0,
            [(checkbox, true), (checkbox, false)]
        );
    }

    /// The paint the label part of `checkbox` has for its normal look, if the checkbox gave it a
    /// label skin.
    fn label_normal_paint(app: &App, checkbox: Entity) -> Option<CellPaint> {
        let parts: Vec<Entity> = app
            .world()
            .get::<Parts>(checkbox)
            .map(|parts| parts.to_vec())
            .unwrap_or_default();
        parts
            .into_iter()
            .find_map(|part| app.world().get::<LabelSkin>(part))
            .and_then(|skin| skin.paints().own_paint(WidgetLook::Normal))
    }

    fn focused_checkbox_with_panel(app: &mut App, skin: CheckboxSkin) -> Entity {
        let stack = app.world_mut().spawn_empty().id();
        let checkbox = app
            .world_mut()
            .spawn((
                GridCheckbox::new("Sound", true),
                skin,
                Panel::new(CellRectangle::new(0, 0, 20, 1)),
                ChildOf(stack),
            ))
            .id();
        app.update();
        app.update();
        app.world_mut().resource_mut::<Focus>().set(checkbox);
        app.update();
        app.update();
        checkbox
    }

    #[test]
    fn a_whole_row_look_paints_the_label_with_the_checkbox_look_and_mark_only_does_not() {
        let focused = checkbox_app().world().resource::<WidgetTheme>().focused;
        let mut app = checkbox_app();
        let whole = focused_checkbox_with_panel(&mut app, CheckboxSkin::default());
        assert_eq!(label_normal_paint(&app, whole), Some(focused));
        let mut app = checkbox_app();
        let mark_only = focused_checkbox_with_panel(
            &mut app,
            CheckboxSkin::default().with_look_area(CheckboxLookArea::MarkOnly),
        );
        assert_eq!(label_normal_paint(&app, mark_only), None);
    }

    #[test]
    fn changing_the_look_area_takes_effect() {
        let mut app = checkbox_app();
        let checkbox = focused_checkbox_with_panel(
            &mut app,
            CheckboxSkin::default().with_look_area(CheckboxLookArea::MarkOnly),
        );
        assert_eq!(label_normal_paint(&app, checkbox), None);
        app.world_mut()
            .entity_mut(checkbox)
            .insert(CheckboxSkin::default());
        app.update();
        app.update();
        assert!(label_normal_paint(&app, checkbox).is_some());
        app.world_mut()
            .entity_mut(checkbox)
            .insert(CheckboxSkin::default().with_look_area(CheckboxLookArea::MarkOnly));
        app.update();
        app.update();
        assert_eq!(label_normal_paint(&app, checkbox), None);
    }

    #[test]
    fn the_label_paint_follows_a_look_change_in_the_same_frame() {
        let mut app = checkbox_app();
        let checkbox = focused_checkbox_with_panel(&mut app, CheckboxSkin::default());
        let normal = app.world().resource::<WidgetTheme>().normal;
        app.world_mut().resource_mut::<Focus>().clear();
        app.update();
        assert_eq!(label_normal_paint(&app, checkbox), Some(normal));
    }

    #[test]
    fn the_look_area_defaults_to_the_whole_row_and_reads_back() {
        assert_eq!(
            CheckboxSkin::default().look_area(),
            CheckboxLookArea::WholeRow
        );
        let skin = CheckboxSkin::default().with_look_area(CheckboxLookArea::MarkOnly);
        assert_eq!(skin.look_area(), CheckboxLookArea::MarkOnly);
    }

    #[test]
    fn a_held_key_does_not_toggle_again() {
        let mut app = checkbox_app();
        let checkbox = focused_checkbox(&mut app, false);
        press(&mut app, KeyCode::Space, Key::Space, true);
        assert!(!checked(&app, checkbox));
        assert!(app.world().resource::<Changes>().0.is_empty());
    }

    #[test]
    fn other_keys_do_nothing() {
        let mut app = checkbox_app();
        let checkbox = focused_checkbox(&mut app, false);
        press(&mut app, KeyCode::KeyX, Key::Character("x".into()), false);
        assert!(!checked(&app, checkbox));
    }

    #[test]
    fn a_checkbox_without_the_focus_ignores_the_keys() {
        let mut app = checkbox_app();
        let checkbox = app.world_mut().spawn(GridCheckbox::new("A", false)).id();
        app.update();
        press(&mut app, KeyCode::Space, Key::Space, false);
        assert!(!checked(&app, checkbox));
    }

    #[test]
    fn an_old_key_press_does_not_toggle_a_box_that_gets_the_focus_later() {
        let mut app = checkbox_app();
        let checkbox = app.world_mut().spawn(GridCheckbox::new("A", false)).id();
        press(&mut app, KeyCode::Space, Key::Space, false);
        app.world_mut().resource_mut::<Focus>().set(checkbox);
        app.update();
        assert!(!checked(&app, checkbox));
    }

    #[test]
    fn a_disabled_checkbox_ignores_keys_and_clicks() {
        let mut app = checkbox_app();
        let checkbox = app
            .world_mut()
            .spawn((GridCheckbox::new("A", false), WidgetDisabled))
            .id();
        app.world_mut().resource_mut::<Focus>().set(checkbox);
        app.update();
        press(&mut app, KeyCode::Space, Key::Space, false);
        click(&mut app, checkbox, PointerButton::Primary);
        assert!(!checked(&app, checkbox));
        assert!(app.world().resource::<Changes>().0.is_empty());
    }

    #[test]
    fn a_click_with_the_main_button_toggles_and_other_buttons_do_not() {
        let mut app = checkbox_app();
        let checkbox = app.world_mut().spawn(GridCheckbox::new("A", false)).id();
        click(&mut app, checkbox, PointerButton::Secondary);
        assert!(!checked(&app, checkbox));
        click(&mut app, checkbox, PointerButton::Primary);
        assert!(checked(&app, checkbox));
        assert_eq!(app.world().resource::<Changes>().0, [(checkbox, true)]);
    }

    #[test]
    fn a_click_on_a_layer_that_is_not_a_checkbox_does_nothing() {
        let mut app = checkbox_app();
        let other = app.world_mut().spawn_empty().id();
        click(&mut app, other, PointerButton::Primary);
        assert!(app.world().resource::<Changes>().0.is_empty());
    }

    #[test]
    fn setters_change_the_getters_and_send_nothing() {
        let mut app = checkbox_app();
        let checkbox = app.world_mut().spawn(GridCheckbox::new("A", false)).id();
        app.update();
        if let Some(mut component) = app.world_mut().get_mut::<GridCheckbox>(checkbox) {
            component.set_checked(true);
            component.set_label("B");
        }
        app.update();
        assert!(checked(&app, checkbox));
        assert_eq!(
            app.world()
                .get::<GridCheckbox>(checkbox)
                .map(GridCheckbox::label),
            Some("B")
        );
        assert!(app.world().resource::<Changes>().0.is_empty());
    }

    #[test]
    fn the_mark_comes_first_and_the_label_takes_the_rest_of_the_row() {
        let area = CellRectangle::new(2, 4, 20, 1);
        let (mark, label) = checkbox_areas(area, None);
        assert_eq!(mark, CellRectangle::new(2, 4, 3, 1));
        assert_eq!(label, CellRectangle::new(6, 4, 16, 1));
    }

    #[test]
    fn a_label_width_cuts_the_label_and_never_passes_the_row() {
        let area = CellRectangle::new(0, 0, 20, 1);
        assert_eq!(checkbox_areas(area, Some(5)).1.width, 5);
        assert_eq!(checkbox_areas(area, Some(99)).1.width, 16);
        let narrow = CellRectangle::new(0, 0, 2, 1);
        let (mark, label) = checkbox_areas(narrow, None);
        assert_eq!((mark.width, label.width), (2, 0));
    }

    #[test]
    fn setters_that_change_nothing_leave_the_values_alone() {
        let mut checkbox = GridCheckbox::new("A", true).with_label_width(4);
        checkbox.set_checked(true);
        checkbox.set_label("A");
        checkbox.set_label_width(Some(4));
        assert_eq!(checkbox, GridCheckbox::new("A", true).with_label_width(4));
        checkbox.set_label_width(None);
        assert_eq!(checkbox.label_width(), None);
        checkbox.set_label("B");
        assert_eq!(checkbox.label(), "B");
    }

    fn spawn_with_panel(app: &mut App) -> Entity {
        let stack = app.world_mut().spawn_empty().id();
        app.world_mut()
            .spawn((
                GridCheckbox::new("Sound", true),
                Panel::new(CellRectangle::new(0, 0, 20, 1)),
                ChildOf(stack),
            ))
            .id()
    }

    fn label_part_visibility(app: &App, checkbox: Entity) -> Option<Visibility> {
        let parts: Vec<Entity> = app
            .world()
            .get::<Parts>(checkbox)
            .map(|parts| parts.to_vec())
            .unwrap_or_default();
        parts
            .into_iter()
            .find_map(|part| app.world().get::<Visibility>(part).copied())
    }

    #[test]
    fn hiding_the_checkbox_hides_its_label_part_and_showing_it_brings_it_back() {
        let mut app = checkbox_app();
        let checkbox = spawn_with_panel(&mut app);
        app.update();
        app.update();
        assert_eq!(
            label_part_visibility(&app, checkbox),
            Some(Visibility::Inherited)
        );
        app.world_mut()
            .entity_mut(checkbox)
            .insert(Visibility::Hidden);
        app.update();
        assert_eq!(
            label_part_visibility(&app, checkbox),
            Some(Visibility::Hidden)
        );
        app.world_mut()
            .entity_mut(checkbox)
            .insert(Visibility::Inherited);
        app.update();
        assert_eq!(
            label_part_visibility(&app, checkbox),
            Some(Visibility::Inherited)
        );
    }

    fn mark_glyph(app: &App, checkbox: Entity) -> Option<char> {
        app.world()
            .get::<TerminalGrid>(checkbox)
            .and_then(|grid| grid.get(IVec2::new(1, 0)))
            .map(Cell::glyph)
    }

    #[test]
    fn removing_custom_drawn_draws_the_checkbox_again() {
        let mut app = checkbox_app();
        let checkbox = app
            .world_mut()
            .spawn((
                GridCheckbox::new("A", false),
                TerminalGrid::from(GridCanvas::new(10, 1, Cell::default())),
            ))
            .id();
        app.update();
        assert_eq!(mark_glyph(&app, checkbox), Some(' '));
        app.world_mut().entity_mut(checkbox).insert(CustomDrawn);
        app.update();
        if let Some(mut component) = app.world_mut().get_mut::<GridCheckbox>(checkbox) {
            component.set_checked(true);
        }
        app.update();
        assert_eq!(mark_glyph(&app, checkbox), Some(' '));
        app.world_mut().entity_mut(checkbox).remove::<CustomDrawn>();
        app.update();
        assert_eq!(mark_glyph(&app, checkbox), Some('x'));
    }

    #[test]
    fn a_skin_builds_with_builders_and_reads_back() {
        let skin = CheckboxSkin::default()
            .with_checked_mark('X')
            .with_unchecked_mark('-')
            .with_brackets('(', ')')
            .with_label_width(6);
        assert_eq!(skin.checked_mark(), 'X');
        assert_eq!(skin.unchecked_mark(), '-');
        assert_eq!(skin.brackets(), ('(', ')'));
        assert_eq!(skin.label_width(), Some(6));
    }
}
