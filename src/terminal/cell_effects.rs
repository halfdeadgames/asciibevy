//! Animated effects over a shape of cells that change only colors and glyphs.
//!
//! A [`CellEffectZone`] is a child entity of a grid layer. It holds a [`ZoneShape`], an ordered list
//! of [`CellEffect`]s, and a start time, and it carries its own [`TweenClock`] (added
//! automatically) that a `FixedUpdate` system advances. Every frame, the cells in the shape are run
//! through the effects and drawn through the grid's GPU copy only: the grid's own cells are never
//! changed, so removing a zone needs no restoring by the game. The cells go back to their plain
//! values on the next frame.
//!
//! Each effect is a pure function of the cell's position, the seconds since the zone started, and a
//! per-cell hash (`cell_hash`). It works on a copy of the cell's foreground (the glyph color),
//! background (the color behind it), and glyph, and never moves a glyph out of its cell. Several
//! effects in one zone apply in order, and zones on one layer apply in entity order.
//!
//! A zone's coordinates are grid cells. With [`CellEffectZone::with_map_anchored`] they are map
//! cells instead whenever the layer has a [`MapView`], so the zone stays on the same map cells
//! while the view scrolls, and effects see map positions.
//!
//! [`CellEffectRegistry`] turns text such as `wave speed=2 length=8` into a [`CellEffect`].
//!
//! A single cell can run an effect without any zone: add the effect to the [`CellEffects`] store
//! and put the id it returns on the cell with [`Cell::with_effect`]. The effect then draws that
//! cell the same way a zone would, with the store's own clock for the seconds and the cell's grid
//! position for the position. Cells with effects are drawn after the zones of their layer, so a
//! cell's own effect lies on top of what the zones did to it.
//!
//! Every effect that changes colors has a `target`, a [`CellColorPart`] that says whether it
//! changes the glyph color, the background, or both.
//!
//! Save the zone and its clock (the plugin registers both) and the [`CellEffects`] store; the
//! effect values are recomputed from the clocks each frame.

use std::{
    collections::HashMap,
    f32::consts::TAU,
    fmt,
    hash::{DefaultHasher, Hasher},
};

use bevy::{
    asset::AssetEventSystems,
    ecs::{
        query::QueryData,
        reflect::{ReflectComponent, ReflectResource},
    },
    prelude::*,
};

use super::{
    TerminalSystems,
    cell_style::CellEffectId,
    color::{CellColorPart, PerceptualMix, oklch_in_srgb_gamut},
    draw::CellRectangle,
    font::GridFont,
    font_atlas::resize_grown_atlases,
    grid::{Cell, TerminalGrid},
    layers::{CellPatch, CellPatcher},
    line::DistanceMeasure,
    map_view::MapView,
    shape::{
        CellSet, CellSetTooLarge, CellShape, CenteredShape, FittedShape, ShapeFill,
        moved_rectangle, shape_cells_within,
    },
    tween::{TweenClock, TweenError},
};
use crate::save_support::SaveStateAppExt;

/// What one effect knows about one cell.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EffectContext {
    /// The cell's position: a grid cell, or a map cell for a map-anchored zone or for a cell effect
    /// on a layer with a [`MapView`] (so a scrolling map keeps each tile's effect phase).
    pub position: IVec2,
    /// Seconds since the zone started. Not negative in normal use.
    pub seconds: f32,
    /// A stable hash of the cell's position and the zone's hash seed, the same on every platform,
    /// for effects that need variety between cells.
    pub hash: u32,
}

/// A small, stable hash of a cell position and a seed, for variety between cells.
///
/// The same position and seed always give the same value on every platform, and neighboring
/// positions give unrelated values.
pub(crate) fn cell_hash(position: IVec2, seed: u32) -> u32 {
    let mut value = seed
        .wrapping_add(position.x.cast_unsigned().wrapping_mul(0x9E37_79B1))
        .wrapping_add(position.y.cast_unsigned().wrapping_mul(0x85EB_CA77));
    value ^= value >> 16;
    value = value.wrapping_mul(0x7FEB_352D);
    value ^= value >> 15;
    value = value.wrapping_mul(0x846C_A68B);
    value ^ (value >> 16)
}

/// Maps a [`cell_hash`] to a number from 0 (included) up to 1 (not included).
pub(crate) fn hash_to_unit(hash: u32) -> f32 {
    // The top 24 bits are exact in an f32.
    (hash >> 8) as f32 / 16_777_216.0
}

fn finite_or(value: f32, fallback: f32) -> f32 {
    if value.is_finite() { value } else { fallback }
}

/// A number from 0 at phase 0 up to 1 at phase 0.5 and back down, repeating every 1.
fn smooth_pulse(phase: f32) -> f32 {
    0.5 - 0.5 * (TAU * phase).cos()
}

/// Blends `color` toward `target`, `amount` of the way in Oklab. A zero, negative, or non-finite
/// amount returns `color` untouched.
fn mix_toward(color: Color, target: Color, amount: f32) -> Color {
    if amount.is_finite() && amount > 0.0 {
        color.mix_perceptual(&target, amount.min(1.0))
    } else {
        color
    }
}

/// `cell` with the colors `part` names blended toward `color`, `amount` of the way.
fn tint_cell(cell: Cell, part: CellColorPart, color: Color, amount: f32) -> Cell {
    part.recolor(cell, |existing| mix_toward(existing, color, amount))
}

/// How far along a wave moving in `direction_degrees` the cell is, in cycles: 0 is the start of a
/// cycle. `None` when `length` is not finite and above zero, which makes the effect do nothing.
fn traveling_phase(
    context: &EffectContext,
    speed: f32,
    length: f32,
    direction_degrees: f32,
) -> Option<f32> {
    if !(length.is_finite() && length > 0.0) {
        return None;
    }
    let direction = Vec2::from_angle(finite_or(direction_degrees, 0.0).to_radians());
    let distance = context.position.as_vec2().dot(direction);
    let traveled = finite_or(speed, 0.0) * finite_or(context.seconds, 0.0);
    // A tiny length or a huge travel overflows to infinity, which has no hue.
    let phase = (distance - traveled) / length;
    phase.is_finite().then_some(phase)
}

/// One animated change to a cell's colors or glyph.
///
/// Parameters that are not finite count as 0, and a length, period, spacing, or width that is not
/// above 0 makes the effect do nothing. Strengths and amounts are clamped to 0 through 1.
///
/// Every effect that changes colors has a `target` that names the colors it changes. In text, write
/// `target=foreground`, `target=background`, or `target=both`; text without it uses the default of
/// the effect, which is the colors the effect changed before it had a target.
///
/// More effects may be added later, so match on it with a wildcard arm.
#[derive(Reflect, Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum CellEffect {
    /// A band of `color` that sweeps across the cells and repeats. The usual target is both
    /// colors.
    Wave {
        /// Cells per second the bands travel along `direction_degrees`. Negative reverses.
        speed: f32,
        /// Cells from one band to the next.
        length: f32,
        /// The direction the bands move: 0 is right (x grows), 90 is down (y grows).
        direction_degrees: f32,
        /// The color the band blends toward.
        color: Color,
        /// How far the middle of a band blends toward `color`, 0 through 1.
        strength: f32,
        /// The colors of the cell that blend toward `color`.
        target: CellColorPart,
    },
    /// Every cell blends toward `color` and back together. The usual target is both colors.
    Pulse {
        /// Seconds for one full blend out and back.
        period_seconds: f32,
        /// The color the cells blend toward.
        color: Color,
        /// How far the peak blends toward `color`, 0 through 1.
        strength: f32,
        /// The colors of the cell that blend toward `color`.
        target: CellColorPart,
    },
    /// Each cell's `target` colors jump to `color` for part of every period, at a time that
    /// differs from cell to cell by its hash. The usual target is the background.
    Flash {
        /// Seconds from one flash to the next.
        period_seconds: f32,
        /// The part of the period that is lit, 0 through 1.
        duty: f32,
        /// How far the cells' start times scatter over the period: 0 flashes all together, 1
        /// spreads them over the whole period.
        spread: f32,
        /// The color while lit.
        color: Color,
        /// The colors of the cell that take `color` while lit.
        target: CellColorPart,
    },
    /// The glyph shows for the first half of every period and is hidden for the second half. A
    /// hidden cell shows a space in its background color; its background stays.
    ///
    /// The effect sets the glyph to a space, so an effect later in the same list that changes the
    /// glyph (`glyph_cycle`) makes the glyph reappear.
    Blink {
        /// Seconds from one blink to the next: shown for half of it, hidden for the other half.
        period_seconds: f32,
        /// How far the cells' blink times scatter over the period, like the `spread` of
        /// [`Flash`](Self::Flash): 0 blinks all cells together, 1 spreads them over the whole
        /// period. Use 0 for prompts and carets, and above 0 for twinkling.
        spread: f32,
    },
    /// Hues in a moving rainbow, painted over the colors `target` names. The usual target is the
    /// foreground (the glyph).
    Rainbow {
        /// Cells per second the colors travel along `direction_degrees`. Negative reverses.
        speed: f32,
        /// Cells for one trip around the hue circle.
        length: f32,
        /// The direction the colors move: 0 is right (x grows), 90 is down (y grows).
        direction_degrees: f32,
        /// Oklab lightness of the colors, 0 through 1.
        lightness: f32,
        /// Oklab chroma (how colorful) of the colors, about 0 through 0.4.
        chroma: f32,
        /// The colors of the cell that the rainbow paints over.
        target: CellColorPart,
    },
    /// The glyph steps through a list. An empty list changes nothing.
    GlyphCycle {
        /// The glyphs to show, in order.
        glyphs: Vec<char>,
        /// How many glyphs to step through every second. Negative runs the list backward.
        steps_per_second: f32,
        /// How far the cells' starting glyphs scatter over the list: 0 starts all on the first
        /// glyph, 1 spreads them over the whole list.
        spread: f32,
    },
    /// Rings that spread out from a center and repeat. The usual target is both colors.
    Ripple {
        /// The center, in the same cell coordinates as the zone.
        center: Vec2,
        /// Cells per second the rings travel outward. Negative draws them inward.
        speed: f32,
        /// Cells from one ring to the next.
        spacing: f32,
        /// Cells from the middle of a ring to where it fades out.
        width: f32,
        /// The color the rings blend toward.
        color: Color,
        /// How far the middle of a ring blends toward `color`, 0 through 1.
        strength: f32,
        /// The colors of the cell that blend toward `color`.
        target: CellColorPart,
    },
}

impl CellEffect {
    /// Cells flash to `color` on their background, each at its own moment. Period 1 second, duty
    /// 0.2, spread 1.0, target the background: the same as the text `flash period=1`.
    ///
    /// ```ignore
    /// // A highlighted key word.
    /// CellEffectZone::new(CellRectangle::new(8, 2, 5, 1), [CellEffect::flash(YELLOW)]);
    /// ```
    #[must_use]
    pub fn flash(color: impl Into<Color>) -> Self {
        Self::Flash {
            period_seconds: 1.0,
            duty: 0.2,
            spread: 1.0,
            color: color.into(),
            target: CellColorPart::Background,
        }
    }

    /// The glyphs show for half of every period and hide for the other half. The period is
    /// `period_seconds`, with spread 0 (every cell blinks together): the same as the text
    /// `blink period=...`. A hidden cell keeps its background. For a twinkle, build the variant
    /// with a spread, or write the text `blink period=2 spread=1`.
    ///
    /// ```ignore
    /// // A "press a key" prompt that blinks twice a second.
    /// CellEffectZone::new(prompt_cells, [CellEffect::blink(0.5)]);
    /// ```
    ///
    /// A zone restarts its blink, beginning with the glyphs shown, when its shape goes from empty
    /// to non-empty (a prompt that appears) and when you call
    /// [`CellEffectZone::restart`]. A blinking caret should be visible while the user types, so
    /// restart the zone on each key press:
    ///
    /// ```ignore
    /// caret_zone.restart();
    /// ```
    #[must_use]
    pub const fn blink(period_seconds: f32) -> Self {
        Self::Blink {
            period_seconds,
            spread: 0.0,
        }
    }

    /// Every cell blends toward `color` and back. Period 1 second, strength 1.0, target both
    /// colors: the same as the text `pulse period=1`.
    #[must_use]
    pub fn pulse(color: impl Into<Color>) -> Self {
        Self::Pulse {
            period_seconds: 1.0,
            color: color.into(),
            strength: 1.0,
            target: CellColorPart::ForegroundAndBackground,
        }
    }

    /// A band of `color` sweeping to the right. Speed 4 cells per second, length 8 cells,
    /// direction 0 degrees, strength 1.0, target both colors: the same as the text
    /// `wave speed=4 length=8`.
    #[must_use]
    pub fn wave(color: impl Into<Color>) -> Self {
        Self::Wave {
            speed: 4.0,
            length: 8.0,
            direction_degrees: 0.0,
            color: color.into(),
            strength: 1.0,
            target: CellColorPart::ForegroundAndBackground,
        }
    }

    /// A moving rainbow over the glyphs. Length 12 cells, speed 4 cells per second, direction 0
    /// degrees, lightness 0.8, chroma 0.15, target the foreground: the same as the text
    /// `rainbow length=12`.
    #[must_use]
    pub const fn rainbow() -> Self {
        Self::Rainbow {
            speed: 4.0,
            length: 12.0,
            direction_degrees: 0.0,
            lightness: 0.8,
            chroma: 0.15,
            target: CellColorPart::Foreground,
        }
    }

    /// The glyph steps through `glyphs`. 4 steps per second, spread 1.0: the same as the text
    /// `glyph_cycle glyphs=...`.
    #[must_use]
    pub fn glyph_cycle(glyphs: impl IntoIterator<Item = char>) -> Self {
        Self::GlyphCycle {
            glyphs: glyphs.into_iter().collect(),
            steps_per_second: 4.0,
            spread: 1.0,
        }
    }

    /// Rings of `color` spreading out from `center` (zone cell coordinates). Speed 6 cells per
    /// second, spacing 10 cells, width 2 cells, strength 1.0, target both colors: the same as the
    /// text `ripple center_x=... center_y=...`.
    ///
    /// ```ignore
    /// // A burst at the cell where a spell lands.
    /// let burst = CellEffect::ripple(Vec2::new(12.0, 7.0), ORANGE);
    /// CellEffectZone::new(CellRectangle::new(0, 0, 40, 20), [burst]).with_lifetime_seconds(1.5);
    /// ```
    #[must_use]
    pub fn ripple(center: Vec2, color: impl Into<Color>) -> Self {
        Self::Ripple {
            center,
            speed: 6.0,
            spacing: 10.0,
            width: 2.0,
            color: color.into(),
            strength: 1.0,
            target: CellColorPart::ForegroundAndBackground,
        }
    }

    /// The cell after this effect, for the cell and moment `context` describes.
    ///
    /// Pure: the same cell and context always give the same result.
    #[must_use]
    pub fn apply(&self, cell: Cell, context: EffectContext) -> Cell {
        match self {
            Self::Wave {
                speed,
                length,
                direction_degrees,
                color,
                strength,
                target,
            } => traveling_phase(&context, *speed, *length, *direction_degrees).map_or(
                cell,
                |phase| {
                    let amount = smooth_pulse(phase) * strength.clamp(0.0, 1.0);
                    tint_cell(cell, *target, *color, amount)
                },
            ),
            Self::Pulse {
                period_seconds,
                color,
                strength,
                target,
            } => {
                if !(period_seconds.is_finite() && *period_seconds > 0.0) {
                    return cell;
                }
                let phase = finite_or(context.seconds, 0.0) / period_seconds;
                let amount = smooth_pulse(phase) * strength.clamp(0.0, 1.0);
                tint_cell(cell, *target, *color, amount)
            }
            Self::Flash {
                period_seconds,
                duty,
                spread,
                color,
                target,
            } => apply_flash(
                cell,
                &context,
                (*period_seconds, *duty, *spread),
                (*color, *target),
            ),
            Self::Blink {
                period_seconds,
                spread,
            } => apply_blink(cell, &context, (*period_seconds, *spread)),
            Self::Rainbow {
                speed,
                length,
                direction_degrees,
                lightness,
                chroma,
                target,
            } => traveling_phase(&context, *speed, *length, *direction_degrees).map_or(
                cell,
                |phase| {
                    let hue_degrees = phase.rem_euclid(1.0) * 360.0;
                    let color = oklch_in_srgb_gamut(*lightness, *chroma, hue_degrees);
                    target.recolor(cell, |_| color)
                },
            ),
            Self::GlyphCycle {
                glyphs,
                steps_per_second,
                spread,
            } => apply_glyph_cycle(cell, &context, glyphs, (*steps_per_second, *spread)),
            Self::Ripple {
                center,
                speed,
                spacing,
                width,
                color,
                strength,
                target,
            } => {
                if !(spacing.is_finite() && *spacing > 0.0 && width.is_finite() && *width > 0.0) {
                    return cell;
                }
                let distance = context.position.as_vec2().distance(*center);
                let traveled = finite_or(*speed, 0.0) * finite_or(context.seconds, 0.0);
                let along = (distance - traveled).rem_euclid(*spacing);
                let from_ring = along.min(spacing - along);
                let amount = (1.0 - from_ring / width).clamp(0.0, 1.0) * strength.clamp(0.0, 1.0);
                tint_cell(cell, *target, *color, amount)
            }
        }
    }
}

/// `timing` is the period, the lit part of it, and the spread of start times. `lit` is the color
/// while lit and the colors it goes to.
fn apply_flash(
    cell: Cell,
    context: &EffectContext,
    timing: (f32, f32, f32),
    lit: (Color, CellColorPart),
) -> Cell {
    let (period_seconds, duty, spread) = timing;
    let (color, target) = lit;
    if !(period_seconds.is_finite() && period_seconds > 0.0) {
        return cell;
    }
    let offset = hash_to_unit(context.hash) * finite_or(spread, 0.0).clamp(0.0, 1.0);
    let phase = (finite_or(context.seconds, 0.0) / period_seconds + offset).rem_euclid(1.0);
    if phase < finite_or(duty, 0.0).clamp(0.0, 1.0) {
        target.recolor(cell, |_| color)
    } else {
        cell
    }
}

/// `timing` is the period and the spread of the cells' blink times.
fn apply_blink(cell: Cell, context: &EffectContext, timing: (f32, f32)) -> Cell {
    let (period_seconds, spread) = timing;
    if !(period_seconds.is_finite() && period_seconds > 0.0) {
        return cell;
    }
    let offset = hash_to_unit(context.hash) * finite_or(spread, 0.0).clamp(0.0, 1.0);
    let phase = (finite_or(context.seconds, 0.0) / period_seconds + offset).rem_euclid(1.0);
    if phase < 0.5 {
        cell
    } else {
        cell.with_glyph(' ').with_foreground(cell.background())
    }
}

/// `timing` is the steps per second and the spread of starting glyphs.
fn apply_glyph_cycle(
    cell: Cell,
    context: &EffectContext,
    glyphs: &[char],
    timing: (f32, f32),
) -> Cell {
    let (steps_per_second, spread) = timing;
    let Some(last_index) = glyphs.len().checked_sub(1) else {
        return cell;
    };
    let length = glyphs.len() as f32;
    let scatter = hash_to_unit(context.hash) * finite_or(spread, 0.0).clamp(0.0, 1.0) * length;
    let step = finite_or(steps_per_second, 0.0) * finite_or(context.seconds, 0.0) + scatter;
    // Rounding can land exactly on the length for a tiny negative step.
    let index = (step.floor().rem_euclid(length) as usize).min(last_index);
    cell.with_glyph(glyphs[index])
}

/// The effects that single cells run, and the clock they run on.
///
/// A [`Cell`] cannot hold an effect (it is a small `Copy` value), so it holds a [`CellEffectId`]
/// and the effect itself lives here. [`add`](Self::add) stores an effect and gives back its id; put
/// the id on a cell with [`Cell::with_effect`] or [`CellPaint::with_effect`](super::CellPaint). The
/// cell then draws with that effect, in any grid, with no zone.
///
/// ```ignore
/// fn setup(mut effects: ResMut<CellEffects>, mut grids: Query<GridWriter, With<MapGrid>>) {
///     let shimmer = effects.add(CellEffect::Pulse {
///         period_seconds: 2.0,
///         color: Color::WHITE,
///         strength: 0.5,
///         target: CellColorPart::Foreground,
///     });
///     let water = Cell::new('~', Color::BLUE, Color::BLACK).with_effect(shimmer);
///     for mut writer in &mut grids {
///         writer.set(IVec2::new(4, 2), water);
///     }
/// }
/// ```
///
/// Adding an effect that equals one already stored returns the id of the stored one, so adding
/// every frame does not grow the store. The store holds [`MAXIMUM_EFFECTS`](Self::MAXIMUM_EFFECTS)
/// effects. When it is full, `add` logs an error once and returns an inert id: a cell that carries
/// it draws normally. Effects are never removed.
///
/// Animate inside one effect, not by making a new effect every frame: an effect whose strength
/// changes every frame is a new effect each time, which fills the store, and after that every new
/// effect is the inert id. To take an effect off a cell, write the cell with
/// [`Cell::without_effect`] (or a paint with [`CellPaint::without_effect`](super::CellPaint)).
///
/// The store is saved with the game state, because the grids' cells name its effects. Ids that you
/// keep in your own data survive a savestate load only if that data is saved too.
///
/// Its clock advances in `FixedUpdate` and gives the seconds that every single-cell effect sees,
/// so they all run on one shared time. Pausing Bevy's virtual time already freezes both zones and
/// single cells; [`pause`](Self::pause), [`resume`](Self::resume), [`seek`](Self::seek), and
/// [`restart`](Self::restart) control only the single-cell effects.
#[derive(Resource, Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(Resource, Default)]
pub struct CellEffects {
    effects: Vec<CellEffect>,
    clock: TweenClock,
    #[reflect(default)]
    paused: bool,
    /// Not saved: the error about a full store is logged once per run.
    #[reflect(ignore)]
    full_reported: bool,
    /// Not saved: finds a stored effect without scanning, and is rebuilt when it falls behind.
    #[reflect(ignore)]
    index: EffectIndex,
}

/// A lookup from the hash of an effect to the positions in the store that may hold it. The effect
/// type has floats and colors, so it cannot implement `Hash`; its `Debug` text is hashed instead,
/// and a match is confirmed with `PartialEq`. Two effects that are equal but print differently
/// (`0.0` and `-0.0`) are stored twice, which only costs a slot.
#[derive(Clone, Debug, Default)]
struct EffectIndex {
    buckets: HashMap<u64, Vec<usize>>,
    /// How many of the store's effects are in `buckets`.
    indexed: usize,
}

impl PartialEq for EffectIndex {
    /// The index is a cache of the stored effects, so it never makes two stores differ.
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

/// Hashes what is written to it, so an effect's `Debug` text needs no string.
struct HashingWriter(DefaultHasher);

impl fmt::Write for HashingWriter {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.0.write(text.as_bytes());
        Ok(())
    }
}

/// The hash of an effect's `Debug` text, the same for effects that print the same.
fn effect_hash(effect: &CellEffect) -> u64 {
    let mut writer = HashingWriter(DefaultHasher::new());
    // Writing into the hasher cannot fail.
    fmt::Write::write_fmt(&mut writer, format_args!("{effect:?}")).ok();
    writer.0.finish()
}

impl CellEffects {
    /// How many effects the store holds: every id but the inert one.
    pub const MAXIMUM_EFFECTS: usize = CellEffectId::INERT.index();

    /// The position of an effect equal to `effect`, whose hash is `hash`, in an index that is in
    /// step with the store.
    fn stored_position(&self, hash: u64, effect: &CellEffect) -> Option<usize> {
        self.index.buckets.get(&hash).and_then(|positions| {
            positions
                .iter()
                .copied()
                .find(|&position| self.effects.get(position) == Some(effect))
        })
    }

    /// Whether an effect equal to `effect` is stored already, so that [`add`](Self::add) would
    /// not use a new slot. The markup parser uses it to count the new effects of one text.
    pub(super) fn is_stored(&mut self, effect: &CellEffect) -> bool {
        self.refresh_index();
        self.stored_position(effect_hash(effect), effect).is_some()
    }

    /// Brings the index in step with the stored effects: it indexes effects that were stored
    /// without it (a loaded store, say), by rebuilding the whole index whenever the stored length
    /// differs from what was indexed.
    ///
    /// Limit: a store replaced by one of the same length is not noticed. The stale index then
    /// misses a stored effect or finds a wrong position, but every hit is confirmed with
    /// `PartialEq`, so the cost is a duplicate slot, never a wrong id.
    fn refresh_index(&mut self) {
        if self.index.indexed == self.effects.len() {
            return;
        }
        self.index = EffectIndex::default();
        for (position, effect) in self.effects.iter().enumerate() {
            self.index
                .buckets
                .entry(effect_hash(effect))
                .or_default()
                .push(position);
        }
        self.index.indexed = self.effects.len();
    }

    /// Stores `effect` and returns its id, or returns the id of an equal effect that is already
    /// stored. Equal means [`PartialEq`], so an effect with a NaN number is never equal to
    /// another and is stored again each time.
    ///
    /// A full store logs an error once and returns an inert id, which draws nothing.
    pub fn add(&mut self, effect: CellEffect) -> CellEffectId {
        self.refresh_index();
        let hash = effect_hash(&effect);
        if let Some(index) = self.stored_position(hash, &effect) {
            return id_for_index(index);
        }
        if self.effects.len() >= Self::MAXIMUM_EFFECTS {
            if !self.full_reported {
                self.full_reported = true;
                error!(
                    "the cell effect store is full ({} effects); further new effects are ignored",
                    Self::MAXIMUM_EFFECTS
                );
            }
            return CellEffectId::INERT;
        }
        self.effects.push(effect);
        let position = self.effects.len() - 1;
        self.index.buckets.entry(hash).or_default().push(position);
        self.index.indexed = self.effects.len();
        id_for_index(position)
    }

    /// The effect stored under `id`, or `None` for the inert id or an id from another store.
    pub fn get(&self, id: CellEffectId) -> Option<&CellEffect> {
        self.effects.get(id.index())
    }

    /// The seconds the single-cell effects have run, which every one of them sees as its time.
    pub fn elapsed_seconds(&self) -> f32 {
        self.clock.elapsed_seconds()
    }

    /// Whether the clock of the single-cell effects stands still.
    pub const fn is_paused(&self) -> bool {
        self.paused
    }

    /// Stops the clock, so every single-cell effect holds its look.
    pub const fn pause(&mut self) {
        self.paused = true;
    }

    /// Starts the clock again from where it stopped.
    pub const fn resume(&mut self) {
        self.paused = false;
    }

    /// Jumps the clock to `seconds`, paused or not.
    ///
    /// # Errors
    /// Returns [`TweenError`] when `seconds` is not finite or is negative.
    pub fn seek(&mut self, seconds: f32) -> Result<(), TweenError> {
        self.clock.seek(seconds)
    }

    /// Sets the clock back to time 0. It does not change whether the clock is paused.
    pub fn restart(&mut self) {
        self.clock = TweenClock::default();
    }
}

fn id_for_index(index: usize) -> CellEffectId {
    u16::try_from(index)
        .ok()
        .and_then(CellEffectId::from_index)
        .unwrap_or(CellEffectId::INERT)
}

/// Holds [`ZoneShape`] apart, so the code its derives generate may name the deprecated
/// `Circle` variant.
mod zone_shape_definition {
    #![allow(deprecated, reason = "the derives name the old Circle variant")]

    use bevy::prelude::{IVec2, Reflect};

    use super::{CellRectangle, CellSet, CenteredShape};

    /// The cells a [`CellEffectZone`](super::CellEffectZone) covers. Unlike
    /// [`CellShape`](super::CellShape) implementations elsewhere, it can
    /// be saved, so it is a plain list of shapes.
    ///
    /// Every built-in shape converts into one with `From`, and
    /// [`CellEffectZone::from_shape`](super::CellEffectZone::from_shape) takes any
    /// [`CellShape`](super::CellShape) of your own, so you can write the same value for the
    /// tint and the zone:
    ///
    /// ```ignore
    /// let area = CenteredShape::circle(center, radius);
    /// commands.spawn(CellEffectZone::new(area, [CellEffect::flash(RED)]));
    /// // A shape of your own:
    /// commands.spawn(CellEffectZone::from_shape(&my_cone, [CellEffect::flash(RED)]));
    /// ```
    ///
    /// Coordinates are grid cells, or map cells for a map-anchored zone.
    #[derive(Reflect, Clone, Debug, PartialEq)]
    pub enum ZoneShape {
        /// Every cell of a rectangle. One row or column makes a line.
        Rectangle(CellRectangle),
        /// An oval fitted into a rectangle (see [`FittedShape`](super::FittedShape)).
        Oval(CellRectangle),
        /// A diamond fitted into a rectangle (see [`FittedShape`](super::FittedShape)).
        Diamond(CellRectangle),
        /// A circle, diamond, or square around a center cell (see [`CenteredShape`]).
        Centered(CenteredShape),
        /// Any set of cells, for shapes the other variants cannot say (see [`CellSet`]).
        Cells(CellSet),
        /// A circle around a center cell. Kept so savestates written with it still load; write
        /// [`ZoneShape::Centered`] (or pass a [`CenteredShape`] to [`CellEffectZone::new`](super::CellEffectZone::new)) instead.
        #[deprecated(note = "use ZoneShape::Centered(CenteredShape::circle(center, radius))")]
        Circle {
            /// The middle cell.
            center: IVec2,
            /// The reach in columns.
            radius: f32,
            /// Cell width divided by cell height. Use 1.0 for square cells.
            cell_aspect: f32,
        },
    }
}

pub use zone_shape_definition::ZoneShape;

impl From<CellRectangle> for ZoneShape {
    /// The rectangle as a [`ZoneShape::Rectangle`].
    fn from(rectangle: CellRectangle) -> Self {
        Self::Rectangle(rectangle)
    }
}

impl From<CenteredShape> for ZoneShape {
    /// The shape as a [`ZoneShape::Centered`].
    fn from(shape: CenteredShape) -> Self {
        Self::Centered(shape)
    }
}

impl From<FittedShape> for ZoneShape {
    /// The shape as a [`ZoneShape::Rectangle`], [`ZoneShape::Oval`], or [`ZoneShape::Diamond`],
    /// by its [`DistanceMeasure`].
    fn from(shape: FittedShape) -> Self {
        match shape.measure {
            DistanceMeasure::Chebyshev => Self::Rectangle(shape.rectangle),
            DistanceMeasure::Euclidean => Self::Oval(shape.rectangle),
            DistanceMeasure::Manhattan => Self::Diamond(shape.rectangle),
        }
    }
}

impl From<CellSet> for ZoneShape {
    /// The set as a [`ZoneShape::Cells`].
    fn from(set: CellSet) -> Self {
        Self::Cells(set)
    }
}

enum ResolvedShape<'a> {
    Fitted(FittedShape),
    Centered(CenteredShape),
    Cells(&'a CellSet),
}

#[allow(
    deprecated,
    reason = "the old Circle variant is still handled so old saves load"
)]
impl ZoneShape {
    /// A zone shape with the cells of any [`CellShape`]. It copies the shape into a [`CellSet`] so
    /// the zone can be saved, so call it once, not every frame. Use it for shapes of your own;
    /// built-in shapes convert with `From`.
    ///
    /// # Panics
    ///
    /// Panics like [`CellSet::from_shape`] when the memory for the shape's bounds cannot be
    /// reserved. Use [`try_cells`](Self::try_cells) for shapes whose size you do not control. Bounds
    /// that fit in memory are still slow to fill when they are huge.
    pub fn cells(shape: &impl CellShape) -> Self {
        Self::Cells(CellSet::from_shape(shape))
    }

    /// Like [`cells`](Self::cells), but returns an error when the memory for the shape's bounds
    /// cannot be reserved, instead of panicking.
    ///
    /// # Errors
    ///
    /// Returns [`CellSetTooLarge`] when the flags for the bounds do not fit in memory.
    pub fn try_cells(shape: &impl CellShape) -> Result<Self, CellSetTooLarge> {
        CellSet::try_from_shape(shape).map(Self::Cells)
    }

    fn resolve(&self) -> ResolvedShape<'_> {
        match self {
            Self::Rectangle(rectangle) => {
                ResolvedShape::Fitted(FittedShape::new(*rectangle, DistanceMeasure::Chebyshev))
            }
            Self::Oval(rectangle) => ResolvedShape::Fitted(FittedShape::oval(*rectangle)),
            Self::Diamond(rectangle) => {
                ResolvedShape::Fitted(FittedShape::new(*rectangle, DistanceMeasure::Manhattan))
            }
            Self::Centered(shape) => ResolvedShape::Centered(*shape),
            Self::Cells(set) => ResolvedShape::Cells(set),
            Self::Circle {
                center,
                radius,
                cell_aspect,
            } => ResolvedShape::Centered(
                CenteredShape::circle(*center, *radius).with_cell_aspect(*cell_aspect),
            ),
        }
    }

    /// The same shape moved by `offset` cells. A coordinate that would pass the `i32` range stays
    /// at its end.
    #[must_use]
    pub fn shifted_by(&self, offset: IVec2) -> Self {
        let moved_center = |center: IVec2| {
            IVec2::new(
                center.x.saturating_add(offset.x),
                center.y.saturating_add(offset.y),
            )
        };
        match self {
            Self::Rectangle(rectangle) => Self::Rectangle(moved_rectangle(*rectangle, offset)),
            Self::Oval(rectangle) => Self::Oval(moved_rectangle(*rectangle, offset)),
            Self::Diamond(rectangle) => Self::Diamond(moved_rectangle(*rectangle, offset)),
            Self::Centered(shape) => Self::Centered(CenteredShape {
                center: moved_center(shape.center),
                ..*shape
            }),
            Self::Cells(set) => Self::Cells(set.shifted_by(offset)),
            Self::Circle {
                center,
                radius,
                cell_aspect,
            } => Self::Circle {
                center: moved_center(*center),
                radius: *radius,
                cell_aspect: *cell_aspect,
            },
        }
    }
}

impl CellShape for ZoneShape {
    fn contains(&self, cell: IVec2) -> bool {
        match self.resolve() {
            ResolvedShape::Fitted(shape) => shape.contains(cell),
            ResolvedShape::Centered(shape) => shape.contains(cell),
            ResolvedShape::Cells(set) => set.contains(cell),
        }
    }

    fn bounds(&self) -> CellRectangle {
        match self.resolve() {
            ResolvedShape::Fitted(shape) => shape.bounds(),
            ResolvedShape::Centered(shape) => shape.bounds(),
            ResolvedShape::Cells(set) => set.bounds(),
        }
    }
}

/// A [`ZoneShape`] seen through a map-anchor offset, so the per-frame walk borrows the shape
/// instead of moving a copy of it.
struct OffsetShape<'a> {
    shape: &'a ZoneShape,
    offset: IVec2,
}

impl CellShape for OffsetShape<'_> {
    fn contains(&self, cell: IVec2) -> bool {
        cell.checked_sub(self.offset)
            .is_some_and(|source| self.shape.contains(source))
    }

    fn bounds(&self) -> CellRectangle {
        moved_rectangle(self.shape.bounds(), self.offset)
    }
}

/// Effects over a shape of cells of the grid layer this entity is a child of.
///
/// Spawn it with `ChildOf(layer)` and the `Saved` marker. A [`TweenClock`] comes with it; seek
/// that clock to jump in time. The effects start when the clock reaches
/// [`start_seconds`](Self::start_seconds) and the zone does nothing before that. The effects apply
/// in list order. A zone whose parent is not a grid layer does nothing.
///
/// Several zones may share a layer, and cells in more than one zone get the effects of each, zones
/// in ascending [`order`](Self::order). Zones with the same order fall back to entity order, which
/// may change after a savestate load, so zones that overlap should use distinct orders.
///
/// Restarting: a zone whose shape goes from empty to non-empty (see
/// [`set_shape`](Self::set_shape)) restarts its effects from its clock time. A zone spawned already
/// shown does not restart, and loading a savestate does not restart it. Call
/// [`restart`](Self::restart) for any other case.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component)]
#[require(TweenClock)]
pub struct CellEffectZone {
    shape: ZoneShape,
    effects: Vec<CellEffect>,
    start_seconds: f32,
    map_anchored: bool,
    paused: bool,
    hash_seed: u32,
    order: i32,
    // The two flags below are bookkeeping for `restart_zones`. They are not saved: a restart that
    // is still pending in a savestate is dropped, and after a load a shown zone does not restart.
    #[reflect(ignore)]
    restart_requested: bool,
    #[reflect(ignore)]
    was_empty: bool,
    // Keep this the last field: the old-snapshot test cuts the saved text at it. It is defaulted
    // so savestates written before it existed still load.
    #[reflect(default)]
    lifetime_seconds: Option<f32>,
}

impl CellEffectZone {
    /// A zone over `shape` that runs `effects` in order from clock time 0, in grid cells, running.
    ///
    /// `shape` is a [`ZoneShape`], a [`CellRectangle`], a [`CenteredShape`], a [`FittedShape`], or
    /// a [`CellSet`], and `effects` any collection of [`CellEffect`]s. A zone runs forever unless
    /// it gets a lifetime with [`with_lifetime_seconds`](Self::with_lifetime_seconds).
    ///
    /// A shape of your own (any [`CellShape`]) becomes a zone through
    /// [`from_shape`](Self::from_shape).
    ///
    /// ```ignore
    /// // A spell radius flashes for just over half a second, then removes itself.
    /// commands.spawn((
    ///     CellEffectZone::new(CellRectangle::new(2, 3, 10, 1), [CellEffect::flash(RED)])
    ///         .with_lifetime_seconds(0.6),
    ///     ChildOf(layer),
    ///     Saved,
    /// ));
    /// ```
    pub fn new(shape: impl Into<ZoneShape>, effects: impl IntoIterator<Item = CellEffect>) -> Self {
        Self {
            shape: shape.into(),
            effects: effects.into_iter().collect(),
            start_seconds: 0.0,
            map_anchored: false,
            paused: false,
            hash_seed: 0,
            order: 0,
            restart_requested: false,
            was_empty: false,
            lifetime_seconds: None,
        }
    }

    /// A zone over the cells of any [`CellShape`] of your own, equal to
    /// `CellEffectZone::new(ZoneShape::cells(shape), effects)`.
    ///
    /// It copies the shape's cells once, so the zone can be saved; call it when you spawn the zone,
    /// not every frame.
    ///
    /// ```ignore
    /// commands.spawn(CellEffectZone::from_shape(&my_cone, [CellEffect::blink(RED)]));
    /// ```
    ///
    /// # Panics
    ///
    /// Panics like [`ZoneShape::cells`] when the memory for the shape's bounds cannot be reserved.
    /// Build the [`ZoneShape`] with [`ZoneShape::try_cells`] first for shapes whose size you do not
    /// control.
    pub fn from_shape(
        shape: &impl CellShape,
        effects: impl IntoIterator<Item = CellEffect>,
    ) -> Self {
        Self::new(ZoneShape::cells(shape), effects)
    }

    /// The zone that despawns itself `lifetime_seconds` after its start time, on the zone's own
    /// clock (which starts at 0).
    ///
    /// The end is `start_seconds + lifetime_seconds`, so changing the start time moves the end; for
    /// a short burst leave the start time at 0. Once the clock reaches the end, the zone despawns
    /// for good: seeking the clock back or restarting it cannot revive it, and seeking past the end
    /// despawns it. [`restart`](Self::restart) does not revive an ended zone either; on a zone that
    /// has not ended it moves the start, and so the end. The clock stands still while the zone is
    /// paused, so a paused zone does not end.
    /// A lifetime that is negative or not finite counts as 0: the zone ends as soon as its clock
    /// reaches its start time (the first frame, for a start time of 0). The zone is checked every
    /// frame, before the effects are drawn. It must carry `Saved` to come back after a savestate
    /// load.
    ///
    /// ```ignore
    /// // A piece pops: a short pulse on its cell, gone after a quarter second.
    /// let pop = CellEffectZone::new(CellRectangle::new(4, 4, 1, 1), [CellEffect::pulse(WHITE)])
    ///     .with_lifetime_seconds(0.25);
    /// ```
    #[must_use]
    pub const fn with_lifetime_seconds(mut self, lifetime_seconds: f32) -> Self {
        self.lifetime_seconds = Some(lifetime_seconds);
        self
    }

    /// The seconds after the start time at which the zone despawns itself, or `None` to run
    /// forever.
    pub const fn lifetime_seconds(&self) -> Option<f32> {
        self.lifetime_seconds
    }

    /// Replaces the lifetime. `None` runs forever. See
    /// [`with_lifetime_seconds`](Self::with_lifetime_seconds) for the rules.
    pub const fn set_lifetime_seconds(&mut self, lifetime_seconds: Option<f32>) {
        self.lifetime_seconds = lifetime_seconds;
    }

    /// The clock time at which the zone ends, if it has a lifetime.
    fn end_seconds(&self) -> Option<f32> {
        self.lifetime_seconds.map(|lifetime| {
            let lifetime = if lifetime.is_finite() {
                lifetime.max(0.0)
            } else {
                0.0
            };
            self.start_seconds + lifetime
        })
    }

    /// The zone that applies at `order` among the zones of its layer: lower orders apply first.
    #[must_use]
    pub const fn with_order(mut self, order: i32) -> Self {
        self.order = order;
        self
    }

    /// The zone that starts when its clock reaches `start_seconds`.
    #[must_use]
    pub const fn with_start_seconds(mut self, start_seconds: f32) -> Self {
        self.start_seconds = start_seconds;
        self
    }

    /// The zone whose shape is in map cells when its layer has a [`MapView`], so it stays on the
    /// same map cells while the view scrolls. Effects then see map positions.
    #[must_use]
    pub const fn with_map_anchored(mut self, map_anchored: bool) -> Self {
        self.map_anchored = map_anchored;
        self
    }

    /// The zone whose cells hash with `hash_seed`, so two zones can scatter differently.
    #[must_use]
    pub const fn with_hash_seed(mut self, hash_seed: u32) -> Self {
        self.hash_seed = hash_seed;
        self
    }

    /// The cells the zone covers.
    pub const fn shape(&self) -> &ZoneShape {
        &self.shape
    }

    /// The effects, in the order they apply.
    pub fn effects(&self) -> &[CellEffect] {
        &self.effects
    }

    /// The clock time, in seconds, at which the effects start.
    pub const fn start_seconds(&self) -> f32 {
        self.start_seconds
    }

    /// Whether the shape is in map cells (when the layer has a [`MapView`]) and not grid cells.
    pub const fn is_map_anchored(&self) -> bool {
        self.map_anchored
    }

    /// Whether the zone's clock stands still.
    pub const fn is_paused(&self) -> bool {
        self.paused
    }

    /// The seed that is mixed with each cell's position to make [`EffectContext::hash`].
    pub const fn hash_seed(&self) -> u32 {
        self.hash_seed
    }

    /// The place among the zones of the layer: lower orders apply first. Zones with the same order
    /// fall back to entity order, which may change after a savestate load.
    pub const fn order(&self) -> i32 {
        self.order
    }

    /// Replaces the order among the zones of the layer.
    pub const fn set_order(&mut self, order: i32) {
        self.order = order;
    }

    /// Replaces the covered cells. `shape` is a [`ZoneShape`], a [`CellRectangle`], a
    /// [`CenteredShape`], a [`FittedShape`], or a [`CellSet`], as for [`new`](Self::new).
    ///
    /// Calling it every frame is fine: a shape equal to the current one is not written again.
    /// Bevy still marks the zone changed whenever this is called through `Mut`, so a system
    /// that watches `Changed<CellEffectZone>` sees a change even for an equal shape. A system that
    /// sets the shape every frame should query a [`CellEffectZoneWriter`] instead, which marks the
    /// zone changed only when the shape differs.
    ///
    /// Going from an empty shape (zero width or height) to a non-empty one restarts the effects
    /// from the zone's clock time, so a prompt that appears blinks from shown. A zone spawned
    /// already shown does not restart, and neither does a savestate load; call
    /// [`restart`](Self::restart) for other cases.
    ///
    /// ```ignore
    /// prompt_zone.set_shape(screen.write_row(area, 0, "Press a key", paint));
    /// ```
    pub fn set_shape(&mut self, shape: impl Into<ZoneShape>) {
        let shape = shape.into();
        if self.shape != shape {
            self.shape = shape;
        }
    }

    /// Whether the zone's shape equals `shape`, by the rule [`set_shape`](Self::set_shape) uses to
    /// skip a write. `shape` is anything [`new`](Self::new) takes.
    ///
    /// The comparison is structural: a [`ZoneShape::Rectangle`] and a [`ZoneShape::Cells`] that
    /// cover the same cells are different shapes, and so are a rectangle and an oval of the same
    /// rectangle.
    ///
    /// Through a `Mut<CellEffectZone>`, this check before [`set_shape`](Self::set_shape) keeps
    /// `Changed<CellEffectZone>` quiet for an equal shape, because `is_shape` only reads.
    /// [`CellEffectZoneWriter`] does the same in one call.
    ///
    /// ```ignore
    /// if !zone.is_shape(rectangle) {
    ///     zone.set_shape(rectangle);
    /// }
    /// ```
    pub fn is_shape(&self, shape: impl Into<ZoneShape>) -> bool {
        self.shape == shape.into()
    }

    /// Replaces the effects.
    pub fn set_effects(&mut self, effects: impl IntoIterator<Item = CellEffect>) {
        self.effects = effects.into_iter().collect();
    }

    /// Replaces the clock time at which the effects start.
    pub const fn set_start_seconds(&mut self, start_seconds: f32) {
        self.start_seconds = start_seconds;
    }

    /// Starts the effects again from the zone's own clock time, so a blink begins with the
    /// glyphs shown. Use it when something should catch the eye again, such as a caret after a key
    /// press. You need no clock: a system sets the start time before the effects are drawn this
    /// frame. A zone whose shape goes from empty to non-empty restarts on its own, so a prompt
    /// that is shown with [`set_shape`](Self::set_shape) needs no call.
    ///
    /// A zone that has ended is despawned and does not come back, as for
    /// [`with_lifetime_seconds`](Self::with_lifetime_seconds). Because the end is
    /// `start_seconds + lifetime_seconds`, a restart also moves the end of a zone that has a
    /// lifetime and has not ended yet.
    ///
    /// ```ignore
    /// if keys.get_just_pressed().next().is_some() {
    ///     caret_zone.restart();
    /// }
    /// ```
    pub const fn restart(&mut self) {
        self.restart_requested = true;
    }

    /// Chooses between map cells and grid cells for the shape.
    pub const fn set_map_anchored(&mut self, map_anchored: bool) {
        self.map_anchored = map_anchored;
    }

    /// Stops or restarts the zone's clock.
    pub const fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
    }

    /// Replaces the hash seed.
    pub const fn set_hash_seed(&mut self, hash_seed: u32) {
        self.hash_seed = hash_seed;
    }
}

/// The grid cells a layer currently draws with effects, so they can be restored when an effect or
/// zone goes away. Derived from the zones each frame, so it is not saved.
#[derive(Component, Debug, Default)]
struct AffectedCells {
    indices: Vec<usize>,
}

/// A zone whose clock has reached its start time.
#[derive(Clone, Copy)]
struct ActiveZone<'a> {
    zone: &'a CellEffectZone,
    seconds: f32,
}

fn map_cell(grid_cell: IVec2, origin: IVec2) -> IVec2 {
    IVec2::new(
        grid_cell.x.saturating_add(origin.x),
        grid_cell.y.saturating_add(origin.y),
    )
}

fn negated(origin: IVec2) -> IVec2 {
    IVec2::new(
        0_i32.saturating_sub(origin.x),
        0_i32.saturating_sub(origin.y),
    )
}

/// The effected cells of one layer, kept between frames so computing them again reuses the same
/// buffers instead of allocating.
///
/// `slots` has one entry per grid cell (it only grows), and `touched` lists the indices whose slot
/// is filled, in ascending order after [`compute`](Self::compute).
#[derive(Default)]
struct EffectedLayer {
    slots: Vec<Option<Cell>>,
    touched: Vec<usize>,
}

impl EffectedLayer {
    /// Replaces the contents with the cells the zones cover, which apply in the given order: a
    /// cell in several zones gets each zone's effects on top of the last.
    ///
    /// `map_origin` is the layer's [`MapView`] origin, if it has one.
    fn compute<'a>(
        &mut self,
        grid: &TerminalGrid,
        map_origin: Option<IVec2>,
        zones: impl IntoIterator<Item = ActiveZone<'a>>,
    ) {
        for &index in &self.touched {
            self.slots[index] = None;
        }
        self.touched.clear();
        let width = grid.width();
        if self.slots.len() < grid.cells().len() {
            self.slots.resize(grid.cells().len(), None);
        }
        for active in zones {
            let zone = active.zone;
            let anchor = map_origin.filter(|_| zone.is_map_anchored());
            let shape = OffsetShape {
                shape: zone.shape(),
                offset: anchor.map_or(IVec2::ZERO, negated),
            };
            for grid_cell in shape_cells_within(shape, ShapeFill::Filled, width, grid.height()) {
                let (Ok(x), Ok(y)) = (u32::try_from(grid_cell.x), u32::try_from(grid_cell.y))
                else {
                    continue;
                };
                let index = y as usize * width as usize + x as usize;
                let Some(base) = self
                    .slots
                    .get(index)
                    .copied()
                    .flatten()
                    .or_else(|| grid.get(grid_cell).copied())
                else {
                    continue;
                };
                let position = anchor.map_or(grid_cell, |origin| map_cell(grid_cell, origin));
                let context = EffectContext {
                    position,
                    seconds: active.seconds,
                    hash: cell_hash(position, zone.hash_seed()),
                };
                let result = zone
                    .effects()
                    .iter()
                    .fold(base, |cell, effect| effect.apply(cell, context));
                if self.slots[index].replace(result).is_none() {
                    self.touched.push(index);
                }
            }
        }
        self.touched.sort_unstable();
    }

    /// Runs the per-cell effects of `grid` on top of what [`compute`](Self::compute) made: each
    /// cell that names an effect in `cell_effects` goes through it, starting from the zones' result
    /// for that cell when a zone covers it. A cell whose id the store does not know (the inert
    /// id) draws as it is.
    ///
    /// The effect sees the cell's position, the store's seconds, and the hash of the position
    /// with seed 0. The position is the grid cell, or the map cell it shows when `map_origin` (the
    /// layer's [`MapView`] origin) is given, so an effect's phase follows the map while the view
    /// scrolls. Call it right after `compute`, which cleared the previous frame.
    fn add_cell_effects(
        &mut self,
        grid: &TerminalGrid,
        cell_effects: &CellEffects,
        map_origin: Option<IVec2>,
    ) {
        let width = grid.width() as usize;
        let indices = grid.effect_cell_indices();
        if width == 0 || indices.is_empty() {
            return;
        }
        if self.slots.len() < grid.cells().len() {
            self.slots.resize(grid.cells().len(), None);
        }
        let seconds = cell_effects.elapsed_seconds();
        for &index in indices {
            let Some(&grid_cell) = grid.cells().get(index) else {
                continue;
            };
            let Some(effect) = grid_cell.effect().and_then(|id| cell_effects.get(id)) else {
                continue;
            };
            let grid_position = IVec2::new(
                i32::try_from(index % width).unwrap_or(i32::MAX),
                i32::try_from(index / width).unwrap_or(i32::MAX),
            );
            let position =
                map_origin.map_or(grid_position, |origin| map_cell(grid_position, origin));
            let context = EffectContext {
                position,
                seconds,
                hash: cell_hash(position, 0),
            };
            let base = self.slots[index].unwrap_or(grid_cell);
            if self.slots[index]
                .replace(effect.apply(base, context))
                .is_none()
            {
                self.touched.push(index);
            }
        }
        self.touched.sort_unstable();
    }

    /// The indices of the effected cells, ascending.
    fn indices(&self) -> &[usize] {
        &self.touched
    }

    fn contains(&self, index: usize) -> bool {
        self.slots.get(index).is_some_and(Option::is_some)
    }

    fn iter(&self) -> impl Iterator<Item = (usize, Cell)> + '_ {
        self.touched
            .iter()
            .filter_map(|&index| self.slots[index].map(|cell| (index, cell)))
    }
}

/// Fills `patches` with the patches that draw the effected cells and put every previously effected
/// cell that is not effected now back to the grid's own value.
fn patches_for(
    grid: &TerminalGrid,
    effected: &EffectedLayer,
    previous: &[usize],
    patches: &mut Vec<CellPatch>,
) {
    patches.clear();
    patches.extend(
        effected
            .iter()
            .map(|(index, cell)| CellPatch { index, cell }),
    );
    patches.extend(
        previous
            .iter()
            .filter(|&&index| !effected.contains(index))
            // A grid that shrank no longer has the cell, and there is nothing to restore.
            .filter_map(|&index| {
                grid.cells()
                    .get(index)
                    .map(|&cell| CellPatch { index, cell })
            }),
    );
}

/// The indices in either sorted list, ascending and without duplicates.
fn union_sorted(first: &[usize], second: &[usize]) -> Vec<usize> {
    let mut union = Vec::with_capacity(first.len() + second.len());
    union.extend_from_slice(first);
    union.extend_from_slice(second);
    union.sort_unstable();
    union.dedup();
    union
}

/// A zone that is running, with where and when, kept as plain values so it can live in the
/// scratch buffers between frames.
#[derive(Clone, Copy, Debug)]
struct ActiveEntry {
    grid: Entity,
    order: i32,
    zone: Entity,
    seconds: f32,
}

/// Puts the entries in layer order, and within a layer in the order the zones apply: ascending
/// zone order, then entity.
fn sort_active_entries(entries: &mut [ActiveEntry]) {
    entries.sort_unstable_by_key(|entry| (entry.grid, entry.order, entry.zone));
}

/// What [`apply_cell_effects`] reads of a zone: its entity, the zone, its clock, and its layer.
pub type CellEffectZoneData = (
    Entity,
    &'static CellEffectZone,
    &'static TweenClock,
    &'static ChildOf,
);

/// Replaces `active` with every zone whose clock reached its start time, in application order.
fn collect_active_entries(zones: &Query<CellEffectZoneData>, active: &mut Vec<ActiveEntry>) {
    active.clear();
    for (zone_entity, zone, clock, parent) in zones {
        let seconds = clock.elapsed_seconds() - zone.start_seconds();
        if seconds >= 0.0 {
            active.push(ActiveEntry {
                grid: parent.parent(),
                order: zone.order(),
                zone: zone_entity,
                seconds,
            });
        }
    }
    sort_active_entries(active);
}

/// The running zones of one layer, from entries sorted by [`sort_active_entries`].
fn layer_active_zones<'a>(
    zones: &'a Query<CellEffectZoneData>,
    active: &'a [ActiveEntry],
    grid_entity: Entity,
) -> impl Iterator<Item = ActiveZone<'a>> {
    let first = active.partition_point(|entry| entry.grid < grid_entity);
    let last = active.partition_point(|entry| entry.grid <= grid_entity);
    active[first..last].iter().filter_map(|entry| {
        let (_, zone, _, _) = zones.get(entry.zone).ok()?;
        Some(ActiveZone {
            zone,
            seconds: entry.seconds,
        })
    })
}

/// The cells `length` wide from `column` in `row` of a layer as they are drawn after cell effects:
/// the same zones, per-cell effects, order, and seconds as [`apply_cell_effects`] uses, recomputed
/// on the spot. A cell without an effect is the grid's plain cell. Whole-layer shader effects are
/// not included.
///
/// Returns `None` when the range is not inside the grid or the grid's cell count is wrong.
#[cfg(any(test, feature = "input_driver"))]
#[expect(
    clippy::too_many_arguments,
    reason = "a hidden helper for the drive checks; the range and the sources stay flat"
)]
pub fn drawn_cells(
    zones: &Query<CellEffectZoneData>,
    cell_effects: &CellEffects,
    grid_entity: Entity,
    grid: &TerminalGrid,
    map_origin: Option<IVec2>,
    row: u32,
    column: u32,
    length: u32,
) -> Option<Vec<Cell>> {
    let end = column
        .checked_add(length)
        .filter(|end| *end <= grid.width())?;
    if !grid.is_consistent() || row >= grid.height() {
        return None;
    }
    let mut active = Vec::new();
    collect_active_entries(zones, &mut active);
    let mut effected = EffectedLayer::default();
    effected.compute(
        grid,
        map_origin,
        layer_active_zones(zones, &active, grid_entity),
    );
    effected.add_cell_effects(grid, cell_effects, map_origin);
    (column..end)
        .map(|x| {
            let index = row as usize * grid.width() as usize + x as usize;
            effected
                .slots
                .get(index)
                .copied()
                .flatten()
                .or_else(|| grid.get(super::draw::cell_position(x, row)).copied())
        })
        .collect()
}

/// Buffers that [`apply_cell_effects`] clears and refills every frame, so a running zone costs no
/// allocations.
#[derive(Default)]
struct EffectScratch {
    active: Vec<ActiveEntry>,
    grids: Vec<Entity>,
    effected: EffectedLayer,
    patches: Vec<CellPatch>,
}

fn advance_zone_clocks(time: Res<Time>, mut zones: Query<(&CellEffectZone, &mut TweenClock)>) {
    for (zone, mut clock) in &mut zones {
        if !zone.is_paused() {
            clock.advance(time.delta_secs());
        }
    }
}

/// Query data for a zone whose shape a system sets every frame: use
/// `Query<CellEffectZoneWriter, With<Selection>>`.
///
/// Unlike a `&mut CellEffectZone`, it marks the zone changed only when the shape really differs, so
/// `Changed<CellEffectZone>` does not fire for an unchanged shape.
///
/// It only sets the shape and reads the zone ([`zone`](CellEffectZoneWriterItem::zone)). Make other
/// edits, such as new effects, through a `&mut CellEffectZone` in a separate system. Do not query
/// `&mut CellEffectZone` and `CellEffectZoneWriter` for the same zones in one system: Bevy stops
/// with a query conflict error (B0001). If both are needed in one system, put them in a `ParamSet`.
///
/// ```ignore
/// fn follow_cursor(
///     cursor: Res<CursorCells>,
///     mut zones: Query<CellEffectZoneWriter, With<Selection>>,
/// ) {
///     for mut zone in &mut zones {
///         zone.set_shape(cursor.rectangle);
///     }
/// }
/// ```
#[derive(QueryData)]
#[query_data(mutable)]
pub struct CellEffectZoneWriter {
    zone: &'static mut CellEffectZone,
}

impl CellEffectZoneWriterItem<'_, '_> {
    /// The zone, for reading.
    pub fn zone(&self) -> &CellEffectZone {
        &self.zone
    }

    /// Replaces the covered cells, like [`CellEffectZone::set_shape`] (restart rule included), and
    /// returns whether the shape changed. A shape equal to the current one touches nothing, so the
    /// zone is not marked changed.
    pub fn set_shape(&mut self, shape: impl Into<ZoneShape>) -> bool {
        let shape = shape.into();
        if self.zone.shape == shape {
            return false;
        }
        self.zone.set_shape(shape);
        true
    }
}

/// Sets the start time of every zone that asked for a restart or whose shape went from empty to
/// non-empty to its clock's time. A zone that has already reached its end is left alone, so a
/// restart cannot revive it.
///
/// A zone counts as empty once this system has seen it empty, so at spawn and after a savestate
/// load a shown zone does not restart.
fn restart_zones(mut zones: Query<(&mut CellEffectZone, &TweenClock)>) {
    for (mut zone, clock) in &mut zones {
        let is_empty = zone.shape().bounds().is_empty();
        let appeared = zone.was_empty && !is_empty;
        if !appeared && !zone.restart_requested {
            if zone.was_empty != is_empty {
                zone.was_empty = is_empty;
            }
            continue;
        }
        let seconds = clock.elapsed_seconds();
        let has_ended = zone.end_seconds().is_some_and(|end| seconds >= end);
        zone.restart_requested = false;
        zone.was_empty = is_empty;
        if !has_ended {
            zone.start_seconds = seconds;
        }
    }
}

/// Despawns every running zone whose clock has reached the end of its lifetime. A paused zone
/// does not end.
fn end_finished_zones(
    zones: Query<(Entity, &CellEffectZone, &TweenClock)>,
    mut commands: Commands,
) {
    for (entity, zone, clock) in &zones {
        if zone.is_paused() {
            continue;
        }
        if zone
            .end_seconds()
            .is_some_and(|end| clock.elapsed_seconds() >= end)
        {
            commands.entity(entity).try_despawn();
        }
    }
}

fn advance_cell_effect_clock(time: Res<Time>, mut cell_effects: ResMut<CellEffects>) {
    if !cell_effects.paused {
        cell_effects.clock.advance(time.delta_secs());
    }
}

/// Whether any zone runs, any layer still shows effects that must be restored, or any grid has
/// cells that carry an effect.
fn effects_are_active(
    zones: Query<(), With<CellEffectZone>>,
    leftovers: Query<(), With<AffectedCells>>,
    grids: Query<&TerminalGrid>,
) -> bool {
    !zones.is_empty()
        || !leftovers.is_empty()
        || grids
            .iter()
            .any(|grid| !grid.effect_cell_indices().is_empty())
}

type EffectedGridData = (
    Entity,
    &'static TerminalGrid,
    &'static GridFont,
    Option<&'static MapView>,
    Option<&'static Children>,
    Option<&'static AffectedCells>,
);

/// Draws the effected cells of every layer with a zone or with cells that carry an effect, and
/// restores the cells of layers that lost theirs. Runs after the plain redraw, so a cell edited this
/// frame is effected again at once.
fn apply_cell_effects(
    zones: Query<CellEffectZoneData>,
    cell_effects: Res<CellEffects>,
    grids: Query<EffectedGridData>,
    leftovers: Query<Entity, With<AffectedCells>>,
    mut patcher: CellPatcher,
    mut commands: Commands,
    mut scratch: Local<EffectScratch>,
) -> Result {
    let EffectScratch {
        active,
        grids: grid_entities,
        effected,
        patches,
    } = &mut *scratch;
    collect_active_entries(&zones, active);
    grid_entities.clear();
    grid_entities.extend(active.iter().map(|entry| entry.grid));
    grid_entities.extend(&leftovers);
    grid_entities.extend(
        grids
            .iter()
            .filter(|(_, grid, ..)| !grid.effect_cell_indices().is_empty())
            .map(|(entity, ..)| entity),
    );
    grid_entities.sort_unstable();
    grid_entities.dedup();
    for &grid_entity in grid_entities.iter() {
        // A zone whose parent is not a drawn grid layer does nothing, as documented. This also
        // covers a savestate load that has not restored the grid's components yet.
        let Ok((_, grid, font, map_view, children, affected)) = grids.get(grid_entity) else {
            continue;
        };
        let layer_zones = layer_active_zones(&zones, active, grid_entity);
        let map_origin = map_view.map(MapView::origin);
        effected.compute(grid, map_origin, layer_zones);
        effected.add_cell_effects(grid, &cell_effects, map_origin);
        let previous = affected.map_or(&[][..], |affected| &affected.indices[..]);
        patches_for(grid, effected, previous, patches);
        // One broken layer must not stop the others. The warning repeats every frame while the
        // layer stays broken.
        if let Err(error) = patcher.patch(grid, font, children, patches) {
            warn!("cell effects could not draw layer {grid_entity}: {error}");
            // The patch may have written some cells before it failed (it fails when flagging the
            // texture). Remember them too, or a zone change before the retry would never
            // restore the ones the old list lacks.
            let remembered = union_sorted(previous, effected.indices());
            if remembered != previous {
                commands.entity(grid_entity).insert(AffectedCells {
                    indices: remembered,
                });
            }
            continue;
        }
        if effected.indices().is_empty() {
            if affected.is_some() {
                commands.entity(grid_entity).remove::<AffectedCells>();
            }
        } else if previous != effected.indices() {
            commands.entity(grid_entity).insert(AffectedCells {
                indices: effected.indices().to_vec(),
            });
        }
    }
    Ok(())
}

/// Registers the zone, its clock, and the effect store for savestates and adds the systems that
/// run the effect clocks and end finished zones. The drawing part,
/// [`add_cell_effect_drawing_systems`], draws the effected cells.
pub(super) fn add_cell_effect_systems(app: &mut App) {
    app.init_resource::<CellEffectRegistry>()
        .init_resource::<CellEffects>()
        .register_saved_component::<CellEffectZone>()
        .register_saved_component::<TweenClock>()
        .register_saved_resource::<CellEffects>()
        .register_rebuilt_component::<AffectedCells>()
        .add_systems(
            FixedUpdate,
            (advance_zone_clocks, advance_cell_effect_clock),
        )
        // Judged on the clock that is about to be drawn (`apply_cell_effects` runs later, in
        // `PostUpdate`), so a burst ends on the frame its clock reaches the end, not on the next
        // fixed step.
        .add_systems(Update, end_finished_zones)
        // After the callers' `Update` systems set shapes and ask for restarts, before the effects
        // are drawn.
        .add_systems(PostUpdate, restart_zones);
}

/// Registers the system that draws the effected cells into the grid drawings. It needs `Assets`
/// of images and of the grid material, so only the drawing plugin adds it.
pub(super) fn add_cell_effect_drawing_systems(app: &mut App) {
    app.add_systems(
        PostUpdate,
        apply_cell_effects
            .after(restart_zones)
            .after(TerminalSystems::SyncGrids)
            .before(resize_grown_atlases)
            .before(AssetEventSystems)
            .run_if(effects_are_active),
    );
}

/// What kind of value an effect parameter takes in text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParameterKind {
    /// A finite number such as `2` or `-0.5`.
    Number,
    /// A color as hexadecimal sRGB, such as `#ff8800`.
    Color,
    /// The glyphs of a list, written one after another without spaces, such as `.:-=#`.
    Glyphs,
    /// `true` or `false`.
    Flag,
    /// The colors of a cell: `foreground`, `background`, or `both`.
    ColorPart,
}

/// A parsed parameter value.
#[derive(Clone, Debug, PartialEq)]
pub enum ParameterValue {
    /// A finite number.
    Number(f32),
    /// A color.
    Color(Color),
    /// A list of glyphs.
    Glyphs(Vec<char>),
    /// A flag.
    Flag(bool),
    /// Which colors of a cell an effect changes.
    ColorPart(CellColorPart),
}

/// One parameter an effect accepts in text.
#[derive(Clone, Copy, Debug)]
pub struct ParameterSpecification {
    /// The name written before the `=`.
    pub name: &'static str,
    /// The kind of value after the `=`.
    pub kind: ParameterKind,
    /// Whether text without this parameter is an error. Optional parameters take the builder's
    /// default.
    pub required: bool,
}

/// The parameters of one parsed effect text, checked against its [`EffectSpecification`].
#[derive(Clone, Debug, Default)]
pub struct EffectParameters {
    values: Vec<(&'static str, ParameterValue)>,
}

impl EffectParameters {
    fn value(&self, name: &str) -> Option<&ParameterValue> {
        self.values
            .iter()
            .find(|(value_name, _)| *value_name == name)
            .map(|(_, value)| value)
    }

    /// The number named `name`, or `default` when the text did not give it.
    pub fn number(&self, name: &str, default: f32) -> f32 {
        match self.value(name) {
            Some(ParameterValue::Number(number)) => *number,
            _ => default,
        }
    }

    /// The color named `name`, or `default` when the text did not give it.
    pub fn color(&self, name: &str, default: Color) -> Color {
        match self.value(name) {
            Some(ParameterValue::Color(color)) => *color,
            _ => default,
        }
    }

    /// The glyph list named `name`, or an empty list when the text did not give it.
    pub fn glyphs(&self, name: &str) -> Vec<char> {
        match self.value(name) {
            Some(ParameterValue::Glyphs(glyphs)) => glyphs.clone(),
            _ => Vec::new(),
        }
    }

    /// The flag named `name`, or `default` when the text did not give it.
    pub fn flag(&self, name: &str, default: bool) -> bool {
        match self.value(name) {
            Some(ParameterValue::Flag(flag)) => *flag,
            _ => default,
        }
    }

    /// The cell colors named `name`, or `default` when the text did not give it.
    pub fn color_part(&self, name: &str, default: CellColorPart) -> CellColorPart {
        match self.value(name) {
            Some(ParameterValue::ColorPart(part)) => *part,
            _ => default,
        }
    }
}

/// How the registry builds one effect from text.
#[derive(Clone, Copy, Debug)]
pub struct EffectSpecification {
    /// The word that starts the text, such as `wave`.
    pub name: &'static str,
    /// The parameters the text may give.
    pub parameters: &'static [ParameterSpecification],
    /// Builds the effect from parameters that were checked against `parameters`.
    pub build: fn(&EffectParameters) -> CellEffect,
}

/// Why effect text could not become a [`CellEffect`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CellEffectParseError {
    /// The text has no words.
    Empty,
    /// No effect has this name.
    UnknownEffect {
        /// The name that was not found.
        name: String,
    },
    /// The effect does not take this parameter.
    UnknownParameter {
        /// The effect.
        effect: &'static str,
        /// The parameter name that was not found.
        parameter: String,
    },
    /// The value is not of the parameter's kind, or a number is not finite.
    BadValue {
        /// The effect.
        effect: &'static str,
        /// The parameter.
        parameter: &'static str,
        /// The text after the `=`.
        text: String,
        /// What was expected there.
        expected: &'static str,
    },
    /// A required parameter is missing, or is written without a value.
    MissingValue {
        /// The effect.
        effect: &'static str,
        /// The parameter.
        parameter: &'static str,
    },
    /// The same parameter is given twice.
    DuplicateParameter {
        /// The effect.
        effect: &'static str,
        /// The parameter.
        parameter: &'static str,
    },
}

impl fmt::Display for CellEffectParseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(formatter, "the effect text is empty"),
            Self::UnknownEffect { name } => write!(formatter, "no effect is named {name}"),
            Self::UnknownParameter { effect, parameter } => {
                write!(formatter, "{effect} has no parameter {parameter}")
            }
            Self::BadValue {
                effect,
                parameter,
                text,
                expected,
            } => write!(
                formatter,
                "{effect} parameter {parameter} is {text}, but needs {expected}"
            ),
            Self::MissingValue { effect, parameter } => {
                write!(formatter, "{effect} needs a value for {parameter}")
            }
            Self::DuplicateParameter { effect, parameter } => {
                write!(formatter, "{effect} gets {parameter} twice")
            }
        }
    }
}

impl std::error::Error for CellEffectParseError {}

const fn number(name: &'static str, required: bool) -> ParameterSpecification {
    ParameterSpecification {
        name,
        kind: ParameterKind::Number,
        required,
    }
}

const fn color(name: &'static str) -> ParameterSpecification {
    ParameterSpecification {
        name,
        kind: ParameterKind::Color,
        required: false,
    }
}

/// The `target` parameter that every effect that changes colors takes.
const TARGET: ParameterSpecification = ParameterSpecification {
    name: "target",
    kind: ParameterKind::ColorPart,
    required: false,
};

const WAVE_PARAMETERS: [ParameterSpecification; 6] = [
    number("speed", true),
    number("length", true),
    number("direction", false),
    color("color"),
    number("strength", false),
    TARGET,
];
const PULSE_PARAMETERS: [ParameterSpecification; 4] = [
    number("period", true),
    color("color"),
    number("strength", false),
    TARGET,
];
const FLASH_PARAMETERS: [ParameterSpecification; 5] = [
    number("period", true),
    number("duty", false),
    number("spread", false),
    color("color"),
    TARGET,
];
const BLINK_PARAMETERS: [ParameterSpecification; 2] =
    [number("period", true), number("spread", false)];
const RAINBOW_PARAMETERS: [ParameterSpecification; 6] = [
    number("length", true),
    number("speed", false),
    number("direction", false),
    number("lightness", false),
    number("chroma", false),
    TARGET,
];
const GLYPH_CYCLE_PARAMETERS: [ParameterSpecification; 3] = [
    ParameterSpecification {
        name: "glyphs",
        kind: ParameterKind::Glyphs,
        required: true,
    },
    number("rate", false),
    number("spread", false),
];
const RIPPLE_PARAMETERS: [ParameterSpecification; 8] = [
    number("center_x", true),
    number("center_y", true),
    number("speed", false),
    number("spacing", false),
    number("width", false),
    color("color"),
    number("strength", false),
    TARGET,
];

fn build_wave(parameters: &EffectParameters) -> CellEffect {
    CellEffect::Wave {
        speed: parameters.number("speed", 0.0),
        length: parameters.number("length", 1.0),
        direction_degrees: parameters.number("direction", 0.0),
        color: parameters.color("color", Color::WHITE),
        strength: parameters.number("strength", 1.0),
        target: parameters.color_part("target", CellColorPart::ForegroundAndBackground),
    }
}

fn build_pulse(parameters: &EffectParameters) -> CellEffect {
    CellEffect::Pulse {
        period_seconds: parameters.number("period", 1.0),
        color: parameters.color("color", Color::WHITE),
        strength: parameters.number("strength", 1.0),
        target: parameters.color_part("target", CellColorPart::ForegroundAndBackground),
    }
}

fn build_flash(parameters: &EffectParameters) -> CellEffect {
    CellEffect::Flash {
        period_seconds: parameters.number("period", 1.0),
        duty: parameters.number("duty", 0.2),
        spread: parameters.number("spread", 1.0),
        color: parameters.color("color", Color::WHITE),
        target: parameters.color_part("target", CellColorPart::Background),
    }
}

fn build_blink(parameters: &EffectParameters) -> CellEffect {
    CellEffect::Blink {
        period_seconds: parameters.number("period", 1.0),
        spread: parameters.number("spread", 0.0),
    }
}

fn build_rainbow(parameters: &EffectParameters) -> CellEffect {
    CellEffect::Rainbow {
        speed: parameters.number("speed", 4.0),
        length: parameters.number("length", 12.0),
        direction_degrees: parameters.number("direction", 0.0),
        lightness: parameters.number("lightness", 0.8),
        chroma: parameters.number("chroma", 0.15),
        target: parameters.color_part("target", CellColorPart::Foreground),
    }
}

fn build_glyph_cycle(parameters: &EffectParameters) -> CellEffect {
    CellEffect::GlyphCycle {
        glyphs: parameters.glyphs("glyphs"),
        steps_per_second: parameters.number("rate", 4.0),
        spread: parameters.number("spread", 1.0),
    }
}

fn build_ripple(parameters: &EffectParameters) -> CellEffect {
    CellEffect::Ripple {
        center: Vec2::new(
            parameters.number("center_x", 0.0),
            parameters.number("center_y", 0.0),
        ),
        speed: parameters.number("speed", 6.0),
        spacing: parameters.number("spacing", 10.0),
        width: parameters.number("width", 2.0),
        color: parameters.color("color", Color::WHITE),
        strength: parameters.number("strength", 1.0),
        target: parameters.color_part("target", CellColorPart::ForegroundAndBackground),
    }
}

/// The built-in effects by name: `wave`, `pulse`, `flash`, `rainbow`, `glyph_cycle`, `ripple`, and
/// `blink`.
///
/// [`parse`](Self::parse) reads text made of the effect's name and `parameter=value` words
/// separated by spaces, for example `wave speed=2 length=8 color=#ffcc33`. Required parameters
/// are `speed` and `length` for `wave`, `period` for `pulse`, `flash`, and `blink`, `length` for
/// `rainbow`,
/// `glyphs` for `glyph_cycle`, and `center_x` and `center_y` for `ripple`. See the variants of
/// [`CellEffect`] for what each parameter means; the text names are the field names without their
/// unit suffix (`direction`, `period`, `rate`). `blink` also takes an optional `spread`, which
/// defaults to 0 (all cells together).
///
/// Every effect but `glyph_cycle` and `blink` also takes `target=foreground`, `target=background`, or
/// `target=both`. Without it, `flash` changes the background, `rainbow` the foreground, and
/// `wave`, `pulse`, and `ripple` both colors.
#[derive(Resource, Clone, Debug)]
pub struct CellEffectRegistry {
    specifications: Vec<EffectSpecification>,
}

impl Default for CellEffectRegistry {
    /// A registry with the seven built-in effects.
    fn default() -> Self {
        Self {
            specifications: vec![
                EffectSpecification {
                    name: "wave",
                    parameters: &WAVE_PARAMETERS,
                    build: build_wave,
                },
                EffectSpecification {
                    name: "pulse",
                    parameters: &PULSE_PARAMETERS,
                    build: build_pulse,
                },
                EffectSpecification {
                    name: "flash",
                    parameters: &FLASH_PARAMETERS,
                    build: build_flash,
                },
                EffectSpecification {
                    name: "rainbow",
                    parameters: &RAINBOW_PARAMETERS,
                    build: build_rainbow,
                },
                EffectSpecification {
                    name: "glyph_cycle",
                    parameters: &GLYPH_CYCLE_PARAMETERS,
                    build: build_glyph_cycle,
                },
                EffectSpecification {
                    name: "ripple",
                    parameters: &RIPPLE_PARAMETERS,
                    build: build_ripple,
                },
                EffectSpecification {
                    name: "blink",
                    parameters: &BLINK_PARAMETERS,
                    build: build_blink,
                },
            ],
        }
    }
}

impl CellEffectRegistry {
    /// Adds an effect by name, replacing any effect that has the same name.
    pub fn register(&mut self, specification: EffectSpecification) {
        match self
            .specifications
            .iter_mut()
            .find(|existing| existing.name == specification.name)
        {
            Some(existing) => *existing = specification,
            None => self.specifications.push(specification),
        }
    }

    /// Builds the effect that `text` describes.
    ///
    /// # Errors
    ///
    /// Returns [`CellEffectParseError`] for empty text, an unknown effect or parameter, a value
    /// that is not a finite number, a hexadecimal color, a glyph list, or `true` or `false`
    /// as the parameter needs, a required parameter without a value, or a parameter given twice.
    pub fn parse(&self, text: &str) -> Result<CellEffect, CellEffectParseError> {
        let mut words = text.split_whitespace();
        let name = words.next().ok_or(CellEffectParseError::Empty)?;
        let specification = self
            .specifications
            .iter()
            .find(|specification| specification.name == name)
            .ok_or_else(|| CellEffectParseError::UnknownEffect {
                name: name.to_owned(),
            })?;
        let effect = specification.name;
        let mut values: Vec<(&'static str, ParameterValue)> = Vec::new();
        for word in words {
            let (key, raw) = word.split_once('=').unwrap_or((word, ""));
            let parameter = specification
                .parameters
                .iter()
                .find(|parameter| parameter.name == key)
                .ok_or_else(|| CellEffectParseError::UnknownParameter {
                    effect,
                    parameter: key.to_owned(),
                })?;
            if values.iter().any(|(given, _)| *given == parameter.name) {
                return Err(CellEffectParseError::DuplicateParameter {
                    effect,
                    parameter: parameter.name,
                });
            }
            if raw.is_empty() {
                return Err(CellEffectParseError::MissingValue {
                    effect,
                    parameter: parameter.name,
                });
            }
            values.push((parameter.name, parse_value(effect, parameter, raw)?));
        }
        for parameter in specification.parameters {
            let given = values.iter().any(|(name, _)| *name == parameter.name);
            if parameter.required && !given {
                return Err(CellEffectParseError::MissingValue {
                    effect,
                    parameter: parameter.name,
                });
            }
        }
        Ok((specification.build)(&EffectParameters { values }))
    }
}

fn parse_value(
    effect: &'static str,
    parameter: &ParameterSpecification,
    raw: &str,
) -> Result<ParameterValue, CellEffectParseError> {
    let (parsed, expected) = match parameter.kind {
        ParameterKind::Number => (
            raw.parse::<f32>()
                .ok()
                .filter(|number| number.is_finite())
                .map(ParameterValue::Number),
            "a finite number",
        ),
        ParameterKind::Color => (
            Srgba::hex(raw)
                .ok()
                .map(|srgba| ParameterValue::Color(Color::Srgba(srgba))),
            "a hexadecimal color such as #ff8800",
        ),
        ParameterKind::Glyphs => (
            Some(ParameterValue::Glyphs(raw.chars().collect())),
            "a list of glyphs",
        ),
        ParameterKind::Flag => (
            match raw {
                "true" => Some(ParameterValue::Flag(true)),
                "false" => Some(ParameterValue::Flag(false)),
                _ => None,
            },
            "true or false",
        ),
        ParameterKind::ColorPart => (
            CellColorPart::from_target_name(raw).map(ParameterValue::ColorPart),
            "foreground, background, or both",
        ),
    };
    parsed.ok_or_else(|| CellEffectParseError::BadValue {
        effect,
        parameter: parameter.name,
        text: raw.to_owned(),
        expected,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::{
        cell_data::{CELL_BYTES, pack_cells, rewrite_cell},
        font::roomy_test_font_with_atlas,
        shape::shape_cells,
    };

    const RED: Color = Color::srgb(1.0, 0.0, 0.0);
    const BLUE: Color = Color::srgb(0.0, 0.0, 1.0);
    const BOTH: CellColorPart = CellColorPart::ForegroundAndBackground;

    fn plain_cell() -> Cell {
        Cell::new('a', Color::WHITE, Color::BLACK)
    }

    fn context(x: i32, y: i32, seconds: f32) -> EffectContext {
        EffectContext {
            position: IVec2::new(x, y),
            seconds,
            hash: 0,
        }
    }

    fn assert_color_close(actual: Color, expected: Color) {
        let (actual, expected) = (Srgba::from(actual), Srgba::from(expected));
        for (left, right) in [
            (actual.red, expected.red),
            (actual.green, expected.green),
            (actual.blue, expected.blue),
        ] {
            assert!((left - right).abs() < 1.0e-3, "{actual:?} vs {expected:?}");
        }
    }

    fn effected_cells(
        grid: &TerminalGrid,
        map_origin: Option<IVec2>,
        zones: &[ActiveZone<'_>],
    ) -> EffectedLayer {
        let mut layer = EffectedLayer::default();
        layer.compute(grid, map_origin, zones.iter().copied());
        layer
    }

    fn patches_of(
        grid: &TerminalGrid,
        effected: &EffectedLayer,
        previous: &[usize],
    ) -> Vec<CellPatch> {
        let mut patches = Vec::new();
        patches_for(grid, effected, previous, &mut patches);
        patches
    }

    fn pulse(color: Color) -> CellEffect {
        CellEffect::Pulse {
            period_seconds: 2.0,
            color,
            strength: 1.0,
            target: BOTH,
        }
    }

    fn parsed(text: &str) -> CellEffect {
        CellEffectRegistry::default()
            .parse(text)
            .expect("the text is a valid effect")
    }

    #[test]
    fn the_shortcuts_match_the_text_defaults() {
        assert_eq!(
            CellEffect::flash(RED),
            parsed("flash period=1 color=#ff0000")
        );
        assert_eq!(
            CellEffect::pulse(BLUE),
            parsed("pulse period=1 color=#0000ff")
        );
        assert_eq!(
            CellEffect::wave(RED),
            parsed("wave speed=4 length=8 color=#ff0000")
        );
        assert_eq!(CellEffect::rainbow(), parsed("rainbow length=12"));
        assert_eq!(
            CellEffect::glyph_cycle(['a', 'b']),
            parsed("glyph_cycle glyphs=ab")
        );
        assert_eq!(
            CellEffect::ripple(Vec2::new(3.0, 4.0), BLUE),
            parsed("ripple center_x=3 center_y=4 color=#0000ff")
        );
        assert_eq!(CellEffect::blink(1.0), parsed("blink period=1"));
        assert_eq!(CellEffect::blink(0.5), parsed("blink period=0.5"));
        assert_eq!(
            CellEffect::Blink {
                period_seconds: 2.0,
                spread: 0.75
            },
            parsed("blink period=2 spread=0.75")
        );
    }

    #[test]
    fn a_blink_with_spread_blinks_cells_at_different_times() {
        let blink = CellEffect::Blink {
            period_seconds: 1.0,
            spread: 1.0,
        };
        let early = EffectContext {
            position: IVec2::ZERO,
            seconds: 0.0,
            hash: 0,
        };
        let late = EffectContext {
            hash: u32::MAX / 2 + 1,
            ..early
        };
        assert_eq!(blink.apply(plain_cell(), early), plain_cell());
        assert_eq!(blink.apply(plain_cell(), late).glyph(), ' ');
    }

    #[test]
    fn a_blink_shows_the_glyph_for_half_the_period_and_hides_it_for_the_rest() {
        let blink = CellEffect::blink(2.0);
        assert_eq!(blink.apply(plain_cell(), context(0, 0, 0.0)), plain_cell());
        assert_eq!(blink.apply(plain_cell(), context(0, 0, 0.9)), plain_cell());
        let hidden = blink.apply(plain_cell(), context(0, 0, 1.0));
        assert_eq!(hidden.glyph(), ' ');
        assert_eq!(hidden.foreground(), Color::BLACK);
        assert_eq!(hidden.background(), Color::BLACK);
        assert_eq!(blink.apply(plain_cell(), context(0, 0, 2.0)), plain_cell());
        assert_eq!(blink.apply(plain_cell(), context(5, 3, 3.5)).glyph(), ' ');
    }

    #[test]
    fn a_blink_with_a_bad_period_does_nothing() {
        for period in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            let blink = CellEffect::blink(period);
            assert_eq!(blink.apply(plain_cell(), context(0, 0, 0.7)), plain_cell());
        }
    }

    #[test]
    fn a_rectangle_makes_a_rectangle_zone_and_effects_come_from_any_collection() {
        let rectangle = CellRectangle::new(2, 3, 10, 1);
        let zone = CellEffectZone::new(rectangle, [CellEffect::flash(RED)]);
        assert_eq!(zone.shape(), &ZoneShape::Rectangle(rectangle));
        assert_eq!(zone.effects(), [CellEffect::flash(RED)]);
        assert_eq!(zone.lifetime_seconds(), None);
    }

    fn zone_world(lifetime_seconds: f32, paused: bool, clock_seconds: f32) -> (World, Entity) {
        let mut world = World::new();
        let mut clock = TweenClock::default();
        clock.seek(clock_seconds).unwrap();
        let mut zone = CellEffectZone::new(CellRectangle::new(0, 0, 1, 1), [pulse(RED)])
            .with_start_seconds(1.0)
            .with_lifetime_seconds(lifetime_seconds);
        zone.set_paused(paused);
        let entity = world.spawn((zone, clock)).id();
        (world, entity)
    }

    fn zone_survives(lifetime_seconds: f32, paused: bool, clock_seconds: f32) -> bool {
        use bevy::ecs::system::RunSystemOnce;

        let (mut world, entity) = zone_world(lifetime_seconds, paused, clock_seconds);
        world.run_system_once(end_finished_zones).unwrap();
        world.get_entity(entity).is_ok()
    }

    #[test]
    fn a_zone_despawns_when_its_clock_reaches_start_plus_lifetime() {
        assert!(zone_survives(0.5, false, 1.4));
        assert!(!zone_survives(0.5, false, 1.5));
        assert!(!zone_survives(0.5, false, 3.0));
    }

    #[test]
    fn a_paused_zone_does_not_end() {
        assert!(zone_survives(0.5, true, 3.0));
    }

    #[test]
    fn a_negative_or_non_finite_lifetime_ends_the_zone_at_its_start() {
        assert!(zone_survives(-2.0, false, 0.9));
        assert!(!zone_survives(-2.0, false, 1.0));
        assert!(!zone_survives(f32::NAN, false, 1.0));
    }

    fn restart_world(shape: CellRectangle) -> (World, Entity) {
        let mut world = World::new();
        let zone = CellEffectZone::new(shape, [CellEffect::blink(0.5)]);
        let entity = world.spawn((zone, TweenClock::default())).id();
        (world, entity)
    }

    fn run_restart(world: &mut World, clock_seconds: f32) {
        use bevy::ecs::system::RunSystemOnce;

        let mut clocks = world.query::<&mut TweenClock>();
        for mut clock in clocks.iter_mut(world) {
            clock.seek(clock_seconds).unwrap();
        }
        world.run_system_once(restart_zones).unwrap();
    }

    fn start_of(world: &World, entity: Entity) -> f32 {
        world.get::<CellEffectZone>(entity).unwrap().start_seconds()
    }

    #[test]
    fn a_zone_that_goes_from_empty_to_shown_restarts_at_the_clock_time() {
        let (mut world, entity) = restart_world(CellRectangle::new(0, 0, 0, 0));
        run_restart(&mut world, 1.0);
        assert_eq!(start_of(&world, entity), 0.0);
        world
            .get_mut::<CellEffectZone>(entity)
            .unwrap()
            .set_shape(CellRectangle::new(2, 1, 5, 1));
        run_restart(&mut world, 2.5);
        assert_eq!(start_of(&world, entity), 2.5);
        // Staying shown does not restart it again.
        run_restart(&mut world, 3.5);
        assert_eq!(start_of(&world, entity), 2.5);
    }

    #[test]
    fn a_zone_that_is_shown_at_spawn_does_not_restart() {
        let (mut world, entity) = restart_world(CellRectangle::new(0, 0, 3, 1));
        run_restart(&mut world, 4.0);
        assert_eq!(start_of(&world, entity), 0.0);
    }

    #[test]
    fn a_zone_loaded_from_a_savestate_does_not_restart_while_shown() {
        use bevy::reflect::FromReflect;

        let (mut world, entity) = restart_world(CellRectangle::new(0, 0, 0, 0));
        run_restart(&mut world, 1.0);
        world
            .get_mut::<CellEffectZone>(entity)
            .unwrap()
            .set_shape(CellRectangle::new(0, 0, 3, 1));
        // The flags are not saved, so a copy made through reflection starts without them.
        let original = world.get::<CellEffectZone>(entity).unwrap().clone();
        let loaded = CellEffectZone::from_reflect(&original).unwrap();
        let mut load_world = World::new();
        let loaded_entity = load_world.spawn((loaded, TweenClock::default())).id();
        run_restart(&mut load_world, 6.0);
        assert_eq!(start_of(&load_world, loaded_entity), 0.0);
    }

    #[test]
    fn setting_an_equal_shape_keeps_the_shape_and_a_new_shape_replaces_it() {
        let shape = CellRectangle::new(1, 1, 2, 2);
        let mut zone = CellEffectZone::new(shape, [CellEffect::blink(0.5)]);
        zone.set_shape(shape);
        assert_eq!(zone.shape().bounds(), shape);
        let other = CellRectangle::new(0, 0, 1, 1);
        zone.set_shape(other);
        assert_eq!(zone.shape().bounds(), other);
    }

    #[test]
    fn is_shape_compares_structurally() {
        let rectangle = CellRectangle::new(1, 1, 2, 2);
        let zone = CellEffectZone::new(rectangle, [CellEffect::blink(0.5)]);
        assert!(zone.is_shape(rectangle));
        assert!(zone.is_shape(ZoneShape::Rectangle(rectangle)));
        assert!(!zone.is_shape(CellRectangle::new(0, 0, 2, 2)));
        assert!(!zone.is_shape(FittedShape::oval(rectangle)));
        let same_cells = CellSet::from_shape(&rectangle_shape(rectangle));
        assert!(!zone.is_shape(same_cells));
    }

    fn rectangle_shape(rectangle: CellRectangle) -> FittedShape {
        FittedShape::new(rectangle, DistanceMeasure::Chebyshev)
    }

    #[test]
    fn try_cells_and_from_shape_agree_with_cells_and_new() {
        let shape = rectangle_shape(CellRectangle::new(1, 2, 3, 2));
        let zone_shape = ZoneShape::try_cells(&shape).unwrap();
        assert_eq!(zone_shape, ZoneShape::cells(&shape));
        let effects = [CellEffect::blink(0.5)];
        assert_eq!(
            CellEffectZone::from_shape(&shape, effects.clone()),
            CellEffectZone::new(ZoneShape::cells(&shape), effects)
        );
    }

    #[test]
    fn try_cells_reports_bounds_too_large_for_memory() {
        let huge = FittedShape::oval(CellRectangle::new(0, 0, u32::MAX, u32::MAX));
        assert!(ZoneShape::try_cells(&huge).is_err());
    }

    fn changed_zones(world: &mut World, detector: bevy::ecs::system::SystemId<(), usize>) -> usize {
        world.run_system(detector).unwrap()
    }

    fn count_changed_zones(zones: Query<Entity, Changed<CellEffectZone>>) -> usize {
        zones.iter().count()
    }

    fn set_through_writer(world: &mut World, shape: CellRectangle) -> bool {
        use bevy::ecs::system::RunSystemOnce;

        world
            .run_system_once(move |mut zones: Query<CellEffectZoneWriter>| {
                zones
                    .iter_mut()
                    .map(|mut zone| zone.set_shape(shape))
                    .collect::<Vec<_>>()
            })
            .unwrap()
            .into_iter()
            .all(|changed| changed)
    }

    #[test]
    fn the_writer_marks_the_zone_changed_only_for_a_different_shape() {
        let shape = CellRectangle::new(1, 1, 2, 2);
        let (mut world, entity) = restart_world(shape);
        let detector = world.register_system(count_changed_zones);
        // The first run sees the spawn.
        assert_eq!(changed_zones(&mut world, detector), 1);
        assert_eq!(changed_zones(&mut world, detector), 0);

        assert!(!set_through_writer(&mut world, shape));
        assert_eq!(changed_zones(&mut world, detector), 0);

        let other = CellRectangle::new(0, 0, 1, 1);
        assert!(set_through_writer(&mut world, other));
        assert_eq!(changed_zones(&mut world, detector), 1);
        let zone = world.get::<CellEffectZone>(entity).unwrap();
        assert!(zone.is_shape(other));
    }

    #[test]
    fn a_zone_set_from_empty_to_shown_through_the_writer_restarts() {
        let (mut world, entity) = restart_world(CellRectangle::new(0, 0, 0, 0));
        run_restart(&mut world, 1.0);
        assert!(set_through_writer(
            &mut world,
            CellRectangle::new(2, 1, 5, 1)
        ));
        run_restart(&mut world, 2.5);
        assert_eq!(start_of(&world, entity), 2.5);
    }

    #[test]
    fn restart_sets_the_start_to_the_clock_time_once() {
        let (mut world, entity) = restart_world(CellRectangle::new(0, 0, 3, 1));
        run_restart(&mut world, 1.0);
        world.get_mut::<CellEffectZone>(entity).unwrap().restart();
        run_restart(&mut world, 2.0);
        assert_eq!(start_of(&world, entity), 2.0);
        run_restart(&mut world, 3.0);
        assert_eq!(start_of(&world, entity), 2.0);
    }

    #[test]
    fn restart_does_not_revive_a_zone_past_its_end() {
        let mut world = World::new();
        let zone = CellEffectZone::new(CellRectangle::new(0, 0, 3, 1), [CellEffect::blink(0.5)])
            .with_lifetime_seconds(1.0);
        let entity = world.spawn((zone, TweenClock::default())).id();
        world.get_mut::<CellEffectZone>(entity).unwrap().restart();
        run_restart(&mut world, 1.5);
        assert_eq!(start_of(&world, entity), 0.0);
    }

    #[test]
    fn a_zone_saved_before_lifetimes_existed_loads_without_one() {
        use bevy::reflect::{
            FromReflect, TypeRegistry,
            serde::{TypedReflectDeserializer, TypedReflectSerializer},
        };
        use serde::de::DeserializeSeed;

        let mut registry = TypeRegistry::default();
        registry.register::<CellEffectZone>();
        let original = CellEffectZone::new(CellRectangle::new(0, 0, 2, 2), [pulse(RED)]);
        let full = ron::ser::to_string(&TypedReflectSerializer::new(&original, &registry))
            .expect("the zone serializes");
        let (old_shape, _) = full
            .split_once(",lifetime_seconds:")
            .expect("the lifetime is the last field");
        let old_text = format!("{old_shape})");
        let registration = registry
            .get(std::any::TypeId::of::<CellEffectZone>())
            .expect("the zone is registered");
        let mut deserializer = ron::de::Deserializer::from_str(&old_text).expect("the text is RON");
        let partial = TypedReflectDeserializer::new(registration, &registry)
            .deserialize(&mut deserializer)
            .expect("the old shape deserializes");
        let loaded =
            CellEffectZone::from_reflect(partial.as_ref()).expect("the lifetime takes its default");
        assert_eq!(loaded.lifetime_seconds(), None);
        assert_eq!(loaded, original);
    }

    #[test]
    fn a_wave_band_is_full_at_half_a_length_and_empty_at_the_start() {
        let wave = CellEffect::Wave {
            speed: 0.0,
            length: 8.0,
            direction_degrees: 0.0,
            color: RED,
            strength: 1.0,
            target: BOTH,
        };
        let at_start = wave.apply(plain_cell(), context(0, 5, 3.0));
        assert_eq!(at_start, plain_cell());
        let at_peak = wave.apply(plain_cell(), context(4, 5, 3.0));
        assert_color_close(at_peak.foreground(), RED);
        assert_color_close(at_peak.background(), RED);
        assert_eq!(at_peak.glyph(), 'a');
    }

    #[test]
    fn a_wave_travels_with_time_and_direction() {
        let moving = CellEffect::Wave {
            speed: 4.0,
            length: 8.0,
            direction_degrees: 0.0,
            color: RED,
            strength: 1.0,
            target: BOTH,
        };
        // After one second the start of the cycle moved from x 0 to x 4, so x 0 is the peak.
        let peak = moving.apply(plain_cell(), context(0, 0, 1.0));
        assert_color_close(peak.foreground(), RED);
        let downward = CellEffect::Wave {
            speed: 0.0,
            length: 8.0,
            direction_degrees: 90.0,
            color: RED,
            strength: 1.0,
            target: BOTH,
        };
        let peak = downward.apply(plain_cell(), context(9, 4, 0.0));
        assert_color_close(peak.foreground(), RED);
        let start = downward.apply(plain_cell(), context(4, 0, 0.0));
        assert_color_close(start.foreground(), Color::WHITE);
    }

    #[test]
    fn effects_with_bad_parameters_change_nothing() {
        let broken = [
            CellEffect::Wave {
                speed: 1.0,
                length: 0.0,
                direction_degrees: 0.0,
                color: RED,
                strength: 1.0,
                target: BOTH,
            },
            CellEffect::Wave {
                speed: f32::NAN,
                length: f32::INFINITY,
                direction_degrees: 0.0,
                color: RED,
                strength: 1.0,
                target: BOTH,
            },
            CellEffect::Pulse {
                period_seconds: -1.0,
                color: RED,
                strength: 1.0,
                target: BOTH,
            },
            CellEffect::Flash {
                period_seconds: 0.0,
                duty: 1.0,
                spread: 0.0,
                color: RED,
                target: BOTH,
            },
            CellEffect::Rainbow {
                speed: 1.0,
                length: f32::NAN,
                direction_degrees: 0.0,
                lightness: 0.8,
                chroma: 0.1,
                target: BOTH,
            },
            CellEffect::GlyphCycle {
                glyphs: Vec::new(),
                steps_per_second: 3.0,
                spread: 1.0,
            },
            CellEffect::Ripple {
                center: Vec2::ZERO,
                speed: 1.0,
                spacing: 0.0,
                width: 2.0,
                color: RED,
                strength: 1.0,
                target: BOTH,
            },
        ];
        for effect in broken {
            assert_eq!(
                effect.apply(plain_cell(), context(3, 3, 1.0)),
                plain_cell(),
                "{effect:?}"
            );
        }
    }

    #[test]
    fn a_pulse_follows_its_period() {
        let effect = pulse(RED);
        assert_eq!(effect.apply(plain_cell(), context(0, 0, 0.0)), plain_cell());
        let peak = effect.apply(plain_cell(), context(0, 0, 1.0));
        assert_color_close(peak.foreground(), RED);
        assert_color_close(peak.background(), RED);
        let repeated = effect.apply(plain_cell(), context(7, 7, 4.0));
        assert_color_close(repeated.foreground(), Color::WHITE);
        assert_color_close(repeated.background(), Color::BLACK);
    }

    #[test]
    fn a_pulse_of_strength_zero_or_below_changes_nothing() {
        let effect = CellEffect::Pulse {
            period_seconds: 2.0,
            color: RED,
            strength: -3.0,
            target: BOTH,
        };
        assert_eq!(effect.apply(plain_cell(), context(0, 0, 1.0)), plain_cell());
    }

    #[test]
    fn a_flash_lights_only_its_duty_of_the_period() {
        let flash = CellEffect::Flash {
            period_seconds: 1.0,
            duty: 0.25,
            spread: 0.0,
            color: RED,
            target: CellColorPart::Background,
        };
        let lit = flash.apply(plain_cell(), context(0, 0, 0.1));
        assert_eq!(lit.background(), RED);
        assert_eq!(lit.foreground(), Color::WHITE);
        assert_eq!(flash.apply(plain_cell(), context(0, 0, 0.5)), plain_cell());
        assert_eq!(
            flash.apply(plain_cell(), context(0, 0, 1.1)).background(),
            RED,
            "the second period lights again"
        );
    }

    #[test]
    fn a_flash_with_spread_starts_at_different_times_per_hash() {
        let flash = CellEffect::Flash {
            period_seconds: 1.0,
            duty: 0.1,
            spread: 1.0,
            color: RED,
            target: CellColorPart::Background,
        };
        let early = EffectContext {
            hash: 0,
            ..context(0, 0, 0.05)
        };
        let late = EffectContext {
            hash: u32::MAX / 2,
            ..context(0, 0, 0.05)
        };
        assert_eq!(flash.apply(plain_cell(), early).background(), RED);
        assert_eq!(flash.apply(plain_cell(), late), plain_cell());
    }

    #[test]
    fn a_rainbow_paints_the_foreground_the_background_or_both() {
        let rainbow = |target| CellEffect::Rainbow {
            speed: 0.0,
            length: 12.0,
            direction_degrees: 0.0,
            lightness: 0.8,
            chroma: 0.15,
            target,
        };
        let expected = oklch_in_srgb_gamut(0.8, 0.15, 90.0);
        let foreground = rainbow(CellColorPart::Foreground).apply(plain_cell(), context(3, 0, 0.0));
        assert_eq!(foreground.foreground(), expected);
        assert_eq!(foreground.background(), Color::BLACK);
        let background = rainbow(CellColorPart::Background).apply(plain_cell(), context(3, 0, 0.0));
        assert_eq!(background.background(), expected);
        assert_eq!(background.foreground(), Color::WHITE);
        let both = rainbow(BOTH).apply(plain_cell(), context(3, 0, 0.0));
        assert_eq!((both.foreground(), both.background()), (expected, expected));
    }

    #[test]
    fn each_color_effect_changes_only_the_part_its_target_names() {
        let effects = |target| {
            [
                CellEffect::Wave {
                    speed: 0.0,
                    length: 8.0,
                    direction_degrees: 0.0,
                    color: RED,
                    strength: 1.0,
                    target,
                },
                CellEffect::Pulse {
                    period_seconds: 2.0,
                    color: RED,
                    strength: 1.0,
                    target,
                },
                CellEffect::Flash {
                    period_seconds: 1.0,
                    duty: 1.0,
                    spread: 0.0,
                    color: RED,
                    target,
                },
                CellEffect::Ripple {
                    center: Vec2::ZERO,
                    speed: 0.0,
                    spacing: 10.0,
                    width: 2.0,
                    color: RED,
                    strength: 1.0,
                    target,
                },
            ]
        };
        // Wave peaks at x 4, pulse at 1 s, flash is lit from 0, and the ripple ring is at x 10.
        let moments = [(4, 1.0), (0, 1.0), (0, 0.0), (10, 0.0)];
        for (target, foreground_changes, background_changes) in [
            (CellColorPart::Foreground, true, false),
            (CellColorPart::Background, false, true),
            (BOTH, true, true),
        ] {
            for (effect, (x, seconds)) in effects(target).iter().zip(moments) {
                let result = effect.apply(plain_cell(), context(x, 0, seconds));
                assert_eq!(
                    result.foreground() != Color::WHITE,
                    foreground_changes,
                    "{effect:?}"
                );
                assert_eq!(
                    result.background() != Color::BLACK,
                    background_changes,
                    "{effect:?}"
                );
            }
        }
    }

    #[test]
    fn text_without_a_target_keeps_the_look_each_effect_had_before_targets() {
        let registry = CellEffectRegistry::default();
        let cell = plain_cell();
        let red = RED;
        // A tint with no target changed both colors, a flash only the background, and a rainbow
        // only the foreground.
        let wave = registry
            .parse("wave speed=0 length=8 color=#ff0000")
            .unwrap();
        let tinted = wave.apply(cell, context(4, 0, 0.0));
        assert_color_close(tinted.foreground(), red);
        assert_color_close(tinted.background(), red);
        let pulse = registry.parse("pulse period=2 color=#ff0000").unwrap();
        let tinted = pulse.apply(cell, context(0, 0, 1.0));
        assert_color_close(tinted.foreground(), red);
        assert_color_close(tinted.background(), red);
        let ripple = registry
            .parse("ripple center_x=0 center_y=0 speed=0 spacing=10 width=2 color=#ff0000")
            .unwrap();
        let tinted = ripple.apply(cell, context(10, 0, 0.0));
        assert_color_close(tinted.foreground(), red);
        assert_color_close(tinted.background(), red);
        let flash = registry
            .parse("flash period=1 duty=1 spread=0 color=#ff0000")
            .unwrap();
        let lit = flash.apply(cell, context(0, 0, 0.0));
        assert_eq!(lit.foreground(), Color::WHITE);
        assert_color_close(lit.background(), red);
        let rainbow = registry.parse("rainbow length=12 speed=0").unwrap();
        let painted = rainbow.apply(cell, context(3, 0, 0.0));
        assert_eq!(painted.foreground(), oklch_in_srgb_gamut(0.8, 0.15, 90.0));
        assert_eq!(painted.background(), Color::BLACK);
    }

    #[test]
    fn a_rainbow_with_an_overflowing_phase_changes_nothing() {
        let rainbow = |speed, length| CellEffect::Rainbow {
            speed,
            length,
            direction_degrees: 0.0,
            lightness: 0.8,
            chroma: 0.15,
            target: CellColorPart::Foreground,
        };
        for effect in [rainbow(1.0, 1.0e-30), rainbow(f32::MAX, 1.0e-3)] {
            assert_eq!(
                effect.apply(plain_cell(), context(5, 0, 1.0e30)),
                plain_cell()
            );
        }
    }

    #[test]
    fn a_rainbow_hue_wraps_around_after_one_length() {
        let rainbow = CellEffect::Rainbow {
            speed: 0.0,
            length: 12.0,
            direction_degrees: 0.0,
            lightness: 0.8,
            chroma: 0.15,
            target: CellColorPart::Foreground,
        };
        let first = rainbow.apply(plain_cell(), context(2, 0, 0.0));
        let one_length_on = rainbow.apply(plain_cell(), context(14, 0, 0.0));
        assert_color_close(first.foreground(), one_length_on.foreground());
    }

    #[test]
    fn a_glyph_cycle_steps_through_its_list() {
        let cycle = CellEffect::GlyphCycle {
            glyphs: vec!['x', 'y', 'z'],
            steps_per_second: 1.0,
            spread: 0.0,
        };
        let glyph_at = |seconds| cycle.apply(plain_cell(), context(0, 0, seconds)).glyph();
        assert_eq!(glyph_at(0.0), 'x');
        assert_eq!(glyph_at(1.5), 'y');
        assert_eq!(glyph_at(2.99), 'z');
        assert_eq!(glyph_at(3.2), 'x');
    }

    #[test]
    fn a_glyph_cycle_keeps_colors_and_runs_backward_when_negative() {
        let cycle = CellEffect::GlyphCycle {
            glyphs: vec!['x', 'y', 'z'],
            steps_per_second: -1.0,
            spread: 0.0,
        };
        let result = cycle.apply(plain_cell(), context(0, 0, 0.5));
        assert_eq!(result.glyph(), 'z');
        assert_eq!(result.foreground(), Color::WHITE);
        assert_eq!(result.background(), Color::BLACK);
    }

    #[test]
    fn a_glyph_cycle_scatters_its_start_by_hash() {
        let cycle = CellEffect::GlyphCycle {
            glyphs: vec!['x', 'y', 'z', 'w'],
            steps_per_second: 0.0,
            spread: 1.0,
        };
        let at = |hash| {
            cycle
                .apply(
                    plain_cell(),
                    EffectContext {
                        hash,
                        ..context(0, 0, 0.0)
                    },
                )
                .glyph()
        };
        assert_eq!(at(0), 'x');
        assert_eq!(at(u32::MAX), 'w');
    }

    #[test]
    fn a_ripple_is_full_on_a_ring_and_fades_to_its_width() {
        let ripple = CellEffect::Ripple {
            center: Vec2::ZERO,
            speed: 0.0,
            spacing: 10.0,
            width: 2.0,
            color: RED,
            strength: 1.0,
            target: BOTH,
        };
        let on_ring = ripple.apply(plain_cell(), context(10, 0, 0.0));
        assert_color_close(on_ring.foreground(), RED);
        let half = ripple.apply(plain_cell(), context(11, 0, 0.0));
        let expected = plain_cell().foreground().mix_perceptual(&RED, 0.5);
        assert_color_close(half.foreground(), expected);
        assert_eq!(
            ripple.apply(plain_cell(), context(5, 0, 0.0)),
            plain_cell(),
            "halfway between rings is outside both"
        );
    }

    #[test]
    fn a_ripple_ring_moves_outward_with_time() {
        let ripple = CellEffect::Ripple {
            center: Vec2::new(2.0, 2.0),
            speed: 3.0,
            spacing: 100.0,
            width: 1.0,
            color: RED,
            strength: 1.0,
            target: BOTH,
        };
        let on_ring = ripple.apply(plain_cell(), context(8, 2, 2.0));
        assert_color_close(on_ring.foreground(), RED);
        assert_eq!(ripple.apply(plain_cell(), context(8, 2, 0.0)), plain_cell());
    }

    #[test]
    fn effects_apply_in_list_order() {
        let zone_effects = |first, second| vec![pulse(first), pulse(second)];
        let apply_all = |effects: &[CellEffect]| {
            effects.iter().fold(plain_cell(), |cell, effect| {
                effect.apply(cell, context(0, 0, 1.0))
            })
        };
        let red_then_blue = apply_all(&zone_effects(RED, BLUE));
        let blue_then_red = apply_all(&zone_effects(BLUE, RED));
        assert_color_close(red_then_blue.foreground(), BLUE);
        assert_color_close(blue_then_red.foreground(), RED);
    }

    #[test]
    fn a_zone_with_two_effects_runs_both_on_each_cell() {
        let grid = TerminalGrid::new(3, 1, plain_cell());
        let zone = CellEffectZone::new(
            ZoneShape::Rectangle(CellRectangle::new(0, 0, 3, 1)),
            vec![
                pulse(RED),
                CellEffect::GlyphCycle {
                    glyphs: vec!['q'],
                    steps_per_second: 1.0,
                    spread: 0.0,
                },
            ],
        );
        let effected = effected_cells(
            &grid,
            None,
            &[ActiveZone {
                zone: &zone,
                seconds: 1.0,
            }],
        );
        assert_eq!(effected.indices().len(), 3);
        for (_, cell) in effected.iter() {
            assert_eq!(cell.glyph(), 'q');
            assert_color_close(cell.foreground(), RED);
        }
    }

    #[test]
    fn the_hash_is_stable_and_depends_on_position_and_seed() {
        let position = IVec2::new(7, -3);
        assert_eq!(cell_hash(position, 5), cell_hash(position, 5));
        assert_ne!(cell_hash(position, 5), cell_hash(position, 6));
        assert_ne!(
            cell_hash(IVec2::new(1, 0), 0),
            cell_hash(IVec2::new(0, 1), 0)
        );
        assert_ne!(
            cell_hash(IVec2::new(0, 0), 0),
            cell_hash(IVec2::new(1, 0), 0)
        );
    }

    #[test]
    fn hashes_map_into_zero_up_to_one_and_spread_out() {
        let mut total = 0.0_f32;
        for y in 0..100 {
            for x in 0..100 {
                let unit = hash_to_unit(cell_hash(IVec2::new(x, y), 1));
                assert!((0.0..1.0).contains(&unit), "{unit}");
                total += unit;
            }
        }
        let mean = total / 10_000.0;
        assert!((mean - 0.5).abs() < 0.05, "mean {mean}");
        assert_eq!(hash_to_unit(0), 0.0);
        assert!(hash_to_unit(u32::MAX) < 1.0);
    }

    #[test]
    #[allow(deprecated, reason = "the old Circle variant must keep working")]
    fn shapes_cover_their_cells_and_shift() {
        let rectangle = ZoneShape::Rectangle(CellRectangle::new(2, 1, 2, 2));
        assert!(rectangle.contains(IVec2::new(3, 2)));
        assert!(!rectangle.contains(IVec2::new(4, 2)));
        let moved = rectangle.shifted_by(IVec2::new(-2, 5));
        assert!(moved.contains(IVec2::new(1, 7)));
        let circle = ZoneShape::Circle {
            center: IVec2::new(4, 4),
            radius: 0.0,
            cell_aspect: 1.0,
        };
        assert!(circle.contains(IVec2::new(4, 4)));
        assert!(!circle.contains(IVec2::new(5, 4)));
        assert_eq!(
            ZoneShape::Rectangle(CellRectangle::new(i32::MAX, 0, 1, 1))
                .shifted_by(IVec2::new(5, 0)),
            ZoneShape::Rectangle(CellRectangle::new(i32::MAX, 0, 1, 1))
        );
    }

    #[test]
    fn a_map_anchored_zone_converts_map_cells_to_grid_cells() {
        let grid = TerminalGrid::new(10, 10, plain_cell());
        let zone = CellEffectZone::new(
            ZoneShape::Rectangle(CellRectangle::new(102, 51, 2, 2)),
            vec![pulse(RED)],
        )
        .with_map_anchored(true);
        let active = [ActiveZone {
            zone: &zone,
            seconds: 1.0,
        }];
        let anchored = effected_cells(&grid, Some(IVec2::new(100, 50)), &active);
        assert_eq!(anchored.indices(), [12, 13, 22, 23]);
        let scrolled = effected_cells(&grid, Some(IVec2::new(101, 50)), &active);
        assert_eq!(
            scrolled.indices(),
            [11, 12, 21, 22],
            "the zone moved left with the map"
        );
        let without_view = effected_cells(&grid, None, &active);
        assert!(
            without_view.indices().is_empty(),
            "without a map view the shape is in grid cells, far outside this grid"
        );
        assert_eq!(
            map_cell(IVec2::new(2, 1), IVec2::new(100, 50)),
            IVec2::new(102, 51)
        );
    }

    #[test]
    fn effects_see_map_positions_in_anchored_zones() {
        let grid = TerminalGrid::new(4, 1, plain_cell());
        let zone = CellEffectZone::new(
            ZoneShape::Rectangle(CellRectangle::new(1000, 0, 4, 1)),
            vec![CellEffect::GlyphCycle {
                glyphs: vec!['0', '1', '2', '3'],
                steps_per_second: 0.0,
                spread: 0.0,
            }],
        )
        .with_map_anchored(true)
        .with_hash_seed(3);
        let active = [ActiveZone {
            zone: &zone,
            seconds: 0.0,
        }];
        let at_origin = effected_cells(&grid, Some(IVec2::new(1000, 0)), &active);
        assert_eq!(at_origin.indices().len(), 4);
        let hash_zone = |origin_x| {
            let position = map_cell(IVec2::new(0, 0), IVec2::new(origin_x, 0));
            cell_hash(position, 3)
        };
        assert_eq!(hash_zone(1000), cell_hash(IVec2::new(1000, 0), 3));
    }

    #[test]
    fn zones_start_in_the_zone_shape_only_inside_the_grid() {
        let grid = TerminalGrid::new(2, 2, plain_cell());
        let zone = CellEffectZone::new(
            ZoneShape::Rectangle(CellRectangle::new(-5, -5, 100, 100)),
            vec![pulse(RED)],
        );
        let effected = effected_cells(
            &grid,
            None,
            &[ActiveZone {
                zone: &zone,
                seconds: 1.0,
            }],
        );
        assert_eq!(effected.indices().len(), 4);
    }

    #[test]
    fn removing_a_zone_restores_the_plain_cells() {
        let (font, mut atlas) = roomy_test_font_with_atlas(&[Some('a'), Some('b'), Some('?')], '?');
        let grid = TerminalGrid::new(4, 1, plain_cell());
        let mut data = pack_cells(grid.cells(), 4, &font, &mut atlas);
        let plain_data = data.clone();
        let zone = CellEffectZone::new(
            ZoneShape::Rectangle(CellRectangle::new(1, 0, 2, 1)),
            vec![pulse(RED)],
        );
        let effected = effected_cells(
            &grid,
            None,
            &[ActiveZone {
                zone: &zone,
                seconds: 1.0,
            }],
        );
        let mut write = |patches: Vec<CellPatch>| {
            for patch in patches {
                rewrite_cell(&mut data, patch.index, &patch.cell, None, &font, &mut atlas);
            }
        };
        write(patches_of(&grid, &effected, &[]));
        let indices = effected.indices().to_vec();
        assert_eq!(indices, vec![1, 2]);
        write(patches_of(&grid, &EffectedLayer::default(), &indices));
        assert_eq!(data, plain_data);
        assert_eq!(grid.cells(), &[plain_cell(); 4]);
    }

    #[test]
    fn effected_cells_differ_from_plain_only_inside_the_shape() {
        let (font, mut atlas) = roomy_test_font_with_atlas(&[Some('a'), Some('b'), Some('?')], '?');
        let grid = TerminalGrid::new(4, 1, plain_cell());
        let mut data = pack_cells(grid.cells(), 4, &font, &mut atlas);
        let plain_data = data.clone();
        let zone = CellEffectZone::new(
            ZoneShape::Rectangle(CellRectangle::new(1, 0, 2, 1)),
            vec![pulse(RED)],
        );
        let effected = effected_cells(
            &grid,
            None,
            &[ActiveZone {
                zone: &zone,
                seconds: 1.0,
            }],
        );
        for patch in patches_of(&grid, &effected, &[]) {
            rewrite_cell(&mut data, patch.index, &patch.cell, None, &font, &mut atlas);
        }
        let differing: Vec<usize> = data
            .chunks(CELL_BYTES)
            .zip(plain_data.chunks(CELL_BYTES))
            .enumerate()
            .filter(|(_, (now, then))| now != then)
            .map(|(index, _)| index)
            .collect();
        assert_eq!(differing, vec![1, 2]);
    }

    #[test]
    fn cells_that_left_the_shape_are_restored_and_resized_grids_are_safe() {
        let grid = TerminalGrid::new(2, 1, plain_cell());
        let zone = CellEffectZone::new(
            ZoneShape::Rectangle(CellRectangle::new(1, 0, 1, 1)),
            vec![pulse(RED)],
        );
        let effected = effected_cells(
            &grid,
            None,
            &[ActiveZone {
                zone: &zone,
                seconds: 1.0,
            }],
        );
        let patches = patches_of(&grid, &effected, &[0, 1, 9]);
        let indices: Vec<usize> = patches.iter().map(|patch| patch.index).collect();
        assert_eq!(
            indices,
            vec![1, 0],
            "index 9 is past the grid and is dropped"
        );
    }

    #[test]
    fn a_failed_patch_remembers_the_old_and_the_new_cells() {
        assert_eq!(union_sorted(&[1, 4, 6], &[2, 4, 9]), vec![1, 2, 4, 6, 9]);
        assert_eq!(union_sorted(&[], &[3]), vec![3]);
        assert_eq!(union_sorted(&[3], &[]), vec![3]);
        assert!(union_sorted(&[], &[]).is_empty());
    }

    #[test]
    fn a_reused_layer_forgets_its_old_cells_and_keeps_its_buffers() {
        let big = TerminalGrid::new(4, 4, plain_cell());
        let small = TerminalGrid::new(2, 1, plain_cell());
        let everything = CellEffectZone::new(
            ZoneShape::Rectangle(CellRectangle::new(0, 0, 9, 9)),
            vec![pulse(RED)],
        );
        let active = [ActiveZone {
            zone: &everything,
            seconds: 1.0,
        }];
        let mut layer = EffectedLayer::default();
        layer.compute(&big, None, active);
        assert_eq!(layer.indices().len(), 16);
        layer.compute(&small, None, active);
        assert_eq!(layer.indices(), [0, 1]);
        assert!(!layer.contains(5), "cells of the bigger grid are gone");
        layer.compute(&small, None, []);
        assert!(layer.indices().is_empty());
    }

    #[test]
    fn zone_order_decides_the_application_order_not_the_entity() {
        let mut world = World::new();
        let grid = world.spawn_empty().id();
        let first = world.spawn_empty().id();
        let second = world.spawn_empty().id();
        let (low_entity, high_entity) = if first < second {
            (first, second)
        } else {
            (second, first)
        };
        let entry = |zone, order| ActiveEntry {
            grid,
            order,
            zone,
            seconds: 1.0,
        };
        let mut entries = [entry(low_entity, 5), entry(high_entity, -5)];
        sort_active_entries(&mut entries);
        assert_eq!(entries[0].zone, high_entity);
        assert_eq!(entries[1].zone, low_entity);
        let mut tied = [entry(high_entity, 0), entry(low_entity, 0)];
        sort_active_entries(&mut tied);
        assert_eq!(
            tied[0].zone, low_entity,
            "equal orders fall back to the entity"
        );

        let grid_cells = TerminalGrid::new(1, 1, plain_cell());
        let paint = |color, order| {
            CellEffectZone::new(
                ZoneShape::Rectangle(CellRectangle::new(0, 0, 1, 1)),
                vec![pulse(color)],
            )
            .with_order(order)
        };
        let blue_last = paint(BLUE, 1);
        let red_first = paint(RED, 0);
        let mut layer = EffectedLayer::default();
        layer.compute(
            &grid_cells,
            None,
            [&red_first, &blue_last].map(|zone| ActiveZone { zone, seconds: 1.0 }),
        );
        let (_, cell) = layer.iter().next().unwrap();
        assert_color_close(cell.foreground(), BLUE);
    }

    fn drawn_row_with_zone(start_seconds: f32, clock_seconds: f32) -> Vec<Cell> {
        use bevy::ecs::system::RunSystemOnce;

        let mut world = World::new();
        let layer = world.spawn_empty().id();
        let mut clock = TweenClock::default();
        clock.seek(clock_seconds).unwrap();
        let zone = CellEffectZone::new(
            ZoneShape::Rectangle(CellRectangle::new(0, 0, 1, 1)),
            vec![pulse(RED)],
        )
        .with_start_seconds(start_seconds);
        world.spawn((zone, clock, ChildOf(layer)));
        let grid = TerminalGrid::new(3, 1, plain_cell());
        let store = CellEffects::default();
        world
            .run_system_once(move |zones: Query<CellEffectZoneData>| {
                drawn_cells(&zones, &store, layer, &grid, None, 0, 0, 3)
            })
            .unwrap()
            .unwrap()
    }

    #[test]
    fn drawn_cells_include_the_effects_cells_carry() {
        use bevy::ecs::system::RunSystemOnce;

        let mut world = World::new();
        let layer = world.spawn_empty().id();
        let mut store = CellEffects::default();
        let id = store.add(foreground_pulse(RED));
        store.clock.seek(1.0).unwrap();
        let grid = grid_with_effect_cell(id);
        let cells = world
            .run_system_once(move |zones: Query<CellEffectZoneData>| {
                drawn_cells(&zones, &store, layer, &grid, None, 0, 0, 3)
            })
            .unwrap()
            .unwrap();
        assert_eq!(cells[0], plain_cell());
        assert_color_close(cells[1].foreground(), RED);
        assert_eq!(cells[1].effect(), Some(id), "the cell keeps its id");
    }

    #[test]
    fn drawn_cells_show_the_effect_inside_a_zone_and_plain_cells_outside() {
        let cells = drawn_row_with_zone(0.0, 1.0);
        assert_color_close(cells[0].foreground(), RED);
        assert_eq!(cells[1], plain_cell());
        assert_eq!(cells[2], plain_cell());
    }

    #[test]
    fn drawn_cells_are_plain_before_the_zone_starts() {
        let cells = drawn_row_with_zone(5.0, 1.0);
        assert!(cells.iter().all(|cell| *cell == plain_cell()));
    }

    #[test]
    fn the_registry_builds_each_built_in_effect() {
        let registry = CellEffectRegistry::default();
        let wave = registry.parse("wave speed=2 length=8").unwrap();
        assert_eq!(
            wave,
            CellEffect::Wave {
                speed: 2.0,
                length: 8.0,
                direction_degrees: 0.0,
                color: Color::WHITE,
                strength: 1.0,
                target: BOTH,
            }
        );
        assert!(matches!(
            registry.parse("pulse period=3 color=#ff0000").unwrap(),
            CellEffect::Pulse { period_seconds, color, .. }
                if period_seconds == 3.0 && color == RED
        ));
        assert!(matches!(
            registry.parse("flash period=1.5 duty=0.5").unwrap(),
            CellEffect::Flash { duty, spread, target: CellColorPart::Background, .. }
                if duty == 0.5 && spread == 1.0
        ));
        assert!(matches!(
            registry.parse("rainbow length=6 target=background").unwrap(),
            CellEffect::Rainbow { length, target: CellColorPart::Background, .. } if length == 6.0
        ));
        assert!(matches!(
            registry.parse("rainbow length=6").unwrap(),
            CellEffect::Rainbow {
                target: CellColorPart::Foreground,
                ..
            }
        ));
        assert_eq!(
            registry.parse("glyph_cycle glyphs=.:# rate=2").unwrap(),
            CellEffect::GlyphCycle {
                glyphs: vec!['.', ':', '#'],
                steps_per_second: 2.0,
                spread: 1.0,
            }
        );
        assert!(matches!(
            registry.parse("ripple center_x=3 center_y=-4").unwrap(),
            CellEffect::Ripple { center, .. } if center == Vec2::new(3.0, -4.0)
        ));
    }

    #[test]
    fn the_registry_ignores_extra_spaces() {
        let registry = CellEffectRegistry::default();
        assert_eq!(
            registry.parse("  wave   length=8  speed=2 ").unwrap(),
            registry.parse("wave speed=2 length=8").unwrap()
        );
    }

    #[test]
    fn the_registry_reports_typed_errors() {
        let registry = CellEffectRegistry::default();
        assert_eq!(registry.parse("").unwrap_err(), CellEffectParseError::Empty);
        assert_eq!(
            registry.parse("   ").unwrap_err(),
            CellEffectParseError::Empty
        );
        assert_eq!(
            registry.parse("sparkle speed=1").unwrap_err(),
            CellEffectParseError::UnknownEffect {
                name: "sparkle".to_owned()
            }
        );
        assert_eq!(
            registry
                .parse("wave speed=2 length=8 wobble=1")
                .unwrap_err(),
            CellEffectParseError::UnknownParameter {
                effect: "wave",
                parameter: "wobble".to_owned()
            }
        );
        assert_eq!(
            registry.parse("wave speed=fast length=8").unwrap_err(),
            CellEffectParseError::BadValue {
                effect: "wave",
                parameter: "speed",
                text: "fast".to_owned(),
                expected: "a finite number"
            }
        );
        assert_eq!(
            registry.parse("wave speed=2").unwrap_err(),
            CellEffectParseError::MissingValue {
                effect: "wave",
                parameter: "length"
            }
        );
        assert_eq!(
            registry.parse("wave speed= length=8").unwrap_err(),
            CellEffectParseError::MissingValue {
                effect: "wave",
                parameter: "speed"
            }
        );
        assert_eq!(
            registry.parse("wave speed length=8").unwrap_err(),
            CellEffectParseError::MissingValue {
                effect: "wave",
                parameter: "speed"
            }
        );
        assert_eq!(
            registry.parse("wave speed=2 length=8 speed=3").unwrap_err(),
            CellEffectParseError::DuplicateParameter {
                effect: "wave",
                parameter: "speed"
            }
        );
    }

    #[test]
    fn the_registry_rejects_values_of_the_wrong_kind() {
        let registry = CellEffectRegistry::default();
        for text in [
            "wave speed=inf length=8",
            "wave speed=NaN length=8",
            "wave speed=1 length=8 color=red",
            "wave speed=1 length=8 color=#12",
            "rainbow length=8 target=middle",
            "flash period=1 target=yes",
        ] {
            assert!(
                matches!(
                    registry.parse(text),
                    Err(CellEffectParseError::BadValue { .. })
                ),
                "{text}"
            );
        }
        assert!(
            CellEffectParseError::Empty.to_string().contains("empty"),
            "errors have readable messages"
        );
    }

    #[test]
    fn registering_replaces_an_effect_with_the_same_name() {
        fn build_flat(_parameters: &EffectParameters) -> CellEffect {
            CellEffect::GlyphCycle {
                glyphs: vec!['!'],
                steps_per_second: 0.0,
                spread: 0.0,
            }
        }
        let mut registry = CellEffectRegistry::default();
        registry.register(EffectSpecification {
            name: "wave",
            parameters: &[],
            build: build_flat,
        });
        assert!(matches!(
            registry.parse("wave").unwrap(),
            CellEffect::GlyphCycle { .. }
        ));
        assert!(registry.parse("wave speed=1").is_err());
    }

    #[test]
    fn the_registry_reads_the_target_of_every_color_effect() {
        let registry = CellEffectRegistry::default();
        let targets = [
            ("foreground", CellColorPart::Foreground),
            ("background", CellColorPart::Background),
            ("both", BOTH),
        ];
        for (text, expected) in targets {
            for effect in [
                "wave speed=1 length=4",
                "pulse period=2",
                "flash period=1",
                "rainbow length=6",
                "ripple center_x=0 center_y=0",
            ] {
                let parsed = registry.parse(&format!("{effect} target={text}")).unwrap();
                let actual = match parsed {
                    CellEffect::Wave { target, .. }
                    | CellEffect::Pulse { target, .. }
                    | CellEffect::Flash { target, .. }
                    | CellEffect::Rainbow { target, .. }
                    | CellEffect::Ripple { target, .. } => target,
                    CellEffect::GlyphCycle { .. } | CellEffect::Blink { .. } => {
                        unreachable!("not in the list")
                    }
                };
                assert_eq!(actual, expected, "{effect} target={text}");
            }
        }
        assert!(matches!(
            registry.parse("glyph_cycle glyphs=ab target=both"),
            Err(CellEffectParseError::UnknownParameter { .. })
        ));
    }

    fn effect_cell_with(id: CellEffectId) -> Cell {
        plain_cell().with_effect(id)
    }

    fn foreground_pulse(color: Color) -> CellEffect {
        CellEffect::Pulse {
            period_seconds: 2.0,
            color,
            strength: 1.0,
            target: CellColorPart::Foreground,
        }
    }

    #[test]
    fn adding_an_equal_effect_gives_back_the_same_id() {
        let mut store = CellEffects::default();
        let red = store.add(pulse(RED));
        let blue = store.add(pulse(BLUE));
        assert_ne!(red, blue);
        assert_eq!(store.add(pulse(RED)), red);
        assert_eq!(store.add(pulse(BLUE)), blue);
        assert_eq!(store.effects.len(), 2);
        assert_eq!(store.get(red), Some(&pulse(RED)));
        assert_eq!(store.get(blue), Some(&pulse(BLUE)));
    }

    #[test]
    fn the_index_catches_up_with_effects_stored_without_it() {
        let mut store = CellEffects {
            effects: vec![pulse(RED), pulse(BLUE)],
            ..CellEffects::default()
        };
        assert!(store.is_stored(&pulse(BLUE)));
        assert_eq!(store.add(pulse(BLUE)).index(), 1);
        assert_eq!(store.add(pulse(RED)).index(), 0);
        assert_eq!(store.effects.len(), 2);
        // A load that replaced the effects with a different number must not leave a stale index.
        store.effects = vec![pulse(BLUE), pulse(RED), pulse(Color::WHITE)];
        assert_eq!(store.add(pulse(RED)).index(), 1);
        assert_eq!(store.add(pulse(BLUE)).index(), 0);
        assert!(!store.is_stored(&pulse(Color::BLACK)));
        assert_eq!(store.effects.len(), 3);
    }

    #[test]
    fn a_full_store_logs_once_and_hands_out_the_inert_id() {
        let mut store = CellEffects {
            effects: (0..CellEffects::MAXIMUM_EFFECTS)
                .map(|index| CellEffect::Pulse {
                    period_seconds: index as f32 + 1.0,
                    color: RED,
                    strength: 1.0,
                    target: BOTH,
                })
                .collect(),
            ..CellEffects::default()
        };
        assert!(!store.full_reported);
        let overflow = store.add(pulse(BLUE));
        assert_eq!(overflow, CellEffectId::INERT);
        assert!(store.full_reported);
        assert_eq!(store.add(pulse(BLUE)), CellEffectId::INERT);
        assert_eq!(store.effects.len(), CellEffects::MAXIMUM_EFFECTS);
        assert!(store.get(CellEffectId::INERT).is_none());
        let known = store.add(store.effects[7].clone());
        assert_eq!(known.index(), 7, "an effect that is stored still dedupes");
    }

    #[test]
    fn the_inert_id_draws_the_cell_as_it_is() {
        let grid = grid_with_effect_cell(CellEffectId::INERT);
        let mut layer = EffectedLayer::default();
        let store = CellEffects::default();
        layer.compute(&grid, None, []);
        layer.add_cell_effects(&grid, &store, None);
        assert!(layer.indices().is_empty());
    }

    fn grid_with_effect_cell(id: CellEffectId) -> TerminalGrid {
        let mut canvas = crate::terminal::GridCanvas::new(3, 1, plain_cell());
        canvas.set(IVec2::new(1, 0), effect_cell_with(id));
        TerminalGrid::from(canvas)
    }

    #[test]
    fn a_cell_effect_changes_only_the_cell_that_names_it_and_follows_the_clock() {
        let mut store = CellEffects::default();
        let id = store.add(foreground_pulse(RED));
        let grid = grid_with_effect_cell(id);
        let mut layer = EffectedLayer::default();
        let mut foreground_at = |seconds: f32| {
            store.clock.seek(seconds).unwrap();
            layer.compute(&grid, None, []);
            layer.add_cell_effects(&grid, &store, None);
            assert_eq!(layer.indices(), [1], "only the tagged cell is effected");
            layer.iter().next().map(|(_, cell)| cell.foreground())
        };
        assert_color_close(foreground_at(1.0).unwrap(), RED);
        assert_color_close(foreground_at(2.0).unwrap(), Color::WHITE);
        assert_color_close(foreground_at(3.0).unwrap(), RED);
    }

    #[test]
    fn a_cell_effect_sees_its_grid_position_and_the_store_seconds() {
        let mut store = CellEffects::default();
        // The band peaks where x equals half a length, at 0 seconds.
        let id = store.add(CellEffect::Wave {
            speed: 0.0,
            length: 2.0,
            direction_degrees: 0.0,
            color: RED,
            strength: 1.0,
            target: CellColorPart::Foreground,
        });
        let mut canvas = crate::terminal::GridCanvas::new(3, 1, plain_cell());
        canvas.set(IVec2::new(1, 0), effect_cell_with(id));
        canvas.set(IVec2::new(2, 0), effect_cell_with(id));
        let grid = TerminalGrid::from(canvas);
        let mut layer = EffectedLayer::default();
        layer.compute(&grid, None, []);
        layer.add_cell_effects(&grid, &store, None);
        let cells: Vec<(usize, Cell)> = layer.iter().collect();
        assert_color_close(cells[0].1.foreground(), RED);
        assert_color_close(cells[1].1.foreground(), Color::WHITE);
    }

    #[test]
    fn a_cell_effect_on_a_map_layer_sees_the_map_cell() {
        let mut store = CellEffects::default();
        let id = store.add(CellEffect::Wave {
            speed: 0.0,
            length: 2.0,
            direction_degrees: 0.0,
            color: RED,
            strength: 1.0,
            target: CellColorPart::Foreground,
        });
        let grid = grid_with_effect_cell(id);
        let foreground_with_origin = |origin: Option<IVec2>| {
            let mut layer = EffectedLayer::default();
            layer.compute(&grid, origin, []);
            layer.add_cell_effects(&grid, &store, origin);
            layer.iter().next().map(|(_, cell)| cell.foreground())
        };
        // The tile in grid cell 1 shows map cell 1, then (after a scroll by one) map cell 2.
        assert_color_close(foreground_with_origin(Some(IVec2::ZERO)).unwrap(), RED);
        assert_color_close(
            foreground_with_origin(Some(IVec2::new(1, 0))).unwrap(),
            Color::WHITE,
        );
        assert_color_close(foreground_with_origin(None).unwrap(), RED);
    }

    #[test]
    fn a_cell_effect_on_a_map_layer_hashes_the_map_cell() {
        let mut store = CellEffects::default();
        let id = store.add(CellEffect::Blink {
            period_seconds: 1.0,
            spread: 1.0,
        });
        // Whether the effect cell is shown, at 20 times over one period.
        let mut shown_over_time = |effect_x: i32, origin_x: i32| -> Vec<bool> {
            let mut canvas = crate::terminal::GridCanvas::new(3, 1, plain_cell());
            canvas.set(IVec2::new(effect_x, 0), effect_cell_with(id));
            let grid = TerminalGrid::from(canvas);
            let origin = Some(IVec2::new(origin_x, 0));
            (0..20)
                .map(|step| {
                    store.clock.seek(step as f32 * 0.05).unwrap();
                    let mut layer = EffectedLayer::default();
                    layer.compute(&grid, origin, []);
                    layer.add_cell_effects(&grid, &store, origin);
                    layer
                        .iter()
                        .next()
                        .is_some_and(|(_, cell)| cell.glyph() == plain_cell().glyph())
                })
                .collect()
        };
        let map_cell_one = shown_over_time(1, 0);
        // After a scroll by one the same map cell sits one grid cell to the left.
        assert_eq!(shown_over_time(0, 1), map_cell_one);
        assert_ne!(
            shown_over_time(0, 0),
            map_cell_one,
            "another map cell hashes differently"
        );
    }

    #[test]
    fn a_cell_effect_lies_on_top_of_the_zones_of_its_layer() {
        let mut store = CellEffects::default();
        let id = store.add(foreground_pulse(RED));
        store.clock.seek(1.0).unwrap();
        let grid = grid_with_effect_cell(id);
        let zone = CellEffectZone::new(
            ZoneShape::Rectangle(CellRectangle::new(0, 0, 3, 1)),
            vec![pulse(BLUE)],
        );
        let mut layer = EffectedLayer::default();
        layer.compute(
            &grid,
            None,
            [ActiveZone {
                zone: &zone,
                seconds: 1.0,
            }],
        );
        layer.add_cell_effects(&grid, &store, None);
        assert_eq!(layer.indices(), [0, 1, 2]);
        let cells: Vec<(usize, Cell)> = layer.iter().collect();
        assert_color_close(cells[0].1.foreground(), BLUE);
        assert_color_close(cells[1].1.foreground(), RED);
        assert_color_close(cells[1].1.background(), BLUE);
    }

    #[test]
    fn a_cell_effect_is_patched_to_the_drawing_every_frame_and_restored_when_it_ends() {
        let (font, mut atlas) = roomy_test_font_with_atlas(&[Some('a'), Some('b'), Some('?')], '?');
        let mut store = CellEffects::default();
        let id = store.add(foreground_pulse(RED));
        let grid = grid_with_effect_cell(id);
        let mut data = pack_cells(grid.cells(), grid.width() as usize, &font, &mut atlas);
        let plain_data = data.clone();
        let mut previous: Vec<usize> = Vec::new();
        let mut draw_frame = |seconds: f32, data: &mut Vec<u8>| {
            store.clock.seek(seconds).unwrap();
            let mut layer = EffectedLayer::default();
            layer.compute(&grid, None, []);
            layer.add_cell_effects(&grid, &store, None);
            for patch in patches_of(&grid, &layer, &previous) {
                rewrite_cell(data, patch.index, &patch.cell, None, &font, &mut atlas);
            }
            previous = layer.indices().to_vec();
        };
        draw_frame(1.0, &mut data);
        assert_ne!(
            data, plain_data,
            "the lit frame differs from the plain cells"
        );
        let lit_data = data.clone();
        draw_frame(1.5, &mut data);
        assert_ne!(data, lit_data, "the next frame draws the cell again");
        draw_frame(2.0, &mut data);
        assert_eq!(
            data, plain_data,
            "the bottom of the pulse is the plain look"
        );
    }

    #[test]
    fn the_store_clock_advances_by_the_frame_delta() {
        use bevy::ecs::system::RunSystemOnce;

        let mut world = World::new();
        world.init_resource::<CellEffects>();
        let mut time = Time::<()>::default();
        time.advance_by(std::time::Duration::from_millis(50));
        world.insert_resource(time);
        world.run_system_once(advance_cell_effect_clock).unwrap();
        let seconds = world.resource::<CellEffects>().elapsed_seconds();
        assert!((seconds - 0.05).abs() < 1.0e-4, "{seconds}");
    }

    fn run_clock_for(world: &mut World, milliseconds: u64) {
        use bevy::ecs::system::RunSystemOnce;

        let mut time = Time::<()>::default();
        time.advance_by(std::time::Duration::from_millis(milliseconds));
        world.insert_resource(time);
        world.run_system_once(advance_cell_effect_clock).unwrap();
    }

    #[test]
    fn pausing_stops_the_store_clock_and_resuming_starts_it_again() {
        let mut world = World::new();
        world.init_resource::<CellEffects>();
        run_clock_for(&mut world, 50);
        world.resource_mut::<CellEffects>().pause();
        assert!(world.resource::<CellEffects>().is_paused());
        run_clock_for(&mut world, 50);
        let held = world.resource::<CellEffects>().elapsed_seconds();
        assert!((held - 0.05).abs() < 1.0e-4, "{held}");
        world.resource_mut::<CellEffects>().resume();
        assert!(!world.resource::<CellEffects>().is_paused());
        run_clock_for(&mut world, 50);
        let moved = world.resource::<CellEffects>().elapsed_seconds();
        assert!((moved - 0.10).abs() < 1.0e-4, "{moved}");
    }

    #[test]
    fn seeking_and_restarting_move_the_store_clock_even_when_paused() {
        let mut store = CellEffects::default();
        store.pause();
        store.seek(1.5).unwrap();
        assert_eq!(store.elapsed_seconds(), 1.5);
        assert!(store.seek(-1.0).is_err());
        assert!(store.seek(f32::NAN).is_err());
        assert_eq!(
            store.elapsed_seconds(),
            1.5,
            "a refused seek changes nothing"
        );
        store.restart();
        assert_eq!(store.elapsed_seconds(), 0.0);
        assert!(store.is_paused(), "restart keeps the pause");
    }

    #[test]
    #[allow(deprecated, reason = "the old Circle variant must still be settable")]
    fn a_zone_reads_back_what_it_was_built_with() {
        let shape = ZoneShape::Oval(CellRectangle::new(0, 0, 4, 3));
        let mut zone = CellEffectZone::new(shape.clone(), vec![pulse(RED)])
            .with_start_seconds(1.5)
            .with_map_anchored(true)
            .with_hash_seed(9);
        assert_eq!(zone.shape(), &shape);
        assert_eq!(zone.effects().len(), 1);
        assert_eq!(zone.start_seconds(), 1.5);
        assert!(zone.is_map_anchored());
        assert_eq!(zone.hash_seed(), 9);
        assert!(!zone.is_paused());
        zone.set_paused(true);
        zone.set_effects(Vec::new());
        zone.set_start_seconds(0.0);
        zone.set_map_anchored(false);
        zone.set_hash_seed(0);
        zone.set_order(-4);
        assert_eq!(zone.order(), -4);
        zone.set_shape(ZoneShape::Circle {
            center: IVec2::ZERO,
            radius: 1.0,
            cell_aspect: 1.0,
        });
        assert!(zone.is_paused());
        assert!(zone.effects().is_empty());
    }

    fn cells_of(shape: impl CellShape) -> Vec<IVec2> {
        shape_cells(shape, ShapeFill::Filled).collect()
    }

    /// A shape written by a caller: the cells at or left of the diagonal of a square.
    struct Triangle {
        corner: IVec2,
        size: i32,
    }

    impl CellShape for Triangle {
        fn contains(&self, cell: IVec2) -> bool {
            let offset = cell - self.corner;
            (0..self.size).contains(&offset.x) && (0..=offset.x).contains(&offset.y)
        }

        fn bounds(&self) -> CellRectangle {
            let side = u32::try_from(self.size).unwrap();
            CellRectangle::new(self.corner.x, self.corner.y, side, side)
        }
    }

    #[test]
    fn built_in_shapes_convert_to_zone_shapes_with_the_same_cells() {
        let rectangle = CellRectangle::new(-2, 1, 7, 5);
        for measure in [
            DistanceMeasure::Euclidean,
            DistanceMeasure::Manhattan,
            DistanceMeasure::Chebyshev,
        ] {
            let fitted = FittedShape::new(rectangle, measure);
            let zone_shape = ZoneShape::from(fitted);
            assert_eq!(cells_of(zone_shape), cells_of(fitted), "{measure:?}");
            let centered =
                CenteredShape::new(IVec2::new(3, -1), 3.5, measure).with_cell_aspect(2.0);
            let zone_shape = ZoneShape::from(centered);
            assert!(matches!(zone_shape, ZoneShape::Centered(_)));
            assert_eq!(cells_of(zone_shape), cells_of(centered), "{measure:?}");
        }
        assert_eq!(
            ZoneShape::from(FittedShape::oval(rectangle)),
            ZoneShape::Oval(rectangle)
        );
        assert_eq!(
            ZoneShape::from(FittedShape::new(rectangle, DistanceMeasure::Manhattan)),
            ZoneShape::Diamond(rectangle)
        );
        assert_eq!(
            ZoneShape::from(FittedShape::new(rectangle, DistanceMeasure::Chebyshev)),
            ZoneShape::Rectangle(rectangle)
        );
    }

    #[test]
    fn a_cell_set_from_a_custom_shape_has_its_cells_and_bounds() {
        let triangle = || Triangle {
            corner: IVec2::new(-1, 2),
            size: 4,
        };
        let set = CellSet::from_shape(&triangle());
        assert_eq!(set.bounds(), triangle().bounds());
        assert_eq!(cells_of(set.clone()), cells_of(triangle()));
        assert!(set.contains(IVec2::new(2, 5)));
        assert!(!set.contains(IVec2::new(-1, 3)));
        assert!(!set.contains(IVec2::new(-2, 2)));
        assert!(!set.contains(IVec2::new(3, 2)));
        assert_eq!(ZoneShape::cells(&triangle()), ZoneShape::Cells(set));
    }

    #[test]
    fn a_shifted_cell_set_moves_its_cells() {
        let set: CellSet = [IVec2::new(1, 1), IVec2::new(2, 1)].into_iter().collect();
        let moved = ZoneShape::Cells(set).shifted_by(IVec2::new(10, -1));
        assert!(moved.contains(IVec2::new(11, 0)));
        assert!(moved.contains(IVec2::new(12, 0)));
        assert!(!moved.contains(IVec2::new(1, 1)));
        assert_eq!(moved.bounds(), CellRectangle::new(11, 0, 2, 1));
    }

    #[test]
    fn a_map_anchored_zone_walks_a_cells_shape_with_the_offset() {
        let grid = TerminalGrid::new(10, 10, plain_cell());
        let set: CellSet = [IVec2::new(102, 51), IVec2::new(103, 51)]
            .into_iter()
            .collect();
        let zone = CellEffectZone::new(set, vec![pulse(RED)]).with_map_anchored(true);
        let active = [ActiveZone {
            zone: &zone,
            seconds: 0.0,
        }];
        let mut layer = EffectedLayer::default();
        layer.compute(&grid, Some(IVec2::new(100, 50)), active);
        assert_eq!(layer.touched, [12, 13]);
    }

    #[test]
    fn a_zone_with_a_cells_shape_survives_a_save_and_load() {
        use bevy::reflect::{
            FromReflect, TypeRegistry,
            serde::{TypedReflectDeserializer, TypedReflectSerializer},
        };
        use serde::de::DeserializeSeed;

        let mut registry = TypeRegistry::default();
        registry.register::<CellEffectZone>();
        let original = CellEffectZone::new(
            ZoneShape::cells(&Triangle {
                corner: IVec2::new(2, 3),
                size: 5,
            }),
            [pulse(RED)],
        );
        let text = ron::ser::to_string(&TypedReflectSerializer::new(&original, &registry))
            .expect("the zone serializes");
        let registration = registry
            .get(std::any::TypeId::of::<CellEffectZone>())
            .expect("the zone is registered");
        let mut deserializer = ron::de::Deserializer::from_str(&text).expect("the text is RON");
        let partial = TypedReflectDeserializer::new(registration, &registry)
            .deserialize(&mut deserializer)
            .expect("the zone deserializes");
        let loaded = CellEffectZone::from_reflect(partial.as_ref()).expect("the zone rebuilds");
        assert_eq!(loaded, original);
        assert!(loaded.shape().contains(IVec2::new(4, 5)));
    }
}
