//! Layer placement: offset, parallax, zoom, and rotation of one grid layer.
//!
//! A [`LayerPlacement`] on a layer makes a system write the layer's own `Transform`, so picking
//! and the drive tools (which read the `GlobalTransform`) follow it. The math lives in
//! `placement_transform`, a pure function.

use bevy::{
    ecs::{entity::EntityHashSet, reflect::ReflectComponent},
    prelude::*,
    transform::TransformSystems,
};
use bevy_save_state::SaveStateAppExt;

use super::stack::place_stack_layers;

/// Turns layer points (origin at the layer's top-left corner, y down) into the y-up space of
/// the transform, and back. It is its own inverse.
const fn flip_vertical(point: Vec2) -> Vec2 {
    Vec2::new(point.x, -point.y)
}

/// `value`, or `fallback` when a part of it is not finite.
fn finite_or(value: Vec2, fallback: Vec2) -> Vec2 {
    if value.is_finite() { value } else { fallback }
}

/// Where, how turned, and how big a grid layer is drawn.
///
/// All points are layer pixels: the origin is the layer's top-left corner, x grows right and y
/// grows down. A layer without this component keeps the `Transform` that its stack gives it. With
/// it, the layer's `Transform` is written every frame from these values, except the z that the
/// stack chose.
///
/// The drawn picture is the layer turned by the rotation and scaled by the zoom around the pivot,
/// then moved by the offset. The pivot is a point of the picture, so the picture point at the
/// pivot lands at `pivot + offset`. The offset does not move with a [`LayerOffset`](super::LayerOffset),
/// which scrolls only the drawn cells inside the layer.
///
/// Parallax makes a layer follow the camera by a share: a factor of 1 moves with the world (no
/// parallax, the default), 0 stays fixed on screen, and a value between makes the layer move
/// slower than the world, like something far away. The shift is the camera's `Transform`
/// translation (x and y) times `1 - factor`, in world units, and assumes the layer's parent has no
/// rotation or scale. The camera is the `Camera2d` with the stored `Name`; with no name, or when
/// no camera or several cameras have it, the layer gets no parallax (and the system warns once).
///
/// Non-finite values count as identity for that part: offset and pivot as zero, rotation as zero,
/// zoom (also a zoom of exactly 0) as 1, and a parallax factor as 1.
///
/// Removing the component leaves the last rotation and scale on the layer. A layer in a
/// [`GridStack`](super::GridStack) gets its x and y back from the stack the next time the
/// stack's children change, so reset the layer's `Transform` yourself when removing it.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default)]
pub struct LayerPlacement {
    offset: Vec2,
    pivot: Vec2,
    rotation: f32,
    zoom: f32,
    whole_number_zoom: bool,
    parallax_factor: Vec2,
    parallax_camera: Option<String>,
}

impl Default for LayerPlacement {
    fn default() -> Self {
        Self::new()
    }
}

impl LayerPlacement {
    /// The identity placement: no offset, rotation, zoom, or parallax.
    pub const fn new() -> Self {
        Self {
            offset: Vec2::ZERO,
            pivot: Vec2::ZERO,
            rotation: 0.0,
            zoom: 1.0,
            whole_number_zoom: false,
            parallax_factor: Vec2::ONE,
            parallax_camera: None,
        }
    }

    /// This placement with the offset set to `offset` pixels, x right and y down.
    pub const fn with_offset(mut self, offset: Vec2) -> Self {
        self.offset = offset;
        self
    }

    /// This placement with the offset set to `cells` cells of `cell_size` pixels.
    pub fn with_offset_in_cells(mut self, cells: Vec2, cell_size: UVec2) -> Self {
        self.set_offset_in_cells(cells, cell_size);
        self
    }

    /// This placement with the pivot set to `pivot` layer pixels. This does not keep the picture
    /// in place; see [`move_pivot`](Self::move_pivot) for that.
    pub const fn with_pivot(mut self, pivot: Vec2) -> Self {
        self.pivot = pivot;
        self
    }

    /// This placement with the rotation set to `radians`, counterclockwise as seen on screen.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub const fn with_rotation(mut self, radians: f32) -> Self {
        self.rotation = radians;
        self
    }

    /// This placement with the zoom set to `zoom`, where 1 is the normal size.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub const fn with_zoom(mut self, zoom: f32) -> Self {
        self.zoom = zoom;
        self
    }

    /// This placement with whole-number zoom switched on or off.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub const fn with_whole_number_zoom(mut self, whole_number_zoom: bool) -> Self {
        self.whole_number_zoom = whole_number_zoom;
        self
    }

    /// This placement following the camera named `camera_name` by `factor` (see the type docs).
    pub fn with_parallax(mut self, factor: Vec2, camera_name: impl Into<String>) -> Self {
        self.parallax_factor = factor;
        self.parallax_camera = Some(camera_name.into());
        self
    }

    /// The offset in pixels, x right and y down.
    pub const fn offset(&self) -> Vec2 {
        self.offset
    }

    /// Replaces the offset with `offset` pixels, x right and y down.
    pub const fn set_offset(&mut self, offset: Vec2) {
        self.offset = offset;
    }

    /// Replaces the offset with `cells` cells of `cell_size` pixels.
    pub fn set_offset_in_cells(&mut self, cells: Vec2, cell_size: UVec2) {
        self.offset = cells * cell_size.as_vec2();
    }

    /// The pivot in layer pixels, y down.
    pub const fn pivot(&self) -> Vec2 {
        self.pivot
    }

    /// Replaces the pivot with `pivot` layer pixels. The picture jumps unless rotation is 0 and
    /// zoom is 1; use [`move_pivot`](Self::move_pivot) to keep it in place.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub const fn set_pivot(&mut self, pivot: Vec2) {
        self.pivot = pivot;
    }

    /// The rotation in radians, counterclockwise as seen on screen.
    pub const fn rotation(&self) -> f32 {
        self.rotation
    }

    /// Replaces the rotation with `radians`, counterclockwise as seen on screen.
    pub const fn set_rotation(&mut self, radians: f32) {
        self.rotation = radians;
    }

    /// The zoom as set, where 1 is the normal size.
    pub const fn zoom(&self) -> f32 {
        self.zoom
    }

    /// Replaces the zoom with `zoom`.
    pub const fn set_zoom(&mut self, zoom: f32) {
        self.zoom = zoom;
    }

    /// Whether the drawn zoom rounds to a whole number.
    pub const fn whole_number_zoom(&self) -> bool {
        self.whole_number_zoom
    }

    /// Switches whole-number zoom on or off.
    pub const fn set_whole_number_zoom(&mut self, whole_number_zoom: bool) {
        self.whole_number_zoom = whole_number_zoom;
    }

    /// The parallax factor: 1 moves with the world, 0 stays fixed on screen.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub const fn parallax_factor(&self) -> Vec2 {
        self.parallax_factor
    }

    /// The `Name` of the camera the parallax follows, or `None` for no parallax.
    pub fn parallax_camera(&self) -> Option<&str> {
        self.parallax_camera.as_deref()
    }

    /// Replaces the parallax factor and camera name; `None` switches parallax off.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub fn set_parallax(&mut self, factor: Vec2, camera_name: Option<String>) {
        self.parallax_factor = factor;
        self.parallax_camera = camera_name;
    }

    /// The zoom the layer is drawn at: the zoom, or its nearest whole number of at least 1 when
    /// whole-number zoom is on. A non-finite or zero zoom draws as 1.
    pub fn drawn_zoom(&self) -> f32 {
        let zoom = if self.zoom.is_finite() && self.zoom != 0.0 {
            self.zoom
        } else {
            1.0
        };
        if self.whole_number_zoom {
            zoom.round().max(1.0)
        } else {
            zoom
        }
    }

    /// Moves the pivot to `new_pivot` layer pixels without moving anything drawn, by changing the
    /// offset to make up for the current rotation and drawn zoom. A non-finite pivot counts as
    /// zero.
    pub fn move_pivot(&mut self, new_pivot: Vec2) {
        let new_pivot = finite_or(new_pivot, Vec2::ZERO);
        let pivot_step = flip_vertical(new_pivot - self.effective_pivot());
        let turned_step = self.effective_turn().rotate(pivot_step) * self.drawn_zoom();
        let offset = flip_vertical(self.effective_offset()) + (turned_step - pivot_step);
        self.offset = flip_vertical(offset);
        self.pivot = new_pivot;
    }

    fn effective_offset(&self) -> Vec2 {
        finite_or(self.offset, Vec2::ZERO)
    }

    fn effective_pivot(&self) -> Vec2 {
        finite_or(self.pivot, Vec2::ZERO)
    }

    /// The rotation as a unit vector (cosine, sine), the identity when it is not finite.
    fn effective_turn(&self) -> Vec2 {
        if self.rotation.is_finite() {
            Vec2::from_angle(self.rotation)
        } else {
            Vec2::X
        }
    }

    fn effective_parallax_factor(&self) -> Vec2 {
        finite_or(self.parallax_factor, Vec2::ONE)
    }
}

/// The parts of a layer's `Transform` that a [`LayerPlacement`] decides.
#[derive(Clone, Copy, Debug, PartialEq)]
struct PlacementTransform {
    /// World x and y of the layer's top-left corner, relative to its parent.
    translation: Vec2,
    /// Rotation around z in radians, counterclockwise as seen on screen.
    rotation: f32,
    /// Scale on x and y.
    scale: f32,
}

/// The transform parts for `placement`, with the camera's x and y translation when the layer has a
/// parallax camera and it was found. Without a camera there is no parallax shift.
///
/// A layer point `p` (y down) lands at `translation + R * scale * (p.x, -p.y)`, where `R` turns
/// by the rotation. The translation keeps the pivot's point at `pivot + offset`.
fn placement_transform(
    placement: &LayerPlacement,
    camera_translation: Option<Vec2>,
) -> PlacementTransform {
    let pivot = flip_vertical(placement.effective_pivot());
    let offset = flip_vertical(placement.effective_offset());
    let scale = placement.drawn_zoom();
    let turned_pivot = placement.effective_turn().rotate(pivot) * scale;
    let parallax_shift = camera_translation
        .filter(|camera| camera.is_finite())
        .map_or(Vec2::ZERO, |camera| {
            camera * (Vec2::ONE - placement.effective_parallax_factor())
        });
    PlacementTransform {
        translation: pivot + offset - turned_pivot + parallax_shift,
        rotation: if placement.rotation.is_finite() {
            placement.rotation
        } else {
            0.0
        },
        scale,
    }
}

/// The 2D cameras a parallax camera name is looked up in. `Without<LayerPlacement>` keeps the
/// camera's `Transform` apart from the layer transforms that [`apply_layer_placements`] writes.
type ParallaxCameraFilter = (With<Camera2d>, Without<LayerPlacement>);

/// Writes the `Transform` of every layer with a [`LayerPlacement`], only when it changed.
fn apply_layer_placements(
    mut layers: Query<(Entity, &LayerPlacement, &mut Transform)>,
    cameras: Query<(&Name, &Transform), ParallaxCameraFilter>,
    mut layers_warned: Local<EntityHashSet>,
) {
    layers_warned.retain(|&layer| layers.contains(layer));
    for (layer, placement, mut transform) in &mut layers {
        let camera_translation = match placement.parallax_camera() {
            None => {
                layers_warned.remove(&layer);
                None
            }
            Some(camera_name) => {
                let mut matching = cameras
                    .iter()
                    .filter(|(name, _)| name.as_str() == camera_name);
                let first = matching.next();
                let second = matching.next();
                match (first, second) {
                    (Some((_, camera)), None) => {
                        layers_warned.remove(&layer);
                        Some(camera.translation.truncate())
                    }
                    _ => {
                        if layers_warned.insert(layer) {
                            let problem = if first.is_none() { "no" } else { "several" };
                            warn!(
                                "Layer {layer} follows camera \"{camera_name}\", but {problem} \
                                 Camera2d has that name; the layer gets no parallax"
                            );
                        }
                        None
                    }
                }
            }
        };
        let parts = placement_transform(placement, camera_translation);
        let translation = parts.translation.extend(transform.translation.z);
        let rotation = Quat::from_rotation_z(parts.rotation);
        let scale = Vec3::new(parts.scale, parts.scale, 1.0);
        if transform.translation != translation
            || transform.rotation != rotation
            || transform.scale != scale
        {
            transform.translation = translation;
            transform.rotation = rotation;
            transform.scale = scale;
        }
    }
}

/// Saves [`LayerPlacement`] with savestates and registers the system that applies it. It runs
/// after `place_stack_layers`, which leaves the x and y of placed layers alone.
pub(super) fn add_layer_placement_systems(app: &mut App) {
    app.register_saved_component::<LayerPlacement>()
        .add_systems(
            PostUpdate,
            apply_layer_placements
                .after(place_stack_layers)
                .before(TransformSystems::Propagate),
        );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn world_point(parts: PlacementTransform, layer_point: Vec2) -> Vec2 {
        parts.translation
            + Vec2::from_angle(parts.rotation).rotate(flip_vertical(layer_point) * parts.scale)
    }

    fn assert_near(actual: Vec2, expected: Vec2) {
        assert!(
            (actual - expected).length() < 1e-3,
            "{actual} is not near {expected}"
        );
    }

    fn parts(placement: &LayerPlacement) -> PlacementTransform {
        placement_transform(placement, None)
    }

    #[test]
    fn identity_changes_nothing() {
        let identity = PlacementTransform {
            translation: Vec2::ZERO,
            rotation: 0.0,
            scale: 1.0,
        };
        assert_eq!(parts(&LayerPlacement::default()), identity);
        assert_eq!(
            placement_transform(&LayerPlacement::new(), Some(Vec2::new(50.0, 9.0))),
            identity
        );
    }

    #[test]
    fn offset_moves_right_and_down() {
        let placement = LayerPlacement::new().with_offset(Vec2::new(10.0, 4.0));
        assert_near(
            world_point(parts(&placement), Vec2::ZERO),
            Vec2::new(10.0, -4.0),
        );
    }

    #[test]
    fn offset_in_cells_uses_the_cell_size() {
        let placement =
            LayerPlacement::new().with_offset_in_cells(Vec2::new(2.0, 1.5), UVec2::new(8, 16));
        assert_eq!(placement.offset(), Vec2::new(16.0, 24.0));
        let mut changed = LayerPlacement::new();
        changed.set_offset_in_cells(Vec2::new(-1.0, 3.0), UVec2::new(16, 16));
        assert_eq!(changed.offset(), Vec2::new(-16.0, 48.0));
    }

    #[test]
    fn rotation_keeps_the_pivot_pixel_and_turns_counterclockwise() {
        let pivot = Vec2::new(40.0, 20.0);
        let placement = LayerPlacement::new()
            .with_pivot(pivot)
            .with_rotation(std::f32::consts::FRAC_PI_2);
        let rotated = parts(&placement);
        assert_near(world_point(rotated, pivot), flip_vertical(pivot));
        // A point to the right of the pivot ends up above it on screen.
        assert_near(
            world_point(rotated, pivot + Vec2::new(10.0, 0.0)),
            flip_vertical(pivot) + Vec2::new(0.0, 10.0),
        );
    }

    #[test]
    fn zoom_scales_around_the_pivot() {
        let pivot = Vec2::new(40.0, 20.0);
        let placement = LayerPlacement::new().with_pivot(pivot).with_zoom(2.0);
        let zoomed = parts(&placement);
        assert_near(world_point(zoomed, pivot), flip_vertical(pivot));
        assert_near(
            world_point(zoomed, pivot + Vec2::new(4.0, 0.0)),
            flip_vertical(pivot) + Vec2::new(8.0, 0.0),
        );
    }

    #[test]
    fn whole_number_zoom_rounds_to_the_nearest_whole_number_of_at_least_one() {
        let rounded = |zoom: f32| {
            LayerPlacement::new()
                .with_zoom(zoom)
                .with_whole_number_zoom(true)
                .drawn_zoom()
        };
        assert_eq!(rounded(1.4), 1.0);
        assert_eq!(rounded(1.5), 2.0);
        assert_eq!(rounded(2.6), 3.0);
        assert_eq!(rounded(0.3), 1.0);
        assert_eq!(rounded(-3.0), 1.0);
        assert_eq!(LayerPlacement::new().with_zoom(1.4).drawn_zoom(), 1.4);
        let whole = LayerPlacement::new().with_whole_number_zoom(true);
        assert!(whole.whole_number_zoom());
    }

    #[test]
    fn parallax_shifts_by_the_camera_times_one_minus_the_factor() {
        let camera = Some(Vec2::new(100.0, 40.0));
        let shifted = |factor: f32| {
            let placement = LayerPlacement::new().with_parallax(Vec2::splat(factor), "Camera");
            placement_transform(&placement, camera).translation
        };
        assert_near(shifted(0.0), Vec2::new(100.0, 40.0));
        assert_near(shifted(0.5), Vec2::new(50.0, 20.0));
        assert_near(shifted(1.0), Vec2::ZERO);
        let placement = LayerPlacement::new().with_parallax(Vec2::new(0.0, 1.0), "Camera");
        assert_near(
            placement_transform(&placement, camera).translation,
            Vec2::new(100.0, 0.0),
        );
        assert_near(
            placement_transform(&placement, None).translation,
            Vec2::ZERO,
        );
    }

    #[test]
    fn moving_the_pivot_keeps_a_drawn_point_in_place() {
        let mut placement = LayerPlacement::new()
            .with_offset(Vec2::new(5.0, -3.0))
            .with_pivot(Vec2::new(10.0, 20.0))
            .with_rotation(0.7)
            .with_zoom(1.6);
        let probe = Vec2::new(33.0, 7.0);
        let before = world_point(parts(&placement), probe);
        placement.move_pivot(Vec2::new(-12.0, 45.0));
        assert_eq!(placement.pivot(), Vec2::new(-12.0, 45.0));
        assert_near(world_point(parts(&placement), probe), before);
        placement.set_whole_number_zoom(true);
        let before = world_point(parts(&placement), probe);
        placement.move_pivot(Vec2::new(3.0, 3.0));
        assert_near(world_point(parts(&placement), probe), before);
    }

    #[test]
    fn non_finite_values_count_as_identity() {
        let mut placement = LayerPlacement::new()
            .with_offset(Vec2::new(f32::NAN, 1.0))
            .with_pivot(Vec2::new(1.0, f32::INFINITY))
            .with_rotation(f32::NAN)
            .with_zoom(f32::INFINITY);
        placement.set_parallax(Vec2::new(f32::NAN, 0.0), Some("Camera".to_owned()));
        assert_eq!(placement.parallax_factor().y, 0.0);
        let identity = PlacementTransform {
            translation: Vec2::ZERO,
            rotation: 0.0,
            scale: 1.0,
        };
        assert_eq!(placement_transform(&placement, None), identity);
        // The broken factor part counts as 1, so the whole factor is no parallax.
        assert_eq!(
            placement_transform(&placement, Some(Vec2::new(8.0, 8.0))),
            identity
        );
        assert_eq!(placement_transform(&placement, Some(Vec2::NAN)), identity);
        assert_eq!(LayerPlacement::new().with_zoom(0.0).drawn_zoom(), 1.0);
        placement.move_pivot(Vec2::NAN);
        assert_eq!(placement.pivot(), Vec2::ZERO);
    }

    #[test]
    fn setters_replace_the_values() {
        let mut placement = LayerPlacement::new();
        placement.set_offset(Vec2::new(1.0, 2.0));
        placement.set_pivot(Vec2::new(3.0, 4.0));
        placement.set_rotation(0.5);
        placement.set_zoom(2.0);
        placement.set_parallax(Vec2::splat(0.25), Some("Camera".to_owned()));
        assert_eq!(placement.offset(), Vec2::new(1.0, 2.0));
        assert_eq!(placement.pivot(), Vec2::new(3.0, 4.0));
        assert_eq!(placement.rotation(), 0.5);
        assert_eq!(placement.zoom(), 2.0);
        assert_eq!(placement.parallax_factor(), Vec2::splat(0.25));
        assert_eq!(placement.parallax_camera(), Some("Camera"));
        placement.set_parallax(Vec2::ONE, None);
        assert_eq!(placement.parallax_camera(), None);
    }

    fn test_app() -> App {
        let mut app = App::new();
        app.add_systems(PostUpdate, apply_layer_placements);
        app
    }

    fn spawn_layer(app: &mut App, placement: LayerPlacement) -> Entity {
        app.world_mut()
            .spawn((placement, Transform::from_xyz(0.0, 0.0, 0.25)))
            .id()
    }

    fn translation_of(app: &App, layer: Entity) -> Option<Vec3> {
        app.world()
            .get::<Transform>(layer)
            .map(|transform| transform.translation)
    }

    #[test]
    fn the_system_writes_the_transform_and_keeps_z() {
        let mut app = test_app();
        app.world_mut().spawn((
            Name::new("Camera"),
            Camera2d,
            Transform::from_xyz(100.0, 0.0, 0.0),
        ));
        let layer = spawn_layer(
            &mut app,
            LayerPlacement::new()
                .with_offset(Vec2::new(6.0, 0.0))
                .with_parallax(Vec2::splat(0.5), "Camera"),
        );
        app.update();
        assert_eq!(
            translation_of(&app, layer),
            Some(Vec3::new(56.0, 0.0, 0.25))
        );
    }

    #[test]
    fn a_missing_or_duplicate_camera_means_no_parallax() {
        let mut app = test_app();
        let layer = spawn_layer(
            &mut app,
            LayerPlacement::new().with_parallax(Vec2::ZERO, "Camera"),
        );
        app.update();
        assert_eq!(translation_of(&app, layer), Some(Vec3::new(0.0, 0.0, 0.25)));
        for _ in 0..2 {
            app.world_mut().spawn((
                Name::new("Camera"),
                Camera2d,
                Transform::from_xyz(30.0, 0.0, 0.0),
            ));
        }
        app.update();
        assert_eq!(translation_of(&app, layer), Some(Vec3::new(0.0, 0.0, 0.25)));
    }
}
