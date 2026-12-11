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

use super::{
    LayerBounds, cell_layout::StackCellUnits, layer_bounds::bounds_offset_pixels,
    stack::place_stack_layers,
};
use crate::save_support::SaveStateAppExt;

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
/// The offset is a whole number of cells plus a pixel part for sub-cell movement (a smooth scroll
/// or a nudge). The cells count x to the right and y down (negative cells move left or up), in
/// the cell size of the layer's "stack cells" unit: a layer in a [`GridStack`](super::GridStack)
/// counts cells in the stack's unit, which is the cell size of its
/// [`StackCellFont`](super::StackCellFont) or else of the stack's bottom layer (so in that
/// fallback case, reordering layers changes every cell offset). A half-width text layer on top
/// moves with the layer below it, and a grid outside a stack counts in its own cell size (see
/// [`GridCellSize`](super::GridCellSize)). The layer's z is never touched by this component.
/// The total offset in pixels is `cells * cell unit + pixel part`. A layer whose cell part is not
/// zero but whose cell unit is not known yet (its font is not loaded) is skipped and logs one
/// warning.
///
/// The pivot and the pixel part are layer pixels: the origin is the layer's top-left corner, x
/// grows right and y grows down. A layer without this component keeps the `Transform` that its
/// stack gives it. With it, the layer's `Transform` is written every frame from these values,
/// except the z that the stack chose.
///
/// The drawn picture is the layer turned by the rotation and scaled by the zoom around the pivot,
/// then moved by the offset. The pivot is a point of the picture, so the picture point at the
/// pivot lands at `pivot + offset`. The offset does not move with a [`LayerOffset`](super::LayerOffset),
/// which scrolls only the drawn cells inside the layer.
///
/// Parallax makes a layer follow the camera by a share: a factor of 1 moves with the world (no
/// parallax, the default), 0 stays fixed on screen, and a value between makes the layer move
/// slower than the world, like something far away. The shift is the camera's world translation
/// (x and y, including any parent rig it sits under) times `1 - factor`, in world units, and
/// assumes the layer's parent has no rotation or scale. The camera is the one with the
/// [`ParallaxCamera`] marker; when no camera or several cameras have it, layers get no parallax
/// (and the system warns once).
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
    /// The whole-cell part of the offset. Missing in savestates from before it existed.
    #[reflect(default)]
    offset_in_cells: IVec2,
    /// The pixel part of the offset. It keeps the name `offset` so older savestates still load.
    offset: Vec2,
    pivot: Vec2,
    rotation: f32,
    zoom: f32,
    whole_number_zoom: bool,
    parallax_factor: Vec2,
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
            offset_in_cells: IVec2::ZERO,
            offset: Vec2::ZERO,
            pivot: Vec2::ZERO,
            rotation: 0.0,
            zoom: 1.0,
            whole_number_zoom: false,
            parallax_factor: Vec2::ONE,
        }
    }

    /// This placement with the pixel part of the offset set to `pixels`, x right and y down. It
    /// adds to the cell part and is meant for sub-cell movement.
    pub const fn with_pixel_offset(mut self, pixels: Vec2) -> Self {
        self.offset = pixels;
        self
    }

    /// This placement with the cell part of the offset set to `cells`, x right and y down. A cell
    /// is the cell size of the layer's stack's bottom layer, or the layer's own cell size outside
    /// a stack.
    pub const fn with_offset_in_cells(mut self, cells: IVec2) -> Self {
        self.offset_in_cells = cells;
        self
    }

    /// This placement with the pivot set to `pivot` layer pixels. This does not keep the picture
    /// in place; see [`move_pivot`](Self::move_pivot) for that.
    pub const fn with_pivot(mut self, pivot: Vec2) -> Self {
        self.pivot = pivot;
        self
    }

    /// This placement with the rotation set to `radians`, counterclockwise as seen on screen.
    pub const fn with_rotation(mut self, radians: f32) -> Self {
        self.rotation = radians;
        self
    }

    /// This placement with the zoom set to `zoom`, where 1 is the normal size.
    pub const fn with_zoom(mut self, zoom: f32) -> Self {
        self.zoom = zoom;
        self
    }

    /// This placement with whole-number zoom switched on or off.
    pub const fn with_whole_number_zoom(mut self, whole_number_zoom: bool) -> Self {
        self.whole_number_zoom = whole_number_zoom;
        self
    }

    /// This placement following the [`ParallaxCamera`] by `factor` (see the type docs).
    ///
    /// ```no_run
    /// use asciibevy::prelude::*;
    /// use bevy::prelude::*;
    ///
    /// fn spawn_far_background(mut commands: Commands) {
    ///     // The camera that the layer follows carries the marker.
    ///     commands.spawn((Camera2d, ParallaxCamera));
    ///     // Half speed: the layer moves at half the camera's distance.
    ///     commands.spawn(LayerPlacement::new().with_parallax(Vec2::splat(0.5)));
    /// }
    /// # fn main() {}
    /// ```
    pub const fn with_parallax(mut self, factor: Vec2) -> Self {
        self.parallax_factor = factor;
        self
    }

    /// The pixel part of the offset, x right and y down. The cell part is
    /// [`offset_in_cells`](Self::offset_in_cells).
    pub const fn pixel_offset(&self) -> Vec2 {
        self.offset
    }

    /// Replaces the pixel part of the offset with `pixels`, x right and y down.
    pub const fn set_pixel_offset(&mut self, pixels: Vec2) {
        self.offset = pixels;
    }

    /// The cell part of the offset, x right and y down.
    pub const fn offset_in_cells(&self) -> IVec2 {
        self.offset_in_cells
    }

    /// Replaces the cell part of the offset with `cells`, x right and y down.
    pub const fn set_offset_in_cells(&mut self, cells: IVec2) {
        self.offset_in_cells = cells;
    }

    /// The whole offset in pixels when one cell is `cell_size` pixels: the cell part times
    /// `cell_size`, plus the pixel part. A pixel part that is not finite counts as zero.
    pub fn total_pixel_offset(&self, cell_size: UVec2) -> Vec2 {
        self.effective_pixel_offset() + self.offset_in_cells.as_vec2() * cell_size.as_vec2()
    }

    /// The pivot in layer pixels, y down.
    pub const fn pivot(&self) -> Vec2 {
        self.pivot
    }

    /// Replaces the pivot with `pivot` layer pixels. The picture jumps unless rotation is 0 and
    /// zoom is 1; use [`move_pivot`](Self::move_pivot) to keep it in place.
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
    pub const fn parallax_factor(&self) -> Vec2 {
        self.parallax_factor
    }

    /// Replaces the parallax factor; a factor of 1 switches parallax off.
    pub const fn set_parallax(&mut self, factor: Vec2) {
        self.parallax_factor = factor;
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
        let offset = flip_vertical(self.effective_pixel_offset()) + (turned_step - pivot_step);
        self.offset = flip_vertical(offset);
        self.pivot = new_pivot;
    }

    fn effective_pixel_offset(&self) -> Vec2 {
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

/// The transform parts for `placement`, with the parallax camera's x and y translation when it was
/// found. Without a camera there is no parallax shift. `cell_size` is
/// the layer's cell unit in pixels; it only matters when the placement has a cell offset.
///
/// A layer point `p` (y down) lands at `translation + R * scale * (p.x, -p.y)`, where `R` turns
/// by the rotation. The translation keeps the pivot's point at `pivot + offset`.
fn placement_transform(
    placement: &LayerPlacement,
    camera_translation: Option<Vec2>,
    cell_size: UVec2,
) -> PlacementTransform {
    let pivot = flip_vertical(placement.effective_pivot());
    let offset = flip_vertical(placement.total_pixel_offset(cell_size));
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

/// Marks the one camera that layer parallax follows (see [`LayerPlacement`]). Put it on exactly one
/// camera; with none or several, parallax is skipped and one warning is logged. The camera may sit
/// under a moving parent (a camera rig): parallax follows the camera's world position, found by
/// composing the `Transform`s up its parents. The camera's zoom is not taken into account.
///
/// ```no_run
/// use asciibevy::prelude::*;
/// use bevy::prelude::*;
///
/// fn spawn_camera(mut commands: Commands) {
///     commands.spawn((Camera2d, ParallaxCamera));
/// }
/// # fn main() {}
/// ```
#[derive(Component, Reflect, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[reflect(Component, Default)]
pub struct ParallaxCamera;

/// The camera that layer parallax follows. `Without<LayerPlacement>` keeps the camera's
/// `Transform` apart from the layer transforms that [`apply_layer_placements`] writes.
type ParallaxCameraFilter = (With<ParallaxCamera>, Without<LayerPlacement>);

/// The camera's world x and y, found by composing its `Transform` with those of its ancestors
/// this frame. `GlobalTransform` would be one frame old here, because this system runs before
/// transform propagation. The walk stops at an ancestor without a `Transform` (or one that is
/// itself a placed layer), which Bevy's propagation also treats as the top of the chain.
fn camera_world_translation(
    camera: Entity,
    transforms: Query<(&Transform, Option<&ChildOf>), Without<LayerPlacement>>,
) -> Option<Vec2> {
    let (camera_transform, mut parent) = transforms.get(camera).ok()?;
    let mut world = *camera_transform;
    while let Some(child_of) = parent {
        let Ok((parent_transform, next)) = transforms.get(child_of.parent()) else {
            break;
        };
        world = parent_transform.mul_transform(world);
        parent = next;
    }
    Some(world.translation.truncate())
}

/// Writes the `Transform` of every layer with a [`LayerPlacement`], only when it changed.
///
/// A layer with [`LayerBounds`] is moved by the bounds' position too, added to the placement's
/// offset. A layer with a cell offset or bounds whose cell unit is not known is skipped, with one
/// warning.
pub(super) fn apply_layer_placements(
    mut layers: Query<(
        Entity,
        &LayerPlacement,
        Option<&LayerBounds>,
        &mut Transform,
    )>,
    cameras: Query<Entity, ParallaxCameraFilter>,
    transforms: Query<(&Transform, Option<&ChildOf>), Without<LayerPlacement>>,
    units: StackCellUnits,
    mut camera_warned: Local<bool>,
    mut units_warned: Local<EntityHashSet>,
) {
    units_warned.retain(|&layer| layers.contains(layer));
    let mut matching = cameras.iter();
    let first = matching.next();
    let second = matching.next();
    let parallax_camera_translation = match (first, second) {
        (Some(camera), None) => camera_world_translation(camera, transforms),
        _ => None,
    };
    let wants_parallax = layers
        .iter()
        .any(|(_, placement, _, _)| placement.effective_parallax_factor() != Vec2::ONE);
    if wants_parallax && parallax_camera_translation.is_none() {
        if !*camera_warned {
            *camera_warned = true;
            let problem = if first.is_none() { "no" } else { "several" };
            warn!(
                "A layer has a parallax factor, but {problem} camera has the ParallaxCamera \
                 marker; layers get no parallax"
            );
        }
    } else {
        *camera_warned = false;
    }
    for (layer, placement, bounds, mut transform) in &mut layers {
        let cell_size = if placement.offset_in_cells() == IVec2::ZERO && bounds.is_none() {
            units_warned.remove(&layer);
            UVec2::ZERO
        } else if let Some(cell_size) = units.layer_unit(layer) {
            units_warned.remove(&layer);
            cell_size
        } else {
            if units_warned.insert(layer) {
                warn!(
                    "Layer {layer} has a cell offset or bounds, but its cell size is not known \
                     (is its font loaded?); the layer is not placed"
                );
            }
            continue;
        };
        let camera_translation = if placement.effective_parallax_factor() == Vec2::ONE {
            None
        } else {
            parallax_camera_translation
        };
        let parts = placement_transform(placement, camera_translation, cell_size);
        // The bounds' corner is not zoomed or turned: it is where the layer's own corner starts.
        let bounds_offset = bounds.map_or(Vec2::ZERO, |bounds| {
            flip_vertical(bounds_offset_pixels(bounds, cell_size))
        });
        let translation = (parts.translation + bounds_offset).extend(transform.translation.z);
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
    app.register_type::<ParallaxCamera>()
        .register_saved_component::<LayerPlacement>()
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
    use crate::terminal::{Cell, GridCanvas, GridCellSize, GridStack, TerminalGrid};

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
        placement_transform(placement, None, UVec2::ZERO)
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
            placement_transform(
                &LayerPlacement::new(),
                Some(Vec2::new(50.0, 9.0)),
                UVec2::ZERO
            ),
            identity
        );
    }

    #[test]
    fn offset_moves_right_and_down() {
        let placement = LayerPlacement::new().with_pixel_offset(Vec2::new(10.0, 4.0));
        assert_near(
            world_point(parts(&placement), Vec2::ZERO),
            Vec2::new(10.0, -4.0),
        );
    }

    #[test]
    fn the_total_offset_is_the_cells_times_the_cell_size_plus_the_pixels() {
        let placement = LayerPlacement::new()
            .with_offset_in_cells(IVec2::new(2, -1))
            .with_pixel_offset(Vec2::new(-3.0, 0.5));
        assert_eq!(placement.offset_in_cells(), IVec2::new(2, -1));
        assert_eq!(placement.pixel_offset(), Vec2::new(-3.0, 0.5));
        assert_eq!(
            placement.total_pixel_offset(UVec2::new(8, 16)),
            Vec2::new(13.0, -15.5)
        );
        let mut changed = LayerPlacement::new();
        changed.set_offset_in_cells(IVec2::new(-1, 3));
        assert_eq!(
            changed.total_pixel_offset(UVec2::new(16, 16)),
            Vec2::new(-16.0, 48.0)
        );
        let world = placement_transform(&placement, None, UVec2::new(8, 16));
        assert_near(world_point(world, Vec2::ZERO), Vec2::new(13.0, 15.5));
    }

    #[test]
    fn moving_the_pivot_changes_only_the_pixel_part() {
        let mut placement = LayerPlacement::new()
            .with_offset_in_cells(IVec2::new(4, 2))
            .with_rotation(0.7);
        placement.move_pivot(Vec2::new(32.0, 16.0));
        assert_eq!(placement.offset_in_cells(), IVec2::new(4, 2));
        assert_ne!(placement.pixel_offset(), Vec2::ZERO);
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
            let placement = LayerPlacement::new().with_parallax(Vec2::splat(factor));
            placement_transform(&placement, camera, UVec2::ZERO).translation
        };
        assert_near(shifted(0.0), Vec2::new(100.0, 40.0));
        assert_near(shifted(0.5), Vec2::new(50.0, 20.0));
        assert_near(shifted(1.0), Vec2::ZERO);
        let placement = LayerPlacement::new().with_parallax(Vec2::new(0.0, 1.0));
        assert_near(
            placement_transform(&placement, camera, UVec2::ZERO).translation,
            Vec2::new(100.0, 0.0),
        );
        assert_near(parts(&placement).translation, Vec2::ZERO);
    }

    #[test]
    fn moving_the_pivot_keeps_a_drawn_point_in_place() {
        let mut placement = LayerPlacement::new()
            .with_pixel_offset(Vec2::new(5.0, -3.0))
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
            .with_pixel_offset(Vec2::new(f32::NAN, 1.0))
            .with_pivot(Vec2::new(1.0, f32::INFINITY))
            .with_rotation(f32::NAN)
            .with_zoom(f32::INFINITY);
        placement.set_parallax(Vec2::new(f32::NAN, 0.0));
        assert_eq!(placement.parallax_factor().y, 0.0);
        let identity = PlacementTransform {
            translation: Vec2::ZERO,
            rotation: 0.0,
            scale: 1.0,
        };
        assert_eq!(parts(&placement), identity);
        // The broken factor part counts as 1, so the whole factor is no parallax.
        assert_eq!(
            placement_transform(&placement, Some(Vec2::new(8.0, 8.0)), UVec2::ZERO),
            identity
        );
        assert_eq!(
            placement_transform(&placement, Some(Vec2::NAN), UVec2::ZERO),
            identity
        );
        assert_eq!(LayerPlacement::new().with_zoom(0.0).drawn_zoom(), 1.0);
        placement.move_pivot(Vec2::NAN);
        assert_eq!(placement.pivot(), Vec2::ZERO);
    }

    #[test]
    fn setters_replace_the_values() {
        let mut placement = LayerPlacement::new();
        placement.set_pixel_offset(Vec2::new(1.0, 2.0));
        placement.set_pivot(Vec2::new(3.0, 4.0));
        placement.set_rotation(0.5);
        placement.set_zoom(2.0);
        placement.set_parallax(Vec2::splat(0.25));
        assert_eq!(placement.pixel_offset(), Vec2::new(1.0, 2.0));
        assert_eq!(placement.pivot(), Vec2::new(3.0, 4.0));
        assert_eq!(placement.rotation(), 0.5);
        assert_eq!(placement.zoom(), 2.0);
        assert_eq!(placement.parallax_factor(), Vec2::splat(0.25));
        placement.set_parallax(Vec2::ONE);
        assert_eq!(placement.parallax_factor(), Vec2::ONE);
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
            ParallaxCamera,
            Camera2d,
            Transform::from_xyz(100.0, 0.0, 0.0),
        ));
        let layer = spawn_layer(
            &mut app,
            LayerPlacement::new()
                .with_pixel_offset(Vec2::new(6.0, 0.0))
                .with_parallax(Vec2::splat(0.5)),
        );
        app.update();
        assert_eq!(
            translation_of(&app, layer),
            Some(Vec3::new(56.0, 0.0, 0.25))
        );
    }

    fn spawn_sized_grid(
        app: &mut App,
        cell_size: UVec2,
        parent: Option<Entity>,
        placement: LayerPlacement,
    ) -> Entity {
        let mut layer = app.world_mut().spawn((
            TerminalGrid::from(GridCanvas::new(1, 1, Cell::default())),
            GridCellSize::known(cell_size),
            placement,
            Transform::default(),
        ));
        if let Some(parent) = parent {
            layer.insert(ChildOf(parent));
        }
        layer.id()
    }

    #[test]
    fn a_layer_in_a_stack_counts_cells_in_the_bottom_layers_cell_size() {
        let mut app = test_app();
        let stack = app.world_mut().spawn(GridStack).id();
        let placement = LayerPlacement::new().with_offset_in_cells(IVec2::new(3, 2));
        let bottom = spawn_sized_grid(&mut app, UVec2::new(16, 16), Some(stack), placement.clone());
        let text = spawn_sized_grid(&mut app, UVec2::new(8, 16), Some(stack), placement.clone());
        let standalone = spawn_sized_grid(&mut app, UVec2::new(8, 16), None, placement);
        app.update();
        let expected = Some(Vec3::new(48.0, -32.0, 0.0));
        assert_eq!(translation_of(&app, bottom), expected);
        assert_eq!(translation_of(&app, text), expected);
        assert_eq!(
            translation_of(&app, standalone),
            Some(Vec3::new(24.0, -32.0, 0.0))
        );
    }

    #[test]
    fn an_unknown_cell_size_skips_only_layers_that_need_it() {
        let mut app = test_app();
        let cells = LayerPlacement::new().with_offset_in_cells(IVec2::new(1, 1));
        let pixels = LayerPlacement::new().with_pixel_offset(Vec2::new(5.0, 0.0));
        let needs_size = app
            .world_mut()
            .spawn((
                TerminalGrid::from(GridCanvas::new(1, 1, Cell::default())),
                cells,
                Transform::from_xyz(9.0, 9.0, 0.0),
            ))
            .id();
        let needs_nothing = app
            .world_mut()
            .spawn((
                TerminalGrid::from(GridCanvas::new(1, 1, Cell::default())),
                pixels,
                Transform::default(),
            ))
            .id();
        app.update();
        app.update();
        assert_eq!(
            translation_of(&app, needs_size),
            Some(Vec3::new(9.0, 9.0, 0.0))
        );
        assert_eq!(
            translation_of(&app, needs_nothing),
            Some(Vec3::new(5.0, 0.0, 0.0))
        );
    }

    #[test]
    fn parallax_follows_the_cameras_world_position_under_a_rig() {
        let mut app = test_app();
        let grandparent = app
            .world_mut()
            .spawn(Transform::from_xyz(100.0, 0.0, 0.0))
            .id();
        let rig = app
            .world_mut()
            .spawn((
                Transform::from_xyz(10.0, 0.0, 0.0).with_scale(Vec3::splat(2.0)),
                ChildOf(grandparent),
            ))
            .id();
        app.world_mut().spawn((
            Camera2d,
            ParallaxCamera,
            Transform::from_xyz(20.0, 0.0, 0.0),
            ChildOf(rig),
        ));
        let layer = spawn_layer(&mut app, LayerPlacement::new().with_parallax(Vec2::ZERO));
        app.update();
        assert_eq!(
            translation_of(&app, layer),
            Some(Vec3::new(150.0, 0.0, 0.25))
        );
    }

    #[test]
    fn a_missing_or_duplicate_camera_means_no_parallax() {
        let mut app = test_app();
        let layer = spawn_layer(&mut app, LayerPlacement::new().with_parallax(Vec2::ZERO));
        app.update();
        assert_eq!(translation_of(&app, layer), Some(Vec3::new(0.0, 0.0, 0.25)));
        for _ in 0..2 {
            app.world_mut().spawn((
                ParallaxCamera,
                Camera2d,
                Transform::from_xyz(30.0, 0.0, 0.0),
            ));
        }
        app.update();
        assert_eq!(translation_of(&app, layer), Some(Vec3::new(0.0, 0.0, 0.25)));
    }
}
