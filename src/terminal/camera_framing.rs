//! Camera framing for a finite map: centering on a target, keeping the map edges out of view,
//! zooming about a point, and snapping to whole screen pixels.
//!
//! Everything here is pure arithmetic in map pixels, with x to the right and y DOWN. A camera
//! position means the map pixel shown at the view's TOP-LEFT corner, the same meaning as the
//! camera position of `MapViewWriterItem::follow_camera` in [`map_view`](super::map_view).
//!
//! The view covers `view_pixels / zoom` map pixels. In this project's demo, zoom means the zoom of
//! a [`LayerPlacement`](super::LayerPlacement) on the map layers, so text layers on top keep their
//! size. The math does not care which kind of zoom it is: it only needs the size of the view in
//! map pixels, which is the view size divided by the zoom.
//!
//! Bad input never panics and never returns NaN or infinity. A zoom that is not finite or is 0 or
//! less counts as 1. A target or position part that is not finite is replaced by the centered
//! value on that axis (the map's center for a target). Sizes that are negative or not finite count
//! as 0.

use bevy::prelude::*;

/// The zoom used when the given zoom is not finite or is 0 or less.
const FALLBACK_ZOOM: f32 = 1.0;

/// Where a map that is smaller than the view sits on one axis.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MapAlignment {
    /// The map touches the view's left or top edge.
    Start,
    /// The map is centered in the view.
    #[default]
    Center,
    /// The map touches the view's right or bottom edge.
    End,
}

/// The sizes and alignments that turn a target into a camera position.
///
/// All sizes are map pixels. The fields are private so the sizes stay clean (finite and not
/// negative); read them with the getters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MapFraming {
    map_pixels: Vec2,
    view_pixels: Vec2,
    horizontal: MapAlignment,
    vertical: MapAlignment,
}

impl MapFraming {
    /// A framing for a map of `map_pixels` seen through a view of `view_pixels` (both width and
    /// height, in screen pixels at zoom 1), centered on both axes. A size that is negative or not
    /// finite counts as 0.
    pub fn new(map_pixels: Vec2, view_pixels: Vec2) -> Self {
        Self {
            map_pixels: clean_size(map_pixels),
            view_pixels: clean_size(view_pixels),
            horizontal: MapAlignment::Center,
            vertical: MapAlignment::Center,
        }
    }

    /// This framing with the alignment of a too-small map set for each axis.
    pub const fn with_alignment(self, horizontal: MapAlignment, vertical: MapAlignment) -> Self {
        Self {
            horizontal,
            vertical,
            ..self
        }
    }

    /// The map size in map pixels.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub const fn map_pixels(&self) -> Vec2 {
        self.map_pixels
    }

    /// The view size in screen pixels at zoom 1.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub const fn view_pixels(&self) -> Vec2 {
        self.view_pixels
    }

    /// How a map narrower than the view sits horizontally.
    pub const fn horizontal_alignment(&self) -> MapAlignment {
        self.horizontal
    }

    /// How a map shorter than the view sits vertically.
    pub const fn vertical_alignment(&self) -> MapAlignment {
        self.vertical
    }

    /// The camera position (the map pixel at the view's top-left corner, y down) that centers
    /// `target` in the view at `zoom`, then keeps the map edges out of view or aligns a map that
    /// is smaller than the view. A `target` part that is not finite becomes the map's center on
    /// that axis.
    pub fn frame_target(&self, target: Vec2, zoom: f32) -> Vec2 {
        let visible = self.visible_span(zoom);
        let target = Vec2::new(
            finite_or(target.x, self.map_pixels.x / 2.0),
            finite_or(target.y, self.map_pixels.y / 2.0),
        );
        self.clamp_position(target - visible / 2.0, zoom)
    }

    /// The same clamping and alignment as [`frame_target`](Self::frame_target), for a camera
    /// position chosen by hand. A `position` part that is not finite becomes the centered value on
    /// that axis.
    pub fn clamp_position(&self, position: Vec2, zoom: f32) -> Vec2 {
        let visible = self.visible_span(zoom);
        Vec2::new(
            clamp_axis(position.x, self.map_pixels.x, visible.x, self.horizontal),
            clamp_axis(position.y, self.map_pixels.y, visible.y, self.vertical),
        )
    }

    /// The camera position after the zoom changes from `old_zoom` to `new_zoom`, keeping the map
    /// point under `focus` at the same view pixel, then clamped at the new zoom.
    ///
    /// `position` is the camera position before the change. `focus` is a point in view pixels from
    /// the view's top-left corner, y down; a part that is not finite becomes the view's center.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub fn zoom_about(&self, position: Vec2, old_zoom: f32, new_zoom: f32, focus: Vec2) -> Vec2 {
        let old_zoom = sanitized_zoom(old_zoom);
        let new_zoom = sanitized_zoom(new_zoom);
        let focus = Vec2::new(
            finite_or(focus.x, self.view_pixels.x / 2.0),
            finite_or(focus.y, self.view_pixels.y / 2.0),
        );
        let centered = (self.map_pixels - self.visible_span(old_zoom)) / 2.0;
        let position = Vec2::new(
            finite_or(position.x, centered.x),
            finite_or(position.y, centered.y),
        );
        let map_point = position + focus / old_zoom;
        self.clamp_position(map_point - focus / new_zoom, new_zoom)
    }

    /// How many map pixels the view covers at `zoom`.
    fn visible_span(&self, zoom: f32) -> Vec2 {
        // A tiny zoom can overflow the division; the cap keeps later arithmetic finite.
        (self.view_pixels / sanitized_zoom(zoom)).min(Vec2::splat(f32::MAX))
    }
}

/// Rounds `position` so it lands on whole SCREEN pixels at `zoom`: `round(position * zoom) /
/// zoom`, per axis. A zoom that is not finite or is 0 or less counts as 1, and a `position` part
/// that is not finite becomes 0.
pub fn snap_to_pixels(position: Vec2, zoom: f32) -> Vec2 {
    let zoom = sanitized_zoom(zoom);
    let position = Vec2::new(finite_or(position.x, 0.0), finite_or(position.y, 0.0));
    let snapped = (position * zoom).round() / zoom;
    if snapped.is_finite() {
        snapped
    } else {
        position
    }
}

fn sanitized_zoom(zoom: f32) -> f32 {
    if zoom.is_finite() && zoom > 0.0 {
        zoom
    } else {
        FALLBACK_ZOOM
    }
}

fn finite_or(value: f32, fallback: f32) -> f32 {
    if value.is_finite() { value } else { fallback }
}

fn clean_size(size: Vec2) -> Vec2 {
    let clean = |length: f32| {
        if length.is_finite() && length > 0.0 {
            length
        } else {
            0.0
        }
    };
    Vec2::new(clean(size.x), clean(size.y))
}

/// One axis of the framing: clamps `position` into `0..=map - visible` when the map is at least as
/// large as the visible span, else places the map by `alignment`.
fn clamp_axis(position: f32, map: f32, visible: f32, alignment: MapAlignment) -> f32 {
    if map >= visible {
        finite_or(position, (map - visible) / 2.0).clamp(0.0, map - visible)
    } else {
        match alignment {
            MapAlignment::Start => 0.0,
            MapAlignment::Center => (map - visible) / 2.0,
            MapAlignment::End => map - visible,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn framing() -> MapFraming {
        MapFraming::new(Vec2::new(1000.0, 800.0), Vec2::new(200.0, 100.0))
    }

    fn assert_close(actual: Vec2, expected: Vec2) {
        assert!(
            (actual - expected).length() < 1e-4,
            "{actual} is not close to {expected}"
        );
    }

    #[test]
    fn a_target_in_the_middle_of_a_big_map_is_centered() {
        assert_eq!(
            framing().frame_target(Vec2::new(500.0, 400.0), 1.0),
            Vec2::new(400.0, 350.0)
        );
        assert_eq!(
            framing().frame_target(Vec2::new(500.0, 400.0), 2.0),
            Vec2::new(450.0, 375.0)
        );
    }

    #[test]
    fn the_camera_stops_at_each_of_the_four_map_edges() {
        let framing = framing();
        assert_eq!(framing.frame_target(Vec2::new(0.0, 400.0), 1.0).x, 0.0);
        assert_eq!(framing.frame_target(Vec2::new(1000.0, 400.0), 1.0).x, 800.0);
        assert_eq!(framing.frame_target(Vec2::new(500.0, 0.0), 1.0).y, 0.0);
        assert_eq!(framing.frame_target(Vec2::new(500.0, 800.0), 1.0).y, 700.0);
        assert_eq!(
            framing.frame_target(Vec2::new(-50.0, 9000.0), 1.0),
            Vec2::new(0.0, 700.0)
        );
    }

    #[test]
    fn a_map_smaller_than_the_view_follows_the_alignment_on_each_axis() {
        let small = MapFraming::new(Vec2::new(100.0, 50.0), Vec2::new(200.0, 100.0));
        let target = Vec2::new(50.0, 25.0);
        assert_eq!(small.frame_target(target, 1.0), Vec2::new(-50.0, -25.0));
        let start = small.with_alignment(MapAlignment::Start, MapAlignment::Start);
        assert_eq!(start.frame_target(target, 1.0), Vec2::ZERO);
        let end = small.with_alignment(MapAlignment::End, MapAlignment::End);
        assert_eq!(end.frame_target(target, 1.0), Vec2::new(-100.0, -50.0));
        let mixed = small.with_alignment(MapAlignment::Start, MapAlignment::End);
        assert_eq!(mixed.frame_target(target, 1.0), Vec2::new(0.0, -50.0));
    }

    #[test]
    fn each_axis_is_framed_on_its_own() {
        let wide = MapFraming::new(Vec2::new(1000.0, 50.0), Vec2::new(200.0, 100.0))
            .with_alignment(MapAlignment::Start, MapAlignment::End);
        assert_eq!(
            wide.frame_target(Vec2::new(500.0, 25.0), 1.0),
            Vec2::new(400.0, -50.0)
        );
        assert_eq!(wide.horizontal_alignment(), MapAlignment::Start);
        assert_eq!(wide.vertical_alignment(), MapAlignment::End);
    }

    #[test]
    fn clamp_position_uses_the_same_rules_for_a_hand_chosen_position() {
        let framing = framing();
        assert_eq!(
            framing.clamp_position(Vec2::new(-30.0, 5000.0), 1.0),
            Vec2::new(0.0, 700.0)
        );
        assert_eq!(
            framing.clamp_position(Vec2::new(10.0, 20.0), 1.0),
            Vec2::new(10.0, 20.0)
        );
        assert_eq!(framing.map_pixels(), Vec2::new(1000.0, 800.0));
        assert_eq!(framing.view_pixels(), Vec2::new(200.0, 100.0));
    }

    #[test]
    fn zooming_keeps_the_map_point_under_the_focus_fixed() {
        let framing = framing();
        let position = Vec2::new(300.0, 300.0);
        let focus = Vec2::new(50.0, 25.0);
        let before = position + focus / 1.0;
        let zoomed = framing.zoom_about(position, 1.0, 2.0, focus);
        assert_close(zoomed + focus / 2.0, before);
        let back = framing.zoom_about(zoomed, 2.0, 1.0, focus);
        assert_close(back, position);
    }

    #[test]
    fn zooming_near_an_edge_clamps_the_result() {
        let zoomed = framing().zoom_about(Vec2::ZERO, 2.0, 1.0, Vec2::new(200.0, 100.0));
        assert_eq!(zoomed, Vec2::ZERO);
    }

    #[test]
    fn snapping_lands_on_whole_screen_pixels() {
        assert_eq!(
            snap_to_pixels(Vec2::new(1.4, 2.6), 1.0),
            Vec2::new(1.0, 3.0)
        );
        assert_eq!(
            snap_to_pixels(Vec2::new(1.3, 2.2), 2.0),
            Vec2::new(1.5, 2.0)
        );
        assert_close(
            snap_to_pixels(Vec2::new(1.0, 0.5), 3.0),
            Vec2::new(1.0, 2.0 / 3.0),
        );
    }

    #[test]
    fn a_bad_zoom_counts_as_one() {
        let framing = framing();
        let target = Vec2::new(300.0, 200.0);
        let expected = framing.frame_target(target, 1.0);
        for zoom in [0.0, -2.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(framing.frame_target(target, zoom), expected);
            assert_eq!(
                snap_to_pixels(Vec2::new(1.4, 2.6), zoom),
                Vec2::new(1.0, 3.0)
            );
        }
        assert!(framing.frame_target(target, 1e-38).is_finite());
        assert!(
            framing
                .zoom_about(target, f32::NAN, 0.0, Vec2::ZERO)
                .is_finite()
        );
    }

    #[test]
    fn a_target_that_is_not_finite_frames_the_map_center() {
        let framing = framing();
        let center = framing.frame_target(Vec2::new(500.0, 400.0), 1.0);
        assert_eq!(framing.frame_target(Vec2::NAN, 1.0), center);
        assert_eq!(framing.frame_target(Vec2::INFINITY, 1.0), center);
        assert!(framing.clamp_position(Vec2::NAN, 1.0).is_finite());
        assert!(snap_to_pixels(Vec2::NAN, 2.0).is_finite());
    }

    #[test]
    fn zero_sizes_do_not_panic() {
        let empty = MapFraming::new(Vec2::ZERO, Vec2::ZERO);
        assert_eq!(empty.frame_target(Vec2::new(5.0, 5.0), 2.0), Vec2::ZERO);
        let no_map = MapFraming::new(Vec2::ZERO, Vec2::new(100.0, 100.0));
        assert_eq!(no_map.frame_target(Vec2::ZERO, 1.0), Vec2::splat(-50.0));
        let no_view = MapFraming::new(Vec2::new(100.0, 100.0), Vec2::ZERO);
        assert_eq!(
            no_view.frame_target(Vec2::new(30.0, 40.0), 1.0),
            Vec2::new(30.0, 40.0)
        );
        let bad = MapFraming::new(Vec2::new(-5.0, f32::NAN), Vec2::NEG_INFINITY);
        assert_eq!(bad.map_pixels(), Vec2::ZERO);
        assert_eq!(bad.view_pixels(), Vec2::ZERO);
    }
}
