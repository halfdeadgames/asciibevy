//! How widgets move: one description of a glide ([`WidgetMotion`]) and a helper that follows a
//! target with it ([`MotionFollower`]).

use std::f32::consts::TAU;

use asciibevy::DampedSpring;
use bevy::prelude::*;

/// Two targets closer than this count as the same target.
const TARGET_EPSILON: f32 = 1.0e-6;
/// A spring is at rest when it is this close to its target, as a share of the distance it had to
/// go, and moving this slowly.
const SETTLE_FRACTION: f32 = 1.0e-3;
/// The smallest distance that still counts as "not there yet", so values near float precision
/// settle instead of jittering.
const ABSOLUTE_FLOOR: f32 = 1.0e-4;
/// The most steps one `advance` call splits a spring into, so a huge time step stays cheap.
const MAXIMUM_SPRING_STEPS: usize = 2000;
/// How far (in radians of the spring's swing) one integration step goes at most.
const RADIANS_PER_STEP: f32 = 0.05;

/// How a widget moves something (a scrollbar thumb, a slider handle, a progress fill) to a new
/// place. Every widget that glides reads one of these, from the first that exists: the widget's
/// own skin (`with_motion`), else the [`WidgetTheme`](crate::WidgetTheme) field `motion` (ask
/// [`WidgetTheme::motion_or`](crate::WidgetTheme::motion_or)). Drags that follow the pointer never
/// glide; only moves by keys, the wheel, clicks, and setters do.
///
/// ```ignore
/// // App-wide, for every widget that glides:
/// app.insert_resource(WidgetTheme {
///     motion: WidgetMotion::spring(3.0, 0.5),
///     ..default()
/// });
/// // For one kind of widget:
/// app.insert_default_skin(ScrollbarSkin::default().with_motion(WidgetMotion::Instant));
/// // For one widget:
/// commands.entity(terminal).push_layer((
///     GridSlider::new("Pitch", 0.0..=200.0, 120.0),
///     SliderSkin::default().with_motion(WidgetMotion::eased(0.3, EaseFunction::CubicInOut)),
///     Panel::new(CellRectangle::new(2, 4, 40, 1)),
/// ));
/// ```
///
/// The spring is the engine's [`DampedSpring`]: a damping ratio below 1 overshoots and rings,
/// exactly 1 settles fastest, and above 1 creeps. A spring with a frequency or damping ratio that
/// is not above zero (or not finite) warns once and moves like the default instead.
#[derive(Reflect, Clone, Copy, Debug, PartialEq)]
#[reflect(Default)]
pub enum WidgetMotion {
    /// Jumps to the new place at once.
    Instant,
    /// Moves over `seconds` along `easing`. Zero or less jumps at once.
    Eased {
        /// How long the move takes.
        seconds: f32,
        /// The curve of the move.
        easing: EaseFunction,
    },
    /// Swings toward the new place like the engine's [`DampedSpring`], overshooting when its
    /// damping ratio is below 1.
    Spring {
        /// How many times a second the spring swings when undamped.
        frequency_hertz: f32,
        /// How strongly the swing is damped (0.5 rings, 1 settles fastest, above 1 creeps).
        damping_ratio: f32,
    },
}

impl Default for WidgetMotion {
    /// 0.1 seconds along `QuadraticOut`, the motion of the default
    /// [`WidgetTheme`](crate::WidgetTheme).
    fn default() -> Self {
        Self::eased(0.1, EaseFunction::QuadraticOut)
    }
}

impl WidgetMotion {
    /// A move over `seconds` along `easing`.
    ///
    /// ```ignore
    /// WidgetMotion::eased(0.25, EaseFunction::CubicOut)
    /// ```
    #[must_use]
    pub const fn eased(seconds: f32, easing: EaseFunction) -> Self {
        Self::Eased { seconds, easing }
    }

    /// A spring swinging `frequency_hertz` times a second when undamped, with `damping_ratio`.
    ///
    /// ```ignore
    /// WidgetMotion::spring(3.0, 0.5)
    /// ```
    #[must_use]
    pub const fn spring(frequency_hertz: f32, damping_ratio: f32) -> Self {
        Self::Spring {
            frequency_hertz,
            damping_ratio,
        }
    }

    /// This motion, or the default one when it is a spring the engine rejects.
    fn resolved(self) -> Self {
        if let Self::Spring {
            frequency_hertz,
            damping_ratio,
        } = self
            && DampedSpring::new(frequency_hertz, damping_ratio).is_err()
        {
            warn_once!(
                "A WidgetMotion::Spring needs a frequency and a damping ratio above zero; \
                 using the default motion instead"
            );
            return Self::default();
        }
        self
    }
}

/// Follows a target value with a [`WidgetMotion`]: it keeps the current value, the target, the
/// start of the move, and the velocity, so a widget (built in, or your own) drives a glide in a
/// few lines. Aim it each frame at where the widget should be, advance it by the frame's time,
/// and draw at [`value`](Self::value). A new target in the middle of a move goes on from where
/// the value is (and, for a spring, at the speed it has).
///
/// `Default` is a follower at rest at 0.0. A follower is plain data and is not saved: after a
/// savestate load a widget starts it again at rest at the value it should show.
///
/// [`advance`](Self::advance) returns whether the follower is still moving, so a widget that
/// draws only when needed keeps redrawing until it arrives:
///
/// ```ignore
/// use asciibevy_ui::prelude::*;
/// use bevy::prelude::*;
///
/// #[derive(Component)]
/// struct Gauge {
///     fraction: f32,
///     needle: MotionFollower,
/// }
///
/// fn glide_gauges(time: Res<Time>, theme: Res<WidgetTheme>, mut gauges: Query<&mut Gauge>) {
///     // With a skin of your own, pass its motion instead of `None`.
///     let motion = theme.motion_or(None);
///     for mut gauge in &mut gauges {
///         let fraction = gauge.fraction;
///         gauge.needle.aim(fraction, motion);
///         if gauge.needle.advance(time.delta_secs(), motion) {
///             // Still moving: keep redrawing at gauge.needle.value().
///         }
///     }
/// }
/// ```
///
/// Read the time from `Res<Time>` in `Update`, so the virtual clock (pause, speed) applies.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MotionFollower {
    value: f32,
    target: f32,
    start: f32,
    velocity: f32,
    elapsed: f32,
    scale: f32,
}

impl MotionFollower {
    /// A follower at rest at `value`.
    #[must_use]
    pub const fn new(value: f32) -> Self {
        Self {
            value,
            target: value,
            start: value,
            velocity: 0.0,
            elapsed: 0.0,
            scale: 0.0,
        }
    }

    /// Where the follower is now.
    #[must_use]
    pub const fn value(&self) -> f32 {
        self.value
    }

    /// Where the follower is going.
    #[must_use]
    pub const fn target(&self) -> f32 {
        self.target
    }

    /// How fast the follower is moving now, in value units per second.
    #[must_use]
    pub const fn velocity(&self) -> f32 {
        self.velocity
    }

    /// How close counts as arrived: a thousandth of the distance of the move, but never less than
    /// a floor that stays clear of float precision.
    fn tolerance(&self) -> f32 {
        (SETTLE_FRACTION * self.scale).max(ABSOLUTE_FLOOR)
    }

    /// Whether the follower has not yet arrived at its target (or still has speed).
    #[must_use]
    pub fn is_moving(&self) -> bool {
        let tolerance = self.tolerance();
        (self.value - self.target).abs() > tolerance || self.velocity.abs() > tolerance
    }

    /// Puts the follower at `value`, at rest, with nowhere to go. Use it while the pointer drags
    /// the widget, so the drag stays exact.
    pub const fn snap_to(&mut self, value: f32) {
        *self = Self::new(value);
    }

    /// Aims at `target`. A target that is not finite is ignored. With [`WidgetMotion::Instant`]
    /// (or an eased motion of no time) the follower jumps; otherwise a target that differs from
    /// the current one starts a move from where the value is now, and the same target changes
    /// nothing.
    pub fn aim(&mut self, target: f32, motion: WidgetMotion) {
        if !target.is_finite() {
            return;
        }
        let motion = motion.resolved();
        let jumps = match motion {
            WidgetMotion::Instant => true,
            WidgetMotion::Eased { seconds, .. } => !(seconds.is_finite() && seconds > 0.0),
            WidgetMotion::Spring { .. } => false,
        };
        if jumps {
            self.snap_to(target);
        } else if (target - self.target).abs() > TARGET_EPSILON {
            self.start = self.value;
            self.target = target;
            self.elapsed = 0.0;
            self.scale = (target - self.value)
                .abs()
                .max(SETTLE_FRACTION * self.value.abs().max(1.0));
            if matches!(motion, WidgetMotion::Eased { .. }) {
                self.velocity = 0.0;
            }
        }
    }

    /// Moves along the glide by `delta_seconds`. Returns whether the follower is still moving:
    ///
    /// ```ignore
    /// if needle.advance(time.delta_secs(), motion) {
    ///     // Keep redrawing until it arrives.
    /// }
    /// ```
    pub fn advance(&mut self, delta_seconds: f32, motion: WidgetMotion) -> bool {
        let delta = if delta_seconds.is_finite() {
            delta_seconds.max(0.0)
        } else {
            0.0
        };
        match motion.resolved() {
            WidgetMotion::Instant => self.snap_to(self.target),
            WidgetMotion::Eased { seconds, easing } => self.advance_eased(delta, seconds, easing),
            WidgetMotion::Spring {
                frequency_hertz,
                damping_ratio,
            } => self.advance_spring(delta, frequency_hertz, damping_ratio),
        }
        self.is_moving()
    }

    fn advance_eased(&mut self, delta: f32, seconds: f32, easing: EaseFunction) {
        if !self.is_moving() || !(seconds.is_finite() && seconds > 0.0) {
            self.snap_to(self.target);
            return;
        }
        self.elapsed += delta;
        let progress = (self.elapsed / seconds).clamp(0.0, 1.0);
        if progress >= 1.0 {
            self.snap_to(self.target);
            return;
        }
        let moved = easing.sample_clamped(progress);
        let next = (self.target - self.start).mul_add(moved, self.start);
        self.velocity = if delta > 0.0 {
            (next - self.value) / delta
        } else {
            self.velocity
        };
        self.value = next;
    }

    fn advance_spring(&mut self, delta: f32, frequency_hertz: f32, damping_ratio: f32) {
        let omega = TAU * frequency_hertz;
        let longest_step = RADIANS_PER_STEP / (omega * damping_ratio.max(1.0));
        let steps = ((delta / longest_step).ceil() as usize).clamp(1, MAXIMUM_SPRING_STEPS);
        let step = delta / steps as f32;
        for _ in 0..steps {
            let pull = -omega * omega * (self.value - self.target);
            let friction = -2.0 * damping_ratio * omega * self.velocity;
            self.velocity += (pull + friction) * step;
            self.value += self.velocity * step;
        }
        // A step too long for the spring can blow the numbers up; arriving beats a broken widget.
        if !(self.value.is_finite() && self.velocity.is_finite()) {
            self.snap_to(self.target);
            return;
        }
        let tolerance = self.tolerance();
        let close = (self.value - self.target).abs() <= tolerance;
        let slow = self.velocity.abs() <= tolerance * omega;
        if close && slow {
            self.snap_to(self.target);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINEAR: WidgetMotion = WidgetMotion::eased(0.5, EaseFunction::Linear);

    #[test]
    fn an_eased_move_reaches_the_target_in_the_given_seconds() {
        let mut follower = MotionFollower::new(0.0);
        follower.aim(10.0, LINEAR);
        assert!(follower.advance(0.25, LINEAR));
        assert!((follower.value() - 5.0).abs() < 1e-4);
        assert!(!follower.advance(0.25, LINEAR));
        assert!((follower.value() - 10.0).abs() < f32::EPSILON);
        assert!(follower.velocity().abs() < f32::EPSILON);
    }

    #[test]
    fn instant_jumps_and_a_zero_time_ease_jumps() {
        let mut follower = MotionFollower::new(0.0);
        follower.aim(7.0, WidgetMotion::Instant);
        assert!((follower.value() - 7.0).abs() < f32::EPSILON);
        follower.aim(2.0, WidgetMotion::eased(0.0, EaseFunction::Linear));
        assert!((follower.value() - 2.0).abs() < f32::EPSILON);
        assert!(!follower.is_moving());
    }

    #[test]
    fn an_eased_retarget_goes_on_from_where_the_value_is() {
        let mut follower = MotionFollower::new(0.0);
        follower.aim(10.0, LINEAR);
        follower.advance(0.25, LINEAR);
        let before = follower.value();
        follower.aim(0.0, LINEAR);
        assert!((follower.value() - before).abs() < f32::EPSILON);
        follower.advance(0.25, LINEAR);
        assert!((follower.value() - before / 2.0).abs() < 1e-4);
        follower.advance(1.0, LINEAR);
        assert!(follower.value().abs() < f32::EPSILON);
    }

    #[test]
    fn a_spring_overshoots_settles_and_retargets_with_its_speed() {
        let motion = WidgetMotion::spring(2.0, 0.3);
        let mut follower = MotionFollower::new(0.0);
        follower.aim(1.0, motion);
        let mut highest = 0.0f32;
        for _ in 0..30 {
            follower.advance(1.0 / 60.0, motion);
            highest = highest.max(follower.value());
        }
        assert!(highest > 1.05, "an under-damped spring overshoots");
        let (value, velocity) = (follower.value(), follower.velocity());
        follower.aim(0.0, motion);
        assert!((follower.value() - value).abs() < f32::EPSILON);
        assert!((follower.velocity() - velocity).abs() < f32::EPSILON);
        for _ in 0..1200 {
            follower.advance(1.0 / 60.0, motion);
        }
        assert!(!follower.is_moving());
        assert!(follower.value().abs() < f32::EPSILON);
    }

    #[test]
    fn a_spring_far_from_zero_settles_instead_of_jittering() {
        let motion = WidgetMotion::spring(3.0, 0.6);
        let mut follower = MotionFollower::new(5000.0);
        follower.aim(5000.5, motion);
        for _ in 0..1200 {
            follower.advance(1.0 / 60.0, motion);
        }
        assert!(!follower.is_moving());
        assert!((follower.value() - 5000.5).abs() < f32::EPSILON);
    }

    #[test]
    fn a_huge_step_or_a_high_frequency_never_leaves_a_broken_value() {
        let motion = WidgetMotion::spring(5000.0, 0.01);
        let mut follower = MotionFollower::new(0.0);
        follower.aim(1.0, motion);
        follower.advance(1.0e6, motion);
        assert!(follower.value().is_finite());
        assert!(follower.velocity().is_finite());
        assert!((follower.value() - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn a_spring_the_engine_rejects_moves_like_the_default() {
        let mut follower = MotionFollower::new(0.0);
        let bad = WidgetMotion::spring(0.0, 1.0);
        follower.aim(1.0, bad);
        for _ in 0..30 {
            follower.advance(0.01, bad);
        }
        assert!((follower.value() - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn the_default_motion_is_a_tenth_of_a_second_of_quadratic_out() {
        assert_eq!(
            WidgetMotion::default(),
            WidgetMotion::Eased {
                seconds: 0.1,
                easing: EaseFunction::QuadraticOut,
            }
        );
        assert!(MotionFollower::default().value().abs() < f32::EPSILON);
    }
}
