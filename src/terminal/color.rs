//! Perceptual color helpers: mixing, hue colors, gradients, and palettes, all worked out in Oklab.
//!
//! `Color::mix` blends in the color space of the color it is called on, so mixing two `Srgba`
//! colors blends gamma-encoded channels and gives muddy middles. [`PerceptualMix`] converts to
//! Oklab first, so the middle of two colors looks halfway between them.
//!
//! [`oklch_in_srgb_gamut`] picks a color by lightness, chroma, and hue. [`OklabGradient`] blends between
//! color stops, [`ColorPalette`] holds a list of colors and snaps colors to it, and
//! [`DrawTarget::paint_gradient`](super::DrawTarget::paint_gradient) paints a gradient over cells.

use bevy::{
    color::{LinearRgba, Mix, Oklaba, Oklcha, color_difference::EuclideanDistance},
    prelude::*,
};

use super::grid::Cell;

/// How far a linear channel may lie outside 0 to 1 and still count as inside the sRGB gamut.
/// It absorbs the rounding error of the Oklab conversion, far below what 8 bits can show.
const GAMUT_TOLERANCE: f32 = 1.0e-4;
/// The most chroma any color inside the sRGB gamut has, rounded up.
const MAXIMUM_CHROMA: f32 = 0.5;
/// Halvings of the chroma search, which narrow it far below one 8-bit step.
const GAMUT_SEARCH_STEPS: u32 = 24;

/// Blending of two colors in Oklab, a space where equal steps look equally different.
pub trait PerceptualMix {
    /// Blends from `self` (`amount` 0.0) to `other` (`amount` 1.0) in Oklab. The result is
    /// always the [`Color::Oklaba`] variant, whatever variants the inputs are. `amount` is
    /// clamped to `0.0..=1.0` and NaN counts as 0.0.
    ///
    /// The blend is weighted by alpha (premultiplied): a fully transparent end has no color of
    /// its own, so mixing it with an opaque color keeps the opaque color's lightness and hue while
    /// the alpha interpolates, instead of passing through a dark or gray middle.
    #[must_use]
    fn mix_perceptual(&self, other: &Self, amount: f32) -> Self;
}

impl PerceptualMix for Color {
    fn mix_perceptual(&self, other: &Self, amount: f32) -> Self {
        let amount = if amount.is_nan() {
            0.0
        } else {
            amount.clamp(0.0, 1.0)
        };
        Self::Oklaba(mix_premultiplied(
            Oklaba::from(*self),
            Oklaba::from(*other),
            amount,
        ))
    }
}

/// Blends two Oklab colors weighted by their alpha, so a fully transparent end contributes no
/// color of its own: the result takes the other end's color while the alpha interpolates. When both
/// ends are fully transparent the plain blend is used, since no color has any weight.
fn mix_premultiplied(from: Oklaba, to: Oklaba, amount: f32) -> Oklaba {
    let alpha = from.alpha + (to.alpha - from.alpha) * amount;
    if alpha <= 0.0 {
        return from.mix(&to, amount);
    }
    let from_weight = from.alpha * (1.0 - amount);
    let to_weight = to.alpha * amount;
    let blend = |from_value: f32, to_value: f32| {
        (from_value * from_weight + to_value * to_weight) / (from_weight + to_weight)
    };
    Oklaba::new(
        blend(from.lightness, to.lightness),
        blend(from.a, to.a),
        blend(from.b, to.b),
        alpha,
    )
}

fn is_inside_srgb_gamut(color: Oklcha) -> bool {
    let linear = LinearRgba::from(color);
    [linear.red, linear.green, linear.blue]
        .into_iter()
        .all(|channel| (-GAMUT_TOLERANCE..=1.0 + GAMUT_TOLERANCE).contains(&channel))
}

/// A color from its Oklch parts, in the argument order of `Oklcha::new`. The chroma is lowered
/// until the color is inside the sRGB gamut, so no channel clips when it is drawn.
///
/// `lightness` is clamped to `0.0..=1.0`. `chroma` above 0.5 is clamped to 0.5 before it is
/// lowered into the gamut, and negative chroma counts as 0. `hue_degrees` is in degrees and wraps
/// around the circle (370 is 10, and -90 is 270). NaN counts as 0 for every argument.
/// Returns a [`Color::Oklcha`].
pub fn oklch_in_srgb_gamut(lightness: f32, chroma: f32, hue_degrees: f32) -> Color {
    let hue = if hue_degrees.is_finite() {
        hue_degrees.rem_euclid(360.0)
    } else {
        0.0
    };
    let lightness = if lightness.is_nan() {
        0.0
    } else {
        lightness.clamp(0.0, 1.0)
    };
    let chroma = if chroma.is_nan() {
        0.0
    } else {
        chroma.clamp(0.0, MAXIMUM_CHROMA)
    };
    let wanted = Oklcha::new(lightness, chroma, hue, 1.0);
    if is_inside_srgb_gamut(wanted) {
        return Color::Oklcha(wanted);
    }
    let mut inside = 0.0;
    let mut outside = chroma;
    for _ in 0..GAMUT_SEARCH_STEPS {
        let middle = 0.5 * (inside + outside);
        if is_inside_srgb_gamut(wanted.with_chroma(middle)) {
            inside = middle;
        } else {
            outside = middle;
        }
    }
    Color::Oklcha(wanted.with_chroma(inside))
}

#[derive(Reflect, Clone, Copy, Debug, PartialEq)]
struct GradientStop {
    position: f32,
    oklab: Oklaba,
}

/// A color ramp that blends between stops in Oklab.
///
/// Positions run from 0.0 to 1.0: stops with a NaN position are dropped, and the others are
/// clamped to that range. Sampling outside the first and last stop gives the end color.
///
/// Between two stops that are inside the sRGB gamut, the Oklab blend can leave the gamut
/// slightly. Cell colors are clamped per channel when they reach the GPU, so such a color shifts
/// a little from the one sampled.
#[derive(Reflect, Clone, Debug, PartialEq)]
pub struct OklabGradient {
    stops: Vec<GradientStop>,
}

impl OklabGradient {
    /// Builds a gradient from `(position, color)` stops.
    ///
    /// Positions are clamped to `0.0..=1.0`, stops with a NaN position are dropped, and the stops
    /// are sorted by position (stops at equal positions keep their given order).
    pub fn new(stops: impl IntoIterator<Item = (f32, Color)>) -> Self {
        let mut stops: Vec<GradientStop> = stops
            .into_iter()
            .filter(|(position, _)| !position.is_nan())
            .map(|(position, color)| GradientStop {
                position: position.clamp(0.0, 1.0),
                oklab: Oklaba::from(color),
            })
            .collect();
        stops.sort_by(|first, second| first.position.total_cmp(&second.position));
        Self { stops }
    }

    /// Builds a gradient with the colors spaced evenly from position 0.0 to 1.0. A single color
    /// sits at 0.0.
    pub fn evenly_spaced(colors: impl IntoIterator<Item = Color>) -> Self {
        let colors: Vec<Color> = colors.into_iter().collect();
        let last_index = colors.len().saturating_sub(1);
        Self::new(colors.into_iter().enumerate().map(|(index, color)| {
            let position = if last_index == 0 {
                0.0
            } else {
                index as f32 / last_index as f32
            };
            (position, color)
        }))
    }

    /// The color at `position`, clamped to `0.0..=1.0` (NaN counts as 0.0).
    ///
    /// The result is always the [`Color::Oklaba`] variant: a blend between two stops, or the end
    /// stop's color at and beyond the ends and for a single stop. An empty gradient gives
    /// transparent black. Blends are weighted by alpha, as in [`PerceptualMix::mix_perceptual`]: a
    /// fully transparent stop fades its neighbor's color in or out without tinting it.
    pub fn sample(&self, position: f32) -> Color {
        let (Some(first), Some(last)) = (self.stops.first(), self.stops.last()) else {
            return Color::Oklaba(Oklaba::new(0.0, 0.0, 0.0, 0.0));
        };
        let position = if position.is_nan() {
            0.0
        } else {
            position.clamp(0.0, 1.0)
        };
        if position <= first.position {
            return Color::Oklaba(first.oklab);
        }
        if position >= last.position {
            return Color::Oklaba(last.oklab);
        }
        let after_index = self.stops.partition_point(|stop| stop.position <= position);
        let (Some(before), Some(after)) = (
            self.stops.get(after_index.wrapping_sub(1)),
            self.stops.get(after_index),
        ) else {
            return Color::Oklaba(last.oklab);
        };
        let amount = (position - before.position) / (after.position - before.position);
        Color::Oklaba(mix_premultiplied(before.oklab, after.oklab, amount))
    }
}

/// A list of colors, for evenly spaced hues, samples of a gradient, or snapping colors to.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ColorPalette {
    colors: Vec<Color>,
}

impl ColorPalette {
    /// A palette of the given colors, in order.
    pub fn new(colors: impl IntoIterator<Item = Color>) -> Self {
        Self {
            colors: colors.into_iter().collect(),
        }
    }

    /// `count` colors spaced evenly around the hue circle, starting at hue 0, all with the same
    /// `lightness` and `chroma` (lowered where needed to stay in gamut, see [`oklch_in_srgb_gamut`]).
    pub fn hues(count: u32, lightness: f32, chroma: f32) -> Self {
        Self::new((0..count).map(|index| {
            let hue_degrees = 360.0 * index as f32 / count as f32;
            oklch_in_srgb_gamut(lightness, chroma, hue_degrees)
        }))
    }

    /// `count` colors sampled from `gradient` at evenly spaced positions from 0.0 to 1.0, both
    /// ends included. A count of 1 gives the color at 0.0, and 0 gives an empty palette.
    pub fn from_gradient(gradient: &OklabGradient, count: u32) -> Self {
        let last_index = count.saturating_sub(1);
        Self::new((0..count).map(|index| {
            let position = if last_index == 0 {
                0.0
            } else {
                index as f32 / last_index as f32
            };
            gradient.sample(position)
        }))
    }

    /// The colors, in order.
    pub fn colors(&self) -> &[Color] {
        &self.colors
    }

    /// The palette color closest to `color` by distance in Oklab, or `None` when the palette is
    /// empty.
    pub fn nearest(&self, color: Color) -> Option<Color> {
        let target = Oklaba::from(color);
        self.colors.iter().copied().min_by(|first, second| {
            let first_distance = Oklaba::from(*first).distance_squared(&target);
            let second_distance = Oklaba::from(*second).distance_squared(&target);
            first_distance.total_cmp(&second_distance)
        })
    }
}

/// The way a gradient runs across a rectangle of cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum GradientDirection {
    /// Position 0.0 at the left edge, 1.0 at the right edge.
    LeftToRight,
    /// Position 0.0 at the right edge, 1.0 at the left edge.
    RightToLeft,
    /// Position 0.0 at the top edge, 1.0 at the bottom edge.
    TopToBottom,
    /// Position 0.0 at the bottom edge, 1.0 at the top edge.
    BottomToTop,
}

/// Which colors of a cell a painting helper or a cell effect changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Reflect)]
#[non_exhaustive]
pub enum CellColorPart {
    /// The glyph's color.
    Foreground,
    /// The color behind the glyph.
    Background,
    /// Both colors.
    ForegroundAndBackground,
}

impl CellColorPart {
    /// The part a text `target=` value names: `foreground`, `background`, or `both`, in any case.
    pub(crate) fn from_target_name(name: &str) -> Option<Self> {
        match name.to_lowercase().as_str() {
            "foreground" => Some(Self::Foreground),
            "background" => Some(Self::Background),
            "both" => Some(Self::ForegroundAndBackground),
            _ => None,
        }
    }

    /// `cell` with each color this part names replaced by `change` applied to that color. The
    /// glyph and every other part of the cell stay.
    pub(super) fn recolor(self, cell: Cell, change: impl Fn(Color) -> Color) -> Cell {
        let foreground = change_if(self != Self::Background, cell.foreground(), &change);
        let background = change_if(self != Self::Foreground, cell.background(), &change);
        cell.with_foreground(foreground).with_background(background)
    }
}

fn change_if(applies: bool, color: Color, change: &impl Fn(Color) -> Color) -> Color {
    if applies { change(color) } else { color }
}

#[cfg(test)]
mod tests {
    use bevy::color::Srgba;

    use super::*;
    use crate::terminal::{Cell, CellRectangle, DrawTarget, GridCanvas};

    const TOLERANCE: f32 = 1.0e-4;

    fn assert_close(actual: f32, expected: f32) {
        assert!(
            (actual - expected).abs() <= TOLERANCE,
            "{actual} is not close to {expected}"
        );
    }

    fn assert_same_oklab(actual: Color, expected: Color) {
        let (actual, expected) = (Oklaba::from(actual), Oklaba::from(expected));
        assert_close(actual.lightness, expected.lightness);
        assert_close(actual.a, expected.a);
        assert_close(actual.b, expected.b);
        assert_close(actual.alpha, expected.alpha);
    }

    fn blue() -> Color {
        Color::srgb(0.0, 0.0, 1.0)
    }

    fn yellow() -> Color {
        Color::srgb(1.0, 1.0, 0.0)
    }

    #[test]
    fn mix_perceptual_midpoint_matches_the_oklab_average() {
        let first = Oklaba::from(blue());
        let second = Oklaba::from(yellow());
        let mixed = Oklaba::from(blue().mix_perceptual(&yellow(), 0.5));
        assert_close(mixed.lightness, 0.5 * (first.lightness + second.lightness));
        assert_close(mixed.a, 0.5 * (first.a + second.a));
        assert_close(mixed.b, 0.5 * (first.b + second.b));
        assert_close(mixed.alpha, 1.0);
    }

    #[test]
    fn mix_perceptual_differs_from_the_srgb_mix() {
        let perceptual = Srgba::from(blue().mix_perceptual(&yellow(), 0.5));
        let plain = Srgba::from(blue().mix(&yellow(), 0.5));
        assert_close(plain.red, 0.5);
        assert_close(plain.green, 0.5);
        assert_close(plain.blue, 0.5);
        assert!((perceptual.red - plain.red).abs() > 0.05);
        assert!((perceptual.green - plain.green).abs() > 0.05);
    }

    #[test]
    fn mix_perceptual_returns_an_oklab_color() {
        assert!(matches!(
            blue().mix_perceptual(&yellow(), 0.3),
            Color::Oklaba(_)
        ));
    }

    #[test]
    fn mix_perceptual_clamps_the_amount_and_treats_nan_as_zero() {
        assert_eq!(
            blue().mix_perceptual(&yellow(), 2.0),
            blue().mix_perceptual(&yellow(), 1.0)
        );
        assert_eq!(
            blue().mix_perceptual(&yellow(), -1.0),
            blue().mix_perceptual(&yellow(), 0.0)
        );
        assert_eq!(
            blue().mix_perceptual(&yellow(), f32::NAN),
            blue().mix_perceptual(&yellow(), 0.0)
        );
        let end = Oklaba::from(blue().mix_perceptual(&yellow(), 1.0));
        assert_close(end.lightness, Oklaba::from(yellow()).lightness);
    }

    #[test]
    fn oklch_in_srgb_gamut_stays_inside_the_srgb_gamut() {
        for hue_step in 0..72_u8 {
            for lightness in [0.0, 0.1, 0.5, 0.9, 1.0] {
                let hue = f32::from(hue_step) * 5.0;
                let color = Srgba::from(oklch_in_srgb_gamut(lightness, 0.5, hue));
                for channel in [color.red, color.green, color.blue] {
                    assert!(
                        (-1.0e-3..=1.0 + 1.0e-3).contains(&channel),
                        "hue {hue} lightness {lightness} has channel {channel}"
                    );
                }
            }
        }
    }

    #[test]
    fn oklch_in_srgb_gamut_keeps_chroma_that_already_fits() {
        let color = Oklcha::from(oklch_in_srgb_gamut(0.6, 0.05, 120.0));
        assert_close(color.chroma, 0.05);
        assert_close(color.hue, 120.0);
        assert_close(color.lightness, 0.6);
    }

    #[test]
    fn oklch_in_srgb_gamut_wraps_the_hue() {
        let reference = Oklcha::from(oklch_in_srgb_gamut(0.7, 0.1, 10.0));
        for hue in [370.0, -350.0, 730.0] {
            let wrapped = Oklcha::from(oklch_in_srgb_gamut(0.7, 0.1, hue));
            assert_close(wrapped.hue, reference.hue);
        }
    }

    #[test]
    fn oklch_in_srgb_gamut_clamps_lightness_and_chroma() {
        let bright = Oklcha::from(oklch_in_srgb_gamut(5.0, 0.1, 30.0));
        assert_close(bright.lightness, 1.0);
        let dark = Oklcha::from(oklch_in_srgb_gamut(-1.0, f32::NAN, 30.0));
        assert_close(dark.lightness, 0.0);
        assert_close(dark.chroma, 0.0);
    }

    #[test]
    fn a_gradient_from_transparent_keeps_the_opaque_color() {
        let gradient = OklabGradient::new([(0.0, Color::NONE), (1.0, Color::WHITE)]);
        let middle = Oklaba::from(gradient.sample(0.5));
        let white = Oklaba::from(Color::WHITE);
        assert_close(middle.lightness, white.lightness);
        assert_close(middle.alpha, 0.5);
        let mixed = Oklaba::from(Color::NONE.mix_perceptual(&Color::WHITE, 0.25));
        assert_close(mixed.lightness, white.lightness);
        assert_close(mixed.alpha, 0.25);
    }

    #[test]
    fn an_empty_gradient_samples_as_transparent_black() {
        let gradient = OklabGradient::new([]);
        assert_eq!(
            gradient.sample(0.5),
            Color::Oklaba(Oklaba::new(0.0, 0.0, 0.0, 0.0))
        );
    }

    #[test]
    fn a_single_stop_samples_as_that_color() {
        let gradient = OklabGradient::new([(0.4, blue())]);
        for position in [0.0, 0.4, 1.0] {
            assert_same_oklab(gradient.sample(position), blue());
        }
    }

    #[test]
    fn sampling_always_returns_an_oklab_color() {
        let gradient = OklabGradient::new([(0.0, blue()), (1.0, yellow())]);
        for position in [-1.0, 0.0, 0.5, 1.0, 2.0] {
            assert!(matches!(gradient.sample(position), Color::Oklaba(_)));
        }
    }

    #[test]
    fn unsorted_stops_are_sorted_and_ends_are_clamped() {
        let gradient = OklabGradient::new([(1.0, yellow()), (0.0, blue())]);
        assert_same_oklab(gradient.sample(-1.0), blue());
        assert_same_oklab(gradient.sample(2.0), yellow());
        assert_same_oklab(gradient.sample(f32::NAN), blue());
        assert_eq!(gradient.sample(0.5), blue().mix_perceptual(&yellow(), 0.5));
    }

    #[test]
    fn stop_positions_outside_the_range_are_clamped_and_nan_stops_dropped() {
        let gradient =
            OklabGradient::new([(f32::NAN, Color::BLACK), (-3.0, blue()), (9.0, yellow())]);
        assert_same_oklab(gradient.sample(0.0), blue());
        assert_same_oklab(gradient.sample(1.0), yellow());
        let only_nan = OklabGradient::new([(f32::NAN, blue())]);
        assert_eq!(
            only_nan.sample(0.5),
            Color::Oklaba(Oklaba::new(0.0, 0.0, 0.0, 0.0))
        );
    }

    #[test]
    fn uneven_stops_blend_between_their_neighbors() {
        let gradient = OklabGradient::new([(0.0, blue()), (0.25, yellow()), (1.0, Color::BLACK)]);
        assert_same_oklab(gradient.sample(0.25), yellow());
        assert_same_oklab(
            gradient.sample(0.625),
            yellow().mix_perceptual(&Color::BLACK, 0.5),
        );
    }

    #[test]
    fn evenly_spaced_spaces_the_colors() {
        let gradient = OklabGradient::evenly_spaced([blue(), yellow(), Color::BLACK]);
        assert_same_oklab(gradient.sample(0.5), yellow());
        assert_same_oklab(OklabGradient::evenly_spaced([blue()]).sample(0.9), blue());
    }

    #[test]
    fn hue_palette_has_the_count_and_even_spacing() {
        let palette = ColorPalette::hues(6, 0.7, 0.1);
        assert_eq!(palette.colors().len(), 6);
        for (index, color) in palette.colors().iter().enumerate() {
            assert_close(Oklcha::from(*color).hue, 60.0 * index as f32);
        }
        assert!(ColorPalette::hues(0, 0.7, 0.1).colors().is_empty());
    }

    #[test]
    fn palette_from_gradient_includes_both_ends() {
        let gradient = OklabGradient::evenly_spaced([blue(), yellow()]);
        let palette = ColorPalette::from_gradient(&gradient, 5);
        assert_eq!(palette.colors().len(), 5);
        assert_same_oklab(palette.colors()[0], blue());
        assert_same_oklab(palette.colors()[4], yellow());
        let single = ColorPalette::from_gradient(&gradient, 1);
        assert_eq!(single.colors().len(), 1);
        assert_same_oklab(single.colors()[0], blue());
        assert!(
            ColorPalette::from_gradient(&gradient, 0)
                .colors()
                .is_empty()
        );
    }

    #[test]
    fn nearest_picks_the_closest_color_in_oklab() {
        let red = Color::srgb(1.0, 0.0, 0.0);
        let palette = ColorPalette::new([Color::BLACK, Color::WHITE, red]);
        assert_eq!(
            palette.nearest(Color::srgb(0.1, 0.1, 0.1)),
            Some(Color::BLACK)
        );
        assert_eq!(
            palette.nearest(Color::srgb(0.9, 0.9, 0.95)),
            Some(Color::WHITE)
        );
        assert_eq!(palette.nearest(Color::srgb(0.8, 0.2, 0.1)), Some(red));
    }

    #[test]
    fn nearest_of_an_empty_palette_is_none() {
        assert_eq!(ColorPalette::new([]).nearest(blue()), None);
    }

    fn painted(width: u32, height: u32) -> GridCanvas {
        GridCanvas::new(width, height, Cell::new('x', Color::WHITE, Color::BLACK))
    }

    fn colors_of(canvas: &GridCanvas, x: u32, y: u32) -> (Color, Color) {
        let cell = canvas
            .get(IVec2::new(x.cast_signed(), y.cast_signed()))
            .copied()
            .unwrap_or_default();
        (cell.foreground(), cell.background())
    }

    #[test]
    fn paint_gradient_samples_each_cell_center() {
        let gradient = OklabGradient::evenly_spaced([blue(), yellow()]);
        let mut canvas = painted(4, 1);
        canvas.paint_gradient(
            CellRectangle::new(0, 0, 4, 1),
            &gradient,
            GradientDirection::LeftToRight,
            CellColorPart::Background,
        );
        assert_eq!(colors_of(&canvas, 0, 0).1, gradient.sample(0.125));
        assert_eq!(colors_of(&canvas, 3, 0).1, gradient.sample(0.875));
        assert_eq!(canvas.get(IVec2::ZERO).map(|cell| cell.glyph()), Some('x'));
    }

    #[test]
    fn paint_gradient_directions_run_opposite_ways() {
        let gradient = OklabGradient::evenly_spaced([blue(), yellow()]);
        let rectangle = CellRectangle::new(0, 0, 3, 3);
        let mut left_to_right = painted(3, 3);
        left_to_right.paint_gradient(
            rectangle,
            &gradient,
            GradientDirection::LeftToRight,
            CellColorPart::Background,
        );
        let mut right_to_left = painted(3, 3);
        right_to_left.paint_gradient(
            rectangle,
            &gradient,
            GradientDirection::RightToLeft,
            CellColorPart::Background,
        );
        let mut top_to_bottom = painted(3, 3);
        top_to_bottom.paint_gradient(
            rectangle,
            &gradient,
            GradientDirection::TopToBottom,
            CellColorPart::Background,
        );
        let mut bottom_to_top = painted(3, 3);
        bottom_to_top.paint_gradient(
            rectangle,
            &gradient,
            GradientDirection::BottomToTop,
            CellColorPart::Background,
        );
        assert_eq!(
            colors_of(&left_to_right, 0, 1),
            colors_of(&right_to_left, 2, 1)
        );
        assert_eq!(
            colors_of(&top_to_bottom, 1, 0),
            colors_of(&bottom_to_top, 1, 2)
        );
        assert_eq!(
            colors_of(&left_to_right, 0, 0),
            colors_of(&top_to_bottom, 0, 0)
        );
        assert_ne!(
            colors_of(&left_to_right, 0, 0),
            colors_of(&left_to_right, 2, 0)
        );
    }

    #[test]
    fn paint_gradient_changes_only_the_chosen_part() {
        let gradient = OklabGradient::evenly_spaced([blue(), yellow()]);
        let rectangle = CellRectangle::new(0, 0, 2, 1);
        let mut foreground = painted(2, 1);
        foreground.paint_gradient(
            rectangle,
            &gradient,
            GradientDirection::LeftToRight,
            CellColorPart::Foreground,
        );
        assert_ne!(colors_of(&foreground, 0, 0).0, Color::WHITE);
        assert_eq!(colors_of(&foreground, 0, 0).1, Color::BLACK);
        let mut background = painted(2, 1);
        background.paint_gradient(
            rectangle,
            &gradient,
            GradientDirection::LeftToRight,
            CellColorPart::Background,
        );
        assert_eq!(colors_of(&background, 0, 0).0, Color::WHITE);
        assert_ne!(colors_of(&background, 0, 0).1, Color::BLACK);
        let mut both = painted(2, 1);
        both.paint_gradient(
            rectangle,
            &gradient,
            GradientDirection::LeftToRight,
            CellColorPart::ForegroundAndBackground,
        );
        let (both_foreground, both_background) = colors_of(&both, 1, 0);
        assert_eq!(both_foreground, colors_of(&foreground, 1, 0).0);
        assert_eq!(both_background, colors_of(&background, 1, 0).1);
    }

    #[test]
    fn paint_gradient_clipped_at_the_edges_matches_unclipped() {
        let gradient = OklabGradient::evenly_spaced([blue(), yellow(), Color::BLACK]);
        let mut wide = painted(12, 6);
        wide.paint_gradient(
            CellRectangle::new(0, 0, 12, 6),
            &gradient,
            GradientDirection::LeftToRight,
            CellColorPart::ForegroundAndBackground,
        );
        let mut clipped = painted(6, 3);
        clipped.paint_gradient(
            CellRectangle::new(-3, -2, 12, 6),
            &gradient,
            GradientDirection::LeftToRight,
            CellColorPart::ForegroundAndBackground,
        );
        for y in 0..3 {
            for x in 0..6 {
                assert_eq!(colors_of(&clipped, x, y), colors_of(&wide, x + 3, y + 2));
            }
        }
        let mut outside = painted(3, 3);
        outside.paint_gradient(
            CellRectangle::new(10, 10, 5, 5),
            &gradient,
            GradientDirection::TopToBottom,
            CellColorPart::ForegroundAndBackground,
        );
        outside.paint_gradient(
            CellRectangle::new(0, 0, 0, 3),
            &gradient,
            GradientDirection::TopToBottom,
            CellColorPart::ForegroundAndBackground,
        );
        assert_eq!(colors_of(&outside, 1, 1), (Color::WHITE, Color::BLACK));
    }
}
