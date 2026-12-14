//! A drop-down: a one-row control that shows the chosen option and opens a list of the others.
//!
//! The drop-down is a compound of layers of one terminal. The widget layer is the control and
//! takes the keys. On top of it lie a [`GridLabel`] part on the left and a [`GridButton`] part, the
//! face, on the right, which shows the chosen option and an arrow (all layers with [`PartOf`]). While
//! it is open, a list layer (also a part) sits above every other layer of the terminal, below the
//! control or above it when there is no room. The list is a [`ListView`] with a frame.
//!
//! A list with hidden rows also has a [`GridScrollbar`] part on the right column of its frame.
//!
//! The parts are never focusable (a press on one focuses the drop-down) and their events stay
//! inside: the drop-down is the one control. It sends one [`ValueChanged<usize>`](ValueChanged) with the new index, only
//! when the user changed the choice.

use asciibevy::{TerminalSystems, prelude::*};
use bevy::{
    ecs::reflect::ReflectComponent,
    input::{
        ButtonState,
        keyboard::{Key, KeyboardInput},
        mouse::MouseScrollUnit,
    },
    picking::pointer::PointerButton,
    prelude::*,
};

use crate::{
    button::{ButtonPressed, ButtonSkin, GridButton},
    escape::{WantsEscape, WantsEscapeAppExt},
    focus::{Focus, FocusLost, FocusSystems, Focusable, WidgetDisabled, is_shown},
    label::GridLabel,
    label_part::{follow_visibility, is_hidden},
    list_view::ListView,
    looks::{ValueChanged, WidgetLook, WidgetLookSystems, WidgetTheme},
    parts::{PartOf, Parts, PropagatedEventExt},
    row_layout::labeled_row,
    save_support::SaveStateAppExt,
    scrollbar::{GridScrollbar, ScrollbarSkin},
    skin::{
        CustomDrawAppExt, CustomDrawn, DefaultSkin, DefaultSkinAppExt, LookPaints, RedrawRequested,
        SkinQuery,
    },
};

/// How many option rows an open list shows before it scrolls.
const DEFAULT_MAXIMUM_VISIBLE_ROWS: u32 = 8;

/// The wheel rows used when no `ScrollbarSkin` exists at all (the scrollbar skin's own default).
const DEFAULT_WHEEL_ROWS: usize = 3;

/// The rows the list's frame takes: the top edge and the bottom edge.
const FRAME_ROWS: u32 = 2;

/// The narrowest list: the frame plus one column.
const MINIMUM_LIST_WIDTH: u32 = 3;

/// Which side of the control an open list prefers. It is a preference, not a command: the list
/// uses the preferred side when the whole list (the options up to the maximum visible rows, plus
/// the frame) fits there, else the other side when the whole list fits there, else the side with
/// more room, where it scrolls (a tie keeps the preferred side).
///
/// ```ignore
/// // Prefers down (the default) and flips up at the bottom edge of the terminal.
/// GridDropDown::new("Language", ["English", "Mumble"], 0)
/// // Prefers up and flips down at the top edge.
/// GridDropDown::new("Quality", ["Low", "High"], 0).with_open_direction(OpenDirection::Up)
/// ```
#[derive(Reflect, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[reflect(Default)]
pub enum OpenDirection {
    /// Prefers below the control. This is the default.
    #[default]
    Down,
    /// Prefers above the control.
    Up,
}

/// A drop-down: a label, the chosen option, and a list of options that opens on a click, Enter,
/// or Space.
///
/// Push it with a `Panel` on one row. The label takes the width of the first of these that is
/// set: the drop-down's own [`with_label_width`](Self::with_label_width), then the skin's label
/// width, then half the row. The rest of the row shows the chosen option with an arrow.
///
/// Give the `Panel` one row and no frame. A framed panel keeps its frame (the engine draws it)
/// and the face part lies over it, so the face hides the frame on the right. A panel of three
/// rows or more makes a framed, taller face button (its text in the middle row), and the list
/// opens below its last row (or above its first).
///
/// The face is a [`GridButton`] part. It is drawn in the look of the drop-down (normal, focused,
/// disabled), or hovered while the pointer is over the face; it never shows the pressed look. It
/// is styled by the app-wide [`ButtonSkin`] glyphs (frame and brackets) with the paints of the
/// [`DropDownSkin`] laid over them, so a `DropDownSkin` restyles it. To replace the face by your
/// own drawing, find the part through [`Parts`] and add [`CustomDrawn`] to it.
///
/// ```ignore
/// commands.entity(terminal).push_layer((
///     GridDropDown::new("Language", ["English", "Mumble", "Elvish"], 0),
///     Panel::new(CellRectangle::new(2, 4, 30, 1)),
/// ));
///
/// app.add_observer(|changed: On<ValueChanged<usize>>| {
///     // `changed.widget` is the drop-down, `changed.value` the index of the new choice.
/// });
/// ```
///
/// # Keys and pointer
///
/// It reads keys only while it has the focus ([`Focus`]), except Escape, which closes an open list
/// without the focus. While it is focused and closed it
/// consumes Up and Down: they change the choice (no wrap), so they cannot also move something
/// else, such as a menu. Enter or Space opens the list; a click on it opens it too. Open, Up, Down,
/// Page Up, Page Down, Home, and End move the highlight, Enter or a click on a row picks it, and the
/// mouse wheel scrolls a long list. Escape, a click outside the drop-down, or losing the focus
/// closes the list with no change. A disabled ([`WidgetDisabled`]) drop-down ignores keys and
/// clicks, and its list closes.
///
/// # Events
///
/// [`ValueChanged<usize>`](ValueChanged) is sent only when the user changes the choice, with the new
/// index; setters called from code send nothing. The parts of the drop-down never send events to
/// the outside: the drop-down hears the face's [`ButtonPressed`] and stops it
/// (`propagate(false)`), so no parent above the drop-down hears it. A global observer of
/// `ButtonPressed` runs at every hop up to and including the drop-down's, so it sees a face click
/// twice: at the face (`is_original()` is true) and at the drop-down (false). Start such an observer
/// with `if !pressed.is_original() { return; }`, or better listen for `ValueChanged<usize>`.
/// Containers that hold a drop-down hear it like any other widget.
///
/// # The list's scrollbar
///
/// While the open list has hidden rows (more options than visible rows), a [`GridScrollbar`] part
/// lies on the right column of the list's frame, between the corners, so the options keep their
/// full width. The bar is a part of the drop-down (not of the list), so a press on it focuses the
/// drop-down and does not close the list, and the bar is despawned with the list. It never takes
/// the focus; the drop-down reads the keys.
///
/// The list and the bar stay in sync both ways. Keys and the wheel over the list move the bar's
/// thumb, which glides with the motion of the app-wide `ScrollbarSkin` (else the
/// [`WidgetTheme`]'s). Dragging the thumb, a click on the track, and the wheel over the bar scroll
/// the list; the highlight stays where it is. The bar's look comes from the app-wide
/// `ScrollbarSkin`, except for the track and thumb glyphs, which come from
/// [`DropDownSkin::with_list_scrollbar_glyphs`] (line glyphs that the font draws through the middle
/// of the cell, so the bar lines up with the frame). The bar's own [`ValueChanged<usize>`](ValueChanged) stops at the bar: the
/// drop-down and its parents never hear it. A global observer of `ValueChanged<usize>` still sees
/// it once, with `widget` set to the bar, so filter such an observer by the widget it expects.
///
/// One wheel notch scrolls the list by the wheel rows of the `ScrollbarSkin` (3 by default),
/// both over the list's rows and over its scrollbar. One setting,
/// `ScrollbarSkin::with_wheel_rows`, controls both; a list without a bar (few rows, or the skin
/// switch below) still uses the app-wide `ScrollbarSkin`'s wheel rows.
///
/// [`DropDownSkin::with_list_scrollbar`] with `false` brings back the scroll marks in the list's
/// last column instead of the bar.
///
/// ```ignore
/// // The default: a long list shows a scrollbar.
/// GridDropDown::new("Voice", voices, 0).with_maximum_visible_rows(5)
/// // The older look, with the up and down marks.
/// app.insert_default_skin(DropDownSkin::default().with_list_scrollbar(false));
/// ```
///
/// # Escape
///
/// An open drop-down carries [`WantsEscape`](crate::WantsEscape) from the frame it opens (the
/// key, click, and observer that open it add it at once) until a frame after it closes, so a
/// system gated with [`no_widget_wants_escape`](crate::no_widget_wants_escape) does not also react
/// to the Escape press that closes the list. The gate is global: any open drop-down blocks every
/// gated Escape system. A list that code opens with [`set_open`](Self::set_open) gets the marker
/// in the next frame.
///
/// An open list closes on Escape whether or not its drop-down has the focus, and the press does
/// not move the focus. With several lists open, one Escape closes all of them.
///
/// A hidden drop-down ([`Visibility::Hidden`]) hides its label, face, and list too, and a click on
/// it does not open the list; an open list closes when its drop-down is hidden.
///
/// # Placement
///
/// The list lies in the terminal the drop-down is a layer of, in the same cells as its `Panel`.
/// The room above and below is measured against the terminal's own grid. A stack without a base
/// grid has no known limit, so the list opens down at its full height. The list takes the font
/// of the drop-down.
///
/// # Drawing it yourself
///
/// The library draws the label part, the face part, and the open list. Add [`CustomDrawn`] to a
/// part to draw that part yourself, or to the drop-down to draw its open list yourself (the
/// library then skips it). The state stays readable through [`selected`](Self::selected),
/// [`options`](Self::options), and [`is_open`](Self::is_open). The drop-down's own layer holds no
/// drawing of the library, so it is free for yours.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component)]
#[require(Focusable)]
pub struct GridDropDown {
    label: String,
    options: Vec<String>,
    selected: usize,
    #[reflect(default)]
    label_width: Option<u32>,
    maximum_visible_rows: u32,
    open_direction: OpenDirection,
    #[reflect(default)]
    open: bool,
}

impl GridDropDown {
    /// A drop-down with `label` and `options`, with option number `selected` chosen (an index past
    /// the last option is cut to the last one). It starts closed.
    ///
    /// ```ignore
    /// GridDropDown::new("Language", ["English", "Mumble"], 1)
    /// ```
    #[must_use]
    pub fn new<OptionText>(
        label: impl Into<String>,
        options: impl IntoIterator<Item = OptionText>,
        selected: usize,
    ) -> Self
    where
        OptionText: Into<String>,
    {
        let options: Vec<String> = options.into_iter().map(Into::into).collect();
        let selected = selected.min(options.len().saturating_sub(1));
        Self {
            label: label.into(),
            options,
            selected,
            label_width: None,
            maximum_visible_rows: DEFAULT_MAXIMUM_VISIBLE_ROWS,
            open_direction: OpenDirection::Down,
            open: false,
        }
    }

    /// This drop-down giving its label `cells` columns, instead of the skin's label width or half
    /// the row.
    ///
    /// ```ignore
    /// GridDropDown::new("Language", options, 0).with_label_width(12)
    /// ```
    #[must_use]
    pub const fn with_label_width(mut self, cells: u32) -> Self {
        self.label_width = Some(cells);
        self
    }

    /// This drop-down showing at most `rows` options at once; a longer list scrolls. The default
    /// is 8, and 0 counts as 1.
    ///
    /// ```ignore
    /// GridDropDown::new("Voice", voices, 0).with_maximum_visible_rows(5)
    /// ```
    #[must_use]
    pub const fn with_maximum_visible_rows(mut self, rows: u32) -> Self {
        self.maximum_visible_rows = rows;
        self
    }

    /// This drop-down preferring to open its list on the `direction` side (the default prefers
    /// down). The list flips to the other side when the whole list only fits there; see
    /// [`OpenDirection`].
    ///
    /// ```ignore
    /// // Prefers above, and flips below at the top edge of the terminal.
    /// GridDropDown::new("Quality", levels, 2).with_open_direction(OpenDirection::Up)
    /// ```
    #[must_use]
    pub const fn with_open_direction(mut self, direction: OpenDirection) -> Self {
        self.open_direction = direction;
        self
    }

    /// The index of the chosen option. With no options it is 0 and names nothing: check
    /// [`selected_text`](Self::selected_text), which is `None` then.
    #[must_use]
    pub const fn selected(&self) -> usize {
        self.selected
    }

    /// The text of the chosen option, or `None` when there are no options.
    #[must_use]
    pub fn selected_text(&self) -> Option<&str> {
        self.options.get(self.selected).map(String::as_str)
    }

    /// The options, top to bottom.
    #[must_use]
    pub fn options(&self) -> &[String] {
        &self.options
    }

    /// The label text.
    #[must_use]
    pub fn label(&self) -> &str {
        &self.label
    }

    /// Whether the list is open.
    #[must_use]
    pub const fn is_open(&self) -> bool {
        self.open
    }

    /// The label width set on this drop-down, or `None` when the skin decides.
    #[must_use]
    pub const fn label_width(&self) -> Option<u32> {
        self.label_width
    }

    /// How many options the open list shows before it scrolls.
    #[must_use]
    pub const fn maximum_visible_rows(&self) -> u32 {
        self.maximum_visible_rows
    }

    /// Which way the list opens.
    #[must_use]
    pub const fn open_direction(&self) -> OpenDirection {
        self.open_direction
    }

    /// Chooses option `index` (an index past the last option is cut to the last one). Sends
    /// nothing, as every setter of code does; only the user's choice sends [`ValueChanged`]. A
    /// list that is open keeps its highlight where it is: close it first (see
    /// [`close`](Self::close)) when the code resets the choice.
    ///
    /// To reset the choice and tell the listeners the way a user's pick would, send the event
    /// yourself:
    ///
    /// ```ignore
    /// fn reset_language(
    ///     mut commands: Commands,
    ///     mut drop_downs: Query<(Entity, &mut GridDropDown), With<LanguageChoice>>,
    /// ) {
    ///     for (entity, mut drop_down) in &mut drop_downs {
    ///         drop_down.close();
    ///         drop_down.select(0);
    ///         commands.trigger(ValueChanged {
    ///             widget: entity,
    ///             value: drop_down.selected(),
    ///         });
    ///     }
    /// }
    /// ```
    ///
    /// Returns whether the choice changed. To sync it every frame without marking the drop-down
    /// changed, use [`SetIfChanged`](crate::SetIfChanged):
    ///
    /// ```ignore
    /// drop_down.set_if_changed(|drop_down| drop_down.select(index));
    /// ```
    pub fn select(&mut self, index: usize) -> bool {
        let index = index.min(self.options.len().saturating_sub(1));
        if self.selected == index {
            return false;
        }
        self.selected = index;
        true
    }

    /// Replaces the options. Nothing changes when `options` equal the current ones. Otherwise an
    /// open list closes, and the choice stays as an *index*: it then names whatever option is now
    /// at that place, and it is cut to the last option when the new list is shorter. Sends
    /// nothing. Returns whether anything changed. To sync it every frame without marking the
    /// drop-down changed, use [`SetIfChanged`](crate::SetIfChanged):
    ///
    /// ```ignore
    /// drop_down.set_if_changed(|drop_down| drop_down.set_options(["Elvish", "Orcish"]));
    /// ```
    pub fn set_options<OptionText>(&mut self, options: impl IntoIterator<Item = OptionText>) -> bool
    where
        OptionText: Into<String>,
    {
        let options: Vec<String> = options.into_iter().map(Into::into).collect();
        if options == self.options {
            return false;
        }
        self.options = options;
        self.selected = self.selected.min(self.options.len().saturating_sub(1));
        self.open = false;
        true
    }

    /// Replaces the label text. Nothing changes when it is the same. Returns whether the label
    /// changed; see [`select`](Self::select) for syncing every frame with
    /// [`SetIfChanged`](crate::SetIfChanged).
    ///
    /// ```ignore
    /// drop_down.set_label("Voice language");
    /// ```
    pub fn set_label(&mut self, label: impl Into<String>) -> bool {
        let label = label.into();
        if self.label == label {
            return false;
        }
        self.label = label;
        true
    }

    /// Sets the label width in columns, or `None` to let the skin (then half the row) decide.
    /// Nothing changes when it is the same. Sends nothing. Returns whether the width changed.
    ///
    /// ```ignore
    /// drop_down.set_label_width(Some(14));
    /// ```
    pub fn set_label_width(&mut self, label_width: Option<u32>) -> bool {
        if self.label_width == label_width {
            return false;
        }
        self.label_width = label_width;
        true
    }

    /// Sets how many options the open list shows before it scrolls (0 counts as 1). Nothing
    /// changes when it is the same. Sends nothing. Returns whether the number changed.
    ///
    /// ```ignore
    /// drop_down.set_maximum_visible_rows(5);
    /// ```
    pub fn set_maximum_visible_rows(&mut self, rows: u32) -> bool {
        if self.maximum_visible_rows == rows {
            return false;
        }
        self.maximum_visible_rows = rows;
        true
    }

    /// Sets which side the list prefers (see [`OpenDirection`]). The next opening uses it. Nothing
    /// changes when it is the same. Sends nothing. Returns whether the side changed.
    ///
    /// ```ignore
    /// // Prefer above; the list still flips below at the top edge.
    /// drop_down.set_open_direction(OpenDirection::Up);
    /// ```
    pub fn set_open_direction(&mut self, direction: OpenDirection) -> bool {
        if self.open_direction == direction {
            return false;
        }
        self.open_direction = direction;
        true
    }

    /// Opens (`true`) or closes (`false`) the list from code. Opening does nothing without
    /// options. Nothing changes when the list is already so. Sends nothing. Returns whether the
    /// list opened or closed.
    ///
    /// ```ignore
    /// drop_down.set_open(true);
    /// ```
    pub fn set_open(&mut self, open: bool) -> bool {
        if open { self.open() } else { self.close() }
    }

    /// Opens the list, as a click would. Nothing happens without options. Sends nothing. Returns
    /// whether the list opened.
    pub fn open(&mut self) -> bool {
        if self.options.is_empty() || self.open {
            return false;
        }
        self.open = true;
        true
    }

    /// Closes the list with no change of choice. Sends nothing. Returns whether the list closed.
    pub fn close(&mut self) -> bool {
        if !self.open {
            return false;
        }
        self.open = false;
        true
    }
}

/// How drop-downs look. Make it app-wide with `app.insert_default_skin(skin)` (see
/// [`DefaultSkinAppExt`]), or put it on one drop-down to restyle that drop-down only. The label is
/// a [`GridLabel`], restyled by [`LabelSkin`](crate::LabelSkin).
///
/// The paints cover the control's face: [`WidgetLook::Normal`], `Hovered`, `Focused`, and
/// `Disabled` (the face never shows the pressed look: a click opens the list). The open list uses
/// the normal paint for its rows and
/// [`with_highlight_paint`](Self::with_highlight_paint) (else the focused paint) for the highlighted
/// row. A look without a paint falls back to the [`WidgetTheme`].
///
/// ```ignore
/// app.insert_default_skin(
///     DropDownSkin::default()
///         .with_arrows('v', '^')
///         .with_frame(LineStyle::Rounded)
///         .with_highlight_paint(CellPaint::new(Color::BLACK, Color::srgb(0.9, 0.7, 0.2))),
/// );
/// ```
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default)]
pub struct DropDownSkin {
    closed_arrow: char,
    open_arrow: char,
    frame: LineStyle,
    selection_mark: char,
    scroll_up_mark: char,
    scroll_down_mark: char,
    list_scrollbar: bool,
    list_track: char,
    list_thumb: char,
    #[reflect(default)]
    label_width: Option<u32>,
    padding: u32,
    paints: LookPaints,
    #[reflect(default)]
    highlight_paint: Option<CellPaint>,
}

impl Default for DropDownSkin {
    fn default() -> Self {
        Self {
            closed_arrow: '\u{25bc}',
            open_arrow: '\u{25b2}',
            frame: LineStyle::Single,
            selection_mark: '\u{25ba}',
            scroll_up_mark: '\u{25b2}',
            scroll_down_mark: '\u{25bc}',
            list_scrollbar: true,
            list_track: '\u{2502}',
            list_thumb: '\u{2503}',
            label_width: None,
            padding: 1,
            paints: LookPaints::default(),
            highlight_paint: None,
        }
    }
}

impl DropDownSkin {
    /// This skin showing `closed` on the face of a closed drop-down and `open` while its list is
    /// open.
    #[must_use]
    pub const fn with_arrows(mut self, closed: char, open: char) -> Self {
        self.closed_arrow = closed;
        self.open_arrow = open;
        self
    }

    /// This skin framing the open list with `style`.
    #[must_use]
    pub const fn with_frame(mut self, style: LineStyle) -> Self {
        self.frame = style;
        self
    }

    /// This skin marking the highlighted row of the list with `glyph`.
    #[must_use]
    pub const fn with_selection_mark(mut self, glyph: char) -> Self {
        self.selection_mark = glyph;
        self
    }

    /// This skin showing `up` at the top row of a list that has more rows above, and `down` at the
    /// bottom row of a list that has more rows below. The marks show only with
    /// [`with_list_scrollbar(false)`](Self::with_list_scrollbar); the default shows a scrollbar.
    #[must_use]
    pub const fn with_scroll_marks(mut self, up: char, down: char) -> Self {
        self.scroll_up_mark = up;
        self.scroll_down_mark = down;
        self
    }

    /// This skin showing a [`GridScrollbar`] on the right edge of a list with hidden rows
    /// (`true`, the default), or the scroll marks of
    /// [`with_scroll_marks`](Self::with_scroll_marks) (`false`).
    ///
    /// ```ignore
    /// app.insert_default_skin(DropDownSkin::default().with_list_scrollbar(false));
    /// ```
    #[must_use]
    pub const fn with_list_scrollbar(mut self, list_scrollbar: bool) -> Self {
        self.list_scrollbar = list_scrollbar;
        self
    }

    /// This skin drawing the list's scrollbar with `track` and `thumb` glyphs. The defaults are the
    /// light and heavy vertical lines, which the font draws through the middle of their cells, so
    /// the bar lines up with the list's frame. The rest of the bar's look (paints, motion, wheel
    /// rows) follows the app-wide `ScrollbarSkin`.
    ///
    /// ```ignore
    /// app.insert_default_skin(DropDownSkin::default().with_list_scrollbar_glyphs('░', '█'));
    /// ```
    #[must_use]
    pub const fn with_list_scrollbar_glyphs(mut self, track: char, thumb: char) -> Self {
        self.list_track = track;
        self.list_thumb = thumb;
        self
    }

    /// This skin giving the label of every drop-down `cells` columns, instead of half the row.
    #[must_use]
    pub const fn with_label_width(mut self, cells: u32) -> Self {
        self.label_width = Some(cells);
        self
    }

    /// This skin keeping `cells` empty columns before the text of the face.
    #[must_use]
    pub const fn with_padding(mut self, cells: u32) -> Self {
        self.padding = cells;
        self
    }

    /// This skin painting `look` with `paint`. Other looks keep the [`WidgetTheme`].
    #[must_use]
    pub fn with_paint(mut self, look: WidgetLook, paint: CellPaint) -> Self {
        self.paints = self.paints.with(look, paint);
        self
    }

    /// This skin painting the highlighted row of the open list with `paint`.
    #[must_use]
    pub const fn with_highlight_paint(mut self, paint: CellPaint) -> Self {
        self.highlight_paint = Some(paint);
        self
    }

    /// The arrow of a closed drop-down.
    #[must_use]
    pub const fn closed_arrow(&self) -> char {
        self.closed_arrow
    }

    /// The arrow of an open drop-down.
    #[must_use]
    pub const fn open_arrow(&self) -> char {
        self.open_arrow
    }

    /// The frame style of the list.
    #[must_use]
    pub const fn frame(&self) -> LineStyle {
        self.frame
    }

    /// The glyph before the highlighted row.
    #[must_use]
    pub const fn selection_mark(&self) -> char {
        self.selection_mark
    }

    /// The glyph for more rows above the window.
    #[must_use]
    pub const fn scroll_up_mark(&self) -> char {
        self.scroll_up_mark
    }

    /// The glyph for more rows below the window.
    #[must_use]
    pub const fn scroll_down_mark(&self) -> char {
        self.scroll_down_mark
    }

    /// Whether a list with hidden rows shows a scrollbar (else the scroll marks).
    #[must_use]
    pub const fn list_scrollbar(&self) -> bool {
        self.list_scrollbar
    }

    /// The glyphs of the list scrollbar's track and thumb.
    #[must_use]
    pub const fn list_scrollbar_glyphs(&self) -> (char, char) {
        (self.list_track, self.list_thumb)
    }

    /// The label width in columns, or `None` for half the row.
    #[must_use]
    pub const fn label_width(&self) -> Option<u32> {
        self.label_width
    }

    /// The empty columns before the face's text.
    #[must_use]
    pub const fn padding(&self) -> u32 {
        self.padding
    }

    /// The paints, with the theme as the fallback through
    /// [`LookPaints::resolve`](crate::LookPaints::resolve).
    #[must_use]
    pub const fn paints(&self) -> &LookPaints {
        &self.paints
    }

    /// The paint of the highlighted list row, or `None` for the focused paint.
    #[must_use]
    pub const fn highlight_paint(&self) -> Option<CellPaint> {
        self.highlight_paint
    }

    fn highlight(&self, theme: &WidgetTheme) -> CellPaint {
        self.highlight_paint
            .unwrap_or_else(|| self.paints.resolve(WidgetLook::Focused, theme))
    }
}

/// The set of the drop-down systems in `Update`: reading keys, moving the highlight under the
/// pointer, spawning and despawning the open list, and spawning and syncing the label part. The
/// drawing systems (in `PostUpdate`), the pointer observers, and the Escape marker system are not
/// in it. They run after [`FocusSystems`](crate::FocusSystems), so they see this frame's focus.
/// Order a system of yours against it to see a choice made this frame, or to react before the next
/// frame.
///
/// ```ignore
/// app.add_systems(Update, show_choice.after(DropDownSystems));
/// ```
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DropDownSystems;

/// The size a layer was last drawn at, and whether its scrollbar part existed then, so a resize
/// (which clears the grid) or a bar that came or went draws it again. Private bookkeeping:
/// savestates rebuild it.
#[derive(Component, Default)]
struct DrawnSize(UVec2, bool);

/// The open list of a drop-down: a part layer. The caller never builds it.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component)]
#[require(DrawnSize)]
struct OpenList {
    #[entities]
    widget: Entity,
    view: ListView,
    /// The part of a row that the wheel has moved but not yet scrolled.
    #[reflect(default)]
    scroll_remainder: f32,
}

/// Where the list goes, in cells of the terminal, and how many option rows it shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ListPlacement {
    rectangle: CellRectangle,
    rows: usize,
}

/// Decides where the list of a drop-down goes. `anchor` is the drop-down's rectangle and `control`
/// the part of it right of the label; the list is as wide as `control` and starts at its left edge.
/// `area_rows` is the height of the terminal, or `None` when it is not known.
fn place_list(
    anchor: CellRectangle,
    control: CellRectangle,
    area_rows: Option<u32>,
    option_count: usize,
    maximum_rows: usize,
    direction: OpenDirection,
) -> ListPlacement {
    let wanted = option_count.min(maximum_rows).max(1);
    let wanted_rows = u32::try_from(wanted).unwrap_or(u32::MAX);
    let anchor_bottom = i64::from(anchor.y) + i64::from(anchor.height);
    let below = area_rows.map_or(u32::MAX, |rows| {
        u32::try_from((i64::from(rows) - anchor_bottom).max(0)).unwrap_or(0)
    });
    let above = u32::try_from(i64::from(anchor.y).max(0)).unwrap_or(0);
    let needed = wanted_rows.saturating_add(FRAME_ROWS);
    // The preferred side when the whole list fits there, else the other side when the whole list
    // fits there, else the side with more room (the list then scrolls); a tie keeps the preferred
    // side.
    let prefers_up = direction == OpenDirection::Up;
    let (preferred_room, other_room) = if prefers_up {
        (above, below)
    } else {
        (below, above)
    };
    // When the other side fits the list, it has more room than the preferred side, which does not.
    let use_other = preferred_room < needed && other_room > preferred_room;
    let upward = prefers_up != use_other;
    let room = if upward { above } else { below };
    let rows = wanted_rows.min(room.saturating_sub(FRAME_ROWS)).max(1);
    let height = rows + FRAME_ROWS;
    let height_cells = i32::try_from(height).unwrap_or(i32::MAX);
    let y = if upward {
        anchor.y.saturating_sub(height_cells)
    } else {
        i32::try_from(anchor_bottom).unwrap_or(i32::MAX)
    };
    // When neither side has room the list overlaps the control, but stays on the grid.
    let lowest = area_rows.map_or(i32::MAX, |area| {
        i32::try_from(area)
            .unwrap_or(i32::MAX)
            .saturating_sub(height_cells)
            .max(0)
    });
    let y = y.clamp(0, lowest);
    ListPlacement {
        rectangle: CellRectangle::new(control.x, y, control.width.max(MINIMUM_LIST_WIDTH), height),
        rows: usize::try_from(rows).unwrap_or(usize::MAX),
    }
}

/// Writes one glyph with `paint` at `x`, `y`.
fn put_glyph(target: &mut impl DrawTarget, x: i32, y: i32, glyph: char, paint: CellPaint) {
    target.fill_rectangle(CellRectangle::new(x, y, 1, 1), glyph, paint);
}

/// Writes `text` from `x`, `y`, cut to `columns` characters.
fn put_text(
    target: &mut impl DrawTarget,
    x: i32,
    y: i32,
    text: &str,
    columns: u32,
    paint: CellPaint,
) {
    let limit = usize::try_from(columns).unwrap_or(usize::MAX);
    for (offset, glyph) in text.chars().take(limit).enumerate() {
        let offset = i32::try_from(offset).unwrap_or(i32::MAX);
        put_glyph(target, x.saturating_add(offset), y, glyph, paint);
    }
}

/// The inside of the list: its rows, the highlight, and the scroll marks. The marks show unless
/// the skin wants the scrollbar part and `bar_shown` says it exists, so there is never a frame
/// with hidden rows and no indicator.
fn draw_list(
    target: &mut impl DrawTarget,
    options: &[String],
    view: &ListView,
    skin: &DropDownSkin,
    bar_shown: bool,
    normal: CellPaint,
    highlight: CellPaint,
) {
    let content = target.area().inset(1);
    if content.width == 0 || content.height == 0 {
        return;
    }
    target.fill_rectangle(content, ' ', normal);
    let mark_x = content.x.saturating_add_unsigned(content.width - 1);
    let text_columns = content.width.saturating_sub(3);
    for (screen_row, index) in view.visible() {
        let row_y = content
            .y
            .saturating_add(i32::try_from(screen_row).unwrap_or(i32::MAX));
        let highlighted = view.selected() == Some(index);
        let paint = if highlighted { highlight } else { normal };
        let row = CellRectangle::new(content.x, row_y, content.width, 1);
        target.fill_rectangle(row, ' ', paint);
        if highlighted {
            put_glyph(target, content.x, row_y, skin.selection_mark(), paint);
        }
        if let Some(text) = options.get(index) {
            put_text(
                target,
                content.x.saturating_add(2),
                row_y,
                text,
                text_columns,
                paint,
            );
        }
    }
    // With the scrollbar part on the frame's right column, the marks are not needed.
    if skin.list_scrollbar() && bar_shown {
        return;
    }
    if view.first_visible() > 0 {
        put_glyph(target, mark_x, content.y, skin.scroll_up_mark(), normal);
    }
    let shown = view.visible_rows().min(view.row_count());
    if view.first_visible() + shown < view.row_count() && shown > 0 {
        let last_y = content
            .y
            .saturating_add(i32::try_from(shown - 1).unwrap_or(i32::MAX));
        put_glyph(target, mark_x, last_y, skin.scroll_down_mark(), normal);
    }
}

/// Chooses `index`, closes the list, and tells the outside when the choice changed. The drop-down
/// always changes (it closes), so there is no result to report.
fn pick(
    widget: Entity,
    drop_down: &mut GridDropDown,
    index: Option<usize>,
    mut commands: Commands,
) {
    drop_down.open = false;
    if let Some(index) = index
        && index != drop_down.selected
    {
        drop_down.selected = index;
        commands.trigger(ValueChanged {
            widget,
            value: index,
        });
    }
}

/// Moves the choice of a closed drop-down by `step` options, without wrapping. Returns whether the
/// choice changed.
fn step_choice(
    widget: Entity,
    drop_down: &mut GridDropDown,
    step: isize,
    mut commands: Commands,
) -> bool {
    if drop_down.options.is_empty() {
        return false;
    }
    let last = drop_down.options.len() - 1;
    let next = drop_down.selected.saturating_add_signed(step).min(last);
    if next == drop_down.selected {
        return false;
    }
    drop_down.selected = next;
    commands.trigger(ValueChanged {
        widget,
        value: next,
    });
    true
}

/// Handles one key of a closed drop-down. Returns whether the drop-down changed.
fn handle_closed_key(
    widget: Entity,
    drop_down: &mut GridDropDown,
    key: &Key,
    commands: Commands,
) -> bool {
    match key {
        Key::Enter | Key::Space => {
            let was_open = drop_down.open;
            drop_down.open();
            drop_down.open != was_open
        }
        Key::ArrowUp => step_choice(widget, drop_down, -1, commands),
        Key::ArrowDown => step_choice(widget, drop_down, 1, commands),
        _ => false,
    }
}

/// Handles one key of an open drop-down. Returns whether the drop-down changed; the highlight of
/// the list is the list's own state.
fn handle_open_key(
    widget: Entity,
    drop_down: &mut GridDropDown,
    list: Option<&mut OpenList>,
    key: &Key,
    commands: Commands,
) -> bool {
    // Escape never gets here: `handle_keys` closes every open list on it.
    // The list is spawned later in the frame that opened the drop-down.
    let Some(list) = list else {
        return false;
    };
    match key {
        Key::Enter => {
            pick(widget, drop_down, list.view.selected(), commands);
            return true;
        }
        Key::ArrowUp => list.view.select_previous(),
        Key::ArrowDown => list.view.select_next(),
        Key::PageUp => list.view.page_up(),
        Key::PageDown => list.view.page_down(),
        Key::Home => list.view.select_first(),
        Key::End => list.view.select_last(),
        _ => {}
    }
    false
}

/// Reads the keys. Escape closes every open list, whether or not its drop-down has the focus (the
/// focus does not move). The other keys go to the focused drop-down only.
fn handle_keys(
    mut keys: MessageReader<KeyboardInput>,
    focus: Res<Focus>,
    mut widgets: Query<(Entity, &mut GridDropDown), Without<WidgetDisabled>>,
    mut lists: Query<&mut OpenList>,
    mut commands: Commands,
) {
    // Nothing was pressed: no allocation, no work.
    if keys.is_empty() {
        return;
    }
    // Reading drains the messages, so none is kept for a later frame even when nobody wants it.
    for key in keys
        .read()
        .filter(|key| key.state == ButtonState::Pressed)
        .map(|key| &key.logical_key)
    {
        if *key == Key::Escape {
            for (owner, mut drop_down) in &mut widgets {
                if drop_down.open {
                    drop_down.open = false;
                    // A list opened this very frame has no marker yet: the press that closes it
                    // must still hold the gate for every system of this frame.
                    commands.entity(owner).try_insert(WantsEscape);
                }
            }
            continue;
        }
        // Another widget or none has the focus: normal.
        let Some(widget) = focus.current() else {
            continue;
        };
        let Ok((_, mut drop_down)) = widgets.get_mut(widget) else {
            continue;
        };
        // Only a key that changes something marks the drop-down as changed (and so redraws it).
        let was_open = drop_down.open;
        let changed = {
            let drop_down = drop_down.bypass_change_detection();
            let changed = if drop_down.open {
                let mut list = lists.iter_mut().find(|list| list.widget == widget);
                handle_open_key(
                    widget,
                    drop_down,
                    list.as_deref_mut(),
                    key,
                    commands.reborrow(),
                )
            } else {
                handle_closed_key(widget, drop_down, key, commands.reborrow())
            };
            // Escape is wanted from this frame on, for systems that run after this one.
            if drop_down.open && !was_open {
                commands.entity(widget).try_insert(WantsEscape);
            }
            changed
        };
        if changed {
            drop_down.set_changed();
        }
    }
}

/// Moves the highlight under the pointer, when the pointer moves over the list.
fn hover_list(mut lists: Query<(&mut OpenList, &TerminalGrid, Ref<HoveredCell>)>) {
    for (mut list, grid, hovered) in &mut lists {
        if !hovered.is_changed() {
            continue;
        }
        let Some(cell) = hovered.cell() else {
            continue;
        };
        if let Some(row) = list.view.row_at_cell(grid.area().inset(1), cell)
            && list.view.selected() != Some(row)
        {
            list.view.select(row);
        }
    }
}

type OpenableWidget = (
    Entity,
    &'static mut GridDropDown,
    &'static Panel,
    Option<&'static ChildOf>,
    Option<&'static GridFont>,
    Has<WidgetDisabled>,
);

/// Spawns the list of a drop-down that opened, and despawns the lists of those that closed.
fn sync_open_lists(
    mut widgets: Query<OpenableWidget>,
    lists: Query<(Entity, &OpenList)>,
    terminals: Query<&TerminalGrid>,
    hierarchy: Query<(Option<&Visibility>, Option<&ChildOf>)>,
    skins: SkinQuery<DropDownSkin>,
    theme: Res<WidgetTheme>,
    mut commands: Commands,
) {
    for (list, open_list) in &lists {
        // A hidden drop-down shows no list.
        let keep = widgets
            .get(open_list.widget)
            .is_ok_and(|(_, drop_down, _, _, _, _)| {
                drop_down.open && is_shown(open_list.widget, &hierarchy)
            });
        if !keep {
            commands.entity(list).despawn();
        }
    }
    for (entity, mut drop_down, panel, parent, font, disabled) in &mut widgets {
        if !drop_down.open {
            continue;
        }
        if disabled || drop_down.options.is_empty() || !is_shown(entity, &hierarchy) {
            drop_down.open = false;
            continue;
        }
        if lists.iter().any(|(_, list)| list.widget == entity) {
            continue;
        }
        let Some(parent) = parent.map(ChildOf::parent) else {
            warn_once!("A GridDropDown that is not a layer of a terminal cannot open its list");
            drop_down.open = false;
            continue;
        };
        let Ok(skin) = skins.require(entity) else {
            warn_once!(
                "A GridDropDown has no DropDownSkin and no DefaultSkin<DropDownSkin> resource \
                 exists; insert one with `app.insert_default_skin(DropDownSkin::default())`"
            );
            drop_down.open = false;
            continue;
        };
        let row = labeled_row(
            panel.rectangle(),
            drop_down.label_width.or(skin.label_width()),
        );
        // A stack without a base grid has no known height: the list then has all the room it
        // wants.
        let area_rows = terminals.get(parent).ok().map(TerminalGrid::height);
        let placement = place_list(
            panel.rectangle(),
            row.control,
            area_rows,
            drop_down.options.len(),
            usize::try_from(drop_down.maximum_visible_rows).unwrap_or(usize::MAX),
            drop_down.open_direction,
        );
        let mut view = ListView::new(drop_down.options.len(), placement.rows);
        view.select(drop_down.selected);
        let list = commands.entity(parent).push_layer((
            OpenList {
                widget: entity,
                view,
                scroll_remainder: 0.0,
            },
            Panel::new(placement.rectangle)
                .with_frame(skin.frame())
                .with_frame_paint(skin.paints().resolve(WidgetLook::Normal, &theme)),
            PartOf(entity),
            // A press on any cell of the list, even a blank one, is a press on the list: it
            // focuses the drop-down (see `Focus`) and is not a click outside.
            PickEmptyCells,
            // Drive scripts and tests find the open list by this name.
            Name::new("Drop-down list"),
        ));
        if let Some(font) = font {
            commands.entity(list).insert(font.clone());
        }
    }
}

/// The bar's cells: the right column of the list's frame between its corners.
fn scrollbar_rectangle(list: CellRectangle) -> CellRectangle {
    CellRectangle::new(
        list.x.saturating_add_unsigned(list.width.saturating_sub(1)),
        list.y.saturating_add(1),
        1,
        list.height.saturating_sub(FRAME_ROWS),
    )
}

/// A drop-down, the parts it has, and whether the library draws its list.
type ScrollbarWidgetData = (
    Entity,
    &'static GridDropDown,
    Option<&'static Parts>,
    Has<CustomDrawn>,
);

/// An open list, with the layer it lies in and its font.
type ScrollbarListData = (
    &'static OpenList,
    &'static Panel,
    &'static ChildOf,
    Option<&'static GridFont>,
);

/// The scrollbar parts: parts that are not a list.
type ScrollbarPartData = (
    &'static mut GridScrollbar,
    &'static mut Panel,
    Option<&'static ScrollbarSkin>,
);

/// The bar's skin: the app-wide scrollbar skin with the glyphs of the drop-down skin.
fn list_bar_skin(base: Option<&DefaultSkin<ScrollbarSkin>>, skin: &DropDownSkin) -> ScrollbarSkin {
    let (track, thumb) = skin.list_scrollbar_glyphs();
    base.map_or_else(ScrollbarSkin::default, |base| base.0.clone())
        .with_track(track)
        .with_thumb(thumb)
}

/// Keeps a scrollbar part on every open list with hidden rows, equal to the list's view, and none
/// on any other drop-down.
fn sync_list_scrollbars(
    widgets: Query<ScrollbarWidgetData, With<GridDropDown>>,
    lists: Query<ScrollbarListData>,
    mut bars: Query<ScrollbarPartData, (With<PartOf>, Without<OpenList>)>,
    skins: SkinQuery<DropDownSkin>,
    scrollbar_default: Option<Res<DefaultSkin<ScrollbarSkin>>>,
    mut commands: Commands,
) {
    for (widget, drop_down, parts, custom_drawn) in &widgets {
        let list = lists
            .iter()
            .find(|(open_list, ..)| open_list.widget == widget);
        let existing = parts.and_then(|parts| parts.iter().find(|part| bars.contains(*part)));
        let wanted = drop_down.open
            && !custom_drawn
            && skins
                .require(widget)
                .is_ok_and(DropDownSkin::list_scrollbar);
        let wanted_list = list.filter(|(open_list, ..)| {
            wanted && open_list.view.row_count() > open_list.view.visible_rows()
        });
        match (wanted_list, existing) {
            (Some((open_list, panel, parent, font)), None) => {
                let view = &open_list.view;
                let Ok(drop_down_skin) = skins.require(widget) else {
                    continue;
                };
                let bar = commands.entity(parent.parent()).push_layer((
                    GridScrollbar::vertical(view.row_count(), view.visible_rows())
                        .with_position(view.first_visible()),
                    list_bar_skin(scrollbar_default.as_deref(), drop_down_skin),
                    PartOf(widget),
                    Panel::new(scrollbar_rectangle(panel.rectangle())),
                    PickEmptyCells,
                    // Drive scripts and tests find the bar by this name.
                    Name::new("Drop-down scrollbar"),
                ));
                if let Some(font) = font {
                    commands.entity(bar).insert(font.clone());
                }
            }
            (Some((open_list, panel, _, _)), Some(bar_entity)) => {
                let Ok((mut bar, mut bar_panel, bar_skin)) = bars.get_mut(bar_entity) else {
                    continue;
                };
                // Rebuilt from both skins, written only when it differs.
                if let Ok(drop_down_skin) = skins.require(widget) {
                    let wanted = list_bar_skin(scrollbar_default.as_deref(), drop_down_skin);
                    if bar_skin != Some(&wanted) {
                        commands.entity(bar_entity).try_insert(wanted);
                    }
                }
                let view = &open_list.view;
                if bar.total() != view.row_count() || bar.visible() != view.visible_rows() {
                    bar.set_lengths(view.row_count(), view.visible_rows());
                }
                // A drag owns the position; the list already follows each row of it.
                if !bar.is_dragging() && bar.position() != view.first_visible() {
                    bar.set_position(view.first_visible());
                }
                let rectangle = scrollbar_rectangle(panel.rectangle());
                if bar_panel.rectangle() != rectangle {
                    bar_panel.set_rectangle(rectangle);
                }
            }
            (None, Some(bar_entity)) => {
                commands.entity(bar_entity).try_despawn();
            }
            (None, None) => {}
        }
    }
}

/// The bar of a list moved: the list shows the bar's first row. The highlight stays where it is.
/// The event stops at the bar, so the drop-down's own hop never shows a choice that was not made.
fn scroll_list_from_bar(
    mut changed: On<ValueChanged<usize>>,
    bars: Query<&PartOf, With<GridScrollbar>>,
    drop_downs: Query<(), With<GridDropDown>>,
    mut lists: Query<&mut OpenList>,
) {
    // Only the bar's own hop; the drop-down's own choice and other widgets pass by.
    if !changed.is_original() {
        return;
    }
    let Ok(part_of) = bars.get(changed.widget) else {
        return;
    };
    let widget = part_of.compound();
    if !drop_downs.contains(widget) {
        return;
    }
    changed.propagate(false);
    // The list closed in the same frame: the bar goes with it.
    let Some(mut list) = lists.iter_mut().find(|list| list.widget == widget) else {
        return;
    };
    if list.view.first_visible() != changed.value {
        list.view.set_first_visible(changed.value);
    }
}

/// The text of the face button: padding, the chosen option cut to fit, and the arrow in the last
/// column of the button's inside (a button of one or two rows shows brackets at both ends, a
/// taller one a frame, so two columns of `width` are not ours).
fn face_label(text: &str, arrow: char, padding: u32, width: u32) -> String {
    let inner = usize::try_from(width.saturating_sub(2)).unwrap_or(0);
    let lead = usize::try_from(padding)
        .unwrap_or(0)
        .min(inner.saturating_sub(1));
    let text_columns = inner.saturating_sub(lead + 1);
    let mut label = " ".repeat(lead);
    label.extend(text.chars().take(text_columns));
    while label.chars().count() < inner.saturating_sub(1) {
        label.push(' ');
    }
    label.push(arrow);
    label
}

/// The skin of the face button: the app-wide button skin with the paints of the drop-down skin
/// laid over it, so a `DropDownSkin` restyles the face.
fn face_skin(base: &ButtonSkin, skin: &DropDownSkin) -> ButtonSkin {
    let mut face = base.clone();
    for look in [
        WidgetLook::Normal,
        WidgetLook::Hovered,
        WidgetLook::Pressed,
        WidgetLook::Focused,
        WidgetLook::Disabled,
    ] {
        if let Some(paint) = skin.paints().own_paint(look) {
            face = face.with_paint(look, paint);
        }
    }
    face
}

/// A drop-down layer that still has no parts.
type UnpartedDropDown = (
    Entity,
    &'static GridDropDown,
    &'static Panel,
    Option<&'static ChildOf>,
    Option<&'static GridFont>,
);

/// Spawns the label part and the face part of a drop-down that has no parts yet.
fn spawn_parts(
    widgets: Query<UnpartedDropDown, Without<Parts>>,
    skins: SkinQuery<DropDownSkin>,
    mut commands: Commands,
) {
    for (entity, drop_down, panel, parent, font) in &widgets {
        let Ok(skin) = skins.require(entity) else {
            warn_once!(
                "A GridDropDown has no DropDownSkin and no DefaultSkin<DropDownSkin> resource \
                 exists; insert one with `app.insert_default_skin(DropDownSkin::default())`"
            );
            continue;
        };
        // Tried again each frame, so adding the parent later works.
        let Some(parent) = parent else {
            warn_once!(
                "A GridDropDown is not a layer of a stack, so its label and face are not drawn; \
                 push it with `commands.entity(terminal).push_layer((GridDropDown::new(..), \
                 Panel::new(..)))`"
            );
            continue;
        };
        let row = labeled_row(
            panel.rectangle(),
            drop_down.label_width.or(skin.label_width()),
        );
        let label = commands.entity(parent.parent()).push_layer((
            GridLabel::new(drop_down.label.clone()),
            PartOf(entity),
            // The label never takes a click: it falls through to the drop-down below it.
            OverlayLayer,
            Panel::new(row.label),
        ));
        if let Some(font) = font {
            commands.entity(label).insert(font.clone());
        }
        // The face is a button part: not focusable on its own, no keys, and a click on it
        // sends `ButtonPressed`, which the drop-down hears and stops.
        let arrow = if drop_down.open {
            skin.open_arrow()
        } else {
            skin.closed_arrow()
        };
        let face = commands.entity(parent.parent()).push_layer((
            GridButton::new(face_label(
                drop_down.selected_text().unwrap_or(""),
                arrow,
                skin.padding(),
                row.control.width,
            )),
            PartOf(entity),
            Panel::new(row.control),
        ));
        if let Some(font) = font {
            commands.entity(face).insert(font.clone());
        }
    }
}

type LabelPartData = (
    &'static mut GridLabel,
    &'static mut Panel,
    &'static mut Visibility,
    Has<WidgetDisabled>,
);

type FacePartData = (
    &'static mut GridButton,
    &'static mut Panel,
    &'static mut Visibility,
    &'static mut WidgetLook,
    Option<&'static ButtonSkin>,
    Option<&'static HoveredCell>,
    Has<WidgetDisabled>,
);

/// The label parts: parts that are neither a drop-down nor a button.
type LabelPartFilter = (With<PartOf>, Without<GridDropDown>, Without<GridButton>);

/// The face parts: parts that are neither a drop-down nor a label.
type FacePartFilter = (With<PartOf>, Without<GridDropDown>, Without<GridLabel>);

type DropDownPartsData = (
    Entity,
    &'static GridDropDown,
    &'static Panel,
    &'static WidgetLook,
    &'static Parts,
    Has<WidgetDisabled>,
    Option<&'static Visibility>,
);

/// Keeps the label part and the face part equal to the drop-down: text, rectangle, visibility,
/// disabled state, and for the face its look and skin. The face shows the drop-down's look, so focus and disabled
/// stay visible, and hover shows while the pointer is over the face itself.
fn sync_parts(
    widgets: Query<DropDownPartsData>,
    mut labels: Query<LabelPartData, LabelPartFilter>,
    mut faces: Query<FacePartData, FacePartFilter>,
    skins: SkinQuery<DropDownSkin>,
    button_default: Option<Res<DefaultSkin<ButtonSkin>>>,
    mut commands: Commands,
) {
    let button_skin_changed = button_default
        .as_ref()
        .is_some_and(|default| default.is_changed());
    let base = button_default.map_or_else(ButtonSkin::default, |default| default.0.clone());
    for (entity, drop_down, panel, widget_look, parts, disabled, visibility) in &widgets {
        let hidden = is_hidden(visibility);
        let Ok(skin) = skins.require(entity) else {
            warn_once!(
                "A GridDropDown has no DropDownSkin and no DefaultSkin<DropDownSkin> resource \
                 exists; insert one with `app.insert_default_skin(DropDownSkin::default())`"
            );
            continue;
        };
        let row = labeled_row(
            panel.rectangle(),
            drop_down.label_width.or(skin.label_width()),
        );
        for part in parts.iter() {
            if let Ok((mut label, mut label_panel, mut label_visibility, label_disabled)) =
                labels.get_mut(part)
            {
                follow_visibility(label_visibility.reborrow(), hidden);
                if label.text() != drop_down.label {
                    label.set_text(drop_down.label.clone());
                }
                if label_panel.rectangle() != row.label {
                    label_panel.set_rectangle(row.label);
                }
                sync_disabled(commands.reborrow(), part, disabled, label_disabled);
                continue;
            }
            // The other parts, such as the list, are neither labels nor the face.
            let Ok((
                mut button,
                mut face_panel,
                mut face_visibility,
                mut face_look,
                face_skin_now,
                hovered,
                face_off,
            )) = faces.get_mut(part)
            else {
                continue;
            };
            follow_visibility(face_visibility.reborrow(), hidden);
            let arrow = if drop_down.open {
                skin.open_arrow()
            } else {
                skin.closed_arrow()
            };
            let text = face_label(
                drop_down.selected_text().unwrap_or(""),
                arrow,
                skin.padding(),
                row.control.width,
            );
            if button.label() != text {
                button.set_label(text);
            }
            if face_panel.rectangle() != row.control {
                face_panel.set_rectangle(row.control);
            }
            let pointer_over_face = hovered.is_some_and(|hovered| hovered.cell().is_some());
            let look = if *widget_look == WidgetLook::Disabled {
                WidgetLook::Disabled
            } else if pointer_over_face {
                WidgetLook::Hovered
            } else {
                *widget_look
            };
            face_look.set_if_neq(look);
            // Rebuilt only when a skin it comes from changed, or the face has none yet.
            if face_skin_now.is_none() || button_skin_changed || skins.is_changed(entity) {
                let wanted = face_skin(&base, skin);
                if face_skin_now != Some(&wanted) {
                    commands.entity(part).try_insert(wanted);
                }
            }
            sync_disabled(commands.reborrow(), part, disabled, face_off);
        }
    }
}

/// Puts `WidgetDisabled` on a part, or takes it off, to match the drop-down.
fn sync_disabled(mut commands: Commands, part: Entity, disabled: bool, part_disabled: bool) {
    if disabled && !part_disabled {
        commands.entity(part).try_insert(WidgetDisabled);
    } else if !disabled && part_disabled {
        commands.entity(part).try_remove::<WidgetDisabled>();
    }
}

/// Opens the list, or closes it when it is open, as a click does. A hidden drop-down does not
/// open.
fn toggle(widget: Entity, drop_down: &mut GridDropDown, shown: bool, mut commands: Commands) {
    if drop_down.open {
        drop_down.open = false;
    } else if shown {
        drop_down.open();
        if drop_down.open {
            commands.entity(widget).try_insert(WantsEscape);
        }
    }
}

/// A click on the drop-down's own layer (its label side) toggles the list.
fn click_label_side(
    click: On<CellClicked>,
    mut widgets: Query<&mut GridDropDown, Without<WidgetDisabled>>,
    hierarchy: Query<(Option<&Visibility>, Option<&ChildOf>)>,
    mut commands: Commands,
) {
    if click.button != PointerButton::Primary {
        return;
    }
    // Most layers are not drop-downs.
    let Ok(mut drop_down) = widgets.get_mut(click.layer) else {
        return;
    };
    let shown = is_shown(click.layer, &hierarchy);
    toggle(click.layer, &mut drop_down, shown, commands.reborrow());
}

/// A click on the face part reaches the drop-down as `ButtonPressed`: the drop-down toggles its
/// list and stops the event, so callers never see the part's press.
fn toggle_on_face_press(
    mut pressed: On<ButtonPressed>,
    mut widgets: Query<(&mut GridDropDown, Has<WidgetDisabled>)>,
    hierarchy: Query<(Option<&Visibility>, Option<&ChildOf>)>,
    mut commands: Commands,
) {
    let widget = pressed.widget;
    // At the part's own hop the target is the face, not a drop-down.
    let Ok((mut drop_down, disabled)) = widgets.get_mut(widget) else {
        return;
    };
    pressed.propagate(false);
    if !disabled {
        let shown = is_shown(widget, &hierarchy);
        toggle(widget, &mut drop_down, shown, commands.reborrow());
    }
}

/// A click on a row of the open list picks it.
fn click_list(
    click: On<CellClicked>,
    lists: Query<(&OpenList, &TerminalGrid)>,
    mut widgets: Query<&mut GridDropDown>,
    mut commands: Commands,
) {
    if click.button != PointerButton::Primary {
        return;
    }
    // Most layers are not lists.
    let Ok((list, grid)) = lists.get(click.layer) else {
        return;
    };
    // A click on the frame picks nothing.
    let Some(index) = list.view.row_at_cell(grid.area().inset(1), click.cell) else {
        return;
    };
    // The drop-down is gone: its list goes with it.
    let Ok(mut drop_down) = widgets.get_mut(list.widget) else {
        return;
    };
    pick(
        list.widget,
        &mut drop_down,
        Some(index),
        commands.reborrow(),
    );
}

/// The mouse wheel scrolls the open list by the wheel rows of the scrollbar skin for each turn
/// (3 by default), as the wheel over the list's own scrollbar does.
fn scroll_list(
    scroll: On<CellScrolled>,
    mut lists: Query<(&mut OpenList, &GridCellSize, &TerminalGrid)>,
    widgets: Query<Option<&Parts>, With<GridDropDown>>,
    bars: Query<(), With<GridScrollbar>>,
    scrollbar_skins: SkinQuery<ScrollbarSkin>,
) {
    // Most layers are not lists.
    let Ok((mut list, cell_size, grid)) = lists.get_mut(scroll.layer) else {
        return;
    };
    // The bar's skin, or the app-wide one when the list has no bar (few rows, or the skin switch).
    let bar = widgets
        .get(list.widget)
        .ok()
        .flatten()
        .and_then(|parts| parts.iter().find(|part| bars.contains(*part)));
    let wheel_rows = scrollbar_skins
        .get(bar.unwrap_or(list.widget))
        .map_or(DEFAULT_WHEEL_ROWS, ScrollbarSkin::wheel_rows);
    let wheel_rows = f32::from(u16::try_from(wheel_rows).unwrap_or(u16::MAX));
    let lines = match scroll.unit {
        MouseScrollUnit::Line => scroll.y,
        MouseScrollUnit::Pixel => {
            // The font is still loading, so a pixel is not yet a number of rows.
            let Some(size) = cell_size.get() else {
                return;
            };
            let height = f32::from(u16::try_from(size.y).unwrap_or(u16::MAX).max(1));
            scroll.y / height
        }
    };
    let before = list.view.first_visible();
    // A positive wheel amount scrolls up, and the rows below count down.
    let rows = take_whole_rows(&mut list.scroll_remainder, -lines * wheel_rows);
    if rows != 0 {
        list.view.scroll_by(rows);
    }
    // At an end of the list the leftover would only build up, so it is dropped.
    if list.view.first_visible() == before && list.scroll_remainder != 0.0 {
        list.scroll_remainder = 0.0;
    }
    // The highlight follows the pointer onto the row that scrolled under it, as hovering does.
    if let Some(row) = list.view.row_at_cell(grid.area().inset(1), scroll.cell)
        && list.view.selected() != Some(row)
    {
        list.view.select(row);
    }
}

/// Adds `amount` rows of wheel travel (positive scrolls down) to `remainder`, and returns the
/// whole rows to move now. The fraction stays in `remainder`, so small steps of a touchpad add up.
fn take_whole_rows(remainder: &mut f32, amount: f32) -> isize {
    if !amount.is_finite() {
        return 0;
    }
    let total = *remainder + amount;
    let whole = total.trunc();
    *remainder = total - whole;
    #[allow(
        clippy::cast_possible_truncation,
        reason = "a wheel moves a few rows at most"
    )]
    let rows = whole.clamp(-1_000_000.0, 1_000_000.0) as isize;
    rows
}

/// A press anywhere outside an open drop-down and its parts closes the list.
fn close_on_outside_press(
    press: On<CellPressed>,
    mut widgets: Query<(Entity, &mut GridDropDown)>,
    parts: Query<&PartOf>,
) {
    for (entity, mut drop_down) in &mut widgets {
        if !drop_down.open {
            continue;
        }
        let inside = press.layer == entity
            || parts
                .get(press.layer)
                .is_ok_and(|part_of| part_of.compound() == entity);
        if !inside {
            drop_down.open = false;
        }
    }
}

/// Losing the focus closes the list.
fn close_on_focus_lost(lost: On<FocusLost>, mut widgets: Query<&mut GridDropDown>) {
    if let Ok(mut drop_down) = widgets.get_mut(lost.widget)
        && drop_down.open
    {
        drop_down.open = false;
    }
}

type ListDrawData = (
    Ref<'static, OpenList>,
    &'static mut Panel,
    &'static mut DrawnSize,
    GridWriter,
);

/// A drop-down, whether the caller draws it or it must be drawn again, and its parts.
type ListOwnerData = (
    &'static GridDropDown,
    Has<CustomDrawn>,
    Has<RedrawRequested>,
    Option<&'static Parts>,
);

/// Draws every open list that changed, or whose grid was resized, and keeps its frame equal to
/// the skin's.
fn draw_lists(
    skins: SkinQuery<DropDownSkin>,
    theme: Res<WidgetTheme>,
    widgets: Query<ListOwnerData>,
    bars: Query<(), With<GridScrollbar>>,
    mut lists: Query<ListDrawData>,
) {
    for (list, mut panel, mut drawn, mut grid) in &mut lists {
        // The drop-down is gone this frame: its list goes with it.
        let Ok((drop_down, custom_drawn, redraw_requested, parts)) = widgets.get(list.widget)
        else {
            continue;
        };
        let bar_shown = parts.is_some_and(|parts| parts.iter().any(|part| bars.contains(part)));
        if custom_drawn {
            continue;
        }
        let Ok(skin) = skins.require(list.widget) else {
            warn_once!(
                "A GridDropDown has no DropDownSkin and no DefaultSkin<DropDownSkin> resource \
                 exists; insert one with `app.insert_default_skin(DropDownSkin::default())`"
            );
            continue;
        };
        let normal = skin.paints().resolve(WidgetLook::Normal, &theme);
        if panel.frame() != Some(skin.frame()) {
            panel.set_frame(Some(skin.frame()));
        }
        if panel.frame_paint() != normal {
            panel.set_frame_paint(normal);
        }
        let size = UVec2::new(grid.width(), grid.height());
        if size.x == 0 || size.y == 0 {
            continue;
        }
        let changed = list.is_changed()
            || redraw_requested
            || skins.is_changed(list.widget)
            || theme.is_changed()
            || drawn.0 != size
            || drawn.1 != bar_shown;
        if !changed {
            continue;
        }
        if drawn.0 != size {
            drawn.0 = size;
        }
        if drawn.1 != bar_shown {
            drawn.1 = bar_shown;
        }
        draw_list(
            &mut grid,
            drop_down.options(),
            &list.view,
            skin,
            bar_shown,
            normal,
            skin.highlight(&theme),
        );
    }
}

/// Registers the drop-down: its skin, its savestate data, its systems, and its observers.
pub(super) fn add_drop_down_support(app: &mut App) {
    app.insert_default_skin(DropDownSkin::default())
        .register_type::<GridDropDown>()
        .register_type::<OpenDirection>()
        .register_type::<DropDownSkin>()
        .register_type::<OpenList>()
        .register_type::<DefaultSkin<DropDownSkin>>()
        .register_saved_component::<GridDropDown>()
        .register_saved_component::<DropDownSkin>()
        .register_saved_component::<OpenList>()
        .register_saved_resource::<DefaultSkin<DropDownSkin>>()
        .register_rebuilt_component::<DrawnSize>()
        .mark_custom_redraw_on::<GridDropDown, DropDownSkin>()
        .configure_sets(
            Update,
            DropDownSystems.after(FocusSystems).after(WidgetLookSystems),
        )
        .add_observer(click_label_side)
        .add_observer(toggle_on_face_press)
        .add_observer(click_list)
        .add_observer(scroll_list)
        .add_observer(scroll_list_from_bar)
        .add_observer(close_on_outside_press)
        .add_observer(close_on_focus_lost)
        .sync_wants_escape::<GridDropDown>(GridDropDown::is_open)
        .add_systems(
            Update,
            (
                handle_keys,
                hover_list,
                sync_open_lists,
                sync_list_scrollbars,
                spawn_parts,
                sync_parts,
            )
                .chain()
                .in_set(DropDownSystems),
        )
        .add_systems(
            PostUpdate,
            draw_lists
                .after(PanelSystems::Sizing)
                .after(GridDrawSystems)
                .before(TerminalSystems::SyncGrids),
        );
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANCHOR: CellRectangle = CellRectangle::new(2, 10, 30, 1);
    const CONTROL: CellRectangle = CellRectangle::new(17, 10, 15, 1);

    fn place(area_rows: Option<u32>, options: usize, direction: OpenDirection) -> ListPlacement {
        place_list(ANCHOR, CONTROL, area_rows, options, 8, direction)
    }

    #[test]
    fn the_preferred_side_is_used_when_the_whole_list_fits_there() {
        let down = place(Some(24), 4, OpenDirection::Down);
        assert_eq!(down.rows, 4);
        assert_eq!(down.rectangle, CellRectangle::new(17, 11, 15, 6));
        let up = place(Some(24), 4, OpenDirection::Up);
        assert_eq!(up.rows, 4);
        assert_eq!(up.rectangle, CellRectangle::new(17, 4, 15, 6));
    }

    #[test]
    fn the_list_flips_when_it_does_not_fit_on_the_preferred_side_but_fits_on_the_other() {
        // 3 rows below the control (too few for 4 options and a frame), 10 above.
        let down_flips_up = place(Some(14), 4, OpenDirection::Down);
        assert_eq!(down_flips_up.rows, 4);
        assert_eq!(down_flips_up.rectangle, CellRectangle::new(17, 4, 15, 6));
        // 4 rows above a control on row 4, 19 below.
        let anchor = CellRectangle::new(2, 4, 30, 1);
        let control = CellRectangle::new(17, 4, 15, 1);
        let up_flips_down = place_list(anchor, control, Some(24), 4, 8, OpenDirection::Up);
        assert_eq!(up_flips_down.rows, 4);
        assert_eq!(up_flips_down.rectangle.y, 5);
        let top = place_at_row(0, 24, OpenDirection::Up);
        assert_eq!(top.rectangle.y, 1);
    }

    #[test]
    fn a_list_that_fits_nowhere_goes_where_there_is_more_room_and_scrolls() {
        // 5 rows below the control (3 for options), 10 above (8 for options).
        let up = place_list(ANCHOR, CONTROL, Some(16), 20, 12, OpenDirection::Down);
        assert_eq!(up.rows, 8);
        assert_eq!(up.rectangle.y, 0);
        // The same room seen from a control that prefers up: above has more room.
        let still_up = place_list(ANCHOR, CONTROL, Some(16), 20, 12, OpenDirection::Up);
        assert_eq!(still_up.rows, 8);
        assert_eq!(still_up.rectangle.y, 0);
        // More room below: both preferences use it.
        let anchor = CellRectangle::new(2, 4, 30, 1);
        let control = CellRectangle::new(17, 4, 15, 1);
        let down = place_list(anchor, control, Some(14), 20, 12, OpenDirection::Up);
        assert_eq!(down.rows, 7);
        assert_eq!(down.rectangle.y, 5);
    }

    #[test]
    fn a_tie_goes_to_the_preferred_side_and_the_maximum_rows_cap_the_list() {
        // 5 rows on each side of a control on row 5 of an 11 row grid; 20 options do not fit.
        let anchor = CellRectangle::new(2, 5, 30, 1);
        let control = CellRectangle::new(17, 5, 15, 1);
        let down = place_list(anchor, control, Some(11), 20, 12, OpenDirection::Down);
        assert_eq!((down.rows, down.rectangle.y), (3, 6));
        let up = place_list(anchor, control, Some(11), 20, 12, OpenDirection::Up);
        assert_eq!((up.rows, up.rectangle.y), (3, 0));
        let capped = place(None, 20, OpenDirection::Down);
        assert_eq!(capped.rows, 8);
        assert_eq!(capped.rectangle.y, 11);
    }

    #[test]
    fn the_list_is_never_narrower_than_its_frame_and_never_empty() {
        let narrow = place_list(
            ANCHOR,
            CellRectangle::new(30, 10, 1, 1),
            Some(24),
            0,
            8,
            OpenDirection::Down,
        );
        assert_eq!(narrow.rectangle.width, MINIMUM_LIST_WIDTH);
        assert_eq!(narrow.rows, 1);
    }

    fn place_at_row(row: i32, area_rows: u32, direction: OpenDirection) -> ListPlacement {
        let anchor = CellRectangle::new(2, row, 30, 1);
        let control = CellRectangle::new(17, row, 15, 1);
        place_list(anchor, control, Some(area_rows), 4, 8, direction)
    }

    #[test]
    fn a_drop_down_near_the_top_with_up_opens_down_instead() {
        for row in [0, 1] {
            let placement = place_at_row(row, 24, OpenDirection::Up);
            assert_eq!(placement.rectangle.y, row + 1, "row {row}");
            assert_eq!(placement.rows, 4);
        }
    }

    #[test]
    fn a_drop_down_on_the_second_to_last_row_opens_up_whichever_side_it_prefers() {
        for direction in [OpenDirection::Down, OpenDirection::Up] {
            let placement = place_at_row(22, 24, direction);
            assert_eq!(placement.rows, 4, "{direction:?}");
            assert_eq!(placement.rectangle.y, 16, "{direction:?}");
        }
    }

    #[test]
    fn a_list_with_no_room_on_either_side_stays_on_the_grid_over_the_control() {
        let placement = place_at_row(0, 2, OpenDirection::Down);
        assert_eq!(placement.rows, 1);
        assert_eq!(placement.rectangle.y, 0);
        let lower = place_at_row(1, 2, OpenDirection::Down);
        assert_eq!(lower.rectangle.y, 0);
    }

    #[test]
    fn setters_clamp_and_close() {
        let mut drop_down = GridDropDown::new("Language", ["a", "b", "c"], 9);
        assert_eq!(drop_down.selected(), 2);
        drop_down.open();
        assert!(drop_down.is_open());
        drop_down.set_options(["x", "y"]);
        assert_eq!(drop_down.selected(), 1);
        assert!(!drop_down.is_open());
        drop_down.select(7);
        assert_eq!(drop_down.selected_text(), Some("y"));
        drop_down.set_options(Vec::<String>::new());
        assert_eq!(drop_down.selected_text(), None);
        drop_down.open();
        assert!(!drop_down.is_open());
    }

    #[test]
    fn a_two_line_wheel_event_moves_two_rows_and_small_steps_add_up() {
        let mut remainder = 0.0;
        assert_eq!(take_whole_rows(&mut remainder, 2.0), 2);
        assert!(remainder.abs() < f32::EPSILON);
        assert_eq!(take_whole_rows(&mut remainder, 0.5), 0);
        assert_eq!(take_whole_rows(&mut remainder, 0.5), 1);
        assert!(remainder.abs() < f32::EPSILON);
        assert_eq!(take_whole_rows(&mut remainder, -2.0), -2);
        assert_eq!(take_whole_rows(&mut remainder, f32::NAN), 0);
    }

    #[test]
    fn a_pixel_event_of_one_and_a_half_cell_heights_moves_one_row_and_keeps_the_half() {
        let mut remainder = 0.0;
        // 24 pixels over cells 16 pixels high.
        assert_eq!(take_whole_rows(&mut remainder, 24.0 / 16.0), 1);
        assert!((remainder - 0.5).abs() < f32::EPSILON);
        assert_eq!(take_whole_rows(&mut remainder, 0.5), 1);
    }

    #[test]
    fn scrolling_stops_at_both_ends_of_the_list() {
        let mut view = ListView::new(20, 5);
        view.scroll_by(100);
        assert_eq!(view.first_visible(), 15);
        view.scroll_by(-100);
        assert_eq!(view.first_visible(), 0);
    }

    #[test]
    fn the_same_options_change_nothing_and_new_options_keep_the_index() {
        let mut drop_down = GridDropDown::new("Language", ["a", "b", "c"], 1);
        drop_down.open();
        drop_down.set_options(["a", "b", "c"]);
        assert!(drop_down.is_open());
        assert_eq!(drop_down.selected(), 1);
        drop_down.set_options(["x", "y", "z"]);
        assert!(!drop_down.is_open());
        assert_eq!(drop_down.selected_text(), Some("y"));
    }

    #[test]
    fn the_silent_setters_take_effect() {
        let mut drop_down = GridDropDown::new("Language", ["a", "b"], 0);
        drop_down.set_label_width(Some(9));
        drop_down.set_maximum_visible_rows(3);
        drop_down.set_open_direction(OpenDirection::Up);
        drop_down.set_open(true);
        assert_eq!(drop_down.label_width(), Some(9));
        assert_eq!(drop_down.maximum_visible_rows(), 3);
        assert_eq!(drop_down.open_direction(), OpenDirection::Up);
        assert!(drop_down.is_open());
        drop_down.set_open(false);
        assert!(!drop_down.is_open());
    }

    fn row_text(canvas: &GridCanvas, row: i32, length: i32) -> String {
        (0..length)
            .map(|column| {
                canvas
                    .get(IVec2::new(column, row))
                    .map_or('?', |cell| cell.glyph())
            })
            .collect()
    }

    #[test]
    fn the_face_label_shows_the_text_and_the_arrow_at_the_right_edge() {
        assert_eq!(face_label("Mumble", 'v', 1, 12), " Mumble  v");
    }

    #[test]
    fn a_long_face_text_is_cut_before_the_arrow() {
        assert_eq!(face_label("A very long option", 'v', 1, 10), " A veryv");
        assert_eq!(face_label("x", 'v', 0, 2), "v");
    }

    #[test]
    fn the_list_marks_the_highlight_and_the_hidden_rows() {
        let options: Vec<String> = ["one", "two", "three", "four", "five"]
            .into_iter()
            .map(String::from)
            .collect();
        let mut view = ListView::new(5, 3);
        view.select(3);
        let mut canvas = GridCanvas::new(12, 5, Cell::default());
        let paint = CellPaint::new(Color::WHITE, Color::BLACK);
        draw_list(
            &mut canvas,
            &options,
            &view,
            &DropDownSkin::default().with_list_scrollbar(false),
            true,
            paint,
            paint,
        );
        // The window shows rows 1 to 3 inside the frame: scroll marks at both ends.
        assert_eq!(row_text(&canvas, 1, 11), "   two    \u{25b2}");
        assert_eq!(row_text(&canvas, 2, 11), "   three   ");
        assert_eq!(row_text(&canvas, 3, 11), " \u{25ba} four   \u{25bc}");
    }

    #[test]
    fn the_list_has_no_marks_when_the_scrollbar_part_shows_the_hidden_rows() {
        let options: Vec<String> = ["one", "two", "three", "four", "five"]
            .into_iter()
            .map(String::from)
            .collect();
        let mut view = ListView::new(5, 3);
        view.select(3);
        let mut canvas = GridCanvas::new(12, 5, Cell::default());
        let paint = CellPaint::new(Color::WHITE, Color::BLACK);
        draw_list(
            &mut canvas,
            &options,
            &view,
            &DropDownSkin::default(),
            true,
            paint,
            paint,
        );
        assert_eq!(row_text(&canvas, 1, 11), "   two     ");
        assert_eq!(row_text(&canvas, 3, 11), " \u{25ba} four    ");
        // Until the bar part exists, the marks stand in for it.
        let mut early = GridCanvas::new(12, 5, Cell::default());
        draw_list(
            &mut early,
            &options,
            &view,
            &DropDownSkin::default(),
            false,
            paint,
            paint,
        );
        assert_eq!(row_text(&early, 1, 11), "   two    \u{25b2}");
    }

    #[test]
    fn the_scrollbar_takes_the_right_column_of_the_frame_between_the_corners() {
        let list = CellRectangle::new(17, 11, 15, 7);
        assert_eq!(scrollbar_rectangle(list), CellRectangle::new(31, 12, 1, 5));
    }

    #[test]
    fn the_list_scrollbar_is_on_by_default_and_the_builder_turns_it_off() {
        assert!(DropDownSkin::default().list_scrollbar());
        assert!(
            !DropDownSkin::default()
                .with_list_scrollbar(false)
                .list_scrollbar()
        );
    }
}
