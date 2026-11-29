//! Layer stacks: several grids drawn on top of each other from one shared top-left corner.

use bevy::{
    ecs::{entity::EntityHashSet, system::EntityCommands},
    prelude::*,
    transform::TransformSystems,
};

use super::{
    Cell, DirtyCells, GlyphFonts, GridFont, LayerPlacement, TerminalGrid, font::LoadedFont,
};

/// The z distance between two neighboring layers of a stack. A power of two, so layer depths are
/// exact in `f32` and a whole stack of up to 1024 layers stays inside one z unit. A stack with
/// more layers keeps every layer from index 1023 up at the same depth and logs a warning.
pub const LAYER_DEPTH_STEP: f32 = 1.0 / 1024.0;

/// The highest layer index that still gets its own depth.
const HIGHEST_DEPTH_LAYER: usize = 1023;

/// Marks an entity as a stack of grid layers. Its `Transform` is the top-left corner of every
/// layer.
///
/// The layers are the stack's children that have a [`TerminalGrid`]; their order in `Children` is
/// the draw order, first is the bottom. Children without a [`TerminalGrid`] are skipped and do
/// not count toward layer indexes. Edit the stack with [`GridStackCommands`].
///
/// Layers are placed again whenever the stack's `Children` change. Adding or removing a
/// [`TerminalGrid`] on an existing child does not change them, so give a child its grid before
/// attaching it.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component)]
#[require(Transform, Visibility)]
pub struct GridStack;

/// Adds and rearranges the layers of a [`GridStack`] entity.
///
/// Every layer index means the position among the stack's grid layers, 0 is the bottom. The
/// bundle of a new layer must contain a [`TerminalGrid`] and a [`GridFont`](super::GridFont); a
/// `Transform` and `Visibility` are added when it has none. Give the bundle the `Saved` marker
/// when the stack is saved, so savestates keep the parent and child link.
///
/// There are no hide and show methods: set the layer's `Visibility` instead.
pub trait GridStackCommands {
    /// Spawns `layer` as the top layer of the stack and returns its entity.
    fn push_layer(&mut self, layer: impl Bundle) -> Entity;

    /// Spawns `layer` at `layer_index` and returns its entity. An index equal to the layer count
    /// means the top. A larger index logs a warning and puts the layer on top.
    fn insert_layer(&mut self, layer_index: usize, layer: impl Bundle) -> Entity;

    /// Moves the layer at `from_layer_index` so it ends up at `to_layer_index`. An index out of
    /// range logs a warning and changes nothing.
    fn move_layer(&mut self, from_layer_index: usize, to_layer_index: usize) -> &mut Self;

    /// Despawns the layer at `layer_index` with its drawing child. An index out of range logs a
    /// warning and changes nothing.
    fn remove_layer(&mut self, layer_index: usize) -> &mut Self;

    /// Resizes every layer so the stack covers `pixel_size` screen pixels.
    ///
    /// Each layer gets `pixel_size` divided by its font's cell size, rounded down to whole cells,
    /// so layers with different fonts end up with different cell counts. Each layer keeps its
    /// top-left cells, and new cells get that layer's fill: `fills[i]` for layer `i`, the last
    /// fill for any layer past the end of `fills`, and `Cell::default()` when `fills` is empty.
    /// Every cell of a resized layer is redrawn. The stack covers at most `pixel_size`: a size
    /// that is not a multiple of a layer's cell size leaves a strip on the right and bottom, and
    /// a size under one cell gives a layer of 0 cells (see [`cells_for_pixel_size`]).
    ///
    /// A layer whose font is not loaded keeps its old size and logs a warning. It is not
    /// retried, so call this again after fonts load. Fonts load in `TerminalStartup`, before any
    /// `OnEnter`. The change happens when the commands are applied.
    fn resize_layers(&mut self, pixel_size: UVec2, fills: &[Cell]) -> &mut Self;
}

impl GridStackCommands for EntityCommands<'_> {
    fn push_layer(&mut self, layer: impl Bundle) -> Entity {
        spawn_layer(self.reborrow(), None, layer)
    }

    fn insert_layer(&mut self, layer_index: usize, layer: impl Bundle) -> Entity {
        spawn_layer(self.reborrow(), Some(layer_index), layer)
    }

    fn move_layer(&mut self, from_layer_index: usize, to_layer_index: usize) -> &mut Self {
        self.queue_handled(
            move |mut stack: EntityWorldMut| {
                let layers = layer_entities(&stack);
                let (Some(&moved), Some(&target)) =
                    (layers.get(from_layer_index), layers.get(to_layer_index))
                else {
                    warn!(
                        "Cannot move layer {from_layer_index} to {to_layer_index} of stack {}: the \
                     stack has {} layers",
                        stack.id(),
                        layers.len()
                    );
                    return;
                };
                if let Some(position) = child_position(&stack, target) {
                    // `place` removes the child before inserting, so the target's old position is the
                    // right index for moves in both directions.
                    stack.insert_related::<ChildOf>(position, &[moved]);
                }
            },
            bevy::ecs::error::warn,
        )
    }

    fn remove_layer(&mut self, layer_index: usize) -> &mut Self {
        self.queue_handled(
            move |mut stack: EntityWorldMut| {
                let layers = layer_entities(&stack);
                let Some(&layer) = layers.get(layer_index) else {
                    warn!(
                        "Cannot remove layer {layer_index} of stack {}: the stack has {} layers",
                        stack.id(),
                        layers.len()
                    );
                    return;
                };
                stack.world_scope(|world| {
                    world.entity_mut(layer).despawn();
                });
            },
            bevy::ecs::error::warn,
        )
    }

    fn resize_layers(&mut self, pixel_size: UVec2, fills: &[Cell]) -> &mut Self {
        let fills = fills.to_vec();
        self.queue_handled(
            move |mut stack: EntityWorldMut| {
                let layers = layer_entities(&stack);
                stack.world_scope(|world| {
                    let layers = layer_cell_sizes(world, &layers);
                    resize_layer_grids(world, &layers, pixel_size, &fills);
                });
            },
            bevy::ecs::error::warn,
        )
    }
}

/// Looks up the cell size of each layer's font, warning for a font that is not loaded.
fn layer_cell_sizes(world: &World, layers: &[Entity]) -> Vec<(Entity, Option<UVec2>)> {
    layers
        .iter()
        .map(|&layer| {
            let font = world.get::<GridFont>(layer);
            let cell_size = font.and_then(|font| {
                let loaded = world
                    .get_resource::<GlyphFonts>()
                    .and_then(|fonts| fonts.get(font));
                if loaded.is_none() {
                    warn!(
                        "Cannot resize layer {layer}: font {} is not loaded",
                        font.name()
                    );
                }
                loaded.map(LoadedFont::cell_size)
            });
            if font.is_none() {
                warn!("Cannot resize layer {layer}: it has no font");
            }
            (layer, cell_size)
        })
        .collect()
}

/// The fill for the layer at `layer_index`: its own, else the last one, else the default cell.
fn fill_for_layer(fills: &[Cell], layer_index: usize) -> Cell {
    fills
        .get(layer_index)
        .or_else(|| fills.last())
        .copied()
        .unwrap_or_default()
}

/// The whole cells of `cell_size` pixels that fit in `pixel_size`, rounded down. An axis whose
/// cell size is 0 gives 0 cells. [`GridStackCommands::resize_layers`] sizes its layers with this.
pub fn cells_for_pixel_size(cell_size: UVec2, pixel_size: UVec2) -> UVec2 {
    UVec2::new(
        pixel_size.x.checked_div(cell_size.x).unwrap_or(0),
        pixel_size.y.checked_div(cell_size.y).unwrap_or(0),
    )
}

/// Resizes each layer whose cell size is known. `layers` lists the stack's layers bottom first.
fn resize_layer_grids(
    world: &mut World,
    layers: &[(Entity, Option<UVec2>)],
    pixel_size: UVec2,
    fills: &[Cell],
) {
    for (layer_index, &(layer, cell_size)) in layers.iter().enumerate() {
        let Some(size) = cell_size.map(|cell_size| cells_for_pixel_size(cell_size, pixel_size))
        else {
            continue;
        };
        let fill = fill_for_layer(fills, layer_index);
        if let Some(mut grid) = world.get_mut::<TerminalGrid>(layer) {
            grid.resize_shifted(size.x, size.y, IVec2::ZERO, fill);
        }
        if let Some(mut dirty_cells) = world.get_mut::<DirtyCells>(layer) {
            dirty_cells.mark_all();
        }
    }
}

/// Spawns the layer now (so its entity can be returned) and queues its attachment. `None` means
/// the top.
fn spawn_layer(
    mut stack_commands: EntityCommands<'_>,
    layer_index: Option<usize>,
    layer: impl Bundle,
) -> Entity {
    let stack = stack_commands.id();
    let mut commands = stack_commands.commands();
    let layer_entity = commands
        .spawn(layer)
        .insert_if_new((Transform::default(), Visibility::default()))
        .id();
    commands.queue(move |world: &mut World| attach_layer(world, stack, layer_entity, layer_index));
    layer_entity
}

/// Makes `layer_entity` a child of `stack` at `layer_index`, or despawns it with a warning when
/// the stack was despawned before the commands ran, so no stray layer is left drawn.
fn attach_layer(
    world: &mut World,
    stack: Entity,
    layer_entity: Entity,
    layer_index: Option<usize>,
) {
    let Ok(mut stack) = world.get_entity_mut(stack) else {
        warn!("Cannot add layer {layer_entity} to stack {stack}: the stack no longer exists");
        if let Ok(layer) = world.get_entity_mut(layer_entity) {
            layer.despawn();
        }
        return;
    };
    let layers = layer_entities(&stack);
    if layer_index.is_some_and(|index| index > layers.len()) {
        warn!(
            "Layer index {layer_index:?} is past the {} layers of stack {}; adding on top",
            layers.len(),
            stack.id()
        );
    }
    let position = layer_index
        .and_then(|index| layers.get(index))
        .and_then(|&below| child_position(&stack, below))
        .unwrap_or_else(|| stack.get::<Children>().map_or(0, Children::len));
    stack.insert_related::<ChildOf>(position, &[layer_entity]);
}

/// The stack's children that are grid layers, bottom first.
fn layer_entities(stack: &EntityWorldMut) -> Vec<Entity> {
    let Some(children) = stack.get::<Children>() else {
        return Vec::new();
    };
    children
        .iter()
        .filter(|&child| stack.world().get::<TerminalGrid>(child).is_some())
        .collect()
}

/// Where `child` sits in the stack's `Children`, counting non-grid children too.
fn child_position(stack: &EntityWorldMut, child: Entity) -> Option<usize> {
    stack
        .get::<Children>()?
        .iter()
        .position(|candidate| candidate == child)
}

/// The translation that puts the layer at `layer_index` at the stack's top-left corner.
fn layer_translation(layer_index: usize) -> Vec3 {
    let depth_index = layer_index.min(HIGHEST_DEPTH_LAYER);
    Vec3::new(0.0, 0.0, depth_index as f32 * LAYER_DEPTH_STEP)
}

/// A stack whose layers were added, removed, or reordered since the last placement.
type ChangedStackFilter = (With<GridStack>, Changed<Children>);

/// Places the layers of every stack whose children changed.
///
/// A layer with a [`LayerPlacement`] only gets its z here: its x, y, rotation, and scale belong to
/// the placement system, so re-placing never wipes them, even for one frame.
pub(super) fn place_stack_layers(
    stacks: Query<(Entity, &Children), ChangedStackFilter>,
    grids: Query<(), With<TerminalGrid>>,
    placed: Query<(), With<LayerPlacement>>,
    mut transforms: Query<&mut Transform>,
    mut stacks_warned_too_deep: Local<EntityHashSet>,
) {
    for (stack, children) in &stacks {
        let mut layer_count = 0;
        for &child in children {
            if !grids.contains(child) {
                continue;
            }
            let translation = layer_translation(layer_count);
            layer_count += 1;
            let Ok(mut transform) = transforms.get_mut(child) else {
                continue;
            };
            if placed.contains(child) {
                if transform.translation.z != translation.z {
                    transform.translation.z = translation.z;
                }
            } else if transform.translation != translation {
                transform.translation = translation;
            }
        }
        if layer_count <= HIGHEST_DEPTH_LAYER + 1 {
            stacks_warned_too_deep.remove(&stack);
        } else if stacks_warned_too_deep.insert(stack) {
            warn!(
                "Grid stack {stack} has {layer_count} layers; layers from {HIGHEST_DEPTH_LAYER} up \
                 share one depth"
            );
        }
    }
}

/// Registers the stack placement system.
pub(super) fn add_stack_systems(app: &mut App) {
    app.add_systems(
        PostUpdate,
        place_stack_layers.before(TransformSystems::Propagate),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::{Cell, GridCanvas, GridFont};

    fn layer_bundle() -> impl Bundle {
        (
            TerminalGrid::from(GridCanvas::new(2, 2, Cell::default())),
            GridFont::SAIKSISTT_8X8,
        )
    }

    fn test_app() -> (App, Entity) {
        let mut app = App::new();
        add_stack_systems(&mut app);
        let stack = app.world_mut().spawn(GridStack).id();
        (app, stack)
    }

    fn push(app: &mut App, stack: Entity) -> Entity {
        let layer = app
            .world_mut()
            .commands()
            .entity(stack)
            .push_layer(layer_bundle());
        app.world_mut().flush();
        layer
    }

    fn depths(app: &mut App, layers: &[Entity]) -> Vec<f32> {
        app.update();
        layers
            .iter()
            .map(|&layer| {
                app.world()
                    .get::<Transform>(layer)
                    .map_or(f32::NAN, |transform| transform.translation.z)
            })
            .collect()
    }

    fn depth_of(position: usize) -> f32 {
        position as f32 * LAYER_DEPTH_STEP
    }

    fn order(app: &App, stack: Entity) -> Vec<Entity> {
        app.world()
            .get::<Children>(stack)
            .map_or_else(Vec::new, |children| children.iter().collect())
    }

    #[test]
    fn push_places_layers_in_order() {
        let (mut app, stack) = test_app();
        let layers: Vec<Entity> = (0..3).map(|_| push(&mut app, stack)).collect();
        assert_eq!(depths(&mut app, &layers), [0.0, depth_of(1), depth_of(2)]);
    }

    #[test]
    fn replacing_a_placed_layer_only_writes_its_depth() {
        let (mut app, stack) = test_app();
        let layers: Vec<Entity> = (0..2).map(|_| push(&mut app, stack)).collect();
        app.world_mut()
            .entity_mut(layers[1])
            .insert((LayerPlacement::new(), Transform::from_xyz(7.0, -3.0, 5.0)));
        app.world_mut().commands().entity(stack).move_layer(1, 0);
        app.world_mut().flush();
        app.update();
        let translation = app
            .world()
            .get::<Transform>(layers[1])
            .map(|transform| transform.translation);
        assert_eq!(translation, Some(Vec3::new(7.0, -3.0, 0.0)));
    }

    #[test]
    fn insert_at_index_one() {
        let (mut app, stack) = test_app();
        let bottom = push(&mut app, stack);
        let top = push(&mut app, stack);
        let inserted = app
            .world_mut()
            .commands()
            .entity(stack)
            .insert_layer(1, layer_bundle());
        app.world_mut().flush();
        assert_eq!(order(&app, stack), [bottom, inserted, top]);
        assert_eq!(
            depths(&mut app, &[bottom, inserted, top]),
            [0.0, depth_of(1), depth_of(2)]
        );
    }

    #[test]
    fn move_bottom_to_top() {
        let (mut app, stack) = test_app();
        let layers: Vec<Entity> = (0..3).map(|_| push(&mut app, stack)).collect();
        app.world_mut().commands().entity(stack).move_layer(0, 2);
        app.world_mut().flush();
        assert_eq!(order(&app, stack), [layers[1], layers[2], layers[0]]);
        assert_eq!(
            depths(&mut app, &[layers[1], layers[2], layers[0]]),
            [0.0, depth_of(1), depth_of(2)]
        );
    }

    #[test]
    fn remove_middle_replaces_the_rest() {
        let (mut app, stack) = test_app();
        let layers: Vec<Entity> = (0..3).map(|_| push(&mut app, stack)).collect();
        app.world_mut().commands().entity(stack).remove_layer(1);
        app.world_mut().flush();
        assert!(app.world().get_entity(layers[1]).is_err());
        assert_eq!(
            depths(&mut app, &[layers[0], layers[2]]),
            [0.0, depth_of(1)]
        );
    }

    #[test]
    fn non_grid_child_is_skipped() {
        let (mut app, stack) = test_app();
        let bottom = push(&mut app, stack);
        app.world_mut().spawn(ChildOf(stack));
        let top = push(&mut app, stack);
        assert_eq!(depths(&mut app, &[bottom, top]), [0.0, depth_of(1)]);
        app.world_mut().commands().entity(stack).move_layer(1, 0);
        app.world_mut().flush();
        assert_eq!(depths(&mut app, &[top, bottom]), [0.0, depth_of(1)]);
    }

    #[test]
    fn out_of_range_changes_nothing() {
        let (mut app, stack) = test_app();
        let layers: Vec<Entity> = (0..2).map(|_| push(&mut app, stack)).collect();
        app.world_mut().commands().entity(stack).move_layer(0, 5);
        app.world_mut().commands().entity(stack).remove_layer(2);
        app.world_mut().flush();
        assert_eq!(order(&app, stack), layers);
        assert_eq!(depths(&mut app, &layers), [0.0, depth_of(1)]);
    }

    fn fill_with(glyph: char) -> Cell {
        Cell::new(glyph, Color::WHITE, Color::BLACK)
    }

    fn size_of_layer(app: &App, layer: Entity) -> Option<UVec2> {
        app.world()
            .get::<TerminalGrid>(layer)
            .map(|grid| UVec2::new(grid.width(), grid.height()))
    }

    #[test]
    fn layers_get_whole_cells_of_their_own_cell_size_and_fill() {
        let (mut app, stack) = test_app();
        let layers: Vec<Entity> = (0..2).map(|_| push(&mut app, stack)).collect();
        let cell_sizes = [
            (layers[0], Some(UVec2::new(16, 16))),
            (layers[1], Some(UVec2::new(8, 16))),
        ];
        let fills = [fill_with('a'), fill_with('b')];
        resize_layer_grids(app.world_mut(), &cell_sizes, UVec2::new(100, 40), &fills);
        assert_eq!(size_of_layer(&app, layers[0]), Some(UVec2::new(6, 2)));
        assert_eq!(size_of_layer(&app, layers[1]), Some(UVec2::new(12, 2)));
        let glyph_at = |layer: Entity, x: u32, y: u32| {
            app.world()
                .get::<TerminalGrid>(layer)
                .and_then(|grid| grid.get(x, y))
                .map(|cell| cell.glyph)
        };
        assert_eq!(glyph_at(layers[0], 5, 1), Some('a'));
        assert_eq!(glyph_at(layers[1], 11, 1), Some('b'));
        assert_eq!(glyph_at(layers[0], 0, 0), Some(' '));
    }

    #[test]
    fn resized_layers_are_marked_for_a_full_redraw() {
        let (mut app, stack) = test_app();
        let layer = push(&mut app, stack);
        app.world_mut()
            .get_mut::<DirtyCells>(layer)
            .expect("the require adds DirtyCells")
            .mark_clean();
        let cell_sizes = [(layer, Some(UVec2::new(8, 8)))];
        resize_layer_grids(app.world_mut(), &cell_sizes, UVec2::new(16, 16), &[]);
        let dirty_cells = app.world().get::<DirtyCells>(layer);
        assert!(dirty_cells.is_some_and(DirtyCells::redraws_everything));
    }

    #[test]
    fn an_unknown_cell_size_skips_the_layer_and_a_zero_axis_gives_no_cells() {
        let (mut app, stack) = test_app();
        let layers: Vec<Entity> = (0..2).map(|_| push(&mut app, stack)).collect();
        let cell_sizes = [(layers[0], None), (layers[1], Some(UVec2::new(0, 8)))];
        resize_layer_grids(app.world_mut(), &cell_sizes, UVec2::new(64, 64), &[]);
        assert_eq!(size_of_layer(&app, layers[0]), Some(UVec2::new(2, 2)));
        assert_eq!(size_of_layer(&app, layers[1]), Some(UVec2::new(0, 8)));
    }

    #[test]
    fn cells_for_pixel_size_rounds_down_and_handles_zero() {
        let cell_size = UVec2::new(16, 16);
        assert_eq!(
            cells_for_pixel_size(cell_size, UVec2::new(100, 32)),
            UVec2::new(6, 2)
        );
        assert_eq!(
            cells_for_pixel_size(cell_size, UVec2::new(15, 0)),
            UVec2::ZERO
        );
        assert_eq!(
            cells_for_pixel_size(UVec2::new(8, 16), UVec2::new(64, 40)),
            UVec2::new(8, 2)
        );
        assert_eq!(
            cells_for_pixel_size(UVec2::new(0, 8), UVec2::new(64, 64)),
            UVec2::new(0, 8)
        );
        assert_eq!(cells_for_pixel_size(UVec2::ZERO, UVec2::MAX), UVec2::ZERO);
    }

    #[test]
    fn the_last_fill_covers_extra_layers_and_an_empty_list_means_default() {
        let fills = [fill_with('a'), fill_with('b')];
        assert_eq!(fill_for_layer(&fills, 0), fill_with('a'));
        assert_eq!(fill_for_layer(&fills, 1), fill_with('b'));
        assert_eq!(fill_for_layer(&fills, 5), fill_with('b'));
        assert_eq!(fill_for_layer(&[], 3), Cell::default());
    }

    #[test]
    fn resize_layers_with_a_font_that_is_not_loaded_leaves_the_layer_alone() {
        let (mut app, stack) = test_app();
        app.init_resource::<GlyphFonts>();
        let layer = push(&mut app, stack);
        app.world_mut()
            .commands()
            .entity(stack)
            .resize_layers(UVec2::new(64, 64), &[]);
        app.world_mut().flush();
        assert_eq!(size_of_layer(&app, layer), Some(UVec2::new(2, 2)));
    }

    #[test]
    fn resize_layers_with_a_layer_without_a_font_leaves_it_alone() {
        let (mut app, stack) = test_app();
        app.init_resource::<GlyphFonts>();
        let layer = app
            .world_mut()
            .spawn((
                TerminalGrid::from(GridCanvas::new(2, 2, Cell::default())),
                ChildOf(stack),
            ))
            .id();
        app.world_mut()
            .commands()
            .entity(stack)
            .resize_layers(UVec2::new(64, 64), &[]);
        app.world_mut().flush();
        assert_eq!(size_of_layer(&app, layer), Some(UVec2::new(2, 2)));
    }

    #[test]
    fn push_on_a_stack_despawned_first_leaves_no_layer() {
        let (mut app, stack) = test_app();
        let layer = {
            let mut commands = app.world_mut().commands();
            commands.entity(stack).despawn();
            commands.entity(stack).push_layer(layer_bundle())
        };
        app.world_mut().flush();
        assert!(app.world().get_entity(layer).is_err());
    }

    #[test]
    fn move_and_remove_on_a_despawned_stack_do_not_panic() {
        let (mut app, stack) = test_app();
        let layers: Vec<Entity> = (0..2).map(|_| push(&mut app, stack)).collect();
        {
            let mut commands = app.world_mut().commands();
            commands.entity(stack).despawn();
            commands.entity(stack).move_layer(0, 1).remove_layer(0);
        }
        app.world_mut().flush();
        assert!(app.world().get_entity(stack).is_err());
        assert!(
            layers
                .iter()
                .all(|&layer| app.world().get_entity(layer).is_err())
        );
    }
}
