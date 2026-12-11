//! Keeps a [`GridStack`](super::GridStack) scaled and centered in what a camera sees, and optionally grown to fill
//! it. See [`FitToWindow`].

use bevy::{
    camera::{CameraUpdateSystems, RenderTarget},
    ecs::{entity::EntityHashSet, system::SystemParam},
    prelude::*,
    transform::TransformSystems,
    window::{PrimaryWindow, WindowRef},
};

use super::{
    Cell, GridStackCommands, Panel, PanelPlacement, PanelSystems, TerminalSystems,
    cell_layout::StackCellUnits,
    pixel_fit::{fractional_scale_below_one, largest_whole_scale},
};
use crate::save_support::SaveStateAppExt;

/// Scales a [`GridStack`](super::GridStack) to the largest whole number that fits a minimum size of cells into the
/// camera's view, and centers it there. Put it on the stack entity.
///
/// ```ignore
/// // An 8 by 8 board, centered and as large as the window allows:
/// commands.entity(board).insert(FitToWindow::new(UVec2::new(8, 8)));
/// // A full-window interface that also grows to fill the leftover room:
/// commands
///     .entity(screen)
///     .insert(FitToWindow::new(UVec2::new(80, 45)).filling(&[Cell::default()]));
/// // A stack inside a second camera's viewport:
/// commands
///     .entity(minimap)
///     .insert(FitToWindow::new(UVec2::new(20, 20)).in_camera(minimap_camera));
///
/// fn on_fitted(fitted: On<GridFitted>) {
///     let cells = fitted.cells; // lay out panels again
/// }
/// ```
///
/// Sizes are in stack cells, the stack's unit (see `resize_layers_in_cells`). The scale is the
/// largest whole number of screen pixels per glyph pixel at which `minimum_cells` fit, so pixel
/// fonts stay crisp. If even scale 1 does not fit, the largest scale below 1 that fits is used and
/// one warning is logged each time the fit changes; glyphs are then blurred.
///
/// By default the stack is fitted to the single `Camera2d` that draws to the primary window; with
/// several such cameras and no [`in_camera`](Self::in_camera), one warning is logged and nothing
/// is fitted. The size is the camera's viewport in physical pixels when it has one, else its
/// window's physical size. The window scale factor and the camera's orthographic projection are
/// accounted for, and the top-left corner lands on a whole physical pixel of the viewport.
///
/// While this component is on a stack, the library owns that stack's `Transform` translation x and
/// y and its scale x and y (z and rotation stay yours). Do not put a `LayerPlacement` or
/// [`PlacedAtCell`](super::PlacedAtCell) on the stack, and keep the stack free of a transformed
/// parent. The camera must use an orthographic projection, should not be rotated, and must have no
/// parent: its local `Transform` is read, so a moving camera is followed in the same frame. A
/// missing camera or a non-orthographic projection logs one warning for the stack and skips it,
/// without stopping other stacks. Change an inserted component with `Query<&mut FitToWindow>` and
/// its setters; the stack is fitted again.
///
/// Without [`filling`](Self::filling), the layers keep the size you gave them and the stack covers
/// exactly `minimum_cells`. With it, the layers are also resized to cover every whole cell that
/// the leftover room allows. The stack is fitted again only when the window size, the scale factor,
/// the camera, this component, or the stack's cell size changes. A stack whose unit is not known
/// yet (its font is still loading) is skipped until it is.
///
/// On a [`Terminal`](super::Terminal) the base grid is resized too: it counts as layer 0, so
/// `fills[0]` is its fill and the child layers use the fills after it. Panels keep their
/// rectangles when the stack grows; give them a [`PanelPlacement`] so they follow it, or move them
/// yourself (in a [`GridFitted`] observer).
///
/// [`around_panels`](Self::around_panels) takes the minimum from the panels instead of a constant:
/// the union extent, from cell 0, 0, of the layers that have a [`Panel`] and either no
/// [`PanelPlacement`] or one that is beside another panel (`right_of`, `left_of`, `below`, or
/// `above`). Panels placed in the stack or inside another panel are left out, because they follow
/// the stack's size and cannot also decide it. It combines with [`filling`](Self::filling), and a
/// chess board with a side panel needs no minimum of its own:
///
/// ```ignore
/// let mut stack = commands.spawn((
///     GridStack,
///     StackCellFont::new(DRAWING_FONT),
///     FitToWindow::around_panels(),
/// ));
/// let board = stack.push_layer(Panel::new(CellRectangle::new(0, 0, 8, 8)));
/// stack.push_layer(PanelPlacement::right_of(board, UVec2::new(10, 8)));
///
/// // The same, grown to fill the window, with a panel that follows the grown stack:
/// commands.entity(stack_entity).insert(FitToWindow::around_panels().filling(&[]));
/// stack.push_layer(PanelPlacement::in_stack().skip_top_rows(8));
/// ```
///
/// A [`GridFitted`] event is triggered on the stack whenever the result changes, the first fit
/// included. A lone `TerminalGrid` that is not in a stack is not fitted.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component)]
#[require(FitState)]
pub struct FitToWindow {
    minimum_cells: UVec2,
    fills: Option<Vec<Cell>>,
    #[entities]
    camera: Option<Entity>,
    #[reflect(default)]
    around_panels: bool,
}

impl FitToWindow {
    /// Fits at least `minimum_cells` stack cells (columns in x, rows in y). A 0 on an axis counts
    /// as 1.
    #[must_use]
    pub const fn new(minimum_cells: UVec2) -> Self {
        Self {
            minimum_cells,
            fills: None,
            camera: None,
            around_panels: false,
        }
    }

    /// Fits the stack around its panels: the minimum is the extent, from cell 0, 0, of the layers
    /// whose [`Panel`] has no [`PanelPlacement`] or one that is beside another panel. Panels placed
    /// in the stack or inside another panel are left out. The minimum follows the panels when
    /// their rectangles change, and [`filling`](Self::filling) still grows the stack past it.
    #[must_use]
    pub const fn around_panels() -> Self {
        Self {
            minimum_cells: UVec2::ZERO,
            fills: None,
            camera: None,
            around_panels: true,
        }
    }

    /// Switches fitting around the panels on or off (see [`around_panels`](Self::around_panels)).
    /// The stack is fitted again. The minimum from [`new`](Self::new) still applies, and the
    /// larger of the two wins.
    pub const fn set_around_panels(&mut self, around_panels: bool) {
        self.around_panels = around_panels;
    }

    /// Whether the minimum also comes from the panels (see [`around_panels`](Self::around_panels)).
    pub const fn fits_around_panels(&self) -> bool {
        self.around_panels
    }

    /// Also resizes the layers to cover the leftover room. New cells of layer `i` get `fills[i]`,
    /// the last fill for layers past the end, and `Cell::default()` when `fills` is empty (the
    /// rule of `resize_layers_in_cells`). When filling is switched off again, the layers are sized
    /// back to the minimum with the same fills.
    #[must_use]
    pub fn filling(mut self, fills: &[Cell]) -> Self {
        self.fills = Some(fills.to_vec());
        self
    }

    /// Fits to the view of `camera` instead of the default camera.
    #[must_use]
    pub const fn in_camera(mut self, camera: Entity) -> Self {
        self.camera = Some(camera);
        self
    }

    /// Replaces the smallest size, in stack cells, that must fit. The stack is fitted again.
    pub const fn set_minimum_cells(&mut self, minimum_cells: UVec2) {
        self.minimum_cells = minimum_cells;
    }

    /// Switches growing on with `fills` (see [`filling`](Self::filling)), or off with `None`. The
    /// stack is fitted again, and the layers are resized to match.
    pub fn set_filling(&mut self, fills: Option<&[Cell]>) {
        self.fills = fills.map(<[Cell]>::to_vec);
    }

    /// Fits to the view of `camera`, or back to the default camera with `None`. The stack is
    /// fitted again.
    pub const fn set_camera(&mut self, camera: Option<Entity>) {
        self.camera = camera;
    }

    /// The smallest size, in stack cells, that must fit.
    pub const fn minimum_cells(&self) -> UVec2 {
        self.minimum_cells
    }

    /// The fills for growing, or `None` when the stack only scales and centers.
    pub fn fills(&self) -> Option<&[Cell]> {
        self.fills.as_deref()
    }

    /// The camera this stack is fitted to, or `None` for the default camera.
    pub const fn camera(&self) -> Option<Entity> {
        self.camera
    }
}

/// Triggered on a [`GridStack`] with a [`FitToWindow`] when its fit changes, the first fit
/// included.
#[derive(EntityEvent, Debug, Clone, Copy, PartialEq)]
pub struct GridFitted {
    /// The stack that was fitted.
    #[event_target]
    pub entity: Entity,
    /// The stack cells the stack now covers: columns in x, rows in y.
    pub cells: UVec2,
    /// Physical screen pixels per glyph pixel. Whole, unless it is below 1.
    pub scale: f32,
}

/// What a fit works out: the cells covered and the scale.
#[derive(Clone, Copy, Debug, PartialEq)]
struct FitPlan {
    cells: UVec2,
    scale: f32,
}

/// Everything a fit depends on, so the stack is refitted only when one of these changes.
#[derive(Clone, Debug, PartialEq)]
struct FitInputs {
    fitting: FitToWindow,
    viewport: UVec2,
    unit: UVec2,
    visible_area: Rect,
    camera_translation: Vec2,
}

/// The last fit of a stack. Derived, so savestates rebuild it.
#[derive(Component, Default, Debug)]
pub(super) struct FitState {
    inputs: Option<FitInputs>,
    plan: Option<FitPlan>,
}

impl FitState {
    /// The stack cells the last fit gave the stack, or `None` before the first fit.
    pub(super) fn fitted_cells(&self) -> Option<UVec2> {
        self.plan.map(|plan| plan.cells)
    }
}

/// A panel layer and its placement, if it has one.
type PanelWithPlacement = (&'static Panel, Option<&'static PanelPlacement>);

/// What a fit reads besides the cameras: the stack units and the panels.
#[derive(SystemParam)]
pub(super) struct FitLookups<'w, 's> {
    children: Query<'w, 's, &'static Children>,
    panels: Query<'w, 's, PanelWithPlacement>,
    units: StackCellUnits<'w, 's>,
}

/// The extent, from cell 0, 0, of the panels of `stack` that decide its size under
/// `FitToWindow::around_panels`: those with no placement or a placement beside another panel.
/// Empty panels have no extent.
fn panel_extent(
    stack: Entity,
    children: &Query<&Children>,
    panels: &Query<PanelWithPlacement>,
) -> UVec2 {
    let to_cells = |edge: i64| u32::try_from(edge.max(0)).unwrap_or(u32::MAX);
    children
        .get(stack)
        .into_iter()
        .flat_map(Children::iter)
        .filter_map(|layer| panels.get(layer).ok())
        .filter(|(_, placement)| !placement.is_some_and(PanelPlacement::is_stack_relative))
        .map(|(panel, _)| panel.rectangle())
        .filter(|rectangle| rectangle.width > 0 && rectangle.height > 0)
        .fold(UVec2::ZERO, |extent, rectangle| {
            extent.max(UVec2::new(
                to_cells(i64::from(rectangle.x) + i64::from(rectangle.width)),
                to_cells(i64::from(rectangle.y) + i64::from(rectangle.height)),
            ))
        })
}

/// The cells and scale for `available` physical pixels, or `None` when nothing can be drawn.
fn plan_fit(available: UVec2, unit: UVec2, fitting: &FitToWindow) -> Option<FitPlan> {
    let minimum = fitting.minimum_cells.max(UVec2::ONE);
    if let Some(fit) = largest_whole_scale(available, unit, minimum) {
        let cells = if fitting.fills.is_some() {
            fit.cells()
        } else {
            minimum
        };
        return Some(FitPlan {
            cells,
            scale: fit.scale() as f32,
        });
    }
    let scale = fractional_scale_below_one(available, unit, minimum)?;
    Some(FitPlan {
        cells: minimum,
        scale,
    })
}

/// The stack's local translation (x, y) and scale (x, y) that center `used_pixels` physical pixels
/// in a viewport of `viewport` pixels, with the top-left corner on a whole pixel. `visible_area`
/// is the projection's area in camera space, and `camera_translation` the camera's world x, y.
fn placement(
    visible_area: Rect,
    camera_translation: Vec2,
    viewport: UVec2,
    plan: FitPlan,
    unit: UVec2,
) -> (Vec2, Vec2) {
    let viewport_pixels = viewport.as_vec2();
    let world_per_pixel = visible_area.size() / viewport_pixels;
    let used_pixels = plan.cells.as_vec2() * unit.as_vec2() * plan.scale;
    let offset = ((viewport_pixels - used_pixels) / 2.0)
        .floor()
        .max(Vec2::ZERO);
    let translation = Vec2::new(
        camera_translation.x + visible_area.min.x + offset.x * world_per_pixel.x,
        camera_translation.y + visible_area.max.y - offset.y * world_per_pixel.y,
    );
    (translation, world_per_pixel * plan.scale)
}

/// The cameras a stack can be fitted to.
type CameraQuery<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        &'static Camera,
        &'static RenderTarget,
        &'static Transform,
        &'static Projection,
    ),
    With<Camera2d>,
>;

/// The single active `Camera2d` that draws to the primary window.
fn default_camera(
    cameras: &CameraQuery<'_, '_>,
    primary_window: &Query<Entity, With<PrimaryWindow>>,
) -> Option<Entity> {
    let mut matching = cameras.iter().filter(|(_, camera, target, _, _)| {
        camera.is_active
            && match target {
                RenderTarget::Window(WindowRef::Primary) => true,
                RenderTarget::Window(WindowRef::Entity(window)) => primary_window
                    .single()
                    .is_ok_and(|primary| primary == *window),
                _ => false,
            }
    });
    let first = matching.next()?;
    matching.next().is_none().then_some(first.0)
}

/// Fits every stack whose inputs changed since its last fit.
pub(super) fn fit_stacks_to_window(
    mut commands: Commands,
    mut stacks: Query<(Entity, &FitToWindow, &mut FitState, &mut Transform), Without<Camera>>,
    cameras: CameraQuery,
    primary_window: Query<Entity, With<PrimaryWindow>>,
    lookups: FitLookups,
    mut ambiguity_warned: Local<bool>,
    mut stacks_warned: Local<EntityHashSet>,
) {
    stacks_warned.retain(|&stack| stacks.contains(stack));
    let default = default_camera(&cameras, &primary_window);
    for (stack, fitting, mut state, mut transform) in &mut stacks {
        let camera_entity = match (fitting.camera, default) {
            (Some(camera), _) | (None, Some(camera)) => camera,
            (None, None) => {
                if !*ambiguity_warned {
                    *ambiguity_warned = true;
                    warn!(
                        "Stack {stack} has FitToWindow, but there is not exactly one Camera2d on \
                         the primary window; use in_camera to pick one"
                    );
                }
                continue;
            }
        };
        let Ok((_, camera, _, camera_transform, projection)) = cameras.get(camera_entity) else {
            if stacks_warned.insert(stack) {
                warn!(
                    "Stack {stack} has FitToWindow, but its camera {camera_entity} is not a \
                     Camera2d; the stack is not fitted"
                );
            }
            continue;
        };
        let Projection::Orthographic(orthographic) = projection else {
            if stacks_warned.insert(stack) {
                warn!(
                    "Stack {stack} has FitToWindow, but camera {camera_entity} has no \
                     orthographic projection; the stack is not fitted"
                );
            }
            continue;
        };
        stacks_warned.remove(&stack);
        // Both are normal while the camera or the font is still starting up.
        let (Some(viewport), Some(unit)) = (
            camera.physical_viewport_size(),
            lookups.units.stack_unit(stack),
        ) else {
            continue;
        };
        // The minimum that decides the fit, so a moved panel changes the inputs and refits.
        let mut effective = fitting.clone();
        if fitting.around_panels {
            effective.minimum_cells =
                fitting
                    .minimum_cells
                    .max(panel_extent(stack, &lookups.children, &lookups.panels));
        }
        let inputs = FitInputs {
            fitting: effective,
            viewport,
            unit,
            visible_area: orthographic.area,
            camera_translation: camera_transform.translation.truncate(),
        };
        if state.inputs.as_ref() == Some(&inputs) {
            continue;
        }
        let was_filling = state
            .inputs
            .as_ref()
            .and_then(|previous| previous.fitting.fills.clone());
        state.inputs = Some(inputs.clone());
        let Some(plan) = plan_fit(viewport, unit, &inputs.fitting) else {
            state.plan = None;
            continue;
        };
        let (translation, scale) = placement(
            inputs.visible_area,
            inputs.camera_translation,
            viewport,
            plan,
            unit,
        );
        if transform.translation.truncate() != translation || transform.scale.truncate() != scale {
            transform.translation.x = translation.x;
            transform.translation.y = translation.y;
            transform.scale.x = scale.x;
            transform.scale.y = scale.y;
        }
        let fills_changed = was_filling != fitting.fills;
        let plan_changed = state.plan != Some(plan);
        if !plan_changed && !fills_changed {
            continue;
        }
        let cells_changed = state
            .plan
            .is_none_or(|previous| previous.cells != plan.cells);
        state.plan = Some(plan);
        if plan_changed && plan.scale < 1.0 {
            warn!(
                "Stack {stack} does not fit at scale 1, so it is drawn at scale {:.2} and glyphs \
                 are blurred",
                plan.scale
            );
        }
        let resize_fills = fitting.fills.as_ref().or(was_filling.as_ref());
        if let Some(fills) = resize_fills
            && (cells_changed || fills_changed)
        {
            commands
                .entity(stack)
                .resize_layers_in_cells(plan.cells, fills);
        }
        if plan_changed {
            commands.trigger(GridFitted {
                entity: stack,
                cells: plan.cells,
                scale: plan.scale,
            });
        }
    }
}

/// Saves [`FitToWindow`], rebuilds the fit state, and registers the fitting system.
pub(super) fn add_window_fit_systems(app: &mut App) {
    app.register_saved_component::<FitToWindow>()
        .register_rebuilt_component::<FitState>();
    add_fit_system(app);
}

/// Registers the fitting system with its order.
fn add_fit_system(app: &mut App) {
    app.add_systems(
        PostUpdate,
        fit_stacks_to_window
            .after(CameraUpdateSystems)
            .before(TransformSystems::Propagate)
            // The resize commands it queues must be applied before panels are sized and the grids
            // are synced, or a filling stack shows its old size for a frame.
            .before(PanelSystems::Sizing)
            .before(TerminalSystems::SyncGrids),
    );
}

#[cfg(test)]
mod tests {
    use bevy::camera::Viewport;

    use super::*;
    use crate::terminal::{
        CellRectangle, GlyphFonts, GridCanvas, GridFont, GridStack, Panel, StackCellFont, Terminal,
        TerminalGrid,
    };

    const UNIT: UVec2 = UVec2::new(16, 16);

    fn assert_close(actual: Vec2, expected: Vec2) {
        assert!(
            actual.abs_diff_eq(expected, 1e-3),
            "{actual} is not {expected}"
        );
    }

    #[derive(Resource, Default)]
    struct FittedLog(Vec<GridFitted>);

    fn fit_app() -> App {
        let mut app = App::new();
        app.init_resource::<GlyphFonts>()
            .init_resource::<FittedLog>()
            .add_observer(|fitted: On<GridFitted>, mut log: ResMut<FittedLog>| {
                log.0.push(*fitted);
            })
            .add_systems(Update, fit_stacks_to_window);
        app.world_mut()
            .resource_mut::<GlyphFonts>()
            .insert_for_test(GridFont::SAIKSISTT_16X16, UNIT);
        app
    }

    fn camera_view(size: UVec2) -> (Camera, Projection) {
        let camera = Camera {
            viewport: Some(Viewport {
                physical_position: UVec2::ZERO,
                physical_size: size,
                depth: 0.0..1.0,
            }),
            ..default()
        };
        let projection = Projection::Orthographic(OrthographicProjection {
            area: Rect::from_center_size(Vec2::ZERO, size.as_vec2()),
            ..OrthographicProjection::default_2d()
        });
        (camera, projection)
    }

    fn spawn_camera(world: &mut World, size: UVec2) -> Entity {
        world.spawn((Camera2d, camera_view(size))).id()
    }

    fn spawn_stack(world: &mut World, fitting: FitToWindow) -> Entity {
        let layer = || {
            (
                TerminalGrid::from(GridCanvas::new(2, 2, Cell::default())),
                GridFont::SAIKSISTT_16X16,
            )
        };
        world
            .spawn((
                GridStack,
                StackCellFont::new(GridFont::SAIKSISTT_16X16),
                fitting,
                children![layer(), layer()],
            ))
            .id()
    }

    fn layer_size(app: &App, stack: Entity) -> UVec2 {
        let layers: Vec<Entity> = app
            .world()
            .get::<Children>(stack)
            .map_or_else(Vec::new, |children| children.iter().collect());
        layers
            .iter()
            .map(|&layer| {
                let grid = app.world().get::<TerminalGrid>(layer).unwrap();
                UVec2::new(grid.width(), grid.height())
            })
            .reduce(|first, second| {
                assert_eq!(first, second, "both layers share the stack's unit");
                first
            })
            .unwrap()
    }

    fn fitted_count(app: &App) -> usize {
        app.world().resource::<FittedLog>().0.len()
    }

    #[test]
    fn the_fit_system_fits_refits_resizes_and_skips_a_stack_with_a_missing_camera() {
        let mut app = fit_app();
        let camera = spawn_camera(app.world_mut(), UVec2::new(1280, 720));
        let stack = spawn_stack(app.world_mut(), FitToWindow::new(UVec2::new(8, 8)));

        app.update();
        let transform = *app.world().get::<Transform>(stack).unwrap();
        assert_close(transform.translation.truncate(), Vec2::new(-320.0, 320.0));
        assert_close(transform.scale.truncate(), Vec2::splat(5.0));
        let log = &app.world().resource::<FittedLog>().0;
        assert_eq!(log.len(), 1);
        assert_eq!(
            log[0],
            GridFitted {
                entity: stack,
                cells: UVec2::new(8, 8),
                scale: 5.0
            }
        );

        app.update();
        assert_eq!(fitted_count(&app), 1);
        assert_eq!(*app.world().get::<Transform>(stack).unwrap(), transform);

        let fills: [Cell; 0] = [];
        app.world_mut()
            .get_mut::<FitToWindow>(stack)
            .unwrap()
            .set_filling(Some(&fills));
        app.update();
        assert_eq!(layer_size(&app, stack), UVec2::new(16, 9));
        assert_eq!(fitted_count(&app), 2);

        app.world_mut()
            .entity_mut(camera)
            .insert(camera_view(UVec2::new(1700, 720)));
        app.update();
        assert_eq!(layer_size(&app, stack), UVec2::new(21, 9));

        app.world_mut()
            .get_mut::<FitToWindow>(stack)
            .unwrap()
            .set_filling(None);
        app.update();
        assert_eq!(layer_size(&app, stack), UVec2::new(8, 8));

        let gone = spawn_camera(app.world_mut(), UVec2::new(100, 100));
        app.world_mut().despawn(gone);
        let orphan = spawn_stack(
            app.world_mut(),
            FitToWindow::new(UVec2::new(8, 8)).in_camera(gone),
        );
        let later = spawn_stack(
            app.world_mut(),
            FitToWindow::new(UVec2::new(4, 4)).in_camera(camera),
        );
        let before = fitted_count(&app);
        app.update();
        let log = &app.world().resource::<FittedLog>().0;
        assert_eq!(log.len(), before + 1);
        assert_eq!(log[before].entity, later);
        assert_eq!(
            *app.world().get::<Transform>(orphan).unwrap(),
            Transform::default()
        );
    }

    #[derive(Resource, Default)]
    struct SizeSeenAtSync(Vec<UVec2>);

    #[test]
    fn a_filling_stacks_grid_has_the_new_cell_count_when_the_grids_sync_in_the_same_update() {
        let mut app = App::new();
        app.init_resource::<GlyphFonts>()
            .init_resource::<SizeSeenAtSync>()
            .configure_sets(
                PostUpdate,
                TerminalSystems::SyncGrids.after(PanelSystems::Sizing),
            );
        add_fit_system(&mut app);
        app.add_systems(
            PostUpdate,
            (
                (|| {}).in_set(PanelSystems::Sizing),
                (|grids: Query<&TerminalGrid>, mut seen: ResMut<SizeSeenAtSync>| {
                    seen.0 = grids
                        .iter()
                        .map(|grid| UVec2::new(grid.width(), grid.height()))
                        .collect();
                })
                .in_set(TerminalSystems::SyncGrids),
            ),
        );
        app.world_mut()
            .resource_mut::<GlyphFonts>()
            .insert_for_test(GridFont::SAIKSISTT_16X16, UNIT);
        let camera = spawn_camera(app.world_mut(), UVec2::new(1280, 720));
        let fills: [Cell; 0] = [];
        spawn_stack(
            app.world_mut(),
            FitToWindow::new(UVec2::new(8, 8)).filling(&fills),
        );
        app.update();
        assert_eq!(
            app.world().resource::<SizeSeenAtSync>().0,
            [UVec2::new(16, 9); 2]
        );

        app.world_mut()
            .entity_mut(camera)
            .insert(camera_view(UVec2::new(1700, 720)));
        app.update();
        assert_eq!(
            app.world().resource::<SizeSeenAtSync>().0,
            [UVec2::new(21, 9); 2]
        );
    }

    #[test]
    fn filling_grows_a_terminals_base_grid_first_and_leaves_the_panel_rectangles() {
        let mut app = fit_app();
        spawn_camera(app.world_mut(), UVec2::new(1280, 720));
        let rectangle = CellRectangle::new(0, 0, 2, 2);
        let fills = [
            Cell::new('a', Color::WHITE, Color::BLACK),
            Cell::new('b', Color::WHITE, Color::BLACK),
        ];
        let terminal = app
            .world_mut()
            .spawn((
                Terminal::new(UVec2::new(4, 4), GridFont::SAIKSISTT_16X16),
                FitToWindow::new(UVec2::new(8, 8)).filling(&fills),
                children![(Panel::new(rectangle), GridFont::SAIKSISTT_16X16)],
            ))
            .id();
        app.update();
        let panel = app
            .world()
            .get::<Children>(terminal)
            .map(|children| children[0])
            .unwrap();
        let last_glyph = |entity: Entity| {
            let grid = app.world().get::<TerminalGrid>(entity).unwrap();
            let corner = IVec2::new(
                grid.width().cast_signed() - 1,
                grid.height().cast_signed() - 1,
            );
            (
                grid.width(),
                grid.height(),
                grid.get(corner).unwrap().glyph(),
            )
        };
        assert_eq!(last_glyph(terminal), (16, 9, 'a'));
        assert_eq!(last_glyph(panel), (16, 9, 'b'));
        assert_eq!(
            app.world().get::<Panel>(panel).unwrap().rectangle(),
            rectangle
        );
    }

    #[test]
    fn around_panels_measures_fixed_and_beside_panels_but_not_stack_relative_ones() {
        let mut app = fit_app();
        spawn_camera(app.world_mut(), UVec2::new(1280, 720));
        let stack = app
            .world_mut()
            .spawn((
                GridStack,
                StackCellFont::new(GridFont::SAIKSISTT_16X16),
                FitToWindow::around_panels(),
            ))
            .id();
        let board = app
            .world_mut()
            .spawn((Panel::new(CellRectangle::new(0, 0, 8, 8)), ChildOf(stack)))
            .id();
        let side = app
            .world_mut()
            .spawn((
                Panel::new(CellRectangle::new(8, 0, 10, 8)),
                PanelPlacement::right_of(board, UVec2::new(10, 8)),
                ChildOf(stack),
            ))
            .id();
        for placement in [PanelPlacement::in_stack(), PanelPlacement::inside(board)] {
            app.world_mut().spawn((
                Panel::new(CellRectangle::new(0, 0, 60, 40)),
                placement,
                ChildOf(stack),
            ));
        }
        app.update();
        assert_eq!(
            app.world().resource::<FittedLog>().0[0].cells,
            UVec2::new(18, 8)
        );

        app.world_mut()
            .get_mut::<Panel>(side)
            .unwrap()
            .set_rectangle(CellRectangle::new(8, 0, 20, 8));
        app.update();
        assert_eq!(
            app.world().resource::<FittedLog>().0.last().unwrap().cells,
            UVec2::new(28, 8)
        );

        let mut fitting = FitToWindow::new(UVec2::new(40, 2));
        assert!(!fitting.fits_around_panels());
        fitting.set_around_panels(true);
        assert!(fitting.fits_around_panels());
        app.world_mut().entity_mut(stack).insert(fitting);
        app.update();
        assert_eq!(
            app.world().resource::<FittedLog>().0.last().unwrap().cells,
            UVec2::new(40, 8)
        );
    }

    #[test]
    fn a_board_gets_the_largest_whole_scale() {
        let fitting = FitToWindow::new(UVec2::new(8, 8));
        let plan = plan_fit(UVec2::new(1280, 720), UNIT, &fitting).unwrap();
        assert_eq!(plan.cells, UVec2::new(8, 8));
        assert_eq!(plan.scale, 5.0);
    }

    #[test]
    fn filling_grows_the_cells_to_the_leftover_room() {
        let fitting = FitToWindow::new(UVec2::new(8, 8)).filling(&[]);
        let plan = plan_fit(UVec2::new(1280, 720), UNIT, &fitting).unwrap();
        assert_eq!(plan.cells, UVec2::new(16, 9));
        assert_eq!(plan.scale, 5.0);
    }

    #[test]
    fn a_window_too_small_for_scale_one_gets_a_fraction() {
        let fitting = FitToWindow::new(UVec2::new(8, 8));
        let plan = plan_fit(UVec2::new(64, 200), UNIT, &fitting).unwrap();
        assert_eq!(plan.cells, UVec2::new(8, 8));
        assert_eq!(plan.scale, 0.5);
    }

    #[test]
    fn an_empty_window_or_cell_gives_no_plan() {
        let fitting = FitToWindow::new(UVec2::new(8, 8));
        assert_eq!(plan_fit(UVec2::ZERO, UNIT, &fitting), None);
        assert_eq!(plan_fit(UVec2::new(100, 100), UVec2::ZERO, &fitting), None);
    }

    #[test]
    fn the_stack_is_centered_on_whole_pixels_in_a_plain_window() {
        let area = Rect::new(-640.0, -360.0, 640.0, 360.0);
        let plan = FitPlan {
            cells: UVec2::new(8, 8),
            scale: 5.0,
        };
        let (translation, scale) = placement(area, Vec2::ZERO, UVec2::new(1280, 720), plan, UNIT);
        // 640 pixels used: 320 left and 40 above.
        assert_close(translation, Vec2::new(-320.0, 320.0));
        assert_close(scale, Vec2::splat(5.0));
    }

    #[test]
    fn an_odd_leftover_rounds_the_corner_down_to_a_whole_pixel() {
        let area = Rect::new(-50.5, -50.5, 50.5, 50.5);
        let plan = FitPlan {
            cells: UVec2::new(1, 1),
            scale: 1.0,
        };
        let viewport = UVec2::splat(101);
        let (translation, _) = placement(area, Vec2::ZERO, viewport, plan, UVec2::splat(10));
        // 45.5 pixels of room on each side: the corner sits 45 pixels in.
        assert_close(translation, Vec2::new(-5.5, 5.5));
    }

    #[test]
    fn a_high_scale_factor_and_projection_scale_change_the_world_size_of_a_pixel() {
        // A 200 by 100 physical window at scale factor 2 is 100 by 50 logical; projection scale 2
        // makes the world area 200 by 100, so one physical pixel is one world unit.
        let area = Rect::new(-100.0, -50.0, 100.0, 50.0);
        let plan = FitPlan {
            cells: UVec2::new(2, 2),
            scale: 2.0,
        };
        let camera = Vec2::new(10.0, 20.0);
        let viewport = UVec2::new(200, 100);
        let (translation, scale) = placement(area, camera, viewport, plan, UVec2::splat(8));
        assert_close(scale, Vec2::splat(2.0));
        // 32 pixels used: 84 pixels left of it and 34 above it.
        assert_close(
            translation,
            Vec2::new(10.0 - 100.0 + 84.0, 20.0 + 50.0 - 34.0),
        );
    }
}
