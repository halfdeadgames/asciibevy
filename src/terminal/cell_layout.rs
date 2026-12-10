//! Laying out in cells: the cell size of every grid, and entities placed at a cell of another.
//!
//! [`GridCellSize`] lets code count in cells without looking fonts up. [`PlacedAtCell`] puts a
//! grid or a [`GridStack`] at a cell of another grid or stack, so two grids that sit side by side
//! never need pixel math. The "stack cells" rule decides what a cell is: a layer of a stack counts
//! cells in the stack's unit, which is the cell size of the font in the stack's [`StackCellFont`]
//! or, without one, of the stack's bottom layer (its first child with a [`TerminalGrid`]); a grid
//! that is not in a stack counts in its own cell size.

use bevy::{
    ecs::{
        entity::{EntityHashMap, EntityHashSet},
        lifecycle::Insert,
        reflect::ReflectComponent,
        system::SystemParam,
    },
    prelude::*,
    transform::TransformSystems,
};

use super::{
    GlyphFonts, GridFont, GridStack, LayerPlacement, TerminalGrid,
    layer_placement::apply_layer_placements, panel::PanelSystems, stack::place_stack_layers,
};
use crate::save_support::SaveStateAppExt;

/// Fixes the cell unit of a [`GridStack`] to the cell size of one font.
///
/// Put it on the stack entity. The stack's unit, which counts the cells of `LayerPlacement`
/// offsets on its layers, of a [`PlacedAtCell`] that targets the stack, and of
/// `resize_layers_in_cells`, is then the cell size of this font from `GlyphFonts`. Adding,
/// removing, or reordering layers never changes it. Without this component the unit is the cell
/// size of the stack's bottom layer, so moving a layer of another cell size to the bottom changes
/// every cell offset. While the font is not loaded the unit is unknown, and layers that need it
/// are skipped with one warning.
///
/// The font is read-only once built: make a new component to change it.
#[derive(Component, Reflect, Clone, Debug, PartialEq, Eq)]
#[reflect(Component)]
pub struct StackCellFont(GridFont);

impl StackCellFont {
    /// A stack unit of the cell size of `font`.
    pub const fn new(font: GridFont) -> Self {
        Self(font)
    }

    /// The font whose cell size is the stack's unit.
    pub const fn font(&self) -> &GridFont {
        &self.0
    }
}

/// The size of one cell of a grid in pixels, taken from the grid's [`GridFont`].
///
/// Every [`TerminalGrid`] has this component, and the library keeps it current: it is set when a
/// font is inserted or changed, and again when fonts finish loading, so a grid spawned before its
/// font loaded gets its size later. It is up to date before the `Update` schedule of the frame
/// after the grid spawns. Until the font is loaded the size is unknown and [`get`](Self::get)
/// gives `None`. Nothing outside the library writes it.
///
/// Savestates rebuild it from the font instead of saving it.
#[derive(Component, Reflect, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[reflect(Component, Default)]
pub struct GridCellSize(Option<UVec2>);

impl GridCellSize {
    /// The size of one cell in pixels (x is the width, y the height), or `None` while the grid's
    /// font is not loaded.
    pub const fn get(&self) -> Option<UVec2> {
        self.0
    }

    /// A known size of `size` pixels.
    pub(super) const fn known(size: UVec2) -> Self {
        Self(Some(size))
    }
}

/// The cell size that `font` gives, unknown when the font is not loaded.
fn size_for_font(fonts: &GlyphFonts, font: &GridFont) -> GridCellSize {
    fonts
        .get(font)
        .map_or_else(GridCellSize::default, |loaded| {
            GridCellSize::known(loaded.cell_size())
        })
}

/// Sets the size at once when a font is inserted, so code in the next `Update` can use it.
fn set_cell_size_on_font_insert(
    on: On<Insert<GridFont>>,
    fonts: Res<GlyphFonts>,
    mut grids: Query<(&GridFont, &mut GridCellSize)>,
) {
    // A font on an entity without a size yet (the grid is inserted later) is caught by the
    // PostUpdate refresh, because a new `GridCellSize` always gets refreshed.
    let Ok((font, mut size)) = grids.get_mut(on.entity) else {
        return;
    };
    size.set_if_neq(size_for_font(&fonts, font));
}

/// Brings every cell size up to date after fonts loaded, a font changed, or a size was added.
pub(super) fn refresh_grid_cell_sizes(
    fonts: Res<GlyphFonts>,
    mut grids: Query<(Ref<GridFont>, &mut GridCellSize)>,
) {
    let fonts_changed = fonts.is_changed();
    for (font, mut size) in &mut grids {
        if fonts_changed || font.is_changed() || size.is_added() {
            size.set_if_neq(size_for_font(&fonts, &font));
        }
    }
}

/// Looks up the cell unit of a [`GridStack`]: the size in pixels that its cell offsets, panels,
/// and [`PlacedAtCell`] targets count in.
///
/// Take it as a system parameter when code has to turn cells of a stack into pixels, for example
/// to position a world-space sprite over a stack cell or to size a window around a panel:
///
/// ```ignore
/// fn pixels_per_stack_cell(units: StackCellUnits, stack: Single<Entity, With<GridStack>>) {
///     let unit: Option<UVec2> = units.stack_unit(*stack);
/// }
/// ```
#[derive(SystemParam)]
pub struct StackCellUnits<'w, 's> {
    parents: Query<'w, 's, &'static ChildOf>,
    stacks: Query<'w, 's, &'static Children, With<GridStack>>,
    stack_fonts: Query<'w, 's, &'static StackCellFont>,
    sizes: Query<'w, 's, &'static GridCellSize>,
    grids: Query<'w, 's, (), With<TerminalGrid>>,
    fonts: Option<Res<'w, GlyphFonts>>,
}

impl StackCellUnits<'_, '_> {
    /// Whether `layer`'s parent is a [`GridStack`].
    fn in_stack(&self, layer: Entity) -> bool {
        self.parents
            .get(layer)
            .is_ok_and(|child_of| self.stacks.contains(child_of.parent()))
    }

    /// The size of one cell of `stack` in pixels (x is the width, y the height): the cell size of
    /// its [`StackCellFont`], else of its bottom layer, the first child with a grid.
    ///
    /// It is `None` when `stack` is not a [`GridStack`], has no layer with a grid yet, or the
    /// font that decides the unit is not loaded. Try again next frame in the last case.
    #[must_use]
    pub fn stack_unit(&self, stack: Entity) -> Option<UVec2> {
        if let Ok(stack_font) = self.stack_fonts.get(stack) {
            let loaded = self.fonts.as_ref()?.get(stack_font.font())?;
            return Some(loaded.cell_size());
        }
        let children = self.stacks.get(stack).ok()?;
        let bottom = children.iter().find(|&child| self.grids.contains(child))?;
        self.sizes.get(bottom).ok()?.get()
    }

    /// The cell unit of a layer: its stack's unit when its parent is a stack, else its own size.
    pub(super) fn layer_unit(&self, layer: Entity) -> Option<UVec2> {
        if let Ok(child_of) = self.parents.get(layer)
            && self.stacks.contains(child_of.parent())
        {
            return self.stack_unit(child_of.parent());
        }
        self.sizes.get(layer).ok()?.get()
    }

    /// The cell unit of a placement target: a stack's unit for a stack, else the grid's.
    fn target_unit(&self, target: Entity) -> Option<UVec2> {
        if self.stacks.contains(target) {
            self.stack_unit(target)
        } else {
            self.layer_unit(target)
        }
    }
}

/// Puts this grid or [`GridStack`] at a cell of another one.
///
/// The entity's top-left corner lands at the top-left corner of `relative_to` plus `cell` cells,
/// where `cell` counts x to the right and y down (a negative cell moves left or up), and a cell is
/// the cell unit of `relative_to`: its own cell size for a grid, and for a stack its
/// [`StackCellFont`] or else its bottom layer's cell size (so reordering layers changes the unit
/// in that fallback case). Only the entity's `Transform` x and y are written, every frame in
/// `PostUpdate`; z is never touched, so set it yourself for draw order. Only the target's
/// `Transform` x and y are read: a `LayerPlacement` zoom, rotation, or parallax on the target is
/// ignored. Two grids beside each other, such as a side panel at column 60 of a map, need no
/// pixel math:
///
/// ```ignore
/// commands.spawn((panel_grid, PlacedAtCell::new(map_stack, IVec2::new(60, 0))));
/// ```
///
/// Chains work: a placed entity can be the target of another, and they resolve in the right order
/// within one frame. Both entities must have the same parent (or both none). A missing target,
/// different parents, a chain that loops, or a target whose cell size is not known yet leaves the
/// entity where it is and logs one warning. Do not also give the entity a
/// [`LayerPlacement`](super::LayerPlacement), and do not put it on a layer of a [`GridStack`]
/// (the stack and `LayerPlacement` place layers): both are warned about once, and the placement
/// still runs.
#[derive(Component, Reflect, Clone, Copy, Debug, PartialEq, Eq)]
#[reflect(Component)]
#[require(Transform)]
pub struct PlacedAtCell {
    #[entities]
    relative_to: Entity,
    cell: IVec2,
}

impl PlacedAtCell {
    /// Places the entity at `cell` cells right of and below the top-left corner of `relative_to`.
    pub const fn new(relative_to: Entity, cell: IVec2) -> Self {
        Self { relative_to, cell }
    }

    /// The grid or stack this entity is placed against.
    pub const fn relative_to(&self) -> Entity {
        self.relative_to
    }

    /// The cell, counted from the top-left corner of the target: x right, y down.
    pub const fn cell(&self) -> IVec2 {
        self.cell
    }

    /// Replaces the cell, counted from the top-left corner of the target: x right, y down.
    pub const fn set_cell(&mut self, cell: IVec2) {
        self.cell = cell;
    }
}

/// Why a [`PlacedAtCell`] could not be resolved this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PlacementProblem {
    /// The entity has no `Transform` to write.
    NoTransform,
    /// The target has no `Transform` or no longer exists.
    MissingTarget,
    /// The entity and its target have different parents.
    DifferentParents,
    /// The target's cell size is not known (its font is not loaded).
    UnknownCellUnit,
    /// The chain of targets leads back to the entity.
    Loop,
}

impl std::fmt::Display for PlacementProblem {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match self {
            Self::NoTransform => "it has no Transform",
            Self::MissingTarget => "its target does not exist or has no Transform",
            Self::DifferentParents => "it and its target have different parents",
            Self::UnknownCellUnit => "its target's cell size is not known",
            Self::Loop => "its chain of targets loops",
        };
        formatter.write_str(text)
    }
}

/// How many targets sit between `entity` and an entity that is not itself placed, or `None` when
/// the chain loops.
fn chain_depth(entity: Entity, targets: &EntityHashMap<Entity>) -> Option<usize> {
    let mut depth = 0;
    let mut current = entity;
    while let Some(&next) = targets.get(&current) {
        depth += 1;
        if depth > targets.len() {
            return None;
        }
        current = next;
    }
    Some(depth)
}

/// The x and y that put `entity` at its cell, from its target's current `Transform`.
fn placed_translation(
    entity: Entity,
    placed: &PlacedAtCell,
    parents: &Query<&ChildOf>,
    transforms: &Query<&mut Transform>,
    units: &StackCellUnits,
) -> Result<Vec2, PlacementProblem> {
    let target = transforms
        .get(placed.relative_to)
        .map_err(|_| PlacementProblem::MissingTarget)?;
    let parent_of = |child: Entity| parents.get(child).ok().map(ChildOf::parent);
    if parent_of(entity) != parent_of(placed.relative_to) {
        return Err(PlacementProblem::DifferentParents);
    }
    let unit = units
        .target_unit(placed.relative_to)
        .ok_or(PlacementProblem::UnknownCellUnit)?;
    let step = placed.cell.as_vec2() * unit.as_vec2();
    // Cells grow down, while the world's y grows up.
    Ok(Vec2::new(
        target.translation.x + step.x,
        target.translation.y - step.y,
    ))
}

/// Writes the `Transform` x and y of every entity with a [`PlacedAtCell`], targets first.
fn place_entities_at_cells(
    placed: Query<(Entity, &PlacedAtCell)>,
    parents: Query<&ChildOf>,
    mut transforms: Query<&mut Transform>,
    layer_placements: Query<(), With<LayerPlacement>>,
    units: StackCellUnits,
    mut warned: Local<EntityHashSet>,
    mut misuse_warned: Local<EntityHashSet>,
) {
    warned.retain(|&entity| placed.contains(entity));
    misuse_warned.retain(|&entity| placed.contains(entity));
    for (entity, _) in &placed {
        let misuse = if layer_placements.contains(entity) {
            Some("it also has a LayerPlacement, and both write its Transform")
        } else if units.in_stack(entity) {
            Some("it is a layer of a GridStack, which places its layers")
        } else {
            None
        };
        match misuse {
            Some(reason) => {
                if misuse_warned.insert(entity) {
                    warn!("Entity {entity} has a PlacedAtCell, but {reason}");
                }
            }
            None => {
                misuse_warned.remove(&entity);
            }
        }
    }
    let targets: EntityHashMap<Entity> = placed
        .iter()
        .map(|(entity, placed)| (entity, placed.relative_to))
        .collect();
    let mut order: Vec<(Option<usize>, Entity, PlacedAtCell)> = placed
        .iter()
        .map(|(entity, placed)| (chain_depth(entity, &targets), entity, *placed))
        .collect();
    // A target that is itself placed has a larger depth than its own target, so it comes later.
    order.sort_by_key(|(depth, _, _)| depth.unwrap_or(usize::MAX));
    for (depth, entity, placed) in order {
        let translation = if depth.is_none() {
            Err(PlacementProblem::Loop)
        } else {
            placed_translation(entity, &placed, &parents, &transforms, &units)
        };
        let outcome = translation.and_then(|translation| {
            write_translation(transforms.reborrow(), entity, translation)
                .ok_or(PlacementProblem::NoTransform)
        });
        match outcome {
            Ok(()) => {
                warned.remove(&entity);
            }
            Err(problem) => {
                if warned.insert(entity) {
                    warn!("Entity {entity} cannot be placed at a cell: {problem}");
                }
            }
        }
    }
}

/// Sets the x and y of `entity`'s `Transform`, only when they differ. `None` when it has none.
fn write_translation(
    mut transforms: Query<&mut Transform>,
    entity: Entity,
    translation: Vec2,
) -> Option<()> {
    let mut transform = transforms.get_mut(entity).ok()?;
    if transform.translation.x != translation.x || transform.translation.y != translation.y {
        transform.translation.x = translation.x;
        transform.translation.y = translation.y;
    }
    Some(())
}

/// Saves [`PlacedAtCell`], rebuilds [`GridCellSize`], and registers the systems that keep sizes
/// and placements current. Cell sizes refresh in `PreUpdate` and again in `PostUpdate` before any
/// layout reads them, so layout is never a frame late. Placements are written in `PostUpdate`
/// after the stack and layer placement systems and before transforms propagate.
pub(super) fn add_cell_layout_systems(app: &mut App) {
    app.register_rebuilt_component::<GridCellSize>()
        .register_saved_component::<PlacedAtCell>()
        .register_saved_component::<StackCellFont>()
        .add_observer(set_cell_size_on_font_insert)
        .add_systems(PreUpdate, refresh_grid_cell_sizes)
        .add_systems(
            PostUpdate,
            (
                refresh_grid_cell_sizes
                    .in_set(PanelSystems::Bounds)
                    .before(apply_layer_placements)
                    .before(place_entities_at_cells),
                place_entities_at_cells
                    .after(place_stack_layers)
                    .after(apply_layer_placements)
                    .before(TransformSystems::Propagate),
            ),
        );
}

#[cfg(test)]
mod tests {
    use bevy::ecs::system::RunSystemOnce;

    use super::*;
    use crate::terminal::{Cell, GridCanvas};

    const WIDE: GridFont = GridFont::SAIKSISTT_16X16;
    const HALF: GridFont = GridFont::SAIKSISTT_8X16;

    fn app_with_fonts() -> App {
        let mut app = App::new();
        app.init_resource::<GlyphFonts>()
            .add_observer(set_cell_size_on_font_insert)
            .add_systems(PreUpdate, refresh_grid_cell_sizes)
            .add_systems(PostUpdate, place_entities_at_cells);
        load_test_fonts(&mut app);
        app
    }

    fn load_test_fonts(app: &mut App) {
        let mut fonts = app.world_mut().resource_mut::<GlyphFonts>();
        fonts.insert_for_test(WIDE, UVec2::new(16, 16));
        fonts.insert_for_test(HALF, UVec2::new(8, 16));
    }

    fn grid(font: GridFont) -> impl Bundle {
        (
            TerminalGrid::from(GridCanvas::new(2, 2, Cell::default())),
            font,
        )
    }

    fn size_of(app: &App, entity: Entity) -> Option<UVec2> {
        app.world()
            .get::<GridCellSize>(entity)
            .and_then(GridCellSize::get)
    }

    fn corner_of(app: &App, entity: Entity) -> Option<Vec3> {
        app.world()
            .get::<Transform>(entity)
            .map(|transform| transform.translation)
    }

    #[test]
    fn a_grid_knows_its_cell_size_as_soon_as_it_spawns() {
        let mut app = app_with_fonts();
        let grid = app.world_mut().spawn(self::grid(HALF)).id();
        assert_eq!(size_of(&app, grid), Some(UVec2::new(8, 16)));
    }

    #[test]
    fn a_grid_spawned_before_its_font_loaded_gets_its_size_later() {
        let mut app = App::new();
        app.init_resource::<GlyphFonts>()
            .add_observer(set_cell_size_on_font_insert)
            .add_systems(PreUpdate, refresh_grid_cell_sizes);
        let grid = app.world_mut().spawn(self::grid(WIDE)).id();
        app.update();
        assert_eq!(size_of(&app, grid), None);
        load_test_fonts(&mut app);
        app.update();
        assert_eq!(size_of(&app, grid), Some(UVec2::new(16, 16)));
    }

    #[test]
    fn changing_the_font_changes_the_cell_size() {
        let mut app = app_with_fonts();
        let grid = app.world_mut().spawn(self::grid(WIDE)).id();
        app.world_mut().entity_mut(grid).insert(HALF);
        assert_eq!(size_of(&app, grid), Some(UVec2::new(8, 16)));
        app.world_mut()
            .entity_mut(grid)
            .insert(GridFont::named_static("never loaded"));
        assert_eq!(size_of(&app, grid), None);
    }

    #[test]
    fn a_font_on_an_entity_without_a_grid_is_ignored() {
        let mut app = app_with_fonts();
        let entity = app.world_mut().spawn(WIDE).id();
        assert!(app.world().get::<GridCellSize>(entity).is_none());
    }

    #[test]
    fn units_follow_the_stack_cells_rule() {
        let mut app = app_with_fonts();
        let stack = app.world_mut().spawn(GridStack).id();
        let bottom = app.world_mut().spawn((grid(WIDE), ChildOf(stack))).id();
        let text = app.world_mut().spawn((grid(HALF), ChildOf(stack))).id();
        let standalone = app.world_mut().spawn(grid(HALF)).id();
        let units = app
            .world_mut()
            .run_system_once(move |units: StackCellUnits| {
                (
                    units.layer_unit(bottom),
                    units.layer_unit(text),
                    units.layer_unit(standalone),
                    units.stack_unit(stack),
                )
            })
            .unwrap();
        let wide = Some(UVec2::new(16, 16));
        assert_eq!(units, (wide, wide, Some(UVec2::new(8, 16)), wide));
    }

    fn unit_of_first_layer_when_half_width_is_bottom(with_stack_font: bool) -> Option<UVec2> {
        let mut app = app_with_fonts();
        let stack = app.world_mut().spawn(GridStack).id();
        if with_stack_font {
            app.world_mut()
                .entity_mut(stack)
                .insert(StackCellFont::new(WIDE));
        }
        let text = app.world_mut().spawn((grid(HALF), ChildOf(stack))).id();
        app.world_mut().spawn((grid(WIDE), ChildOf(stack)));
        app.world_mut()
            .run_system_once(move |units: StackCellUnits| units.layer_unit(text))
            .unwrap()
    }

    #[test]
    fn a_stack_cell_font_keeps_the_unit_whatever_layer_is_at_the_bottom() {
        assert_eq!(
            unit_of_first_layer_when_half_width_is_bottom(true),
            Some(UVec2::new(16, 16))
        );
    }

    #[test]
    fn without_a_stack_cell_font_the_bottom_layer_gives_the_unit() {
        assert_eq!(
            unit_of_first_layer_when_half_width_is_bottom(false),
            Some(UVec2::new(8, 16))
        );
    }

    #[test]
    fn a_stack_cell_font_that_is_not_loaded_gives_an_unknown_unit() {
        let mut app = app_with_fonts();
        let stack = app
            .world_mut()
            .spawn(StackCellFont::new(GridFont::named_static("never loaded")))
            .id();
        let layer = app.world_mut().spawn((grid(WIDE), ChildOf(stack))).id();
        app.world_mut().entity_mut(stack).insert(GridStack);
        let unit = app
            .world_mut()
            .run_system_once(move |units: StackCellUnits| units.layer_unit(layer))
            .unwrap();
        assert_eq!(unit, None);
        assert_eq!(StackCellFont::new(WIDE).font(), &GridFont::SAIKSISTT_16X16);
    }

    #[test]
    fn a_placed_at_cell_on_a_layer_placement_entity_still_places() {
        let mut app = app_with_fonts();
        let map = app
            .world_mut()
            .spawn((grid(WIDE), Transform::default()))
            .id();
        let both = app
            .world_mut()
            .spawn((
                grid(WIDE),
                LayerPlacement::new(),
                PlacedAtCell::new(map, IVec2::new(1, 0)),
            ))
            .id();
        app.update();
        assert_eq!(corner_of(&app, both), Some(Vec3::new(16.0, 0.0, 0.0)));
    }

    #[test]
    fn a_placed_at_cell_on_a_stack_layer_is_reported_by_in_stack() {
        let mut app = app_with_fonts();
        let stack = app.world_mut().spawn(GridStack).id();
        let layer = app.world_mut().spawn((grid(WIDE), ChildOf(stack))).id();
        let free = app.world_mut().spawn(grid(WIDE)).id();
        let flags = app
            .world_mut()
            .run_system_once(move |units: StackCellUnits| {
                (units.in_stack(layer), units.in_stack(free))
            })
            .unwrap();
        assert_eq!(flags, (true, false));
    }

    #[test]
    fn a_grid_inserted_after_its_font_still_gets_its_size() {
        let mut app = app_with_fonts();
        app.add_systems(
            PostUpdate,
            refresh_grid_cell_sizes.before(place_entities_at_cells),
        );
        let entity = app.world_mut().spawn(WIDE).id();
        app.world_mut()
            .entity_mut(entity)
            .insert(TerminalGrid::from(GridCanvas::new(1, 1, Cell::default())));
        app.update();
        assert_eq!(size_of(&app, entity), Some(UVec2::new(16, 16)));
    }

    #[test]
    fn a_grid_is_placed_at_a_cell_of_another() {
        let mut app = app_with_fonts();
        let map = app
            .world_mut()
            .spawn((grid(WIDE), Transform::from_xyz(-100.0, 50.0, 0.25)))
            .id();
        let panel = app
            .world_mut()
            .spawn((
                grid(HALF),
                PlacedAtCell::new(map, IVec2::new(3, 2)),
                Transform::from_xyz(0.0, 0.0, 0.5),
            ))
            .id();
        app.update();
        assert_eq!(corner_of(&app, panel), Some(Vec3::new(-52.0, 18.0, 0.5)));
    }

    #[test]
    fn a_stack_target_counts_cells_of_its_bottom_layer() {
        let mut app = app_with_fonts();
        let stack = app
            .world_mut()
            .spawn((GridStack, Transform::from_xyz(10.0, 0.0, 0.0)))
            .id();
        app.world_mut().spawn((grid(WIDE), ChildOf(stack)));
        app.world_mut().spawn((grid(HALF), ChildOf(stack)));
        let beside = app
            .world_mut()
            .spawn((grid(HALF), PlacedAtCell::new(stack, IVec2::new(4, 0))))
            .id();
        let below = app
            .world_mut()
            .spawn((GridStack, PlacedAtCell::new(stack, IVec2::new(0, 1))))
            .id();
        app.update();
        assert_eq!(corner_of(&app, beside), Some(Vec3::new(74.0, 0.0, 0.0)));
        assert_eq!(corner_of(&app, below), Some(Vec3::new(10.0, -16.0, 0.0)));
    }

    #[test]
    fn a_moving_target_moves_the_placed_entity_in_the_same_frame() {
        let mut app = app_with_fonts();
        let map = app
            .world_mut()
            .spawn((grid(WIDE), Transform::default()))
            .id();
        let panel = app
            .world_mut()
            .spawn((grid(WIDE), PlacedAtCell::new(map, IVec2::new(1, 1))))
            .id();
        app.update();
        assert_eq!(corner_of(&app, panel), Some(Vec3::new(16.0, -16.0, 0.0)));
        if let Some(mut transform) = app.world_mut().get_mut::<Transform>(map) {
            transform.translation.x = 40.0;
        }
        if let Some(mut placed) = app.world_mut().get_mut::<PlacedAtCell>(panel) {
            placed.set_cell(IVec2::new(2, 0));
        }
        app.update();
        assert_eq!(corner_of(&app, panel), Some(Vec3::new(72.0, 0.0, 0.0)));
    }

    #[test]
    fn a_chain_resolves_in_order_whatever_the_spawn_order() {
        let mut app = app_with_fonts();
        let first = app
            .world_mut()
            .spawn((grid(WIDE), Transform::default()))
            .id();
        let third = app.world_mut().spawn(grid(WIDE)).id();
        let second = app
            .world_mut()
            .spawn((grid(WIDE), PlacedAtCell::new(first, IVec2::new(1, 0))))
            .id();
        app.world_mut()
            .entity_mut(third)
            .insert(PlacedAtCell::new(second, IVec2::new(0, 2)));
        app.update();
        assert_eq!(corner_of(&app, second), Some(Vec3::new(16.0, 0.0, 0.0)));
        assert_eq!(corner_of(&app, third), Some(Vec3::new(16.0, -32.0, 0.0)));
    }

    #[test]
    fn a_missing_target_leaves_the_entity_where_it_is() {
        let mut app = app_with_fonts();
        let gone = app.world_mut().spawn_empty().id();
        app.world_mut().entity_mut(gone).despawn();
        let panel = app
            .world_mut()
            .spawn((
                grid(WIDE),
                PlacedAtCell::new(gone, IVec2::new(1, 1)),
                Transform::from_xyz(5.0, 6.0, 0.0),
            ))
            .id();
        app.update();
        app.update();
        assert_eq!(corner_of(&app, panel), Some(Vec3::new(5.0, 6.0, 0.0)));
    }

    #[test]
    fn different_parents_or_a_loop_leave_the_entity_where_it_is() {
        let mut app = app_with_fonts();
        let parent = app.world_mut().spawn(Transform::default()).id();
        let child = app.world_mut().spawn((grid(WIDE), ChildOf(parent))).id();
        let root = app
            .world_mut()
            .spawn((
                grid(WIDE),
                PlacedAtCell::new(child, IVec2::ONE),
                Transform::from_xyz(1.0, 2.0, 0.0),
            ))
            .id();
        let looped = app.world_mut().spawn(grid(WIDE)).id();
        app.world_mut()
            .entity_mut(looped)
            .insert((PlacedAtCell::new(looped, IVec2::ONE), Transform::default()));
        app.update();
        assert_eq!(corner_of(&app, root), Some(Vec3::new(1.0, 2.0, 0.0)));
        assert_eq!(corner_of(&app, looped), Some(Vec3::ZERO));
    }

    #[test]
    fn an_unknown_cell_size_leaves_the_entity_where_it_is() {
        let mut app = app_with_fonts();
        let unloaded = app
            .world_mut()
            .spawn((
                grid(GridFont::named_static("never loaded")),
                Transform::default(),
            ))
            .id();
        let panel = app
            .world_mut()
            .spawn((
                grid(WIDE),
                PlacedAtCell::new(unloaded, IVec2::ONE),
                Transform::from_xyz(3.0, 4.0, 0.0),
            ))
            .id();
        app.update();
        assert_eq!(corner_of(&app, panel), Some(Vec3::new(3.0, 4.0, 0.0)));
    }

    #[test]
    fn placed_at_cell_reports_its_parts() {
        let target = Entity::PLACEHOLDER;
        let mut placed = PlacedAtCell::new(target, IVec2::new(1, 2));
        assert_eq!(placed.relative_to(), target);
        assert_eq!(placed.cell(), IVec2::new(1, 2));
        placed.set_cell(IVec2::new(-1, 0));
        assert_eq!(placed.cell(), IVec2::new(-1, 0));
    }
}
