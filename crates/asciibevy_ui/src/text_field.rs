//! A one-line text field with a label, a blinking caret, and keyboard and mouse editing.

use asciibevy::{TerminalSystems, WideCharacters, prelude::*};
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
    label::GridLabel,
    label_part::{
        DrawnSize, add_part_saving_support, find_part, follow_disabled, follow_visibility,
        is_hidden, update_label_part,
    },
    looks::{ValueChanged, WidgetLook, WidgetLookSystems, WidgetTheme},
    parts::{PartOf, Parts},
    row_layout::labeled_row,
    save_support::SaveStateAppExt,
    skin::{
        CustomDrawAppExt, CustomDrawn, DefaultSkin, DefaultSkinAppExt, LookPaints, RedrawRequested,
        SkinQuery,
    },
    text_caret::TextCaret,
};

/// Seconds from one blink of the caret to the next.
const BLINK_PERIOD_SECONDS: f32 = 1.0;

/// A line of text the user can edit, with a label: `Name   Ada`.
///
/// Push it as a layer with a `Panel`, one row tall. The label takes half of the row (see
/// [`labeled_row`]), the text the other half. It is [`Focusable`]: a click or Tab gives it the
/// keys. A click also puts the caret on the clicked character.
///
/// While it has the focus it reads these keys: typed characters (including Space), Backspace,
/// Delete, Left, Right, Home, and End. Key presses with Control or Super held are ignored, and so
/// are those with Alt held that produce no text, but a character typed with AltGr (such as `@` on
/// a German layout) is typed. Enter, Tab, and Escape are ignored too: they stay free for the
/// focus system and your screen. Wide (two-cell) characters count two cells when the grid is set
/// up for them, and the text scrolls sideways to keep the caret inside the field (see
/// [`TextCaret`]).
///
/// The field sends [`ValueChanged<String>`] with the whole new text after every key that edits it,
/// and nothing when the user only moves the caret or when your code calls
/// [`set_text`](Self::set_text). A [`WidgetDisabled`] field ignores keys and clicks. Hiding the
/// field (`Visibility::Hidden`) hides its label and caret too.
///
/// The field builds two parts beside itself, both linked with [`PartOf`]: a [`GridLabel`] layer
/// for the label, and a layer that holds the blinking caret, see-through, one cell big, shown only
/// while the field has the focus. The caret restarts its blink on every edit and follows the field
/// when its panel moves. A saved field saves its parts with it.
///
/// The label text is stored as given; markup is parsed when it is drawn. Text that the user or a
/// file supplied should go through [`StyledText::escape`](asciibevy::StyledText::escape) first.
///
/// # Label width
///
/// The label comes first and the text after it. The label's width is the first that is set of: the
/// field's own ([`with_label_width`](Self::with_label_width)), then the [`TextFieldSkin`]'s, then
/// half of the row (see [`labeled_row`]). A width wider than the row is cut to the row, and
/// `Some(0)` gives the label no columns, so the text takes the whole row. The checkbox has its
/// own rule (the label comes after the mark). The split counts one cell per column of the row;
/// the text itself is measured with the grid's wide-character setting, but a wide (CJK) label is
/// not measured yet.
///
/// # Skins and drawing
///
/// Settings win in this order: the field's own, then a [`TextFieldSkin`] component on it, then the
/// app-wide skin (the `DefaultSkin<TextFieldSkin>` resource). Add [`CustomDrawn`] to draw the field
/// yourself (the caret layer stays the library's): keys, focus, and events keep working, and
/// `text()`, `caret_index()`, and [`WidgetLook`] tell you what to draw. Removing `CustomDrawn`
/// makes the library draw it again.
///
/// ```ignore
/// commands.entity(terminal).push_layer((
///     GridTextField::new("Name", "Ada"),
///     Panel::new(CellRectangle::new(2, 8, 40, 1)),
/// ));
///
/// app.add_observer(|changed: On<ValueChanged<String>>| {
///     if changed.is_original() {
///         // `changed.value` is the whole text after the edit.
///     }
/// });
/// ```
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default)]
#[require(Focusable)]
pub struct GridTextField {
    label: String,
    text: String,
    caret: TextCaret,
    #[reflect(default)]
    label_width: Option<u32>,
    // The grid setting the caret was built with; `None` until the field has seen its grid.
    #[reflect(default)]
    wide_characters: Option<WideCharacters>,
    // Counts the edits, so the caret layer restarts its blink.
    #[reflect(default)]
    blink_epoch: u32,
}

impl Default for GridTextField {
    fn default() -> Self {
        Self::new("", "")
    }
}

/// What a key did to a field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KeyOutcome {
    /// The key means nothing to a text field.
    Ignored,
    /// The caret moved (or stayed at an end).
    Moved,
    /// The text changed.
    Edited,
}

impl GridTextField {
    /// A text field with `label` and starting `text`, the caret after the text. The label is stored
    /// as given and may use the markup of [`WrappedText`], parsed when it is drawn; the text is
    /// plain.
    ///
    /// ```ignore
    /// GridTextField::new("Name", "Ada")
    /// ```
    #[must_use]
    pub fn new(label: impl Into<String>, text: impl Into<String>) -> Self {
        let text = text.into();
        let mut caret = TextCaret::new(0);
        caret.end(&text);
        Self {
            label: label.into(),
            text,
            caret,
            label_width: None,
            wide_characters: None,
            blink_epoch: 0,
        }
    }

    /// This field giving its label `cells` columns, instead of the skin's width or half the row
    /// (see the type's "Label width" section). `0` gives the text the whole row.
    ///
    /// ```ignore
    /// GridTextField::new("Name", "").with_label_width(8)
    /// ```
    #[must_use]
    pub const fn with_label_width(mut self, cells: u32) -> Self {
        self.label_width = Some(cells);
        self
    }

    /// The text.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Replaces the text and puts the caret after it. Sends nothing: [`ValueChanged`] is for the
    /// user's input. The same text changes nothing, and the caret stays where it is. To reset the
    /// field and tell the observers that listen for changes, trigger the event yourself:
    ///
    /// ```ignore
    /// field.set_text("Grace");
    /// commands.trigger(ValueChanged { widget: field_entity, value: "Grace".to_owned() });
    /// ```
    ///
    /// Returns whether the text changed. To sync it every frame without marking the field changed,
    /// use [`SetIfChanged`](crate::SetIfChanged):
    ///
    /// ```ignore
    /// field.set_if_changed(|field| field.set_text(profile.name.clone()));
    /// ```
    pub fn set_text(&mut self, text: impl Into<String>) -> bool {
        let text = text.into();
        if self.text == text {
            return false;
        }
        self.text = text;
        self.caret.end(&self.text);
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

    /// Replaces the label width set on this field: `Some(cells)` as for
    /// [`with_label_width`](Self::with_label_width), `None` to let the skin decide. Sends nothing,
    /// and the same width changes nothing. Returns whether it changed.
    pub fn set_label_width(&mut self, label_width: Option<u32>) -> bool {
        if self.label_width == label_width {
            return false;
        }
        self.label_width = label_width;
        true
    }

    /// The label width set on this field, or `None` when the skin decides.
    #[must_use]
    pub const fn label_width(&self) -> Option<u32> {
        self.label_width
    }

    /// The caret as a byte offset into the text, always on a character boundary. The end of the
    /// text is `text().len()`.
    #[must_use]
    pub const fn caret_index(&self) -> usize {
        self.caret.index()
    }

    /// Puts the caret at byte `index`: the end of the text when `index` is past it, and the start
    /// of the character when `index` is inside one. Sends nothing.
    ///
    /// ```ignore
    /// field.set_caret_index(0);
    /// ```
    ///
    /// Returns whether the caret moved.
    pub fn set_caret_index(&mut self, index: usize) -> bool {
        let before = self.caret.index();
        self.caret.set_index(&self.text, index);
        self.caret.index() != before
    }

    /// Applies one key. `typed` is the text the key produced, when the system knows it.
    fn handle_key(&mut self, key: &Key, typed: Option<&str>) -> KeyOutcome {
        match key {
            Key::ArrowLeft => self.move_caret(TextCaret::move_left),
            Key::ArrowRight => self.move_caret(TextCaret::move_right),
            Key::Home => self.move_caret(TextCaret::home),
            Key::End => self.move_caret(TextCaret::end),
            Key::Backspace => self.backspace(),
            Key::Delete => self.delete_forward(),
            _ => self.type_text(key, typed),
        }
    }

    fn move_caret(&mut self, movement: fn(&mut TextCaret, &str)) -> KeyOutcome {
        movement(&mut self.caret, &self.text);
        KeyOutcome::Moved
    }

    fn backspace(&mut self) -> KeyOutcome {
        let end = self.caret.index();
        if end == 0 {
            return KeyOutcome::Ignored;
        }
        self.caret.move_left(&self.text);
        let start = self.caret.index();
        self.text.replace_range(start..end, "");
        self.caret.set_index(&self.text, start);
        KeyOutcome::Edited
    }

    fn delete_forward(&mut self) -> KeyOutcome {
        let start = self.caret.index();
        let Some(next) = self.text[start..].chars().next() else {
            return KeyOutcome::Ignored;
        };
        self.text.replace_range(start..start + next.len_utf8(), "");
        self.caret.set_index(&self.text, start);
        KeyOutcome::Edited
    }

    fn type_text(&mut self, key: &Key, typed: Option<&str>) -> KeyOutcome {
        let fallback = match key {
            Key::Character(text) => Some(text.as_str()),
            Key::Space => Some(" "),
            _ => None,
        };
        let Some(typed) = typed.or(fallback) else {
            return KeyOutcome::Ignored;
        };
        // Enter, Tab, and Escape come with control characters as their text.
        let clean: String = typed
            .chars()
            .filter(|character| !character.is_control())
            .collect();
        if clean.is_empty() {
            return KeyOutcome::Ignored;
        }
        let index = self.caret.index();
        self.text.insert_str(index, &clean);
        self.caret.set_index(&self.text, index + clean.len());
        KeyOutcome::Edited
    }

    /// Puts the caret on the character under `column` of the field, and restarts the blink.
    fn place_caret_at_column(&mut self, column: u32) {
        self.caret.set_column(&self.text, column);
        self.blink_epoch = self.blink_epoch.wrapping_add(1);
    }

    /// Builds the caret again for a field `width` cells wide on a grid that counts wide characters
    /// as `wide_characters` says, keeping its place in the text.
    fn rebuild_caret(&mut self, width: u32, wide_characters: WideCharacters) {
        let mut caret = TextCaret::new(width).with_wide_characters(wide_characters);
        caret.set_index(&self.text, self.caret.index());
        self.caret = caret;
        self.wide_characters = Some(wide_characters);
    }
}

/// How text fields look: the caret glyph and paint, whether it blinks, the label width, and a paint
/// for each look. Make it app-wide with `app.insert_default_skin(skin)` (see
/// [`DefaultSkinAppExt`](crate::DefaultSkinAppExt)), or put it on one field to restyle that field
/// only. Looks without a paint use the [`WidgetTheme`], and a caret without a paint uses the
/// theme's `caret` paint.
///
/// ```ignore
/// app.insert_default_skin(
///     TextFieldSkin::default()
///         .with_caret_glyph('|')
///         .with_caret_paint(CellPaint::foreground(Color::srgb(1.0, 0.5, 0.2)))
///         .with_blink(false),
/// );
/// ```
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default)]
pub struct TextFieldSkin {
    caret_glyph: char,
    #[reflect(default)]
    caret_paint: Option<CellPaint>,
    blink: bool,
    #[reflect(default)]
    label_width: Option<u32>,
    paints: LookPaints,
}

impl Default for TextFieldSkin {
    fn default() -> Self {
        Self {
            caret_glyph: '_',
            caret_paint: None,
            blink: true,
            label_width: None,
            paints: LookPaints::default(),
        }
    }
}

impl TextFieldSkin {
    /// This skin drawing the caret as `glyph`.
    #[must_use]
    pub const fn with_caret_glyph(mut self, glyph: char) -> Self {
        self.caret_glyph = glyph;
        self
    }

    /// This skin painting the caret with `paint`. Without it the caret uses
    /// [`WidgetTheme::caret`].
    #[must_use]
    pub const fn with_caret_paint(mut self, paint: CellPaint) -> Self {
        self.caret_paint = Some(paint);
        self
    }

    /// This skin with a blinking caret (`true`, the default) or a steady one.
    #[must_use]
    pub const fn with_blink(mut self, blink: bool) -> Self {
        self.blink = blink;
        self
    }

    /// This skin giving the label `cells` columns, instead of half the row.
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

    /// The glyph of the caret.
    #[must_use]
    pub const fn caret_glyph(&self) -> char {
        self.caret_glyph
    }

    /// The paint of the caret, or `None` for the theme's caret paint.
    #[must_use]
    pub const fn caret_paint(&self) -> Option<CellPaint> {
        self.caret_paint
    }

    /// Whether the caret blinks.
    #[must_use]
    pub const fn blink(&self) -> bool {
        self.blink
    }

    /// The label width in columns, or `None` for half the row.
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

/// The text field systems. Order your own systems against it. Its `Update` systems run in this
/// order: `fit_carets_to_fields` (sizes each caret to its field), `edit_text_on_keys` (typing and
/// caret keys on the focused field), `sync_field_parts` (builds and places the label part and the
/// caret layer), and `sync_caret_layers` (moves, shows, and restarts the caret). Its `PostUpdate`
/// systems `draw_text_fields` and `draw_caret_layers` draw. The click handler and the caret-layer
/// zone builder are observers, and observers are not in this set.
///
/// ```ignore
/// app.add_systems(Update, read_name_field.after(TextFieldSystems));
/// ```
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TextFieldSystems;

/// The caret layer of a text field: a one-cell see-through layer, a part of the field.
#[derive(Component, Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(Component, Default)]
struct CaretLayer {
    // The field's blink epoch this layer last restarted its blink for.
    seen_epoch: u32,
    // Whether the caret was shown last frame, so showing it again restarts the blink.
    shown: bool,
}

/// The `RebuiltChild` marker for a drawing child that a rebuild observer spawns; nothing without
/// the `save_state` feature, so a spawn tuple needs no feature gate.
#[cfg(feature = "save_state")]
fn rebuilt_child() -> impl Bundle {
    asciibevy::save_state::RebuiltChild
}

/// Nothing: without the `save_state` feature no load rebuilds drawing children.
#[cfg(not(feature = "save_state"))]
fn rebuilt_child() -> impl Bundle {}

/// Gives a new caret layer the zone that blinks its one cell. A caret layer that a savestate load
/// brings back gets its zone again here, because the zone is rebuilt, not saved.
fn give_zone_to_caret_layer(added: On<Add<CaretLayer>>, mut commands: Commands) {
    commands.spawn((
        CellEffectZone::new(
            CellRectangle::new(0, 0, 1, 1),
            [CellEffect::blink(BLINK_PERIOD_SECONDS)],
        ),
        ChildOf(added.entity),
        rebuilt_child(),
    ));
}

/// Keeps the caret of every field as wide as the field's text area, and counting wide characters
/// as its grid does.
fn fit_carets_to_fields(
    skins: SkinQuery<TextFieldSkin>,
    mut fields: Query<(Entity, Mut<GridTextField>, &TerminalGrid, &Panel)>,
) {
    for (widget, mut field, grid, panel) in &mut fields {
        let Some(skin) = skins.get(widget) else {
            warn_missing_skin();
            continue;
        };
        // The width comes from the panel, which is known at spawn; the grid is sized later.
        let width = labeled_row(
            panel.content_area(panel.rectangle()),
            field.label_width().or(skin.label_width()),
        )
        .control
        .width;
        let wide_characters = grid.wide_characters();
        if field.caret.field_width_cells() != width
            || field.wide_characters != Some(wide_characters)
        {
            field.rebuild_caret(width, wide_characters);
        }
    }
}

/// Warns once that a text field has no skin to be drawn or placed with.
fn warn_missing_skin() {
    warn_once!(
        "A GridTextField has no TextFieldSkin and no DefaultSkin<TextFieldSkin> resource exists; \
         insert one with `app.insert_default_skin(TextFieldSkin::default())`"
    );
}

/// Edits the text of the field that has the keys.
fn edit_text_on_keys(
    mut keys: MessageReader<KeyboardInput>,
    held: Res<ButtonInput<KeyCode>>,
    focus: Res<Focus>,
    mut fields: Query<&mut GridTextField, Without<WidgetDisabled>>,
    mut commands: Commands,
) {
    // Read the messages even when nobody wants them, so old keys cannot edit a field that gets
    // the focus a frame later.
    let pressed: Vec<&KeyboardInput> = keys
        .read()
        .filter(|key| key.state == ButtonState::Pressed)
        .collect();
    // No focus, a focus on another kind of widget, or a disabled field is the normal case.
    let Some(widget) = focus.current() else {
        return;
    };
    let Ok(mut field) = fields.get_mut(widget) else {
        return;
    };
    let control = held.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]);
    let alt = held.any_pressed([KeyCode::AltLeft, KeyCode::AltRight]);
    let super_key = held.any_pressed([KeyCode::SuperLeft, KeyCode::SuperRight]);
    for key in pressed {
        // Chords belong to the game or the OS. AltGr is the exception: Windows reports it as
        // Control plus Alt, and the key then produces text (such as `@`), which is typed.
        let produces_text = key.text.as_deref().is_some_and(|text| !text.is_empty());
        let alt_gr = control && alt && produces_text;
        if super_key || (control && !alt_gr) || (alt && !produces_text) {
            continue;
        }
        // Keys that mean nothing to a field must not mark it as changed.
        let outcome = field
            .bypass_change_detection()
            .handle_key(&key.logical_key, key.text.as_deref());
        if outcome == KeyOutcome::Ignored {
            continue;
        }
        field.set_changed();
        field.blink_epoch = field.blink_epoch.wrapping_add(1);
        if outcome == KeyOutcome::Edited {
            commands.trigger(ValueChanged {
                widget,
                value: field.text().to_owned(),
            });
        }
    }
}

/// A text field's state and panel, for placing the caret.
type ClickedField = (Mut<'static, GridTextField>, &'static Panel);

/// Puts the caret on the character that was clicked with the main button.
fn place_caret_on_click(
    click: On<CellClicked>,
    skins: SkinQuery<TextFieldSkin>,
    mut fields: Query<ClickedField, Without<WidgetDisabled>>,
) {
    if click.button != PointerButton::Primary {
        return;
    }
    // Most layers are not text fields, and a disabled field ignores the pointer.
    let Ok((mut field, panel)) = fields.get_mut(click.layer) else {
        return;
    };
    let Some(skin) = skins.get(click.layer) else {
        warn_missing_skin();
        return;
    };
    // The click is in the layer's own cells, which start at 0, 0.
    let rectangle = panel.rectangle();
    let area = panel.content_area(CellRectangle::new(0, 0, rectangle.width, rectangle.height));
    let control = labeled_row(area, field.label_width().or(skin.label_width())).control;
    // A click on the label side lands left of the text and places no caret.
    if let Ok(column) = u32::try_from(click.cell.x - control.x) {
        field.place_caret_at_column(column);
    }
}

/// What the label and caret parts of a field are placed from.
type FieldLayout = (
    Entity,
    Ref<'static, GridTextField>,
    &'static Panel,
    Option<&'static ChildOf>,
    Has<WidgetDisabled>,
    Option<&'static Visibility>,
    Option<&'static Parts>,
);

/// The label part of a field: a label layer that is a part of some widget.
type LabelPartQuery<'world, 'state> = Query<
    'world,
    'state,
    (
        Mut<'static, GridLabel>,
        Mut<'static, Panel>,
        Mut<'static, Visibility>,
        Has<WidgetDisabled>,
    ),
    (With<PartOf>, Without<GridTextField>, Without<CaretLayer>),
>;

/// Builds the label and caret parts of a new field, and keeps the label's text, place, visibility,
/// and disabled state current.
fn sync_field_parts(
    skins: SkinQuery<TextFieldSkin>,
    fields: Query<FieldLayout>,
    carets: Query<(), With<CaretLayer>>,
    mut label_parts: LabelPartQuery,
    mut commands: Commands,
) -> Result {
    for (widget, field, panel, child_of, disabled, visibility, parts) in &fields {
        let Some(skin) = skins.get(widget) else {
            warn_missing_skin();
            continue;
        };
        let area = panel.content_area(panel.rectangle());
        let label_area = labeled_row(area, field.label_width().or(skin.label_width())).label;
        let hidden = is_hidden(visibility);
        // Tried again each frame, so adding the parent later works.
        let Some(child_of) = child_of else {
            warn_once!(
                "A GridTextField is not a layer of a stack, so its label and caret are not \
                 drawn; push it with `commands.entity(terminal).push_layer((\
                 GridTextField::new(..), Panel::new(..)))`"
            );
            continue;
        };
        if find_part(parts, |part| carets.contains(part)).is_none() {
            // The caret layer's place and visibility follow in `sync_caret_layers`.
            commands.spawn((
                Name::new("Text field caret"),
                CaretLayer::default(),
                Panel::new(CellRectangle::new(0, 0, 1, 1)).with_blank(Cell::TRANSPARENT),
                OverlayLayer,
                Visibility::Hidden,
                PartOf(widget),
                ChildOf(child_of.parent()),
            ));
        }
        let Some(part) = find_part(parts, |part| label_parts.contains(part)) else {
            commands.spawn((
                Name::new("Text field label"),
                GridLabel::new(field.label()),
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
            continue;
        };
        // `find_part` just found it in the same query.
        let (mut label, mut part_panel, mut part_visibility, part_disabled) =
            label_parts.get_mut(part)?;
        update_label_part(
            label.reborrow(),
            part_panel.reborrow(),
            field.label(),
            label_area,
        );
        follow_visibility(part_visibility.reborrow(), hidden);
        follow_disabled(commands.reborrow(), part, part_disabled, disabled);
    }
    Ok(())
}

/// What a field's caret layer is placed from.
type CaretFieldQuery<'world, 'state> = Query<
    'world,
    'state,
    (
        Ref<'static, GridTextField>,
        &'static Panel,
        Has<WidgetDisabled>,
        Option<&'static Visibility>,
    ),
    Without<CaretLayer>,
>;

/// A caret layer with the part data it is placed and shown from.
type CaretLayerQuery<'world, 'state> = Query<
    'world,
    'state,
    (
        &'static PartOf,
        Mut<'static, CaretLayer>,
        Mut<'static, Panel>,
        Mut<'static, Visibility>,
        Option<&'static Children>,
    ),
>;

/// Moves every caret layer onto its field's caret cell, shows it only while the field has the
/// focus, and restarts its blink after an edit or when it appears.
fn sync_caret_layers(
    skins: SkinQuery<TextFieldSkin>,
    focus: Res<Focus>,
    fields: CaretFieldQuery,
    mut layers: CaretLayerQuery,
    mut zones: Query<&mut CellEffectZone>,
) {
    for (part_of, mut layer, mut layer_panel, mut visibility, children) in &mut layers {
        let widget = part_of.compound();
        // A layer whose field lost its text field component waits to be despawned with it.
        let Ok((field, panel, disabled, widget_visibility)) = fields.get(widget) else {
            continue;
        };
        let Some(skin) = skins.get(widget) else {
            warn_missing_skin();
            continue;
        };
        let area = panel.content_area(panel.rectangle());
        let control = labeled_row(area, field.label_width().or(skin.label_width())).control;
        let (_, column) = field.caret.view(&field.text);
        let cell = CellRectangle::new(control.x + column.cast_signed(), control.y, 1, 1);
        if layer_panel.rectangle() != cell {
            layer_panel.set_rectangle(cell);
        }
        let shown = !disabled
            && !is_hidden(widget_visibility)
            && focus.current() == Some(widget)
            && column < control.width;
        visibility.set_if_neq(if shown {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
        let restart = (shown && !layer.shown) || layer.seen_epoch != field.blink_epoch;
        if layer.shown != shown {
            layer.shown = shown;
        }
        if layer.seen_epoch != field.blink_epoch {
            layer.seen_epoch = field.blink_epoch;
        }
        let zone_entities: &[Entity] = children.map_or(&[][..], |children| &**children);
        for zone_entity in zone_entities {
            // Other children of the layer are not zones.
            let Ok(mut zone) = zones.get_mut(*zone_entity) else {
                continue;
            };
            if restart {
                zone.restart();
            }
            if skin.blink() == zone.effects().is_empty() {
                zone.set_effects(if skin.blink() {
                    vec![CellEffect::blink(BLINK_PERIOD_SECONDS)]
                } else {
                    Vec::new()
                });
            }
        }
    }
}

/// What a field is drawn from.
type FieldDrawQuery<'world, 'state> = Query<
    'world,
    'state,
    (
        Entity,
        Ref<'static, GridTextField>,
        Ref<'static, WidgetLook>,
        Option<Ref<'static, Panel>>,
        Option<&'static mut DrawnSize>,
        Has<RedrawRequested>,
        GridWriter,
    ),
    Without<CustomDrawn>,
>;

/// Draws the visible part of the text of every field that changed, or whose grid was just sized.
fn draw_text_fields(
    skins: SkinQuery<TextFieldSkin>,
    theme: Res<WidgetTheme>,
    mut fields: FieldDrawQuery,
    mut commands: Commands,
) {
    for (widget, field, look, panel, drawn, redraw_requested, mut grid) in &mut fields {
        let size = UVec2::new(grid.width(), grid.height());
        // The panel has not sized the layer yet; nothing written now would stay.
        if size.x == 0 || size.y == 0 {
            continue;
        }
        let sized_before = drawn.as_deref().is_some_and(|drawn| drawn.0 == size);
        let changed = field.is_changed()
            || look.is_changed()
            || panel.as_ref().is_some_and(DetectChanges::is_changed)
            || skins.is_changed(widget)
            || theme.is_changed()
            || redraw_requested;
        if sized_before && !changed {
            continue;
        }
        let Some(skin) = skins.get(widget) else {
            warn_missing_skin();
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
        let control = labeled_row(area, field.label_width().or(skin.label_width())).control;
        let (visible, _) = field.caret.view(&field.text);
        grid.write_row(control, 0, visible, paint);
    }
}

/// What a caret layer is drawn from.
type CaretDrawQuery<'world, 'state> = Query<
    'world,
    'state,
    (
        Entity,
        &'static PartOf,
        Option<&'static mut DrawnSize>,
        GridWriter,
    ),
    With<CaretLayer>,
>;

/// Draws the caret glyph into the one cell of every caret layer, when the layer was just sized or
/// the skin changed.
fn draw_caret_layers(
    skins: SkinQuery<TextFieldSkin>,
    theme: Res<WidgetTheme>,
    mut layers: CaretDrawQuery,
    mut commands: Commands,
) {
    for (layer, part_of, drawn, mut grid) in &mut layers {
        let size = UVec2::new(grid.width(), grid.height());
        if size.x == 0 || size.y == 0 {
            continue;
        }
        let widget = part_of.compound();
        let sized_before = drawn.as_deref().is_some_and(|drawn| drawn.0 == size);
        if sized_before && !skins.is_changed(widget) && !theme.is_changed() {
            continue;
        }
        let Some(skin) = skins.get(widget) else {
            warn_missing_skin();
            continue;
        };
        match drawn {
            Some(mut drawn) => drawn.0 = size,
            None => {
                commands.entity(layer).try_insert(DrawnSize(size));
            }
        }
        let paint = skin.caret_paint().unwrap_or(theme.caret);
        let mut buffer = [0_u8; 4];
        let glyph: &str = skin.caret_glyph().encode_utf8(&mut buffer);
        grid.write_row(grid.area(), 0, glyph, paint);
    }
}

pub(super) fn add_text_field_support(app: &mut App) {
    add_part_saving_support(app);
    app.insert_default_skin(TextFieldSkin::default())
        .register_type::<GridTextField>()
        .register_type::<TextFieldSkin>()
        .register_type::<TextCaret>()
        .register_type::<CaretLayer>()
        .register_type::<DefaultSkin<TextFieldSkin>>()
        .register_saved_component::<GridTextField>()
        .register_saved_component::<TextFieldSkin>()
        .register_saved_component::<CaretLayer>()
        .register_saved_resource::<DefaultSkin<TextFieldSkin>>()
        .mark_custom_redraw_on::<GridTextField, TextFieldSkin>()
        .add_observer(give_zone_to_caret_layer)
        .add_observer(place_caret_on_click)
        .add_systems(
            Update,
            (
                fit_carets_to_fields,
                edit_text_on_keys,
                sync_field_parts,
                sync_caret_layers,
            )
                .chain()
                .after(FocusSystems)
                .after(WidgetLookSystems)
                .in_set(TextFieldSystems),
        )
        .add_systems(
            PostUpdate,
            (draw_text_fields, draw_caret_layers)
                .after(GridDrawSystems)
                .before(TerminalSystems::SyncGrids)
                .in_set(TextFieldSystems),
        );
}

#[cfg(test)]
mod tests {
    use asciibevy::prelude::HeadlessTerminalPlugin;
    use bevy::picking::pointer::PointerId;

    use super::*;

    #[derive(Resource, Default)]
    struct Changes(Vec<(Entity, String)>);

    fn field_app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, HeadlessTerminalPlugin));
        crate::focus::add_focus_support(&mut app);
        crate::looks::add_looks_support(&mut app);
        crate::label::add_label_support(&mut app);
        add_text_field_support(&mut app);
        app.init_resource::<Changes>().add_observer(
            |changed: On<ValueChanged<String>>, mut log: ResMut<Changes>| {
                log.0.push((changed.widget, changed.value.clone()));
            },
        );
        app.update();
        app
    }

    fn press(app: &mut App, key_code: KeyCode, logical_key: Key, text: Option<&str>) {
        app.world_mut().write_message(KeyboardInput {
            key_code,
            logical_key,
            state: ButtonState::Pressed,
            text: text.map(Into::into),
            repeat: false,
            window: Entity::PLACEHOLDER,
        });
        app.update();
    }

    fn type_character(app: &mut App, character: &str) {
        press(
            app,
            KeyCode::KeyA,
            Key::Character(character.into()),
            Some(character),
        );
    }

    fn focused_field(app: &mut App, text: &str) -> Entity {
        let field = app.world_mut().spawn(GridTextField::new("Name", text)).id();
        app.world_mut().resource_mut::<Focus>().set(field);
        app.update();
        field
    }

    fn text_of(app: &App, field: Entity) -> String {
        app.world()
            .get::<GridTextField>(field)
            .map(|component| component.text().to_owned())
            .unwrap_or_default()
    }

    fn changes(app: &App) -> Vec<String> {
        app.world()
            .resource::<Changes>()
            .0
            .iter()
            .map(|(_, text)| text.clone())
            .collect()
    }

    #[test]
    fn typing_inserts_at_the_caret_and_sends_the_whole_text() {
        let mut app = field_app();
        let field = focused_field(&mut app, "Ad");
        type_character(&mut app, "a");
        press(&mut app, KeyCode::ArrowLeft, Key::ArrowLeft, None);
        type_character(&mut app, "X");
        assert_eq!(text_of(&app, field), "AdXa");
        assert_eq!(changes(&app), ["Ada", "AdXa"]);
    }

    #[test]
    fn space_types_a_space_even_without_text() {
        let mut app = field_app();
        let field = focused_field(&mut app, "A");
        press(&mut app, KeyCode::Space, Key::Space, None);
        assert_eq!(text_of(&app, field), "A ");
    }

    #[test]
    fn backspace_and_delete_remove_one_character_each() {
        let mut app = field_app();
        let field = focused_field(&mut app, "abc");
        press(&mut app, KeyCode::Backspace, Key::Backspace, None);
        assert_eq!(text_of(&app, field), "ab");
        press(&mut app, KeyCode::Home, Key::Home, None);
        press(&mut app, KeyCode::Delete, Key::Delete, None);
        assert_eq!(text_of(&app, field), "b");
        assert_eq!(changes(&app), ["ab", "b"]);
    }

    #[test]
    fn backspace_at_the_start_and_delete_at_the_end_change_nothing() {
        let mut app = field_app();
        let field = focused_field(&mut app, "ab");
        press(&mut app, KeyCode::Delete, Key::Delete, None);
        press(&mut app, KeyCode::Home, Key::Home, None);
        press(&mut app, KeyCode::Backspace, Key::Backspace, None);
        assert_eq!(text_of(&app, field), "ab");
        assert!(changes(&app).is_empty());
    }

    #[test]
    fn moving_the_caret_sends_nothing_but_restarts_the_blink() {
        let mut app = field_app();
        let field = focused_field(&mut app, "ab");
        let before = app
            .world()
            .get::<GridTextField>(field)
            .map(|component| component.blink_epoch);
        press(&mut app, KeyCode::ArrowLeft, Key::ArrowLeft, None);
        press(&mut app, KeyCode::End, Key::End, None);
        let after = app
            .world()
            .get::<GridTextField>(field)
            .map(|component| (component.blink_epoch, component.caret_index()));
        assert_eq!(after, Some((before.unwrap_or_default() + 2, 2)));
        assert!(changes(&app).is_empty());
    }

    #[test]
    fn wide_characters_are_removed_and_moved_over_whole() {
        let mut app = field_app();
        let field = focused_field(&mut app, "a中b");
        press(&mut app, KeyCode::ArrowLeft, Key::ArrowLeft, None);
        press(&mut app, KeyCode::Backspace, Key::Backspace, None);
        assert_eq!(text_of(&app, field), "ab");
        press(&mut app, KeyCode::Delete, Key::Delete, None);
        assert_eq!(text_of(&app, field), "a");
    }

    #[test]
    fn enter_tab_and_escape_are_left_alone() {
        let mut app = field_app();
        let field = focused_field(&mut app, "ab");
        press(&mut app, KeyCode::Enter, Key::Enter, Some("\r"));
        press(&mut app, KeyCode::Tab, Key::Tab, Some("\t"));
        press(&mut app, KeyCode::Escape, Key::Escape, Some("\u{1b}"));
        assert_eq!(text_of(&app, field), "ab");
        assert!(changes(&app).is_empty());
    }

    #[test]
    fn control_and_super_chords_are_ignored() {
        for chord in [KeyCode::ControlLeft, KeyCode::SuperLeft] {
            let mut app = field_app();
            let field = focused_field(&mut app, "ab");
            app.world_mut()
                .resource_mut::<ButtonInput<KeyCode>>()
                .press(chord);
            type_character(&mut app, "x");
            press(&mut app, KeyCode::Backspace, Key::Backspace, None);
            assert_eq!(text_of(&app, field), "ab", "{chord:?}");
        }
    }

    #[test]
    fn alt_chords_without_text_are_ignored_but_alt_gr_characters_are_typed() {
        let mut app = field_app();
        let field = focused_field(&mut app, "ab");
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::AltRight);
        press(&mut app, KeyCode::ArrowLeft, Key::ArrowLeft, None);
        press(&mut app, KeyCode::KeyQ, Key::Character("q".into()), None);
        assert_eq!(text_of(&app, field), "ab");
        // Alt alone with a produced character, and Windows' AltGr (Control plus Alt).
        press(
            &mut app,
            KeyCode::KeyQ,
            Key::Character("@".into()),
            Some("@"),
        );
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::ControlLeft);
        press(
            &mut app,
            KeyCode::KeyQ,
            Key::Character("€".into()),
            Some("€"),
        );
        assert_eq!(text_of(&app, field), "ab@€");
        // Control plus Alt without text stays a chord.
        press(&mut app, KeyCode::KeyQ, Key::Character("q".into()), None);
        assert_eq!(text_of(&app, field), "ab@€");
    }

    #[test]
    fn setters_that_change_nothing_leave_the_values_alone() {
        let mut field = GridTextField::new("A", "abc").with_label_width(4);
        field.set_caret_index(1);
        let before = field.clone();
        field.set_text("abc");
        field.set_label("A");
        field.set_label_width(Some(4));
        assert_eq!(field, before);
        assert_eq!(field.caret_index(), 1);
        field.set_text("abcd");
        assert_eq!(field.caret_index(), 4);
        field.set_label_width(None);
        assert_eq!(field.label_width(), None);
    }

    fn spawn_with_panel(app: &mut App) -> Entity {
        let stack = app.world_mut().spawn_empty().id();
        app.world_mut()
            .spawn((
                GridTextField::new("Name", "Ada"),
                Panel::new(CellRectangle::new(0, 0, 20, 1)),
                ChildOf(stack),
            ))
            .id()
    }

    fn part_visibilities(app: &mut App, field: Entity) -> Vec<Visibility> {
        let parts: Vec<Entity> = app
            .world()
            .get::<Parts>(field)
            .map(|parts| parts.to_vec())
            .unwrap_or_default();
        parts
            .into_iter()
            .filter_map(|part| app.world().get::<Visibility>(part).copied())
            .collect()
    }

    #[test]
    fn hiding_the_field_hides_its_label_part_and_its_caret() {
        let mut app = field_app();
        let field = spawn_with_panel(&mut app);
        app.world_mut().resource_mut::<Focus>().set(field);
        app.update();
        app.update();
        app.update();
        let shown = part_visibilities(&mut app, field);
        assert_eq!(shown.len(), 2);
        assert!(shown.contains(&Visibility::Inherited));
        app.world_mut().entity_mut(field).insert(Visibility::Hidden);
        app.update();
        let hidden = part_visibilities(&mut app, field);
        assert_eq!(hidden, [Visibility::Hidden, Visibility::Hidden]);
    }

    #[test]
    fn the_caret_is_sized_from_the_panel_before_the_grid_is_sized() {
        let mut app = field_app();
        let field = spawn_with_panel(&mut app);
        app.update();
        // 20 columns, half for the label: the text area is 10 columns wide.
        let width = app
            .world()
            .get::<GridTextField>(field)
            .map(|component| component.caret.field_width_cells());
        assert_eq!(width, Some(10));
    }

    fn middle_glyph(app: &App, field: Entity) -> Option<char> {
        app.world()
            .get::<TerminalGrid>(field)
            .and_then(|grid| grid.get(IVec2::new(5, 0)))
            .map(Cell::glyph)
    }

    #[test]
    fn removing_custom_drawn_draws_the_field_again() {
        let mut app = field_app();
        // There is no panel here to size the caret, so the test sizes it itself.
        let mut sized = GridTextField::new("N", "abc");
        sized.rebuild_caret(5, WideCharacters::OneCell);
        let field = app
            .world_mut()
            .spawn((
                sized,
                TerminalGrid::from(GridCanvas::new(10, 1, Cell::default())),
            ))
            .id();
        app.update();
        // Half of 10 columns for the label: the text starts at column 5.
        assert_eq!(middle_glyph(&app, field), Some('a'));
        app.world_mut().entity_mut(field).insert(CustomDrawn);
        app.update();
        if let Some(mut component) = app.world_mut().get_mut::<GridTextField>(field) {
            component.set_text("xyz");
        }
        app.update();
        assert_eq!(middle_glyph(&app, field), Some('a'));
        app.world_mut().entity_mut(field).remove::<CustomDrawn>();
        app.update();
        assert_eq!(middle_glyph(&app, field), Some('x'));
    }

    #[test]
    fn a_field_without_the_focus_or_disabled_ignores_the_keys() {
        let mut app = field_app();
        let plain = app.world_mut().spawn(GridTextField::new("A", "")).id();
        let disabled = app
            .world_mut()
            .spawn((GridTextField::new("B", ""), WidgetDisabled))
            .id();
        app.update();
        type_character(&mut app, "x");
        app.world_mut().resource_mut::<Focus>().set(disabled);
        app.update();
        type_character(&mut app, "y");
        assert_eq!(text_of(&app, plain), "");
        assert_eq!(text_of(&app, disabled), "");
    }

    #[test]
    fn an_old_key_does_not_edit_a_field_that_gets_the_focus_later() {
        let mut app = field_app();
        let field = app.world_mut().spawn(GridTextField::new("A", "")).id();
        type_character(&mut app, "x");
        app.world_mut().resource_mut::<Focus>().set(field);
        app.update();
        assert_eq!(text_of(&app, field), "");
    }

    #[test]
    fn set_text_puts_the_caret_at_the_end_and_sends_nothing() {
        let mut app = field_app();
        let field = focused_field(&mut app, "ab");
        if let Some(mut component) = app.world_mut().get_mut::<GridTextField>(field) {
            component.set_text("hello");
        }
        app.update();
        type_character(&mut app, "!");
        assert_eq!(text_of(&app, field), "hello!");
        assert_eq!(changes(&app), ["hello!"]);
    }

    #[test]
    fn set_caret_index_corrects_an_index_inside_a_character() {
        let mut field = GridTextField::new("A", "a中b");
        field.set_caret_index(2);
        assert_eq!(field.caret_index(), 1);
        field.set_caret_index(99);
        assert_eq!(field.caret_index(), "a中b".len());
    }

    #[test]
    fn a_click_off_the_field_or_with_another_button_places_no_caret() {
        let mut app = field_app();
        let field = app.world_mut().spawn(GridTextField::new("A", "abc")).id();
        let other = app.world_mut().spawn_empty().id();
        app.update();
        for (layer, button) in [
            (other, PointerButton::Primary),
            (field, PointerButton::Secondary),
        ] {
            app.world_mut().trigger(CellClicked {
                layer,
                cell: IVec2::ZERO,
                pointer: PointerId::Mouse,
                button,
            });
        }
        app.update();
        assert_eq!(
            app.world()
                .get::<GridTextField>(field)
                .map(GridTextField::caret_index),
            Some(3)
        );
    }

    #[test]
    fn a_skin_builds_with_builders_and_reads_back() {
        let paint = CellPaint::foreground(Color::WHITE);
        let skin = TextFieldSkin::default()
            .with_caret_glyph('|')
            .with_caret_paint(paint)
            .with_blink(false)
            .with_label_width(6);
        assert_eq!(skin.caret_glyph(), '|');
        assert_eq!(skin.caret_paint(), Some(paint));
        assert!(!skin.blink());
        assert_eq!(skin.label_width(), Some(6));
        assert!(TextFieldSkin::default().blink());
    }

    #[test]
    fn rebuilding_the_caret_keeps_the_place_in_the_text() {
        let mut field = GridTextField::new("A", "a中b");
        field.set_caret_index(4);
        field.rebuild_caret(10, WideCharacters::TwoCells);
        assert_eq!(field.caret_index(), 4);
        assert_eq!(field.caret.view("a中b"), ("a中b", 3));
    }
}
