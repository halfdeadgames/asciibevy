//! A slider: a labeled track with a handle that the keys and the pointer move.

use std::{collections::HashMap, ops::RangeInclusive};

use asciibevy::{CellPressed, prelude::*};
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
    label::GridLabel,
    looks::{PointerHeld, ValueChanged, WidgetLook, WidgetLookSystems, WidgetTheme},
    motion::{MotionFollower, WidgetMotion},
    parts::{PartOf, Parts},
    row_layout::labeled_row,
    save_support::{SaveStateAppExt, rebuilt_child},
    skin::{
        CustomDrawAppExt, CustomDrawSystems, CustomDrawn, DefaultSkin, DefaultSkinAppExt,
        LookPaints, RedrawRequested, SkinQuery,
    },
};

/// How many steps Page Up and Page Down move.
const PAGE_STEPS: f32 = 10.0;
/// The share of the range that an arrow key moves when the slider has no step.
const DEFAULT_KEY_FRACTION: f32 = 0.01;

/// A slider with a label, a track, a handle, and a readout of its value. Push it with a `Panel`
/// as its own layer, so a click hits only its cells. Choose an app-wide look with
/// `app.insert_default_skin(SliderSkin::default())` (see [`SliderSkin`]).
///
/// The value stays inside the range and on the step. Left and Right move one step, Page Up and Page
/// Down ten steps, Home and End jump to the ends, while the slider has the focus (see
/// [`Focus`]). With no step a key moves 1% of the range. A press or a drag on the track moves the
/// handle to the pointer, and the handle slides smoothly between cells. A move by the keys or a
/// setter glides the handle with the skin's [`WidgetMotion`] (else the [`WidgetTheme`]'s); a drag
/// keeps it exactly under the pointer.
///
/// Snap points are magnetic: the handle follows the pointer freely, but within
/// [`SliderSkin::snap_pull`] cells of a snap point it snaps onto it. The arrow keys and Page keys
/// stop at snap points, and the next press goes on from there. The skin draws a mark on the track
/// at each snap point.
///
/// [`ValueChanged<f32>`] is sent to the slider for every change the user makes, including each
/// change during a drag. [`set_value`](Self::set_value) and the other setters send nothing.
///
/// ```ignore
/// let slider = commands
///     .entity(terminal)
///     .push_layer((
///         GridSlider::new("Pitch", 0.0..=200.0, 120.0)
///             .with_step(1.0)
///             .with_snap_points([0.0, 100.0]),
///         Panel::new(CellRectangle::new(2, 4, 40, 1)),
///     ));
/// commands.entity(slider).observe(|changed: On<ValueChanged<f32>>| {
///     // `changed.value` is the new pitch.
/// });
/// ```
///
/// # Pointers
///
/// A drag follows the main pointer (the lowest touch, else the mouse), not necessarily the pointer
/// that pressed the slider: the engine offers no position for a given pointer. With two fingers
/// down, the lowest touch moves the handle.
///
/// # Parts
///
/// The label is a [`GridLabel`](crate::GridLabel) layer with [`PartOf`] pointing at the slider,
/// spawned below the slider's layer in the same stack (the slider must be a layer of a stack). The
/// handle is a `GridGlyph` child of the slider. Savestates keep the slider and its label part,
/// and rebuild the handle. To draw the slider yourself, add [`CustomDrawn`] and read the getters
/// (draw the glide from [`glided_fraction`](Self::glided_fraction), not from the value);
/// the keys, the pointer, and the events keep working.
#[derive(Component, Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(Component, Default)]
#[require(Focusable)]
pub struct GridSlider {
    label: String,
    minimum: f32,
    maximum: f32,
    value: f32,
    #[reflect(default)]
    step: Option<f32>,
    #[reflect(default)]
    snap_points: Vec<f32>,
    #[reflect(default)]
    label_width: Option<u32>,
    #[reflect(default)]
    readout_decimals: Option<u8>,
    #[reflect(default)]
    dragging: bool,
    // Where the handle is on screen, as a fraction of the track. Not saved: a load puts the
    // handle on the value.
    #[reflect(ignore)]
    glided_fraction: f32,
}

impl GridSlider {
    /// A slider labeled `label` over `range`, starting at `value` (clamped into the range). A
    /// range given backwards is turned around, and a bound that is not finite counts as 0.
    ///
    /// ```ignore
    /// GridSlider::new("Volume", 0.0..=1.0, 0.5)
    /// ```
    #[must_use]
    pub fn new(label: impl Into<String>, range: RangeInclusive<f32>, value: f32) -> Self {
        let first = finite_or_zero(*range.start());
        let second = finite_or_zero(*range.end());
        let (minimum, maximum) = if first <= second {
            (first, second)
        } else {
            (second, first)
        };
        let mut slider = Self {
            label: label.into(),
            minimum,
            maximum,
            value: minimum,
            ..Self::default()
        };
        slider.value = slider.quantized(value);
        slider.glided_fraction = slider.fraction();
        slider
    }

    /// Where the handle is on screen, as a fraction of the track from 0 to 1 (it overshoots a
    /// little with a spring motion). It follows the value with the skin's motion and the pointer
    /// exactly during a drag, so a [`CustomDrawn`] slider draws the glide from it. Read-only; the
    /// library keeps it up to date, and its change also marks the slider for a redraw.
    #[must_use]
    pub const fn glided_fraction(&self) -> f32 {
        self.glided_fraction
    }

    /// This slider moving in steps of `step`, counted from the start of the range. A step that is
    /// zero, negative, or not finite means no step. The value moves onto the step.
    ///
    /// ```ignore
    /// GridSlider::new("Pitch", 0.0..=200.0, 120.0).with_step(1.0)
    /// ```
    #[must_use]
    pub fn with_step(mut self, step: f32) -> Self {
        self.step = (step.is_finite() && step > 0.0).then_some(step);
        self.value = self.quantized(self.value);
        self
    }

    /// This slider with magnetic snap points at `points` (values; the ones that are not finite are
    /// dropped). See the type docs for how they pull.
    ///
    /// ```ignore
    /// GridSlider::new("Pitch", 0.0..=200.0, 120.0).with_snap_points([0.0, 100.0])
    /// ```
    #[must_use]
    pub fn with_snap_points(mut self, points: impl IntoIterator<Item = f32>) -> Self {
        self.set_snap_points(points);
        self
    }

    /// This slider giving its label `cells` columns, instead of the skin's label width or half the
    /// row. See [`labeled_row`].
    #[must_use]
    pub const fn with_label_width(mut self, cells: u32) -> Self {
        self.label_width = Some(cells);
        self
    }

    /// This slider showing `decimals` decimal places in its readout, instead of the places that
    /// its step needs (none for a step of 1, two for 0.01, and one when there is no step).
    #[must_use]
    pub const fn with_readout_decimals(mut self, decimals: u8) -> Self {
        self.readout_decimals = Some(decimals);
        self
    }

    /// The value, always inside the range.
    #[must_use]
    pub const fn value(&self) -> f32 {
        self.value
    }

    /// Replaces the value: clamped into the range and put on the step (snap points do not pull).
    /// Sends no [`ValueChanged`]. To reset the value and tell the observers too, trigger the event
    /// yourself:
    ///
    /// ```ignore
    /// slider.set_value(120.0);
    /// commands.trigger(ValueChanged { widget: entity, value: slider.value() });
    /// ```
    ///
    /// Returns whether the stored value changed. Calling it through `Mut<GridSlider>` marks the
    /// component changed even when nothing changed; to sync every frame without that, use
    /// [`SetIfChanged`](crate::SetIfChanged):
    ///
    /// ```ignore
    /// slider.set_if_changed(|slider| slider.set_value(level));
    /// ```
    pub fn set_value(&mut self, value: f32) -> bool {
        let wanted = self.quantized(value);
        if wanted.to_bits() == self.value.to_bits() {
            return false;
        }
        self.value = wanted;
        true
    }

    /// Replaces the label text. The label part follows. Sends nothing. Returns whether the text
    /// changed (see [`SetIfChanged`](crate::SetIfChanged) to call it every frame without marking
    /// the slider changed).
    ///
    /// ```ignore
    /// slider.set_label("Pitch (Hz)");
    /// ```
    pub fn set_label(&mut self, label: impl Into<String>) -> bool {
        let label = label.into();
        if label == self.label {
            return false;
        }
        self.label = label;
        true
    }

    /// Replaces the step (`None` or a step that is zero, negative, or not finite means no step),
    /// and puts the value on the new step silently. Sends nothing. Returns whether the step or the
    /// value changed.
    ///
    /// ```ignore
    /// slider.set_step(Some(0.5));
    /// ```
    pub fn set_step(&mut self, step: Option<f32>) -> bool {
        let wanted = step.filter(|step| step.is_finite() && *step > 0.0);
        let before = (self.step, self.value.to_bits());
        self.step = wanted;
        self.value = self.quantized(self.value);
        before != (self.step, self.value.to_bits())
    }

    /// Replaces the label width (`None` lets the skin decide). Sends nothing. Returns whether it
    /// changed.
    ///
    /// ```ignore
    /// slider.set_label_width(Some(12));
    /// ```
    pub fn set_label_width(&mut self, cells: Option<u32>) -> bool {
        if cells == self.label_width {
            return false;
        }
        self.label_width = cells;
        true
    }

    /// Replaces the readout decimal places (`None` lets the step decide). Sends nothing. Returns
    /// whether it changed.
    ///
    /// ```ignore
    /// slider.set_readout_decimals(Some(2));
    /// ```
    pub fn set_readout_decimals(&mut self, decimals: Option<u8>) -> bool {
        if decimals == self.readout_decimals {
            return false;
        }
        self.readout_decimals = decimals;
        true
    }

    /// The range of the value.
    #[must_use]
    pub fn range(&self) -> RangeInclusive<f32> {
        self.minimum..=self.maximum
    }

    /// Replaces the range, with the same rules as [`new`](Self::new), and clamps the value into
    /// it. Sends no [`ValueChanged`]. Returns whether the range or the value changed.
    pub fn set_range(&mut self, range: RangeInclusive<f32>) -> bool {
        let first = finite_or_zero(*range.start());
        let second = finite_or_zero(*range.end());
        let before = (
            self.minimum.to_bits(),
            self.maximum.to_bits(),
            self.value.to_bits(),
        );
        self.minimum = first.min(second);
        self.maximum = first.max(second);
        self.value = self.quantized(self.value);
        before
            != (
                self.minimum.to_bits(),
                self.maximum.to_bits(),
                self.value.to_bits(),
            )
    }

    /// The step, or `None` for a slider that moves freely.
    #[must_use]
    pub const fn step(&self) -> Option<f32> {
        self.step
    }

    /// The snap points, smallest first.
    #[must_use]
    pub fn snap_points(&self) -> &[f32] {
        &self.snap_points
    }

    /// Replaces the snap points. Sends nothing. Returns whether they changed.
    pub fn set_snap_points(&mut self, points: impl IntoIterator<Item = f32>) -> bool {
        let mut wanted: Vec<f32> = points
            .into_iter()
            .filter(|point| point.is_finite())
            .collect();
        wanted.sort_by(f32::total_cmp);
        wanted.dedup();
        if wanted == self.snap_points {
            return false;
        }
        self.snap_points = wanted;
        true
    }

    /// The label text.
    #[must_use]
    pub fn label(&self) -> &str {
        &self.label
    }

    /// The label width set on this slider, or `None` when the skin decides. The width in force is
    /// this one, else [`SliderSkin::label_width`], else half the row. It counts one column for
    /// each character; wide (CJK) labels are not measured yet.
    #[must_use]
    pub const fn label_width(&self) -> Option<u32> {
        self.label_width
    }

    /// The decimal places set for the readout, or `None` when the step decides.
    #[must_use]
    pub const fn readout_decimals(&self) -> Option<u8> {
        self.readout_decimals
    }

    /// Whether a pointer is dragging the handle right now.
    #[must_use]
    pub const fn is_dragging(&self) -> bool {
        self.dragging
    }

    /// The text of the readout: the value with the places the step needs. It formats a new string
    /// on each call, so read it when you need it, not every frame for every slider.
    #[must_use]
    pub fn readout(&self) -> String {
        // Adding zero turns a negative zero into a plain zero, which prints without a sign.
        format!("{:.*}", self.decimals(), self.value + 0.0)
    }

    fn decimals(&self) -> usize {
        if let Some(decimals) = self.readout_decimals {
            return usize::from(decimals);
        }
        self.step.map_or(1, decimals_of)
    }

    /// The value clamped into the range and put on the step.
    fn quantized(&self, value: f32) -> f32 {
        let clamped = if value.is_finite() {
            value.clamp(self.minimum, self.maximum)
        } else {
            self.minimum
        };
        match self.step {
            Some(step) if (self.maximum - self.minimum).is_finite() => {
                let steps = ((clamped - self.minimum) / step).round();
                (self.minimum + steps * step).clamp(self.minimum, self.maximum)
            }
            // A range wider than f32: the offset from the minimum would overflow, so use f64.
            Some(step) => {
                let minimum = f64::from(self.minimum);
                let offset = f64::from(clamped) - minimum;
                let steps = (offset / f64::from(step)).round();
                let snapped = (minimum + steps * f64::from(step)) as f32;
                if snapped.is_nan() {
                    clamped
                } else {
                    snapped.clamp(self.minimum, self.maximum)
                }
            }
            None => clamped,
        }
    }

    /// How far one key press moves the value.
    fn key_step(&self) -> f32 {
        self.step.unwrap_or_else(|| {
            let range = self.maximum - self.minimum;
            if range.is_finite() {
                range * DEFAULT_KEY_FRACTION
            } else {
                // A range wider than f32: scale the ends, not the span.
                self.maximum * DEFAULT_KEY_FRACTION - self.minimum * DEFAULT_KEY_FRACTION
            }
        })
    }

    /// The value after `steps` key steps (negative for down), stopping at the first snap point on
    /// the way.
    fn moved_by(&self, steps: f32) -> f32 {
        let target = self.quantized(self.value + steps * self.key_step());
        // In f64, so a range wider than f32 still has a finite tolerance.
        let tolerance = (f64::from(self.maximum) - f64::from(self.minimum)) * 1e-6;
        let value = f64::from(self.value);
        if target > self.value {
            self.snap_points
                .iter()
                .copied()
                .find(|point| f64::from(*point) > value + tolerance && *point < target)
                .unwrap_or(target)
        } else {
            self.snap_points
                .iter()
                .copied()
                .rev()
                .find(|point| f64::from(*point) < value - tolerance && *point > target)
                .unwrap_or(target)
        }
    }

    /// The value for a pointer at `fraction` (0 to 1) of the track: on the step, then pulled onto
    /// a snap point within `pull` cells on a track of `track_cells` cells.
    fn value_at(&self, fraction: f32, track_cells: u32, pull: f32) -> f32 {
        let range = self.maximum - self.minimum;
        let fraction = fraction.clamp(0.0, 1.0);
        let unquantized = if range.is_finite() {
            self.minimum + fraction * range
        } else {
            // A range wider than f32: blend the ends instead of going through the span.
            self.minimum * (1.0 - fraction) + self.maximum * fraction
        };
        let value = self.quantized(unquantized);
        let span_cells = track_cells.saturating_sub(1) as f32;
        if range <= 0.0 || span_cells <= 0.0 {
            return value;
        }
        // In f64, so a range wider than f32 does not make every snap point look close.
        let cells_per_unit =
            f64::from(span_cells) / (f64::from(self.maximum) - f64::from(self.minimum));
        self.snap_points
            .iter()
            .copied()
            .filter(|point| {
                (f64::from(*point) - f64::from(value)).abs() * cells_per_unit <= f64::from(pull)
            })
            .min_by(|first, second| (first - value).abs().total_cmp(&(second - value).abs()))
            .map_or(value, |point| point.clamp(self.minimum, self.maximum))
    }

    /// Where the value sits on the track, from 0 to 1.
    fn fraction(&self) -> f32 {
        let range = self.maximum - self.minimum;
        if range <= 0.0 {
            return 0.0;
        }
        if !range.is_finite() {
            // The range is wider than f32 can hold: halving both ends keeps every step finite.
            let half_range = self.maximum * 0.5 - self.minimum * 0.5;
            let half_offset = self.value * 0.5 - self.minimum * 0.5;
            let fraction = half_offset / half_range;
            return if fraction.is_finite() {
                fraction.clamp(0.0, 1.0)
            } else {
                0.0
            };
        }
        ((self.value - self.minimum) / range).clamp(0.0, 1.0)
    }

    /// Whether giving the slider `value` would change it.
    fn would_change(&self, value: f32) -> bool {
        self.value.total_cmp(&value).is_ne()
    }
}

fn finite_or_zero(value: f32) -> f32 {
    if value.is_finite() { value } else { 0.0 }
}

/// How many decimal places show a multiple of `step` exactly (up to six).
fn decimals_of(step: f32) -> usize {
    let mut scaled = step.abs();
    for decimals in 0..6 {
        if (scaled - scaled.round()).abs() < 1e-4 {
            return decimals;
        }
        scaled *= 10.0;
    }
    6
}

/// How sliders look: the glyphs of the track, the filled track, the handle, and the snap marks,
/// the pull distance of snap points, the layout numbers, and a paint for each look. Make it
/// app-wide with `app.insert_default_skin(skin)` (see
/// [`DefaultSkinAppExt`](crate::DefaultSkinAppExt)), or put it on one slider to restyle that slider
/// only. A look without a paint falls back to the [`WidgetTheme`].
///
/// ```ignore
/// app.insert_default_skin(
///     SliderSkin::default()
///         .with_handle('♦')
///         .with_snap_mark('|')
///         .with_snap_pull(1.5)
///         .with_handle_paint(WidgetLook::Focused, CellPaint::foreground(Color::srgb(1.0, 0.8, 0.2))),
/// );
/// ```
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default)]
pub struct SliderSkin {
    track: char,
    filled_track: char,
    handle: char,
    snap_mark: char,
    snap_pull: f32,
    #[reflect(default)]
    label_width: Option<u32>,
    readout_width: u32,
    #[reflect(default)]
    motion: Option<WidgetMotion>,
    paints: LookPaints,
    handle_paints: LookPaints,
}

impl Default for SliderSkin {
    fn default() -> Self {
        Self {
            track: '─',
            filled_track: '━',
            handle: '●',
            snap_mark: '┴',
            snap_pull: 0.75,
            label_width: None,
            readout_width: 6,
            motion: None,
            paints: LookPaints::default(),
            handle_paints: LookPaints::default(),
        }
    }
}

impl SliderSkin {
    /// This skin drawing the empty part of the track with `glyph`.
    #[must_use]
    pub const fn with_track(mut self, glyph: char) -> Self {
        self.track = glyph;
        self
    }

    /// This skin drawing the track up to the handle with `glyph`.
    #[must_use]
    pub const fn with_filled_track(mut self, glyph: char) -> Self {
        self.filled_track = glyph;
        self
    }

    /// This skin drawing the handle with `glyph`.
    #[must_use]
    pub const fn with_handle(mut self, glyph: char) -> Self {
        self.handle = glyph;
        self
    }

    /// This skin marking each snap point on the track with `glyph`.
    #[must_use]
    pub const fn with_snap_mark(mut self, glyph: char) -> Self {
        self.snap_mark = glyph;
        self
    }

    /// This skin pulling the handle onto a snap point within `cells` cells (0.75 by default).
    #[must_use]
    pub const fn with_snap_pull(mut self, cells: f32) -> Self {
        self.snap_pull = cells;
        self
    }

    /// This skin giving the label of a slider `cells` columns, instead of half the row. A width set
    /// on the slider itself wins over this one, and this one wins over half the row.
    #[must_use]
    pub const fn with_label_width(mut self, cells: u32) -> Self {
        self.label_width = Some(cells);
        self
    }

    /// This skin giving the readout `cells` columns (6 by default).
    #[must_use]
    pub const fn with_readout_width(mut self, cells: u32) -> Self {
        self.readout_width = cells;
        self
    }

    /// This skin gliding the handle with `motion` when the keys or a setter change the value,
    /// instead of the [`WidgetTheme`]'s motion. A drag or a click on the track never glides.
    ///
    /// ```ignore
    /// SliderSkin::default().with_motion(WidgetMotion::spring(3.0, 0.6))
    /// ```
    #[must_use]
    pub const fn with_motion(mut self, motion: WidgetMotion) -> Self {
        self.motion = Some(motion);
        self
    }

    /// This skin painting the track and the readout in `look` with `paint`.
    #[must_use]
    pub fn with_paint(mut self, look: WidgetLook, paint: CellPaint) -> Self {
        self.paints = self.paints.with(look, paint);
        self
    }

    /// This skin painting the handle in `look` with `paint` (only its foreground shows).
    #[must_use]
    pub fn with_handle_paint(mut self, look: WidgetLook, paint: CellPaint) -> Self {
        self.handle_paints = self.handle_paints.with(look, paint);
        self
    }

    /// The glyph of the empty track.
    #[must_use]
    pub const fn track(&self) -> char {
        self.track
    }

    /// The glyph of the track up to the handle.
    #[must_use]
    pub const fn filled_track(&self) -> char {
        self.filled_track
    }

    /// The glyph of the handle.
    #[must_use]
    pub const fn handle(&self) -> char {
        self.handle
    }

    /// The glyph of a snap mark.
    #[must_use]
    pub const fn snap_mark(&self) -> char {
        self.snap_mark
    }

    /// The pull distance of snap points, in cells.
    #[must_use]
    pub const fn snap_pull(&self) -> f32 {
        self.snap_pull
    }

    /// The label width in columns, or `None` for half the row.
    #[must_use]
    pub const fn label_width(&self) -> Option<u32> {
        self.label_width
    }

    /// The readout width in columns.
    #[must_use]
    pub const fn readout_width(&self) -> u32 {
        self.readout_width
    }

    /// The motion set on this skin, or `None` when the [`WidgetTheme`] decides.
    #[must_use]
    pub const fn motion(&self) -> Option<WidgetMotion> {
        self.motion
    }

    /// The paints of the track and the readout.
    #[must_use]
    pub const fn paints(&self) -> &LookPaints {
        &self.paints
    }

    /// The paints of the handle.
    #[must_use]
    pub const fn handle_paints(&self) -> &LookPaints {
        &self.handle_paints
    }
}

/// The slider systems in `Update`: building the parts, the keys, and the pointer. They run after
/// [`WidgetLookSystems`]. The drawing runs in `PostUpdate` inside
/// [`CustomDrawSystems`](crate::CustomDrawSystems), after the panels are sized.
///
/// ```ignore
/// app.add_systems(Update, show_pitch.after(SliderSystems));
/// ```
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SliderSystems;

/// The cells of a slider's layer, in the layer's own cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SliderLayout {
    track_start: i32,
    track_cells: u32,
    row: i32,
    control: CellRectangle,
    readout: CellRectangle,
    label: CellRectangle,
}

impl SliderLayout {
    fn new(area: CellRectangle, label_width: Option<u32>, readout_width: u32) -> Self {
        let row = labeled_row(area, label_width);
        let control = row.control;
        let readout_cells = readout_width.min(control.width / 2);
        let gap = u32::from(control.width > readout_cells + 1);
        let track_cells = control.width.saturating_sub(readout_cells + gap);
        let readout_start = control.x + control.width.saturating_sub(readout_cells).cast_signed();
        Self {
            track_start: control.x,
            track_cells,
            row: control.y + (control.height / 2).cast_signed(),
            control,
            readout: CellRectangle::new(readout_start, control.y, readout_cells, control.height),
            label: row.label,
        }
    }

    /// The position of the handle at `fraction` of the track, in cells (the center of the first
    /// track cell is `track_start`).
    fn handle_position(&self, fraction: f32) -> f32 {
        self.track_start as f32 + fraction * self.track_cells.saturating_sub(1) as f32
    }
}

fn layout_of(
    slider: &GridSlider,
    skin: &SliderSkin,
    whole: CellRectangle,
    panel: Option<&Panel>,
) -> SliderLayout {
    let area = panel.map_or(whole, |panel| panel.content_area(whole));
    SliderLayout::new(
        area,
        slider.label_width().or(skin.label_width()),
        skin.readout_width(),
    )
}

/// The skin of a slider, with one warning when there is none. A slider without a skin must not
/// stop the others.
fn skin_of<'a>(skins: &'a SkinQuery<SliderSkin>, slider: Entity) -> Option<&'a SliderSkin> {
    let skin = skins.get(slider);
    if skin.is_none() {
        warn_once!(
            "A GridSlider has no SliderSkin and no DefaultSkin<SliderSkin> resource exists; \
             insert one with `app.insert_default_skin(SliderSkin::default())`"
        );
    }
    skin
}

/// The value under a pointer at `point` (pixels from the layer's corner), or `None` when the cell
/// size is not known or the slider has no track.
fn value_under_pointer(
    slider: &GridSlider,
    skin: &SliderSkin,
    layer: (&TerminalGrid, Option<&Panel>, Vec2),
    point: Vec2,
) -> Option<f32> {
    let (grid, panel, cell_size) = layer;
    if cell_size.x <= 0.0 {
        return None;
    }
    let layout = layout_of(slider, skin, grid.area(), panel);
    if layout.track_cells == 0 {
        return None;
    }
    let position = point.x / cell_size.x - 0.5;
    let span = layout.track_cells.saturating_sub(1) as f32;
    let fraction = if span > 0.0 {
        (position - layout.track_start as f32) / span
    } else {
        0.0
    };
    Some(slider.value_at(fraction, layout.track_cells, skin.snap_pull()))
}

/// Everything a pointer needs to move a slider.
type SliderPointerData = (
    Entity,
    &'static mut GridSlider,
    &'static TerminalGrid,
    &'static GridCellSize,
    Option<&'static Panel>,
);

/// A press on a slider moves the handle to the pointer and starts a drag.
fn begin_slider_drag(
    press: On<CellPressed>,
    pointer: GridPointer,
    skins: SkinQuery<SliderSkin>,
    mut sliders: Query<SliderPointerData, Without<WidgetDisabled>>,
    mut commands: Commands,
) {
    if press.button != PointerButton::Primary {
        return;
    }
    // Most layers are not sliders.
    let Ok((entity, mut slider, grid, cell_size, panel)) = sliders.get_mut(press.layer) else {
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
    let Some(value) = value_under_pointer(&slider, skin, (grid, panel, cell_size), point) else {
        return;
    };
    if !slider.is_dragging() {
        slider.dragging = true;
    }
    if slider.would_change(value) {
        slider.value = value;
        commands.trigger(ValueChanged {
            widget: entity,
            value,
        });
    }
}

/// Spawns the label part and the handle of every new slider. A slider that a savestate brought
/// back already has its label part, and gets only its handle again. A slider that is not yet a
/// layer of a stack (no `ChildOf`) is tried again each frame, so adding the parent later works.
fn spawn_slider_parts(
    skins: SkinQuery<SliderSkin>,
    sliders: Query<SliderBuildData, Without<HandleSpawned>>,
    labels: Query<(), With<GridLabel>>,
    mut commands: Commands,
) {
    for (entity, slider, panel, parent, parts) in &sliders {
        let Some(skin) = skin_of(&skins, entity) else {
            continue;
        };
        // Only a real label part counts: a caller's own part is not the label.
        let has_label = parts.is_some_and(|parts| parts.iter().any(|part| labels.contains(part)));
        let stack = match (has_label, parent) {
            (true, _) => None,
            (false, Some(parent)) => Some(parent.parent()),
            (false, None) => {
                warn_once!(
                    "A GridSlider is not a layer of a stack, so its label is not drawn; push it \
                     with `commands.entity(terminal).push_layer((GridSlider::new(..), \
                     Panel::new(..)))`"
                );
                continue;
            }
        };
        commands.entity(entity).insert((
            HandleSpawned,
            HandleMotion(MotionFollower::new(slider.fraction())),
        ));
        commands.spawn((
            SliderHandle,
            GridGlyph::new(skin.handle(), Color::WHITE),
            GridCell::default(),
            ChildOf(entity),
            rebuilt_child(),
        ));
        if let Some(stack) = stack {
            let rectangle = labeled_row(
                panel.rectangle(),
                slider.label_width().or(skin.label_width()),
            )
            .label;
            commands.entity(stack).insert_layer(
                LayerPosition::Below(entity),
                (
                    GridLabel::new(slider.label()),
                    Panel::new(rectangle),
                    PartOf(entity),
                ),
            );
        }
    }
}

/// What the part builder reads from a new slider.
type SliderBuildData = (
    Entity,
    &'static GridSlider,
    &'static Panel,
    Option<&'static ChildOf>,
    Option<&'static Parts>,
);

/// Marks a slider whose handle has been spawned. Not saved: a load drops the handle and the
/// slider builds it again.
#[derive(Component)]
struct HandleSpawned;

/// Where the handle is on screen, as a fraction of the track. It follows the value with the
/// motion; a drag keeps it exactly on the value. Not saved: a load starts it at the value.
#[derive(Component)]
struct HandleMotion(MotionFollower);

/// Marks the handle glyph of a slider (a child of the slider's layer).
#[derive(Component)]
struct SliderHandle;

/// What the label sync reads from a slider.
type SliderLabelData = (
    Ref<'static, GridSlider>,
    Option<&'static Panel>,
    &'static Parts,
    Has<WidgetDisabled>,
    Option<&'static Visibility>,
);

/// What the label sync changes on a label part.
type LabelPartData = (
    &'static mut GridLabel,
    &'static mut Panel,
    Has<WidgetDisabled>,
    Option<&'static mut Visibility>,
);

/// Keeps the label part in step with its slider: text, rectangle, disabled state, and visibility.
fn sync_label_parts(
    skins: SkinQuery<SliderSkin>,
    sliders: Query<(Entity, SliderLabelData), With<GridSlider>>,
    mut labels: Query<LabelPartData, Without<GridSlider>>,
    mut commands: Commands,
) {
    for (entity, (slider, panel, parts, disabled, visibility)) in &sliders {
        let (Some(panel), Some(skin)) = (panel, skins.get(entity)) else {
            // Without a panel or a skin there is nothing to follow; the builder warns about a
            // missing skin.
            continue;
        };
        let rectangle = labeled_row(
            panel.rectangle(),
            slider.label_width().or(skin.label_width()),
        )
        .label;
        for part in parts.iter() {
            let Ok((mut label, mut label_panel, label_disabled, label_visibility)) =
                labels.get_mut(part)
            else {
                // A part that is not a label (a caller's own) is none of the slider's business.
                continue;
            };
            if label.text() != slider.label() {
                label.set_text(slider.label());
            }
            if label_panel.rectangle() != rectangle {
                label_panel.set_rectangle(rectangle);
            }
            if label_disabled != disabled {
                if disabled {
                    commands.entity(part).insert(WidgetDisabled);
                } else {
                    commands.entity(part).try_remove::<WidgetDisabled>();
                }
            }
            if let (Some(mut label_visibility), Some(visibility)) = (label_visibility, visibility)
                && *label_visibility != *visibility
            {
                *label_visibility = *visibility;
            }
        }
    }
}

/// The keys of a focused slider.
fn read_slider_keys(
    mut keys: MessageReader<KeyboardInput>,
    focus: Res<Focus>,
    mut sliders: Query<&mut GridSlider, Without<WidgetDisabled>>,
    mut commands: Commands,
) {
    // Most of the time the focus is on something else, or nothing.
    let Some(widget) = focus.current() else {
        return;
    };
    let Ok(mut slider) = sliders.get_mut(widget) else {
        return;
    };
    for key in keys.read() {
        if key.state != ButtonState::Pressed {
            continue;
        }
        let target = match key.logical_key {
            Key::ArrowLeft => slider.moved_by(-1.0),
            Key::ArrowRight => slider.moved_by(1.0),
            Key::PageDown => slider.moved_by(-PAGE_STEPS),
            Key::PageUp => slider.moved_by(PAGE_STEPS),
            Key::Home => slider.minimum,
            Key::End => slider.maximum,
            _ => continue,
        };
        if slider.would_change(target) {
            slider.value = target;
            commands.trigger(ValueChanged {
                widget,
                value: target,
            });
        }
    }
}

/// A slider whose pointer is down follows the pointer.
fn drag_sliders(
    pointer: GridPointer,
    skins: SkinQuery<SliderSkin>,
    mut sliders: Query<SliderPointerData, (With<PointerHeld>, Without<WidgetDisabled>)>,
    mut commands: Commands,
) {
    // No pointer: a touch lifted, which ends the drag next.
    let Some(viewport_point) = pointer.main_pointer_position() else {
        return;
    };
    for (entity, mut slider, grid, cell_size, panel) in &mut sliders {
        let (Some(cell_size), Some(skin)) = (cell_size.get(), skin_of(&skins, entity)) else {
            continue;
        };
        // The pointer can be off the layer's plane for a frame.
        let Some(point) = pointer.layer_point(entity, viewport_point) else {
            continue;
        };
        let Some(value) =
            value_under_pointer(&slider, skin, (grid, panel, cell_size.as_vec2()), point)
        else {
            continue;
        };
        if slider.would_change(value) {
            slider.value = value;
            commands.trigger(ValueChanged {
                widget: entity,
                value,
            });
        }
    }
}

/// A slider whose pointer came up stops dragging.
fn finish_drags(mut sliders: Query<&mut GridSlider, Without<PointerHeld>>) {
    for mut slider in &mut sliders {
        if slider.is_dragging() {
            slider.dragging = false;
        }
    }
}

/// Moves each handle toward its slider's value with the motion, and keeps
/// [`GridSlider::glided_fraction`] on it. While a pointer holds the slider the handle stays
/// exactly on the value; this runs before `finish_drags`, so the frame a drag ends still snaps.
/// Respects the virtual clock through `Res<Time>`.
fn glide_slider_handles(
    time: Res<Time>,
    theme: Res<WidgetTheme>,
    skins: SkinQuery<SliderSkin>,
    mut sliders: Query<(Entity, &mut GridSlider, &mut HandleMotion)>,
) {
    for (entity, mut slider, mut handle) in &mut sliders {
        let mut next = handle.0;
        if slider.is_dragging() {
            next.snap_to(slider.fraction());
        } else {
            let motion = theme.motion_or(skins.get(entity).and_then(SliderSkin::motion));
            next.aim(slider.fraction(), motion);
            next.advance(time.delta_secs(), motion);
        }
        if next != handle.0 {
            handle.0 = next;
        }
        // Bits, so a handle at rest writes nothing and the slider is not redrawn for nothing.
        if slider.glided_fraction.to_bits() != next.value().to_bits() {
            slider.glided_fraction = next.value();
        }
    }
}

/// What the drawing reads from a slider, and its grid.
type SliderDrawData = (
    Entity,
    Ref<'static, GridSlider>,
    Ref<'static, WidgetLook>,
    Option<Ref<'static, Panel>>,
    Has<RedrawRequested>,
    GridWriter,
);

/// Makes the cells of `rectangle` see-through, so the label layer below shows.
fn make_transparent(target: &mut impl DrawTarget, rectangle: CellRectangle) {
    for row in 0..rectangle.height.cast_signed() {
        for column in 0..rectangle.width.cast_signed() {
            target.set(
                IVec2::new(rectangle.x + column, rectangle.y + row),
                Cell::TRANSPARENT,
            );
        }
    }
}

/// Draws the track, the snap marks, and the readout of every slider that changed.
fn draw_sliders(
    skins: SkinQuery<SliderSkin>,
    theme: Res<WidgetTheme>,
    mut sliders: Query<SliderDrawData, Without<CustomDrawn>>,
    still_sliders: Query<(), With<GridSlider>>,
    mut drawn_sizes: Local<HashMap<Entity, UVec2>>,
) {
    drawn_sizes.retain(|entity, _| still_sliders.contains(*entity));
    for (entity, slider, look, panel, redraw_requested, mut grid) in &mut sliders {
        let size = UVec2::new(grid.width(), grid.height());
        // The panel has not sized the layer yet; nothing written now would stay.
        if size.x == 0 || size.y == 0 {
            continue;
        }
        let changed = drawn_sizes.get(&entity) != Some(&size)
            || redraw_requested
            || slider.is_changed()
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
        let layout = layout_of(&slider, skin, whole, panel.as_deref());
        make_transparent(&mut grid, layout.label);
        grid.fill_rectangle(layout.control, ' ', paint);
        let filled_until = layout.handle_position(slider.glided_fraction());
        for column in 0..layout.track_cells.cast_signed() {
            let glyph = if ((layout.track_start + column) as f32) <= filled_until {
                skin.filled_track()
            } else {
                skin.track()
            };
            let cell = CellRectangle::new(layout.track_start + column, layout.row, 1, 1);
            grid.fill_rectangle(cell, glyph, paint);
        }
        let range = slider.range();
        let span = *range.end() - *range.start();
        for point in slider.snap_points() {
            if span <= 0.0 || *point < *range.start() || *point > *range.end() {
                continue;
            }
            let position = layout.handle_position((*point - *range.start()) / span);
            let cell = CellRectangle::new(position.round() as i32, layout.row, 1, 1);
            grid.fill_rectangle(cell, skin.snap_mark(), paint);
        }
        let text = slider.readout();
        let readout_row = CellRectangle::new(layout.readout.x, layout.row, layout.readout.width, 1);
        let padded = format!("{text:>width$}", width = layout.readout.width as usize);
        grid.write_row(readout_row, 0, &padded, paint);
    }
}

/// What the handle placement reads from a slider.
type SliderHandleData = (
    &'static GridSlider,
    &'static HandleMotion,
    &'static WidgetLook,
    &'static TerminalGrid,
    &'static GridCellSize,
    Option<&'static Panel>,
);

/// What the placement changes on a handle glyph.
type HandleData = (
    &'static ChildOf,
    &'static mut GridGlyph,
    &'static mut GridCell,
    &'static mut Visibility,
);

/// Moves every handle to where its slider's value is, by whole cells plus a pixel offset. Writes
/// only what differs, so a slider at rest changes nothing.
fn place_slider_handles(
    skins: SkinQuery<SliderSkin>,
    theme: Res<WidgetTheme>,
    sliders: Query<SliderHandleData, Without<CustomDrawn>>,
    mut handles: Query<HandleData, With<SliderHandle>>,
) {
    for (parent, mut glyph, mut cell, mut visibility) in &mut handles {
        let Ok((slider, handle_motion, look, grid, cell_size, panel)) =
            sliders.get(parent.parent())
        else {
            // A custom-drawn slider draws its own handle; the glyph stays where it is.
            continue;
        };
        let (Some(cell_size), Some(skin)) = (cell_size.get(), skin_of(&skins, parent.parent()))
        else {
            continue;
        };
        let layout = layout_of(slider, skin, grid.area(), panel);
        let wanted_visibility = if layout.track_cells == 0 {
            Visibility::Hidden
        } else {
            Visibility::Inherited
        };
        if *visibility != wanted_visibility {
            *visibility = wanted_visibility;
        }
        let color = skin
            .handle_paints()
            .resolve(*look, &theme)
            .foreground_color()
            .unwrap_or(Color::WHITE);
        if glyph.character() != skin.handle() {
            glyph.set_character(skin.handle());
        }
        if glyph.foreground() != color {
            glyph.set_foreground(color);
        }
        let position = layout.handle_position(handle_motion.0.value());
        let whole_cell = position.floor();
        let wanted = GridCell::at(IVec2::new(whole_cell as i32, layout.row))
            .with_pixel_offset(Vec2::new((position - whole_cell) * cell_size.x as f32, 0.0));
        if *cell != wanted {
            *cell = wanted;
        }
    }
}

pub(super) fn add_slider_support(app: &mut App) {
    app.insert_default_skin(SliderSkin::default())
        .register_type::<GridSlider>()
        .register_type::<SliderSkin>()
        .register_type::<DefaultSkin<SliderSkin>>()
        .register_saved_component::<GridSlider>()
        .register_saved_component::<SliderSkin>()
        .register_saved_resource::<DefaultSkin<SliderSkin>>()
        .mark_custom_redraw_on::<GridSlider, SliderSkin>()
        .add_observer(begin_slider_drag)
        .configure_sets(Update, SliderSystems.after(WidgetLookSystems))
        .add_systems(
            Update,
            (
                spawn_slider_parts,
                sync_label_parts,
                read_slider_keys,
                drag_sliders,
                glide_slider_handles,
                finish_drags,
            )
                .chain()
                .in_set(SliderSystems),
        )
        .add_systems(
            PostUpdate,
            (draw_sliders, place_slider_handles).in_set(CustomDrawSystems),
        );
}

#[cfg(test)]
mod tests {
    use asciibevy::prelude::HeadlessTerminalPlugin;

    use super::*;
    use crate::{
        focus::{Focusable, add_focus_support},
        looks::add_looks_support,
    };

    fn pitch() -> GridSlider {
        GridSlider::new("Pitch", 0.0..=200.0, 120.0)
            .with_step(1.0)
            .with_snap_points([100.0, 0.0])
    }

    #[test]
    fn a_range_wider_than_f32_still_gives_a_finite_moving_fraction() {
        let mut slider = GridSlider::new("A", -f32::MAX..=f32::MAX, 0.0);
        let middle = slider.fraction();
        assert!((middle - 0.5).abs() < 1e-3, "fraction {middle}");
        slider.set_value(f32::MAX / 2.0);
        let higher = slider.fraction();
        assert!(higher.is_finite() && higher > middle, "fraction {higher}");
        let picked = slider.value_at(0.75, 20, 0.0);
        assert!(picked.is_finite() && picked > 0.0, "value {picked}");
    }

    #[test]
    fn on_a_range_wider_than_f32_a_far_snap_point_does_not_pull() {
        let slider = GridSlider::new("A", -f32::MAX..=f32::MAX, 0.0).with_snap_points([f32::MAX]);
        let picked = slider.value_at(0.5, 20, 1.5);
        assert!(picked.abs() < 1.0, "value {picked}");
    }

    #[test]
    fn on_a_range_wider_than_f32_an_arrow_stops_at_a_snap_point() {
        let slider = GridSlider::new("A", -f32::MAX..=f32::MAX, 0.0).with_snap_points([1.0e36]);
        let moved = slider.moved_by(1.0);
        assert!((moved - 1.0e36).abs() < 1.0e30, "value {moved}");
    }

    #[test]
    fn on_a_range_wider_than_f32_a_value_above_the_middle_does_not_jump_to_the_maximum() {
        let slider = GridSlider::new("A", -f32::MAX..=f32::MAX, 1.0e30).with_step(1.0e30);
        assert!(slider.value() > 0.0, "value {}", slider.value());
        assert!(slider.value() < 1.0e31, "value {}", slider.value());
    }

    #[test]
    fn the_value_is_clamped_and_put_on_the_step() {
        let mut slider = GridSlider::new("A", 0.0..=10.0, 99.0).with_step(0.5);
        assert!((slider.value() - 10.0).abs() < f32::EPSILON);
        slider.set_value(2.3);
        assert!((slider.value() - 2.5).abs() < f32::EPSILON);
        slider.set_value(f32::NAN);
        assert!(slider.value().abs() < f32::EPSILON);
    }

    #[test]
    fn a_backwards_range_is_turned_around() {
        let slider = GridSlider::new("A", 10.0..=0.0, 5.0);
        assert_eq!(slider.range(), 0.0..=10.0);
    }

    #[test]
    fn the_readout_decimals_follow_the_step() {
        assert_eq!(pitch().readout(), "120");
        let fine = GridSlider::new("A", 0.0..=1.0, 0.25).with_step(0.01);
        assert_eq!(fine.readout(), "0.25");
        let free = GridSlider::new("A", 0.0..=1.0, 0.5);
        assert_eq!(free.readout(), "0.5");
        assert_eq!(free.with_readout_decimals(3).readout(), "0.500");
    }

    #[test]
    fn the_keys_stop_at_snap_points_and_go_on_with_the_next_press() {
        let mut slider = pitch();
        slider.set_value(98.0);
        let stopped = slider.moved_by(10.0);
        assert!((stopped - 100.0).abs() < f32::EPSILON);
        slider.set_value(stopped);
        assert!((slider.moved_by(1.0) - 101.0).abs() < f32::EPSILON);
        assert!((slider.moved_by(-1.0) - 99.0).abs() < f32::EPSILON);
    }

    #[test]
    fn a_slider_without_a_step_moves_one_percent_of_the_range() {
        let slider = GridSlider::new("A", 0.0..=200.0, 0.0);
        assert!((slider.moved_by(1.0) - 2.0).abs() < 1e-4);
    }

    #[test]
    fn the_pointer_is_pulled_onto_a_snap_point_within_the_pull_distance() {
        let slider = pitch();
        // 20 track cells: 19 cells over 200 units, so about 10.5 units per cell.
        let near = slider.value_at(0.5 + 0.2 / 19.0, 20, 0.75);
        assert!((near - 100.0).abs() < f32::EPSILON);
        let far = slider.value_at(0.5 + 3.0 / 19.0, 20, 0.75);
        assert!((far - 100.0).abs() > 1.0);
    }

    #[test]
    fn the_layout_splits_label_track_and_readout() {
        let layout = SliderLayout::new(CellRectangle::new(0, 0, 40, 1), None, 6);
        assert_eq!(layout.label.width, 20);
        assert_eq!(layout.track_start, 20);
        assert_eq!(layout.track_cells, 13);
        assert_eq!(layout.readout, CellRectangle::new(34, 0, 6, 1));
    }

    #[derive(Resource, Default)]
    struct Changes(Vec<(Entity, f32)>);

    fn slider_app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, HeadlessTerminalPlugin));
        add_focus_support(&mut app);
        add_looks_support(&mut app);
        add_slider_support(&mut app);
        app.init_resource::<Changes>().add_observer(
            |changed: On<ValueChanged<f32>>, mut log: ResMut<Changes>| {
                log.0.push((changed.widget, changed.value));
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

    fn value_of(app: &App, slider: Entity) -> f32 {
        app.world()
            .get::<GridSlider>(slider)
            .map_or(f32::NAN, GridSlider::value)
    }

    #[test]
    fn keys_move_a_focused_slider_and_send_value_changed() {
        let mut app = slider_app();
        let slider = app.world_mut().spawn(pitch()).id();
        app.world_mut().resource_mut::<Focus>().set(slider);
        app.update();
        press_key(&mut app, Key::ArrowRight);
        assert!((value_of(&app, slider) - 121.0).abs() < f32::EPSILON);
        press_key(&mut app, Key::Home);
        assert!(value_of(&app, slider).abs() < f32::EPSILON);
        press_key(&mut app, Key::End);
        assert!((value_of(&app, slider) - 200.0).abs() < f32::EPSILON);
        assert_eq!(app.world().resource::<Changes>().0.len(), 3);
        // Already at the end: no change, no event.
        press_key(&mut app, Key::End);
        assert_eq!(app.world().resource::<Changes>().0.len(), 3);
    }

    #[test]
    fn page_keys_move_ten_steps() {
        let mut app = slider_app();
        let slider = app
            .world_mut()
            .spawn(GridSlider::new("A", 0.0..=200.0, 50.0).with_step(1.0))
            .id();
        app.world_mut().resource_mut::<Focus>().set(slider);
        app.update();
        press_key(&mut app, Key::PageUp);
        assert!((value_of(&app, slider) - 60.0).abs() < f32::EPSILON);
        press_key(&mut app, Key::PageDown);
        assert!((value_of(&app, slider) - 50.0).abs() < f32::EPSILON);
    }

    #[test]
    fn an_unfocused_or_disabled_slider_ignores_the_keys() {
        let mut app = slider_app();
        let unfocused = app.world_mut().spawn(pitch()).id();
        let disabled = app.world_mut().spawn((pitch(), WidgetDisabled)).id();
        press_key(&mut app, Key::ArrowRight);
        app.world_mut().resource_mut::<Focus>().set(disabled);
        app.update();
        press_key(&mut app, Key::ArrowRight);
        assert!((value_of(&app, unfocused) - 120.0).abs() < f32::EPSILON);
        assert!((value_of(&app, disabled) - 120.0).abs() < f32::EPSILON);
        assert!(app.world().resource::<Changes>().0.is_empty());
    }

    #[test]
    fn setters_send_nothing_and_a_slider_is_focusable() {
        let mut app = slider_app();
        let slider = app.world_mut().spawn(pitch()).id();
        if let Some(mut grid_slider) = app.world_mut().get_mut::<GridSlider>(slider) {
            grid_slider.set_value(50.0);
        }
        app.update();
        assert!(app.world().resource::<Changes>().0.is_empty());
        assert!(app.world().get::<Focusable>(slider).is_some());
    }

    #[test]
    fn the_silent_setters_change_the_getters() {
        let mut slider = GridSlider::new("A", 0.0..=10.0, 2.3);
        slider.set_step(Some(0.5));
        assert!((slider.value() - 2.5).abs() < f32::EPSILON);
        slider.set_step(Some(-1.0));
        assert_eq!(slider.step(), None);
        slider.set_label("B");
        slider.set_label_width(Some(7));
        slider.set_readout_decimals(Some(3));
        assert_eq!(slider.label(), "B");
        assert_eq!(slider.label_width(), Some(7));
        assert_eq!(slider.readout_decimals(), Some(3));
        slider.set_label_width(None);
        assert_eq!(slider.label_width(), None);
    }

    #[test]
    fn a_slider_that_gets_its_parent_later_still_gets_its_label() {
        let mut app = slider_app();
        let terminal = app
            .world_mut()
            .spawn(Terminal::new(UVec2::new(40, 5), GridFont::SAIKSISTT_8X16))
            .id();
        let slider = app
            .world_mut()
            .spawn((pitch(), Panel::new(CellRectangle::new(0, 0, 40, 1))))
            .id();
        app.update();
        app.update();
        assert!(app.world().get::<HandleSpawned>(slider).is_none());
        app.world_mut().entity_mut(slider).insert(ChildOf(terminal));
        app.update();
        app.update();
        assert!(app.world().get::<HandleSpawned>(slider).is_some());
        let mut part_ofs = app.world_mut().query::<&PartOf>();
        assert!(
            part_ofs
                .iter(app.world())
                .any(|part_of| part_of.compound() == slider)
        );
    }

    #[test]
    fn a_key_move_glides_the_handle_unless_the_skin_says_instant() {
        use std::time::Duration;

        use bevy::time::TimeUpdateStrategy;

        let mut app = slider_app();
        app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
            20,
        )));
        let terminal = app
            .world_mut()
            .spawn(Terminal::new(UVec2::new(40, 5), GridFont::SAIKSISTT_8X16))
            .id();
        let slider = app
            .world_mut()
            .spawn((
                pitch(),
                Panel::new(CellRectangle::new(0, 0, 40, 1)),
                ChildOf(terminal),
            ))
            .id();
        app.world_mut().resource_mut::<Focus>().set(slider);
        for _ in 0..3 {
            app.update();
        }
        let handle = |app: &App| {
            app.world()
                .get::<HandleMotion>(slider)
                .map_or(f32::NAN, |motion| motion.0.value())
        };
        let start = handle(&app);
        assert!((start - 0.6).abs() < 1e-4);
        press_key(&mut app, Key::End);
        let during = handle(&app);
        assert!(during > start && during < 1.0);
        // The fill of the track is drawn from the glided value, so it follows the handle.
        let glided = |app: &App| {
            app.world()
                .get::<GridSlider>(slider)
                .map_or(f32::NAN, GridSlider::glided_fraction)
        };
        assert!((glided(&app) - during).abs() < f32::EPSILON);
        for _ in 0..10 {
            app.update();
        }
        assert!((handle(&app) - 1.0).abs() < 1e-4);
        assert!((glided(&app) - 1.0).abs() < 1e-4);
        // The frame a drag ends, the last pointer move snaps instead of gliding.
        if let Some(mut held) = app.world_mut().get_mut::<GridSlider>(slider) {
            held.dragging = true;
        }
        press_key(&mut app, Key::Home);
        assert!(handle(&app).abs() < f32::EPSILON);
        assert!(glided(&app).abs() < f32::EPSILON);
        assert!(
            !app.world()
                .get::<GridSlider>(slider)
                .is_some_and(GridSlider::is_dragging)
        );
        app.world_mut()
            .entity_mut(slider)
            .insert(SliderSkin::default().with_motion(WidgetMotion::Instant));
        press_key(&mut app, Key::End);
        assert!((handle(&app) - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn a_skin_motion_overrides_the_theme_motion() {
        let theme = WidgetTheme::default();
        assert_eq!(SliderSkin::default().motion(), None);
        assert_eq!(
            theme.motion_or(SliderSkin::default().motion()),
            theme.motion
        );
        let own = SliderSkin::default().with_motion(WidgetMotion::Instant);
        assert_eq!(theme.motion_or(own.motion()), WidgetMotion::Instant);
    }

    #[test]
    fn a_slider_without_a_panel_builds_no_parts() {
        let mut app = slider_app();
        let slider = app.world_mut().spawn(pitch()).id();
        app.update();
        assert!(app.world().get::<HandleSpawned>(slider).is_none());
    }
}
