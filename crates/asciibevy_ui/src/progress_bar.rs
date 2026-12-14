//! A progress bar: a fill that grows along a bar to the nearest eighth of a cell, for a loading
//! bar, a health bar, or a level meter. Display only: it is not focusable and sends no events.

use std::collections::HashMap;

use asciibevy::prelude::*;
use bevy::prelude::*;

use crate::{
    focus::WidgetDisabled,
    looks::{WidgetLook, WidgetLookSystems, WidgetTheme},
    motion::{MotionFollower, WidgetMotion},
    save_support::SaveStateAppExt,
    skin::{
        CustomDrawAppExt, CustomDrawSystems, CustomDrawn, DefaultSkin, DefaultSkinAppExt,
        LookPaints, RedrawRequested, SkinQuery,
    },
};

/// The glyph of a cell that is filled all the way, in every direction.
const FULL_BLOCK: char = '\u{2588}';

/// Left eighths, from one eighth to seven eighths: a bar filling to the right.
const LEFT_EIGHTHS: [char; 7] = [
    '\u{258F}', '\u{258E}', '\u{258D}', '\u{258C}', '\u{258B}', '\u{258A}', '\u{2589}',
];
/// Right eighths, from one eighth to seven eighths: a bar filling to the left.
const RIGHT_EIGHTHS: [char; 7] = [
    '\u{2595}',
    '\u{1FB87}',
    '\u{1FB88}',
    '\u{2590}',
    '\u{1FB89}',
    '\u{1FB8A}',
    '\u{1FB8B}',
];
/// Lower eighths, from one eighth to seven eighths: a bar filling upward.
const LOWER_EIGHTHS: [char; 7] = [
    '\u{2581}', '\u{2582}', '\u{2583}', '\u{2584}', '\u{2585}', '\u{2586}', '\u{2587}',
];
/// Upper eighths, from one eighth to seven eighths: a bar filling downward.
const UPPER_EIGHTHS: [char; 7] = [
    '\u{2594}',
    '\u{1FB82}',
    '\u{1FB83}',
    '\u{2580}',
    '\u{1FB84}',
    '\u{1FB85}',
    '\u{1FB86}',
];

/// The way a progress bar fills.
#[derive(Reflect, Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[reflect(Default)]
pub enum ProgressDirection {
    /// The fill starts at the left end and grows to the right. The default of a horizontal bar.
    #[default]
    LeftToRight,
    /// The fill starts at the right end and grows to the left.
    RightToLeft,
    /// The fill starts at the bottom and grows upward. The default of a vertical bar.
    BottomToTop,
    /// The fill starts at the top and grows downward.
    TopToBottom,
}

impl ProgressDirection {
    /// Whether the bar runs along a row (left or right) rather than a column.
    #[must_use]
    pub const fn is_horizontal(self) -> bool {
        matches!(self, Self::LeftToRight | Self::RightToLeft)
    }

    /// The glyph of a cell that is `eighths` eighths filled from the start of this direction:
    /// 1 to 7 give a partial block (the Saiksistt font has them all), 8 gives a full block, and
    /// anything else gives `None`.
    ///
    /// ```ignore
    /// assert_eq!(ProgressDirection::BottomToTop.glyph(1), Some('▁'));
    /// assert_eq!(ProgressDirection::LeftToRight.glyph(4), Some('▌'));
    /// ```
    #[must_use]
    pub const fn glyph(self, eighths: u32) -> Option<char> {
        let table = match self {
            Self::LeftToRight => &LEFT_EIGHTHS,
            Self::RightToLeft => &RIGHT_EIGHTHS,
            Self::BottomToTop => &LOWER_EIGHTHS,
            Self::TopToBottom => &UPPER_EIGHTHS,
        };
        match eighths {
            1..=7 => Some(table[eighths as usize - 1]),
            8 => Some(FULL_BLOCK),
            _ => None,
        }
    }
}

/// A progress bar from 0 to 1. Push it with a `Panel` as its own layer; it fills the panel's
/// content area inside the skin's padding. Choose an app-wide look with
/// `app.insert_default_skin(ProgressBarSkin::default())` (see [`ProgressBarSkin`]).
///
/// The fill is shown to the nearest eighth of a cell: whole blocks, then one partial block, then
/// the empty track. A value is clamped to 0 to 1, and `NaN` counts as 0. With a bar of `n` cells
/// the number of filled eighths is `progress * 8 * n` rounded to the nearest whole number (halves
/// round up), so 0 shows nothing, 1 fills the bar, and a value too small to reach half an eighth
/// shows nothing either, unless the skin asks for a visible minimum (see
/// [`ProgressBarSkin::with_visible_minimum`]).
///
/// The fill glides to a new value with the skin's [`WidgetMotion`] (else the [`WidgetTheme`]'s). A
/// new value in the middle of a glide goes on from where the fill is. Draw the glide yourself
/// from [`shown_progress`](Self::shown_progress).
///
/// The bar is not focusable and sends no events. The setters return `true` only when they changed
/// something. Calling one through `Mut<GridProgressBar>` still marks the component changed, so to
/// sync it every frame without marking it changed, use [`SetIfChanged`](crate::SetIfChanged), which
/// also handles the clamping (`set_progress(1.2)` stores 1.0):
///
/// ```ignore
/// // A loading bar, left to right.
/// commands.entity(terminal).push_layer((
///     GridProgressBar::horizontal(0.0),
///     Panel::new(CellRectangle::new(2, 10, 40, 1)),
/// ));
/// // A health bar that fills from the right, and a level meter that fills upward.
/// let health = GridProgressBar::horizontal(1.0).with_direction(ProgressDirection::RightToLeft);
/// let meter = GridProgressBar::vertical(0.0);
///
/// fn follow_the_loader(loader: Res<Loader>, mut bars: Query<&mut GridProgressBar>) {
///     for mut bar in &mut bars {
///         bar.set_if_changed(|bar| bar.set_progress(loader.fraction_done()));
///     }
/// }
/// ```
///
/// Put a label beside the bar with [`labeled_row`](crate::labeled_row) and a
/// [`GridLabel`](crate::GridLabel).
///
/// # Parts
///
/// The bar draws its cells into its own layer; it has no child entities. To draw it yourself, add
/// [`CustomDrawn`], read the getters, and use [`filled_eighths`](Self::filled_eighths) and
/// [`ProgressDirection::glyph`]. A savestate keeps the progress and the direction, and the fill
/// starts at the saved value again after a load.
#[derive(Component, Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(Component, Default)]
pub struct GridProgressBar {
    progress: f32,
    direction: ProgressDirection,
    // The value the fill shows right now, which follows `progress` with the skin's motion. Not
    // saved: a load puts the fill at the saved progress.
    #[reflect(ignore)]
    shown: f32,
}

/// The value kept between 0 and 1, with `NaN` as 0. Negative zero becomes plain zero, so two
/// values that mean the same compare equal bit for bit.
const fn sanitized(value: f32) -> f32 {
    if value.is_nan() || value <= 0.0 {
        0.0
    } else if value >= 1.0 {
        1.0
    } else {
        value
    }
}

/// How many eighths of `length_cells` cells a `progress` fills, to the nearest eighth with halves
/// rounding up. With `visible_minimum`, a progress above 0 fills at least one eighth.
fn eighths_for(progress: f32, length_cells: u32, visible_minimum: bool) -> u32 {
    let total = length_cells.saturating_mul(8);
    let exact = progress * total as f32;
    let eighths = ((exact + 0.5).floor() as u32).min(total);
    if visible_minimum && progress > 0.0 && eighths == 0 && total > 0 {
        1
    } else {
        eighths
    }
}

impl GridProgressBar {
    /// A horizontal bar at `progress` (0 to 1, clamped), filling left to right.
    ///
    /// ```ignore
    /// GridProgressBar::horizontal(0.25)
    /// ```
    #[must_use]
    pub const fn horizontal(progress: f32) -> Self {
        Self::new(progress, ProgressDirection::LeftToRight)
    }

    /// A vertical bar at `progress` (0 to 1, clamped), filling from the bottom to the top.
    ///
    /// ```ignore
    /// GridProgressBar::vertical(0.8)
    /// ```
    #[must_use]
    pub const fn vertical(progress: f32) -> Self {
        Self::new(progress, ProgressDirection::BottomToTop)
    }

    const fn new(progress: f32, direction: ProgressDirection) -> Self {
        let progress = sanitized(progress);
        Self {
            progress,
            direction,
            shown: progress,
        }
    }

    /// This bar filling in `direction`. A horizontal direction on a bar made with
    /// [`vertical`](Self::vertical) makes it horizontal, and the other way round.
    ///
    /// ```ignore
    /// GridProgressBar::horizontal(1.0).with_direction(ProgressDirection::RightToLeft)
    /// ```
    #[must_use]
    pub const fn with_direction(mut self, direction: ProgressDirection) -> Self {
        self.direction = direction;
        self
    }

    /// The progress, from 0 to 1.
    #[must_use]
    pub const fn progress(&self) -> f32 {
        self.progress
    }

    /// Which way the fill grows.
    #[must_use]
    pub const fn direction(&self) -> ProgressDirection {
        self.direction
    }

    /// The progress the fill shows right now, from 0 to 1: it follows
    /// [`progress`](Self::progress) with the skin's motion, so a [`CustomDrawn`] bar draws the
    /// glide from it. It changes every frame of a glide, which also marks the bar for a redraw.
    /// Read-only; the library keeps it up to date.
    #[must_use]
    pub const fn shown_progress(&self) -> f32 {
        sanitized(self.shown)
    }

    /// How many eighths of a bar of `length_cells` cells the shown fill covers, from 0 to
    /// `8 * length_cells`: [`shown_progress`](Self::shown_progress) rounded to the nearest eighth
    /// with halves rounding up. With `visible_minimum` a progress above 0 fills at least one
    /// eighth. For a widget that draws its own bar.
    ///
    /// ```ignore
    /// let eighths = bar.filled_eighths(40, skin.visible_minimum());
    /// let (whole_cells, partial_eighths) = (eighths / 8, eighths % 8);
    /// ```
    #[must_use]
    pub fn filled_eighths(&self, length_cells: u32, visible_minimum: bool) -> u32 {
        eighths_for(self.shown_progress(), length_cells, visible_minimum)
    }

    /// Sets the progress (clamped to 0 to 1, `NaN` as 0). The fill glides there. Sends nothing.
    /// Returns whether the progress changed. To sync it every frame without marking the bar
    /// changed, use [`SetIfChanged`](crate::SetIfChanged):
    ///
    /// ```ignore
    /// bar.set_if_changed(|bar| bar.set_progress(loader.fraction_done()));
    /// ```
    pub const fn set_progress(&mut self, progress: f32) -> bool {
        let wanted = sanitized(progress);
        if wanted.to_bits() == self.progress.to_bits() {
            return false;
        }
        self.progress = wanted;
        true
    }

    /// Sets the fill direction. Sends nothing. Returns whether it changed (see
    /// [`SetIfChanged`](crate::SetIfChanged)).
    pub fn set_direction(&mut self, direction: ProgressDirection) -> bool {
        if direction == self.direction {
            return false;
        }
        self.direction = direction;
        true
    }
}

/// How progress bars look: the paint of the fill and of the track, the glyph of the empty track,
/// padding inside the panel, whether a tiny progress still shows, and how the fill glides (else
/// the theme's [`WidgetMotion`]). Make it app-wide with `app.insert_default_skin(skin)` (see
/// [`DefaultSkinAppExt`](crate::DefaultSkinAppExt)), or put it on one bar to restyle that bar
/// only. A look without a paint falls back to the [`WidgetTheme`].
///
/// ```ignore
/// app.insert_default_skin(
///     ProgressBarSkin::default()
///         .with_paint(WidgetLook::Normal, CellPaint::new(Color::srgb(0.2, 0.9, 0.3), Color::BLACK))
///         .with_track_paint(WidgetLook::Normal, CellPaint::new(Color::srgb(0.2, 0.2, 0.2), Color::BLACK))
///         .with_empty_glyph('░')
///         .with_padding(1)
///         .with_visible_minimum(true)
///         .with_motion(WidgetMotion::spring(3.0, 0.6)),
/// );
/// ```
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default)]
pub struct ProgressBarSkin {
    empty_glyph: char,
    padding: u32,
    visible_minimum: bool,
    #[reflect(default)]
    motion: Option<WidgetMotion>,
    paints: LookPaints,
    track_paints: LookPaints,
}

impl Default for ProgressBarSkin {
    fn default() -> Self {
        Self {
            empty_glyph: ' ',
            padding: 0,
            visible_minimum: false,
            motion: None,
            paints: LookPaints::default(),
            track_paints: LookPaints::default(),
        }
    }
}

impl ProgressBarSkin {
    /// This skin drawing each empty cell of the track with `glyph` (a space by default).
    #[must_use]
    pub const fn with_empty_glyph(mut self, glyph: char) -> Self {
        self.empty_glyph = glyph;
        self
    }

    /// This skin leaving `cells` cells of track around the fill on every side (none by default).
    #[must_use]
    pub const fn with_padding(mut self, cells: u32) -> Self {
        self.padding = cells;
        self
    }

    /// This skin showing at least one eighth for any progress above 0 (off by default), so a bar
    /// that has started never looks empty.
    #[must_use]
    pub const fn with_visible_minimum(mut self, visible_minimum: bool) -> Self {
        self.visible_minimum = visible_minimum;
        self
    }

    /// This skin gliding the fill with `motion` instead of the [`WidgetTheme`]'s motion.
    #[must_use]
    pub const fn with_motion(mut self, motion: WidgetMotion) -> Self {
        self.motion = Some(motion);
        self
    }

    /// This skin painting the fill in `look` with `paint`.
    #[must_use]
    pub fn with_paint(mut self, look: WidgetLook, paint: CellPaint) -> Self {
        self.paints = self.paints.with(look, paint);
        self
    }

    /// This skin painting the empty track in `look` with `paint`.
    #[must_use]
    pub fn with_track_paint(mut self, look: WidgetLook, paint: CellPaint) -> Self {
        self.track_paints = self.track_paints.with(look, paint);
        self
    }

    /// The glyph of an empty cell.
    #[must_use]
    pub const fn empty_glyph(&self) -> char {
        self.empty_glyph
    }

    /// The cells of track kept around the fill on every side.
    #[must_use]
    pub const fn padding(&self) -> u32 {
        self.padding
    }

    /// Whether a progress above 0 always shows at least one eighth.
    #[must_use]
    pub const fn visible_minimum(&self) -> bool {
        self.visible_minimum
    }

    /// The motion set on this skin, or `None` when the theme decides.
    #[must_use]
    pub const fn motion(&self) -> Option<WidgetMotion> {
        self.motion
    }

    /// The paints of the fill.
    #[must_use]
    pub const fn paints(&self) -> &LookPaints {
        &self.paints
    }

    /// The paints of the empty track.
    #[must_use]
    pub const fn track_paints(&self) -> &LookPaints {
        &self.track_paints
    }
}

/// The progress bar systems in `Update`, chained in this order: `add_fill_glides` (gives a new
/// bar its glide state) and `glide_fills` (moves the shown fill with the motion and updates
/// [`GridProgressBar::shown_progress`]). They run after [`WidgetLookSystems`]. The drawing runs
/// in `PostUpdate` inside [`CustomDrawSystems`](crate::CustomDrawSystems), after the panels are
/// sized. A system that sets the progress runs before this set to show the new value in the same
/// frame:
///
/// ```ignore
/// app.add_systems(Update, follow_the_loader.before(ProgressBarSystems));
/// ```
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ProgressBarSystems;

/// Where the shown fill is going and how fast. Not saved: after a load the fill starts at the
/// saved progress.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq)]
struct FillGlide {
    follower: MotionFollower,
    placed: bool,
}

impl FillGlide {
    /// Aims at `progress`. The first aim puts the fill there at once.
    fn aim(&mut self, progress: f32, motion: WidgetMotion) {
        if self.placed {
            self.follower.aim(progress, motion);
        } else {
            self.follower.snap_to(progress);
            self.placed = true;
        }
    }
}

/// The cells of a bar's fill inside its area: the whole blocks, and the one partial block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FillShape {
    full: Option<CellRectangle>,
    partial: Option<(CellRectangle, u32)>,
}

impl FillShape {
    /// The cells that `eighths` eighths fill in `area`, growing in `direction`. More eighths than
    /// the area holds are cut to the area.
    fn new(direction: ProgressDirection, area: CellRectangle, eighths: u32) -> Self {
        let length = if direction.is_horizontal() {
            area.width
        } else {
            area.height
        };
        let eighths = eighths.min(length.saturating_mul(8));
        let whole = eighths / 8;
        let partial_eighths = eighths % 8;
        let whole_signed = whole.cast_signed();
        let length_signed = length.cast_signed();
        // The first cell of a block: its offset along the bar from the area's start, for the whole
        // blocks and for the partial one.
        let (full_offset, partial_offset) = match direction {
            ProgressDirection::LeftToRight | ProgressDirection::TopToBottom => (0, whole_signed),
            ProgressDirection::RightToLeft | ProgressDirection::BottomToTop => (
                length_signed - whole_signed,
                length_signed - whole_signed - 1,
            ),
        };
        let block = |offset: i32, cells: u32| {
            if direction.is_horizontal() {
                CellRectangle::new(area.x + offset, area.y, cells, area.height)
            } else {
                CellRectangle::new(area.x, area.y + offset, area.width, cells)
            }
        };
        Self {
            full: (whole > 0).then(|| block(full_offset, whole)),
            partial: (partial_eighths > 0).then(|| (block(partial_offset, 1), partial_eighths)),
        }
    }
}

/// The skin of a progress bar, with one warning when there is none. A bar without a skin must not
/// stop the others.
fn skin_of<'a>(skins: &'a SkinQuery<ProgressBarSkin>, bar: Entity) -> Option<&'a ProgressBarSkin> {
    let skin = skins.get(bar);
    if skin.is_none() {
        warn_once!(
            "A GridProgressBar has no ProgressBarSkin and no DefaultSkin<ProgressBarSkin> \
             resource exists; insert one with \
             `app.insert_default_skin(ProgressBarSkin::default())`"
        );
    }
    skin
}

/// Gives every new bar its glide state.
fn add_fill_glides(
    bars: Query<Entity, (With<GridProgressBar>, Without<FillGlide>)>,
    mut commands: Commands,
) {
    for entity in &bars {
        commands.entity(entity).insert(FillGlide::default());
    }
}

/// Moves every shown fill toward its progress, over the skin's motion. Respects the virtual
/// clock, so pausing or slowing time slows the glide too.
fn glide_fills(
    time: Res<Time>,
    theme: Res<WidgetTheme>,
    skins: SkinQuery<ProgressBarSkin>,
    mut bars: Query<(Entity, &mut GridProgressBar, &mut FillGlide)>,
) {
    for (entity, mut bar, mut glide) in &mut bars {
        let Some(skin) = skin_of(&skins, entity) else {
            continue;
        };
        let motion = theme.motion_or(skin.motion());
        let mut next = *glide;
        next.aim(bar.progress, motion);
        next.follower.advance(time.delta_secs(), motion);
        if next != *glide {
            *glide = next;
        }
        // Bits, so a fill that has stopped writes nothing and a custom drawer sees no change.
        if bar.shown.to_bits() != next.follower.value().to_bits() {
            bar.shown = next.follower.value();
        }
    }
}

/// What the drawing reads from a bar, and its grid.
type ProgressDrawData = (
    Entity,
    Ref<'static, GridProgressBar>,
    Option<Ref<'static, Panel>>,
    Has<WidgetDisabled>,
    Has<RedrawRequested>,
    GridWriter,
);

/// Draws every bar that changed: the track, the whole blocks, and the partial block.
fn draw_progress_bars(
    skins: SkinQuery<ProgressBarSkin>,
    theme: Res<WidgetTheme>,
    mut bars: Query<ProgressDrawData, Without<CustomDrawn>>,
    still_bars: Query<(), With<GridProgressBar>>,
    mut drawn: Local<HashMap<Entity, (UVec2, bool)>>,
) {
    drawn.retain(|entity, _| still_bars.contains(*entity));
    for (entity, bar, panel, disabled, redraw_requested, mut grid) in &mut bars {
        let size = UVec2::new(grid.width(), grid.height());
        // The panel has not sized the layer yet; nothing written now would stay.
        if size.x == 0 || size.y == 0 {
            continue;
        }
        let changed = drawn.get(&entity) != Some(&(size, disabled))
            || redraw_requested
            || bar.is_changed()
            || panel.as_ref().is_some_and(DetectChanges::is_changed)
            || skins.is_changed(entity)
            || theme.is_changed();
        if !changed {
            continue;
        }
        drawn.insert(entity, (size, disabled));
        let Some(skin) = skin_of(&skins, entity) else {
            continue;
        };
        let look = if disabled {
            WidgetLook::Disabled
        } else {
            WidgetLook::Normal
        };
        let fill_paint = skin.paints().resolve(look, &theme);
        let track_paint = skin.track_paints().resolve(look, &theme);
        let whole = CellRectangle::new(0, 0, size.x, size.y);
        let area = panel
            .as_deref()
            .map_or(whole, |panel| panel.content_area(whole));
        grid.fill_rectangle(area, skin.empty_glyph(), track_paint);
        let inner = area.inset(skin.padding());
        if inner.is_empty() {
            continue;
        }
        let length = if bar.direction().is_horizontal() {
            inner.width
        } else {
            inner.height
        };
        let eighths = bar.filled_eighths(length, skin.visible_minimum());
        let shape = FillShape::new(bar.direction(), inner, eighths);
        if let Some(whole_blocks) = shape.full {
            grid.fill_rectangle(whole_blocks, FULL_BLOCK, fill_paint);
        }
        if let Some((cell, partial_eighths)) = shape.partial
            && let Some(glyph) = bar.direction().glyph(partial_eighths)
        {
            // The part of the glyph that is not the fill shows the track's background.
            let paint = fill_paint
                .foreground_color()
                .map_or(track_paint, |color| track_paint.with_foreground(color));
            grid.fill_rectangle(cell, glyph, paint);
        }
    }
}

pub(super) fn add_progress_bar_support(app: &mut App) {
    app.insert_default_skin(ProgressBarSkin::default())
        .register_type::<GridProgressBar>()
        .register_type::<ProgressDirection>()
        .register_type::<ProgressBarSkin>()
        .register_type::<DefaultSkin<ProgressBarSkin>>()
        .register_saved_component::<GridProgressBar>()
        .register_saved_component::<ProgressBarSkin>()
        .register_saved_resource::<DefaultSkin<ProgressBarSkin>>()
        .mark_custom_redraw_on::<GridProgressBar, ProgressBarSkin>()
        .configure_sets(Update, ProgressBarSystems.after(WidgetLookSystems))
        .add_systems(
            Update,
            (add_fill_glides, glide_fills)
                .chain()
                .in_set(ProgressBarSystems),
        )
        .add_systems(PostUpdate, draw_progress_bars.in_set(CustomDrawSystems));
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use asciibevy::prelude::HeadlessTerminalPlugin;
    use bevy::time::TimeUpdateStrategy;

    use super::*;
    use crate::{focus::add_focus_support, looks::add_looks_support};

    const ALL_DIRECTIONS: [ProgressDirection; 4] = [
        ProgressDirection::LeftToRight,
        ProgressDirection::RightToLeft,
        ProgressDirection::BottomToTop,
        ProgressDirection::TopToBottom,
    ];

    fn progress_app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, HeadlessTerminalPlugin));
        add_focus_support(&mut app);
        add_looks_support(&mut app);
        add_progress_bar_support(&mut app);
        app.update();
        app
    }

    fn instant_skin() -> ProgressBarSkin {
        ProgressBarSkin::default().with_motion(WidgetMotion::Instant)
    }

    /// The glyphs of the grid of `bar`, row by row.
    fn rows_of(app: &App, bar: Entity, width: i32, height: i32) -> Vec<String> {
        let grid = app
            .world()
            .get::<TerminalGrid>(bar)
            .expect("the bar has a grid");
        (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| grid.get(IVec2::new(x, y)).map_or('?', |cell| cell.glyph()))
                    .collect()
            })
            .collect()
    }

    fn spawn_bar(
        app: &mut App,
        bar: GridProgressBar,
        skin: ProgressBarSkin,
        width: u32,
        height: u32,
    ) -> Entity {
        app.world_mut()
            .spawn((
                bar,
                skin,
                TerminalGrid::from(GridCanvas::new(width, height, Cell::default())),
            ))
            .id()
    }

    fn set_progress(app: &mut App, bar: Entity, progress: f32) {
        app.world_mut()
            .get_mut::<GridProgressBar>(bar)
            .expect("the bar exists")
            .set_progress(progress);
    }

    #[test]
    fn a_value_is_clamped_and_nan_counts_as_zero() {
        for (given, expected) in [
            (0.4, 0.4),
            (-3.0, 0.0),
            (7.0, 1.0),
            (f32::NAN, 0.0),
            (f32::INFINITY, 1.0),
            (f32::NEG_INFINITY, 0.0),
            (-0.0, 0.0),
        ] {
            let bar = GridProgressBar::horizontal(given);
            assert_eq!(bar.progress().to_bits(), f32::to_bits(expected), "{given}");
            assert_eq!(bar.shown_progress().to_bits(), f32::to_bits(expected));
        }
    }

    #[test]
    fn the_setters_report_changes_and_write_nothing_when_unchanged() {
        let mut bar = GridProgressBar::vertical(0.5);
        assert_eq!(bar.direction(), ProgressDirection::BottomToTop);
        assert!(!bar.set_progress(0.5));
        assert!(bar.set_progress(0.75));
        assert!(!bar.set_progress(0.75));
        assert!(bar.set_progress(f32::NAN));
        assert!(!bar.set_progress(-1.0));
        assert!(bar.set_direction(ProgressDirection::TopToBottom));
        assert!(!bar.set_direction(ProgressDirection::TopToBottom));
        let flipped =
            GridProgressBar::horizontal(1.0).with_direction(ProgressDirection::RightToLeft);
        assert_eq!(flipped.direction(), ProgressDirection::RightToLeft);
        assert!(flipped.direction().is_horizontal());
        assert!(!ProgressDirection::TopToBottom.is_horizontal());
    }

    #[test]
    fn the_glyphs_follow_the_unicode_names_in_size_order() {
        let expected = [
            (
                ProgressDirection::BottomToTop,
                "\u{2581}\u{2582}\u{2583}\u{2584}\u{2585}\u{2586}\u{2587}",
            ),
            (
                ProgressDirection::LeftToRight,
                "\u{258F}\u{258E}\u{258D}\u{258C}\u{258B}\u{258A}\u{2589}",
            ),
            (
                ProgressDirection::TopToBottom,
                "\u{2594}\u{1FB82}\u{1FB83}\u{2580}\u{1FB84}\u{1FB85}\u{1FB86}",
            ),
            (
                ProgressDirection::RightToLeft,
                "\u{2595}\u{1FB87}\u{1FB88}\u{2590}\u{1FB89}\u{1FB8A}\u{1FB8B}",
            ),
        ];
        for (direction, glyphs) in expected {
            let found: String = (1..=7)
                .filter_map(|eighths| direction.glyph(eighths))
                .collect();
            assert_eq!(found, glyphs, "{direction:?}");
            assert_eq!(direction.glyph(8), Some('\u{2588}'));
            assert_eq!(direction.glyph(0), None);
            assert_eq!(direction.glyph(9), None);
        }
    }

    #[test]
    fn the_rounding_table_is_the_nearest_eighth_with_halves_rounding_up() {
        // (progress, cells, filled eighths)
        for (progress, cells, eighths) in [
            (0.0, 10, 0),
            (1.0, 10, 80),
            (0.5, 10, 40),
            (0.0124, 10, 1),
            (0.004, 10, 0),
            (0.0625, 1, 1),
            (0.0624, 1, 0),
            (0.9999, 10, 80),
            (0.4375, 4, 14),
            (0.3, 0, 0),
        ] {
            assert_eq!(eighths_for(progress, cells, false), eighths, "{progress}");
        }
    }

    #[test]
    fn a_visible_minimum_shows_one_eighth_for_any_value_above_zero() {
        assert_eq!(eighths_for(0.004, 10, true), 1);
        assert_eq!(eighths_for(0.0, 10, true), 0);
        assert_eq!(eighths_for(0.5, 10, true), 40);
        assert_eq!(eighths_for(0.3, 0, true), 0);
        let bar = GridProgressBar::horizontal(0.001);
        assert_eq!(bar.filled_eighths(10, false), 0);
        assert_eq!(bar.filled_eighths(10, true), 1);
    }

    #[test]
    fn the_fill_shape_of_each_direction_starts_at_its_own_end() {
        // 43 eighths in 10 cells: 5 whole blocks and a partial block of 3 eighths.
        let wide = CellRectangle::new(2, 4, 10, 3);
        let tall = CellRectangle::new(2, 4, 3, 10);
        let shape = |direction, area| FillShape::new(direction, area, 43);
        assert_eq!(
            shape(ProgressDirection::LeftToRight, wide),
            FillShape {
                full: Some(CellRectangle::new(2, 4, 5, 3)),
                partial: Some((CellRectangle::new(7, 4, 1, 3), 3)),
            }
        );
        assert_eq!(
            shape(ProgressDirection::RightToLeft, wide),
            FillShape {
                full: Some(CellRectangle::new(7, 4, 5, 3)),
                partial: Some((CellRectangle::new(6, 4, 1, 3), 3)),
            }
        );
        assert_eq!(
            shape(ProgressDirection::TopToBottom, tall),
            FillShape {
                full: Some(CellRectangle::new(2, 4, 3, 5)),
                partial: Some((CellRectangle::new(2, 9, 3, 1), 3)),
            }
        );
        assert_eq!(
            shape(ProgressDirection::BottomToTop, tall),
            FillShape {
                full: Some(CellRectangle::new(2, 9, 3, 5)),
                partial: Some((CellRectangle::new(2, 8, 3, 1), 3)),
            }
        );
        for direction in ALL_DIRECTIONS {
            let area = if direction.is_horizontal() {
                wide
            } else {
                tall
            };
            let empty = FillShape::new(direction, area, 0);
            assert_eq!((empty.full, empty.partial), (None, None));
            let full = FillShape::new(direction, area, 80);
            assert!(full.full.is_some() && full.partial.is_none());
            let over = FillShape::new(direction, area, 500);
            assert_eq!(over, full);
        }
    }

    #[test]
    fn each_direction_draws_its_glyphs_in_the_grid() {
        let mut app = progress_app();
        // 0.54 of 10 cells is 43 eighths: five blocks and three eighths.
        let progress = 0.54;
        let left = spawn_bar(
            &mut app,
            GridProgressBar::horizontal(progress),
            instant_skin(),
            10,
            1,
        );
        let right = spawn_bar(
            &mut app,
            GridProgressBar::horizontal(progress).with_direction(ProgressDirection::RightToLeft),
            instant_skin(),
            10,
            1,
        );
        let up = spawn_bar(
            &mut app,
            GridProgressBar::vertical(progress),
            instant_skin(),
            1,
            10,
        );
        let down = spawn_bar(
            &mut app,
            GridProgressBar::vertical(progress).with_direction(ProgressDirection::TopToBottom),
            instant_skin(),
            1,
            10,
        );
        app.update();
        app.update();
        assert_eq!(rows_of(&app, left, 10, 1), ["█████\u{258D}    ".to_owned()]);
        assert_eq!(
            rows_of(&app, right, 10, 1),
            ["    \u{1FB88}█████".to_owned()]
        );
        let up_column: String = rows_of(&app, up, 1, 10).concat();
        assert_eq!(up_column, "    \u{2583}█████");
        let down_column: String = rows_of(&app, down, 1, 10).concat();
        assert_eq!(down_column, "█████\u{1FB83}    ");
    }

    #[test]
    fn padding_and_the_empty_glyph_shape_the_track() {
        let mut app = progress_app();
        let skin = instant_skin().with_padding(1).with_empty_glyph('.');
        let bar = spawn_bar(&mut app, GridProgressBar::horizontal(1.0), skin, 6, 3);
        app.update();
        app.update();
        assert_eq!(rows_of(&app, bar, 6, 3), ["......", ".████.", "......"]);
    }

    #[test]
    fn the_drawing_follows_a_new_value_and_stays_when_nothing_changes() {
        let mut app = progress_app();
        let bar = spawn_bar(
            &mut app,
            GridProgressBar::horizontal(0.0),
            instant_skin().with_visible_minimum(true),
            8,
            1,
        );
        app.update();
        app.update();
        assert_eq!(rows_of(&app, bar, 8, 1), ["        "]);
        set_progress(&mut app, bar, 0.001);
        app.update();
        assert_eq!(rows_of(&app, bar, 8, 1), ["\u{258F}       "]);
        set_progress(&mut app, bar, 1.0);
        app.update();
        assert_eq!(rows_of(&app, bar, 8, 1), ["████████"]);
    }

    #[test]
    fn the_fill_glides_and_a_new_target_goes_on_from_where_the_fill_is() {
        let mut app = progress_app();
        app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
            20,
        )));
        let skin =
            ProgressBarSkin::default().with_motion(WidgetMotion::eased(0.2, EaseFunction::Linear));
        let bar = spawn_bar(&mut app, GridProgressBar::horizontal(0.0), skin, 8, 1);
        for _ in 0..3 {
            app.update();
        }
        let shown = |app: &App| {
            app.world()
                .get::<GridProgressBar>(bar)
                .map_or(f32::NAN, GridProgressBar::shown_progress)
        };
        assert!(shown(&app).abs() < f32::EPSILON);
        set_progress(&mut app, bar, 1.0);
        app.update();
        app.update();
        let midway = shown(&app);
        assert!(midway > 0.0 && midway < 1.0, "{midway}");
        set_progress(&mut app, bar, 0.0);
        app.update();
        let turned = shown(&app);
        assert!(turned < midway && turned > 0.0, "{turned} {midway}");
        for _ in 0..20 {
            app.update();
        }
        assert!(shown(&app).abs() < f32::EPSILON);
    }

    #[test]
    fn a_skin_motion_overrides_the_theme_motion() {
        let theme = WidgetTheme::default();
        let plain = ProgressBarSkin::default();
        assert_eq!(plain.motion(), None);
        assert_eq!(theme.motion_or(plain.motion()), theme.motion);
        let own = ProgressBarSkin::default().with_motion(WidgetMotion::spring(3.0, 0.6));
        assert_eq!(
            theme.motion_or(own.motion()),
            WidgetMotion::spring(3.0, 0.6)
        );
    }

    #[test]
    fn a_spring_glide_settles_on_the_value() {
        let mut app = progress_app();
        app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
            16,
        )));
        let skin = ProgressBarSkin::default().with_motion(WidgetMotion::spring(4.0, 0.5));
        let bar = spawn_bar(&mut app, GridProgressBar::horizontal(0.0), skin, 8, 1);
        for _ in 0..3 {
            app.update();
        }
        set_progress(&mut app, bar, 0.5);
        for _ in 0..300 {
            app.update();
        }
        let shown = app
            .world()
            .get::<GridProgressBar>(bar)
            .map_or(f32::NAN, GridProgressBar::shown_progress);
        assert!((shown - 0.5).abs() < 1e-3, "{shown}");
    }

    #[test]
    fn the_skin_has_builders_and_getters() {
        let skin = ProgressBarSkin::default()
            .with_empty_glyph('░')
            .with_padding(2)
            .with_visible_minimum(true)
            .with_motion(WidgetMotion::Instant)
            .with_paint(WidgetLook::Normal, CellPaint::foreground(Color::WHITE))
            .with_track_paint(WidgetLook::Disabled, CellPaint::foreground(Color::BLACK));
        assert_eq!((skin.empty_glyph(), skin.padding()), ('░', 2));
        assert!(skin.visible_minimum());
        assert_eq!(skin.motion(), Some(WidgetMotion::Instant));
        assert!(skin.paints().own_paint(WidgetLook::Normal).is_some());
        assert!(
            skin.track_paints()
                .own_paint(WidgetLook::Disabled)
                .is_some()
        );
        let plain = ProgressBarSkin::default();
        assert_eq!((plain.empty_glyph(), plain.padding()), (' ', 0));
        assert!(!plain.visible_minimum());
    }
}
