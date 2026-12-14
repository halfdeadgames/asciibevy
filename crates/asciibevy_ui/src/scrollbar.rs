//! A scrollbar: a track and a thumb that the pointer, the wheel, and the keys move, for a list or a
//! log longer than its window.

use std::collections::HashMap;

use asciibevy::prelude::*;
use bevy::{
    input::{
        ButtonState,
        keyboard::{Key, KeyboardInput},
        mouse::MouseScrollUnit,
    },
    picking::pointer::PointerButton,
    prelude::*,
};

use crate::{
    focus::{Focus, Focusable, WidgetDisabled},
    looks::{ValueChanged, WidgetLook, WidgetLookSystems, WidgetTheme},
    motion::{MotionFollower, WidgetMotion},
    parts::PartOf,
    save_support::{SaveStateAppExt, rebuilt_child},
    skin::{
        CustomDrawAppExt, CustomDrawSystems, CustomDrawn, DefaultSkin, DefaultSkinAppExt,
        LookPaints, RedrawRequested, SkinQuery,
    },
};

/// How far a pixel-unit wheel counts as one line when the layer's cell size is not known.
const FALLBACK_CELL_PIXELS: f32 = 16.0;
/// Two thumb positions closer than this many pixels count as the same spot.
const SAME_SPOT_PIXELS: f32 = 0.01;

/// Which way a scrollbar runs.
#[derive(Reflect, Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[reflect(Default)]
pub enum ScrollOrientation {
    /// Top to bottom, for a list of rows. The thumb moves down as the position grows.
    #[default]
    Vertical,
    /// Left to right, for wide text. The thumb moves right as the position grows.
    Horizontal,
}

/// What a click on the track (outside the thumb) does. Set it with
/// [`ScrollbarSkin::with_track_click`].
#[derive(Reflect, Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[reflect(Default)]
pub enum TrackClick {
    /// Move one page (the number of visible rows) toward the click, as most scrollbars do.
    #[default]
    Page,
    /// Move the thumb's middle to the click.
    Jump,
}

/// A scrollbar for a list of `total` rows (or columns) of which `visible` show at once. Its value
/// is the first visible row, counted from 0: that is the number a list keeps for its scroll
/// position, so a list drives the bar in two lines and reads the user's drags from one event.
/// Push it with a `Panel` as its own layer (one cell wide for a vertical bar, one cell tall for a
/// horizontal bar). Choose an app-wide look with
/// `app.insert_default_skin(ScrollbarSkin::default())` (see [`ScrollbarSkin`]).
///
/// The position stays between 0 and [`max_position`](Self::max_position) (`total - visible`). The
/// thumb is a whole number of cells long, proportional to `visible / total`, at least the skin's
/// minimum, and as long as the whole track when everything is visible. The list itself steps by
/// whole rows, but the thumb glides by pixels: dragging it follows the pointer pixel for pixel
/// (the row changes when the thumb crosses a row boundary, and on release the thumb settles on its
/// row), and a move by the keys, the wheel, a click, or a setter glides with the skin's
/// [`WidgetMotion`] (else the [`WidgetTheme`]'s; a move during a glide goes on from where the
/// thumb is).
///
/// The user moves it by dragging the thumb, by a click on the track (a page toward the click, or a
/// jump; see [`TrackClick`]), by the wheel over the bar, by a click on an end arrow when the skin
/// has arrows, and, while it has the focus (see [`Focus`]), by Up and Down (Left and Right when
/// horizontal), Page Up and Page Down (one page), Home, and End. [`ValueChanged<usize>`] is sent
/// for each change the user makes, including each row crossed during a drag. The setters send
/// nothing.
///
/// ```ignore
/// let bar = commands
///     .entity(terminal)
///     .push_layer((
///         GridScrollbar::vertical(log.len(), 12),
///         Panel::new(CellRectangle::new(63, 4, 1, 12)),
///     ))
///     .id();
/// commands.entity(bar).observe(|changed: On<ValueChanged<usize>>| {
///     // `changed.value` is the new first visible row.
/// });
/// ```
///
/// # Driving it from a list
///
/// ```ignore
/// fn follow_the_list(list: Single<&MyList>, mut bar: Single<&mut GridScrollbar>) {
///     bar.set_lengths(list.len(), list.window_rows());
///     bar.set_position(list.first_row());
/// }
/// ```
///
/// Reset the bar and tell the observers too, as the slider docs do for its value:
///
/// ```ignore
/// bar.set_position(0);
/// commands.trigger(ValueChanged { widget: bar_entity, value: 0usize });
/// ```
///
/// # As a part of a compound
///
/// A drop-down or a log can build a `GridScrollbar` into itself and put [`PartOf`] on it. A bar
/// with `PartOf` is not focusable on its own: the library removes its [`Focusable`] (whichever of
/// the two components is added last). The compound is the focusable and handles the keys itself,
/// and a press on the bar focuses the compound (see [`Focus`]). The bar still handles its own
/// pointer and wheel input and sends [`ValueChanged<usize>`], which bubbles to the compound along
/// [`PartOf`].
///
/// ```ignore
/// #[derive(Component)]
/// #[require(Focusable)]
/// struct Log { first_row: usize }
///
/// // The compound and its bar part, both layers of the terminal.
/// let log = commands.entity(terminal).push_layer((Log { first_row: 0 }, Panel::new(window))).id();
/// let bar = commands
///     .entity(terminal)
///     .push_layer((GridScrollbar::vertical(200, 12), PartOf(log), Panel::new(bar_area)))
///     .id();
///
/// // The compound hears the bar. Its own hop has `widget == log`; `original_event_target()` is
/// // the part that changed, so a compound with several parts can tell them apart.
/// commands.entity(log).observe(move |changed: On<ValueChanged<usize>>, mut logs: Query<&mut Log>| {
///     if changed.original_event_target() == bar {
///         if let Ok(mut log) = logs.get_mut(changed.widget) {
///             log.first_row = changed.value;
///         }
///     }
/// });
///
/// // Keys, setup, or anything else that changes the compound's row pushes it into the bar.
/// fn push_first_row(logs: Query<(&Log, &Parts)>, mut bars: Query<&mut GridScrollbar>) {
///     for (log, parts) in &logs {
///         for part in parts.iter() {
///             if let Ok(mut bar) = bars.get_mut(part) && bar.position() != log.first_row {
///                 bar.set_position(log.first_row);
///             }
///         }
///     }
/// }
/// ```
///
/// While the user drags the thumb, [`set_position`](Self::set_position) does nothing and returns
/// `false`: the pointer owns the position until the button comes up, so a compound that pushes its
/// row every frame cannot fight the drag. The compound already hears each row of the drag through
/// [`ValueChanged<usize>`].
///
/// # Parts
///
/// The thumb is one `GridGlyph` child of the bar for each of its cells. Savestates keep the bar
/// and rebuild the thumb. To draw the bar yourself, add [`CustomDrawn`] and read the getters,
/// including [`thumb_start_pixels`](Self::thumb_start_pixels), which holds the glided thumb
/// position (it changes every frame of a glide, which also marks the bar for a redraw); the keys,
/// the pointer, and the events keep working.
#[derive(Component, Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(Component, Default)]
#[require(Focusable)]
pub struct GridScrollbar {
    orientation: ScrollOrientation,
    total: usize,
    visible: usize,
    position: usize,
    #[reflect(default)]
    dragging: bool,
    // Where the thumb is on screen. Not saved: a load puts the thumb on its row's spot.
    #[reflect(ignore)]
    thumb_pixels: f32,
}

impl GridScrollbar {
    /// A vertical scrollbar for `total` rows of which `visible` show, at the first row.
    ///
    /// ```ignore
    /// GridScrollbar::vertical(200, 12)
    /// ```
    #[must_use]
    pub const fn vertical(total: usize, visible: usize) -> Self {
        Self::new(ScrollOrientation::Vertical, total, visible)
    }

    /// A horizontal scrollbar for `total` columns of which `visible` show, at the first column.
    ///
    /// ```ignore
    /// GridScrollbar::horizontal(140, 60)
    /// ```
    #[must_use]
    pub const fn horizontal(total: usize, visible: usize) -> Self {
        Self::new(ScrollOrientation::Horizontal, total, visible)
    }

    const fn new(orientation: ScrollOrientation, total: usize, visible: usize) -> Self {
        Self {
            orientation,
            total,
            visible,
            position: 0,
            dragging: false,
            thumb_pixels: 0.0,
        }
    }

    /// This scrollbar at `position` (the first visible row), clamped to
    /// [`max_position`](Self::max_position).
    ///
    /// ```ignore
    /// GridScrollbar::vertical(200, 12).with_position(40)
    /// ```
    #[must_use]
    pub const fn with_position(mut self, position: usize) -> Self {
        let maximum = self.max_position();
        self.position = if position > maximum {
            maximum
        } else {
            position
        };
        self
    }

    /// The first visible row, from 0 to [`max_position`](Self::max_position).
    #[must_use]
    pub const fn position(&self) -> usize {
        self.position
    }

    /// How many rows there are in all.
    #[must_use]
    pub const fn total(&self) -> usize {
        self.total
    }

    /// How many rows show at once.
    #[must_use]
    pub const fn visible(&self) -> usize {
        self.visible
    }

    /// Which way the bar runs.
    #[must_use]
    pub const fn orientation(&self) -> ScrollOrientation {
        self.orientation
    }

    /// The last position the first visible row can have: `total - visible`, or 0 when everything
    /// is visible.
    #[must_use]
    pub const fn max_position(&self) -> usize {
        self.total.saturating_sub(self.visible)
    }

    /// Whether a pointer is dragging the thumb right now.
    #[must_use]
    pub const fn is_dragging(&self) -> bool {
        self.dragging
    }

    /// Where the start of the thumb is on screen, in pixels from the start of the track. It
    /// follows the position with the skin's motion (and the pointer exactly during a drag), so a
    /// [`CustomDrawn`] bar draws the glide from it. Read-only; the library keeps it up to date.
    #[must_use]
    pub const fn thumb_start_pixels(&self) -> f32 {
        self.thumb_pixels
    }

    /// Moves to `position` (clamped), sending no [`ValueChanged`]. The thumb glides there. Returns
    /// whether the position changed. While a pointer drags the thumb this does nothing and returns
    /// `false`: the pointer owns the position until it comes up. Calling it through
    /// `Mut<GridScrollbar>` marks the component changed even when nothing changed; to sync it every
    /// frame without that, use [`SetIfChanged`](crate::SetIfChanged):
    ///
    /// ```ignore
    /// bar.set_if_changed(|bar| bar.set_position(list.first_row()));
    /// ```
    pub fn set_position(&mut self, position: usize) -> bool {
        let wanted = position.min(self.max_position());
        if self.dragging || wanted == self.position {
            return false;
        }
        self.position = wanted;
        true
    }

    /// Replaces the total, keeping the position inside the new range. Sends nothing. Returns
    /// whether anything changed; nothing is written when it did not.
    pub fn set_total(&mut self, total: usize) -> bool {
        self.set_lengths(total, self.visible)
    }

    /// Replaces the visible count, keeping the position inside the new range. Sends nothing.
    /// Returns whether anything changed; nothing is written when it did not.
    pub fn set_visible(&mut self, visible: usize) -> bool {
        self.set_lengths(self.total, visible)
    }

    /// Replaces the total and the visible count together, keeping the position inside the new
    /// range. Sends nothing. Returns whether anything changed; nothing is written when it did not.
    ///
    /// ```ignore
    /// bar.set_lengths(log.len(), rows);
    /// ```
    pub fn set_lengths(&mut self, total: usize, visible: usize) -> bool {
        if total == self.total && visible == self.visible {
            return false;
        }
        self.total = total;
        self.visible = visible;
        self.position = self.position.min(self.max_position());
        true
    }

    /// How many cells long the thumb is on a track of `track_cells` cells: proportional to
    /// `visible / total`, at least `minimum_cells` (and at least one), at most the track, and the
    /// whole track when everything is visible. For a widget that draws its own bar.
    #[must_use]
    pub fn thumb_cells(&self, track_cells: u32, minimum_cells: u32) -> u32 {
        if track_cells == 0 {
            return 0;
        }
        if self.total <= self.visible {
            return track_cells;
        }
        let exact = track_cells as f32 * self.visible as f32 / self.total as f32;
        (exact.round() as u32)
            .max(minimum_cells.max(1))
            .min(track_cells)
    }

    /// The position `rows` further on (negative for back), kept inside the range.
    fn moved_by(&self, rows: isize) -> usize {
        self.position
            .saturating_add_signed(rows)
            .min(self.max_position())
    }

    /// The position a key moves to, or `None` for a key the bar does not read.
    fn key_target(&self, key: &Key) -> Option<usize> {
        let (backward, forward) = match self.orientation {
            ScrollOrientation::Vertical => (Key::ArrowUp, Key::ArrowDown),
            ScrollOrientation::Horizontal => (Key::ArrowLeft, Key::ArrowRight),
        };
        let page = isize::try_from(self.visible.max(1)).unwrap_or(isize::MAX);
        if *key == backward {
            return Some(self.moved_by(-1));
        }
        if *key == forward {
            return Some(self.moved_by(1));
        }
        match key {
            Key::PageUp => Some(self.moved_by(-page)),
            Key::PageDown => Some(self.moved_by(page)),
            Key::Home => Some(0),
            Key::End => Some(self.max_position()),
            _ => None,
        }
    }
}

/// How scrollbars look: the glyphs of the track and the thumb, optional end arrows, the smallest
/// thumb, what the wheel and a track click do, how the thumb glides (else the theme's
/// [`WidgetMotion`]), and a paint for each look. Make it app-wide with `app.insert_default_skin(skin)` (see
/// [`DefaultSkinAppExt`](crate::DefaultSkinAppExt)), or put it on one scrollbar to restyle that
/// scrollbar only. A look without a paint falls back to the [`WidgetTheme`].
///
/// ```ignore
/// app.insert_default_skin(
///     ScrollbarSkin::default()
///         .with_track('│')
///         .with_thumb('▓')
///         .with_arrows(true)
///         .with_wheel_rows(1)
///         .with_motion(WidgetMotion::spring(3.0, 0.6))
///         .with_track_click(TrackClick::Jump)
///         .with_thumb_paint(WidgetLook::Focused, CellPaint::foreground(Color::srgb(1.0, 0.8, 0.2))),
/// );
/// ```
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default)]
pub struct ScrollbarSkin {
    track: char,
    thumb: char,
    arrows: bool,
    up_arrow: char,
    down_arrow: char,
    left_arrow: char,
    right_arrow: char,
    minimum_thumb_cells: u32,
    wheel_rows: usize,
    #[reflect(default)]
    motion: Option<WidgetMotion>,
    track_click: TrackClick,
    paints: LookPaints,
    thumb_paints: LookPaints,
}

impl Default for ScrollbarSkin {
    fn default() -> Self {
        Self {
            track: '░',
            thumb: '█',
            arrows: false,
            up_arrow: '▲',
            down_arrow: '▼',
            left_arrow: '◄',
            right_arrow: '►',
            minimum_thumb_cells: 1,
            wheel_rows: 3,
            motion: None,
            track_click: TrackClick::Page,
            paints: LookPaints::default(),
            thumb_paints: LookPaints::default(),
        }
    }
}

impl ScrollbarSkin {
    /// This skin drawing the track with `glyph`.
    #[must_use]
    pub const fn with_track(mut self, glyph: char) -> Self {
        self.track = glyph;
        self
    }

    /// This skin drawing each cell of the thumb with `glyph`.
    #[must_use]
    pub const fn with_thumb(mut self, glyph: char) -> Self {
        self.thumb = glyph;
        self
    }

    /// This skin with an arrow cell at each end of the bar (off by default). A click on an arrow
    /// moves one row. A bar shorter than three cells has no arrows.
    #[must_use]
    pub const fn with_arrows(mut self, arrows: bool) -> Self {
        self.arrows = arrows;
        self
    }

    /// This skin drawing the arrows of a vertical bar with `up` and `down`.
    #[must_use]
    pub const fn with_vertical_arrows(mut self, up: char, down: char) -> Self {
        self.up_arrow = up;
        self.down_arrow = down;
        self
    }

    /// This skin drawing the arrows of a horizontal bar with `left` and `right`.
    #[must_use]
    pub const fn with_horizontal_arrows(mut self, left: char, right: char) -> Self {
        self.left_arrow = left;
        self.right_arrow = right;
        self
    }

    /// This skin with a thumb of at least `cells` cells (one by default).
    #[must_use]
    pub const fn with_minimum_thumb_cells(mut self, cells: u32) -> Self {
        self.minimum_thumb_cells = cells;
        self
    }

    /// This skin moving `rows` rows for each line the wheel turns (3 by default).
    #[must_use]
    pub const fn with_wheel_rows(mut self, rows: usize) -> Self {
        self.wheel_rows = rows;
        self
    }

    /// This skin gliding the thumb with `motion` after a move by keys, wheel, click, or setter,
    /// instead of the [`WidgetTheme`]'s motion. A drag never glides.
    #[must_use]
    pub const fn with_motion(mut self, motion: WidgetMotion) -> Self {
        self.motion = Some(motion);
        self
    }

    /// This skin with `track_click` as the answer to a click on the track.
    #[must_use]
    pub const fn with_track_click(mut self, track_click: TrackClick) -> Self {
        self.track_click = track_click;
        self
    }

    /// This skin painting the track and the arrows in `look` with `paint`.
    #[must_use]
    pub fn with_paint(mut self, look: WidgetLook, paint: CellPaint) -> Self {
        self.paints = self.paints.with(look, paint);
        self
    }

    /// This skin painting the thumb in `look` with `paint` (only its foreground shows).
    #[must_use]
    pub fn with_thumb_paint(mut self, look: WidgetLook, paint: CellPaint) -> Self {
        self.thumb_paints = self.thumb_paints.with(look, paint);
        self
    }

    /// The glyph of the track.
    #[must_use]
    pub const fn track(&self) -> char {
        self.track
    }

    /// The glyph of a thumb cell.
    #[must_use]
    pub const fn thumb(&self) -> char {
        self.thumb
    }

    /// Whether the bar has end arrows.
    #[must_use]
    pub const fn arrows(&self) -> bool {
        self.arrows
    }

    /// The glyphs of the start arrow and the end arrow for a bar of `orientation`.
    #[must_use]
    pub const fn arrow_glyphs(&self, orientation: ScrollOrientation) -> (char, char) {
        match orientation {
            ScrollOrientation::Vertical => (self.up_arrow, self.down_arrow),
            ScrollOrientation::Horizontal => (self.left_arrow, self.right_arrow),
        }
    }

    /// The smallest thumb, in cells.
    #[must_use]
    pub const fn minimum_thumb_cells(&self) -> u32 {
        self.minimum_thumb_cells
    }

    /// How many rows one wheel line moves.
    #[must_use]
    pub const fn wheel_rows(&self) -> usize {
        self.wheel_rows
    }

    /// The motion set on this skin, or `None` when the theme decides.
    #[must_use]
    pub const fn motion(&self) -> Option<WidgetMotion> {
        self.motion
    }

    /// What a click on the track does.
    #[must_use]
    pub const fn track_click(&self) -> TrackClick {
        self.track_click
    }

    /// The paints of the track and the arrows.
    #[must_use]
    pub const fn paints(&self) -> &LookPaints {
        &self.paints
    }

    /// The paints of the thumb.
    #[must_use]
    pub const fn thumb_paints(&self) -> &LookPaints {
        &self.thumb_paints
    }
}

/// The scrollbar systems in `Update`, chained in this order: `add_thumb_glides` (gives a new bar
/// its thumb state), `read_scrollbar_keys`, `drag_scrollbars`, `clear_stale_drags`,
/// `glide_thumbs` (moves the thumb with the motion and updates
/// [`GridScrollbar::thumb_start_pixels`]), and `sync_thumb_glyphs` (one glyph for each thumb
/// cell). They run after [`WidgetLookSystems`]. Observers are not in the set: a click on the
/// track or an arrow, the wheel, and the end of a drag arrive through observers, so react to any
/// change with an observer on [`ValueChanged<usize>`], not with a system ordered against this
/// set. The drawing runs in `PostUpdate` inside
/// [`CustomDrawSystems`](crate::CustomDrawSystems), after the panels are sized.
///
/// ```ignore
/// app.add_systems(Update, show_rows.after(ScrollbarSystems));
/// ```
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ScrollbarSystems;

/// Where the thumb is on screen and where it is going, in pixels from the start of the track.
/// Not saved: the glide starts again at the row's spot after a load.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq)]
struct ThumbGlide {
    follower: MotionFollower,
    placed: bool,
}

impl ThumbGlide {
    /// Where the thumb's start is on screen, in pixels from the start of the track.
    fn current(&self) -> f32 {
        self.follower.value()
    }

    /// Puts the thumb at `pixels` with nowhere to go.
    fn snap_to(&mut self, pixels: f32) {
        self.follower.snap_to(pixels);
        self.placed = true;
    }

    /// Aims at `pixels`. The first aim puts the thumb there at once.
    fn aim(&mut self, pixels: f32, motion: WidgetMotion) {
        if self.placed {
            self.follower.aim(pixels, motion);
        } else {
            self.snap_to(pixels);
        }
    }

    /// Moves along the glide by `delta` seconds.
    fn advance(&mut self, delta: f32, motion: WidgetMotion) {
        self.follower.advance(delta, motion);
    }
}

/// Present while a pointer holds the thumb: the pixels from the thumb's start to where it was
/// grabbed. Not saved.
#[derive(Component, Clone, Copy, Debug)]
struct ScrollbarGrab(f32);

/// Marks one cell of the thumb, a glyph child of the bar.
#[derive(Component)]
struct ThumbGlyph {
    index: u32,
}

/// The cells of a bar in its layer, and the pixels of its cells along the bar.
#[derive(Clone, Copy, Debug, PartialEq)]
struct ScrollbarGeometry {
    orientation: ScrollOrientation,
    track_start: i32,
    track_cells: u32,
    thumb_cells: u32,
    cross: i32,
    cell_pixels: f32,
    arrows: bool,
}

impl ScrollbarGeometry {
    /// The geometry of `bar` in `area`, or `None` for an empty area or a cell with no size.
    fn new(
        bar: &GridScrollbar,
        skin: &ScrollbarSkin,
        area: CellRectangle,
        cell_pixels: f32,
    ) -> Option<Self> {
        let (start, length, cross) = match bar.orientation() {
            ScrollOrientation::Vertical => {
                (area.y, area.height, area.x + (area.width / 2).cast_signed())
            }
            ScrollOrientation::Horizontal => {
                (area.x, area.width, area.y + (area.height / 2).cast_signed())
            }
        };
        if length == 0 || cell_pixels <= 0.0 {
            return None;
        }
        let arrows = skin.arrows() && length >= 3;
        let reserved = u32::from(arrows);
        let track_cells = length - 2 * reserved;
        Some(Self {
            orientation: bar.orientation(),
            track_start: start + reserved.cast_signed(),
            track_cells,
            thumb_cells: bar.thumb_cells(track_cells, skin.minimum_thumb_cells()),
            cross,
            cell_pixels,
            arrows,
        })
    }

    /// How far the thumb's start can travel, in pixels.
    fn travel(&self) -> f32 {
        (self.track_cells - self.thumb_cells) as f32 * self.cell_pixels
    }

    /// The pixel spot of the thumb's start for `position`.
    fn thumb_pixels_for(&self, position: usize, maximum: usize) -> f32 {
        if maximum == 0 {
            return 0.0;
        }
        self.travel() * position as f32 / maximum as f32
    }

    /// The position whose spot is nearest to `thumb_pixels`.
    fn position_for(&self, thumb_pixels: f32, maximum: usize) -> usize {
        let travel = self.travel();
        if maximum == 0 || travel <= 0.0 {
            return 0;
        }
        let fraction = thumb_pixels.clamp(0.0, travel) / travel;
        ((fraction * maximum as f32).round() as usize).min(maximum)
    }

    /// The part of `point` (pixels from the layer's corner) along the bar, from the bar's cell 0.
    fn along(&self, point: Vec2) -> f32 {
        match self.orientation {
            ScrollOrientation::Vertical => point.y,
            ScrollOrientation::Horizontal => point.x,
        }
    }

    /// The pixels of `point` from the start of the track.
    fn track_pixels(&self, point: Vec2) -> f32 {
        self.along(point) - self.track_start as f32 * self.cell_pixels
    }

    /// The cell at `along` cells along the bar.
    fn cell_at(&self, along: i32) -> IVec2 {
        match self.orientation {
            ScrollOrientation::Vertical => IVec2::new(self.cross, along),
            ScrollOrientation::Horizontal => IVec2::new(along, self.cross),
        }
    }
}

/// What a press on the bar does.
#[derive(Clone, Copy, Debug, PartialEq)]
enum PressAction {
    /// The thumb was grabbed this many pixels from its start.
    Grab(f32),
    /// The position moves here.
    Move(usize),
}

/// What a press at `point` does, with the thumb's start at `thumb_start` pixels.
fn press_action(
    bar: &GridScrollbar,
    skin: &ScrollbarSkin,
    geometry: &ScrollbarGeometry,
    point: Vec2,
    thumb_start: f32,
) -> PressAction {
    if geometry.arrows {
        let cell = (geometry.along(point) / geometry.cell_pixels).floor() as i32;
        if cell == geometry.track_start - 1 {
            return PressAction::Move(bar.moved_by(-1));
        }
        if cell == geometry.track_start + geometry.track_cells.cast_signed() {
            return PressAction::Move(bar.moved_by(1));
        }
    }
    let pixels = geometry.track_pixels(point);
    let thumb_length = geometry.thumb_cells as f32 * geometry.cell_pixels;
    if pixels >= thumb_start && pixels < thumb_start + thumb_length {
        return PressAction::Grab(pixels - thumb_start);
    }
    match skin.track_click() {
        TrackClick::Jump => PressAction::Move(
            geometry.position_for(pixels - thumb_length / 2.0, bar.max_position()),
        ),
        TrackClick::Page => {
            let page = isize::try_from(bar.visible().max(1)).unwrap_or(isize::MAX);
            PressAction::Move(bar.moved_by(if pixels < thumb_start { -page } else { page }))
        }
    }
}

/// The part of a row a wheel has turned that did not yet add up to a whole row, per bar. Not
/// saved. A trackpad sends many tiny events; they add up here instead of each moving a row.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq)]
struct WheelRemainder(f32);

/// Adds a wheel of `lines` lines to the `remainder` of rows turned so far: the whole rows to move
/// now, and the part of a row that is left.
fn take_whole_rows(remainder: f32, lines: f32, rows_per_line: usize) -> (isize, f32) {
    let exact = lines.mul_add(rows_per_line as f32, remainder);
    let whole = exact.trunc();
    (whole as isize, exact - whole)
}

fn axis_pixels(orientation: ScrollOrientation, cell_size: UVec2) -> f32 {
    match orientation {
        ScrollOrientation::Vertical => cell_size.y as f32,
        ScrollOrientation::Horizontal => cell_size.x as f32,
    }
}

fn area_of(grid: &TerminalGrid, panel: Option<&Panel>) -> CellRectangle {
    let whole = grid.area();
    panel.map_or(whole, |panel| panel.content_area(whole))
}

/// The skin of a scrollbar, with one warning when there is none. A bar without a skin must not
/// stop the others.
fn skin_of<'a>(skins: &'a SkinQuery<ScrollbarSkin>, bar: Entity) -> Option<&'a ScrollbarSkin> {
    let skin = skins.get(bar);
    if skin.is_none() {
        warn_once!(
            "A GridScrollbar has no ScrollbarSkin and no DefaultSkin<ScrollbarSkin> resource \
             exists; insert one with `app.insert_default_skin(ScrollbarSkin::default())`"
        );
    }
    skin
}

/// A scrollbar that is a part of a compound is not focusable on its own.
fn release_part_scrollbars_added(
    added: On<Add<GridScrollbar>>,
    parts: Query<(), With<PartOf>>,
    mut commands: Commands,
) {
    if parts.contains(added.entity) {
        commands.entity(added.entity).try_remove::<Focusable>();
    }
}

/// A scrollbar that becomes a part of a compound is not focusable on its own.
fn release_scrollbars_made_parts(
    added: On<Add<PartOf>>,
    bars: Query<(), With<GridScrollbar>>,
    mut commands: Commands,
) {
    if bars.contains(added.entity) {
        commands.entity(added.entity).try_remove::<Focusable>();
    }
}

/// Everything a press needs to move a bar.
type ScrollbarPressData = (
    Entity,
    &'static mut GridScrollbar,
    &'static ThumbGlide,
    &'static TerminalGrid,
    &'static GridCellSize,
    Option<&'static Panel>,
);

/// A press on a bar grabs the thumb, or moves the position when it lands on the track or an arrow.
fn begin_scrollbar_press(
    press: On<CellPressed>,
    pointer: GridPointer,
    skins: SkinQuery<ScrollbarSkin>,
    mut bars: Query<ScrollbarPressData, Without<WidgetDisabled>>,
    mut commands: Commands,
) {
    if press.button != PointerButton::Primary {
        return;
    }
    // Most layers are not scrollbars. A bar has no thumb spot until its first frame in the set.
    let Ok((entity, mut bar, glide, grid, cell_size, panel)) = bars.get_mut(press.layer) else {
        return;
    };
    let Some(cell_size) = cell_size.get() else {
        return;
    };
    let cell_size = cell_size.as_vec2();
    let Some(skin) = skin_of(&skins, entity) else {
        return;
    };
    // The pointer is gone only when a touch lifted within the frame; the pressed cell is the best
    // answer then.
    let point = pointer
        .main_pointer_position()
        .and_then(|viewport_point| pointer.layer_point(entity, viewport_point))
        .unwrap_or_else(|| {
            Vec2::new(
                (press.cell.x as f32 + 0.5) * cell_size.x,
                (press.cell.y as f32 + 0.5) * cell_size.y,
            )
        });
    let Some(geometry) = ScrollbarGeometry::new(
        &bar,
        skin,
        area_of(grid, panel),
        axis_pixels(bar.orientation(), cell_size.as_uvec2()),
    ) else {
        return;
    };
    match press_action(&bar, skin, &geometry, point, glide.current()) {
        PressAction::Grab(offset) => {
            if !bar.dragging {
                bar.dragging = true;
            }
            commands.entity(entity).insert(ScrollbarGrab(offset));
        }
        PressAction::Move(position) => {
            if position != bar.position {
                bar.position = position;
                commands.trigger(ValueChanged {
                    widget: entity,
                    value: position,
                });
            }
        }
    }
}

/// The button coming up lets go of the thumb.
fn end_scrollbar_grab(
    release: On<CellReleased>,
    mut bars: Query<&mut GridScrollbar, With<ScrollbarGrab>>,
    mut commands: Commands,
) {
    if release.button != PointerButton::Primary {
        return;
    }
    // Most layers are not held bars.
    let Ok(mut bar) = bars.get_mut(release.layer) else {
        return;
    };
    if bar.dragging {
        bar.dragging = false;
    }
    commands.entity(release.layer).try_remove::<ScrollbarGrab>();
}

/// The wheel over a bar moves it.
fn scroll_on_wheel(
    scrolled: On<CellScrolled>,
    skins: SkinQuery<ScrollbarSkin>,
    mut bars: Query<WheelBarData, Without<WidgetDisabled>>,
    mut commands: Commands,
) {
    // Most layers are not scrollbars.
    let Ok((mut bar, cell_size, remainder)) = bars.get_mut(scrolled.layer) else {
        return;
    };
    let Some(skin) = skin_of(&skins, scrolled.layer) else {
        return;
    };
    // A wheel turned away from the user (positive y) scrolls up, toward row 0.
    let amount = match bar.orientation() {
        ScrollOrientation::Vertical => -scrolled.y,
        ScrollOrientation::Horizontal if scrolled.x.abs() > f32::EPSILON => scrolled.x,
        ScrollOrientation::Horizontal => -scrolled.y,
    };
    let lines = match scrolled.unit {
        MouseScrollUnit::Line => amount,
        MouseScrollUnit::Pixel => {
            let cell_height = cell_size
                .and_then(GridCellSize::get)
                .map_or(FALLBACK_CELL_PIXELS, |size| size.y as f32);
            amount / cell_height
        }
    };
    let carried = remainder.as_ref().map_or(0.0, |remainder| remainder.0);
    let (rows, mut left) = take_whole_rows(carried, lines, skin.wheel_rows());
    let position = bar.moved_by(rows);
    if position != bar.position {
        bar.position = position;
        commands.trigger(ValueChanged {
            widget: scrolled.layer,
            value: position,
        });
    } else if rows != 0 {
        // Pushing against an end: the rest of the turn is not saved up for the way back.
        left = 0.0;
    }
    match remainder {
        Some(mut remainder) => {
            if remainder.0.to_bits() != left.to_bits() {
                remainder.0 = left;
            }
        }
        None => {
            commands.entity(scrolled.layer).insert(WheelRemainder(left));
        }
    }
}

/// What the wheel reads and changes on a bar.
type WheelBarData = (
    &'static mut GridScrollbar,
    Option<&'static GridCellSize>,
    Option<&'static mut WheelRemainder>,
);

/// Gives every new bar its thumb spot.
fn add_thumb_glides(
    bars: Query<Entity, (With<GridScrollbar>, Without<ThumbGlide>)>,
    mut commands: Commands,
) {
    for entity in &bars {
        commands.entity(entity).insert(ThumbGlide::default());
    }
}

/// Bars that read keys: enabled ones that are not a part of a compound.
type KeyableBarFilter = (Without<WidgetDisabled>, Without<PartOf>);

/// The keys of a focused scrollbar.
fn read_scrollbar_keys(
    mut keys: MessageReader<KeyboardInput>,
    focus: Res<Focus>,
    mut bars: Query<&mut GridScrollbar, KeyableBarFilter>,
    mut commands: Commands,
) {
    // Most of the time the focus is on something else, or nothing.
    let Some(widget) = focus.current() else {
        return;
    };
    let Ok(mut bar) = bars.get_mut(widget) else {
        return;
    };
    for key in keys.read() {
        if key.state != ButtonState::Pressed {
            continue;
        }
        let Some(target) = bar.key_target(&key.logical_key) else {
            continue;
        };
        if target != bar.position {
            bar.position = target;
            commands.trigger(ValueChanged {
                widget,
                value: target,
            });
        }
    }
}

/// What a drag reads and changes on a bar.
type ScrollbarDragData = (
    Entity,
    &'static mut GridScrollbar,
    &'static mut ThumbGlide,
    &'static ScrollbarGrab,
    &'static TerminalGrid,
    &'static GridCellSize,
    Option<&'static Panel>,
);

/// A bar whose thumb is held follows the pointer pixel for pixel.
fn drag_scrollbars(
    pointer: GridPointer,
    skins: SkinQuery<ScrollbarSkin>,
    mut bars: Query<ScrollbarDragData, Without<WidgetDisabled>>,
    mut commands: Commands,
) {
    // No pointer: a touch lifted, which ends the drag next.
    let Some(viewport_point) = pointer.main_pointer_position() else {
        return;
    };
    for (entity, mut bar, mut glide, grab, grid, cell_size, panel) in &mut bars {
        let (Some(cell_size), Some(skin)) = (cell_size.get(), skin_of(&skins, entity)) else {
            continue;
        };
        // The pointer can be off the layer's plane for a frame.
        let Some(point) = pointer.layer_point(entity, viewport_point) else {
            continue;
        };
        let Some(geometry) = ScrollbarGeometry::new(
            &bar,
            skin,
            area_of(grid, panel),
            axis_pixels(bar.orientation(), cell_size),
        ) else {
            continue;
        };
        let thumb_start = (geometry.track_pixels(point) - grab.0).clamp(0.0, geometry.travel());
        if (glide.current() - thumb_start).abs() > SAME_SPOT_PIXELS || glide.follower.is_moving() {
            glide.snap_to(thumb_start);
        }
        if (bar.thumb_pixels - thumb_start).abs() > SAME_SPOT_PIXELS {
            bar.thumb_pixels = thumb_start;
        }
        let position = geometry.position_for(thumb_start, bar.max_position());
        if position != bar.position {
            bar.position = position;
            commands.trigger(ValueChanged {
                widget: entity,
                value: position,
            });
        }
    }
}

/// A bar that says it is dragging but holds no thumb (a savestate brought it back mid-drag) stops
/// dragging.
fn clear_stale_drags(mut bars: Query<&mut GridScrollbar, Without<ScrollbarGrab>>) {
    for mut bar in &mut bars {
        if bar.dragging {
            bar.dragging = false;
        }
    }
}

/// What the glide reads from a bar.
type ScrollbarGlideData = (
    Entity,
    &'static mut GridScrollbar,
    &'static mut ThumbGlide,
    &'static TerminalGrid,
    &'static GridCellSize,
    Option<&'static Panel>,
);

/// Moves every thumb toward the spot of its row, over the skin's glide time. Respects the virtual
/// clock, so pausing or slowing time slows the glide too.
fn glide_thumbs(
    time: Res<Time>,
    theme: Res<WidgetTheme>,
    skins: SkinQuery<ScrollbarSkin>,
    mut bars: Query<ScrollbarGlideData>,
) {
    for (entity, mut bar, mut glide, grid, cell_size, panel) in &mut bars {
        // A held thumb follows the pointer instead.
        if bar.is_dragging() {
            continue;
        }
        let (Some(cell_size), Some(skin)) = (cell_size.get(), skin_of(&skins, entity)) else {
            continue;
        };
        let Some(geometry) = ScrollbarGeometry::new(
            &bar,
            skin,
            area_of(grid, panel),
            axis_pixels(bar.orientation(), cell_size),
        ) else {
            continue;
        };
        let motion = theme.motion_or(skin.motion());
        let mut next = *glide;
        next.aim(
            geometry.thumb_pixels_for(bar.position(), bar.max_position()),
            motion,
        );
        next.advance(time.delta_secs(), motion);
        if next != *glide {
            *glide = next;
        }
        // Bits, so a glide that has stopped writes nothing and a custom drawer sees no change.
        if bar.thumb_pixels.to_bits() != next.current().to_bits() {
            bar.thumb_pixels = next.current();
        }
    }
}

/// What the thumb sync reads from a bar.
type ScrollbarThumbData = (
    Entity,
    &'static GridScrollbar,
    &'static TerminalGrid,
    &'static GridCellSize,
    Option<&'static Panel>,
    Option<&'static Children>,
);

/// Keeps one thumb glyph child for each cell of the thumb.
fn sync_thumb_glyphs(
    skins: SkinQuery<ScrollbarSkin>,
    bars: Query<ScrollbarThumbData, Without<CustomDrawn>>,
    glyphs: Query<&ThumbGlyph>,
    mut commands: Commands,
) {
    for (entity, bar, grid, cell_size, panel, children) in &bars {
        let (Some(cell_size), Some(skin)) = (cell_size.get(), skin_of(&skins, entity)) else {
            continue;
        };
        let wanted = ScrollbarGeometry::new(
            bar,
            skin,
            area_of(grid, panel),
            axis_pixels(bar.orientation(), cell_size),
        )
        .map_or(0, |geometry| geometry.thumb_cells);
        let mut present = Vec::new();
        for child in children.into_iter().flat_map(|children| children.iter()) {
            if let Ok(glyph) = glyphs.get(child) {
                if glyph.index >= wanted {
                    commands.entity(child).try_despawn();
                } else {
                    present.push(glyph.index);
                }
            }
        }
        for index in (0..wanted).filter(|index| !present.contains(index)) {
            commands.spawn((
                ThumbGlyph { index },
                GridGlyph::new(skin.thumb(), Color::WHITE),
                GridCell::default(),
                Visibility::Hidden,
                ChildOf(entity),
                rebuilt_child(),
            ));
        }
    }
}

/// What the drawing reads from a bar, and its grid.
type ScrollbarDrawData = (
    Entity,
    Ref<'static, GridScrollbar>,
    Ref<'static, WidgetLook>,
    Option<Ref<'static, Panel>>,
    Has<RedrawRequested>,
    GridWriter,
);

/// Draws the track and the arrows of every bar that changed.
fn draw_scrollbars(
    skins: SkinQuery<ScrollbarSkin>,
    theme: Res<WidgetTheme>,
    mut bars: Query<ScrollbarDrawData, Without<CustomDrawn>>,
    still_bars: Query<(), With<GridScrollbar>>,
    mut drawn_sizes: Local<HashMap<Entity, UVec2>>,
) {
    drawn_sizes.retain(|entity, _| still_bars.contains(*entity));
    for (entity, bar, look, panel, redraw_requested, mut grid) in &mut bars {
        let size = UVec2::new(grid.width(), grid.height());
        // The panel has not sized the layer yet; nothing written now would stay.
        if size.x == 0 || size.y == 0 {
            continue;
        }
        let changed = drawn_sizes.get(&entity) != Some(&size)
            || redraw_requested
            || bar.is_changed()
            || look.is_changed()
            || panel.as_ref().is_some_and(DetectChanges::is_changed)
            || skins.is_changed(entity)
            || theme.is_changed();
        if !changed {
            continue;
        }
        drawn_sizes.insert(entity, size);
        let Some(skin) = skin_of(&skins, entity) else {
            continue;
        };
        let paint = skin.paints().resolve(*look, &theme);
        let whole = CellRectangle::new(0, 0, size.x, size.y);
        let area = panel
            .as_deref()
            .map_or(whole, |panel| panel.content_area(whole));
        grid.fill_rectangle(area, skin.track(), paint);
        let Some(geometry) = ScrollbarGeometry::new(&bar, skin, area, 1.0) else {
            continue;
        };
        if geometry.arrows {
            let (start_arrow, end_arrow) = skin.arrow_glyphs(bar.orientation());
            let after_track = geometry.track_start + geometry.track_cells.cast_signed();
            for (along, glyph) in [
                (geometry.track_start - 1, start_arrow),
                (after_track, end_arrow),
            ] {
                let cell = geometry.cell_at(along);
                grid.fill_rectangle(CellRectangle::new(cell.x, cell.y, 1, 1), glyph, paint);
            }
        }
    }
}

/// What the thumb placement reads from a bar.
type ScrollbarPlaceData = (
    &'static GridScrollbar,
    &'static WidgetLook,
    &'static ThumbGlide,
    &'static TerminalGrid,
    &'static GridCellSize,
    Option<&'static Panel>,
);

/// What the placement changes on a thumb glyph.
type ThumbGlyphData = (
    &'static ChildOf,
    &'static ThumbGlyph,
    &'static mut GridGlyph,
    &'static mut GridCell,
    &'static mut Visibility,
);

/// Puts every thumb glyph where its bar's thumb is: whole cells plus one pixel offset along the
/// bar, the same offset for every cell of the thumb. Writes only what differs.
fn place_thumb_glyphs(
    skins: SkinQuery<ScrollbarSkin>,
    theme: Res<WidgetTheme>,
    bars: Query<ScrollbarPlaceData, Without<CustomDrawn>>,
    mut glyphs: Query<ThumbGlyphData>,
) {
    for (parent, thumb, mut glyph, mut cell, mut visibility) in &mut glyphs {
        let Ok((bar, look, glide, grid, cell_size, panel)) = bars.get(parent.parent()) else {
            // A custom-drawn bar draws its own thumb; the glyph stays where it is.
            continue;
        };
        let (Some(cell_size), Some(skin)) = (cell_size.get(), skin_of(&skins, parent.parent()))
        else {
            continue;
        };
        let geometry = ScrollbarGeometry::new(
            bar,
            skin,
            area_of(grid, panel),
            axis_pixels(bar.orientation(), cell_size),
        );
        let wanted_visibility = if geometry.is_some() {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
        if *visibility != wanted_visibility {
            *visibility = wanted_visibility;
        }
        let Some(geometry) = geometry else {
            continue;
        };
        let color = skin
            .thumb_paints()
            .resolve(*look, &theme)
            .foreground_color()
            .unwrap_or(Color::WHITE);
        if glyph.character() != skin.thumb() {
            glyph.set_character(skin.thumb());
        }
        if glyph.foreground() != color {
            glyph.set_foreground(color);
        }
        let thumb_pixels = glide.current().clamp(0.0, geometry.travel());
        let whole_cells = (thumb_pixels / geometry.cell_pixels).floor();
        let nudge = thumb_pixels - whole_cells * geometry.cell_pixels;
        let along = geometry.track_start + whole_cells as i32 + thumb.index.cast_signed();
        let offset = match geometry.orientation {
            ScrollOrientation::Vertical => Vec2::new(0.0, nudge),
            ScrollOrientation::Horizontal => Vec2::new(nudge, 0.0),
        };
        let wanted = GridCell::at(geometry.cell_at(along)).with_pixel_offset(offset);
        if *cell != wanted {
            *cell = wanted;
        }
    }
}

pub(super) fn add_scrollbar_support(app: &mut App) {
    app.insert_default_skin(ScrollbarSkin::default())
        .register_type::<GridScrollbar>()
        .register_type::<ScrollOrientation>()
        .register_type::<TrackClick>()
        .register_type::<ScrollbarSkin>()
        .register_type::<DefaultSkin<ScrollbarSkin>>()
        .register_saved_component::<GridScrollbar>()
        .register_saved_component::<ScrollbarSkin>()
        .register_saved_resource::<DefaultSkin<ScrollbarSkin>>()
        .mark_custom_redraw_on::<GridScrollbar, ScrollbarSkin>()
        .add_observer(release_part_scrollbars_added)
        .add_observer(release_scrollbars_made_parts)
        .add_observer(begin_scrollbar_press)
        .add_observer(end_scrollbar_grab)
        .add_observer(scroll_on_wheel)
        .configure_sets(Update, ScrollbarSystems.after(WidgetLookSystems))
        .add_systems(
            Update,
            (
                add_thumb_glides,
                read_scrollbar_keys,
                drag_scrollbars,
                clear_stale_drags,
                glide_thumbs,
                sync_thumb_glyphs,
            )
                .chain()
                .in_set(ScrollbarSystems),
        )
        .add_systems(
            PostUpdate,
            (draw_scrollbars, place_thumb_glyphs).in_set(CustomDrawSystems),
        );
}

#[cfg(test)]
mod tests {
    use asciibevy::prelude::HeadlessTerminalPlugin;
    use bevy::picking::pointer::PointerId;

    use super::*;
    use crate::{
        focus::add_focus_support,
        looks::add_looks_support,
        parts::{PropagatedEventExt, add_parts_support},
    };

    #[derive(Resource, Default)]
    struct Changes(Vec<(Entity, usize)>);

    fn scrollbar_app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, HeadlessTerminalPlugin));
        add_focus_support(&mut app);
        add_looks_support(&mut app);
        add_parts_support(&mut app);
        add_scrollbar_support(&mut app);
        app.init_resource::<Changes>().add_observer(
            |changed: On<ValueChanged<usize>>, mut log: ResMut<Changes>| {
                if changed.is_original() {
                    log.0.push((changed.widget, changed.value));
                }
            },
        );
        app.update();
        app
    }

    fn press_key(app: &mut App, logical_key: Key) {
        app.world_mut().write_message(KeyboardInput {
            key_code: KeyCode::KeyA,
            logical_key,
            state: ButtonState::Pressed,
            text: None,
            repeat: false,
            window: Entity::PLACEHOLDER,
        });
        app.update();
    }

    fn position_of(app: &App, bar: Entity) -> usize {
        app.world()
            .get::<GridScrollbar>(bar)
            .map_or(usize::MAX, GridScrollbar::position)
    }

    fn scroll(app: &mut App, layer: Entity, y: f32) {
        app.world_mut().trigger(CellScrolled {
            layer,
            cell: IVec2::ZERO,
            pointer: PointerId::Mouse,
            unit: MouseScrollUnit::Line,
            x: 0.0,
            y,
        });
        app.update();
    }

    fn geometry(bar: &GridScrollbar) -> ScrollbarGeometry {
        ScrollbarGeometry::new(
            bar,
            &ScrollbarSkin::default(),
            CellRectangle::new(0, 0, 1, 12),
            16.0,
        )
        .expect("the area has cells")
    }

    #[test]
    fn the_position_is_clamped_and_the_setters_report_changes() {
        let mut bar = GridScrollbar::vertical(100, 10).with_position(500);
        assert_eq!(bar.position(), 90);
        assert!(bar.set_position(40));
        assert!(!bar.set_position(40));
        assert!(bar.set_lengths(30, 10));
        assert_eq!(bar.position(), 20);
        assert!(!bar.set_lengths(30, 10));
        assert!(bar.set_visible(40));
        assert_eq!((bar.max_position(), bar.position()), (0, 0));
        assert!(bar.set_total(50));
        assert_eq!(bar.total(), 50);
        assert_eq!(bar.visible(), 40);
        assert!(!bar.is_dragging());
    }

    #[test]
    fn the_thumb_is_proportional_has_a_minimum_and_fills_the_track_when_all_shows() {
        let bar = GridScrollbar::vertical(100, 50);
        assert_eq!(bar.thumb_cells(12, 1), 6);
        let long = GridScrollbar::vertical(10_000, 10);
        assert_eq!(long.thumb_cells(12, 1), 1);
        assert_eq!(long.thumb_cells(12, 3), 3);
        assert_eq!(long.thumb_cells(2, 5), 2);
        assert_eq!(GridScrollbar::vertical(5, 10).thumb_cells(12, 1), 12);
        assert_eq!(bar.thumb_cells(0, 1), 0);
    }

    #[test]
    fn the_thumb_spot_and_the_position_match_in_pixels() {
        let bar = GridScrollbar::vertical(112, 12);
        let geometry = geometry(&bar);
        assert_eq!(geometry.thumb_cells, 1);
        assert!((geometry.travel() - 176.0).abs() < 1e-3);
        assert!(geometry.thumb_pixels_for(0, 100).abs() < 1e-3);
        assert!((geometry.thumb_pixels_for(100, 100) - 176.0).abs() < 1e-3);
        assert!((geometry.thumb_pixels_for(50, 100) - 88.0).abs() < 1e-3);
        assert_eq!(geometry.position_for(88.0, 100), 50);
        assert_eq!(geometry.position_for(-20.0, 100), 0);
        assert_eq!(geometry.position_for(999.0, 100), 100);
        // A whole row of position for each 1.76 pixels: the pixel spot of a row maps back to it.
        for position in [0, 1, 37, 99, 100] {
            let pixels = geometry.thumb_pixels_for(position, 100);
            assert_eq!(geometry.position_for(pixels, 100), position);
        }
    }

    #[test]
    fn a_glide_reaches_its_target_and_retargets_from_where_it_is() {
        let motion = WidgetMotion::eased(0.1, EaseFunction::Linear);
        let mut glide = ThumbGlide::default();
        glide.aim(0.0, motion);
        glide.aim(100.0, motion);
        glide.advance(0.05, motion);
        assert!(glide.current() > 0.0 && glide.current() < 100.0);
        let halfway = glide.current();
        glide.aim(0.0, motion);
        assert!((glide.current() - halfway).abs() < f32::EPSILON);
        glide.advance(0.01, motion);
        assert!(glide.current() < halfway);
        glide.advance(1.0, motion);
        assert!(glide.current().abs() < f32::EPSILON);
        glide.aim(50.0, WidgetMotion::Instant);
        assert!((glide.current() - 50.0).abs() < f32::EPSILON);
    }

    #[test]
    fn a_skin_motion_overrides_the_theme_motion() {
        let theme = WidgetTheme::default();
        let plain = ScrollbarSkin::default();
        assert_eq!(plain.motion(), None);
        assert_eq!(theme.motion_or(plain.motion()), theme.motion);
        let own = ScrollbarSkin::default().with_motion(WidgetMotion::Instant);
        assert_eq!(own.motion(), Some(WidgetMotion::Instant));
        assert_eq!(theme.motion_or(own.motion()), WidgetMotion::Instant);
    }

    #[test]
    fn keys_move_a_focused_bar_and_send_value_changed() {
        let mut app = scrollbar_app();
        let bar = app.world_mut().spawn(GridScrollbar::vertical(100, 10)).id();
        app.world_mut().resource_mut::<Focus>().set(bar);
        app.update();
        press_key(&mut app, Key::ArrowDown);
        assert_eq!(position_of(&app, bar), 1);
        press_key(&mut app, Key::PageDown);
        assert_eq!(position_of(&app, bar), 11);
        press_key(&mut app, Key::ArrowUp);
        assert_eq!(position_of(&app, bar), 10);
        press_key(&mut app, Key::End);
        assert_eq!(position_of(&app, bar), 90);
        press_key(&mut app, Key::Home);
        assert_eq!(position_of(&app, bar), 0);
        assert_eq!(app.world().resource::<Changes>().0.len(), 5);
        // Already at the start: no change, no event. A sideways key is not read.
        press_key(&mut app, Key::Home);
        press_key(&mut app, Key::ArrowRight);
        assert_eq!(app.world().resource::<Changes>().0.len(), 5);
    }

    #[test]
    fn a_horizontal_bar_reads_left_and_right() {
        let mut app = scrollbar_app();
        let bar = app
            .world_mut()
            .spawn(GridScrollbar::horizontal(100, 10))
            .id();
        app.world_mut().resource_mut::<Focus>().set(bar);
        app.update();
        press_key(&mut app, Key::ArrowRight);
        press_key(&mut app, Key::ArrowDown);
        assert_eq!(position_of(&app, bar), 1);
        press_key(&mut app, Key::ArrowLeft);
        assert_eq!(position_of(&app, bar), 0);
    }

    #[test]
    fn setters_send_nothing_and_a_standalone_bar_is_focusable() {
        let mut app = scrollbar_app();
        let bar = app.world_mut().spawn(GridScrollbar::vertical(100, 10)).id();
        if let Some(mut scrollbar) = app.world_mut().get_mut::<GridScrollbar>(bar) {
            scrollbar.set_position(30);
        }
        app.update();
        assert_eq!(position_of(&app, bar), 30);
        assert!(app.world().resource::<Changes>().0.is_empty());
        assert!(app.world().get::<Focusable>(bar).is_some());
    }

    #[test]
    fn a_click_on_the_track_pages_toward_it_or_jumps() {
        let bar = GridScrollbar::vertical(112, 12).with_position(50);
        let geometry = geometry(&bar);
        let thumb_start = geometry.thumb_pixels_for(50, 100);
        let page = ScrollbarSkin::default();
        let below = Vec2::new(8.0, 180.0);
        assert_eq!(
            press_action(&bar, &page, &geometry, below, thumb_start),
            PressAction::Move(62)
        );
        let above = Vec2::new(8.0, 4.0);
        assert_eq!(
            press_action(&bar, &page, &geometry, above, thumb_start),
            PressAction::Move(38)
        );
        let jump = ScrollbarSkin::default().with_track_click(TrackClick::Jump);
        let PressAction::Move(position) = press_action(&bar, &jump, &geometry, above, thumb_start)
        else {
            panic!("a click above the thumb moves");
        };
        assert!(position < 5);
        let on_thumb = Vec2::new(8.0, thumb_start + 4.0);
        assert_eq!(
            press_action(&bar, &page, &geometry, on_thumb, thumb_start),
            PressAction::Grab(4.0)
        );
    }

    #[test]
    fn an_arrow_click_moves_one_row() {
        let bar = GridScrollbar::vertical(100, 10).with_position(5);
        let skin = ScrollbarSkin::default().with_arrows(true);
        let geometry = ScrollbarGeometry::new(&bar, &skin, CellRectangle::new(0, 0, 1, 12), 16.0)
            .expect("the area has cells");
        assert_eq!((geometry.track_start, geometry.track_cells), (1, 10));
        let start_arrow = Vec2::new(8.0, 8.0);
        assert_eq!(
            press_action(&bar, &skin, &geometry, start_arrow, 0.0),
            PressAction::Move(4)
        );
        let end_arrow = Vec2::new(8.0, 11.0 * 16.0 + 8.0);
        assert_eq!(
            press_action(&bar, &skin, &geometry, end_arrow, 0.0),
            PressAction::Move(6)
        );
    }

    #[test]
    fn the_wheel_moves_by_the_skin_rows_and_a_skin_on_the_bar_overrides_the_default() {
        let mut app = scrollbar_app();
        let plain = app
            .world_mut()
            .spawn(GridScrollbar::vertical(100, 10).with_position(50))
            .id();
        let slow = app
            .world_mut()
            .spawn((
                GridScrollbar::vertical(100, 10).with_position(50),
                ScrollbarSkin::default().with_wheel_rows(1),
            ))
            .id();
        scroll(&mut app, plain, -1.0);
        scroll(&mut app, slow, -1.0);
        assert_eq!(position_of(&app, plain), 53);
        assert_eq!(position_of(&app, slow), 51);
        scroll(&mut app, plain, 2.0);
        assert_eq!(position_of(&app, plain), 47);
        assert_eq!(app.world().resource::<Changes>().0.len(), 3);
    }

    #[test]
    fn small_wheel_turns_add_up_and_a_two_line_turn_moves_six_rows() {
        assert_eq!(take_whole_rows(0.0, 2.0, 3), (6, 0.0));
        assert_eq!(take_whole_rows(0.0, -2.0, 3), (-6, 0.0));
        let (mut remainder, mut moved) = (0.0, 0);
        for _ in 0..16 {
            let (rows, left) = take_whole_rows(remainder, 1.0 / 16.0, 3);
            moved += rows;
            remainder = left;
        }
        // 16 turns of a sixteenth of a line is one line, which is three rows in all.
        assert_eq!(moved, 3);
        assert!(remainder.abs() < 1e-4);
        assert_eq!(take_whole_rows(0.0, 0.1, 3).0, 0);
    }

    #[test]
    fn pixel_wheel_events_add_up_to_a_row_before_the_bar_moves() {
        let mut app = scrollbar_app();
        let bar = app
            .world_mut()
            .spawn(GridScrollbar::vertical(100, 10).with_position(50))
            .id();
        for _ in 0..5 {
            app.world_mut().trigger(CellScrolled {
                layer: bar,
                cell: IVec2::ZERO,
                pointer: PointerId::Mouse,
                unit: MouseScrollUnit::Pixel,
                x: 0.0,
                y: -1.0,
            });
            app.update();
        }
        assert_eq!(position_of(&app, bar), 50);
        app.world_mut().trigger(CellScrolled {
            layer: bar,
            cell: IVec2::ZERO,
            pointer: PointerId::Mouse,
            unit: MouseScrollUnit::Pixel,
            x: 0.0,
            y: -1.0,
        });
        app.update();
        assert_eq!(position_of(&app, bar), 51);
        assert_eq!(app.world().resource::<Changes>().0.len(), 1);
    }

    #[test]
    fn set_position_does_nothing_while_the_thumb_is_dragged() {
        let mut bar = GridScrollbar::vertical(100, 10);
        bar.dragging = true;
        assert!(!bar.set_position(30));
        assert_eq!(bar.position(), 0);
        bar.dragging = false;
        assert!(bar.set_position(30));
        assert!(bar.thumb_start_pixels().abs() < f32::EPSILON);
    }

    #[test]
    fn a_part_bar_is_not_focusable_and_ignores_the_keys_but_bubbles_its_changes() {
        let mut app = scrollbar_app();
        let compound = app.world_mut().spawn_empty().id();
        let part = app
            .world_mut()
            .spawn((GridScrollbar::vertical(100, 10), PartOf(compound)))
            .id();
        app.update();
        assert!(app.world().get::<Focusable>(part).is_none());
        app.world_mut().resource_mut::<Focus>().set(part);
        app.update();
        press_key(&mut app, Key::ArrowDown);
        assert_eq!(position_of(&app, part), 0);
        scroll(&mut app, part, -1.0);
        assert_eq!(position_of(&app, part), 3);
        assert_eq!(app.world().resource::<Changes>().0, [(part, 3)]);
    }

    #[test]
    fn a_bar_made_a_part_later_loses_its_focusable() {
        let mut app = scrollbar_app();
        let compound = app.world_mut().spawn_empty().id();
        let bar = app.world_mut().spawn(GridScrollbar::vertical(100, 10)).id();
        assert!(app.world().get::<Focusable>(bar).is_some());
        app.world_mut().entity_mut(bar).insert(PartOf(compound));
        app.update();
        assert!(app.world().get::<Focusable>(bar).is_none());
    }

    #[test]
    fn the_skin_has_builders_and_getters() {
        let skin = ScrollbarSkin::default()
            .with_track('|')
            .with_thumb('#')
            .with_arrows(true)
            .with_vertical_arrows('^', 'v')
            .with_horizontal_arrows('<', '>')
            .with_minimum_thumb_cells(2)
            .with_wheel_rows(5)
            .with_thumb_paint(WidgetLook::Focused, CellPaint::foreground(Color::WHITE));
        assert_eq!((skin.track(), skin.thumb()), ('|', '#'));
        assert_eq!(skin.arrow_glyphs(ScrollOrientation::Vertical), ('^', 'v'));
        assert_eq!(skin.arrow_glyphs(ScrollOrientation::Horizontal), ('<', '>'));
        assert_eq!((skin.minimum_thumb_cells(), skin.wheel_rows()), (2, 5));
        assert!(skin.thumb_paints().own_paint(WidgetLook::Focused).is_some());
    }
}
