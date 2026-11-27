//! Layer stacks: several grids drawn on top of each other from one shared top-left corner.

use bevy::{
    ecs::{entity::EntityHashSet, system::EntityCommands},
    prelude::*,
    transform::TransformSystems,
};

use super::TerminalGrid;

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
fn place_stack_layers(
    stacks: Query<(Entity, &Children), ChangedStackFilter>,
    grids: Query<(), With<TerminalGrid>>,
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
            if transform.translation != translation {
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
