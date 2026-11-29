//! Seekable tweens and timelines: values that are pure functions of time.
//!
//! A [`FloatTrack`] ([`Tween`], [`TweenSequence`]) gives a number for any time, in any order, so
//! seeking backward or forward gives the same values as playing from the start. A [`ColorTrack`]
//! mixes two colors in Oklab by such a number, and a [`StaggeredTrack`] repeats one track for many
//! items, each starting later than the one before.
//!
//! A [`Timeline`] binds tracks to closures that write into a context you choose, such as a struct
//! of the values a scene draws. Applying the timeline at a time calls only the closures whose
//! value changed since the last apply. Child timelines nest on local time.
//!
//! Only the [`TweenClock`] is game state. Save it, rebuild the timeline in code, and apply the
//! timeline at the restored time.

use std::fmt;

use bevy::{ecs::reflect::ReflectComponent, prelude::*};

use super::PerceptualMix;

/// Why a tween, track, clock, or timeline refused its arguments.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum TweenError {
    /// A number was NaN or infinite.
    NotFinite {
        /// The argument that was not finite.
        name: &'static str,
    },
    /// A number was below zero where zero or more is needed.
    Negative {
        /// The argument that was negative.
        name: &'static str,
    },
    /// A number was zero or below where more than zero is needed.
    NotPositive {
        /// The argument that was not above zero.
        name: &'static str,
    },
    /// A sequence was built without a piece.
    EmptySequence,
    /// A staggered binding was asked to cover no items.
    NoItems,
    /// A staggered binding was asked to cover more items than [`MAXIMUM_STAGGERED_ITEMS`].
    TooManyItems {
        /// The item count that was asked for.
        count: usize,
        /// The most items a staggered binding covers.
        maximum: usize,
    },
    /// A soft limit was asked for a maximum that is not above its knee.
    KneeNotBelowMaximum,
}

/// The most items one staggered binding covers; a binding of exactly this many is allowed. Each
/// item costs memory and time on every apply. The limit also stays well below 2^24, where item
/// indexes would stop being exact as `f32` delays.
pub const MAXIMUM_STAGGERED_ITEMS: usize = 1 << 20;

impl fmt::Display for TweenError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFinite { name } => write!(formatter, "{name} must be a finite number"),
            Self::Negative { name } => write!(formatter, "{name} must not be negative"),
            Self::NotPositive { name } => write!(formatter, "{name} must be above zero"),
            Self::EmptySequence => write!(formatter, "a tween sequence needs at least one piece"),
            Self::NoItems => write!(formatter, "a staggered binding needs at least one item"),
            Self::TooManyItems { count, maximum } => write!(
                formatter,
                "a staggered binding covers at most {maximum} items, but {count} were asked for"
            ),
            Self::KneeNotBelowMaximum => {
                write!(formatter, "a soft limit needs its knee below its maximum")
            }
        }
    }
}

impl std::error::Error for TweenError {}

fn require_finite(name: &'static str, value: f32) -> Result<(), TweenError> {
    if value.is_finite() {
        Ok(())
    } else {
        Err(TweenError::NotFinite { name })
    }
}

fn require_not_negative(name: &'static str, value: f32) -> Result<(), TweenError> {
    require_finite(name, value)?;
    if value < 0.0 {
        Err(TweenError::Negative { name })
    } else {
        Ok(())
    }
}

fn require_positive(name: &'static str, value: f32) -> Result<(), TweenError> {
    require_finite(name, value)?;
    if value > 0.0 {
        Ok(())
    } else {
        Err(TweenError::NotPositive { name })
    }
}

/// A number over time. Before [`start_seconds`](Self::start_seconds) it holds its first value, and
/// from [`end_seconds`](Self::end_seconds) on it holds its last value.
pub trait FloatTrack: Send + Sync {
    /// The value at `seconds`. Any time can be asked in any order.
    fn value_at(&self, seconds: f32) -> f32;

    /// The time at which the track starts changing.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    fn start_seconds(&self) -> f32;

    /// The time from which the track holds its last value, not before the start.
    fn end_seconds(&self) -> f32;
}

/// A value that changes from one number to another over a span of time, along an easing curve.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tween {
    start_seconds: f32,
    duration_seconds: f32,
    from: f32,
    to: f32,
    easing: EaseFunction,
}

impl Tween {
    /// A tween that changes from `from` to `to` over `duration_seconds` starting at
    /// `start_seconds`, following `easing`. A duration of 0 jumps to `to` at the start. Easing
    /// curves that overshoot make the value leave the range between `from` and `to` inside the
    /// span.
    ///
    /// # Errors
    /// Returns [`TweenError`] when a number is NaN or infinite, or the duration is negative.
    pub fn new(
        start_seconds: f32,
        duration_seconds: f32,
        from: f32,
        to: f32,
        easing: EaseFunction,
    ) -> Result<Self, TweenError> {
        require_finite("start_seconds", start_seconds)?;
        require_not_negative("duration_seconds", duration_seconds)?;
        require_finite("from", from)?;
        require_finite("to", to)?;
        Ok(Self {
            start_seconds,
            duration_seconds,
            from,
            to,
            easing,
        })
    }

    /// A tween that changes at a constant rate. See [`Tween::new`].
    ///
    /// # Errors
    /// Returns [`TweenError`] when a number is NaN or infinite, or the duration is negative.
    pub fn linear(
        start_seconds: f32,
        duration_seconds: f32,
        from: f32,
        to: f32,
    ) -> Result<Self, TweenError> {
        Self::new(
            start_seconds,
            duration_seconds,
            from,
            to,
            EaseFunction::Linear,
        )
    }

    /// The eased progress at `seconds`: 0 before the start and 1 from the end on. Inside the span
    /// an overshooting easing may leave the range 0 to 1.
    pub fn progress_at(&self, seconds: f32) -> f32 {
        if seconds >= self.end_seconds() {
            1.0
        } else if seconds < self.start_seconds {
            0.0
        } else {
            // Here the span is not empty, so the duration is above zero.
            self.easing
                .sample_clamped((seconds - self.start_seconds) / self.duration_seconds)
        }
    }

    /// The value held before and at the start.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub const fn start_value(&self) -> f32 {
        self.from
    }

    /// The value held from the end on.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub const fn end_value(&self) -> f32 {
        self.to
    }

    /// The length of the change in seconds.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub const fn duration_seconds(&self) -> f32 {
        self.duration_seconds
    }
}

impl FloatTrack for Tween {
    fn value_at(&self, seconds: f32) -> f32 {
        self.from + (self.to - self.from) * self.progress_at(seconds)
    }

    fn start_seconds(&self) -> f32 {
        self.start_seconds
    }

    fn end_seconds(&self) -> f32 {
        self.start_seconds + self.duration_seconds
    }
}

/// A damping ratio this close to 1 counts as critically damped, so the closed forms never divide
/// by a number near zero.
const CRITICAL_DAMPING_EPSILON: f32 = 1.0e-3;

/// The settle tolerance [`SpringTrack::new`] callers can use when they have no better value.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "public API that no game code uses yet")
)]
pub const DEFAULT_SPRING_SETTLE_TOLERANCE: f32 = 1.0e-3;

/// A spring released at an offset of 1 with no speed, pulling toward 0 with friction. It
/// describes motion that overshoots and settles, as a function of time.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "public API that no game code uses yet")
)]
pub struct DampedSpring {
    frequency_hertz: f32,
    damping_ratio: f32,
}

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "public API that no game code uses yet")
)]
impl DampedSpring {
    /// A spring that swings `frequency_hertz` times a second when undamped. A damping ratio below
    /// 1 overshoots and rings, exactly 1 settles fastest without overshoot, and above 1 creeps
    /// without overshoot. Ratios within 0.001 of 1 are treated as exactly 1.
    ///
    /// # Errors
    /// Returns [`TweenError`] when a number is NaN, infinite, or not above zero.
    pub fn new(frequency_hertz: f32, damping_ratio: f32) -> Result<Self, TweenError> {
        require_positive("frequency_hertz", frequency_hertz)?;
        require_positive("damping_ratio", damping_ratio)?;
        Ok(Self {
            frequency_hertz,
            damping_ratio,
        })
    }

    fn angular_frequency(&self) -> f32 {
        std::f32::consts::TAU * self.frequency_hertz
    }

    fn is_critical(&self) -> bool {
        (self.damping_ratio - 1.0).abs() < CRITICAL_DAMPING_EPSILON
    }

    /// The offset at `seconds` of a spring released at offset 1 with zero velocity: 1 at time 0
    /// and below, then settling toward 0. Under-damped springs cross below 0 and ring.
    pub fn impulse_offset_at(&self, seconds: f32) -> f32 {
        if seconds <= 0.0 {
            return 1.0;
        }
        let omega = self.angular_frequency();
        let zeta = self.damping_ratio;
        if self.is_critical() {
            let scaled = omega * seconds;
            (1.0 + scaled) * (-scaled).exp()
        } else if zeta < 1.0 {
            let damped_omega = omega * (1.0 - zeta * zeta).sqrt();
            let decay = (-zeta * omega * seconds).exp();
            let angle = damped_omega * seconds;
            decay * (angle.cos() + zeta * omega / damped_omega * angle.sin())
        } else {
            let inverse = self.over_damped_inverse();
            let slow_rate = -omega * inverse;
            let fast_rate = -omega / inverse;
            let squared = inverse * inverse;
            let slow_weight = 1.0 / (1.0 - squared);
            let fast_weight = squared / (1.0 - squared);
            slow_weight * (slow_rate * seconds).exp() - fast_weight * (fast_rate * seconds).exp()
        }
    }

    /// For an over-damped spring, the inverse of `zeta + sqrt(zeta^2 - 1)`, in (0, 1). The slow
    /// root is `-omega * inverse` and the fast root is `-omega / inverse`. Computing the roots
    /// this way avoids the cancellation in `-zeta + sqrt(zeta^2 - 1)` and the overflow of
    /// `zeta^2` for huge ratios.
    fn over_damped_inverse(&self) -> f32 {
        let zeta = self.damping_ratio;
        let root = if zeta > 1.0e9 {
            zeta
        } else {
            ((zeta - 1.0) * (zeta + 1.0)).sqrt()
        };
        1.0 / (zeta + root)
    }

    /// The progress at `seconds` of a step from 0 toward 1: 0 at time 0 and below, 1 minus
    /// [`impulse_offset_at`](Self::impulse_offset_at). Under-damped springs overshoot above 1.
    pub fn step_progress_at(&self, seconds: f32) -> f32 {
        1.0 - self.impulse_offset_at(seconds)
    }

    /// The time after which [`impulse_offset_at`](Self::impulse_offset_at) stays within
    /// `tolerance` of 0 for good. This is a safe bound from the decay envelope, exact for
    /// under-damped springs and slightly late for critical ones, so the curve is always inside
    /// the tolerance from this time on, and 0 when it never leaves it.
    ///
    /// # Errors
    /// Returns [`TweenError`] when the tolerance is NaN, infinite, or not above zero.
    pub fn impulse_settle_seconds(&self, tolerance: f32) -> Result<f32, TweenError> {
        require_positive("tolerance", tolerance)?;
        // The envelope touches the curve at its peaks, so without a margin `f32` rounding could
        // put a sample a hair above the tolerance at the settle time.
        let tolerance = tolerance * 0.99;
        let omega = self.angular_frequency();
        let zeta = self.damping_ratio;
        let seconds = if self.is_critical() {
            // (1 + u) * e^-u never exceeds 1.22 * e^(-u / 2).
            2.0 * (1.22 / tolerance).ln() / omega
        } else if zeta < 1.0 {
            // The ringing never exceeds e^(-zeta * omega * t) / sqrt(1 - zeta^2).
            let amplitude = 1.0 / (1.0 - zeta * zeta).sqrt();
            (amplitude / tolerance).ln() / (zeta * omega)
        } else {
            // The slow term dominates, with a weight just above 1.
            let inverse = self.over_damped_inverse();
            let weight = 1.0 / (1.0 - inverse * inverse);
            (weight / tolerance).ln() / (omega * inverse)
        };
        Ok(seconds.max(0.0))
    }

    /// The time after which [`step_progress_at`](Self::step_progress_at) stays within
    /// `tolerance` of 1 for good. The bound is the same as
    /// [`impulse_settle_seconds`](Self::impulse_settle_seconds).
    ///
    /// # Errors
    /// Returns [`TweenError`] when the tolerance is NaN, infinite, or not above zero.
    pub fn step_settle_seconds(&self, tolerance: f32) -> Result<f32, TweenError> {
        self.impulse_settle_seconds(tolerance)
    }
}

/// A value that moves from one number to another like a damped spring, overshooting when the
/// spring is under-damped.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "public API that no game code uses yet")
)]
pub struct SpringTrack {
    start_seconds: f32,
    end_seconds: f32,
    from: f32,
    to: f32,
    spring: DampedSpring,
}

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "public API that no game code uses yet")
)]
impl SpringTrack {
    /// A track that follows `spring` from `from` toward `to` starting at `start_seconds`. It
    /// holds exactly `to` from the time the spring stays within `settle_tolerance` of its rest
    /// (as a share of the distance), which is also its end. See
    /// [`DEFAULT_SPRING_SETTLE_TOLERANCE`].
    ///
    /// # Errors
    /// Returns [`TweenError`] when a number is NaN or infinite, the tolerance is not above zero,
    /// or the end time is not finite (a tiny frequency or a huge start).
    pub fn new(
        start_seconds: f32,
        from: f32,
        to: f32,
        spring: DampedSpring,
        settle_tolerance: f32,
    ) -> Result<Self, TweenError> {
        require_finite("start_seconds", start_seconds)?;
        require_finite("from", from)?;
        require_finite("to", to)?;
        let end_seconds = start_seconds + spring.step_settle_seconds(settle_tolerance)?;
        require_finite("end_seconds", end_seconds)?;
        Ok(Self {
            start_seconds,
            end_seconds,
            from,
            to,
            spring,
        })
    }
}

impl FloatTrack for SpringTrack {
    fn value_at(&self, seconds: f32) -> f32 {
        if seconds >= self.end_seconds {
            self.to
        } else if seconds <= self.start_seconds {
            self.from
        } else {
            let progress = self.spring.step_progress_at(seconds - self.start_seconds);
            self.from + (self.to - self.from) * progress
        }
    }

    fn start_seconds(&self) -> f32 {
        self.start_seconds
    }

    fn end_seconds(&self) -> f32 {
        self.end_seconds
    }
}

/// Bends large numbers toward a maximum without a hard edge: unchanged up to the knee, then a
/// tanh curve that approaches the maximum and never passes it. The slope is 1 at the knee, so
/// there is no kink.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "public API that no game code uses yet")
)]
pub struct SoftLimit {
    knee: f32,
    maximum: f32,
}

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "public API that no game code uses yet")
)]
impl SoftLimit {
    /// A limit that leaves magnitudes up to `knee` alone and bends larger ones toward `maximum`.
    ///
    /// # Errors
    /// Returns [`TweenError`] when a number is NaN or infinite or the knee is negative, and
    /// [`TweenError::KneeNotBelowMaximum`] when the maximum is not above the knee.
    pub fn new(knee: f32, maximum: f32) -> Result<Self, TweenError> {
        require_not_negative("knee", knee)?;
        require_finite("maximum", maximum)?;
        if maximum <= knee {
            return Err(TweenError::KneeNotBelowMaximum);
        }
        Ok(Self { knee, maximum })
    }

    /// The limited number, with the sign of `value`.
    pub fn apply(&self, value: f32) -> f32 {
        let magnitude = value.abs();
        if magnitude <= self.knee {
            return value;
        }
        let room = self.maximum - self.knee;
        let limited = self.knee + room * ((magnitude - self.knee) / room).tanh();
        // Rounding can land one unit above the maximum.
        limited.min(self.maximum).copysign(value)
    }

    /// The vector with its length limited like [`apply`](Self::apply), keeping its direction,
    /// even for vectors so long that their length does not fit in an `f32`. A vector with a NaN
    /// or infinite component has no usable direction and gives [`Vec2::NAN`].
    pub fn apply_to_vector(&self, vector: Vec2) -> Vec2 {
        if !vector.is_finite() {
            return Vec2::NAN;
        }
        // Measuring the scaled vector avoids overflow when squaring huge components.
        let scale = vector.x.abs().max(vector.y.abs());
        if scale == 0.0 {
            return vector;
        }
        let scaled = vector / scale;
        let scaled_length = scaled.length();
        let length = scale * scaled_length;
        if length <= self.knee {
            return vector;
        }
        scaled / scaled_length * self.apply(length)
    }
}

#[derive(Clone, Copy, Debug)]
struct SequencePiece {
    /// `None` keeps the value the previous piece reached.
    value: Option<f32>,
    duration_seconds: f32,
    easing: EaseFunction,
}

/// Collects the pieces of a [`TweenSequence`].
#[derive(Clone, Debug)]
pub struct SequenceBuilder {
    start_seconds: f32,
    start_value: f32,
    pieces: Vec<SequencePiece>,
}

impl SequenceBuilder {
    /// Adds a piece that changes linearly from the current value to `value`.
    #[must_use]
    pub fn to(self, value: f32, duration_seconds: f32) -> Self {
        self.eased(value, duration_seconds, EaseFunction::Linear)
    }

    /// Adds a piece that changes from the current value to `value` along `easing`. The piece
    /// starts where the previous piece ended.
    #[must_use]
    pub fn eased(mut self, value: f32, duration_seconds: f32, easing: EaseFunction) -> Self {
        self.pieces.push(SequencePiece {
            value: Some(value),
            duration_seconds,
            easing,
        });
        self
    }

    /// Adds a piece that keeps the current value for `duration_seconds`.
    #[must_use]
    pub fn hold(mut self, duration_seconds: f32) -> Self {
        self.pieces.push(SequencePiece {
            value: None,
            duration_seconds,
            easing: EaseFunction::Linear,
        });
        self
    }

    /// Builds the sequence. Each piece starts where the previous one ended, from the value the
    /// previous one reached.
    ///
    /// # Errors
    /// Returns [`TweenError::EmptySequence`] when no piece was added, and the error of
    /// [`Tween::new`] when a number is NaN or infinite or a duration is negative.
    pub fn build(self) -> Result<TweenSequence, TweenError> {
        let mut start_seconds = self.start_seconds;
        let mut value = self.start_value;
        let mut tweens = Vec::with_capacity(self.pieces.len());
        for piece in &self.pieces {
            let target = piece.value.unwrap_or(value);
            let tween = Tween::new(
                start_seconds,
                piece.duration_seconds,
                value,
                target,
                piece.easing,
            )?;
            start_seconds = tween.end_seconds();
            value = target;
            tweens.push(tween);
        }
        let mut tweens = tweens.into_iter();
        let first = tweens.next().ok_or(TweenError::EmptySequence)?;
        Ok(TweenSequence {
            first,
            later: tweens.collect(),
        })
    }
}

/// Tweens played back to back, such as a rise, a hold, and a fall.
#[derive(Clone, Debug, PartialEq)]
pub struct TweenSequence {
    first: Tween,
    later: Vec<Tween>,
}

impl TweenSequence {
    /// Starts a sequence at `start_seconds` holding `value`. Add pieces with the builder.
    pub const fn starting_at(start_seconds: f32, value: f32) -> SequenceBuilder {
        SequenceBuilder {
            start_seconds,
            start_value: value,
            pieces: Vec::new(),
        }
    }

    /// The number of pieces, holds included.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub const fn piece_count(&self) -> usize {
        self.later.len() + 1
    }

    fn last(&self) -> &Tween {
        self.later.last().unwrap_or(&self.first)
    }
}

impl FloatTrack for TweenSequence {
    fn value_at(&self, seconds: f32) -> f32 {
        // The last piece that has started wins, so a time on a boundary belongs to the later
        // piece. Before the start, the first piece holds its first value.
        self.later
            .iter()
            .rev()
            .find(|piece| piece.start_seconds <= seconds)
            .unwrap_or(&self.first)
            .value_at(seconds)
    }

    fn start_seconds(&self) -> f32 {
        self.first.start_seconds
    }

    fn end_seconds(&self) -> f32 {
        self.last().end_seconds()
    }
}

/// The same track for several items, each starting a fixed step later than the one before.
pub struct StaggeredTrack {
    track: Box<dyn FloatTrack>,
    step_seconds: f32,
}

impl StaggeredTrack {
    /// A staggered track: item 0 plays `track` as it is and item `n` plays it
    /// `n * step_seconds` later.
    ///
    /// # Errors
    /// Returns [`TweenError`] when the step is NaN, infinite, or negative.
    pub fn new(track: impl FloatTrack + 'static, step_seconds: f32) -> Result<Self, TweenError> {
        require_not_negative("step_seconds", step_seconds)?;
        Ok(Self {
            track: Box::new(track),
            step_seconds,
        })
    }

    /// The value of item `index` at `seconds`.
    pub fn value_at(&self, index: usize, seconds: f32) -> f32 {
        self.track.value_at(seconds - self.delay_of(index))
    }

    /// The time at which item `index` starts changing.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub fn start_seconds_of(&self, index: usize) -> f32 {
        self.track.start_seconds() + self.delay_of(index)
    }

    /// The time from which item `index` holds its last value.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub fn end_seconds_of(&self, index: usize) -> f32 {
        self.track.end_seconds() + self.delay_of(index)
    }

    fn delay_of(&self, index: usize) -> f32 {
        index as f32 * self.step_seconds
    }
}

/// A color over time, mixed in Oklab between two colors by a number track: 0 is the first color
/// and 1 is the second. Amounts outside 0 to 1, from overshooting easings, are clamped.
pub struct ColorTrack {
    amount: Box<dyn FloatTrack>,
    from: Color,
    to: Color,
}

impl ColorTrack {
    /// A color track that mixes `from` into `to` by `amount`. The track starts and ends when
    /// `amount` does.
    pub fn new(amount: impl FloatTrack + 'static, from: Color, to: Color) -> Self {
        Self {
            amount: Box::new(amount),
            from,
            to,
        }
    }

    /// The color at `seconds`, always a [`Color::Oklaba`].
    pub fn color_at(&self, seconds: f32) -> Color {
        self.from
            .mix_perceptual(&self.to, self.amount.value_at(seconds))
    }

    /// The time at which the color starts changing.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub fn start_seconds(&self) -> f32 {
        self.amount.start_seconds()
    }

    /// The time from which the color holds its last value.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub fn end_seconds(&self) -> f32 {
        self.amount.end_seconds()
    }
}

/// The time that drives a timeline. It advances by frame deltas, capped so a long stall does not
/// skip animations, and it can seek to any time.
///
/// This is the only state to save: rebuild the timeline in code and apply it at
/// [`elapsed_seconds`](Self::elapsed_seconds). Advance it from `FixedUpdate`, with the fixed
/// `Time`, so a savestate and a seeded run replay the same time.
///
/// Time is an `f32`, which gets coarser as it grows. Use a looping clock for anything that
/// repeats, because its time stays below the loop length. An unbounded clock steps in about 0.5 ms
/// after 2 hours and about 8 ms after 24 hours.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default)]
pub struct TweenClock {
    elapsed_seconds: f32,
    /// `None` for a clock that never wraps.
    loop_seconds: Option<f32>,
    maximum_delta_seconds: f32,
}

impl Default for TweenClock {
    /// An unbounded clock at time 0 that applies at most 0.1 seconds per update.
    fn default() -> Self {
        Self {
            elapsed_seconds: 0.0,
            loop_seconds: None,
            maximum_delta_seconds: 0.1,
        }
    }
}

impl TweenClock {
    /// A clock at time 0 that only accumulates time and never wraps.
    ///
    /// # Errors
    /// Returns [`TweenError`] when the maximum delta is not finite and above zero.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub fn unbounded(maximum_delta_seconds: f32) -> Result<Self, TweenError> {
        require_positive("maximum_delta_seconds", maximum_delta_seconds)?;
        Ok(Self {
            maximum_delta_seconds,
            ..Self::default()
        })
    }

    /// A clock at time 0 whose time wraps back to 0 every `loop_seconds`.
    ///
    /// # Errors
    /// Returns [`TweenError`] when the loop length or the maximum delta is not finite and above
    /// zero.
    pub fn looping(loop_seconds: f32, maximum_delta_seconds: f32) -> Result<Self, TweenError> {
        require_positive("loop_seconds", loop_seconds)?;
        require_positive("maximum_delta_seconds", maximum_delta_seconds)?;
        Ok(Self {
            elapsed_seconds: 0.0,
            loop_seconds: Some(loop_seconds),
            maximum_delta_seconds,
        })
    }

    /// Advances the clock by `delta_seconds`, capped at the maximum delta. A delta that is zero,
    /// negative, or NaN is ignored.
    ///
    /// Fields set without the constructors, such as by a savestate load, are repaired on use: a
    /// loop length that is not finite and above zero counts as no loop, a time that is not finite
    /// (or is negative on an unbounded clock) counts as 0, and a maximum delta that is not finite and above zero counts as the default
    /// of 0.1 seconds.
    pub fn advance(&mut self, delta_seconds: f32) {
        if delta_seconds > 0.0 {
            let capped = delta_seconds.min(self.valid_maximum_delta_seconds());
            self.elapsed_seconds = self.normalized(self.elapsed_seconds() + capped);
        }
    }

    /// Seeks to `seconds`. A looping clock wraps the time into its loop, so a negative time counts
    /// back from the loop's end.
    ///
    /// # Errors
    /// Returns [`TweenError`] when the time is not finite, or is negative on an unbounded clock.
    pub fn seek(&mut self, seconds: f32) -> Result<(), TweenError> {
        if self.valid_loop_seconds().is_some() {
            require_finite("seconds", seconds)?;
        } else {
            require_not_negative("seconds", seconds)?;
        }
        self.elapsed_seconds = self.normalized(seconds);
        Ok(())
    }

    /// The current time in seconds: always finite, and below the loop length on a looping clock.
    pub fn elapsed_seconds(&self) -> f32 {
        if self.elapsed_seconds.is_finite() {
            self.normalized(self.elapsed_seconds)
        } else {
            0.0
        }
    }

    /// The loop length, or `None` for an unbounded clock.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub fn loop_seconds(&self) -> Option<f32> {
        self.valid_loop_seconds()
    }

    fn valid_loop_seconds(&self) -> Option<f32> {
        self.loop_seconds
            .filter(|loop_seconds| loop_seconds.is_finite() && *loop_seconds > 0.0)
    }

    fn valid_maximum_delta_seconds(&self) -> f32 {
        if self.maximum_delta_seconds.is_finite() && self.maximum_delta_seconds > 0.0 {
            self.maximum_delta_seconds
        } else {
            Self::default().maximum_delta_seconds
        }
    }

    fn normalized(&self, seconds: f32) -> f32 {
        match self.valid_loop_seconds() {
            Some(loop_seconds) => {
                let wrapped = seconds.rem_euclid(loop_seconds);
                // Rounding can land exactly on the loop end for a tiny negative time.
                if wrapped >= loop_seconds {
                    0.0
                } else {
                    wrapped
                }
            }
            None => seconds.max(0.0),
        }
    }
}

/// Remembers the last value written, so a binding can skip a write that would change nothing.
/// A NaN never equals itself, so it is written every time.
#[derive(Clone, Copy, Debug)]
struct ChangeGate<Value> {
    last: Option<Value>,
}

impl<Value: Copy + PartialEq> ChangeGate<Value> {
    const fn new() -> Self {
        Self { last: None }
    }

    /// Whether `value` differs from the last one, which makes it the new last one.
    fn changed(&mut self, value: Value) -> bool {
        if self.last == Some(value) {
            false
        } else {
            self.last = Some(value);
            true
        }
    }

    fn forget(&mut self) {
        self.last = None;
    }
}

type NumberSetter<Context> = Box<dyn FnMut(&mut Context, f32) + Send + Sync>;
type IndexedSetter<Context> = Box<dyn FnMut(&mut Context, usize, f32) + Send + Sync>;
type ColorSetter<Context> = Box<dyn FnMut(&mut Context, Color) + Send + Sync>;

enum Binding<Context> {
    Number {
        track: Box<dyn FloatTrack>,
        setter: NumberSetter<Context>,
        gate: ChangeGate<f32>,
    },
    Color {
        track: ColorTrack,
        setter: ColorSetter<Context>,
        gate: ChangeGate<Color>,
    },
    Staggered {
        track: StaggeredTrack,
        setter: IndexedSetter<Context>,
        gates: Vec<ChangeGate<f32>>,
    },
    Child {
        timeline: Timeline<Context>,
        start_seconds: f32,
    },
}

impl<Context> Binding<Context> {
    fn apply(&mut self, context: &mut Context, seconds: f32) -> Result<(), TweenError> {
        match self {
            Self::Number {
                track,
                setter,
                gate,
            } => {
                let value = track.value_at(seconds);
                if gate.changed(value) {
                    setter(context, value);
                }
            }
            Self::Color {
                track,
                setter,
                gate,
            } => {
                let color = track.color_at(seconds);
                if gate.changed(color) {
                    setter(context, color);
                }
            }
            Self::Staggered {
                track,
                setter,
                gates,
            } => {
                for (index, gate) in gates.iter_mut().enumerate() {
                    let value = track.value_at(index, seconds);
                    if gate.changed(value) {
                        setter(&mut *context, index, value);
                    }
                }
            }
            Self::Child {
                timeline,
                start_seconds,
            } => {
                // The difference of two finite times can overflow; clamping keeps apply from
                // failing after earlier bindings were already written.
                let local_seconds = (seconds - *start_seconds).clamp(f32::MIN, f32::MAX);
                timeline.apply(context, local_seconds)?;
            }
        }
        Ok(())
    }

    fn forget(&mut self) {
        match self {
            Self::Number { gate, .. } => gate.forget(),
            Self::Color { gate, .. } => gate.forget(),
            Self::Staggered { gates, .. } => gates.iter_mut().for_each(ChangeGate::forget),
            Self::Child { timeline, .. } => timeline.force_next_apply(),
        }
    }
}

/// Tracks bound to closures. Each [`apply`](Self::apply) calls a closure with the track's value at
/// the applied time, but only when that value differs from the one the closure got last.
///
/// `Context` is whatever the closures write into, such as a struct of the values a scene draws.
/// The context is not part of the timeline, so one timeline can be applied to a fresh context
/// after [`force_next_apply`](Self::force_next_apply).
///
/// Every track applies at any time: it holds its first value before its span and its last value
/// after it. Give each property one track, and join steps with [`TweenSequence`] instead of binding
/// two tracks to one property, because the later binding wins.
///
/// The first apply after binding always writes. If other code changes the property a closure
/// writes, the timeline does not write it back until its own value changes: call
/// `force_next_apply` then, or build the timeline with [`Timeline::writing_every_apply`].
pub struct Timeline<Context> {
    bindings: Vec<Binding<Context>>,
    writes_every_apply: bool,
}

impl<Context> Default for Timeline<Context> {
    fn default() -> Self {
        Self::new()
    }
}

impl<Context> Timeline<Context> {
    /// An empty timeline that skips closure calls for unchanged values.
    pub const fn new() -> Self {
        Self {
            bindings: Vec::new(),
            writes_every_apply: false,
        }
    }

    /// An empty timeline that calls every closure on every apply, even for unchanged values. Use
    /// it when the closures write somewhere that is reset every frame.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub const fn writing_every_apply() -> Self {
        Self {
            bindings: Vec::new(),
            writes_every_apply: true,
        }
    }

    /// Binds a number track to a closure that receives the context and the track's value.
    pub fn bind_number(
        &mut self,
        track: impl FloatTrack + 'static,
        setter: impl FnMut(&mut Context, f32) + Send + Sync + 'static,
    ) {
        self.bindings.push(Binding::Number {
            track: Box::new(track),
            setter: Box::new(setter),
            gate: ChangeGate::new(),
        });
    }

    /// Binds a color track to a closure that receives the context and the track's color.
    pub fn bind_color(
        &mut self,
        track: ColorTrack,
        setter: impl FnMut(&mut Context, Color) + Send + Sync + 'static,
    ) {
        self.bindings.push(Binding::Color {
            track,
            setter: Box::new(setter),
            gate: ChangeGate::new(),
        });
    }

    /// Binds a staggered track to a closure that receives the context, the item index, and that
    /// item's value, for every index from 0 to `count - 1`. Unchanged values are skipped per
    /// item.
    ///
    /// # Errors
    /// Returns [`TweenError::NoItems`] when `count` is 0, and [`TweenError::TooManyItems`] when
    /// `count` is above [`MAXIMUM_STAGGERED_ITEMS`].
    pub fn bind_staggered(
        &mut self,
        track: StaggeredTrack,
        count: usize,
        setter: impl FnMut(&mut Context, usize, f32) + Send + Sync + 'static,
    ) -> Result<(), TweenError> {
        if count == 0 {
            return Err(TweenError::NoItems);
        }
        if count > MAXIMUM_STAGGERED_ITEMS {
            return Err(TweenError::TooManyItems {
                count,
                maximum: MAXIMUM_STAGGERED_ITEMS,
            });
        }
        self.bindings.push(Binding::Staggered {
            track,
            setter: Box::new(setter),
            gates: vec![ChangeGate::new(); count],
        });
        Ok(())
    }

    /// Adds a child timeline that is applied at local time `time - start_seconds`, in the order
    /// added among the bindings. The child applies at every time, so before its start its tracks
    /// hold their first value. The parent forces the child along with itself.
    ///
    /// # Errors
    /// Returns [`TweenError`] when `start_seconds` is NaN or infinite.
    pub fn add_child(
        &mut self,
        child: Timeline<Context>,
        start_seconds: f32,
    ) -> Result<(), TweenError> {
        require_finite("start_seconds", start_seconds)?;
        self.bindings.push(Binding::Child {
            timeline: child,
            start_seconds,
        });
        Ok(())
    }

    /// Applies every binding in the order added at `seconds`. Any time may be applied in any
    /// order: seeking backward gives the values playing forward gave at that time.
    ///
    /// # Errors
    /// Returns [`TweenError::NotFinite`] when `seconds` is NaN or infinite.
    pub fn apply(&mut self, context: &mut Context, seconds: f32) -> Result<(), TweenError> {
        require_finite("seconds", seconds)?;
        if self.writes_every_apply {
            self.force_next_apply();
        }
        for binding in &mut self.bindings {
            binding.apply(context, seconds)?;
        }
        Ok(())
    }

    /// Makes the next apply call every closure, even for unchanged values, children included.
    pub fn force_next_apply(&mut self) {
        for binding in &mut self.bindings {
            binding.forget();
        }
    }

    /// The number of bindings; a child timeline counts as one.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub const fn binding_count(&self) -> usize {
        self.bindings.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOLERANCE: f32 = 1.0e-5;

    fn assert_close(actual: f32, expected: f32) {
        assert!(
            (actual - expected).abs() <= TOLERANCE,
            "{actual} is not close to {expected}"
        );
    }

    fn spring(damping_ratio: f32) -> DampedSpring {
        DampedSpring::new(2.0, damping_ratio).expect("valid spring")
    }

    #[test]
    fn spring_starts_at_one_and_decays() {
        for ratio in [0.2, 1.0, 1.0005, 3.0] {
            let spring = spring(ratio);
            assert_close(spring.impulse_offset_at(0.0), 1.0);
            assert_close(spring.impulse_offset_at(-5.0), 1.0);
            assert_close(spring.step_progress_at(0.0), 0.0);
            assert!(spring.impulse_offset_at(10.0).abs() < 1.0e-4);
        }
    }

    #[test]
    fn spring_overshoots_only_when_under_damped() {
        let samples = || (1..400).map(|step| step as f32 * 0.005);
        assert!(samples().any(|seconds| spring(0.2).step_progress_at(seconds) > 1.1));
        for ratio in [1.0, 2.0, 5.0] {
            assert!(samples().all(|seconds| spring(ratio).step_progress_at(seconds) <= 1.0001));
        }
    }

    #[test]
    fn spring_known_value() {
        // Critical at omega * t = 1: 2 / e.
        let spring = DampedSpring::new(1.0 / std::f32::consts::TAU, 1.0).expect("valid");
        assert_close(spring.impulse_offset_at(1.0), 2.0 / std::f32::consts::E);
    }

    #[test]
    fn spring_settle_times_are_honored() {
        for ratio in [0.1, 0.5, 1.0, 2.0, 8.0] {
            let spring = spring(ratio);
            let tolerance = 0.01;
            let settle = spring.impulse_settle_seconds(tolerance).expect("valid");
            assert_eq!(spring.step_settle_seconds(tolerance), Ok(settle));
            for step in 0..200 {
                let seconds = settle + step as f32 * 0.01;
                assert!(spring.impulse_offset_at(seconds).abs() <= tolerance);
            }
        }
        assert_eq!(spring(1.0).impulse_settle_seconds(10.0), Ok(0.0));
    }

    #[test]
    fn spring_rejects_bad_numbers() {
        for bad in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert!(DampedSpring::new(bad, 1.0).is_err());
            assert!(DampedSpring::new(1.0, bad).is_err());
            assert!(spring(1.0).impulse_settle_seconds(bad).is_err());
        }
        assert_eq!(
            DampedSpring::new(1.0, -1.0),
            Err(TweenError::NotPositive {
                name: "damping_ratio"
            })
        );
        assert_eq!(
            DampedSpring::new(f32::NAN, 1.0),
            Err(TweenError::NotFinite {
                name: "frequency_hertz"
            })
        );
    }

    #[test]
    fn spring_track_before_inside_and_after() {
        let track = SpringTrack::new(
            1.0,
            10.0,
            20.0,
            spring(0.3),
            DEFAULT_SPRING_SETTLE_TOLERANCE,
        )
        .expect("valid");
        assert_eq!(track.start_seconds(), 1.0);
        assert!(track.end_seconds() > 1.0);
        assert_eq!(track.value_at(0.0), 10.0);
        assert_eq!(track.value_at(1.0), 10.0);
        assert!(track.value_at(1.2) > 10.0);
        assert!((1..100).any(|step| track.value_at(1.0 + step as f32 * 0.01) > 20.0));
        assert_eq!(track.value_at(track.end_seconds()), 20.0);
        assert_eq!(track.value_at(1000.0), 20.0);
        assert!(SpringTrack::new(f32::NAN, 0.0, 1.0, spring(1.0), 0.1).is_err());
        assert!(SpringTrack::new(0.0, 0.0, 1.0, spring(1.0), 0.0).is_err());
    }

    #[test]
    fn spring_with_huge_damping_ratio_still_moves_and_settles() {
        for ratio in [1.0e3, 1.0e4, 1.0e6] {
            let spring = spring(ratio);
            let offset = spring.impulse_offset_at(1.0);
            assert!((0.0..1.0).contains(&offset), "ratio {ratio} gave {offset}");
            let settle = spring.impulse_settle_seconds(0.01).expect("valid");
            assert!(
                settle.is_finite() && settle > 0.0,
                "ratio {ratio} gave {settle}"
            );
            assert!(spring.impulse_offset_at(settle).abs() <= 0.01);
        }
    }

    #[test]
    fn spring_track_rejects_a_non_finite_end() {
        let slow = DampedSpring::new(f32::MIN_POSITIVE, 0.1).expect("valid");
        assert_eq!(
            SpringTrack::new(0.0, 0.0, 1.0, slow, 1.0e-3),
            Err(TweenError::NotFinite {
                name: "end_seconds"
            })
        );
    }

    #[test]
    fn soft_limit_never_rounds_above_the_maximum() {
        for (knee, maximum) in [(0.1, 0.3), (1.1, 3.3), (0.7, 1.3), (2.3, 2.4)] {
            let limit = SoftLimit::new(knee, maximum).expect("valid limit");
            for value in [knee + 0.001, maximum, 10.0, 1.0e6, f32::MAX] {
                assert!(limit.apply(value) <= maximum);
                assert!(limit.apply(-value) >= -maximum);
            }
        }
    }

    #[test]
    fn soft_limit_vector_survives_huge_and_bad_components() {
        let limit = soft_limit();
        for huge in [1.0e30, f32::MAX] {
            let limited = limit.apply_to_vector(Vec2::new(huge, huge));
            assert!(limited.length() <= 5.0 && limited.length() > 4.9);
            assert_close(limited.x, limited.y);
            assert!(limited.x > 0.0);
        }
        let negative = limit.apply_to_vector(Vec2::new(0.0, -1.0e30));
        assert_close(negative.y, -5.0);
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert!(limit.apply_to_vector(Vec2::new(bad, 1.0)).is_nan());
            assert!(limit.apply_to_vector(Vec2::new(1.0, bad)).is_nan());
        }
    }

    fn soft_limit() -> SoftLimit {
        SoftLimit::new(2.0, 5.0).expect("valid limit")
    }

    #[test]
    fn soft_limit_is_continuous_and_bounded() {
        let limit = soft_limit();
        assert_eq!(limit.apply(1.5), 1.5);
        assert_eq!(limit.apply(2.0), 2.0);
        assert_close(limit.apply(2.0 + 1.0e-4), 2.0 + 1.0e-4);
        assert!(limit.apply(3.0) > 2.0 && limit.apply(3.0) < 3.0);
        assert!(limit.apply(1.0e6) <= 5.0);
        assert!(limit.apply(f32::MAX) <= 5.0);
        assert_close(limit.apply(1.0e6), 5.0);
    }

    #[test]
    fn soft_limit_keeps_the_sign() {
        let limit = soft_limit();
        for value in [0.5, 3.0, 40.0] {
            assert_eq!(limit.apply(-value), -limit.apply(value));
        }
    }

    #[test]
    fn soft_limit_vector_keeps_direction() {
        let limit = soft_limit();
        assert_eq!(limit.apply_to_vector(Vec2::ZERO), Vec2::ZERO);
        assert_eq!(
            limit.apply_to_vector(Vec2::new(1.0, 1.0)),
            Vec2::new(1.0, 1.0)
        );
        let limited = limit.apply_to_vector(Vec2::new(30.0, 40.0));
        assert!(limited.length() <= 5.0);
        assert_close(limited.y / limited.x, 40.0 / 30.0);
        assert!(limit.apply_to_vector(Vec2::new(-30.0, 0.0)).x < -4.9);
    }

    #[test]
    fn soft_limit_rejects_bad_numbers() {
        assert_eq!(
            SoftLimit::new(5.0, 5.0),
            Err(TweenError::KneeNotBelowMaximum)
        );
        assert!(SoftLimit::new(-1.0, 5.0).is_err());
        assert!(SoftLimit::new(f32::NAN, 5.0).is_err());
        assert!(SoftLimit::new(1.0, f32::INFINITY).is_err());
        assert!(SoftLimit::new(0.0, 1.0).is_ok());
    }

    fn linear(start: f32, duration: f32, from: f32, to: f32) -> Tween {
        Tween::linear(start, duration, from, to).expect("valid tween")
    }

    #[derive(Clone, Debug, Default, PartialEq)]
    struct Probe {
        number: f32,
        color: Option<Color>,
        staggered: [f32; 3],
        child: f32,
        grandchild: f32,
        writes: u32,
    }

    fn without_writes(probe: &Probe) -> Probe {
        Probe {
            writes: 0,
            ..probe.clone()
        }
    }

    fn probe_timeline() -> Timeline<Probe> {
        let mut timeline = Timeline::new();
        let eased =
            Tween::new(1.0, 2.0, 0.0, 10.0, EaseFunction::QuadraticInOut).expect("valid tween");
        timeline.bind_number(eased, |probe: &mut Probe, value| {
            probe.number = value;
            probe.writes += 1;
        });
        let amount = linear(0.0, 4.0, 0.0, 1.0);
        let blue = Color::srgb(0.0, 0.0, 1.0);
        let yellow = Color::srgb(1.0, 1.0, 0.0);
        let color_track = ColorTrack::new(amount, blue, yellow);
        timeline.bind_color(color_track, |probe: &mut Probe, color| {
            probe.color = Some(color);
            probe.writes += 1;
        });
        let staggered = StaggeredTrack::new(linear(0.5, 1.0, 0.0, 1.0), 0.25).expect("valid step");
        timeline
            .bind_staggered(staggered, 3, |probe: &mut Probe, index, value| {
                probe.staggered[index] = value;
                probe.writes += 1;
            })
            .expect("three items");
        let mut child = Timeline::new();
        child.bind_number(linear(0.0, 1.0, 0.0, 5.0), |probe: &mut Probe, value| {
            probe.child = value;
            probe.writes += 1;
        });
        let mut grandchild = Timeline::new();
        grandchild.bind_number(linear(0.0, 2.0, 0.0, 8.0), |probe: &mut Probe, value| {
            probe.grandchild = value;
            probe.writes += 1;
        });
        child.add_child(grandchild, 0.5).expect("finite start");
        timeline.add_child(child, 3.0).expect("finite start");
        timeline
    }

    #[test]
    fn easing_curves_start_at_from_and_end_exactly_at_to() {
        for easing in [
            EaseFunction::Linear,
            EaseFunction::QuadraticIn,
            EaseFunction::CubicOut,
            EaseFunction::SineInOut,
        ] {
            let tween = Tween::new(2.0, 4.0, 10.0, 30.0, easing).expect("valid tween");
            assert_close(tween.value_at(-5.0), 10.0);
            assert_close(tween.value_at(2.0), 10.0);
            assert_eq!(tween.value_at(6.0), 30.0);
            assert_eq!(tween.value_at(100.0), 30.0);
        }
    }

    #[test]
    fn easing_shapes_the_middle_of_the_span() {
        let cubic = Tween::new(0.0, 2.0, 10.0, 20.0, EaseFunction::CubicInOut).expect("valid");
        assert_close(cubic.value_at(1.0), 15.0);
        let quadratic = Tween::new(0.0, 2.0, 0.0, 1.0, EaseFunction::QuadraticIn).expect("valid");
        assert_close(quadratic.value_at(1.0), 0.25);
        assert_close(linear(0.0, 2.0, 0.0, 8.0).value_at(0.5), 2.0);
    }

    #[test]
    fn a_zero_duration_tween_jumps_at_its_start() {
        let jump = linear(1.0, 0.0, 3.0, 7.0);
        assert_eq!(jump.value_at(0.999), 3.0);
        assert_eq!(jump.value_at(1.0), 7.0);
    }

    #[test]
    fn tweens_refuse_bad_numbers() {
        assert_eq!(
            Tween::linear(f32::NAN, 1.0, 0.0, 1.0),
            Err(TweenError::NotFinite {
                name: "start_seconds"
            })
        );
        assert_eq!(
            Tween::linear(0.0, -1.0, 0.0, 1.0),
            Err(TweenError::Negative {
                name: "duration_seconds"
            })
        );
        assert_eq!(
            Tween::linear(0.0, 1.0, 0.0, f32::INFINITY),
            Err(TweenError::NotFinite { name: "to" })
        );
    }

    #[test]
    fn a_sequence_plays_its_pieces_back_to_back() {
        let sequence = TweenSequence::starting_at(1.0, 0.0)
            .to(10.0, 2.0)
            .hold(1.0)
            .to(0.0, 1.0)
            .build()
            .expect("valid sequence");
        assert_eq!(sequence.piece_count(), 3);
        assert_eq!(sequence.start_seconds(), 1.0);
        assert_eq!(sequence.end_seconds(), 5.0);
        for (time, expected) in [
            (0.0, 0.0),
            (1.0, 0.0),
            (2.0, 5.0),
            (3.0, 10.0),
            (3.5, 10.0),
            (4.0, 10.0),
            (4.5, 5.0),
            (5.0, 0.0),
            (9.0, 0.0),
        ] {
            assert_close(sequence.value_at(time), expected);
        }
    }

    #[test]
    fn a_sequence_needs_a_piece_and_valid_numbers() {
        assert_eq!(
            TweenSequence::starting_at(0.0, 0.0).build(),
            Err(TweenError::EmptySequence)
        );
        assert_eq!(
            TweenSequence::starting_at(0.0, 0.0).to(1.0, -1.0).build(),
            Err(TweenError::Negative {
                name: "duration_seconds"
            })
        );
    }

    #[test]
    fn staggered_items_start_one_step_apart() {
        let staggered = StaggeredTrack::new(linear(1.0, 2.0, 0.0, 1.0), 0.5).expect("valid step");
        assert_eq!(staggered.start_seconds_of(0), 1.0);
        assert_eq!(staggered.start_seconds_of(2), 2.0);
        assert_eq!(staggered.end_seconds_of(2), 4.0);
        assert_close(staggered.value_at(0, 2.0), 0.5);
        assert_close(staggered.value_at(2, 2.0), 0.0);
        assert_close(staggered.value_at(2, 3.0), 0.5);
        assert_close(staggered.value_at(2, 9.0), 1.0);
        assert!(StaggeredTrack::new(linear(0.0, 1.0, 0.0, 1.0), -0.5).is_err());
    }

    #[test]
    fn a_color_track_mixes_in_oklab_by_its_amount() {
        let from = Color::srgb(0.0, 0.0, 1.0);
        let to = Color::srgb(1.0, 1.0, 0.0);
        let track = ColorTrack::new(linear(1.0, 2.0, 0.0, 1.0), from, to);
        assert_eq!(track.color_at(0.0), from.mix_perceptual(&to, 0.0));
        assert_eq!(track.color_at(2.0), from.mix_perceptual(&to, 0.5));
        assert_eq!(track.color_at(5.0), from.mix_perceptual(&to, 1.0));
        assert_eq!(track.start_seconds(), 1.0);
        assert_eq!(track.end_seconds(), 3.0);
        let overshoot = ColorTrack::new(linear(0.0, 1.0, 0.0, 2.0), from, to);
        assert_eq!(overshoot.color_at(1.0), from.mix_perceptual(&to, 1.0));
    }

    #[test]
    fn seeking_gives_the_values_that_playing_forward_gave() {
        let times: Vec<f32> = (0..=48).map(|step| step as f32 * 0.125).collect();
        let mut playing = probe_timeline();
        let mut probe = Probe::default();
        let mut forward = Vec::new();
        for time in &times {
            playing.apply(&mut probe, *time).expect("finite time");
            forward.push(without_writes(&probe));
        }
        for (time, expected) in times.iter().zip(&forward).rev() {
            playing.apply(&mut probe, *time).expect("finite time");
            assert_eq!(&without_writes(&probe), expected, "backward to {time}");
        }
        for step in [40, 3, 25, 0, 47, 12, 12, 30] {
            let mut fresh = probe_timeline();
            let mut fresh_probe = Probe::default();
            fresh
                .apply(&mut fresh_probe, times[step])
                .expect("finite time");
            assert_eq!(
                without_writes(&fresh_probe),
                forward[step],
                "jump to {}",
                times[step]
            );
        }
    }

    #[test]
    fn child_timelines_run_on_local_time_at_any_depth() {
        let mut timeline = probe_timeline();
        let mut probe = Probe::default();
        timeline.apply(&mut probe, 1.0).expect("finite time");
        assert_eq!((probe.child, probe.grandchild), (0.0, 0.0));
        timeline.apply(&mut probe, 3.5).expect("finite time");
        assert_close(probe.child, 2.5);
        assert_eq!(probe.grandchild, 0.0);
        timeline.apply(&mut probe, 5.5).expect("finite time");
        assert_eq!(probe.child, 5.0);
        assert_close(probe.grandchild, 8.0);
        timeline.apply(&mut probe, 4.5).expect("finite time");
        assert_close(probe.grandchild, 4.0);
        assert_eq!(timeline.binding_count(), 4);
    }

    #[test]
    fn closures_run_only_when_the_value_changes() {
        let mut timeline: Timeline<Probe> = Timeline::new();
        timeline.bind_number(linear(1.0, 1.0, 0.0, 1.0), |probe: &mut Probe, value| {
            probe.number = value;
            probe.writes += 1;
        });
        let mut probe = Probe::default();
        for (time, writes) in [(0.0, 1), (0.5, 1), (1.5, 2), (1.5, 2), (2.0, 3), (9.0, 3)] {
            timeline.apply(&mut probe, time).expect("finite time");
            assert_eq!(probe.writes, writes, "at {time}");
        }
        timeline.force_next_apply();
        timeline.apply(&mut probe, 9.0).expect("finite time");
        assert_eq!(probe.writes, 4);
    }

    #[test]
    fn a_write_every_apply_timeline_never_skips() {
        let mut timeline: Timeline<Probe> = Timeline::writing_every_apply();
        timeline.bind_number(linear(1.0, 1.0, 0.0, 1.0), |probe: &mut Probe, _| {
            probe.writes += 1;
        });
        let mut probe = Probe::default();
        timeline.apply(&mut probe, 0.0).expect("finite time");
        timeline.apply(&mut probe, 0.0).expect("finite time");
        assert_eq!(probe.writes, 2);
    }

    #[test]
    fn forcing_the_parent_forces_its_children_and_staggered_items() {
        let mut timeline = probe_timeline();
        let mut probe = Probe::default();
        timeline.apply(&mut probe, 9.0).expect("finite time");
        let after_first = probe.writes;
        timeline.apply(&mut probe, 9.0).expect("finite time");
        assert_eq!(probe.writes, after_first);
        timeline.force_next_apply();
        timeline.apply(&mut probe, 9.0).expect("finite time");
        assert_eq!(probe.writes, 2 * after_first);
    }

    #[test]
    fn a_timeline_refuses_bad_times_and_counts() {
        let mut timeline: Timeline<Probe> = Timeline::default();
        let mut probe = Probe::default();
        assert_eq!(
            timeline.apply(&mut probe, f32::NAN),
            Err(TweenError::NotFinite { name: "seconds" })
        );
        let track = StaggeredTrack::new(linear(0.0, 1.0, 0.0, 1.0), 0.1).expect("valid step");
        assert_eq!(
            timeline.bind_staggered(track, 0, |_: &mut Probe, _, _| {}),
            Err(TweenError::NoItems)
        );
        assert!(timeline.add_child(Timeline::new(), f32::INFINITY).is_err());
    }

    #[test]
    fn a_staggered_binding_accepts_exactly_the_maximum_item_count() {
        let mut timeline: Timeline<Probe> = Timeline::default();
        let track = StaggeredTrack::new(linear(0.0, 1.0, 0.0, 1.0), 0.1).expect("valid step");
        assert_eq!(
            timeline.bind_staggered(track, MAXIMUM_STAGGERED_ITEMS, |_: &mut Probe, _, _| {}),
            Ok(())
        );
    }

    #[test]
    fn a_staggered_binding_refuses_more_than_the_maximum_item_count() {
        for count in [MAXIMUM_STAGGERED_ITEMS + 1, usize::MAX] {
            let mut timeline: Timeline<Probe> = Timeline::default();
            let track = StaggeredTrack::new(linear(0.0, 1.0, 0.0, 1.0), 0.1).expect("valid step");
            assert_eq!(
                timeline.bind_staggered(track, count, |_: &mut Probe, _, _| {}),
                Err(TweenError::TooManyItems {
                    count,
                    maximum: MAXIMUM_STAGGERED_ITEMS
                })
            );
        }
    }

    #[test]
    fn the_clock_caps_each_delta_and_ignores_bad_ones() {
        let mut clock = TweenClock::unbounded(0.1).expect("valid cap");
        clock.advance(1.0);
        assert_close(clock.elapsed_seconds(), 0.1);
        for ignored in [0.0, -1.0, f32::NAN] {
            clock.advance(ignored);
        }
        assert_close(clock.elapsed_seconds(), 0.1);
        clock.advance(0.05);
        assert_close(clock.elapsed_seconds(), 0.15);
    }

    #[test]
    fn a_looping_clock_wraps_and_a_seek_goes_anywhere() {
        let mut clock = TweenClock::looping(2.0, 0.5).expect("valid clock");
        for _ in 0..5 {
            clock.advance(0.5);
        }
        assert_close(clock.elapsed_seconds(), 0.5);
        clock.seek(-0.5).expect("finite time");
        assert_close(clock.elapsed_seconds(), 1.5);
        clock.seek(4.25).expect("finite time");
        assert_close(clock.elapsed_seconds(), 0.25);
        assert_eq!(clock.loop_seconds(), Some(2.0));
    }

    #[test]
    fn a_clock_with_loaded_bad_fields_stays_finite() {
        let bad_values = [0.0, -1.0, f32::NAN, f32::INFINITY];
        for bad in bad_values {
            let mut clock = TweenClock {
                elapsed_seconds: bad,
                loop_seconds: Some(bad),
                maximum_delta_seconds: bad,
            };
            assert!(clock.elapsed_seconds().is_finite());
            assert_eq!(clock.loop_seconds(), None);
            clock.advance(1.0);
            assert!(clock.elapsed_seconds().is_finite());
            assert_close(clock.elapsed_seconds(), 0.1);
        }
    }

    #[test]
    fn a_child_applies_with_extreme_finite_times() {
        let mut child = Timeline::new();
        child.bind_number(linear(0.0, 1.0, 0.0, 1.0), |probe: &mut Probe, value| {
            probe.child = value;
        });
        let mut timeline = Timeline::new();
        timeline.bind_number(linear(0.0, 1.0, 0.0, 1.0), |probe: &mut Probe, value| {
            probe.number = value;
        });
        timeline.add_child(child, -3.0e38).expect("finite start");
        timeline.bind_number(linear(0.0, 1.0, 5.0, 6.0), |probe: &mut Probe, value| {
            probe.grandchild = value;
        });
        let mut probe = Probe::default();
        assert_eq!(timeline.apply(&mut probe, 3.0e38), Ok(()));
        assert_close(probe.number, 1.0);
        assert_close(probe.child, 1.0);
        assert_close(probe.grandchild, 6.0);
    }

    #[test]
    fn clocks_refuse_bad_settings() {
        assert!(TweenClock::unbounded(0.0).is_err());
        assert!(TweenClock::looping(0.0, 0.1).is_err());
        assert!(TweenClock::looping(1.0, f32::NAN).is_err());
        let mut clock = TweenClock::unbounded(0.1).expect("valid cap");
        assert_eq!(
            clock.seek(-1.0),
            Err(TweenError::Negative { name: "seconds" })
        );
        assert!(clock.seek(f32::INFINITY).is_err());
    }

    #[test]
    fn a_tween_reports_its_end_values_and_duration() {
        let tween = Tween::new(1.0, 2.0, 5.0, 9.0, EaseFunction::Linear).expect("valid tween");
        assert_eq!(tween.start_value(), 5.0);
        assert_eq!(tween.end_value(), 9.0);
        assert_eq!(tween.duration_seconds(), 2.0);
    }
}
