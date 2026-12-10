//! Layer bounds and panels: put a stack layer at a rectangle of cells and clip it to that
//! rectangle.
//!
//! A [`LayerBounds`] on a layer moves its top-left corner to the rectangle's top-left corner and
//! hides everything it draws outside the rectangle, and picking skips the hidden part too. A
//! [`StackPanels`] on the stack names rectangles, and an [`InPanel`] on a layer keeps that layer's
//! bounds equal to a named rectangle, so several layers share one window that moves as one.
//!
//! The rectangle is in stack cells, in the stack's unit (see
//! [`StackCellFont`](super::StackCellFont)), and the clip is fixed in the stack's space: a
//! [`LayerOffset`](super::LayerOffset) or a `MapView` scroll moves the drawn cells inside it. The
//! shader does the clipping from a clip uniform that `update_clip_uniforms` writes after
//! transforms propagate.

use bevy::{
    asset::AssetEventSystems,
    ecs::{entity::EntityHashSet, reflect::ReflectComponent, system::SystemParam},
    math::Affine3A,
    prelude::*,
    transform::TransformSystems,
};

use super::{
    CellRectangle, LayerPlacement, TerminalGrid,
    cell_layout::StackCellUnits,
    grid_material::{GridMaterial, GridMaterialClip},
    layer_placement::apply_layer_placements,
    layers::GridDrawing,
    panel::PanelSystems,
    stack::place_stack_layers,
};
use crate::save_support::SaveStateAppExt;

/// Where a stack layer sits and what part of it shows, as a rectangle of cells.
///
/// The layer's top-left corner moves to the rectangle's top-left corner, and nothing the layer
/// draws outside the rectangle is shown or picked. The rectangle counts stack cells: x grows right
/// and y grows down, in the stack's unit, which is the cell size of its
/// [`StackCellFont`](super::StackCellFont) or else of its bottom layer (so in that fallback case,
/// reordering layers changes what the same rectangle covers). A grid outside a stack counts in its
/// own cell size, relative to its parent.
///
/// The clip stays fixed while the content moves inside it: a [`LayerOffset`](super::LayerOffset),
/// a `MapView` scroll, and the zoom, rotation, and parallax of a [`LayerPlacement`] all move the
/// drawn cells, not the clip. A layer that also has a [`LayerPlacement`] is moved by the sum of
/// the placement's offset and the rectangle's position.
///
/// Bounds never resize the grid. A grid larger than its rectangle scrolls inside the clip, and a
/// smaller one leaves part of the rectangle empty. A rectangle of width or height 0 hides the
/// layer.
///
/// ```ignore
/// commands.entity(screen).push_layer((
///     log_grid,
///     GridFont::SAIKSISTT_8X16,
///     LayerBounds::cells(0, 40, 80, 5),
/// ));
/// ```
#[derive(Component, Reflect, Clone, Copy, Debug, PartialEq, Eq)]
#[reflect(Component)]
pub struct LayerBounds {
    rectangle: CellRectangle,
}

impl LayerBounds {
    /// Bounds at column `x` and row `y` of the stack, `width` cells wide and `height` cells high.
    pub const fn cells(x: i32, y: i32, width: u32, height: u32) -> Self {
        Self::from_rectangle(CellRectangle::new(x, y, width, height))
    }

    /// Bounds at `rectangle`, in stack cells.
    pub const fn from_rectangle(rectangle: CellRectangle) -> Self {
        Self { rectangle }
    }

    /// The rectangle in stack cells: x right, y down.
    pub const fn rectangle(&self) -> CellRectangle {
        self.rectangle
    }

    /// Replaces the rectangle, in stack cells.
    pub const fn set_rectangle(&mut self, rectangle: CellRectangle) {
        self.rectangle = rectangle;
    }
}

/// Named rectangles of a [`GridStack`], for layers that share one window.
///
/// Put it on the stack entity. A layer with an [`InPanel`] gets the rectangle of its name as its
/// [`LayerBounds`], so setting a panel moves and clips every layer in it at once. Rectangles are
/// in stack cells (x right, y down), like [`LayerBounds`].
///
/// ```ignore
/// commands.entity(screen).insert(
///     StackPanels::new()
///         .with("map", CellRectangle::new(0, 0, 60, 40))
///         .with("stats", CellRectangle::new(60, 0, 20, 40)),
/// );
/// ```
#[derive(Component, Reflect, Clone, Debug, Default, PartialEq, Eq)]
#[reflect(Component, Default)]
pub struct StackPanels {
    panels: Vec<(String, CellRectangle)>,
}

impl StackPanels {
    /// A stack with no panels.
    pub const fn new() -> Self {
        Self { panels: Vec::new() }
    }

    /// These panels with `name` set to `rectangle`.
    #[must_use]
    pub fn with(mut self, name: impl Into<String>, rectangle: CellRectangle) -> Self {
        self.set(name, rectangle);
        self
    }

    /// Sets the rectangle of the panel `name`, in stack cells. A panel that does not exist yet is
    /// added.
    pub fn set(&mut self, name: impl Into<String>, rectangle: CellRectangle) {
        let name = name.into();
        match self
            .panels
            .iter_mut()
            .find(|(existing, _)| *existing == name)
        {
            Some((_, existing_rectangle)) => *existing_rectangle = rectangle,
            None => self.panels.push((name, rectangle)),
        }
    }

    /// The rectangle of the panel `name`, or `None` when there is no such panel.
    pub fn get(&self, name: &str) -> Option<CellRectangle> {
        self.panels
            .iter()
            .find(|(existing, _)| existing == name)
            .map(|(_, rectangle)| *rectangle)
    }

    /// Removes the panel `name`. A layer still in it loses its bounds and logs one warning.
    pub fn remove(&mut self, name: &str) {
        self.panels.retain(|(existing, _)| existing != name);
    }
}

/// Puts a stack layer in the panel `name` of its stack's [`StackPanels`].
///
/// The layer's [`LayerBounds`] always equals that panel's rectangle: the library inserts it when
/// it is missing and replaces a rectangle set by hand. When the stack has no panel of that name,
/// the layer's bounds are removed, so it draws unclipped, and one warning is logged.
#[derive(Component, Reflect, Clone, Debug, PartialEq, Eq)]
#[reflect(Component)]
pub struct InPanel {
    name: String,
}

impl InPanel {
    /// Puts the layer in the panel called `name`.
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into() }
    }

    /// The name of the panel.
    pub fn name(&self) -> &str {
        &self.name
    }
}

/// How far the layer's corner sits from its parent's corner, in pixels with x right and y down:
/// the rectangle's position times the cell `unit`.
pub(super) fn bounds_offset_pixels(bounds: &LayerBounds, unit: UVec2) -> Vec2 {
    bounds.rectangle.position().as_vec2() * unit.as_vec2()
}

/// The clip rectangle in stack pixels (x right, y down) for `bounds` counted in cells of `unit`
/// pixels.
fn clip_rectangle_pixels(bounds: &LayerBounds, unit: UVec2) -> Rect {
    let corner = bounds_offset_pixels(bounds, unit);
    let size = bounds.rectangle.size().as_vec2() * unit.as_vec2();
    Rect::from_corners(corner, corner + size)
}

/// A layer's clip: a rectangle of stack pixels and the way from world points to stack space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct LayerClip {
    /// In stack pixels, x right and y down.
    rectangle: Rect,
    /// The inverse of the stack's world transform.
    world_to_stack: Affine3A,
}

impl LayerClip {
    /// Whether the world point `world_position` is inside the clip. The right and bottom edges
    /// are outside, like the shader.
    pub(super) fn contains(&self, world_position: Vec3) -> bool {
        let stack_point = self.world_to_stack.transform_point3(world_position);
        let stack_pixel = Vec2::new(stack_point.x, -stack_point.y);
        stack_pixel.cmpge(self.rectangle.min).all() && stack_pixel.cmplt(self.rectangle.max).all()
    }

    pub(super) fn to_uniform(self) -> GridMaterialClip {
        GridMaterialClip {
            world_to_stack: Mat4::from(self.world_to_stack),
            rectangle: Vec4::new(
                self.rectangle.min.x,
                self.rectangle.min.y,
                self.rectangle.max.x,
                self.rectangle.max.y,
            ),
            enabled: 1,
        }
    }
}

/// Finds the clip of a layer from its bounds, its stack's unit, and its parent's transform.
#[derive(SystemParam)]
pub(super) struct LayerClips<'w, 's> {
    units: StackCellUnits<'w, 's>,
    parents: Query<'w, 's, &'static ChildOf>,
    transforms: Query<'w, 's, &'static GlobalTransform>,
}

impl LayerClips<'_, '_> {
    /// The clip of `layer` for its `bounds`, or `None` when it cannot be known yet: the cell unit
    /// is unknown (a font is not loaded) or the parent has no transform.
    pub(super) fn clip_for(&self, layer: Entity, bounds: &LayerBounds) -> Option<LayerClip> {
        let unit = self.units.layer_unit(layer)?;
        let parent_transform = match self.parents.get(layer) {
            Ok(child_of) => self.transforms.get(child_of.parent()).ok()?.affine(),
            Err(_) => Affine3A::IDENTITY,
        };
        Some(LayerClip {
            rectangle: clip_rectangle_pixels(bounds, unit),
            world_to_stack: parent_transform.inverse(),
        })
    }
}

/// Keeps the bounds of every layer in a panel equal to the panel's rectangle.
///
/// A panel that does not exist removes the bounds and warns once per layer.
pub(super) fn sync_panel_bounds(
    mut layers: Query<(Entity, &InPanel, Option<&ChildOf>, Option<&mut LayerBounds>)>,
    stacks: Query<&StackPanels>,
    mut commands: Commands,
    mut warned: Local<EntityHashSet>,
) {
    warned.retain(|&layer| layers.contains(layer));
    for (layer, in_panel, parent, bounds) in &mut layers {
        let rectangle = parent
            .and_then(|parent| stacks.get(parent.parent()).ok())
            .and_then(|panels| panels.get(in_panel.name()));
        match (rectangle, bounds) {
            (Some(rectangle), Some(mut bounds)) => {
                warned.remove(&layer);
                if bounds.rectangle() != rectangle {
                    bounds.set_rectangle(rectangle);
                }
            }
            (Some(rectangle), None) => {
                warned.remove(&layer);
                commands
                    .entity(layer)
                    .insert(LayerBounds::from_rectangle(rectangle));
            }
            (None, bounds) => {
                if warned.insert(layer) {
                    warn!(
                        "Layer {layer} is in panel \"{}\", but its stack has no such panel; the \
                         layer is not clipped",
                        in_panel.name()
                    );
                }
                if bounds.is_some() {
                    commands.entity(layer).remove::<LayerBounds>();
                }
            }
        }
    }
}

/// Puts a layer back at its stack's corner (x and y 0) when its [`LayerBounds`] were removed, so
/// it is unshifted as well as unclipped. Layers with a [`LayerPlacement`] are left to it, and a
/// layer that was despawned has nothing to reset.
fn reset_removed_bounds(
    mut removed: RemovedComponents<LayerBounds>,
    mut layers: Query<&mut Transform, (Without<LayerBounds>, Without<LayerPlacement>)>,
) {
    for layer in removed.read() {
        if let Ok(mut transform) = layers.get_mut(layer)
            && (transform.translation.x != 0.0 || transform.translation.y != 0.0)
        {
            transform.translation.x = 0.0;
            transform.translation.y = 0.0;
        }
    }
}

/// Moves each layer with bounds and no [`LayerPlacement`] to its rectangle's corner. Only x and y
/// are written, so the stack's depth for the layer stays. A layer whose cell unit is not known is
/// skipped, with one warning.
///
/// Layers with a [`LayerPlacement`] are moved by `apply_layer_placements`, which adds the same
/// offset to its own.
fn apply_layer_bounds(
    mut layers: Query<(Entity, &LayerBounds, &mut Transform), Without<LayerPlacement>>,
    units: StackCellUnits,
    mut warned: Local<EntityHashSet>,
) {
    warned.retain(|&layer| layers.contains(layer));
    for (layer, bounds, mut transform) in &mut layers {
        let Some(unit) = units.layer_unit(layer) else {
            if warned.insert(layer) {
                warn!(
                    "Layer {layer} has bounds, but its cell size is not known (is its font \
                     loaded?); the layer is not placed"
                );
            }
            continue;
        };
        warned.remove(&layer);
        let offset = bounds_offset_pixels(bounds, unit);
        // Cells grow down, while the world's y grows up.
        let (x, y) = (offset.x, -offset.y);
        if transform.translation.x != x || transform.translation.y != y {
            transform.translation.x = x;
            transform.translation.y = y;
        }
    }
}

/// Writes each drawing's clip into its material, only when it differs.
///
/// A layer with no bounds, or whose clip cannot be known yet, gets no clip. A drawing whose
/// parent is not a grid yet is skipped: that happens while a savestate loads.
///
/// # Errors
///
/// Returns an error when a drawing's material is gone from its asset collection.
fn update_clip_uniforms(
    drawings: Query<(&ChildOf, &MeshMaterial2d<GridMaterial>), With<GridDrawing>>,
    layers: Query<Option<&LayerBounds>, With<TerminalGrid>>,
    clips: LayerClips,
    mut materials: ResMut<Assets<GridMaterial>>,
) -> Result {
    const MATERIAL_MISSING: &str = "a drawing's material is not in Assets<GridMaterial>";
    for (drawing_parent, material) in &drawings {
        let layer = drawing_parent.parent();
        let Ok(bounds) = layers.get(layer) else {
            continue;
        };
        let wanted = bounds
            .and_then(|bounds| clips.clip_for(layer, bounds))
            .map_or(GridMaterialClip::NONE, LayerClip::to_uniform);
        // Bevy uploads a flagged material again, so only a real change may take `get_mut`.
        if materials.get(&material.0).ok_or(MATERIAL_MISSING)?.clip != wanted {
            materials
                .get_mut(&material.0)
                .ok_or(MATERIAL_MISSING)?
                .into_inner()
                .clip = wanted;
        }
    }
    Ok(())
}

/// Saves the bounds and panel components with savestates and registers the systems that follow
/// the panels and place the layers. The drawing part, [`add_clip_uniform_systems`], writes the
/// clips.
///
/// Panels are followed before the placement systems read the bounds.
pub(super) fn add_layer_bounds_systems(app: &mut App) {
    app.register_saved_component::<LayerBounds>()
        .register_saved_component::<StackPanels>()
        .register_saved_component::<InPanel>()
        .add_systems(
            PostUpdate,
            (
                sync_panel_bounds
                    .in_set(PanelSystems::Bounds)
                    .before(apply_layer_placements)
                    .before(apply_layer_bounds),
                reset_removed_bounds
                    .after(sync_panel_bounds)
                    .before(TransformSystems::Propagate),
                apply_layer_bounds
                    .after(place_stack_layers)
                    .after(apply_layer_placements)
                    .before(TransformSystems::Propagate),
            ),
        );
}

/// Registers the system that writes the clips into the grid materials. It needs `Assets` of the
/// grid material, so only the drawing plugin adds it; the clip is written after transforms
/// propagate, because it reads the stack's world transform.
pub(super) fn add_clip_uniform_systems(app: &mut App) {
    app.add_systems(
        PostUpdate,
        update_clip_uniforms
            .after(TransformSystems::Propagate)
            .before(AssetEventSystems),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::{Cell, GlyphFonts, GridCanvas, GridFont, GridStack, StackCellFont};

    const WIDE: GridFont = GridFont::SAIKSISTT_16X16;
    const HALF: GridFont = GridFont::SAIKSISTT_8X16;

    fn assert_near(actual: Vec2, expected: Vec2) {
        assert!(
            actual.abs_diff_eq(expected, 1e-3),
            "{actual} is not near {expected}"
        );
    }

    fn test_app() -> App {
        let mut app = App::new();
        app.init_resource::<GlyphFonts>().add_systems(
            PostUpdate,
            (
                sync_panel_bounds.before(apply_layer_bounds),
                reset_removed_bounds.after(sync_panel_bounds),
                apply_layer_bounds,
            ),
        );
        let mut fonts = app.world_mut().resource_mut::<GlyphFonts>();
        fonts.insert_for_test(WIDE, UVec2::new(16, 16));
        fonts.insert_for_test(HALF, UVec2::new(8, 16));
        app
    }

    fn spawn_layer(app: &mut App, stack: Entity, font: GridFont, extra: impl Bundle) -> Entity {
        app.world_mut()
            .spawn((
                TerminalGrid::from(GridCanvas::new(2, 2, Cell::default())),
                font,
                Transform::from_xyz(0.0, 0.0, 0.25),
                ChildOf(stack),
                extra,
            ))
            .id()
    }

    fn stack_with_unit(app: &mut App, panels: StackPanels) -> Entity {
        app.world_mut()
            .spawn((GridStack, StackCellFont::new(WIDE), panels))
            .id()
    }

    fn bounds_of(app: &App, layer: Entity) -> Option<CellRectangle> {
        app.world()
            .get::<LayerBounds>(layer)
            .map(LayerBounds::rectangle)
    }

    #[test]
    fn the_clip_rectangle_counts_stack_cells_in_pixels() {
        let bounds = LayerBounds::cells(2, 1, 3, 2);
        let wide = clip_rectangle_pixels(&bounds, UVec2::new(16, 16));
        assert_near(wide.min, Vec2::new(32.0, 16.0));
        assert_near(wide.max, Vec2::new(80.0, 48.0));
        let half = clip_rectangle_pixels(&bounds, UVec2::new(8, 16));
        assert_near(half.min, Vec2::new(16.0, 16.0));
        assert_near(half.max, Vec2::new(40.0, 48.0));
        let behind = LayerBounds::cells(-1, -2, 1, 1);
        assert_near(
            bounds_offset_pixels(&behind, UVec2::new(8, 16)),
            Vec2::new(-8.0, -32.0),
        );
    }

    #[test]
    fn the_clip_follows_the_stacks_transform_and_excludes_the_far_edges() {
        let stack = GlobalTransform::from_xyz(100.0, 50.0, 0.0);
        let rectangle = clip_rectangle_pixels(&LayerBounds::cells(1, 1, 2, 2), UVec2::splat(16));
        let clip = LayerClip {
            rectangle,
            world_to_stack: stack.affine().inverse(),
        };
        // Stack pixel (16, 16) is world (116, 34): y grows up in the world.
        assert!(clip.contains(Vec3::new(116.0, 34.0, 0.3)));
        assert!(clip.contains(Vec3::new(147.9, 2.1, 0.0)));
        assert!(!clip.contains(Vec3::new(115.9, 34.0, 0.0)));
        assert!(!clip.contains(Vec3::new(116.0, 34.1, 0.0)));
        assert!(!clip.contains(Vec3::new(148.0, 10.0, 0.0)));
        assert!(!clip.contains(Vec3::new(130.0, 2.0, 0.0)));
        let uniform = clip.to_uniform();
        assert_eq!(uniform.enabled, 1);
        assert_eq!(uniform.rectangle, Vec4::new(16.0, 16.0, 48.0, 48.0));
    }

    #[test]
    fn a_layer_with_bounds_sits_at_the_rectangles_corner_and_keeps_its_depth() {
        let mut app = test_app();
        let stack = stack_with_unit(&mut app, StackPanels::new());
        let layer = spawn_layer(&mut app, stack, WIDE, LayerBounds::cells(2, 3, 4, 4));
        // A half-width layer still counts stack cells, so the unit is the stack's 16 by 16.
        let text = spawn_layer(&mut app, stack, HALF, LayerBounds::cells(1, 0, 4, 4));
        app.update();
        let translation = |entity| {
            app.world()
                .get::<Transform>(entity)
                .map(|transform| transform.translation)
        };
        assert_eq!(translation(layer), Some(Vec3::new(32.0, -48.0, 0.25)));
        assert_eq!(translation(text), Some(Vec3::new(16.0, 0.0, 0.25)));
    }

    #[test]
    fn a_layer_in_a_panel_follows_set_on_the_panels() {
        let mut app = test_app();
        let panels = StackPanels::new().with("map", CellRectangle::new(0, 0, 6, 4));
        let stack = stack_with_unit(&mut app, panels);
        let map = spawn_layer(&mut app, stack, WIDE, InPanel::new("map"));
        let text = spawn_layer(&mut app, stack, HALF, InPanel::new("map"));
        app.update();
        assert_eq!(bounds_of(&app, map), Some(CellRectangle::new(0, 0, 6, 4)));
        assert_eq!(bounds_of(&app, text), Some(CellRectangle::new(0, 0, 6, 4)));
        if let Some(mut panels) = app.world_mut().get_mut::<StackPanels>(stack) {
            panels.set("map", CellRectangle::new(2, 0, 6, 4));
        }
        app.update();
        assert_eq!(bounds_of(&app, map), Some(CellRectangle::new(2, 0, 6, 4)));
        assert_eq!(bounds_of(&app, text), Some(CellRectangle::new(2, 0, 6, 4)));
        let moved = app
            .world()
            .get::<Transform>(text)
            .map(|transform| transform.translation);
        assert_eq!(moved, Some(Vec3::new(32.0, 0.0, 0.25)));
    }

    #[test]
    fn a_panel_wins_over_bounds_set_by_hand() {
        let mut app = test_app();
        let panels = StackPanels::new().with("map", CellRectangle::new(1, 1, 2, 2));
        let stack = stack_with_unit(&mut app, panels);
        let layer = spawn_layer(
            &mut app,
            stack,
            WIDE,
            (InPanel::new("map"), LayerBounds::cells(9, 9, 9, 9)),
        );
        app.update();
        assert_eq!(bounds_of(&app, layer), Some(CellRectangle::new(1, 1, 2, 2)));
    }

    #[test]
    fn an_unknown_panel_or_a_stack_without_panels_removes_the_bounds() {
        let mut app = test_app();
        let panels = StackPanels::new().with("map", CellRectangle::new(0, 0, 2, 2));
        let stack = stack_with_unit(&mut app, panels);
        let misnamed = spawn_layer(
            &mut app,
            stack,
            WIDE,
            (InPanel::new("nope"), LayerBounds::cells(0, 0, 1, 1)),
        );
        let bare_stack = app
            .world_mut()
            .spawn((GridStack, StackCellFont::new(WIDE)))
            .id();
        let without_panels = spawn_layer(
            &mut app,
            bare_stack,
            WIDE,
            (InPanel::new("map"), LayerBounds::cells(0, 0, 1, 1)),
        );
        app.update();
        app.update();
        assert_eq!(bounds_of(&app, misnamed), None);
        assert_eq!(bounds_of(&app, without_panels), None);
        // Giving the stack the panel later brings the bounds back.
        let mut panels = StackPanels::new();
        panels.set("nope", CellRectangle::new(3, 3, 1, 1));
        app.world_mut().entity_mut(stack).insert(panels);
        app.update();
        assert_eq!(
            bounds_of(&app, misnamed),
            Some(CellRectangle::new(3, 3, 1, 1))
        );
    }

    #[test]
    fn removed_bounds_put_the_layer_back_at_the_corner() {
        let mut app = test_app();
        let stack = stack_with_unit(&mut app, StackPanels::new());
        let layer = spawn_layer(&mut app, stack, WIDE, LayerBounds::cells(2, 3, 4, 4));
        let named = spawn_layer(&mut app, stack, WIDE, InPanel::new("missing"));
        app.update();
        app.world_mut().entity_mut(layer).remove::<LayerBounds>();
        app.update();
        app.update();
        let translation = |app: &App, entity| {
            app.world()
                .get::<Transform>(entity)
                .map(|transform| transform.translation)
        };
        assert_eq!(translation(&app, layer), Some(Vec3::new(0.0, 0.0, 0.25)));
        assert_eq!(translation(&app, named), Some(Vec3::new(0.0, 0.0, 0.25)));
        // The unknown-panel path removes bounds a panel had given.
        let mut panels = StackPanels::new();
        panels.set("missing", CellRectangle::new(1, 1, 1, 1));
        app.world_mut().entity_mut(stack).insert(panels);
        app.update();
        assert_eq!(translation(&app, named), Some(Vec3::new(16.0, -16.0, 0.25)));
        app.world_mut().entity_mut(stack).insert(StackPanels::new());
        app.update();
        app.update();
        assert_eq!(translation(&app, named), Some(Vec3::new(0.0, 0.0, 0.25)));
    }

    #[test]
    fn panels_set_get_and_remove_by_name() {
        let first = CellRectangle::new(0, 0, 3, 3);
        let second = CellRectangle::new(3, 0, 2, 3);
        let mut panels = StackPanels::new().with("a", first).with("b", second);
        assert_eq!(panels.get("a"), Some(first));
        assert_eq!(panels.get("b"), Some(second));
        assert_eq!(panels.get("c"), None);
        panels.set("a", second);
        assert_eq!(panels.get("a"), Some(second));
        panels.remove("a");
        assert_eq!(panels.get("a"), None);
        assert_eq!(panels.get("b"), Some(second));
        assert_eq!(InPanel::new("map").name(), "map");
    }

    #[test]
    fn bounds_report_and_replace_their_rectangle() {
        let mut bounds = LayerBounds::cells(1, 2, 3, 4);
        assert_eq!(bounds.rectangle(), CellRectangle::new(1, 2, 3, 4));
        bounds.set_rectangle(CellRectangle::new(0, 0, 1, 1));
        assert_eq!(
            bounds,
            LayerBounds::from_rectangle(CellRectangle::new(0, 0, 1, 1))
        );
    }
}
