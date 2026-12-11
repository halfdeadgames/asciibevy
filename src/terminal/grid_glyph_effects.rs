//! Timed effects for [`GridGlyph`] entities: pop, flash, fade, shake, bump, bounce, and spin.
//!
//! One insert on a glyph starts an effect, with no frame-by-frame rewriting:
//!
//! ```ignore
//! commands.entity(piece).insert(GridPop::new(0.15));
//! commands.entity(monster).insert(GridShake::new(2.0, 0.3)); // pixels, seconds
//! commands.entity(arrow).insert(GridBounce::forever(3.0, 0.6));
//! fn on_effect_done(done: On<GridEffectFinished>, mut commands: Commands) {
//!     if done.effect == GridEffectKind::Fade {
//!         commands.entity(done.entity).despawn();
//!     }
//! }
//! ```
//!
//! The effects change only the glyph's drawing quad (its position, rotation, size, and color),
//! never the glyph's own `Transform`, so the caller's rotation and scale stay theirs and the
//! effects stack on top. They are for glyphs. A plain grid cell cannot draw outside its cell, so it
//! uses [`CellEffect`](super::CellEffect) instead.
//!
//! The drawing quad is a child of the glyph, so the caller's own scale, mirroring, or rotation on
//! the glyph's `Transform` also scales, mirrors, and turns the effect offsets (a glyph turned a
//! quarter turn bumps and bounces sideways).
//!
//! A glyph that is offset or grown by an effect draws a tiny bit above the glyphs beside it, so a
//! popped or bumped piece is always on top.
//!
//! The layer's, the stack's, and the screen's color effects ([`LayerEffect`](super::LayerEffect)
//! and [`ScreenEffect`](super::ScreenEffect)) change a glyph's foreground like the foreground of a
//! cell, after its flash and fade.
//!
//! Pixels are layer pixels (before any stack zoom), `x` right and `y` down, like
//! [`GridCell::with_pixel_offset`](super::GridCell::with_pixel_offset).
//!
//! Time is virtual time (`Time` in `Update`), like [`GridSlide`](super::GridSlide). Each effect
//! keeps its elapsed seconds in the component, so a savestate resumes it mid-effect. Inserting an
//! effect again restarts it. Different effects on one glyph combine: offsets add, scales multiply,
//! and rotations add. A flash tints the foreground and a fade sets its alpha.
//!
//! Every frame, one system gathers what each effect on a glyph contributes into a
//! `GlyphEffectLook` and writes it to the drawing quad (only when it differs), so removing an
//! effect resets the glyph at once.

use std::f32::consts::{PI, TAU};

use bevy::{
    asset::AssetEventSystems,
    ecs::{
        component::Mutable, entity::EntityHashSet, reflect::ReflectComponent, system::SystemParam,
    },
    prelude::*,
    transform::TransformSystems,
};

use super::{
    GridStack, LAYER_DEPTH_STEP, TerminalGrid,
    cell_effects::{cell_hash, hash_to_unit},
    effects::{LayerEffect, ScreenEffect, compose_effects},
    grid_glyph::{
        GlyphDrawing, GridGlyph, GridGlyphMaterial, GridGlyphPaint, GridSlide, sync_glyph_drawings,
    },
    grid_material::GridMaterialEffects,
};
use crate::save_support::SaveStateAppExt;

/// How many times a second a shake picks a new jitter.
const SHAKE_STEPS_PER_SECOND: f32 = 30.0;

/// How far above its glyph a moved or grown quad draws, in z. A hundredth of a layer step: far
/// below the gap to the next layer, but enough to sit above the glyphs beside it.
const RAISED_DEPTH: f32 = LAYER_DEPTH_STEP / 100.0;

/// Which effect a [`GridEffectFinished`] reports. One variant for each effect component.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum GridEffectKind {
    /// A [`GridPop`].
    Pop,
    /// A [`GridFlash`].
    Flash,
    /// A [`GridFade`].
    Fade,
    /// A [`GridShake`].
    Shake,
    /// A [`GridBump`].
    Bump,
    /// A [`GridBounce`].
    Bounce,
    /// A [`GridSpin`].
    Spin,
}

/// Triggered on a [`GridGlyph`] entity when a timed effect on it ends. The effect component is
/// already removed, so an observer can start the next one.
///
/// It fires only for an effect that runs to its end. Effects that run forever never trigger it. An
/// effect that is replaced (inserted again), one that a caller removes, and a glyph that is
/// despawned mid-effect fire nothing.
///
/// ```ignore
/// fn on_effect_done(done: On<GridEffectFinished>, mut commands: Commands) {
///     if done.effect == GridEffectKind::Fade {
///         commands.entity(done.entity).despawn();
///     }
/// }
/// ```
#[derive(EntityEvent, Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridEffectFinished {
    /// The glyph whose effect ended.
    #[event_target]
    pub entity: Entity,
    /// The effect that ended.
    pub effect: GridEffectKind,
}

/// Despawns its [`GridGlyph`] once the timed effects and slides it had are all over.
///
/// Put it on a glyph that is about to get effects, so a piece that is matched pops, fades, and
/// goes, with no observer:
///
/// ```ignore
/// commands
///     .entity(matched)
///     .insert((GridPop::new(0.15), GridFade::out(0.15), DespawnWhenDone));
/// ```
///
/// The marker waits until it has seen the glyph with at least one of [`GridPop`], [`GridFlash`],
/// [`GridFade`], [`GridShake`], [`GridBump`], [`GridBounce`], [`GridSpin`], or a [`GridSlide`]. It
/// is armed the moment such an effect is added, so even an effect that ends within the same frame
/// still leads to the despawn. After that, once none of them is left, the glyph is despawned with
/// its children. The order of
/// the inserts does not matter: the marker may come a frame before its effect, and the glyph
/// stays until the effect has run. A marker that never gets an effect or slide keeps its glyph,
/// and an effect that lasts forever (for example [`GridBounce::forever`]) never ends, so it keeps
/// the glyph too.
///
/// The methods [`GridFade::then_despawn`] and [`GridSlide::then_despawn`] still work and do the
/// same for one effect: use them when one effect ends the glyph, and this marker when several do.
/// The marker is saved, so a load mid-effect still ends with the despawn.
#[derive(Component, Reflect, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[reflect(Component, Default)]
pub struct DespawnWhenDone;

/// Added by the despawn check when it first sees an effect or slide on a [`DespawnWhenDone`]
/// glyph. Saved, so a load mid-effect still ends with the despawn.
#[derive(Component, Reflect, Clone, Copy, Debug, Default)]
#[reflect(Component, Default)]
struct DespawnArmed;

/// Left on a glyph when a [`GridFade`] that despawned it is replaced, until the replacing fade
/// takes the despawn over. Saved, so a load between the two still ends with the despawn.
#[derive(Component, Reflect, Clone, Copy, Debug, Default)]
#[reflect(Component, Default)]
struct CarriedDespawn;

/// How long an effect lasts and how much of that has passed, in virtual seconds.
#[derive(Reflect, Clone, Copy, Debug, PartialEq)]
struct EffectClock {
    duration_seconds: f32,
    elapsed_seconds: f32,
    /// An effect that never ends on its own.
    forever: bool,
}

impl EffectClock {
    const fn new(duration_seconds: f32) -> Self {
        Self {
            duration_seconds,
            elapsed_seconds: 0.0,
            forever: false,
        }
    }

    const fn forever() -> Self {
        Self {
            duration_seconds: 0.0,
            elapsed_seconds: 0.0,
            forever: true,
        }
    }

    /// Whether the duration is a finite number above zero. Any other duration ends at once.
    fn has_usable_duration(&self) -> bool {
        self.duration_seconds.is_finite() && self.duration_seconds > 0.0
    }

    /// The elapsed time, repaired to zero if a savestate left it not finite or negative.
    fn usable_elapsed_seconds(&self) -> f32 {
        if self.elapsed_seconds.is_finite() {
            self.elapsed_seconds.max(0.0)
        } else {
            0.0
        }
    }

    fn is_finished(&self) -> bool {
        if self.forever {
            return false;
        }
        !self.has_usable_duration() || self.usable_elapsed_seconds() >= self.duration_seconds
    }

    /// How far along a timed effect is: 0 at the start, 1 at the end. A forever effect stays at 0.
    fn progress(&self) -> f32 {
        if self.forever {
            return 0.0;
        }
        if !self.has_usable_duration() {
            return 1.0;
        }
        (self.usable_elapsed_seconds() / self.duration_seconds).min(1.0)
    }
}

/// 0 at the start and the end of the effect, 1 in the middle: there and back again.
fn pulse(progress: f32) -> f32 {
    if progress <= 0.0 || progress >= 1.0 {
        0.0
    } else {
        (progress * PI).sin()
    }
}

/// A number that is not finite counts as `fallback`.
fn finite_or(value: f32, fallback: f32) -> f32 {
    if value.is_finite() { value } else { fallback }
}

/// Facts about one glyph that an effect may need.
#[derive(Clone, Copy, Debug)]
struct GlyphEffectContext {
    /// A number that differs from glyph to glyph, for jitter that is the same on every replay.
    seed: u32,
    /// The size of the glyph's cell in pixels.
    cell_size: Vec2,
    /// The alpha of the glyph's foreground.
    foreground_alpha: f32,
}

/// What all the effects on one glyph add up to. Each effect adds to it; the quad is then written
/// once from it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct GlyphEffectLook {
    /// Pixels, `x` right and `y` down. Offsets add.
    offset: Vec2,
    /// A multiple of the normal size. Scales multiply.
    scale: Vec2,
    /// Radians, positive counterclockwise on screen. Rotations add.
    rotation: f32,
    /// A color the foreground blends toward, and how much (0 to 1).
    tint: Option<(LinearRgba, f32)>,
    /// The alpha to draw with instead of the foreground's. Only a fade sets it.
    alpha: Option<f32>,
    /// The layer's, the stack's, and the screen's color effects, which the shader applies to the
    /// color above.
    shader_effects: GridMaterialEffects,
}

impl GlyphEffectLook {
    const NEUTRAL: Self = Self {
        offset: Vec2::ZERO,
        scale: Vec2::ONE,
        rotation: 0.0,
        tint: None,
        alpha: None,
        shader_effects: GridMaterialEffects::NEUTRAL,
    };

    /// How far above the glyph the quad draws: a little when the effects moved or grew it.
    fn depth(&self) -> f32 {
        if self.offset != Vec2::ZERO || self.scale.max_element() > 1.0 {
            RAISED_DEPTH
        } else {
            0.0
        }
    }

    /// The same look with any part that is not finite put back to neutral.
    fn repaired(mut self) -> Self {
        if !self.offset.is_finite() {
            self.offset = Vec2::ZERO;
        }
        if !self.scale.is_finite() {
            self.scale = Vec2::ONE;
        }
        if !self.rotation.is_finite() {
            self.rotation = 0.0;
        }
        self
    }

    /// The color the glyph draws with: the foreground, tinted and faded.
    fn color(&self, foreground: Color) -> Color {
        let mut linear = foreground.to_linear();
        if let Some((target, amount)) = self.tint {
            linear = linear.mix(&target, amount).with_alpha(linear.alpha);
        }
        if let Some(alpha) = self.alpha {
            linear.alpha = alpha;
        }
        Color::from(linear)
    }
}

/// Grows a [`GridGlyph`] to a peak size and back to normal.
///
/// ```ignore
/// commands.entity(piece).insert(GridPop::new(0.15));
/// ```
///
/// The glyph grows about the center of its cell. It lasts `seconds` of virtual time, removes
/// itself, and triggers a [`GridEffectFinished`] (not when it is replaced, removed, or its glyph is
/// despawned). A duration of zero or less, or one that is not finite, ends at once (and a duration
/// that is not finite logs one warning). Inserting a pop again restarts it. The elapsed time is
/// saved, so a load mid-pop resumes it.
#[derive(Component, Reflect, Clone, Copy, Debug, PartialEq)]
#[reflect(Component)]
pub struct GridPop {
    clock: EffectClock,
    peak_scale: f32,
}

impl GridPop {
    /// The size at the middle of a pop, as a multiple of the normal size.
    const DEFAULT_PEAK_SCALE: f32 = 1.4;

    /// A pop that takes `seconds`, growing to 1.4 times the normal size at the middle.
    pub const fn new(seconds: f32) -> Self {
        Self {
            clock: EffectClock::new(seconds),
            peak_scale: Self::DEFAULT_PEAK_SCALE,
        }
    }

    /// The same pop that grows to `peak_scale` times the normal size at the middle. A value that
    /// is not finite counts as 1 (no growth), and a negative one as 0.
    #[must_use]
    pub const fn with_peak_scale(mut self, peak_scale: f32) -> Self {
        self.peak_scale = peak_scale;
        self
    }

    /// The size multiple now.
    fn scale(&self) -> f32 {
        let peak = finite_or(self.peak_scale, 1.0).max(0.0);
        1.0 + (peak - 1.0) * pulse(self.clock.progress())
    }
}

/// Tints a [`GridGlyph`] toward a color and back.
///
/// ```ignore
/// commands.entity(piece).insert(GridFlash::new(Color::WHITE, 0.2));
/// ```
///
/// The glyph's foreground blends fully into the flash color at the middle of the effect (its alpha
/// stays). It lasts `seconds` of virtual time, removes itself, and triggers a
/// [`GridEffectFinished`] (not when it is replaced, removed, or its glyph is despawned). A duration
/// of zero or less, or one that is not finite, ends at once (and a duration that is not finite logs
/// one warning). Inserting a flash again restarts it. The elapsed time is saved.
#[derive(Component, Reflect, Clone, Copy, Debug, PartialEq)]
#[reflect(Component)]
pub struct GridFlash {
    clock: EffectClock,
    color: Color,
}

impl GridFlash {
    /// A flash toward `color` that takes `seconds`.
    pub fn new(color: impl Into<Color>, seconds: f32) -> Self {
        Self {
            clock: EffectClock::new(seconds),
            color: color.into(),
        }
    }
}

/// Fades a [`GridGlyph`] to an alpha. When it ends, the glyph keeps that alpha.
///
/// ```ignore
/// commands.entity(piece).insert(GridFade::out(0.3));
/// commands.entity(piece).insert(GridFade::out(0.3).then_despawn());
/// ```
///
/// The alpha eases in a straight line from the alpha that is drawn when the fade first runs to the
/// target over `seconds` of virtual time. At the end the library writes the target alpha into the
/// glyph's foreground (as [`GridSlide`](super::GridSlide) writes the cell), removes the fade, and
/// triggers a [`GridEffectFinished`] (not when it is replaced, removed, or its glyph is despawned),
/// so the faded look lasts. A duration of zero or less, or one that is not finite, ends at once
/// (and a duration that is not finite logs one warning).
///
/// Inserting a fade again restarts it from the alpha that is drawn at that moment, so a fade that
/// replaces a fade does not jump. The start alpha and the elapsed time are saved.
#[derive(Component, Reflect, Clone, Copy, Debug, PartialEq)]
#[reflect(Component)]
pub struct GridFade {
    clock: EffectClock,
    target_alpha: f32,
    /// The alpha drawn when the fade first ran. `None` until then.
    start_alpha: Option<f32>,
    despawn_when_done: bool,
}

impl GridFade {
    /// A fade to fully see-through (alpha 0) that takes `seconds`.
    pub const fn out(seconds: f32) -> Self {
        Self::to(0.0, seconds)
    }

    /// A fade to `alpha` (0 is see-through, 1 is solid) that takes `seconds`. An alpha that is not
    /// finite changes nothing.
    pub const fn to(alpha: f32, seconds: f32) -> Self {
        Self {
            clock: EffectClock::new(seconds),
            target_alpha: alpha,
            start_alpha: None,
            despawn_when_done: false,
        }
    }

    /// The same fade that despawns the glyph entity (and its children) when it ends, right after
    /// the [`GridEffectFinished`] fires. A fade that replaces this one before it ends keeps the
    /// despawn, even when the replacement does not call `then_despawn` itself.
    ///
    /// ```ignore
    /// commands.entity(piece).insert(GridFade::out(0.3).then_despawn());
    /// ```
    #[must_use]
    pub const fn then_despawn(mut self) -> Self {
        self.despawn_when_done = true;
        self
    }

    /// The alpha the fade starts from: the one drawn when it first ran, else `foreground_alpha`.
    fn start(&self, foreground_alpha: f32) -> f32 {
        self.start_alpha
            .filter(|alpha| alpha.is_finite())
            .unwrap_or(foreground_alpha)
    }

    /// The alpha the glyph ends on, given the alpha it started with.
    fn final_alpha(&self, start_alpha: f32) -> f32 {
        if self.target_alpha.is_finite() {
            self.target_alpha.clamp(0.0, 1.0)
        } else {
            start_alpha
        }
    }

    /// The alpha now.
    fn alpha(&self, foreground_alpha: f32) -> f32 {
        let start = self.start(foreground_alpha);
        start + (self.final_alpha(start) - start) * self.clock.progress()
    }
}

/// Jitters a [`GridGlyph`] around its place, for a hit or a rattle.
///
/// ```ignore
/// commands.entity(monster).insert(GridShake::new(2.0, 0.3)); // pixels, seconds
/// commands.entity(machine).insert(GridShake::forever(1.0));
/// ```
///
/// Up to `pixels` in each direction (`x` right, `y` down), a new jump 30 times a second. About 3
/// to 4 pixels makes a clear hit shake on a 16-pixel cell. The jitter comes from a hash of a seed
/// and the time step, not from a random generator, so the same moment looks the same on every
/// replay and after a seek. The seed is taken from the glyph entity the first time the shake runs
/// and is saved with it, so a load in the middle of a shake replays the same jitter even when the
/// entity has a different id. A timed shake dies down to nothing
/// over its `seconds`, removes itself, and triggers a [`GridEffectFinished`] (not when it is
/// replaced, removed, or its glyph is despawned). A forever shake runs until you remove the
/// component and triggers nothing. A duration of zero or less, or one that is not finite, ends at
/// once (and a duration that is not finite logs one warning). A negative or non-finite `pixels`
/// counts as 0. The elapsed time is saved.
#[derive(Component, Reflect, Clone, Copy, Debug, PartialEq)]
#[reflect(Component)]
pub struct GridShake {
    clock: EffectClock,
    pixels: f32,
    /// The jitter seed. `None` until the shake first runs, when it takes the entity's index.
    seed: Option<u32>,
}

impl GridShake {
    /// A shake of up to `pixels` that dies down over `seconds`.
    pub const fn new(pixels: f32, seconds: f32) -> Self {
        Self {
            clock: EffectClock::new(seconds),
            pixels,
            seed: None,
        }
    }

    /// A shake of up to `pixels` that never dies down and never ends until it is removed.
    pub const fn forever(pixels: f32) -> Self {
        Self {
            clock: EffectClock::forever(),
            pixels,
            seed: None,
        }
    }

    /// The jitter now, in pixels with `y` down.
    fn offset(&self, seed: u32) -> Vec2 {
        let amplitude = finite_or(self.pixels, 0.0).max(0.0);
        let envelope = if self.clock.forever {
            1.0
        } else {
            1.0 - self.clock.progress()
        };
        let step = (self.clock.usable_elapsed_seconds() * SHAKE_STEPS_PER_SECOND).floor() as i32;
        let position = IVec2::new(step, seed.cast_signed());
        let jitter = Vec2::new(
            hash_to_unit(cell_hash(position, 1)),
            hash_to_unit(cell_hash(position, 2)),
        ) * 2.0
            - Vec2::ONE;
        jitter * amplitude * envelope
    }
}

/// Nudges a [`GridGlyph`] toward a neighbor cell and back, like an attack.
///
/// ```ignore
/// commands.entity(player).insert(GridBump::toward(IVec2::X, 0.12));
/// ```
///
/// `direction` is in cells, `x` right and `y` down, normally one step such as `IVec2::X`. The
/// glyph moves a share of a cell (half by default) that way at the middle of the effect and is back
/// at the end. It lasts `seconds`, removes itself, and triggers a [`GridEffectFinished`] (not when
/// it is replaced, removed, or its glyph is despawned). A duration of zero or less, or one that is
/// not finite, ends at once (and a duration that is not finite logs one warning). The elapsed time
/// is saved.
#[derive(Component, Reflect, Clone, Copy, Debug, PartialEq)]
#[reflect(Component)]
pub struct GridBump {
    clock: EffectClock,
    direction: IVec2,
    share: f32,
}

impl GridBump {
    /// The share of a cell a bump moves by default.
    const DEFAULT_SHARE: f32 = 0.5;

    /// A bump toward the neighbor cell in `direction` that takes `seconds`.
    pub const fn toward(direction: IVec2, seconds: f32) -> Self {
        Self {
            clock: EffectClock::new(seconds),
            direction,
            share: Self::DEFAULT_SHARE,
        }
    }

    /// The same bump that moves `share` of a cell at its peak instead of half. A value that is not
    /// finite counts as 0.
    #[must_use]
    pub const fn with_share(mut self, share: f32) -> Self {
        self.share = share;
        self
    }

    /// The move now, in pixels with `y` down.
    fn offset(&self, cell_size: Vec2) -> Vec2 {
        self.direction.as_vec2()
            * cell_size
            * finite_or(self.share, 0.0)
            * pulse(self.clock.progress())
    }
}

/// Hops a [`GridGlyph`] up and down, like a pointer arrow that asks for a click.
///
/// ```ignore
/// commands.entity(arrow).insert(GridBounce::forever(3.0, 0.6)); // pixels, seconds per bounce
/// commands.entity(coin).insert(GridBounce::times(4.0, 0.3, 2));
/// ```
///
/// Each bounce lifts the glyph up to `pixels` and sets it back down, on a parabola, taking
/// `seconds_per_bounce`. A forever bounce runs until you remove the component and triggers
/// nothing. A counted bounce removes itself after its bounces and triggers a
/// [`GridEffectFinished`] (not when it is replaced, removed, or its glyph is despawned). A
/// `seconds_per_bounce` of zero or less, or one that is not finite, makes a counted bounce end at
/// once (a forever one stays still), and a negative or non-finite `pixels` counts as 0. The elapsed
/// time is saved.
#[derive(Component, Reflect, Clone, Copy, Debug, PartialEq)]
#[reflect(Component)]
pub struct GridBounce {
    clock: EffectClock,
    pixels: f32,
    seconds_per_bounce: f32,
}

impl GridBounce {
    /// A bounce up to `pixels` high that repeats until it is removed, one bounce every
    /// `seconds_per_bounce`.
    pub const fn forever(pixels: f32, seconds_per_bounce: f32) -> Self {
        Self {
            clock: EffectClock::forever(),
            pixels,
            seconds_per_bounce,
        }
    }

    /// A bounce up to `pixels` high that repeats `count` times, one every `seconds_per_bounce`,
    /// then ends.
    pub const fn times(pixels: f32, seconds_per_bounce: f32, count: u32) -> Self {
        Self {
            clock: EffectClock::new(seconds_per_bounce * count as f32),
            pixels,
            seconds_per_bounce,
        }
    }

    /// The lift now, in pixels (positive is up).
    fn lift(&self) -> f32 {
        if !(self.seconds_per_bounce.is_finite() && self.seconds_per_bounce > 0.0) {
            return 0.0;
        }
        let phase = (self.clock.usable_elapsed_seconds() % self.seconds_per_bounce)
            / self.seconds_per_bounce;
        finite_or(self.pixels, 0.0).max(0.0) * 4.0 * phase * (1.0 - phase)
    }
}

/// Turns a [`GridGlyph`] about the center of its cell.
///
/// ```ignore
/// commands.entity(gear).insert(GridSpin::forever(0.5)); // half a turn each second
/// commands.entity(coin).insert(GridSpin::turns(1.0, 0.4));
/// ```
///
/// A positive rate turns clockwise as seen on screen, a negative one counterclockwise. A forever
/// spin runs until you remove the component and triggers nothing. A counted spin turns through its
/// `turns` over its `seconds` at an even rate, removes itself, and triggers a
/// [`GridEffectFinished`] (not when it is replaced, removed, or its glyph is despawned). A counted
/// spin that is not a whole number of turns snaps back to upright at the end. A duration of zero or
/// less, or one that is not finite, ends at once (and a duration that is not finite logs one
/// warning). A rate that is not finite counts as 0. The elapsed time is saved.
#[derive(Component, Reflect, Clone, Copy, Debug, PartialEq)]
#[reflect(Component)]
pub struct GridSpin {
    clock: EffectClock,
    turns_per_second: f32,
}

impl GridSpin {
    /// A spin of `turns_per_second` full turns each second that runs until it is removed.
    pub const fn forever(turns_per_second: f32) -> Self {
        Self {
            clock: EffectClock::forever(),
            turns_per_second,
        }
    }

    /// A spin through `turns` full turns that takes `seconds`, then ends.
    pub fn turns(turns: f32, seconds: f32) -> Self {
        let turns_per_second = if seconds.is_finite() && seconds > 0.0 {
            turns / seconds
        } else {
            0.0
        };
        Self {
            clock: EffectClock::new(seconds),
            turns_per_second,
        }
    }

    /// The angle now, in radians, positive counterclockwise on screen.
    fn rotation(&self) -> f32 {
        let rate = finite_or(self.turns_per_second, 0.0);
        let elapsed = self.clock.usable_elapsed_seconds();
        let turns = if self.clock.forever {
            (rate * elapsed).rem_euclid(1.0)
        } else {
            rate * elapsed.min(self.clock.duration_seconds)
        };
        -TAU * turns
    }
}

/// An effect on a glyph that adds to the glyph's look and may end after a set time.
trait GlyphEffect: Component<Mutability = Mutable> + Copy {
    const KIND: GridEffectKind;

    fn clock(&self) -> &EffectClock;

    fn clock_mut(&mut self) -> &mut EffectClock;

    /// Adds what this effect does now to `look`.
    fn contribute(&self, look: &mut GlyphEffectLook, context: &GlyphEffectContext);

    /// Called every frame before the effect advances, for effects that fix something about their
    /// glyph the first time they run.
    fn begin(&mut self, _entity: Entity) {}

    /// What the effect leaves on the glyph when it ends.
    fn finish(&self, _glyph: &mut GridGlyph) {}

    /// Whether the glyph entity is despawned when the effect ends.
    fn despawns_when_done(&self) -> bool {
        false
    }
}

macro_rules! clock_accessors {
    () => {
        fn clock(&self) -> &EffectClock {
            &self.clock
        }

        fn clock_mut(&mut self) -> &mut EffectClock {
            &mut self.clock
        }
    };
}

impl GlyphEffect for GridPop {
    const KIND: GridEffectKind = GridEffectKind::Pop;
    clock_accessors!();

    fn contribute(&self, look: &mut GlyphEffectLook, _context: &GlyphEffectContext) {
        look.scale *= self.scale();
    }
}

impl GlyphEffect for GridFlash {
    const KIND: GridEffectKind = GridEffectKind::Flash;
    clock_accessors!();

    fn contribute(&self, look: &mut GlyphEffectLook, _context: &GlyphEffectContext) {
        look.tint = Some((self.color.to_linear(), pulse(self.clock.progress())));
    }
}

impl GlyphEffect for GridFade {
    const KIND: GridEffectKind = GridEffectKind::Fade;
    clock_accessors!();

    fn contribute(&self, look: &mut GlyphEffectLook, context: &GlyphEffectContext) {
        look.alpha = Some(self.alpha(context.foreground_alpha));
    }

    fn finish(&self, glyph: &mut GridGlyph) {
        let foreground = glyph.foreground();
        let start = self.start(foreground.alpha());
        glyph.set_foreground(foreground.with_alpha(self.final_alpha(start)));
    }

    fn despawns_when_done(&self) -> bool {
        self.despawn_when_done
    }
}

impl GlyphEffect for GridShake {
    const KIND: GridEffectKind = GridEffectKind::Shake;
    clock_accessors!();

    fn contribute(&self, look: &mut GlyphEffectLook, context: &GlyphEffectContext) {
        look.offset += self.offset(self.seed.unwrap_or(context.seed));
    }

    fn begin(&mut self, entity: Entity) {
        if self.seed.is_none() {
            self.seed = Some(entity.index_u32());
        }
    }
}

impl GlyphEffect for GridBump {
    const KIND: GridEffectKind = GridEffectKind::Bump;
    clock_accessors!();

    fn contribute(&self, look: &mut GlyphEffectLook, context: &GlyphEffectContext) {
        look.offset += self.offset(context.cell_size);
    }
}

impl GlyphEffect for GridBounce {
    const KIND: GridEffectKind = GridEffectKind::Bounce;
    clock_accessors!();

    fn contribute(&self, look: &mut GlyphEffectLook, _context: &GlyphEffectContext) {
        look.offset.y -= self.lift();
    }
}

impl GlyphEffect for GridSpin {
    const KIND: GridEffectKind = GridEffectKind::Spin;
    clock_accessors!();

    fn contribute(&self, look: &mut GlyphEffectLook, _context: &GlyphEffectContext) {
        look.rotation += self.rotation();
    }
}

/// The effect logic that needs no renderer: the saved components, the systems that time effects
/// and end them, the despawn bookkeeping, and the observers that carry a despawn over a replaced
/// fade. [`HeadlessTerminalPlugin`](super::HeadlessTerminalPlugin) runs it, so a headless test sees
/// effects finish and glyphs despawn. It is added through `add_headless_parts`, which
/// `TerminalPlugin` calls too, so the plugin below must not repeat any of it.
pub(super) fn add_glyph_effect_logic(app: &mut App) {
    app.register_saved_component::<GridPop>()
        .register_saved_component::<GridFlash>()
        .register_saved_component::<GridFade>()
        .register_saved_component::<GridShake>()
        .register_saved_component::<GridBump>()
        .register_saved_component::<GridBounce>()
        .register_saved_component::<GridSpin>()
        .register_saved_component::<DespawnWhenDone>()
        .register_saved_component::<DespawnArmed>()
        .register_saved_component::<CarriedDespawn>()
        .add_observer(arm_on_effect_added::<GridPop>)
        .add_observer(arm_on_effect_added::<GridFlash>)
        .add_observer(arm_on_effect_added::<GridFade>)
        .add_observer(arm_on_effect_added::<GridShake>)
        .add_observer(arm_on_effect_added::<GridBump>)
        .add_observer(arm_on_effect_added::<GridBounce>)
        .add_observer(arm_on_effect_added::<GridSpin>)
        .add_observer(arm_on_effect_added::<GridSlide>)
        .add_observer(carry_fade_despawn)
        .add_observer(drop_carried_despawn)
        .add_systems(
            Update,
            (
                begin_fades.before(advance_effects::<GridFade>),
                advance_effects::<GridPop>,
                advance_effects::<GridFlash>,
                advance_effects::<GridFade>,
                advance_effects::<GridShake>,
                advance_effects::<GridBump>,
                advance_effects::<GridBounce>,
                advance_effects::<GridSpin>,
            ),
        )
        .add_systems(
            PostUpdate,
            // Effects and slides that ended in Update are removed by now, because commands
            // apply at the end of that schedule. Where the drawing sync does not exist (a
            // headless app), the ordering has nothing to order against and is skipped.
            despawn_finished_glyphs.before(sync_glyph_drawings),
        );
}

/// Draws the effects: the system that writes each effect's look to the glyph's drawing quad. The
/// effect logic itself comes from `add_glyph_effect_logic`, through `add_headless_parts`.
pub(super) struct GridGlyphEffectsPlugin;

impl Plugin for GridGlyphEffectsPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            PostUpdate,
            apply_glyph_effects
                .after(sync_glyph_drawings)
                .before(TransformSystems::Propagate)
                .before(AssetEventSystems),
        );
    }
}

/// The glyphs that carry [`DespawnWhenDone`], were seen with an effect or slide, and have none
/// left.
type FinishedGlyphs = (
    With<DespawnWhenDone>,
    With<DespawnArmed>,
    Without<GridPop>,
    Without<GridFlash>,
    Without<GridFade>,
    Without<GridShake>,
    Without<GridBump>,
    Without<GridBounce>,
    Without<GridSpin>,
    Without<GridSlide>,
);

/// The [`DespawnWhenDone`] glyphs that are not armed yet but have an effect or a slide now.
type UnarmedActiveGlyphs = (
    With<DespawnWhenDone>,
    Without<DespawnArmed>,
    Or<(
        With<GridPop>,
        With<GridFlash>,
        With<GridFade>,
        With<GridShake>,
        With<GridBump>,
        With<GridBounce>,
        With<GridSpin>,
        With<GridSlide>,
    )>,
);

/// Arms a [`DespawnWhenDone`] glyph the moment an effect or slide is added, so an effect that
/// starts and ends before `PostUpdate` still leads to the despawn.
fn arm_on_effect_added<E: Component>(
    added: On<Add<E>>,
    unarmed: Query<(), (With<DespawnWhenDone>, Without<DespawnArmed>)>,
    mut commands: Commands,
) {
    if unarmed.contains(added.entity) {
        commands.entity(added.entity).insert(DespawnArmed);
    }
}

/// Remembers that a fade which is about to be replaced or removed despawned its glyph, so the
/// fade that replaces it keeps doing so.
fn carry_fade_despawn(
    replaced: On<Discard<GridFade>>,
    fades: Query<&GridFade>,
    mut commands: Commands,
) {
    if fades
        .get(replaced.entity)
        .is_ok_and(|fade| fade.despawn_when_done)
    {
        // The glyph may be despawning right now, so a missing entity is expected here.
        commands.entity(replaced.entity).try_insert(CarriedDespawn);
    }
}

/// Forgets the carried despawn when the fade is removed for good, so a cancelled fade does not
/// pass its despawn on to a much later one.
///
/// A removal fires `Discard` first, whose observer only queues the marker, so the marker is not
/// there yet when this runs. The removal is queued unconditionally and runs after that insert;
/// `try_remove` does nothing when the marker or the entity is already gone.
fn drop_carried_despawn(removed: On<Remove<GridFade>>, mut commands: Commands) {
    commands
        .entity(removed.entity)
        .try_remove::<CarriedDespawn>();
}

/// Arms each [`DespawnWhenDone`] glyph that has an effect or slide, and despawns each armed one
/// that has none left.
fn despawn_finished_glyphs(
    unarmed: Query<Entity, UnarmedActiveGlyphs>,
    finished: Query<Entity, FinishedGlyphs>,
    mut commands: Commands,
) {
    for glyph in &unarmed {
        commands.entity(glyph).insert(DespawnArmed);
    }
    for glyph in &finished {
        commands.entity(glyph).despawn();
    }
}

/// A fading glyph as `begin_fades` reads it: the fade, the glyph, its drawing children, and
/// whether it carries the despawn of a fade it replaced.
type FadingGlyph = (
    Entity,
    &'static mut GridFade,
    &'static GridGlyph,
    Option<&'static Children>,
    Has<CarriedDespawn>,
);

/// Fixes the start of each fade that has not run yet to the alpha its glyph is drawn with now, so
/// a fade that replaces a fade carries on from where the first one was. It runs in `Update`, before
/// the frame's drawing sync in `PostUpdate`, so "now" is the alpha shown on the last frame.
fn begin_fades(
    mut fades: Query<FadingGlyph>,
    drawings: Query<&MeshMaterial2d<GridGlyphMaterial>, With<GlyphDrawing>>,
    materials: Option<Res<Assets<GridGlyphMaterial>>>,
    mut commands: Commands,
) {
    for (entity, mut fade, glyph, children, carried_despawn) in &mut fades {
        if carried_despawn {
            fade.despawn_when_done = true;
            commands.entity(entity).remove::<CarriedDespawn>();
        }
        if fade.start_alpha.is_some() {
            continue;
        }
        // The drawing may not exist yet, which is normal at startup: the foreground is what shows.
        // A headless app has no materials at all, and nothing is drawn there either.
        let drawn = children
            .into_iter()
            .flat_map(|children| children.iter())
            .find_map(|child| drawings.get(child).ok())
            .and_then(|handle| materials.as_ref()?.get(&handle.0))
            .map(|material| material.glyph.color().w);
        fade.start_alpha = Some(drawn.unwrap_or_else(|| glyph.foreground().alpha()));
    }
}

/// Moves every running effect of one kind on by the frame's virtual time, and ends the ones that
/// are done.
fn advance_effects<E: GlyphEffect>(
    time: Res<Time>,
    mut effects: Query<(Entity, &mut E)>,
    mut commands: Commands,
) {
    let delta_seconds = finite_or(time.delta_secs(), 0.0).max(0.0);
    for (entity, mut effect) in &mut effects {
        effect.begin(entity);
        let clock = effect.clock_mut();
        if !clock.forever
            && clock.usable_elapsed_seconds() <= 0.0
            && !clock.duration_seconds.is_finite()
        {
            warn!(
                "{:?} effect on {entity} has a duration that is not finite; it ends at once",
                E::KIND
            );
        }
        clock.elapsed_seconds = clock.usable_elapsed_seconds() + delta_seconds;
        if clock.is_finished() {
            commands.queue(move |world: &mut World| end_finished_effect::<E>(world, entity));
        }
    }
}

/// Removes the glyph's effect and triggers [`GridEffectFinished`], but only if the effect still on
/// the entity is done: a caller may have inserted a replacement after this frame's advance, and
/// that one must run its course. A glyph that is gone is normal (despawned mid-effect).
fn end_finished_effect<E: GlyphEffect>(world: &mut World, entity: Entity) {
    let Some(&effect) = world.get::<E>(entity) else {
        return;
    };
    if !effect.clock().is_finished() {
        return;
    }
    if let Some(mut glyph) = world.get_mut::<GridGlyph>(entity) {
        effect.finish(&mut glyph);
    }
    world.entity_mut(entity).remove::<E>();
    world.trigger(GridEffectFinished {
        entity,
        effect: E::KIND,
    });
    if effect.despawns_when_done() {
        // An observer of the event may have despawned the glyph already, which is fine.
        let _was_present = world.despawn(entity);
    }
}

type EffectedGlyph = (
    Ref<'static, GridGlyph>,
    Option<&'static GridPop>,
    Option<&'static GridFlash>,
    Option<&'static GridFade>,
    Option<&'static GridShake>,
    Option<&'static GridBump>,
    Option<&'static GridBounce>,
    Option<&'static GridSpin>,
    Ref<'static, ChildOf>,
);

/// The effects that are on one glyph now.
struct ActiveEffects<'a> {
    pop: Option<&'a GridPop>,
    flash: Option<&'a GridFlash>,
    fade: Option<&'a GridFade>,
    shake: Option<&'a GridShake>,
    bump: Option<&'a GridBump>,
    bounce: Option<&'a GridBounce>,
    spin: Option<&'a GridSpin>,
}

impl ActiveEffects<'_> {
    fn any(&self) -> bool {
        self.pop.is_some()
            || self.flash.is_some()
            || self.fade.is_some()
            || self.shake.is_some()
            || self.bump.is_some()
            || self.bounce.is_some()
            || self.spin.is_some()
    }

    /// What every effect adds up to.
    fn look(&self, context: &GlyphEffectContext) -> GlyphEffectLook {
        let mut look = GlyphEffectLook::NEUTRAL;
        contribute_from(self.pop, &mut look, context);
        contribute_from(self.flash, &mut look, context);
        contribute_from(self.fade, &mut look, context);
        contribute_from(self.shake, &mut look, context);
        contribute_from(self.bump, &mut look, context);
        contribute_from(self.bounce, &mut look, context);
        contribute_from(self.spin, &mut look, context);
        look.repaired()
    }
}

fn contribute_from<E: GlyphEffect>(
    effect: Option<&E>,
    look: &mut GlyphEffectLook,
    context: &GlyphEffectContext,
) {
    if let Some(effect) = effect {
        effect.contribute(look, context);
    }
}

/// The glyphs that lost an effect component since this system last ran, so they get reset.
#[derive(SystemParam)]
struct RemovedEffects<'w, 's> {
    pops: RemovedComponents<'w, 's, GridPop>,
    flashes: RemovedComponents<'w, 's, GridFlash>,
    fades: RemovedComponents<'w, 's, GridFade>,
    shakes: RemovedComponents<'w, 's, GridShake>,
    bumps: RemovedComponents<'w, 's, GridBump>,
    bounces: RemovedComponents<'w, 's, GridBounce>,
    spins: RemovedComponents<'w, 's, GridSpin>,
}

impl RemovedEffects<'_, '_> {
    fn glyphs(&mut self) -> EntityHashSet {
        let mut removed = EntityHashSet::default();
        removed.extend(self.pops.read());
        removed.extend(self.flashes.read());
        removed.extend(self.fades.read());
        removed.extend(self.shakes.read());
        removed.extend(self.bumps.read());
        removed.extend(self.bounces.read());
        removed.extend(self.spins.read());
        removed
    }
}

/// Layers that were moved to another parent or that just became layers.
// `Added`, not `Changed<TerminalGrid>`: writing cells changes the grid, often every frame.
type MovedLayerFilter = (
    With<TerminalGrid>,
    Or<(Changed<ChildOf>, Added<TerminalGrid>)>,
);

/// Where a glyph's layer, stack, and screen color effects come from.
#[derive(SystemParam)]
struct GlyphLayerEffects<'w, 's> {
    layers:
        Query<'w, 's, (Option<&'static LayerEffect>, Option<&'static ChildOf>), With<TerminalGrid>>,
    stacks: Query<'w, 's, &'static LayerEffect, With<GridStack>>,
    screen_effect: Res<'w, ScreenEffect>,
    changed: Query<'w, 's, (), Changed<LayerEffect>>,
    /// Layers that were moved to another parent or that just became layers.
    moved: Query<'w, 's, (), MovedLayerFilter>,
    removed: RemovedComponents<'w, 's, LayerEffect>,
}

impl GlyphLayerEffects<'_, '_> {
    /// Whether any layer, stack, or screen effect changed since this system last ran, or a layer
    /// moved to another stack (which can change the stack effect its glyphs follow).
    fn any_changed(&mut self) -> bool {
        let removed = self.removed.read().count() > 0;
        self.screen_effect.is_changed()
            || !self.changed.is_empty()
            || !self.moved.is_empty()
            || removed
    }

    /// The effects for glyphs on `layer`, composed like a grid drawing's. A glyph whose parent is
    /// not a layer (it is not drawn) gets none, and so does one whose layer is not loaded yet.
    fn for_layer(&self, layer: Entity) -> GridMaterialEffects {
        let Ok((layer_effect, layer_parent)) = self.layers.get(layer) else {
            return GridMaterialEffects::NEUTRAL;
        };
        let stack_effect = layer_parent.and_then(|parent| self.stacks.get(parent.parent()).ok());
        compose_effects(layer_effect, stack_effect, &self.screen_effect)
    }
}

/// Writes each glyph drawing's position, rotation, size, and color from its glyph's effects, and
/// its layer's, stack's, and screen's color effects, only when they differ. The drawing quad
/// belongs to the library, so the glyph's own `Transform` is never touched.
///
/// A glyph with no effect is left alone unless something changed: its foreground, its drawing, its
/// parent, a color effect of its layer, stack, or the screen, or an effect it just lost (so the
/// drawing is reset). A drawing whose glyph is gone is skipped: it is about to be despawned with
/// it. A glyph whose material is gone from its asset collection logs one warning, and the other
/// glyphs are still written.
fn apply_glyph_effects(
    mut drawings: Query<(
        &ChildOf,
        Ref<GlyphDrawing>,
        &MeshMaterial2d<GridGlyphMaterial>,
        &mut Transform,
    )>,
    glyphs: Query<EffectedGlyph>,
    mut layer_effects: GlyphLayerEffects,
    mut removed: RemovedEffects,
    mut materials: ResMut<Assets<GridGlyphMaterial>>,
    mut warned: Local<EntityHashSet>,
) {
    let removed = removed.glyphs();
    let any_layer_effect_changed = layer_effects.any_changed();
    warned.retain(|&glyph| glyphs.contains(glyph));
    for (parent, drawing, handle, mut transform) in &mut drawings {
        let glyph_entity = parent.parent();
        let Ok((glyph, pop, flash, fade, shake, bump, bounce, spin, glyph_parent)) =
            glyphs.get(glyph_entity)
        else {
            continue;
        };
        let active = ActiveEffects {
            pop,
            flash,
            fade,
            shake,
            bump,
            bounce,
            spin,
        };
        if !active.any()
            && !any_layer_effect_changed
            && !glyph.is_changed()
            && !glyph_parent.is_changed()
            && !drawing.is_changed()
            && !removed.contains(&glyph_entity)
        {
            continue;
        }
        let base_scale = drawing.base_scale;
        let mut look = active.look(&GlyphEffectContext {
            seed: glyph_entity.index_u32(),
            cell_size: base_scale.truncate(),
            foreground_alpha: glyph.foreground().alpha(),
        });
        look.shader_effects = layer_effects.for_layer(glyph_parent.parent());
        let translation = Vec3::new(look.offset.x, -look.offset.y, look.depth());
        if transform.translation != translation {
            transform.translation = translation;
        }
        let rotation = Quat::from_rotation_z(look.rotation);
        if transform.rotation != rotation {
            transform.rotation = rotation;
        }
        let scale = (base_scale.truncate() * look.scale).extend(base_scale.z);
        if transform.scale != scale {
            transform.scale = scale;
        }
        let wanted = GridGlyphPaint::vector_of(look.color(glyph.foreground()));
        let Some(current) = materials.get(&handle.0) else {
            if warned.insert(glyph_entity) {
                warn!(
                    "the material of GridGlyph {glyph_entity} is not in Assets<GridGlyphMaterial>"
                );
            }
            continue;
        };
        // Bevy uploads a flagged material again, so only a real change may take `get_mut`.
        if (current.glyph.color() != wanted || current.effects != look.shader_effects)
            && let Some(mut material) = materials.get_mut(&handle.0)
        {
            material.glyph.set_color(wanted);
            material.effects = look.shader_effects;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use bevy::ecs::system::RunSystemOnce;

    use super::*;
    use crate::terminal::atlas::AtlasLayout;

    #[derive(Resource, Default)]
    struct Finished(Vec<GridEffectKind>);

    fn effect_app() -> App {
        let mut app = App::new();
        app.init_resource::<Time>()
            .init_resource::<Finished>()
            .add_systems(
                Update,
                (
                    advance_effects::<GridPop>,
                    advance_effects::<GridFlash>,
                    advance_effects::<GridFade>,
                    advance_effects::<GridShake>,
                    advance_effects::<GridBump>,
                    advance_effects::<GridBounce>,
                    advance_effects::<GridSpin>,
                ),
            )
            .add_observer(
                |done: On<GridEffectFinished>, mut finished: ResMut<Finished>| {
                    finished.0.push(done.effect);
                },
            );
        app
    }

    fn tick(app: &mut App, seconds: f32) {
        app.world_mut()
            .resource_mut::<Time>()
            .advance_by(Duration::from_secs_f32(seconds));
        app.update();
    }

    fn finished(app: &App) -> Vec<GridEffectKind> {
        app.world().resource::<Finished>().0.clone()
    }

    fn at(mut clock: EffectClock, elapsed_seconds: f32) -> EffectClock {
        clock.elapsed_seconds = elapsed_seconds;
        clock
    }

    fn context() -> GlyphEffectContext {
        GlyphEffectContext {
            seed: 7,
            cell_size: Vec2::new(16.0, 16.0),
            foreground_alpha: 1.0,
        }
    }

    fn near(actual: f32, expected: f32) -> bool {
        (actual - expected).abs() < 1e-4
    }

    fn drawn_material() -> GridGlyphMaterial {
        GridGlyphMaterial::new(
            Handle::default(),
            &AtlasLayout::with_dimensions(UVec2::new(8, 16), 4, 4, 1),
            1,
            0,
            Color::WHITE,
        )
    }

    #[test]
    fn a_pop_starts_and_ends_at_normal_size_and_peaks_in_the_middle() {
        let mut pop = GridPop::new(1.0);
        assert!(near(pop.scale(), 1.0));
        pop.clock = at(pop.clock, 0.5);
        assert!(near(pop.scale(), 1.4));
        pop.clock = at(pop.clock, 1.0);
        assert!(near(pop.scale(), 1.0));
        pop = GridPop::new(1.0).with_peak_scale(2.0);
        pop.clock = at(pop.clock, 0.5);
        assert!(near(pop.scale(), 2.0));
    }

    #[test]
    fn a_flash_blends_to_its_color_in_the_middle_and_keeps_the_alpha() {
        let base = Color::linear_rgba(0.0, 0.0, 0.0, 0.5);
        let drawn = |flash: &GridFlash| {
            let mut look = GlyphEffectLook::NEUTRAL;
            flash.contribute(&mut look, &context());
            look.color(base).to_linear()
        };
        let mut flash = GridFlash::new(Color::WHITE, 1.0);
        assert_eq!(drawn(&flash), base.to_linear());
        flash.clock = at(flash.clock, 0.5);
        let middle = drawn(&flash);
        assert!(near(middle.red, 1.0));
        assert!(near(middle.alpha, 0.5));
        flash.clock = at(flash.clock, 1.0);
        assert_eq!(drawn(&flash), base.to_linear());
    }

    #[test]
    fn a_fade_moves_the_alpha_in_a_straight_line_to_its_target() {
        let mut fade = GridFade::to(0.2, 1.0);
        assert!(near(fade.alpha(1.0), 1.0));
        fade.clock = at(fade.clock, 0.5);
        assert!(near(fade.alpha(1.0), 0.6));
        fade.clock = at(fade.clock, 1.0);
        assert!(near(fade.alpha(1.0), 0.2));
        assert!(near(GridFade::to(f32::NAN, 1.0).final_alpha(0.7), 0.7));
    }

    #[test]
    fn a_finished_fade_keeps_its_alpha_and_triggers_once() {
        let mut app = effect_app();
        let glyph = app
            .world_mut()
            .spawn((
                GridGlyph::new('a', Color::srgba(1.0, 0.0, 0.0, 1.0)),
                GridFade::out(1.0),
            ))
            .id();
        tick(&mut app, 0.5);
        assert!(app.world().get::<GridFade>(glyph).is_some());
        assert!(finished(&app).is_empty());
        tick(&mut app, 0.6);
        assert!(app.world().get::<GridFade>(glyph).is_none());
        assert_eq!(finished(&app), vec![GridEffectKind::Fade]);
        let alpha = app
            .world()
            .get::<GridGlyph>(glyph)
            .map(|glyph| glyph.foreground().alpha());
        assert_eq!(alpha, Some(0.0));
        tick(&mut app, 0.5);
        assert_eq!(finished(&app).len(), 1);
    }

    #[test]
    fn a_fade_that_then_despawns_removes_the_glyph_after_the_event() {
        let mut app = effect_app();
        let glyph = app
            .world_mut()
            .spawn((
                GridGlyph::new('a', Color::WHITE),
                GridFade::out(0.5).then_despawn(),
            ))
            .id();
        tick(&mut app, 0.3);
        assert!(app.world().get_entity(glyph).is_ok());
        tick(&mut app, 0.3);
        assert!(app.world().get_entity(glyph).is_err());
        assert_eq!(finished(&app), vec![GridEffectKind::Fade]);
    }

    #[test]
    fn a_fade_that_replaces_a_fade_starts_from_the_alpha_that_is_drawn() -> Result {
        let mut world = World::new();
        world.init_resource::<Assets<GridGlyphMaterial>>();
        let glyph = world.spawn(GridGlyph::new('a', Color::WHITE)).id();
        let mut material = drawn_material();
        let mut paint = material.glyph;
        paint.set_color(Vec4::new(1.0, 1.0, 1.0, 0.4));
        material.glyph = paint;
        let handle = world
            .resource_mut::<Assets<GridGlyphMaterial>>()
            .add(material);
        world.spawn((
            ChildOf(glyph),
            GlyphDrawing {
                base_scale: Vec3::ONE,
            },
            MeshMaterial2d(handle),
        ));
        world.entity_mut(glyph).insert(GridFade::out(1.0));
        world
            .run_system_once(begin_fades)
            .expect("the system parameters exist");
        let start = world
            .get::<GridFade>(glyph)
            .and_then(|fade| fade.start_alpha);
        assert_eq!(start, Some(0.4));
        // A fade that has started keeps its start.
        world
            .run_system_once(begin_fades)
            .expect("the system parameters exist");
        assert_eq!(
            world
                .get::<GridFade>(glyph)
                .and_then(|fade| fade.start_alpha),
            Some(0.4)
        );
        Ok(())
    }

    #[test]
    fn a_pop_and_a_flash_report_their_own_kind_when_they_end() {
        let mut app = effect_app();
        app.world_mut().spawn((
            GridGlyph::new('a', Color::WHITE),
            GridPop::new(0.1),
            GridFlash::new(Color::BLACK, 0.2),
        ));
        tick(&mut app, 0.15);
        assert_eq!(finished(&app), vec![GridEffectKind::Pop]);
        tick(&mut app, 0.15);
        assert_eq!(
            finished(&app),
            vec![GridEffectKind::Pop, GridEffectKind::Flash]
        );
    }

    #[test]
    fn inserting_an_effect_again_restarts_it_and_fires_nothing_for_the_old_one() {
        let mut app = effect_app();
        let glyph = app
            .world_mut()
            .spawn((GridGlyph::new('a', Color::WHITE), GridPop::new(1.0)))
            .id();
        tick(&mut app, 0.0);
        tick(&mut app, 0.8);
        app.world_mut().entity_mut(glyph).insert(GridPop::new(1.0));
        tick(&mut app, 0.5);
        assert!(app.world().get::<GridPop>(glyph).is_some());
        assert!(finished(&app).is_empty());
        tick(&mut app, 0.6);
        assert_eq!(finished(&app), vec![GridEffectKind::Pop]);
    }

    #[test]
    fn a_zero_negative_or_non_finite_duration_ends_at_once_and_still_triggers() {
        for seconds in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            let mut app = effect_app();
            let glyph = app
                .world_mut()
                .spawn((GridGlyph::new('a', Color::WHITE), GridPop::new(seconds)))
                .id();
            tick(&mut app, 0.016);
            assert!(app.world().get::<GridPop>(glyph).is_none(), "{seconds}");
            assert_eq!(finished(&app), vec![GridEffectKind::Pop], "{seconds}");
        }
    }

    #[test]
    fn a_shake_is_stable_dies_down_and_differs_between_glyphs() {
        let mut shake = GridShake::new(4.0, 1.0);
        shake.clock = at(shake.clock, 0.1);
        assert_eq!(shake.offset(7), shake.offset(7));
        assert_ne!(shake.offset(7), shake.offset(8));
        let jitter = shake.offset(7);
        assert!(jitter.x.abs() <= 4.0 && jitter.y.abs() <= 4.0);
        shake.clock = at(shake.clock, 1.0);
        assert_eq!(shake.offset(7), Vec2::ZERO);
        let mut forever = GridShake::forever(4.0);
        forever.clock = at(forever.clock, 500.0);
        assert!(!forever.clock.is_finished());
        assert_ne!(forever.offset(7), Vec2::ZERO);
    }

    #[test]
    fn a_bump_moves_a_share_of_a_cell_toward_the_neighbor_and_back() {
        let size = Vec2::new(16.0, 16.0);
        let mut bump = GridBump::toward(IVec2::X, 1.0);
        assert_eq!(bump.offset(size), Vec2::ZERO);
        bump.clock = at(bump.clock, 0.5);
        let middle = bump.offset(size);
        assert!(near(middle.x, 8.0) && near(middle.y, 0.0));
        bump.clock = at(bump.clock, 1.0);
        assert_eq!(bump.offset(size), Vec2::ZERO);
        let mut down = GridBump::toward(IVec2::Y, 1.0).with_share(1.0);
        down.clock = at(down.clock, 0.5);
        assert!(near(down.offset(size).y, 16.0));
    }

    #[test]
    fn a_bounce_lifts_in_a_parabola_every_period_and_a_counted_one_ends() {
        let mut bounce = GridBounce::forever(3.0, 0.6);
        assert!(near(bounce.lift(), 0.0));
        bounce.clock = at(bounce.clock, 0.3);
        assert!(near(bounce.lift(), 3.0));
        bounce.clock = at(bounce.clock, 0.9);
        assert!(near(bounce.lift(), 3.0));
        assert!(!bounce.clock.is_finished());
        let counted = GridBounce::times(3.0, 0.5, 2);
        assert!(near(counted.clock.duration_seconds, 1.0));
        assert!(at(counted.clock, 1.0).is_finished());
        assert!(near(GridBounce::forever(3.0, 0.0).lift(), 0.0));
    }

    #[test]
    fn a_spin_turns_clockwise_and_a_forever_spin_wraps() {
        let mut spin = GridSpin::forever(0.5);
        spin.clock = at(spin.clock, 0.5);
        assert!(near(spin.rotation(), -TAU * 0.25));
        spin.clock = at(spin.clock, 2.5);
        assert!(near(spin.rotation(), -TAU * 0.25));
        let mut counted = GridSpin::turns(1.0, 0.4);
        counted.clock = at(counted.clock, 0.2);
        assert!(near(counted.rotation(), -TAU * 0.5));
        counted.clock = at(counted.clock, 9.0);
        assert!(near(counted.rotation(), -TAU));
    }

    #[test]
    fn a_forever_effect_never_finishes_and_never_triggers() {
        let mut app = effect_app();
        let glyph = app
            .world_mut()
            .spawn((
                GridGlyph::new('a', Color::WHITE),
                GridSpin::forever(1.0),
                GridBounce::forever(2.0, 0.5),
                GridShake::forever(1.0),
            ))
            .id();
        for _ in 0..5 {
            tick(&mut app, 1.0);
        }
        assert!(finished(&app).is_empty());
        assert!(app.world().get::<GridSpin>(glyph).is_some());
        assert!(app.world().get::<GridBounce>(glyph).is_some());
        assert!(app.world().get::<GridShake>(glyph).is_some());
    }

    #[test]
    fn effects_add_offsets_multiply_scales_and_add_rotations() {
        let mut pop = GridPop::new(1.0);
        pop.clock = at(pop.clock, 0.5);
        let mut bump = GridBump::toward(IVec2::X, 1.0);
        bump.clock = at(bump.clock, 0.5);
        let mut bounce = GridBounce::forever(4.0, 1.0);
        bounce.clock = at(bounce.clock, 0.5);
        let mut spin = GridSpin::forever(1.0);
        spin.clock = at(spin.clock, 0.25);
        let active = ActiveEffects {
            pop: Some(&pop),
            flash: None,
            fade: None,
            shake: None,
            bump: Some(&bump),
            bounce: Some(&bounce),
            spin: Some(&spin),
        };
        let look = active.look(&context());
        assert!(near(look.scale.x, 1.4) && near(look.scale.y, 1.4));
        assert!(near(look.offset.x, 8.0) && near(look.offset.y, -4.0));
        assert!(near(look.rotation, -TAU * 0.25));
        assert_eq!(
            ActiveEffects {
                pop: None,
                flash: None,
                fade: None,
                shake: None,
                bump: None,
                bounce: None,
                spin: None
            }
            .look(&context()),
            GlyphEffectLook::NEUTRAL
        );
    }

    fn quad_app(effects: impl Bundle) -> (App, Entity, Entity, Handle<GridGlyphMaterial>) {
        let (mut app, glyph, drawing, material) = plain_quad_app();
        app.world_mut().entity_mut(glyph).insert(effects);
        (app, glyph, drawing, material)
    }

    /// A quad app whose glyph has no effects.
    fn plain_quad_app() -> (App, Entity, Entity, Handle<GridGlyphMaterial>) {
        let mut app = App::new();
        app.init_resource::<Assets<GridGlyphMaterial>>()
            .init_resource::<ScreenEffect>()
            .add_systems(Update, apply_glyph_effects);
        // A drawn glyph always has a parent layer, and the effects system only visits those.
        let layer = app
            .world_mut()
            .spawn(TerminalGrid::new(1, 1, crate::terminal::Cell::default()))
            .id();
        let glyph = app
            .world_mut()
            .spawn((
                GridGlyph::new('a', Color::BLACK),
                Transform::from_rotation(Quat::from_rotation_z(0.5)),
                ChildOf(layer),
            ))
            .id();
        let material = app
            .world_mut()
            .resource_mut::<Assets<GridGlyphMaterial>>()
            .add(drawn_material());
        let drawing = app
            .world_mut()
            .spawn((
                ChildOf(glyph),
                GlyphDrawing {
                    base_scale: Vec3::new(8.0, 16.0, 1.0),
                },
                MeshMaterial2d(material.clone()),
                Transform::default(),
            ))
            .id();
        (app, glyph, drawing, material)
    }

    #[test]
    fn effects_drive_the_drawing_quad_and_leave_the_glyph_transform_alone() {
        let mut pop = GridPop::new(1.0);
        pop.clock.elapsed_seconds = 0.5;
        let mut fade = GridFade::to(0.5, 1.0);
        fade.clock.elapsed_seconds = 0.5;
        let mut bump = GridBump::toward(IVec2::X, 1.0);
        bump.clock.elapsed_seconds = 0.5;
        let (mut app, glyph, drawing, material) = quad_app((pop, fade, bump));
        app.update();
        let quad = app.world().get::<Transform>(drawing).copied();
        assert!(quad.is_some_and(|quad| quad.scale.abs_diff_eq(Vec3::new(11.2, 22.4, 1.0), 1e-4)));
        // Half a cell (4 pixels of an 8 pixel cell) to the right, at the middle of the bump.
        assert!(quad.is_some_and(|quad| {
            quad.translation
                .abs_diff_eq(Vec3::new(4.0, 0.0, RAISED_DEPTH), 1e-4)
        }));
        let caller = Transform::from_rotation(Quat::from_rotation_z(0.5));
        assert_eq!(app.world().get::<Transform>(glyph), Some(&caller));
        let drawn = app
            .world()
            .resource::<Assets<GridGlyphMaterial>>()
            .get(&material)
            .map(|found| found.glyph.color());
        assert!(drawn.is_some_and(|color| near(color.w, 0.75)));
    }

    #[test]
    fn a_shake_keeps_the_seed_it_was_saved_with() {
        let mut shake = GridShake::new(4.0, 1.0);
        shake.clock = at(shake.clock, 0.1);
        shake.seed = Some(7);
        let mut look = GlyphEffectLook::NEUTRAL;
        let mut context = context();
        context.seed = 99;
        shake.contribute(&mut look, &context);
        assert_eq!(look.offset, shake.offset(7));
        let mut app = effect_app();
        let glyph = app
            .world_mut()
            .spawn((GridGlyph::new('a', Color::WHITE), GridShake::new(4.0, 1.0)))
            .id();
        tick(&mut app, 0.1);
        let seed = app
            .world()
            .get::<GridShake>(glyph)
            .and_then(|found| found.seed);
        assert_eq!(seed, Some(glyph.index_u32()));
    }

    #[test]
    fn a_moved_or_grown_quad_draws_a_little_above_its_glyph() {
        let mut look = GlyphEffectLook::NEUTRAL;
        assert_eq!(look.depth(), 0.0);
        look.offset = Vec2::new(1.0, 0.0);
        assert!(look.depth() > 0.0 && look.depth() < LAYER_DEPTH_STEP / 4.0);
        look.offset = Vec2::ZERO;
        look.scale = Vec2::splat(1.2);
        assert!(look.depth() > 0.0);
        look.scale = Vec2::splat(0.8);
        assert_eq!(look.depth(), 0.0);
    }

    #[test]
    fn layer_stack_and_screen_effects_reach_the_glyph_material_without_a_glyph_effect() {
        use crate::terminal::{Cell, ColorEffect};

        let (mut app, glyph, _drawing, material) = plain_quad_app();
        let stack_effect = LayerEffect::both(ColorEffect::NEUTRAL.with_alpha(0.5));
        let layer_effect =
            LayerEffect::NEUTRAL.with_foreground(ColorEffect::NEUTRAL.with_invert(1.0));
        let stack = app.world_mut().spawn((GridStack, stack_effect)).id();
        let layer = app
            .world_mut()
            .spawn((
                TerminalGrid::new(1, 1, Cell::default()),
                layer_effect,
                ChildOf(stack),
            ))
            .id();
        app.world_mut().entity_mut(glyph).insert(ChildOf(layer));
        app.update();
        let effects_of = |app: &App| {
            app.world()
                .resource::<Assets<GridGlyphMaterial>>()
                .get(&material)
                .map(|found| found.effects)
        };
        let screen = ScreenEffect::default();
        let expected = compose_effects(Some(&layer_effect), Some(&stack_effect), &screen);
        assert_eq!(effects_of(&app), Some(expected));

        // The glyph has no effect and did not change, yet a changed stack effect still arrives.
        let changed = LayerEffect::both(ColorEffect::NEUTRAL.with_alpha(0.25));
        app.world_mut().entity_mut(stack).insert(changed);
        app.update();
        let expected = compose_effects(Some(&layer_effect), Some(&changed), &screen);
        assert_eq!(effects_of(&app), Some(expected));

        // The screen effect arrives too.
        let screen = ScreenEffect::new(LayerEffect::both(
            ColorEffect::NEUTRAL.with_mix(Color::WHITE, 1.0),
        ));
        app.world_mut().insert_resource(screen);
        app.update();
        let expected = compose_effects(Some(&layer_effect), Some(&changed), &screen);
        assert_eq!(effects_of(&app), Some(expected));
    }

    #[test]
    fn moving_a_layer_to_another_stack_updates_the_effects_of_its_effect_free_glyphs() {
        use crate::terminal::{Cell, ColorEffect};

        let (mut app, glyph, _drawing, material) = plain_quad_app();
        let tinted = LayerEffect::both(ColorEffect::NEUTRAL.with_alpha(0.5));
        let tinted_stack = app.world_mut().spawn((GridStack, tinted)).id();
        let plain_stack = app.world_mut().spawn(GridStack).id();
        let layer = app
            .world_mut()
            .spawn((
                TerminalGrid::new(1, 1, Cell::default()),
                ChildOf(tinted_stack),
            ))
            .id();
        app.world_mut().entity_mut(glyph).insert(ChildOf(layer));
        app.update();
        app.update();
        let effects_of = |app: &App| {
            app.world()
                .resource::<Assets<GridGlyphMaterial>>()
                .get(&material)
                .map(|found| found.effects)
        };
        let screen = ScreenEffect::default();
        assert_eq!(
            effects_of(&app),
            Some(compose_effects(None, Some(&tinted), &screen))
        );

        // Only the layer moves: the glyph, its drawing, and every effect stay as they are.
        app.world_mut()
            .entity_mut(layer)
            .insert(ChildOf(plain_stack));
        app.update();
        assert_eq!(effects_of(&app), Some(compose_effects(None, None, &screen)));
    }

    #[test]
    fn removing_an_effect_resets_the_drawing_quad() {
        let mut pop = GridPop::new(1.0);
        pop.clock.elapsed_seconds = 0.5;
        let (mut app, glyph, drawing, _material) = quad_app((pop, GridSpin::forever(1.0)));
        app.update();
        assert!(near(
            app.world()
                .get::<Transform>(drawing)
                .map_or(0.0, |quad| quad.scale.x),
            11.2
        ));
        app.world_mut()
            .entity_mut(glyph)
            .remove::<(GridPop, GridSpin)>();
        app.update();
        let quad = app.world().get::<Transform>(drawing).copied();
        assert_eq!(quad.map(|quad| quad.scale), Some(Vec3::new(8.0, 16.0, 1.0)));
        assert_eq!(quad.map(|quad| quad.rotation), Some(Quat::IDENTITY));
        assert_eq!(quad.map(|quad| quad.translation), Some(Vec3::ZERO));
    }

    fn despawn_app() -> App {
        let mut app = effect_app();
        app.init_resource::<Assets<GridGlyphMaterial>>()
            .add_observer(arm_on_effect_added::<GridPop>)
            .add_observer(arm_on_effect_added::<GridFade>)
            .add_observer(arm_on_effect_added::<GridSpin>)
            .add_observer(arm_on_effect_added::<GridSlide>)
            .add_observer(carry_fade_despawn)
            .add_observer(drop_carried_despawn);
        app.add_systems(Update, begin_fades.before(advance_effects::<GridFade>));
        app.add_systems(
            Update,
            despawn_finished_glyphs
                .after(advance_effects::<GridPop>)
                .after(advance_effects::<GridFlash>)
                .after(advance_effects::<GridFade>)
                .after(advance_effects::<GridShake>)
                .after(advance_effects::<GridBump>)
                .after(advance_effects::<GridBounce>)
                .after(advance_effects::<GridSpin>),
        );
        app
    }

    fn exists(app: &App, entity: Entity) -> bool {
        app.world().get_entity(entity).is_ok()
    }

    #[test]
    fn a_glyph_despawns_when_its_pop_ends() {
        let mut app = despawn_app();
        let glyph = app
            .world_mut()
            .spawn((GridPop::new(0.2), DespawnWhenDone))
            .id();
        tick(&mut app, 0.1);
        assert!(exists(&app, glyph));
        tick(&mut app, 0.1);
        assert!(!exists(&app, glyph));
    }

    #[test]
    fn a_glyph_waits_for_both_its_pop_and_its_fade() {
        let mut app = despawn_app();
        let glyph = app
            .world_mut()
            .spawn((GridPop::new(0.1), GridFade::out(0.3), DespawnWhenDone))
            .id();
        tick(&mut app, 0.1);
        assert!(app.world().get::<GridPop>(glyph).is_none());
        assert!(exists(&app, glyph));
        tick(&mut app, 0.1);
        assert!(exists(&app, glyph));
        tick(&mut app, 0.1);
        assert!(!exists(&app, glyph));
    }

    #[test]
    fn a_glyph_waits_for_its_slide_and_goes_when_the_slide_is_gone() {
        let mut app = despawn_app();
        let glyph = app
            .world_mut()
            .spawn((
                GridSlide::to(IVec2::new(1, 0), 0.5, EaseFunction::Linear),
                DespawnWhenDone,
            ))
            .id();
        tick(&mut app, 0.1);
        assert!(exists(&app, glyph));
        app.world_mut().entity_mut(glyph).remove::<GridSlide>();
        tick(&mut app, 0.1);
        assert!(!exists(&app, glyph));
    }

    #[test]
    fn a_glyph_with_an_effect_that_lasts_forever_stays() {
        let mut app = despawn_app();
        let glyph = app
            .world_mut()
            .spawn((GridSpin::forever(1.0), DespawnWhenDone))
            .id();
        for _step in 0..5 {
            tick(&mut app, 1.0);
        }
        assert!(exists(&app, glyph));
    }

    #[test]
    fn an_effect_that_ends_before_post_update_still_despawns_the_glyph() {
        let mut app = despawn_app();
        let glyph = app.world_mut().spawn(DespawnWhenDone).id();
        tick(&mut app, 0.01);
        app.world_mut().entity_mut(glyph).insert(GridPop::new(0.0));
        for _step in 0..3 {
            tick(&mut app, 0.01);
        }
        assert!(!exists(&app, glyph));
    }

    #[test]
    fn an_instant_effect_inserted_between_updates_despawns_with_the_real_schedules() {
        let mut app = effect_app();
        app.init_resource::<Assets<GridGlyphMaterial>>()
            .add_observer(arm_on_effect_added::<GridPop>)
            .add_systems(PostUpdate, despawn_finished_glyphs);
        let glyph = app.world_mut().spawn(DespawnWhenDone).id();
        tick(&mut app, 0.01);
        app.world_mut().entity_mut(glyph).insert(GridPop::new(0.0));
        for _step in 0..3 {
            tick(&mut app, 0.01);
        }
        assert!(!exists(&app, glyph));
    }

    #[test]
    fn despawning_a_glyph_in_the_middle_of_a_despawning_fade_does_not_panic() {
        let mut app = despawn_app();
        let glyph = app
            .world_mut()
            .spawn((
                GridGlyph::new('a', Color::WHITE),
                GridFade::out(0.5).then_despawn(),
            ))
            .id();
        tick(&mut app, 0.1);
        app.world_mut().entity_mut(glyph).despawn();
        tick(&mut app, 0.1);
        tick(&mut app, 0.1);
        assert!(!exists(&app, glyph));
    }

    #[test]
    fn a_marker_without_an_effect_is_not_despawned() {
        let mut app = despawn_app();
        let glyph = app.world_mut().spawn(DespawnWhenDone).id();
        for _step in 0..3 {
            tick(&mut app, 0.01);
        }
        assert!(exists(&app, glyph));
    }

    #[test]
    fn replacing_a_despawning_fade_keeps_the_despawn() {
        let mut app = despawn_app();
        let glyph = app
            .world_mut()
            .spawn((
                GridGlyph::new('a', Color::WHITE),
                GridFade::out(0.5).then_despawn(),
            ))
            .id();
        tick(&mut app, 0.1);
        app.world_mut().entity_mut(glyph).insert(GridFade::out(0.2));
        tick(&mut app, 0.1);
        assert!(exists(&app, glyph));
        tick(&mut app, 0.1);
        tick(&mut app, 0.1);
        assert!(!exists(&app, glyph));
    }

    #[test]
    fn a_removed_despawning_fade_does_not_pass_its_despawn_on() {
        let mut app = despawn_app();
        let glyph = app
            .world_mut()
            .spawn((
                GridGlyph::new('a', Color::WHITE),
                GridFade::out(0.5).then_despawn(),
            ))
            .id();
        tick(&mut app, 0.1);
        app.world_mut().entity_mut(glyph).remove::<GridFade>();
        tick(&mut app, 0.1);
        app.world_mut().entity_mut(glyph).insert(GridFade::out(0.2));
        for _step in 0..4 {
            tick(&mut app, 0.1);
        }
        assert!(exists(&app, glyph));
    }

    #[test]
    fn a_bare_marker_keeps_its_glyph() {
        let mut app = despawn_app();
        let glyph = app.world_mut().spawn(DespawnWhenDone).id();
        for _step in 0..3 {
            tick(&mut app, 0.1);
        }
        assert!(exists(&app, glyph));
    }

    #[test]
    fn a_marker_inserted_before_its_effect_still_despawns_after_the_effect() {
        let mut app = despawn_app();
        let glyph = app.world_mut().spawn(DespawnWhenDone).id();
        tick(&mut app, 0.1);
        assert!(exists(&app, glyph));
        app.world_mut().entity_mut(glyph).insert(GridPop::new(0.2));
        tick(&mut app, 0.1);
        assert!(exists(&app, glyph));
        tick(&mut app, 0.1);
        assert!(!exists(&app, glyph));
    }
}
