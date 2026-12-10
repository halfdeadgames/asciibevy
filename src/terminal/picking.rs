//! Finding the layer cell under a screen point, and the picking backend that lets grid layers take
//! part in Bevy's pointer events.
//!
//! A viewport point is a position in logical window pixels, not physical ones, the way
//! `CursorMoved` and touch events give it: origin at the top-left, y down. [`GridPointer`] turns it
//! into a camera ray with the topmost `Camera2d` under the point, then into a point on a layer (pixels from the
//! layer's top-left corner, y down) and a cell, the same way the picking backend does.
//! [`layer_point_from_world`] is the flat 2D version as a plain function: it ignores tilt and the
//! camera's range. [`cell_at_layer_point`] turns a layer point into a cell.
//!
//! # Hit rule
//!
//! A layer is hit at a point only where its cell draws something: the glyph is not a space, or the
//! background is not fully transparent. Two marker components change that. [`PickEmptyCells`] makes
//! every cell inside the layer's grid and [`LayerBounds`] a hit, drawn or not, for a board whose
//! empty squares are clickable. [`OverlayLayer`] always ignores the pointer, whatever its
//! `Pickable` says, so a highlight, tint, or tooltip layer over a board never stops the pointer
//! and the click reaches the board below.
//!
//! A wide character on a [`WideCharacters::TwoCells`](super::WideCharacters::TwoCells) grid draws
//! across two cells, so either half counts as drawn, and a click on either half reports the lead
//! (left) cell. Visibility comes from `Visibility` on the layer and its ancestors (`Hidden`
//! hides, `Visible` shows, `Inherited` asks the parent, no parent counts as visible, at most 64
//! levels), not from `InheritedVisibility`, which reads false until `PostUpdate` after a
//! savestate load. A layer whose foreground alpha and background alpha are both exactly 0,
//! counting its own `LayerEffect`, its stack's, and the `ScreenEffect`, is skipped like a hidden
//! one; if either part keeps an alpha above 0 the layer stays pickable.
//!
//! A layer that is not visible, or whose [`Pickable`] has both `should_block_lower` and
//! `is_hoverable` false (`Pickable::IGNORE`), is skipped as if it were not there. A visible layer
//! that draws at the point and has `should_block_lower` true blocks the layers below it, even when
//! `is_hoverable` is false. The backend still reports it in `PointerHits`, like Bevy's sprite
//! backend, so it blocks other backends' sprites, UI, and meshes too; Bevy's hover map skips it
//! as not hoverable but stops there. [`GridPointer`] never returns it, since it only returns
//! hoverable layers. A layer without `Pickable` blocks and is hoverable. Render layers are not
//! considered.
//!
//! # Picking backend
//!
//! `TerminalPlugin` adds a backend to `PickingSystems::Backend` that sends `PointerHits` for every
//! layer the pointer is over, for every active `Camera2d`: the `TerminalGrid` entity of each layer,
//! never its drawing child. Like Bevy's sprite backend, it casts the camera's ray through the
//! pointer and meets it with each layer's plane (the layer's local z = 0 plane), so a layer tilted
//! about the x or y axis is hit where the ray really crosses it. A layer is missed when the ray is
//! parallel to its plane or the crossing lies outside the camera's near to far range. The hit's
//! depth is measured from the camera's near plane at that crossing, so a layer higher in its stack
//! is nearer. [`GridPointer`]'s layer methods use the same ray and plane math, so for one viewport
//! point they agree with what a click hits. Equal depths are ordered by layer
//! index within one stack, higher is nearer. Equal-depth grids that are in different stacks or
//! outside any stack have no defined order; they are ordered by entity, which is stable within a
//! run only. Give a layer `Pickable { should_block_lower: false, is_hoverable: true }` to let the
//! layers below it be hovered too. Observe `PointerClick` and friends on a layer, then get the cell
//! with [`GridPointer::cell_at_hit`].
//!
//! The drawing child is a `Mesh2d` with `Pickable::IGNORE`, so Bevy's own mesh picking skips it
//! even when a game adds `MeshPickingPlugin`.

use std::cmp::{Ordering, Reverse};

use bevy::{
    camera::RenderTarget,
    ecs::{message::Messages, query::QueryData, system::SystemParam},
    picking::{
        PickingSystems,
        backend::{HitData, PointerHits},
        pointer::{PointerId, PointerLocation},
    },
    prelude::*,
    window::{PrimaryWindow, WindowRef},
};

use super::{
    Cell, CellWidth, GlyphFonts, GridFont, GridStack, LayerBounds, LayerEffect, LayerOffset,
    MapView, TerminalGrid, effects::EffectHiding, layer_bounds::LayerClips,
};
use crate::save_support::SaveStateAppExt;

/// The position of `world_point` on a layer, in pixels from the layer's top-left corner, with y
/// growing downward.
///
/// The layer's `GlobalTransform` is the corner, and its scale and rotation are honored: a layer
/// scaled by 2 reports half the pixels. A transform that cannot be inverted gives NaN, which
/// [`cell_at_layer_point`] treats as outside.
///
/// This is flat 2D math: the point is taken to lie at the layer's own z, which is right for a layer
/// that faces the camera. The picking backend and [`GridPointer`]'s layer methods instead
/// intersect the camera ray with the layer's plane, so they also handle tilted layers.
pub fn layer_point_from_world(grid_transform: &GlobalTransform, world_point: Vec2) -> Vec2 {
    layer_point_at_position(
        grid_transform,
        world_point.extend(grid_transform.translation().z),
    )
}

/// The position of a world `position` on a layer, in pixels from the layer's top-left corner, with
/// y growing downward. A position off the layer's plane is projected along the layer's own z axis.
fn layer_point_at_position(grid_transform: &GlobalTransform, position: Vec3) -> Vec2 {
    let local = grid_transform.affine().inverse().transform_point3(position);
    Vec2::new(local.x, -local.y)
}

/// The point from [`layer_point_from_world`] measured from the corner of the layer's drawing
/// instead of the layer's own corner, for a layer whose drawing sits at `offset` pixels (x right,
/// y down, see [`LayerOffset`]). Zero offset changes nothing.
pub(crate) fn point_on_drawing(layer_point: Vec2, offset: Vec2) -> Vec2 {
    layer_point - offset
}

/// The cell that holds `point_on_layer` in a layer of `width` by `height` cells of `cell_size`
/// pixels, or `None` outside the layer, for a negative or NaN point, or for an empty cell size.
///
/// `point_on_layer` is in pixels with its origin at the layer's top-left corner and y down, as
/// [`layer_point_from_world`] gives it.
pub fn cell_at_layer_point(
    point_on_layer: Vec2,
    cell_size: UVec2,
    width: u32,
    height: u32,
) -> Option<IVec2> {
    if point_on_layer.is_nan() || cell_size.x == 0 || cell_size.y == 0 {
        return None;
    }
    let cells = point_on_layer / cell_size.as_vec2();
    if cells.x < 0.0 || cells.y < 0.0 {
        return None;
    }
    // Float casts saturate, so a huge point gives a huge cell that the size check rejects.
    let cell = cells.floor().as_ivec2();
    let is_inside = u32::try_from(cell.x).is_ok_and(|column| column < width)
        && u32::try_from(cell.y).is_ok_and(|row| row < height);
    is_inside.then_some(cell)
}

/// Whether `cell` draws anything: a glyph other than a space, or a background that is not fully
/// transparent.
fn cell_draws_something(cell: &Cell) -> bool {
    cell.glyph() != ' ' || cell.background().alpha() > 0.0
}

/// The cell of `grid` under `layer_point` (pixels from the layer's corner, y down) when that cell
/// draws something. `offset` is the layer's [`LayerOffset`] in pixels.
fn drawn_cell_at(
    grid: &TerminalGrid,
    offset: Vec2,
    cell_size: UVec2,
    layer_point: Vec2,
) -> Option<IVec2> {
    let cell = cell_at_layer_point(
        point_on_drawing(layer_point, offset),
        cell_size,
        grid.width(),
        grid.height(),
    )?;
    let lead_cell = wide_lead_cell(grid, cell);
    // A wide glyph draws across its lead and its continuation, so either half counts as drawn.
    let draws = grid.get(lead_cell).is_some_and(cell_draws_something)
        || grid.get(cell).is_some_and(cell_draws_something);
    draws.then_some(lead_cell)
}

/// The cell of `grid` under `layer_point`, drawn or not, as the lead cell of a wide character. It
/// is the hit rule of a layer with [`PickEmptyCells`].
fn any_cell_at(
    grid: &TerminalGrid,
    offset: Vec2,
    cell_size: UVec2,
    layer_point: Vec2,
) -> Option<IVec2> {
    let cell = cell_at_layer_point(
        point_on_drawing(layer_point, offset),
        cell_size,
        grid.width(),
        grid.height(),
    )?;
    Some(wide_lead_cell(grid, cell))
}

/// Marks a layer that every cell inside its bounds hits, even a space on a transparent
/// background.
///
/// Without it, a layer is hit only where a cell draws something. Put it on a board whose empty
/// squares should still be clickable. The hit still respects [`LayerBounds`], [`LayerOffset`],
/// visibility, and [`Pickable`], and a point outside the grid never hits.
///
/// Take care: a layer with this marker blocks every layer below it inside its bounds, because
/// every cell now counts as drawn. To let clicks pass through to the layers below as well, give
/// it a `Pickable` that does not block. On an [`OverlayLayer`] this marker has no effect, because
/// the layer is ignored anyway.
///
/// ```ignore
/// // A board whose empty squares are clickable, under a highlight layer that never blocks.
/// commands.spawn((board_grid, GridFont::SAIKSISTT_16X16, PickEmptyCells, ChildOf(stack)));
/// commands.spawn((OverlayLayer, highlight_grid, GridFont::SAIKSISTT_16X16, ChildOf(stack)));
///
/// // The same board, but clicks also reach the layers below it.
/// commands.spawn((
///     board_grid,
///     GridFont::SAIKSISTT_16X16,
///     PickEmptyCells,
///     Pickable { should_block_lower: false, is_hoverable: true },
/// ));
/// ```
#[derive(Component, Reflect, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[reflect(Component, Default)]
pub struct PickEmptyCells;

/// Marks a layer drawn over a board for highlights, tints, or tooltips. It never receives pointer
/// hits, so clicks and hovers go through to the layers below.
///
/// To tint the cells of a board, use [`HighlightLayer`](super::HighlightLayer): one component
/// that makes an overlay layer matching the board's size, font, and place, with no grid to build.
/// Add `OverlayLayer` yourself for other overlays, such as tooltips.
///
/// An explicit `Pickable` on the layer does not change that, and neither does [`PickEmptyCells`].
/// The marker requires `Pickable::IGNORE`, so Bevy's other picking backends and hover skip the
/// layer too. Removing the marker makes the layer pickable again by its `Pickable`, but the
/// required `Pickable::IGNORE` stays on the entity, so set `Pickable` back yourself when you
/// remove it.
///
/// ```ignore
/// // A board with clickable empty squares, and a highlight layer over it that never blocks.
/// commands.spawn((board_grid, GridFont::SAIKSISTT_16X16, PickEmptyCells, ChildOf(stack)));
/// commands.spawn((OverlayLayer, highlight_grid, GridFont::SAIKSISTT_16X16, ChildOf(stack)));
/// ```
#[derive(Component, Reflect, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[reflect(Component, Default)]
#[require(Pickable = Pickable::IGNORE)]
pub struct OverlayLayer;

/// `cell`, or the lead cell to its left when `cell` is the continuation of a wide character, so a
/// click on either half of a wide glyph reports the same cell. A continuation with no lead on its
/// left (at column 0, or a stale one) is its own cell.
fn wide_lead_cell(grid: &TerminalGrid, cell: IVec2) -> IVec2 {
    let is_continuation = grid
        .get(cell)
        .is_some_and(|stored| stored.width() == CellWidth::WideContinuation);
    let left = IVec2::new(cell.x - 1, cell.y);
    let has_lead = cell.x > 0
        && grid
            .get(left)
            .is_some_and(|stored| stored.width() == CellWidth::WideLead);
    if is_continuation && has_lead {
        left
    } else {
        cell
    }
}

/// What a layer does at a point where it draws something and is not ignored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LayerContact {
    cell: IVec2,
    /// Whether the layer is hit. A layer that only blocks is not.
    is_hoverable: bool,
    blocks_lower: bool,
}

/// What the hit rule reads from one layer.
#[derive(QueryData)]
struct HitLayer {
    entity: Entity,
    parent: Option<&'static ChildOf>,
    transform: &'static GlobalTransform,
    grid: &'static TerminalGrid,
    font: &'static GridFont,
    pickable: Option<&'static Pickable>,
    offset: Option<&'static LayerOffset>,
    effect: Option<&'static LayerEffect>,
    bounds: Option<&'static LayerBounds>,
    picks_empty_cells: Has<PickEmptyCells>,
    is_overlay: Has<OverlayLayer>,
}

/// The deepest chain of ancestors [`LayerVisibility`] follows; deeper counts as visible, which
/// also ends a parent cycle.
const MAXIMUM_VISIBILITY_DEPTH: usize = 64;

/// Decides visibility from `Visibility` on a layer and its ancestors, not from
/// `InheritedVisibility`, which is rebuilt in `PostUpdate` and reads false right after a
/// savestate load.
///
/// It follows Bevy's rule: `Hidden` hides, `Visible` shows whatever the parent is, `Inherited`
/// takes the parent's result, and an entity without a parent or without `Visibility` counts as
/// visible.
#[derive(SystemParam)]
struct LayerVisibility<'w, 's> {
    nodes: Query<'w, 's, (&'static Visibility, Option<&'static ChildOf>)>,
}

impl LayerVisibility<'_, '_> {
    fn is_visible(&self, entity: Entity) -> bool {
        let mut current = entity;
        for _ in 0..MAXIMUM_VISIBILITY_DEPTH {
            let Ok((visibility, parent)) = self.nodes.get(current) else {
                return true;
            };
            match (visibility, parent) {
                (Visibility::Hidden, _) => return false,
                (Visibility::Visible, _) | (Visibility::Inherited, None) => return true,
                (Visibility::Inherited, Some(parent)) => current = parent.parent(),
            }
        }
        true
    }
}

impl HitLayerItem<'_, '_> {
    /// How the layer takes part at `layer_point` (pixels from its corner, y down), or `None` when
    /// it is hidden, ignored, draws nothing there, its effects make it fully transparent, its
    /// font is not loaded, or `world_position` (where the ray crosses the layer) lies outside the
    /// layer's [`LayerBounds`] clip.
    fn contact_at(
        &self,
        visibility: &LayerVisibility,
        effect_hiding: &EffectHiding,
        fonts: &GlyphFonts,
        clips: &LayerClips,
        layer_point: Vec2,
        world_position: Vec3,
    ) -> Option<LayerContact> {
        if !visibility.is_visible(self.entity)
            || effect_hiding.hides_layer(self.effect, self.parent)
        {
            return None;
        }
        // A clip that cannot be known yet (font not loaded) draws unclipped, so it picks that way.
        let clip = self
            .bounds
            .and_then(|bounds| clips.clip_for(self.entity, bounds));
        if clip.is_some_and(|clip| !clip.contains(world_position)) {
            return None;
        }
        if self.is_overlay {
            return None;
        }
        let pickable = self.pickable.copied().unwrap_or_default();
        if !pickable.is_hoverable && !pickable.should_block_lower {
            return None;
        }
        let cell_size = fonts.get(self.font)?.cell_size();
        let offset = self
            .offset
            .map_or(Vec2::ZERO, LayerOffset::effective_pixels);
        let cell = if self.picks_empty_cells {
            any_cell_at(self.grid, offset, cell_size, layer_point)?
        } else {
            drawn_cell_at(self.grid, offset, cell_size, layer_point)?
        };
        Some(LayerContact {
            cell,
            is_hoverable: pickable.is_hoverable,
            blocks_lower: pickable.should_block_lower,
        })
    }
}

/// What placing a point on a layer reads from it, whether or not the layer is pickable.
type LayerGeometry = (
    &'static GlobalTransform,
    &'static TerminalGrid,
    &'static GridFont,
    Option<&'static LayerOffset>,
);

/// The grid layers of stacks.
#[derive(SystemParam)]
struct StackLayers<'w, 's> {
    stacks: Query<'w, 's, &'static Children, With<GridStack>>,
    terminal_grids: Query<'w, 's, (), With<TerminalGrid>>,
}

impl StackLayers<'_, '_> {
    /// The grid layers of `stack`, bottom first. Children without a grid are skipped.
    fn layers(&self, stack: Entity) -> Option<impl Iterator<Item = Entity>> {
        let children = self.stacks.get(stack).ok()?;
        Some(
            children
                .iter()
                .filter(move |&child| self.terminal_grids.contains(child)),
        )
    }

    /// The stack that holds `layer` and its index there, or `None` for a grid outside any stack.
    fn position_of(&self, layer: Entity, parent: Option<&ChildOf>) -> Option<(Entity, usize)> {
        let stack = parent?.parent();
        let index = self
            .layers(stack)?
            .position(|candidate| candidate == layer)?;
        Some((stack, index))
    }
}

/// The layer a point hit and the cell on it. The base grid of a [`Terminal`](super::Terminal) is
/// not one of its stack's grid layers, so [`GridPointer::topmost_layer_at`] never returns it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct LayerHit {
    /// The layer's `TerminalGrid` entity.
    pub layer: Entity,
    /// The layer's position among the stack's grid layers, 0 for the bottom. The base grid of a
    /// [`Terminal`](super::Terminal) is not counted: index 0 is its first panel.
    pub layer_index: usize,
    /// The cell under the point, in the layer's own cells.
    pub cell: IVec2,
}

/// Turns viewport points into points and cells on grid layers. A viewport point is in logical
/// window pixels with its origin at the top-left and y down.
///
/// With several cameras it follows Bevy's picking: the cameras that count are the active
/// `Camera2d` cameras that draw to the primary window and whose viewport contains the viewport
/// point (a camera without a viewport covers the whole window), best first by `Camera::order`.
/// Equal orders go by entity, which is arbitrary but stable within a run. [`Self::world_point`]
/// and [`Self::layer_point`] use only the top camera. The other layer methods try the cameras
/// from the top down and return the first result, because the picking backend also hits a lower
/// camera's layers where the top camera's layers are not hit. Inactive cameras and cameras that
/// render to an image or another window are not considered. With no such camera every method
/// returns `None` or `false`.
///
/// A method also returns `None` or `false` when the camera cannot convert the point yet, when its
/// projection is not orthographic, when the layer or its font is missing, or when the point is
/// outside the layer.
///
/// The `main_pointer` methods ([`Self::main_pointer_position`],
/// [`Self::cell_under_main_pointer`], [`Self::map_cell_under_main_pointer`], and
/// [`Self::topmost_layer_under_main_pointer`]) find the point themselves, so a caller does not
/// query Bevy's pointers. Only pointers on the primary window count. A touch beats the mouse, and
/// among several touches the lowest touch id wins. Without a touch the mouse is the main pointer.
/// They give `None` while no pointer is on the primary window.
///
/// ```ignore
/// fn show_tooltip(pointer: GridPointer, map: Single<Entity, With<MapLayer>>) {
///     if let Some(cell) = pointer.cell_under_main_pointer(*map) {
///         // Describe whatever stands on `cell`.
///     }
/// }
/// ```
///
/// The layer methods ([`Self::layer_point`], [`Self::cell_at`], [`Self::map_cell_at`],
/// [`Self::is_pickable_at`], and [`Self::topmost_layer_at`]) cast the camera's ray through the
/// viewport point and meet it with each layer's plane, exactly like the picking backend. A tilted
/// layer gives the point the ray really crosses, and a layer seen edge-on or outside the camera's
/// near to far range gives `None` or `false`. The grid's width and height are read on every call,
/// so resized grids are always current.
#[derive(SystemParam)]
pub struct GridPointer<'w, 's> {
    cameras: Query<
        'w,
        's,
        (
            Entity,
            &'static Camera,
            &'static RenderTarget,
            &'static GlobalTransform,
            &'static Projection,
        ),
        With<Camera2d>,
    >,
    primary_window: Query<'w, 's, Entity, With<PrimaryWindow>>,
    pointers: Query<'w, 's, (&'static PointerId, &'static PointerLocation)>,
    geometry: Query<'w, 's, LayerGeometry>,
    map_views: Query<'w, 's, &'static MapView>,
    layers: Query<'w, 's, HitLayer>,
    visibility: LayerVisibility<'w, 's>,
    effect_hiding: EffectHiding<'w, 's>,
    stack_layers: StackLayers<'w, 's>,
    clips: LayerClips<'w, 's>,
    fonts: Res<'w, GlyphFonts>,
}

impl GridPointer<'_, '_> {
    fn draws_to_primary_window(&self, render_target: &RenderTarget) -> bool {
        match render_target {
            RenderTarget::Window(WindowRef::Primary) => true,
            RenderTarget::Window(WindowRef::Entity(window)) => self
                .primary_window
                .single()
                .is_ok_and(|primary| primary == *window),
            _ => false,
        }
    }

    /// The cameras whose viewports hold `viewport_point`, best first: see [`camera_priority`].
    fn window_cameras_at(
        &self,
        viewport_point: Vec2,
    ) -> Vec<(&Camera, &GlobalTransform, &Projection)> {
        let candidates: Vec<_> = self
            .cameras
            .iter()
            .filter(|(_, camera, render_target, _, _)| {
                camera.is_active && self.draws_to_primary_window(render_target)
            })
            .collect();
        camera_priority(
            candidates.iter().map(|(entity, camera, _, _, _)| {
                (*entity, camera.order, camera.logical_viewport_rect())
            }),
            viewport_point,
        )
        .into_iter()
        .map(|index| {
            let (_, camera, _, transform, projection) = candidates[index];
            (camera, transform, projection)
        })
        .collect()
    }

    /// The top camera that holds `viewport_point`.
    fn window_camera(
        &self,
        viewport_point: Vec2,
    ) -> Option<(&Camera, &GlobalTransform, &Projection)> {
        self.window_cameras_at(viewport_point).into_iter().next()
    }

    /// The top camera's ray through `viewport_point`, as the picking backend casts it.
    fn camera_ray(&self, viewport_point: Vec2) -> Option<CameraRay> {
        let (camera, camera_transform, projection) = self.window_camera(viewport_point)?;
        CameraRay::through(camera, camera_transform, projection, viewport_point)
    }

    /// The first result of `find` over the rays of the cameras that hold `viewport_point`, from
    /// the top camera down. The picking backend also reports a lower camera's layers where the top
    /// camera's layers are not hit, so the layer methods fall back the same way.
    fn first_on_rays<T>(
        &self,
        viewport_point: Vec2,
        find: impl Fn(&CameraRay) -> Option<T>,
    ) -> Option<T> {
        self.window_cameras_at(viewport_point).into_iter().find_map(
            |(camera, camera_transform, projection)| {
                let ray = CameraRay::through(camera, camera_transform, projection, viewport_point)?;
                find(&ray)
            },
        )
    }

    /// The viewport point of the main pointer, chosen among the pointers that are on the primary
    /// window: a touch beats the mouse, and the lowest touch id wins among touches.
    ///
    /// It is in logical window pixels with the origin at the top-left, y down, so it goes straight
    /// into [`Self::cell_at`] and the other methods that take a viewport point. `None` while no
    /// pointer is on the primary window.
    ///
    /// Bevy despawns a touch pointer when the finger lifts, so after a tap the main pointer falls
    /// back to the mouse, or to `None` on a phone. A hover tooltip therefore vanishes when the
    /// finger lifts. A tap handler should not poll this later: read the cell on the frame of the
    /// press or release, for example in a `PointerClick` observer with [`Self::cell_at_hit`].
    ///
    /// ```ignore
    /// fn show_position(pointer: GridPointer) {
    ///     if let Some(point) = pointer.main_pointer_position() {
    ///         // `point` is where the mouse or the lowest touch is.
    ///     }
    /// }
    /// ```
    pub fn main_pointer_position(&self) -> Option<Vec2> {
        let primary = self.primary_window.single().ok()?;
        let primary_target = RenderTarget::Window(WindowRef::Primary).normalize(Some(primary))?;
        main_pointer(self.pointers.iter().filter_map(|(id, pointer_location)| {
            let location = pointer_location.location()?;
            (location.target == primary_target).then_some((*id, location.position))
        }))
    }

    /// The cell of `grid` under the main pointer, like [`Self::cell_at`] at
    /// [`Self::main_pointer_position`]. `None` when there is no main pointer or no cell.
    ///
    /// ```ignore
    /// fn hover_cell(pointer: GridPointer, board: Single<Entity, With<BoardLayer>>) {
    ///     if let Some(cell) = pointer.cell_under_main_pointer(*board) {
    ///         // Highlight `cell`, or select it on a tap.
    ///     }
    /// }
    /// ```
    pub fn cell_under_main_pointer(&self, grid: Entity) -> Option<IVec2> {
        self.cell_at(grid, self.main_pointer_position()?)
    }

    /// The map cell of `grid` under the main pointer, like [`Self::map_cell_at`] at
    /// [`Self::main_pointer_position`]. `None` when there is no main pointer, the layer has no
    /// [`MapView`], or no cell is under the pointer.
    ///
    /// ```ignore
    /// fn describe_tile(pointer: GridPointer, map: Single<Entity, With<MapLayer>>) {
    ///     if let Some(tile) = pointer.map_cell_under_main_pointer(*map) {
    ///         // Show what lies at map position `tile`.
    ///     }
    /// }
    /// ```
    pub fn map_cell_under_main_pointer(&self, grid: Entity) -> Option<IVec2> {
        self.map_cell_at(grid, self.main_pointer_position()?)
    }

    /// The highest layer of `stack` hit by the main pointer, like [`Self::topmost_layer_at`] at
    /// [`Self::main_pointer_position`]. `None` when there is no main pointer or no layer is hit.
    ///
    /// ```ignore
    /// fn click_target(pointer: GridPointer, window: Single<Entity, With<MenuStack>>) {
    ///     if let Some(hit) = pointer.topmost_layer_under_main_pointer(*window) {
    ///         // `hit.layer` is the layer and `hit.cell` the cell in it.
    ///     }
    /// }
    /// ```
    pub fn topmost_layer_under_main_pointer(&self, stack: Entity) -> Option<LayerHit> {
        self.topmost_layer_at(stack, self.main_pointer_position()?)
    }

    /// The flat 2D world position under `viewport_point`, ignoring any tilt of layers and the
    /// camera's near and far planes. The layer methods of this type do not use it; they cast the
    /// camera's ray instead.
    pub fn world_point(&self, viewport_point: Vec2) -> Option<Vec2> {
        let (camera, camera_transform, _) = self.window_camera(viewport_point)?;
        camera
            .viewport_to_world_2d(camera_transform, viewport_point)
            .ok()
    }

    /// The position under `viewport_point` on the layer `grid`, in pixels from the corner of the
    /// drawn mesh with y down, where the camera's ray crosses the layer's plane. It may lie outside
    /// the layer. The mesh's corner includes the layer's [`LayerOffset`], so with an offset this
    /// differs from the layer entity's corner. `None` when the ray misses the plane or the
    /// crossing is outside the camera's near to far range.
    pub fn layer_point(&self, grid: Entity, viewport_point: Vec2) -> Option<Vec2> {
        let ray = self.camera_ray(viewport_point)?;
        let (transform, _, _, offset) = self.geometry.get(grid).ok()?;
        let offset = offset.map_or(Vec2::ZERO, LayerOffset::effective_pixels);
        let plane_hit = layer_plane_hit(ray.ray, ray.length, transform)?;
        Some(point_on_drawing(plane_hit.layer_point, offset))
    }

    /// The map cell under `viewport_point` on the layer `grid`, for a layer with a [`MapView`].
    /// `None` when the layer has no map view, the point is outside the layer, or the point cannot
    /// be placed (see [`Self::cell_at`]). A point outside the layer's [`LayerBounds`] clip gives
    /// `None`, so the cells that an offset pushes outside the clip are not reported.
    pub fn map_cell_at(&self, grid: Entity, viewport_point: Vec2) -> Option<IVec2> {
        let view = self.map_views.get(grid).ok()?;
        self.cell_at(grid, viewport_point)
            .map(|cell| view.map_cell(cell))
    }

    /// The cell of `grid` under `viewport_point`, whether or not that cell draws anything. It is
    /// the cell where the camera's ray crosses the layer, so a tilted layer gives the cell the
    /// ray hits, and `None` when the layer is outside the camera's near to far range, seen
    /// edge-on, or the point is outside the layer's [`LayerBounds`] clip.
    ///
    /// On a grid with [`WideCharacters::TwoCells`](super::WideCharacters::TwoCells), a point on
    /// either half of a wide glyph gives the lead (left) cell, so a click on the right half
    /// reports the same cell as a click on the left half.
    pub fn cell_at(&self, grid: Entity, viewport_point: Vec2) -> Option<IVec2> {
        self.first_on_rays(viewport_point, |ray| self.cell_on_ray(grid, ray))
    }

    /// Whether `grid` itself is hit at `viewport_point`: the layer is visible, its `Pickable` is
    /// hoverable, and the cell under the point draws something (any cell inside the bounds when
    /// the layer has [`PickEmptyCells`]; never a layer with [`OverlayLayer`], which ignores the
    /// pointer), found with the camera's ray like the picking backend. Other layers above it are
    /// not considered; use [`Self::topmost_layer_at`] for that.
    pub fn is_pickable_at(&self, grid: Entity, viewport_point: Vec2) -> bool {
        self.first_on_rays(viewport_point, |ray| self.pickable_cell_on_ray(grid, ray))
            .is_some()
    }

    /// The highest layer of `stack` that is hit at `viewport_point`, with each layer's point found
    /// by the camera's ray. A visible layer above it that draws there and blocks lower layers
    /// without being hoverable hides it, so the result is then `None`. The order is the stack's
    /// order, bottom to top, not the depth order of the ray's crossings.
    pub fn topmost_layer_at(&self, stack: Entity, viewport_point: Vec2) -> Option<LayerHit> {
        self.first_on_rays(viewport_point, |ray| self.topmost_layer_on_ray(stack, ray))
    }

    /// The cell of the layer `grid` that a pointer hit reported.
    ///
    /// It uses only `hit.position`, the world point, so it works with a hit from any camera, and
    /// it reads the layer's current transform and size, not the ones at the time of the hit. Call
    /// it in an observer of `PointerClick`, `PointerMove`, or any other pointer event on a layer,
    /// with `event.entity` and `event.hit`. The position is projected along the layer's own z axis,
    /// so a tilted layer gives the cell the ray hit. A hit on either half of a wide glyph (see
    /// [`WideCharacters::TwoCells`](super::WideCharacters::TwoCells)) gives the lead cell.
    pub fn cell_at_hit(&self, grid: Entity, hit: &HitData) -> Option<IVec2> {
        let position = hit.position?;
        self.cell_with(grid, |transform| {
            Some((layer_point_at_position(transform, position), position))
        })
    }

    fn cell_on_ray(&self, grid: Entity, ray: &CameraRay) -> Option<IVec2> {
        self.cell_with(grid, |transform| {
            layer_plane_hit(ray.ray, ray.length, transform)
                .map(|plane_hit| (plane_hit.layer_point, plane_hit.position))
        })
    }

    /// The cell of `grid` under the point that `point` finds from the layer's transform: the
    /// layer point and the world position. `None` when the world position is outside the layer's
    /// [`LayerBounds`] clip.
    fn cell_with(
        &self,
        grid: Entity,
        point: impl FnOnce(&GlobalTransform) -> Option<(Vec2, Vec3)>,
    ) -> Option<IVec2> {
        let (transform, terminal_grid, font, offset) = self.geometry.get(grid).ok()?;
        let (layer_point, world_position) = point(transform)?;
        let clip = self
            .layers
            .get(grid)
            .ok()
            .and_then(|layer| layer.bounds)
            .and_then(|bounds| self.clips.clip_for(grid, bounds));
        if clip.is_some_and(|clip| !clip.contains(world_position)) {
            return None;
        }
        let cell_size = self.fonts.get(font)?.cell_size();
        let offset = offset.map_or(Vec2::ZERO, LayerOffset::effective_pixels);
        cell_at_layer_point(
            point_on_drawing(layer_point, offset),
            cell_size,
            terminal_grid.width(),
            terminal_grid.height(),
        )
        .map(|cell| wide_lead_cell(terminal_grid, cell))
    }

    fn contact_on_ray(&self, grid: Entity, ray: &CameraRay) -> Option<LayerContact> {
        let layer = self.layers.get(grid).ok()?;
        let plane_hit = layer_plane_hit(ray.ray, ray.length, layer.transform)?;
        layer.contact_at(
            &self.visibility,
            &self.effect_hiding,
            &self.fonts,
            &self.clips,
            plane_hit.layer_point,
            plane_hit.position,
        )
    }

    fn pickable_cell_on_ray(&self, grid: Entity, ray: &CameraRay) -> Option<IVec2> {
        self.contact_on_ray(grid, ray)
            .filter(|contact| contact.is_hoverable)
            .map(|contact| contact.cell)
    }

    fn topmost_layer_on_ray(&self, stack: Entity, ray: &CameraRay) -> Option<LayerHit> {
        self.stack_layers
            .layers(stack)?
            .enumerate()
            .fold(None, |topmost, (layer_index, layer)| {
                match self.contact_on_ray(layer, ray) {
                    None => topmost,
                    Some(contact) if contact.is_hoverable => Some(LayerHit {
                        layer,
                        layer_index,
                        cell: contact.cell,
                    }),
                    // Draws there and blocks without being hit: nothing below shows through.
                    Some(_) => None,
                }
            })
    }
}

/// The positions in `cameras` of the cameras whose logical viewport contains `viewport_point`,
/// best first: the highest order, and for equal orders the lower entity (arbitrary, but stable
/// within a run). A camera whose viewport is not known yet (`None`) is left out.
fn camera_priority(
    cameras: impl IntoIterator<Item = (Entity, isize, Option<Rect>)>,
    viewport_point: Vec2,
) -> Vec<usize> {
    let mut holding: Vec<(usize, Entity, isize)> = cameras
        .into_iter()
        .enumerate()
        .filter(|(_, (_, _, viewport))| viewport.is_some_and(|rect| rect.contains(viewport_point)))
        .map(|(index, (entity, order, _))| (index, entity, order))
        .collect();
    holding.sort_by_key(|&(_, entity, order)| (Reverse(order), entity));
    holding.into_iter().map(|(index, _, _)| index).collect()
}

/// The value of the main pointer among `pointers`, each a pointer id with a value (its position).
/// A touch beats the mouse, the lowest touch id wins among touches, the mouse beats any custom
/// pointer, and custom pointers go by their order in `pointers`.
fn main_pointer<T>(pointers: impl IntoIterator<Item = (PointerId, T)>) -> Option<T> {
    pointers
        .into_iter()
        .min_by_key(|(id, _)| match id {
            PointerId::Touch(touch_id) => (0, *touch_id),
            PointerId::Mouse => (1, 0),
            PointerId::Custom(_) => (2, 0),
        })
        .map(|(_, value)| value)
}

/// A camera's ray through a viewport point, and where it ends.
struct CameraRay {
    /// Starts on the camera's near plane.
    ray: Ray3d,
    near: f32,
    /// From the near plane to the far plane.
    length: f32,
}

impl CameraRay {
    /// The ray of `camera` through `viewport_point`, or `None` for a non-orthographic projection
    /// or a camera that cannot convert the point yet (it has no size or matrix until its first
    /// update).
    fn through(
        camera: &Camera,
        camera_transform: &GlobalTransform,
        projection: &Projection,
        viewport_point: Vec2,
    ) -> Option<Self> {
        let Projection::Orthographic(orthographic) = projection else {
            return None;
        };
        let ray = camera
            .viewport_to_world(camera_transform, viewport_point)
            .ok()?;
        Some(Self {
            ray,
            near: orthographic.near,
            length: orthographic.far - orthographic.near,
        })
    }
}

/// A ray closer to parallel with a layer's plane than this (the ratio of the ray's local z change
/// to its local length, which is the cosine of the angle to the layer's z axis) misses the layer,
/// which is seen edge-on.
const MINIMUM_RAY_ALIGNMENT: f32 = 1e-6;

/// Where a camera ray meets a layer's plane.
struct LayerPlaneHit {
    position: Vec3,
    /// In pixels from the layer's corner, y down.
    layer_point: Vec2,
}

/// Where `ray` meets the plane of the layer at `layer_transform` (its local z = 0 plane), or `None`
/// when the ray is parallel to the plane or the hit lies farther than `length` along the ray. The
/// ray starts on the camera's near plane and `length` reaches its far plane, like the segment of
/// Bevy's sprite backend, so layers outside the camera's range are missed.
fn layer_plane_hit(
    ray: Ray3d,
    length: f32,
    layer_transform: &GlobalTransform,
) -> Option<LayerPlaneHit> {
    // Local space, not a world-space normal: under a sheared transform (non-uniform scale below a
    // rotation) the transformed z axis is not perpendicular to the layer's x and y axes.
    let affine = layer_transform.affine();
    let to_local = affine.inverse();
    let start = to_local.transform_point3(ray.origin);
    let end = to_local.transform_point3(ray.get_point(length));
    let local_segment = end - start;
    if local_segment.z.abs() < MINIMUM_RAY_ALIGNMENT * local_segment.length() {
        return None;
    }
    let fraction = start.z / (start.z - end.z);
    if !(0.0..=1.0).contains(&fraction) {
        return None;
    }
    let local_hit = start.lerp(end, fraction).with_z(0.0);
    Some(LayerPlaneHit {
        position: affine.transform_point3(local_hit),
        layer_point: Vec2::new(local_hit.x, -local_hit.y),
    })
}

/// The hit of a layer at world `position` seen by `camera_transform`. The depth counts from the
/// camera's near plane like Bevy's sprite backend, so a layer nearer the camera has less depth.
fn hit_data(
    camera: Entity,
    camera_transform: &GlobalTransform,
    near: f32,
    layer_transform: &GlobalTransform,
    position: Vec3,
) -> HitData {
    let in_camera = camera_transform
        .affine()
        .inverse()
        .transform_point3(position);
    HitData::new(
        camera,
        -near - in_camera.z,
        Some(position),
        Some(*layer_transform.back()),
    )
}

/// The camera a pointer is seen through.
struct PickingView<'a> {
    entity: Entity,
    transform: &'a GlobalTransform,
    near: f32,
    /// From the pointer, starting on the near plane.
    ray: Ray3d,
    /// From the near plane to the far plane.
    ray_length: f32,
}

/// A layer under the pointer, before ordering.
struct Candidate {
    entity: Entity,
    hit: HitData,
    contact: LayerContact,
    /// The stack and the reversed layer index, so a higher layer sorts first within a stack.
    stack_key: Option<(Entity, Reverse<usize>)>,
}

/// Nearest first. Equal depths fall back to the layer index within a stack, then to the entity, so
/// the order is total and stable within a run.
fn nearer_first(first: &Candidate, second: &Candidate) -> Ordering {
    first
        .hit
        .depth
        .total_cmp(&second.hit.depth)
        .then_with(|| first.stack_key.cmp(&second.stack_key))
        .then_with(|| first.entity.cmp(&second.entity))
}

/// Everything the backend reads to decide which layers lie under a point.
#[derive(SystemParam)]
struct PickableGridLayers<'w, 's> {
    layers: Query<'w, 's, HitLayer>,
    visibility: LayerVisibility<'w, 's>,
    effect_hiding: EffectHiding<'w, 's>,
    stack_layers: StackLayers<'w, 's>,
    clips: LayerClips<'w, 's>,
    fonts: Res<'w, GlyphFonts>,
}

/// The layers the view's ray hits, nearest first, stopping after the first layer that blocks the
/// ones below it. A layer that only blocks is in the list too, so it also blocks sprites, UI, and
/// meshes of other backends; Bevy's hover map skips it as not hoverable but still stops there.
fn picks_at(view: &PickingView, grid_layers: &PickableGridLayers) -> Vec<(Entity, HitData)> {
    let stack_layers = &grid_layers.stack_layers;
    let mut candidates: Vec<Candidate> = grid_layers
        .layers
        .iter()
        .filter_map(|layer| {
            let plane_hit = layer_plane_hit(view.ray, view.ray_length, layer.transform)?;
            let contact = layer.contact_at(
                &grid_layers.visibility,
                &grid_layers.effect_hiding,
                &grid_layers.fonts,
                &grid_layers.clips,
                plane_hit.layer_point,
                plane_hit.position,
            )?;
            let hit = hit_data(
                view.entity,
                view.transform,
                view.near,
                layer.transform,
                plane_hit.position,
            );
            let stack_key = stack_layers
                .position_of(layer.entity, layer.parent)
                .map(|(stack, index)| (stack, Reverse(index)));
            Some(Candidate {
                entity: layer.entity,
                hit,
                contact,
                stack_key,
            })
        })
        .collect();
    candidates.sort_by(nearer_first);
    let mut picks = Vec::new();
    for candidate in candidates {
        let blocks_lower = candidate.contact.blocks_lower;
        picks.push((candidate.entity, candidate.hit));
        if blocks_lower {
            break;
        }
    }
    picks
}

/// What the backend reads from each 2D camera.
type PickingCameraData = (
    Entity,
    &'static Camera,
    &'static RenderTarget,
    &'static GlobalTransform,
    &'static Projection,
);

/// Sends the layers under every pointer to `bevy_picking`.
fn pick_grid_layers(
    pointers: Query<(&PointerId, &PointerLocation)>,
    cameras: Query<PickingCameraData, With<Camera2d>>,
    primary_window: Query<Entity, With<PrimaryWindow>>,
    grid_layers: PickableGridLayers,
    mut pointer_hits: MessageWriter<PointerHits>,
) {
    for (pointer_id, pointer_location) in &pointers {
        // A pointer without a location is not on any window, which is normal for an idle one.
        let Some(location) = pointer_location.location() else {
            continue;
        };
        for (entity, camera, render_target, transform, projection) in &cameras {
            if !camera.is_active || !location.is_in_viewport(camera, render_target, &primary_window)
            {
                continue;
            }
            let Some(camera_ray) =
                CameraRay::through(camera, transform, projection, location.position)
            else {
                continue;
            };
            let view = PickingView {
                entity,
                transform,
                near: camera_ray.near,
                ray: camera_ray.ray,
                ray_length: camera_ray.length,
            };
            let picks = picks_at(&view, &grid_layers);
            if !picks.is_empty() {
                pointer_hits.write(PointerHits::new(*pointer_id, picks, camera.order as f32));
            }
        }
    }
}

/// Adds the picking backend, and saves `Pickable` so an ignored layer stays ignored in a
/// savestate. The backend only runs when the picking plugins are in the app.
pub(super) fn add_picking_systems(app: &mut App) {
    app.register_saved_component::<Pickable>()
        .register_saved_component::<OverlayLayer>()
        .register_saved_component::<PickEmptyCells>()
        .add_plugins(super::cell_pointer::add_cell_pointer_systems)
        .add_systems(
            PreUpdate,
            pick_grid_layers
                .in_set(PickingSystems::Backend)
                .run_if(resource_exists::<Messages<PointerHits>>),
        );
}

#[cfg(test)]
pub(super) mod tests {
    use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, FRAC_PI_6};

    use bevy::{
        camera::{OrthographicProjection, RenderTargetInfo},
        ecs::system::RunSystemOnce,
    };

    use super::*;
    use crate::terminal::{
        GridCanvas, StackCellFont,
        font::{GlyphAtlasSettings, load_glyph_fonts},
        font_atlas::FontAtlases,
        glyph_generator::GeneratedFontRegistrations,
        glyph_sheet::GlyphSheetRegistrations,
    };

    const CELL_SIZE: UVec2 = UVec2::new(8, 16);
    const BLOCKS_WITHOUT_HIT: Pickable = Pickable {
        should_block_lower: true,
        is_hoverable: false,
    };
    const HIT_WITHOUT_BLOCKING: Pickable = Pickable {
        should_block_lower: false,
        is_hoverable: true,
    };

    fn assert_close(actual: Vec2, expected: Vec2) {
        assert!(
            actual.abs_diff_eq(expected, 1e-3),
            "{actual} is not {expected}"
        );
    }

    fn plain_cell(glyph: char, background: Color) -> Cell {
        Cell::new(glyph, Color::WHITE, background)
    }

    fn empty_canvas() -> GridCanvas {
        GridCanvas::new(4, 3, plain_cell(' ', Color::NONE))
    }

    pub(crate) fn filled_canvas() -> GridCanvas {
        GridCanvas::new(4, 3, plain_cell(' ', Color::BLACK))
    }

    /// The world point at the middle of cell `x`, `y` of a layer whose corner is the origin.
    pub(crate) fn cell_center(x: u32, y: u32) -> Vec2 {
        Vec2::new((x as f32 + 0.5) * 8.0, -(y as f32 + 0.5) * 16.0)
    }

    /// The middle of cell `x`, `y` as pixels from the layer's corner, y down.
    fn cell_corner_point(x: u32, y: u32) -> Vec2 {
        let world_point = cell_center(x, y);
        layer_point_from_world(&GlobalTransform::default(), world_point)
    }

    pub(crate) fn world_with_fonts() -> World {
        let mut world = World::new();
        world.init_resource::<GlyphFonts>();
        world.init_resource::<FontAtlases>();
        world.init_resource::<GlyphAtlasSettings>();
        world.init_resource::<GlyphSheetRegistrations>();
        world.init_resource::<GeneratedFontRegistrations>();
        world.init_resource::<Assets<Image>>();
        world.init_resource::<crate::terminal::font::FontLoadQueue>();
        world.init_resource::<crate::terminal::font::AtlasPlan>();
        world.init_resource::<crate::terminal::ScreenEffect>();
        world.run_system_once(load_glyph_fonts).unwrap();
        world
    }

    pub(crate) fn spawn_layer(
        world: &mut World,
        stack: Entity,
        canvas: GridCanvas,
        visibility: InheritedVisibility,
        pickable: Option<Pickable>,
    ) -> Entity {
        let own_visibility = if visibility.get() {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
        let mut layer = world.spawn((
            TerminalGrid::from(canvas),
            GridFont::SAIKSISTT_8X16,
            GlobalTransform::default(),
            own_visibility,
            ChildOf(stack),
        ));
        if let Some(pickable) = pickable {
            layer.insert(pickable);
        }
        layer.id()
    }

    /// A 1280 by 720 window camera at the origin, so viewport point (640, 360) is world (0, 0).
    fn spawn_sized_camera(world: &mut World) -> Entity {
        let mut camera = Camera::default();
        camera.computed.target_info = Some(RenderTargetInfo {
            physical_size: UVec2::new(1280, 720),
            scale_factor: 1.0,
        });
        let mut projection = Projection::Orthographic(OrthographicProjection::default_2d());
        projection.update(1280.0, 720.0);
        camera.computed.clip_from_view = projection.get_clip_from_view();
        world
            .spawn((Camera2d, camera, projection, GlobalTransform::default()))
            .id()
    }

    fn center_world_point(world: &mut World) -> Option<Vec2> {
        world
            .run_system_once(|pointer: GridPointer| pointer.world_point(Vec2::new(640.0, 360.0)))
            .unwrap()
    }

    #[test]
    fn a_camera_targeting_another_window_entity_is_not_counted() {
        let mut world = world_with_fonts();
        world.spawn(PrimaryWindow);
        let other_window = world.spawn_empty().id();
        let camera = spawn_sized_camera(&mut world);
        world
            .entity_mut(camera)
            .insert(RenderTarget::Window(WindowRef::Entity(other_window)));
        assert_eq!(center_world_point(&mut world), None);
    }

    #[test]
    fn a_camera_targeting_the_primary_window_entity_is_counted() {
        let mut world = world_with_fonts();
        let primary_window = world.spawn(PrimaryWindow).id();
        let camera = spawn_sized_camera(&mut world);
        world
            .entity_mut(camera)
            .insert(RenderTarget::Window(WindowRef::Entity(primary_window)));
        assert_close(center_world_point(&mut world).unwrap(), Vec2::ZERO);
    }

    const NEAR: f32 = -1000.0;
    const FAR: f32 = 1000.0;

    /// The ray of a camera at the origin looking down -z, through world `point`, starting on the
    /// near plane.
    fn ray_through(point: Vec2) -> Ray3d {
        Ray3d::new(point.extend(-NEAR), Dir3::NEG_Z)
    }

    fn camera_ray_through(point: Vec2) -> CameraRay {
        CameraRay {
            ray: ray_through(point),
            near: NEAR,
            length: FAR - NEAR,
        }
    }

    /// The layers `picks_at` reports at `point` for a camera at the origin, nearest first.
    fn picked_layers(world: &mut World, point: Vec2) -> Vec<Entity> {
        picked_layers_along(world, ray_through(point))
    }

    fn picked_layers_along(world: &mut World, ray: Ray3d) -> Vec<Entity> {
        world
            .run_system_once(move |grid_layers: PickableGridLayers| {
                let camera_transform = GlobalTransform::default();
                let view = PickingView {
                    entity: Entity::PLACEHOLDER,
                    transform: &camera_transform,
                    near: NEAR,
                    ray,
                    ray_length: FAR - NEAR,
                };
                picks_at(&view, &grid_layers)
                    .into_iter()
                    .map(|(entity, _)| entity)
                    .collect::<Vec<_>>()
            })
            .unwrap()
    }

    #[test]
    fn points_map_to_cells_below_and_right_of_the_corner() {
        let transform = GlobalTransform::from_translation(Vec3::new(-264.0, 340.0, 0.0));
        let cell_at = |world_point| {
            cell_at_layer_point(
                layer_point_from_world(&transform, world_point),
                CELL_SIZE,
                66,
                10,
            )
        };
        assert_eq!(cell_at(Vec2::new(-255.0, 323.0)), Some(IVec2::new(1, 1)));
        assert_eq!(cell_at(Vec2::new(-265.0, 330.0)), None);
        assert_eq!(cell_at(Vec2::new(-250.0, 341.0)), None);
        assert_eq!(cell_at(Vec2::new(-250.0, 100.0)), None);
    }

    #[test]
    fn a_scaled_layer_reports_unscaled_pixels() {
        let transform = GlobalTransform::from(
            Transform::from_xyz(100.0, 50.0, 0.0).with_scale(Vec3::splat(2.0)),
        );
        let point = layer_point_from_world(&transform, Vec2::new(120.0, 14.0));
        assert_close(point, Vec2::new(10.0, 18.0));
        assert_eq!(
            cell_at_layer_point(point, CELL_SIZE, 4, 3),
            Some(IVec2::new(1, 1))
        );
    }

    #[test]
    fn a_rotated_layer_follows_its_own_axes() {
        let transform = GlobalTransform::from(
            Transform::from_xyz(10.0, 10.0, 0.0).with_rotation(Quat::from_rotation_z(FRAC_PI_2)),
        );
        // A quarter turn counterclockwise: the layer's rows now run along world +x.
        let point = layer_point_from_world(&transform, Vec2::new(18.0, 38.0));
        assert_close(point, Vec2::new(28.0, 8.0));
        assert_eq!(
            cell_at_layer_point(point, CELL_SIZE, 10, 5),
            Some(IVec2::new(3, 0))
        );
        let above_the_layer = layer_point_from_world(&transform, Vec2::new(2.0, 38.0));
        assert_eq!(cell_at_layer_point(above_the_layer, CELL_SIZE, 10, 5), None);
    }

    #[test]
    fn cells_stop_exactly_at_the_layer_edges() {
        let cell_at = |point_on_layer| cell_at_layer_point(point_on_layer, CELL_SIZE, 10, 5);
        assert_eq!(cell_at(Vec2::ZERO), Some(IVec2::ZERO));
        assert_eq!(cell_at(Vec2::new(79.9, 79.9)), Some(IVec2::new(9, 4)));
        assert_eq!(cell_at(Vec2::new(80.0, 0.0)), None);
        assert_eq!(cell_at(Vec2::new(0.0, 80.0)), None);
        assert_eq!(cell_at(Vec2::new(-0.001, 0.0)), None);
        assert_eq!(cell_at(Vec2::new(0.0, -0.001)), None);
    }

    #[test]
    fn unusable_points_and_sizes_are_outside() {
        let point = Vec2::new(4.0, 4.0);
        assert_eq!(cell_at_layer_point(Vec2::NAN, CELL_SIZE, 10, 5), None);
        assert_eq!(
            cell_at_layer_point(Vec2::new(f32::INFINITY, 0.0), CELL_SIZE, 10, 5),
            None
        );
        assert_eq!(
            cell_at_layer_point(Vec2::new(f32::NEG_INFINITY, 0.0), CELL_SIZE, 10, 5),
            None
        );
        assert_eq!(cell_at_layer_point(point, UVec2::new(0, 16), 10, 5), None);
        assert_eq!(cell_at_layer_point(point, CELL_SIZE, 0, 5), None);
    }

    #[test]
    fn a_cell_draws_with_a_glyph_or_a_visible_background() {
        assert!(!cell_draws_something(&plain_cell(' ', Color::NONE)));
        assert!(cell_draws_something(&plain_cell('x', Color::NONE)));
        assert!(cell_draws_something(&plain_cell(' ', Color::BLACK)));
        assert!(cell_draws_something(&plain_cell(
            ' ',
            Color::srgba(1.0, 0.0, 0.0, 0.5)
        )));
    }

    #[test]
    fn a_drawn_cell_needs_a_cell_that_draws() {
        let mut canvas = empty_canvas();
        canvas.set(IVec2::new(1, 1), plain_cell('x', Color::NONE));
        canvas.set(IVec2::new(2, 1), plain_cell(' ', Color::BLACK));
        let grid = TerminalGrid::from(canvas);
        let drawn_at = |x, y| drawn_cell_at(&grid, Vec2::ZERO, CELL_SIZE, cell_corner_point(x, y));
        assert_eq!(drawn_at(1, 1), Some(IVec2::new(1, 1)));
        assert_eq!(drawn_at(2, 1), Some(IVec2::new(2, 1)));
        assert_eq!(drawn_at(0, 0), None);
        assert_eq!(drawn_at(1, 2), None);
        assert_eq!(drawn_at(4, 1), None);
    }

    #[test]
    fn a_click_on_either_half_of_a_wide_glyph_reports_the_lead_column() {
        use crate::terminal::WideCharacters;

        let mut canvas = GridCanvas::new(6, 2, plain_cell(' ', Color::NONE))
            .with_wide_characters(WideCharacters::TwoCells);
        canvas.set(IVec2::new(1, 0), plain_cell('中', Color::NONE));
        canvas.set(IVec2::new(4, 0), plain_cell('x', Color::NONE));
        let grid = TerminalGrid::from(canvas);
        let drawn_at = |x, y| drawn_cell_at(&grid, Vec2::ZERO, CELL_SIZE, cell_corner_point(x, y));
        // The right half is a stored space on a transparent background, but it draws.
        assert_eq!(drawn_at(1, 0), Some(IVec2::new(1, 0)));
        assert_eq!(drawn_at(2, 0), Some(IVec2::new(1, 0)));
        // Narrow cells and empty cells next to the pair are unaffected.
        assert_eq!(drawn_at(0, 0), None);
        assert_eq!(drawn_at(3, 0), None);
        assert_eq!(drawn_at(4, 0), Some(IVec2::new(4, 0)));
        assert_eq!(wide_lead_cell(&grid, IVec2::new(2, 0)), IVec2::new(1, 0));
        assert_eq!(wide_lead_cell(&grid, IVec2::new(4, 0)), IVec2::new(4, 0));
    }

    #[test]
    fn a_one_cell_grid_reports_the_cell_that_was_clicked() {
        let mut canvas = GridCanvas::new(6, 1, plain_cell(' ', Color::NONE));
        canvas.set(IVec2::new(1, 0), plain_cell('中', Color::NONE));
        let grid = TerminalGrid::from(canvas);
        let drawn_at = |x, y| drawn_cell_at(&grid, Vec2::ZERO, CELL_SIZE, cell_corner_point(x, y));
        assert_eq!(drawn_at(1, 0), Some(IVec2::new(1, 0)));
        assert_eq!(drawn_at(2, 0), None);
    }

    #[test]
    fn a_continuation_at_column_zero_has_no_lead() {
        use crate::terminal::WideCharacters;

        let mut canvas = GridCanvas::new(2, 2, plain_cell(' ', Color::NONE))
            .with_wide_characters(WideCharacters::TwoCells);
        // A wide pair at the end of the first row does not fit, so row 1 starts on its own.
        canvas.set(IVec2::new(1, 0), plain_cell('中', Color::NONE));
        let grid = TerminalGrid::from(canvas);
        assert_eq!(wide_lead_cell(&grid, IVec2::new(0, 1)), IVec2::new(0, 1));
        assert_eq!(wide_lead_cell(&grid, IVec2::new(0, 0)), IVec2::new(0, 0));
    }

    #[test]
    fn a_layer_offset_moves_the_cell_the_pointer_finds() {
        let grid = TerminalGrid::from(filled_canvas());
        // The drawing sits 8 pixels right and 16 down, so the pointer over layer cell 1,1 is over
        // drawing cell 0,0, and one pixel left of the drawing is outside.
        let offset = Vec2::new(8.0, 16.0);
        let found = drawn_cell_at(&grid, offset, CELL_SIZE, cell_corner_point(1, 1));
        assert_eq!(found, Some(IVec2::ZERO));
        let left_of_drawing = drawn_cell_at(&grid, offset, CELL_SIZE, cell_corner_point(0, 1));
        assert_eq!(left_of_drawing, None);
        let shifted_left = Vec2::new(-4.0, 0.0);
        let far_column = drawn_cell_at(&grid, shifted_left, CELL_SIZE, cell_corner_point(3, 0));
        assert_eq!(far_column, None);
        assert_close(
            point_on_drawing(Vec2::new(10.0, 20.0), Vec2::new(4.0, -6.0)),
            Vec2::new(6.0, 26.0),
        );
    }

    #[test]
    fn the_topmost_drawn_layer_wins_and_lower_layers_show_through() {
        let mut world = world_with_fonts();
        let stack = world.spawn(GridStack).id();
        let bottom = spawn_layer(
            &mut world,
            stack,
            filled_canvas(),
            InheritedVisibility::VISIBLE,
            None,
        );
        let mut top_canvas = empty_canvas();
        top_canvas.set(IVec2::new(1, 1), plain_cell('x', Color::NONE));
        let top = spawn_layer(
            &mut world,
            stack,
            top_canvas,
            InheritedVisibility::VISIBLE,
            None,
        );
        let (covered, open, outside) = world
            .run_system_once(move |pointer: GridPointer| {
                (
                    pointer.topmost_layer_on_ray(stack, &camera_ray_through(cell_center(1, 1))),
                    pointer.topmost_layer_on_ray(stack, &camera_ray_through(cell_center(2, 2))),
                    pointer.topmost_layer_on_ray(stack, &camera_ray_through(Vec2::new(-5.0, 5.0))),
                )
            })
            .unwrap();
        assert_eq!(
            covered,
            Some(LayerHit {
                layer: top,
                layer_index: 1,
                cell: IVec2::new(1, 1)
            })
        );
        assert_eq!(
            open,
            Some(LayerHit {
                layer: bottom,
                layer_index: 0,
                cell: IVec2::new(2, 2)
            })
        );
        assert_eq!(outside, None);
    }

    #[test]
    fn hidden_and_ignored_layers_are_skipped_when_looking_for_the_topmost() {
        let mut world = world_with_fonts();
        let stack = world.spawn(GridStack).id();
        let bottom = spawn_layer(
            &mut world,
            stack,
            filled_canvas(),
            InheritedVisibility::VISIBLE,
            None,
        );
        let hidden = spawn_layer(
            &mut world,
            stack,
            filled_canvas(),
            InheritedVisibility::HIDDEN,
            None,
        );
        let ignored = spawn_layer(
            &mut world,
            stack,
            filled_canvas(),
            InheritedVisibility::VISIBLE,
            Some(Pickable::IGNORE),
        );
        let (topmost, hidden_cell, ignored_cell, bottom_cell) = world
            .run_system_once(move |pointer: GridPointer| {
                let ray = camera_ray_through(cell_center(1, 1));
                (
                    pointer.topmost_layer_on_ray(stack, &ray),
                    pointer.pickable_cell_on_ray(hidden, &ray),
                    pointer.pickable_cell_on_ray(ignored, &ray),
                    pointer.pickable_cell_on_ray(bottom, &ray),
                )
            })
            .unwrap();
        assert_eq!(topmost.map(|hit| hit.layer), Some(bottom));
        assert_eq!(hidden_cell, None);
        assert_eq!(ignored_cell, None);
        assert_eq!(bottom_cell, Some(IVec2::new(1, 1)));
        assert_eq!(picked_layers(&mut world, cell_center(1, 1)), [bottom]);
    }

    #[test]
    fn a_space_on_a_transparent_background_misses_without_pick_empty_cells_and_hits_with_it() {
        let mut world = world_with_fonts();
        let stack = world.spawn(GridStack).id();
        let plain = spawn_layer(
            &mut world,
            stack,
            empty_canvas(),
            InheritedVisibility::VISIBLE,
            None,
        );
        assert!(picked_layers(&mut world, cell_center(1, 1)).is_empty());
        world.entity_mut(plain).insert(PickEmptyCells);
        assert_eq!(picked_layers(&mut world, cell_center(1, 1)), [plain]);
    }

    #[test]
    fn pick_empty_cells_never_hits_outside_the_grid_or_the_layer_bounds() {
        let mut world = world_with_fonts();
        let stack = world
            .spawn((
                GridStack,
                StackCellFont::new(GridFont::SAIKSISTT_8X16),
                GlobalTransform::default(),
            ))
            .id();
        let board = spawn_layer(
            &mut world,
            stack,
            empty_canvas(),
            InheritedVisibility::VISIBLE,
            None,
        );
        world.entity_mut(board).insert(PickEmptyCells);
        // The grid is 4 by 3 cells of 8 by 16 pixels.
        assert!(picked_layers(&mut world, cell_center(4, 1)).is_empty());
        assert!(picked_layers(&mut world, cell_center(1, 3)).is_empty());
        world
            .entity_mut(board)
            .insert(LayerBounds::cells(0, 0, 2, 3));
        assert_eq!(picked_layers(&mut world, cell_center(1, 1)), [board]);
        assert!(picked_layers(&mut world, cell_center(2, 1)).is_empty());
    }

    #[test]
    fn an_overlay_layer_lets_the_pointer_reach_the_board_below() {
        let mut world = world_with_fonts();
        let stack = world.spawn(GridStack).id();
        let board = spawn_layer(
            &mut world,
            stack,
            filled_canvas(),
            InheritedVisibility::VISIBLE,
            None,
        );
        let overlay = spawn_layer(
            &mut world,
            stack,
            filled_canvas(),
            InheritedVisibility::VISIBLE,
            None,
        );
        assert_eq!(picked_layers(&mut world, cell_center(1, 1))[0], overlay);
        world.entity_mut(overlay).insert(OverlayLayer);
        assert_eq!(picked_layers(&mut world, cell_center(1, 1)), [board]);
    }

    #[test]
    fn an_overlay_layer_with_an_explicit_pickable_still_ignores_the_pointer() {
        let mut world = world_with_fonts();
        let stack = world.spawn(GridStack).id();
        let board = spawn_layer(
            &mut world,
            stack,
            filled_canvas(),
            InheritedVisibility::VISIBLE,
            None,
        );
        let overlay = spawn_layer(
            &mut world,
            stack,
            filled_canvas(),
            InheritedVisibility::VISIBLE,
            None,
        );
        world
            .entity_mut(overlay)
            .insert((OverlayLayer, Pickable::default(), PickEmptyCells));
        assert_eq!(picked_layers(&mut world, cell_center(1, 1)), [board]);
    }

    #[test]
    fn pick_empty_cells_follows_the_layer_offset() {
        let grid = TerminalGrid::from(empty_canvas());
        let offset = Vec2::new(8.0, 0.0);
        let at = |x, y| any_cell_at(&grid, offset, CELL_SIZE, cell_corner_point(x, y));
        assert_eq!(at(0, 1), None);
        assert_eq!(at(1, 1), Some(IVec2::new(0, 1)));
        assert_eq!(at(4, 1), Some(IVec2::new(3, 1)));
        assert_eq!(at(5, 1), None);
    }

    #[test]
    fn pick_empty_cells_on_the_right_half_of_a_wide_character_gives_the_lead_cell() {
        use crate::terminal::WideCharacters;

        let mut canvas = GridCanvas::new(6, 2, plain_cell(' ', Color::NONE))
            .with_wide_characters(WideCharacters::TwoCells);
        canvas.set(IVec2::new(1, 0), plain_cell('中', Color::NONE));
        let grid = TerminalGrid::from(canvas);
        let at = |x, y| any_cell_at(&grid, Vec2::ZERO, CELL_SIZE, cell_corner_point(x, y));
        assert_eq!(at(2, 0), Some(IVec2::new(1, 0)));
        assert_eq!(at(4, 1), Some(IVec2::new(4, 1)));
    }

    #[test]
    fn an_overlay_layer_requires_an_ignoring_pickable() {
        let mut world = World::new();
        let overlay = world.spawn(OverlayLayer).id();
        assert_eq!(world.get::<Pickable>(overlay), Some(&Pickable::IGNORE));
    }

    #[test]
    fn visibility_follows_the_stack_and_ignores_unrebuilt_inherited_visibility() {
        // Every layer lets hits through, so one point can test all three.
        const PASS_THROUGH: Pickable = Pickable {
            should_block_lower: false,
            is_hoverable: true,
        };
        let mut world = world_with_fonts();
        let hidden_stack = world.spawn((GridStack, Visibility::Hidden)).id();
        let under_hidden = spawn_layer(
            &mut world,
            hidden_stack,
            filled_canvas(),
            InheritedVisibility::VISIBLE,
            Some(PASS_THROUGH),
        );
        let visible_under_hidden = spawn_layer(
            &mut world,
            hidden_stack,
            filled_canvas(),
            InheritedVisibility::VISIBLE,
            Some(PASS_THROUGH),
        );
        world
            .entity_mut(visible_under_hidden)
            .insert(Visibility::Visible);
        let shown_stack = world.spawn((GridStack, Visibility::Inherited)).id();
        // As right after a savestate load: every Visibility is Inherited, but the rebuilt
        // InheritedVisibility is still false.
        let not_yet_computed = spawn_layer(
            &mut world,
            shown_stack,
            filled_canvas(),
            InheritedVisibility::HIDDEN,
            Some(PASS_THROUGH),
        );
        world
            .entity_mut(not_yet_computed)
            .insert(Visibility::Inherited);
        let point = cell_center(1, 1);
        let picked = picked_layers(&mut world, point);
        assert!(!picked.contains(&under_hidden));
        assert!(picked.contains(&visible_under_hidden));
        assert!(picked.contains(&not_yet_computed));
    }

    #[test]
    fn a_layer_that_only_blocks_hides_the_ones_below_without_being_hit() {
        let mut world = world_with_fonts();
        let stack = world.spawn(GridStack).id();
        let bottom = spawn_layer(
            &mut world,
            stack,
            filled_canvas(),
            InheritedVisibility::VISIBLE,
            None,
        );
        let mut blocker_canvas = empty_canvas();
        blocker_canvas.set(IVec2::new(1, 1), plain_cell('x', Color::NONE));
        let blocker = spawn_layer(
            &mut world,
            stack,
            blocker_canvas,
            InheritedVisibility::VISIBLE,
            Some(BLOCKS_WITHOUT_HIT),
        );
        let (under_blocker, beside_blocker, blocker_cell, bottom_cell) = world
            .run_system_once(move |pointer: GridPointer| {
                let covered = camera_ray_through(cell_center(1, 1));
                (
                    pointer.topmost_layer_on_ray(stack, &covered),
                    pointer.topmost_layer_on_ray(stack, &camera_ray_through(cell_center(2, 1))),
                    pointer.pickable_cell_on_ray(blocker, &covered),
                    pointer.pickable_cell_on_ray(bottom, &covered),
                )
            })
            .unwrap();
        assert_eq!(under_blocker, None);
        assert_eq!(beside_blocker.map(|hit| hit.layer), Some(bottom));
        assert_eq!(blocker_cell, None);
        assert_eq!(bottom_cell, Some(IVec2::new(1, 1)));
        assert_eq!(picked_layers(&mut world, cell_center(1, 1)), [blocker]);
        assert_eq!(picked_layers(&mut world, cell_center(2, 1)), [bottom]);
    }

    #[test]
    fn a_layer_is_not_picked_only_when_foreground_and_background_are_both_clear() {
        use crate::terminal::{ColorEffect, ScreenEffect};

        let clear = ColorEffect::NEUTRAL.with_alpha(0.0);
        let mut world = world_with_fonts();
        let stack = world.spawn(GridStack).id();
        let layer = spawn_layer(
            &mut world,
            stack,
            filled_canvas(),
            InheritedVisibility::VISIBLE,
            None,
        );
        let point = cell_center(1, 1);
        world
            .entity_mut(layer)
            .insert(LayerEffect::NEUTRAL.with_foreground(clear));
        assert_eq!(picked_layers(&mut world, point), [layer]);
        world
            .entity_mut(layer)
            .insert(LayerEffect::NEUTRAL.with_background(clear));
        assert_eq!(picked_layers(&mut world, point), [layer]);
        world.entity_mut(layer).insert(LayerEffect::both(clear));
        assert!(picked_layers(&mut world, point).is_empty());
        let helper_cell = world
            .run_system_once(move |pointer: GridPointer| {
                pointer.pickable_cell_on_ray(layer, &camera_ray_through(point))
            })
            .unwrap();
        assert_eq!(helper_cell, None);
        // The two parts may be cleared at different levels.
        world
            .entity_mut(layer)
            .insert(LayerEffect::NEUTRAL.with_foreground(clear));
        world
            .entity_mut(stack)
            .insert(LayerEffect::NEUTRAL.with_background(clear));
        assert!(picked_layers(&mut world, point).is_empty());
        world.entity_mut(stack).insert(LayerEffect::default());
        world.insert_resource(ScreenEffect::new(
            LayerEffect::NEUTRAL.with_background(clear),
        ));
        assert!(picked_layers(&mut world, point).is_empty());
        world.insert_resource(ScreenEffect::default());
        assert_eq!(picked_layers(&mut world, point), [layer]);
    }

    #[test]
    fn a_layer_that_does_not_block_lets_the_ones_below_be_hit_too() {
        let mut world = world_with_fonts();
        let stack = world.spawn(GridStack).id();
        let bottom = spawn_layer(
            &mut world,
            stack,
            filled_canvas(),
            InheritedVisibility::VISIBLE,
            None,
        );
        let top = spawn_layer(
            &mut world,
            stack,
            filled_canvas(),
            InheritedVisibility::VISIBLE,
            Some(HIT_WITHOUT_BLOCKING),
        );
        let topmost = world
            .run_system_once(move |pointer: GridPointer| {
                pointer.topmost_layer_on_ray(stack, &camera_ray_through(cell_center(1, 1)))
            })
            .unwrap();
        assert_eq!(topmost.map(|hit| hit.layer), Some(top));
        assert_eq!(picked_layers(&mut world, cell_center(1, 1)), [top, bottom]);
    }

    #[test]
    fn layers_at_equal_depth_are_ordered_by_their_index_in_the_stack() {
        let mut world = world_with_fonts();
        let stack = world.spawn(GridStack).id();
        let layers: Vec<Entity> = (0..3)
            .map(|_| {
                spawn_layer(
                    &mut world,
                    stack,
                    filled_canvas(),
                    InheritedVisibility::VISIBLE,
                    Some(HIT_WITHOUT_BLOCKING),
                )
            })
            .collect();
        // Every layer's GlobalTransform has z = 0 here, so only the index can order them.
        assert_eq!(
            picked_layers(&mut world, cell_center(1, 1)),
            [layers[2], layers[1], layers[0]]
        );
    }

    #[test]
    fn layer_indexes_count_grid_layers_only() {
        let mut world = world_with_fonts();
        let stack = world.spawn(GridStack).id();
        world.spawn(ChildOf(stack));
        let first = spawn_layer(
            &mut world,
            stack,
            empty_canvas(),
            InheritedVisibility::VISIBLE,
            None,
        );
        world.spawn(ChildOf(stack));
        let second = spawn_layer(
            &mut world,
            stack,
            filled_canvas(),
            InheritedVisibility::VISIBLE,
            None,
        );
        let hit = world
            .run_system_once(move |pointer: GridPointer| {
                pointer.topmost_layer_on_ray(stack, &camera_ray_through(cell_center(0, 0)))
            })
            .unwrap();
        assert_eq!(
            hit,
            Some(LayerHit {
                layer: second,
                layer_index: 1,
                cell: IVec2::ZERO
            })
        );
        assert_ne!(first, second);
    }

    #[test]
    fn a_point_outside_the_layers_bounds_misses_it_and_hits_the_layer_below() {
        let mut world = world_with_fonts();
        let stack = world
            .spawn((
                GridStack,
                StackCellFont::new(GridFont::SAIKSISTT_8X16),
                GlobalTransform::default(),
            ))
            .id();
        let bottom = spawn_layer(
            &mut world,
            stack,
            filled_canvas(),
            InheritedVisibility::VISIBLE,
            None,
        );
        let clipped = spawn_layer(
            &mut world,
            stack,
            filled_canvas(),
            InheritedVisibility::VISIBLE,
            None,
        );
        world
            .entity_mut(clipped)
            .insert(LayerBounds::cells(0, 0, 2, 3));
        let hit_at = |world: &mut World, x| {
            world
                .run_system_once(move |pointer: GridPointer| {
                    pointer
                        .topmost_layer_on_ray(stack, &camera_ray_through(cell_center(x, 1)))
                        .map(|hit| hit.layer)
                })
                .unwrap()
        };
        assert_eq!(hit_at(&mut world, 1), Some(clipped));
        assert_eq!(hit_at(&mut world, 2), Some(bottom));
        assert_eq!(picked_layers(&mut world, cell_center(1, 1)), [clipped]);
        assert_eq!(picked_layers(&mut world, cell_center(2, 1)), [bottom]);
        let cells = world
            .run_system_once(move |pointer: GridPointer| {
                (
                    pointer.cell_on_ray(clipped, &camera_ray_through(cell_center(1, 1))),
                    pointer.cell_on_ray(clipped, &camera_ray_through(cell_center(2, 1))),
                )
            })
            .unwrap();
        assert_eq!(cells, (Some(IVec2::new(1, 1)), None));
    }

    #[test]
    fn a_resized_grid_is_read_again_on_every_call() {
        let mut world = world_with_fonts();
        let stack = world.spawn(GridStack).id();
        let layer = spawn_layer(
            &mut world,
            stack,
            filled_canvas(),
            InheritedVisibility::VISIBLE,
            None,
        );
        let cell_at = move |world: &mut World| {
            world
                .run_system_once(move |pointer: GridPointer| {
                    pointer.cell_on_ray(layer, &camera_ray_through(cell_center(5, 0)))
                })
                .unwrap()
        };
        assert_eq!(cell_at(&mut world), None);
        world
            .entity_mut(layer)
            .insert(TerminalGrid::from(GridCanvas::new(8, 3, Cell::default())));
        assert_eq!(cell_at(&mut world), Some(IVec2::new(5, 0)));
    }

    #[test]
    fn viewport_points_need_a_camera() {
        let mut world = world_with_fonts();
        let stack = world.spawn(GridStack).id();
        let layer = spawn_layer(
            &mut world,
            stack,
            filled_canvas(),
            InheritedVisibility::VISIBLE,
            None,
        );
        let point_and_cell = move |world: &mut World| {
            world
                .run_system_once(move |pointer: GridPointer| {
                    (
                        pointer.world_point(Vec2::ZERO),
                        pointer.layer_point(layer, Vec2::ZERO),
                        pointer.cell_at(layer, Vec2::ZERO),
                    )
                })
                .unwrap()
        };
        assert_eq!(point_and_cell(&mut world), (None, None, None));
        spawn_sized_camera(&mut world);
        assert!(point_and_cell(&mut world).0.is_some());
    }

    /// Makes the camera draw the right half of the 1280 by 720 window above the others, centered
    /// on world x = 1000.
    fn make_right_half_camera(world: &mut World, camera: Entity) {
        let mut entity = world.entity_mut(camera);
        let mut camera = entity.get_mut::<Camera>().unwrap();
        camera.order = 1;
        camera.viewport = Some(bevy::camera::Viewport {
            physical_position: UVec2::new(640, 0),
            physical_size: UVec2::new(640, 720),
            depth: 0.0..1.0,
        });
        entity.insert(GlobalTransform::from_xyz(1000.0, 0.0, 0.0));
    }

    #[test]
    fn the_highest_order_camera_whose_viewport_holds_the_point_serves_it() {
        let mut world = world_with_fonts();
        spawn_sized_camera(&mut world);
        let right_half = spawn_sized_camera(&mut world);
        make_right_half_camera(&mut world, right_half);
        let world_point_at = |world: &mut World, viewport_point: Vec2| {
            world
                .run_system_once(move |pointer: GridPointer| pointer.world_point(viewport_point))
                .unwrap()
                .unwrap()
        };
        // Inside the right half the higher camera answers: its world is centered on x = 1000.
        assert!(world_point_at(&mut world, Vec2::new(900.0, 360.0)).x > 500.0);
        // Left of its viewport only the full-window camera holds the point.
        assert_close(
            world_point_at(&mut world, Vec2::new(100.0, 360.0)),
            Vec2::new(-540.0, 0.0),
        );
    }

    #[test]
    fn inactive_and_non_window_cameras_are_ignored() {
        let mut world = world_with_fonts();
        spawn_sized_camera(&mut world);
        // Both would win on order if they counted, and both know their size.
        let inactive = spawn_sized_camera(&mut world);
        let mut inactive_camera = world.entity_mut(inactive);
        let mut camera = inactive_camera.get_mut::<Camera>().unwrap();
        camera.is_active = false;
        camera.order = 5;
        inactive_camera.insert(GlobalTransform::from_xyz(1000.0, 0.0, 0.0));
        let image_camera = spawn_sized_camera(&mut world);
        let mut image_entity = world.entity_mut(image_camera);
        image_entity.get_mut::<Camera>().unwrap().order = 6;
        image_entity.insert((
            RenderTarget::None { size: UVec2::ONE },
            GlobalTransform::from_xyz(1000.0, 0.0, 0.0),
        ));
        let world_point = world
            .run_system_once(|pointer: GridPointer| pointer.world_point(Vec2::new(640.0, 360.0)))
            .unwrap();
        assert_close(world_point.unwrap(), Vec2::ZERO);
    }

    #[test]
    fn camera_choice_prefers_the_highest_order_that_holds_the_point() {
        let window = Rect::new(0.0, 0.0, 100.0, 100.0);
        let right_half = Rect::new(50.0, 0.0, 100.0, 100.0);
        let point = Vec2::new(75.0, 10.0);
        let mut world = World::new();
        let low = world.spawn_empty().id();
        let high = world.spawn_empty().id();
        assert!(camera_priority([], point).is_empty());
        // Every camera that holds the point, the higher order first.
        assert_eq!(
            camera_priority([(low, 0, Some(window)), (high, 1, Some(right_half))], point),
            vec![1, 0]
        );
        assert_eq!(
            camera_priority([(high, 1, Some(right_half)), (low, 0, Some(window))], point),
            vec![0, 1]
        );
        assert_eq!(
            camera_priority(
                [(low, 0, Some(window)), (high, 1, Some(right_half))],
                Vec2::new(10.0, 10.0)
            ),
            vec![0]
        );
        assert!(
            camera_priority(
                [(low, 0, Some(window)), (high, 1, Some(right_half))],
                Vec2::splat(500.0)
            )
            .is_empty()
        );
        // A camera that is not sized yet never serves a point.
        assert_eq!(
            camera_priority([(high, 9, None), (low, 0, Some(window))], point),
            vec![1]
        );
        // Equal orders go by entity, whatever the iteration order. Entity ids are not ordered by
        // spawn order, so name the two by which id is lower.
        let (lower_id, higher_id) = if low < high { (low, high) } else { (high, low) };
        assert_eq!(
            camera_priority(
                [(higher_id, 2, Some(window)), (lower_id, 2, Some(window))],
                point
            ),
            vec![1, 0]
        );
        assert_eq!(
            camera_priority(
                [(lower_id, 2, Some(window)), (higher_id, 2, Some(window))],
                point
            ),
            vec![0, 1]
        );
        // Negative orders still compare correctly.
        assert_eq!(
            camera_priority([(low, -3, Some(window)), (high, -1, Some(window))], point),
            vec![1, 0]
        );
    }

    #[test]
    fn a_lower_camera_answers_where_the_top_camera_hits_no_layer() {
        let mut world = world_with_fonts();
        let stack = world.spawn(GridStack).id();
        let layer = spawn_layer(
            &mut world,
            stack,
            filled_canvas(),
            InheritedVisibility::VISIBLE,
            None,
        );
        world
            .entity_mut(layer)
            .insert(GlobalTransform::from_xyz(250.0, 0.0, 0.0));
        spawn_sized_camera(&mut world);
        let right_half = spawn_sized_camera(&mut world);
        make_right_half_camera(&mut world, right_half);
        // The right-half camera sees world x about 620 here, off the layer. The full-window camera
        // sees world (260, -10), which is cell (1, 0).
        let viewport_point = Vec2::new(900.0, 370.0);
        let (cell, pickable, topmost, layer_point) = world
            .run_system_once(move |pointer: GridPointer| {
                (
                    pointer.cell_at(layer, viewport_point),
                    pointer.is_pickable_at(layer, viewport_point),
                    pointer.topmost_layer_at(stack, viewport_point),
                    pointer.layer_point(layer, viewport_point),
                )
            })
            .unwrap();
        assert_eq!(cell, Some(IVec2::new(1, 0)));
        assert!(pickable);
        assert_eq!(topmost.map(|hit| hit.layer), Some(layer));
        // layer_point uses only the top camera, so it lands far right of the layer.
        assert!(layer_point.unwrap().x > 300.0);
    }

    #[test]
    fn the_main_pointer_is_the_lowest_touch_then_the_mouse() {
        assert_eq!(main_pointer::<u32>([]), None);
        assert_eq!(main_pointer([(PointerId::Mouse, 1)]), Some(1));
        assert_eq!(
            main_pointer([(PointerId::Mouse, 1), (PointerId::Touch(9), 2)]),
            Some(2)
        );
        assert_eq!(
            main_pointer([
                (PointerId::Touch(9), 2),
                (PointerId::Mouse, 1),
                (PointerId::Touch(4), 3),
            ]),
            Some(3)
        );
    }

    #[test]
    fn the_main_pointer_position_ignores_pointers_off_the_primary_window() {
        use bevy::picking::pointer::{Location, PointerMap};

        let mut world = world_with_fonts();
        world.init_resource::<PointerMap>();
        let primary = world.spawn(PrimaryWindow).id();
        let other = world.spawn_empty().id();
        let location_on = |window: Entity, position: Vec2| {
            PointerLocation::new(Location {
                target: RenderTarget::Window(WindowRef::Entity(window))
                    .normalize(Some(primary))
                    .unwrap(),
                position,
            })
        };
        let position = |world: &mut World| {
            world
                .run_system_once(|pointer: GridPointer| pointer.main_pointer_position())
                .unwrap()
        };
        assert_eq!(position(&mut world), None);
        world.spawn((PointerId::Mouse, location_on(primary, Vec2::new(1.0, 2.0))));
        assert_eq!(position(&mut world), Some(Vec2::new(1.0, 2.0)));
        world.spawn((PointerId::Touch(0), location_on(other, Vec2::new(3.0, 4.0))));
        assert_eq!(position(&mut world), Some(Vec2::new(1.0, 2.0)));
        world.spawn((
            PointerId::Touch(2),
            location_on(primary, Vec2::new(5.0, 6.0)),
        ));
        assert_eq!(position(&mut world), Some(Vec2::new(5.0, 6.0)));
    }

    #[test]
    fn one_camera_turns_viewport_points_into_world_points_layer_points_and_cells() {
        let mut world = world_with_fonts();
        let stack = world.spawn(GridStack).id();
        let layer = spawn_layer(
            &mut world,
            stack,
            filled_canvas(),
            InheritedVisibility::VISIBLE,
            None,
        );
        spawn_sized_camera(&mut world);
        // Viewport (652, 384) is 12 right of and 24 below the window center, which is world (12, -24).
        let viewport_point = Vec2::new(652.0, 384.0);
        let (world_point, layer_point, cell, pickable, topmost, corner) = world
            .run_system_once(move |pointer: GridPointer| {
                (
                    pointer.world_point(viewport_point),
                    pointer.layer_point(layer, viewport_point),
                    pointer.cell_at(layer, viewport_point),
                    pointer.is_pickable_at(layer, viewport_point),
                    pointer.topmost_layer_at(stack, viewport_point),
                    pointer.world_point(Vec2::ZERO),
                )
            })
            .unwrap();
        assert_close(world_point.unwrap(), Vec2::new(12.0, -24.0));
        assert_close(layer_point.unwrap(), Vec2::new(12.0, 24.0));
        assert_eq!(cell, Some(IVec2::new(1, 1)));
        assert!(pickable);
        assert_eq!(topmost.map(|hit| hit.layer), Some(layer));
        assert_close(corner.unwrap(), Vec2::new(-640.0, 360.0));
    }

    #[test]
    fn a_hit_reports_its_cell_from_the_world_position() {
        let mut world = world_with_fonts();
        let stack = world.spawn(GridStack).id();
        let layer = spawn_layer(
            &mut world,
            stack,
            filled_canvas(),
            InheritedVisibility::VISIBLE,
            None,
        );
        let at = |position| HitData::new(Entity::PLACEHOLDER, 0.0, position, None);
        let (inside, outside, unknown) = world
            .run_system_once(move |pointer: GridPointer| {
                (
                    pointer.cell_at_hit(layer, &at(Some(Vec3::new(12.0, -24.0, 3.0)))),
                    pointer.cell_at_hit(layer, &at(Some(Vec3::new(-12.0, -24.0, 3.0)))),
                    pointer.cell_at_hit(layer, &at(None)),
                )
            })
            .unwrap();
        assert_eq!(inside, Some(IVec2::new(1, 1)));
        assert_eq!(outside, None);
        assert_eq!(unknown, None);
    }

    #[test]
    fn a_higher_layer_is_nearer_the_camera() {
        let camera = GlobalTransform::default();
        let point = Vec2::new(3.0, -4.0);
        let lower = hit_data(
            Entity::PLACEHOLDER,
            &camera,
            -1000.0,
            &GlobalTransform::from_xyz(0.0, 0.0, 0.0),
            point.extend(0.0),
        );
        let higher = hit_data(
            Entity::PLACEHOLDER,
            &camera,
            -1000.0,
            &GlobalTransform::from_xyz(0.0, 0.0, 1.0 / 1024.0),
            point.extend(1.0 / 1024.0),
        );
        assert!(higher.depth < lower.depth);
        assert_eq!(lower.position, Some(Vec3::new(3.0, -4.0, 0.0)));
        assert_eq!(lower.normal, Some(Vec3::Z));
    }

    fn layer_transformed_by(world: &mut World, layer: Entity, transform: Transform) {
        world
            .entity_mut(layer)
            .insert(GlobalTransform::from(transform));
    }

    fn only_cell_two_in_row_two() -> GridCanvas {
        let mut canvas = empty_canvas();
        canvas.set(IVec2::new(1, 2), plain_cell('x', Color::NONE));
        canvas
    }

    #[test]
    fn a_stack_tilted_about_the_x_axis_picks_the_cell_the_ray_hits() {
        let mut world = world_with_fonts();
        let stack = world.spawn(GridStack).id();
        let layer = spawn_layer(
            &mut world,
            stack,
            only_cell_two_in_row_two(),
            InheritedVisibility::VISIBLE,
            None,
        );
        layer_transformed_by(
            &mut world,
            layer,
            Transform::from_rotation(Quat::from_rotation_x(FRAC_PI_4)),
        );
        // The layer's local point (12, -40) maps to world (12, -40 cos 45, -40 sin 45), so a ray
        // straight down through x = 12, y = -40 cos 45 meets cell 1, 2 (pixels 12, 40). The flat
        // math would read y = 28.28, which is row 1 and draws nothing.
        let hit_point = Vec2::new(12.0, -40.0 * FRAC_PI_4.cos());
        assert_eq!(picked_layers(&mut world, hit_point), [layer]);
        let flat_row = Vec2::new(12.0, -40.0);
        assert!(picked_layers(&mut world, flat_row).is_empty());
    }

    #[test]
    fn a_sheared_layer_picks_the_cell_the_ray_hits() {
        let mut world = world_with_fonts();
        let stack = world.spawn(GridStack).id();
        let layer = spawn_layer(
            &mut world,
            stack,
            only_cell_two_in_row_two(),
            InheritedVisibility::VISIBLE,
            None,
        );
        let parent = Transform::from_rotation(Quat::from_rotation_x(FRAC_PI_6));
        let child = Transform::from_scale(Vec3::new(2.0, 1.0, 1.0));
        world
            .entity_mut(layer)
            .insert(GlobalTransform::from(parent) * child);
        // Local (12, -40) maps to world (24, -40 cos 30, -40 sin 30), so a ray straight down
        // through x = 24, y = -40 cos 30 meets cell 1, 2.
        let hit_point = Vec2::new(24.0, -40.0 * FRAC_PI_6.cos());
        assert_eq!(picked_layers(&mut world, hit_point), [layer]);
        assert!(picked_layers(&mut world, Vec2::new(12.0, -40.0)).is_empty());
    }

    #[test]
    fn a_tilted_hit_reports_the_cell_through_the_hit_position() {
        let mut world = world_with_fonts();
        let stack = world.spawn(GridStack).id();
        let layer = spawn_layer(
            &mut world,
            stack,
            filled_canvas(),
            InheritedVisibility::VISIBLE,
            None,
        );
        let transform = Transform::from_rotation(Quat::from_rotation_x(FRAC_PI_4));
        layer_transformed_by(&mut world, layer, transform);
        let position =
            GlobalTransform::from(transform).transform_point(Vec3::new(12.0, -40.0, 0.0));
        let hit = HitData::new(Entity::PLACEHOLDER, 0.0, Some(position), None);
        let cell = world
            .run_system_once(move |pointer: GridPointer| pointer.cell_at_hit(layer, &hit))
            .unwrap();
        assert_eq!(cell, Some(IVec2::new(1, 2)));
    }

    #[test]
    fn a_layer_seen_edge_on_is_not_hit() {
        let mut world = world_with_fonts();
        let stack = world.spawn(GridStack).id();
        let layer = spawn_layer(
            &mut world,
            stack,
            filled_canvas(),
            InheritedVisibility::VISIBLE,
            None,
        );
        layer_transformed_by(
            &mut world,
            layer,
            Transform::from_rotation(Quat::from_rotation_y(FRAC_PI_2)),
        );
        for point in [Vec2::ZERO, Vec2::new(0.0, -8.0), Vec2::new(4.0, -8.0)] {
            assert!(picked_layers(&mut world, point).is_empty());
        }
    }

    #[test]
    fn layers_outside_the_camera_range_are_not_hit() {
        let mut world = world_with_fonts();
        let stack = world.spawn(GridStack).id();
        let spawn_at = |world: &mut World, z: f32| {
            let layer = spawn_layer(
                world,
                stack,
                filled_canvas(),
                InheritedVisibility::VISIBLE,
                Some(HIT_WITHOUT_BLOCKING),
            );
            layer_transformed_by(world, layer, Transform::from_xyz(0.0, 0.0, z));
            layer
        };
        let inside = spawn_at(&mut world, 0.0);
        // The camera looks down -z, so its near plane is at z = -NEAR and its far plane at -FAR.
        spawn_at(&mut world, -FAR - 1.0);
        spawn_at(&mut world, -NEAR + 1.0);
        let on_far_plane = spawn_at(&mut world, -FAR);
        let point = cell_center(1, 1);
        assert_eq!(picked_layers(&mut world, point), [inside, on_far_plane]);
    }

    #[test]
    fn a_flat_layer_is_hit_as_before_at_any_ray_that_reaches_its_plane() {
        let mut world = world_with_fonts();
        let stack = world.spawn(GridStack).id();
        let layer = spawn_layer(
            &mut world,
            stack,
            only_cell_two_in_row_two(),
            InheritedVisibility::VISIBLE,
            None,
        );
        let point = cell_center(1, 2);
        assert_eq!(picked_layers(&mut world, point), [layer]);
        assert!(picked_layers(&mut world, cell_center(1, 1)).is_empty());
        let plane_hit =
            layer_plane_hit(ray_through(point), FAR - NEAR, &GlobalTransform::default()).unwrap();
        assert_close(plane_hit.layer_point, Vec2::new(12.0, 40.0));
    }

    /// The viewport point of `spawn_sized_camera` that looks at world `point`.
    fn viewport_of(point: Vec2) -> Vec2 {
        Vec2::new(640.0 + point.x, 360.0 - point.y)
    }

    #[test]
    fn every_helper_follows_the_ray_on_a_tilted_layer() {
        let mut world = world_with_fonts();
        spawn_sized_camera(&mut world);
        let stack = world.spawn(GridStack).id();
        let layer = spawn_layer(
            &mut world,
            stack,
            only_cell_two_in_row_two(),
            InheritedVisibility::VISIBLE,
            None,
        );
        world
            .entity_mut(layer)
            .insert(MapView::new(IVec2::new(10, 20)));
        layer_transformed_by(
            &mut world,
            layer,
            Transform::from_rotation(Quat::from_rotation_x(FRAC_PI_4)),
        );
        let hit = viewport_of(Vec2::new(12.0, -40.0 * FRAC_PI_4.cos()));
        let flat_row = viewport_of(Vec2::new(12.0, -40.0));
        let (point, cell, map_cell, pickable, topmost) = world
            .run_system_once(move |pointer: GridPointer| {
                (
                    pointer.layer_point(layer, hit),
                    pointer.cell_at(layer, hit),
                    pointer.map_cell_at(layer, hit),
                    pointer.is_pickable_at(layer, hit),
                    pointer.topmost_layer_at(stack, hit),
                )
            })
            .unwrap();
        assert_close(point.unwrap(), Vec2::new(12.0, 40.0));
        assert_eq!(cell, Some(IVec2::new(1, 2)));
        assert_eq!(map_cell, Some(IVec2::new(11, 22)));
        assert!(pickable);
        assert_eq!(
            topmost,
            Some(LayerHit {
                layer,
                layer_index: 0,
                cell: IVec2::new(1, 2)
            })
        );
        // The flat point is row 1 of the layer's local plane, which draws nothing.
        let (flat_pickable, flat_topmost) = world
            .run_system_once(move |pointer: GridPointer| {
                (
                    pointer.is_pickable_at(layer, flat_row),
                    pointer.topmost_layer_at(stack, flat_row),
                )
            })
            .unwrap();
        assert!(!flat_pickable);
        assert_eq!(flat_topmost, None);
    }

    #[test]
    fn a_layer_outside_the_camera_range_gives_nothing() {
        let mut world = world_with_fonts();
        spawn_sized_camera(&mut world);
        let stack = world.spawn(GridStack).id();
        let layer = spawn_layer(
            &mut world,
            stack,
            filled_canvas(),
            InheritedVisibility::VISIBLE,
            None,
        );
        layer_transformed_by(&mut world, layer, Transform::from_xyz(0.0, 0.0, -FAR - 1.0));
        let point = viewport_of(cell_center(1, 1));
        let (layer_point, cell, pickable, topmost) = world
            .run_system_once(move |pointer: GridPointer| {
                (
                    pointer.layer_point(layer, point),
                    pointer.cell_at(layer, point),
                    pointer.is_pickable_at(layer, point),
                    pointer.topmost_layer_at(stack, point),
                )
            })
            .unwrap();
        assert_eq!(layer_point, None);
        assert_eq!(cell, None);
        assert!(!pickable);
        assert_eq!(topmost, None);
        layer_transformed_by(&mut world, layer, Transform::default());
        let cell = world
            .run_system_once(move |pointer: GridPointer| pointer.cell_at(layer, point))
            .unwrap();
        assert_eq!(cell, Some(IVec2::new(1, 1)));
    }

    #[test]
    fn cell_at_agrees_with_the_cell_the_backend_reports() {
        let mut world = world_with_fonts();
        spawn_sized_camera(&mut world);
        let stack = world.spawn(GridStack).id();
        let layer = spawn_layer(
            &mut world,
            stack,
            filled_canvas(),
            InheritedVisibility::VISIBLE,
            None,
        );
        layer_transformed_by(
            &mut world,
            layer,
            Transform::from_rotation(Quat::from_rotation_x(FRAC_PI_6))
                .with_translation(Vec3::new(0.0, 0.0, 5.0)),
        );
        for world_point in [
            Vec2::new(3.0, -4.0),
            Vec2::new(20.0, -30.0),
            Vec2::new(28.0, -10.0),
            Vec2::new(-5.0, -5.0),
            Vec2::new(100.0, -5.0),
        ] {
            let backend_hits = world
                .run_system_once(move |grid_layers: PickableGridLayers| {
                    let camera_transform = GlobalTransform::default();
                    let view = PickingView {
                        entity: Entity::PLACEHOLDER,
                        transform: &camera_transform,
                        near: NEAR,
                        ray: ray_through(world_point),
                        ray_length: FAR - NEAR,
                    };
                    picks_at(&view, &grid_layers)
                })
                .unwrap();
            let (cell, backend_cell) = world
                .run_system_once(move |pointer: GridPointer| {
                    let backend_cell = backend_hits
                        .first()
                        .and_then(|(_, hit)| pointer.cell_at_hit(layer, hit));
                    (
                        pointer.cell_at(layer, viewport_of(world_point)),
                        backend_cell,
                    )
                })
                .unwrap();
            assert_eq!(cell, backend_cell, "at {world_point}");
        }
    }
}
