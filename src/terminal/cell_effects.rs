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
//! per-cell [`cell_hash`]. It works on a copy of the cell's foreground (the glyph color),
//! background (the color behind it), and glyph, and never moves a glyph out of its cell. Several
//! effects in one zone apply in order, and zones on one layer apply in entity order.
//!
//! A zone's coordinates are grid cells. With [`CellEffectZone::with_map_anchored`] they are map
//! cells instead whenever the layer has a [`MapView`], so the zone stays on the same map cells
//! while the view scrolls, and effects see map positions.
//!
//! [`CellEffectRegistry`] turns text such as `wave speed=2 length=8` into a [`CellEffect`].
//!
//! Save the zone and its clock (the plugin registers both); the effect values are recomputed from
//! the clock each frame.

use std::{f32::consts::TAU, fmt};

use bevy::{ecs::reflect::ReflectComponent, prelude::*};
use bevy_save_state::SaveStateAppExt;

use super::{
    color::{PerceptualMix, oklch_in_srgb_gamut},
    draw::CellRectangle,
    font::GridFont,
    grid::{Cell, TerminalGrid},
    layers::{self, CellPatch, CellPatcher},
    line::DistanceMeasure,
    map_view::MapView,
    shape::{CellShape, CenteredShape, FittedShape, ShapeFill, shape_cells_within},
    tween::TweenClock,
};

/// What one effect knows about one cell.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EffectContext {
    /// The cell's position: a grid cell, or a map cell for a map-anchored zone.
    pub position: IVec2,
    /// Seconds since the zone started. Not negative in normal use.
    pub seconds: f32,
    /// The cell's [`cell_hash`], for effects that need variety between cells.
    pub hash: u32,
}

/// A small, stable hash of a cell position and a seed, for variety between cells.
///
/// The same position and seed always give the same value on every platform, and neighboring
/// positions give unrelated values.
pub fn cell_hash(position: IVec2, seed: u32) -> u32 {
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
pub fn hash_to_unit(hash: u32) -> f32 {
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

fn tint_cell(cell: Cell, target: Color, amount: f32) -> Cell {
    Cell {
        foreground: mix_toward(cell.foreground, target, amount),
        background: mix_toward(cell.background, target, amount),
        ..cell
    }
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
#[derive(Reflect, Clone, Debug, PartialEq)]
pub enum CellEffect {
    /// A band of `color` that sweeps across the cells and repeats, tinting foreground and
    /// background.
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
    },
    /// Every cell blends toward `color` and back together, tinting foreground and background.
    Pulse {
        /// Seconds for one full blend out and back.
        period_seconds: f32,
        /// The color the cells blend toward.
        color: Color,
        /// How far the peak blends toward `color`, 0 through 1.
        strength: f32,
    },
    /// Each cell's background jumps to `color` for part of every period, at a time that differs
    /// from cell to cell by its hash.
    Flash {
        /// Seconds from one flash to the next.
        period_seconds: f32,
        /// The part of the period that is lit, 0 through 1.
        duty: f32,
        /// How far the cells' start times scatter over the period: 0 flashes all together, 1
        /// spreads them over the whole period.
        spread: f32,
        /// The background color while lit.
        color: Color,
    },
    /// Hues in a moving rainbow, painted over the glyph or the background.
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
        /// Paints the background when true, the foreground (the glyph) when false.
        paint_background: bool,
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
    /// Rings that spread out from a center and repeat, tinting foreground and background.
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
    },
}

impl CellEffect {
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
            } => traveling_phase(&context, *speed, *length, *direction_degrees)
                .map_or(cell, |phase| {
                    tint_cell(cell, *color, smooth_pulse(phase) * strength.clamp(0.0, 1.0))
                }),
            Self::Pulse {
                period_seconds,
                color,
                strength,
            } => {
                if !(period_seconds.is_finite() && *period_seconds > 0.0) {
                    return cell;
                }
                let phase = finite_or(context.seconds, 0.0) / period_seconds;
                tint_cell(cell, *color, smooth_pulse(phase) * strength.clamp(0.0, 1.0))
            }
            Self::Flash {
                period_seconds,
                duty,
                spread,
                color,
            } => apply_flash(cell, &context, (*period_seconds, *duty, *spread), *color),
            Self::Rainbow {
                speed,
                length,
                direction_degrees,
                lightness,
                chroma,
                paint_background,
            } => traveling_phase(&context, *speed, *length, *direction_degrees).map_or(
                cell,
                |phase| {
                    let hue_degrees = phase.rem_euclid(1.0) * 360.0;
                    let color = oklch_in_srgb_gamut(*lightness, *chroma, hue_degrees);
                    if *paint_background {
                        Cell {
                            background: color,
                            ..cell
                        }
                    } else {
                        Cell {
                            foreground: color,
                            ..cell
                        }
                    }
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
            } => {
                if !(spacing.is_finite() && *spacing > 0.0 && width.is_finite() && *width > 0.0) {
                    return cell;
                }
                let distance = context.position.as_vec2().distance(*center);
                let traveled = finite_or(*speed, 0.0) * finite_or(context.seconds, 0.0);
                let along = (distance - traveled).rem_euclid(*spacing);
                let from_ring = along.min(spacing - along);
                let amount = (1.0 - from_ring / width).clamp(0.0, 1.0) * strength.clamp(0.0, 1.0);
                tint_cell(cell, *color, amount)
            }
        }
    }
}

/// `timing` is the period, the lit part of it, and the spread of start times.
fn apply_flash(cell: Cell, context: &EffectContext, timing: (f32, f32, f32), color: Color) -> Cell {
    let (period_seconds, duty, spread) = timing;
    if !(period_seconds.is_finite() && period_seconds > 0.0) {
        return cell;
    }
    let offset = hash_to_unit(context.hash) * finite_or(spread, 0.0).clamp(0.0, 1.0);
    let phase = (finite_or(context.seconds, 0.0) / period_seconds + offset).rem_euclid(1.0);
    if phase < finite_or(duty, 0.0).clamp(0.0, 1.0) {
        Cell {
            background: color,
            ..cell
        }
    } else {
        cell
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
    Cell {
        glyph: glyphs[index],
        ..cell
    }
}

/// The cells a [`CellEffectZone`] covers. Unlike [`CellShape`] implementations elsewhere, it can
/// be saved, so it is a plain list of shapes.
///
/// Coordinates are grid cells, or map cells for a map-anchored zone.
#[derive(Reflect, Clone, Copy, Debug, PartialEq)]
pub enum ZoneShape {
    /// Every cell of a rectangle. One row or column makes a line.
    Rectangle {
        /// Column of the left edge.
        x: i32,
        /// Row of the top edge.
        y: i32,
        /// Width in cells.
        width: u32,
        /// Height in cells.
        height: u32,
    },
    /// An oval fitted into a rectangle (see [`FittedShape`]).
    Oval {
        /// Column of the left edge.
        x: i32,
        /// Row of the top edge.
        y: i32,
        /// Width in cells.
        width: u32,
        /// Height in cells.
        height: u32,
    },
    /// A diamond fitted into a rectangle (see [`FittedShape`]).
    Diamond {
        /// Column of the left edge.
        x: i32,
        /// Row of the top edge.
        y: i32,
        /// Width in cells.
        width: u32,
        /// Height in cells.
        height: u32,
    },
    /// A circle around a center cell (see [`CenteredShape`]).
    Circle {
        /// The middle cell.
        center: IVec2,
        /// The reach in columns.
        radius: f32,
        /// Cell width divided by cell height. Use 1.0 for square cells.
        cell_aspect: f32,
    },
}

enum ResolvedShape {
    Fitted(FittedShape),
    Centered(CenteredShape),
}

impl ZoneShape {
    fn resolve(self) -> ResolvedShape {
        match self {
            Self::Rectangle {
                x,
                y,
                width,
                height,
            } => ResolvedShape::Fitted(FittedShape::new(
                CellRectangle::new(x, y, width, height),
                DistanceMeasure::Chebyshev,
            )),
            Self::Oval {
                x,
                y,
                width,
                height,
            } => ResolvedShape::Fitted(FittedShape::oval(CellRectangle::new(x, y, width, height))),
            Self::Diamond {
                x,
                y,
                width,
                height,
            } => ResolvedShape::Fitted(FittedShape::new(
                CellRectangle::new(x, y, width, height),
                DistanceMeasure::Manhattan,
            )),
            Self::Circle {
                center,
                radius,
                cell_aspect,
            } => ResolvedShape::Centered(CenteredShape::circle(center, radius, cell_aspect)),
        }
    }

    /// The same shape moved by `offset` cells. A coordinate that would pass the `i32` range stays
    /// at its end.
    #[must_use]
    pub fn shifted_by(self, offset: IVec2) -> Self {
        let moved = |x: i32, y: i32| (x.saturating_add(offset.x), y.saturating_add(offset.y));
        match self {
            Self::Rectangle {
                x,
                y,
                width,
                height,
            } => {
                let (x, y) = moved(x, y);
                Self::Rectangle {
                    x,
                    y,
                    width,
                    height,
                }
            }
            Self::Oval {
                x,
                y,
                width,
                height,
            } => {
                let (x, y) = moved(x, y);
                Self::Oval {
                    x,
                    y,
                    width,
                    height,
                }
            }
            Self::Diamond {
                x,
                y,
                width,
                height,
            } => {
                let (x, y) = moved(x, y);
                Self::Diamond {
                    x,
                    y,
                    width,
                    height,
                }
            }
            Self::Circle {
                center,
                radius,
                cell_aspect,
            } => {
                let (x, y) = moved(center.x, center.y);
                Self::Circle {
                    center: IVec2::new(x, y),
                    radius,
                    cell_aspect,
                }
            }
        }
    }
}

impl CellShape for ZoneShape {
    fn contains(&self, cell: IVec2) -> bool {
        match self.resolve() {
            ResolvedShape::Fitted(shape) => shape.contains(cell),
            ResolvedShape::Centered(shape) => shape.contains(cell),
        }
    }

    fn bounds(&self) -> CellRectangle {
        match self.resolve() {
            ResolvedShape::Fitted(shape) => shape.bounds(),
            ResolvedShape::Centered(shape) => shape.bounds(),
        }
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
}

impl CellEffectZone {
    /// A zone over `shape` that runs `effects` in order from clock time 0, in grid cells, running.
    pub const fn new(shape: ZoneShape, effects: Vec<CellEffect>) -> Self {
        Self {
            shape,
            effects,
            start_seconds: 0.0,
            map_anchored: false,
            paused: false,
            hash_seed: 0,
            order: 0,
        }
    }

    /// The zone that applies at `order` among the zones of its layer: lower orders apply first.
    #[must_use]
    pub const fn with_order(mut self, order: i32) -> Self {
        self.order = order;
        self
    }

    /// The zone that starts when its clock reaches `start_seconds`.
    #[must_use]
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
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
    pub const fn shape(&self) -> ZoneShape {
        self.shape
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

    /// The seed that [`cell_hash`] mixes with each cell's position.
    pub const fn hash_seed(&self) -> u32 {
        self.hash_seed
    }

    /// The place among the zones of the layer: lower orders apply first. Zones with the same order
    /// fall back to entity order, which may change after a savestate load.
    pub const fn order(&self) -> i32 {
        self.order
    }

    /// Replaces the order among the zones of the layer.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub const fn set_order(&mut self, order: i32) {
        self.order = order;
    }

    /// Replaces the covered cells.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub const fn set_shape(&mut self, shape: ZoneShape) {
        self.shape = shape;
    }

    /// Replaces the effects.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub fn set_effects(&mut self, effects: Vec<CellEffect>) {
        self.effects = effects;
    }

    /// Replaces the clock time at which the effects start.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub const fn set_start_seconds(&mut self, start_seconds: f32) {
        self.start_seconds = start_seconds;
    }

    /// Chooses between map cells and grid cells for the shape.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub const fn set_map_anchored(&mut self, map_anchored: bool) {
        self.map_anchored = map_anchored;
    }

    /// Stops or restarts the zone's clock.
    pub const fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
    }

    /// Replaces the hash seed.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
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
            let shape = anchor.map_or(zone.shape(), |origin| {
                zone.shape().shifted_by(negated(origin))
            });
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
pub(crate) type CellEffectZoneData = (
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
/// the same zones, order, and seconds as [`apply_cell_effects`] uses, recomputed on the spot. A
/// cell without an effect is the grid's plain cell. Whole-layer shader effects are not included.
///
/// Returns `None` when the range is not inside the grid or the grid's cell count is wrong.
#[cfg(any(test, feature = "input_driver"))]
pub(crate) fn drawn_cells(
    zones: &Query<CellEffectZoneData>,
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

fn effects_are_active(
    zones: Query<(), With<CellEffectZone>>,
    leftovers: Query<(), With<AffectedCells>>,
) -> bool {
    !zones.is_empty() || !leftovers.is_empty()
}

type EffectedGridData = (
    &'static TerminalGrid,
    &'static GridFont,
    Option<&'static MapView>,
    Option<&'static Children>,
    Option<&'static AffectedCells>,
);

/// Draws the effected cells of every layer with a zone, and restores the cells of layers that lost
/// theirs. Runs after the plain redraw, so a cell edited this frame is effected again at once.
fn apply_cell_effects(
    zones: Query<CellEffectZoneData>,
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
    grid_entities.sort_unstable();
    grid_entities.dedup();
    for &grid_entity in grid_entities.iter() {
        // A zone whose parent is not a drawn grid layer does nothing, as documented. This also
        // covers a savestate load that has not restored the grid's components yet.
        let Ok((grid, font, map_view, children, affected)) = grids.get(grid_entity) else {
            continue;
        };
        let layer_zones = layer_active_zones(&zones, active, grid_entity);
        effected.compute(grid, map_view.map(MapView::origin), layer_zones);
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

/// Registers the zone and its clock for savestates and adds the systems that run the effects.
pub(super) fn add_cell_effect_systems(app: &mut App) {
    app.init_resource::<CellEffectRegistry>()
        .register_saved_component::<CellEffectZone>()
        .register_saved_component::<TweenClock>()
        .register_rebuilt_component::<AffectedCells>()
        .add_systems(FixedUpdate, advance_zone_clocks)
        .add_systems(
            Update,
            apply_cell_effects
                .after(layers::sync_changed_grids)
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

const WAVE_PARAMETERS: [ParameterSpecification; 5] = [
    number("speed", true),
    number("length", true),
    number("direction", false),
    color("color"),
    number("strength", false),
];
const PULSE_PARAMETERS: [ParameterSpecification; 3] = [
    number("period", true),
    color("color"),
    number("strength", false),
];
const FLASH_PARAMETERS: [ParameterSpecification; 4] = [
    number("period", true),
    number("duty", false),
    number("spread", false),
    color("color"),
];
const RAINBOW_PARAMETERS: [ParameterSpecification; 6] = [
    number("length", true),
    number("speed", false),
    number("direction", false),
    number("lightness", false),
    number("chroma", false),
    ParameterSpecification {
        name: "background",
        kind: ParameterKind::Flag,
        required: false,
    },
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
const RIPPLE_PARAMETERS: [ParameterSpecification; 7] = [
    number("center_x", true),
    number("center_y", true),
    number("speed", false),
    number("spacing", false),
    number("width", false),
    color("color"),
    number("strength", false),
];

fn build_wave(parameters: &EffectParameters) -> CellEffect {
    CellEffect::Wave {
        speed: parameters.number("speed", 0.0),
        length: parameters.number("length", 1.0),
        direction_degrees: parameters.number("direction", 0.0),
        color: parameters.color("color", Color::WHITE),
        strength: parameters.number("strength", 1.0),
    }
}

fn build_pulse(parameters: &EffectParameters) -> CellEffect {
    CellEffect::Pulse {
        period_seconds: parameters.number("period", 1.0),
        color: parameters.color("color", Color::WHITE),
        strength: parameters.number("strength", 1.0),
    }
}

fn build_flash(parameters: &EffectParameters) -> CellEffect {
    CellEffect::Flash {
        period_seconds: parameters.number("period", 1.0),
        duty: parameters.number("duty", 0.2),
        spread: parameters.number("spread", 1.0),
        color: parameters.color("color", Color::WHITE),
    }
}

fn build_rainbow(parameters: &EffectParameters) -> CellEffect {
    CellEffect::Rainbow {
        speed: parameters.number("speed", 4.0),
        length: parameters.number("length", 12.0),
        direction_degrees: parameters.number("direction", 0.0),
        lightness: parameters.number("lightness", 0.8),
        chroma: parameters.number("chroma", 0.15),
        paint_background: parameters.flag("background", false),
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
    }
}

/// The built-in effects by name: `wave`, `pulse`, `flash`, `rainbow`, `glyph_cycle`, and
/// `ripple`.
///
/// [`parse`](Self::parse) reads text made of the effect's name and `parameter=value` words
/// separated by spaces, for example `wave speed=2 length=8 color=#ffcc33`. Required parameters
/// are `speed` and `length` for `wave`, `period` for `pulse` and `flash`, `length` for `rainbow`,
/// `glyphs` for `glyph_cycle`, and `center_x` and `center_y` for `ripple`. See the variants of
/// [`CellEffect`] for what each parameter means; the text names are the field names without their
/// unit suffix (`direction`, `period`, `rate`).
#[derive(Resource, Clone, Debug)]
pub struct CellEffectRegistry {
    specifications: Vec<EffectSpecification>,
}

impl Default for CellEffectRegistry {
    /// A registry with the six built-in effects.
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
            ],
        }
    }
}

impl CellEffectRegistry {
    /// Adds an effect by name, replacing any effect that has the same name.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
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
    };

    const RED: Color = Color::srgb(1.0, 0.0, 0.0);
    const BLUE: Color = Color::srgb(0.0, 0.0, 1.0);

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
        }
    }

    #[test]
    fn a_wave_band_is_full_at_half_a_length_and_empty_at_the_start() {
        let wave = CellEffect::Wave {
            speed: 0.0,
            length: 8.0,
            direction_degrees: 0.0,
            color: RED,
            strength: 1.0,
        };
        let at_start = wave.apply(plain_cell(), context(0, 5, 3.0));
        assert_eq!(at_start, plain_cell());
        let at_peak = wave.apply(plain_cell(), context(4, 5, 3.0));
        assert_color_close(at_peak.foreground, RED);
        assert_color_close(at_peak.background, RED);
        assert_eq!(at_peak.glyph, 'a');
    }

    #[test]
    fn a_wave_travels_with_time_and_direction() {
        let moving = CellEffect::Wave {
            speed: 4.0,
            length: 8.0,
            direction_degrees: 0.0,
            color: RED,
            strength: 1.0,
        };
        // After one second the start of the cycle moved from x 0 to x 4, so x 0 is the peak.
        let peak = moving.apply(plain_cell(), context(0, 0, 1.0));
        assert_color_close(peak.foreground, RED);
        let downward = CellEffect::Wave {
            speed: 0.0,
            length: 8.0,
            direction_degrees: 90.0,
            color: RED,
            strength: 1.0,
        };
        let peak = downward.apply(plain_cell(), context(9, 4, 0.0));
        assert_color_close(peak.foreground, RED);
        let start = downward.apply(plain_cell(), context(4, 0, 0.0));
        assert_color_close(start.foreground, Color::WHITE);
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
            },
            CellEffect::Wave {
                speed: f32::NAN,
                length: f32::INFINITY,
                direction_degrees: 0.0,
                color: RED,
                strength: 1.0,
            },
            CellEffect::Pulse {
                period_seconds: -1.0,
                color: RED,
                strength: 1.0,
            },
            CellEffect::Flash {
                period_seconds: 0.0,
                duty: 1.0,
                spread: 0.0,
                color: RED,
            },
            CellEffect::Rainbow {
                speed: 1.0,
                length: f32::NAN,
                direction_degrees: 0.0,
                lightness: 0.8,
                chroma: 0.1,
                paint_background: false,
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
        assert_color_close(peak.foreground, RED);
        assert_color_close(peak.background, RED);
        let repeated = effect.apply(plain_cell(), context(7, 7, 4.0));
        assert_color_close(repeated.foreground, Color::WHITE);
        assert_color_close(repeated.background, Color::BLACK);
    }

    #[test]
    fn a_pulse_of_strength_zero_or_below_changes_nothing() {
        let effect = CellEffect::Pulse {
            period_seconds: 2.0,
            color: RED,
            strength: -3.0,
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
        };
        let lit = flash.apply(plain_cell(), context(0, 0, 0.1));
        assert_eq!(lit.background, RED);
        assert_eq!(lit.foreground, Color::WHITE);
        assert_eq!(flash.apply(plain_cell(), context(0, 0, 0.5)), plain_cell());
        assert_eq!(
            flash.apply(plain_cell(), context(0, 0, 1.1)).background,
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
        };
        let early = EffectContext {
            hash: 0,
            ..context(0, 0, 0.05)
        };
        let late = EffectContext {
            hash: u32::MAX / 2,
            ..context(0, 0, 0.05)
        };
        assert_eq!(flash.apply(plain_cell(), early).background, RED);
        assert_eq!(flash.apply(plain_cell(), late), plain_cell());
    }

    #[test]
    fn a_rainbow_paints_the_foreground_or_the_background() {
        let rainbow = |paint_background| CellEffect::Rainbow {
            speed: 0.0,
            length: 12.0,
            direction_degrees: 0.0,
            lightness: 0.8,
            chroma: 0.15,
            paint_background,
        };
        let expected = oklch_in_srgb_gamut(0.8, 0.15, 90.0);
        let foreground = rainbow(false).apply(plain_cell(), context(3, 0, 0.0));
        assert_eq!(foreground.foreground, expected);
        assert_eq!(foreground.background, Color::BLACK);
        let background = rainbow(true).apply(plain_cell(), context(3, 0, 0.0));
        assert_eq!(background.background, expected);
        assert_eq!(background.foreground, Color::WHITE);
    }

    #[test]
    fn a_rainbow_with_an_overflowing_phase_changes_nothing() {
        let rainbow = |speed, length| CellEffect::Rainbow {
            speed,
            length,
            direction_degrees: 0.0,
            lightness: 0.8,
            chroma: 0.15,
            paint_background: false,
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
            paint_background: false,
        };
        let first = rainbow.apply(plain_cell(), context(2, 0, 0.0));
        let one_length_on = rainbow.apply(plain_cell(), context(14, 0, 0.0));
        assert_color_close(first.foreground, one_length_on.foreground);
    }

    #[test]
    fn a_glyph_cycle_steps_through_its_list() {
        let cycle = CellEffect::GlyphCycle {
            glyphs: vec!['x', 'y', 'z'],
            steps_per_second: 1.0,
            spread: 0.0,
        };
        let glyph_at = |seconds| cycle.apply(plain_cell(), context(0, 0, seconds)).glyph;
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
        assert_eq!(result.glyph, 'z');
        assert_eq!(result.foreground, Color::WHITE);
        assert_eq!(result.background, Color::BLACK);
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
                .glyph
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
        };
        let on_ring = ripple.apply(plain_cell(), context(10, 0, 0.0));
        assert_color_close(on_ring.foreground, RED);
        let half = ripple.apply(plain_cell(), context(11, 0, 0.0));
        let expected = plain_cell().foreground.mix_perceptual(&RED, 0.5);
        assert_color_close(half.foreground, expected);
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
        };
        let on_ring = ripple.apply(plain_cell(), context(8, 2, 2.0));
        assert_color_close(on_ring.foreground, RED);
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
        assert_color_close(red_then_blue.foreground, BLUE);
        assert_color_close(blue_then_red.foreground, RED);
    }

    #[test]
    fn a_zone_with_two_effects_runs_both_on_each_cell() {
        let grid = TerminalGrid::new(3, 1, plain_cell());
        let zone = CellEffectZone::new(
            ZoneShape::Rectangle {
                x: 0,
                y: 0,
                width: 3,
                height: 1,
            },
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
            assert_eq!(cell.glyph, 'q');
            assert_color_close(cell.foreground, RED);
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
    fn shapes_cover_their_cells_and_shift() {
        let rectangle = ZoneShape::Rectangle {
            x: 2,
            y: 1,
            width: 2,
            height: 2,
        };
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
            ZoneShape::Rectangle {
                x: i32::MAX,
                y: 0,
                width: 1,
                height: 1,
            }
            .shifted_by(IVec2::new(5, 0)),
            ZoneShape::Rectangle {
                x: i32::MAX,
                y: 0,
                width: 1,
                height: 1,
            }
        );
    }

    #[test]
    fn a_map_anchored_zone_converts_map_cells_to_grid_cells() {
        let grid = TerminalGrid::new(10, 10, plain_cell());
        let zone = CellEffectZone::new(
            ZoneShape::Rectangle {
                x: 102,
                y: 51,
                width: 2,
                height: 2,
            },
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
            ZoneShape::Rectangle {
                x: 1000,
                y: 0,
                width: 4,
                height: 1,
            },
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
            ZoneShape::Rectangle {
                x: -5,
                y: -5,
                width: 100,
                height: 100,
            },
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
        let mut data = pack_cells(grid.cells(), &font, &mut atlas);
        let plain_data = data.clone();
        let zone = CellEffectZone::new(
            ZoneShape::Rectangle {
                x: 1,
                y: 0,
                width: 2,
                height: 1,
            },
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
                rewrite_cell(&mut data, patch.index, &patch.cell, &font, &mut atlas);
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
        let mut data = pack_cells(grid.cells(), &font, &mut atlas);
        let plain_data = data.clone();
        let zone = CellEffectZone::new(
            ZoneShape::Rectangle {
                x: 1,
                y: 0,
                width: 2,
                height: 1,
            },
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
            rewrite_cell(&mut data, patch.index, &patch.cell, &font, &mut atlas);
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
            ZoneShape::Rectangle {
                x: 1,
                y: 0,
                width: 1,
                height: 1,
            },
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
            ZoneShape::Rectangle {
                x: 0,
                y: 0,
                width: 9,
                height: 9,
            },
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
                ZoneShape::Rectangle {
                    x: 0,
                    y: 0,
                    width: 1,
                    height: 1,
                },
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
        assert_color_close(cell.foreground, BLUE);
    }

    fn drawn_row_with_zone(start_seconds: f32, clock_seconds: f32) -> Vec<Cell> {
        use bevy::ecs::system::RunSystemOnce;

        let mut world = World::new();
        let layer = world.spawn_empty().id();
        let mut clock = TweenClock::default();
        clock.seek(clock_seconds).unwrap();
        let zone = CellEffectZone::new(
            ZoneShape::Rectangle {
                x: 0,
                y: 0,
                width: 1,
                height: 1,
            },
            vec![pulse(RED)],
        )
        .with_start_seconds(start_seconds);
        world.spawn((zone, clock, ChildOf(layer)));
        let grid = TerminalGrid::new(3, 1, plain_cell());
        world
            .run_system_once(move |zones: Query<CellEffectZoneData>| {
                drawn_cells(&zones, layer, &grid, None, 0, 0, 3)
            })
            .unwrap()
            .unwrap()
    }

    #[test]
    fn drawn_cells_show_the_effect_inside_a_zone_and_plain_cells_outside() {
        let cells = drawn_row_with_zone(0.0, 1.0);
        assert_color_close(cells[0].foreground, RED);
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
            }
        );
        assert!(matches!(
            registry.parse("pulse period=3 color=#ff0000").unwrap(),
            CellEffect::Pulse { period_seconds, color, .. }
                if period_seconds == 3.0 && color == RED
        ));
        assert!(matches!(
            registry.parse("flash period=1.5 duty=0.5").unwrap(),
            CellEffect::Flash { duty, spread, .. } if duty == 0.5 && spread == 1.0
        ));
        assert!(matches!(
            registry.parse("rainbow length=6 background=true").unwrap(),
            CellEffect::Rainbow { length, paint_background: true, .. } if length == 6.0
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
            "rainbow length=8 background=yes",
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
    fn a_zone_reads_back_what_it_was_built_with() {
        let shape = ZoneShape::Oval {
            x: 0,
            y: 0,
            width: 4,
            height: 3,
        };
        let mut zone = CellEffectZone::new(shape, vec![pulse(RED)])
            .with_start_seconds(1.5)
            .with_map_anchored(true)
            .with_hash_seed(9);
        assert_eq!(zone.shape(), shape);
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
}
