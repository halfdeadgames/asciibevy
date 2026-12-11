//! Layer stacks: several grids drawn on top of each other from one shared top-left corner.

use bevy::{
    ecs::{
        entity::EntityHashSet,
        error::{ResultSeverityExt, Severity},
        system::{EntityCommands, SystemParam},
    },
    prelude::*,
    transform::TransformSystems,
};
#[cfg(feature = "save_state")]
use bevy_save_state::Saved;

use super::{
    Cell, DirtyCells, GlyphFonts, GridFont, LayerPlacement, Panel, StackCellFont, TerminalGrid,
    TerminalSystems,
    font::{FontStatus, LoadedFont},
    grid::{clamp_grid_size, should_warn_too_large},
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
/// A stack may also hold a [`TerminalGrid`] on its own entity, as a [`Terminal`](super::Terminal)
/// does. That base grid is drawn at the stack's own z, below every layer, so the layers start one
/// depth step up. It is not a layer: [`LayerPosition`], [`StackLayers`], and the layer commands
/// never name it. Resizing counts it first: `fills[0]` is its fill, and the layers follow.
///
/// Layers are placed again whenever the stack's `Children` change. Adding or removing a
/// [`TerminalGrid`] on an existing child does not change them, so give a child its grid before
/// attaching it.
///
/// Spawn a stack with Bevy's `children![]`; each layer needs a [`TerminalGrid`] and a
/// [`GridFont`]. A layer without a font draws nothing and logs one warning. A layer with a
/// [`Panel`] needs neither: the panel brings an empty grid, sizes it to its rectangle, and takes
/// the stack's [`StackCellFont`] font when the layer has none.
///
/// ```ignore
/// commands.spawn((
///     GridStack,
///     Saved,
///     children![
///         (TerminalGrid::from(drawing), GridFont::SAIKSISTT_16X16),
///         (TerminalGrid::from(words), GridFont::SAIKSISTT_8X16),
///     ],
/// ));
/// ```
///
/// When the stack has the `Saved` marker, each of its layers gets `Saved` too, so savestates keep
/// the parent and child link without you listing the marker on every layer. Layers get it at the
/// end of the frame they are spawned in (`PostUpdate`), so a savestate taken earlier in that same
/// frame misses them; put `Saved` on a layer yourself if you save in the spawn frame.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component)]
#[require(Transform, Visibility)]
pub struct GridStack;

/// Where a layer goes in a [`GridStack`]. Only the stack's grid layers count; children without a
/// [`TerminalGrid`] are skipped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerPosition {
    /// Above every other layer.
    Top,
    /// Below every other layer.
    Bottom,
    /// Directly above the given layer.
    Above(Entity),
    /// Directly below the given layer.
    Below(Entity),
    /// The layer ends up at this index, counted from 0 at the bottom. For an insert, an index
    /// equal to the current layer count means the top. For a move, the index is where the layer
    /// ends up, so the highest valid index is the layer count minus 1 (the top). A larger index
    /// is a [`StackError::IndexPastTop`].
    Index(usize),
}

/// Why a [`GridStackCommands`] call could not do what it was asked.
///
/// The commands report these through Bevy's default error handler at `Severity::Warning`, so by
/// default they are logged. To make them stop the game while testing, call
/// `app.set_error_handler(bevy::ecs::error::panic)`.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum StackError {
    /// `entity` was named as a layer but is not a grid layer child of `stack`.
    NotALayer {
        /// The stack that was edited.
        stack: Entity,
        /// The entity that is not one of its layers.
        entity: Entity,
    },
    /// A [`LayerPosition::Index`] was above the top position the operation allows.
    IndexPastTop {
        /// The stack that was edited.
        stack: Entity,
        /// The index that was asked for.
        index: usize,
        /// The highest index that would have worked.
        highest_index: usize,
    },
    /// The stack no longer existed when the command ran. An inserted layer was despawned; a
    /// moved or removed layer was left alone.
    StackDespawned {
        /// The stack that is gone.
        stack: Entity,
        /// The layer the command named.
        layer: Entity,
    },
    /// The entity the command was called on has no [`GridStack`], so its layers get no depth and
    /// would draw on top of each other. The command still did its work; add `GridStack` to the
    /// entity.
    NotAStack {
        /// The entity that is not a stack.
        entity: Entity,
    },
}

impl std::fmt::Display for StackError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAStack { entity } => write!(
                formatter,
                "{entity} is not a GridStack, so its layers get no depth order; add GridStack to it"
            ),
            Self::NotALayer { stack, entity } => {
                write!(formatter, "{entity} is not a grid layer of stack {stack}")
            }
            Self::IndexPastTop {
                stack,
                index,
                highest_index,
            } => write!(
                formatter,
                "layer index {index} is past the top of stack {stack}: the highest index is \
                 {highest_index}"
            ),
            Self::StackDespawned { stack, layer } => write!(
                formatter,
                "cannot add layer {layer} to stack {stack}: the stack no longer exists"
            ),
        }
    }
}

impl std::error::Error for StackError {}

/// Adds and rearranges the layers of a [`GridStack`] entity.
///
/// Layers are named by their entity, and [`LayerPosition`] says where one goes. The bundle of a
/// new layer must contain a [`TerminalGrid`] and a [`GridFont`](super::GridFont); the grid brings
/// its own `Transform` and `Visibility`. A [`Panel`] in the bundle stands in for both: it requires
/// an empty grid and fills in the stack's font, so
/// `push_layer((Panel::new(rectangle), WrappedText::new(story)))` is a whole layer. A layer of a
/// stack that has the `Saved` marker gets `Saved` automatically.
///
/// A command that cannot do its work (for example a layer entity that is not a layer of this
/// stack) changes nothing and reports a [`StackError`] through Bevy's default error handler at
/// `Severity::Warning`. To make such mistakes panic, for example in tests, call
/// `app.set_error_handler(bevy::ecs::error::panic)`.
///
/// A command called on an entity without [`GridStack`] still does its work (a new layer is still
/// attached), then reports [`StackError::NotAStack`], because the layers of such an entity get no
/// depth order and draw on top of each other.
///
/// There are no hide and show methods: set the layer's `Visibility` instead.
pub trait GridStackCommands {
    /// Spawns `layer` as the top layer of the stack and returns its entity. Same as
    /// `insert_layer(LayerPosition::Top, layer)`.
    fn push_layer(&mut self, layer: impl Bundle) -> Entity;

    /// Spawns `layer` at `at` and returns its entity.
    ///
    /// For an `Above` or `Below` target that is not a layer of the stack, or an `Index` past the
    /// layer count, the layer is still spawned and put on top, because the returned entity must
    /// exist, and a [`StackError`] is reported.
    fn insert_layer(&mut self, at: LayerPosition, layer: impl Bundle) -> Entity;

    /// Moves `layer` so it ends up at `to`.
    ///
    /// `Above` and `Below` are relative to the other layer after `layer` is taken out, so moving
    /// a layer above or below itself does nothing. `Index` is the layer's index after the move.
    /// A `layer` that is not a layer of this stack, a `to` target that is not, or an `Index`
    /// past the top reports a [`StackError`] and changes nothing. So does a stack that was
    /// despawned first ([`StackError::StackDespawned`]).
    fn move_layer(&mut self, layer: Entity, to: LayerPosition) -> &mut Self;

    /// Despawns `layer` with its drawing child. A `layer` that is not a layer of this stack
    /// reports a [`StackError`] and changes nothing. So does a stack that was despawned first
    /// ([`StackError::StackDespawned`]).
    fn remove_layer(&mut self, layer: Entity) -> &mut Self;

    /// Resizes every layer so the stack covers `pixel_size` screen pixels.
    ///
    /// Each layer gets `pixel_size` divided by its font's cell size, rounded down to whole cells,
    /// so layers with different fonts end up with different cell counts. Each layer keeps its
    /// top-left cells, and new cells get that layer's fill: `fills[i]` for layer `i`, the last
    /// fill for any layer past the end of `fills`, and `Cell::default()` when `fills` is empty. A
    /// stack with a grid on its own entity (a terminal) counts that grid as layer 0, so `fills[0]`
    /// is for it and the child layers use the fills after it.
    /// Every cell of a resized layer is redrawn. The stack covers at most `pixel_size`: a size
    /// that is not a multiple of a layer's cell size leaves a strip on the right and bottom, and
    /// a size under one cell gives a layer of 0 cells. A layer that would get more than
    /// [`MAXIMUM_GRID_CELLS`](super::MAXIMUM_GRID_CELLS) cells is shrunk to fit, with a warning.
    ///
    /// A layer whose font is unknown or failed to load keeps its old size and logs a warning; call
    /// this again once the font is fixed. A layer whose font is still loading
    /// ([`FontStatus::Pending`](super::FontStatus::Pending)) keeps its old size without a warning,
    /// and the stack resizes it by itself when the font is ready, so a call in `OnEnter` works
    /// with fonts that load from files. Calling again replaces the waiting resize. The change
    /// happens when the commands are applied.
    fn resize_layers(&mut self, pixel_size: UVec2, fills: &[Cell]) -> &mut Self;

    /// Resizes every layer so the stack covers `size_in_cells` stack cells: columns in x, rows in
    /// y. A stack cell is the stack's unit: the cell size of its
    /// [`StackCellFont`](super::StackCellFont), or else of its bottom layer (so in that fallback
    /// case, reordering layers changes what the same call covers).
    ///
    /// The stack grows right and down: each layer keeps its top-left cells. Each layer gets its
    /// own cell count over the same pixel area, so a half-width text layer on top of a 16 by 16
    /// bottom layer gets twice the columns. Fills, kept cells, and redrawing work as in
    /// [`resize_layers`](Self::resize_layers), which this calls with `size_in_cells` times the
    /// unit. No `Transform` or z is touched.
    ///
    /// If the unit is unknown (the font is unknown or failed), nothing changes and a warning is
    /// logged. A font that is still loading is waited for, as for `resize_layers`, and a layer
    /// whose own font is not loaded keeps its old size.
    fn resize_layers_in_cells(&mut self, size_in_cells: UVec2, fills: &[Cell]) -> &mut Self;
}

impl GridStackCommands for EntityCommands<'_> {
    fn push_layer(&mut self, layer: impl Bundle) -> Entity {
        spawn_layer(self.reborrow(), LayerPosition::Top, layer)
    }

    fn insert_layer(&mut self, at: LayerPosition, layer: impl Bundle) -> Entity {
        spawn_layer(self.reborrow(), at, layer)
    }

    fn move_layer(&mut self, layer: Entity, to: LayerPosition) -> &mut Self {
        let stack = self.id();
        self.commands().queue(move |world: &mut World| -> Result {
            let mut stack_mut = world
                .get_entity_mut(stack)
                .map_err(|_| StackError::StackDespawned { stack, layer })
                .with_severity(Severity::Warning)?;
            let not_a_stack = require_stack(&stack_mut);
            move_layer_in(&mut stack_mut, layer, to)
                .and(not_a_stack)
                .with_severity(Severity::Warning)
        });
        self
    }

    fn remove_layer(&mut self, layer: Entity) -> &mut Self {
        let stack = self.id();
        self.commands().queue(move |world: &mut World| -> Result {
            let mut stack_mut = world
                .get_entity_mut(stack)
                .map_err(|_| StackError::StackDespawned { stack, layer })
                .with_severity(Severity::Warning)?;
            let not_a_stack = require_stack(&stack_mut);
            remove_layer_in(&mut stack_mut, layer)
                .and(not_a_stack)
                .with_severity(Severity::Warning)
        });
        self
    }

    fn resize_layers(&mut self, pixel_size: UVec2, fills: &[Cell]) -> &mut Self {
        let request = PendingStackResize::Pixels {
            pixel_size,
            fills: fills.to_vec(),
        };
        self.queue_handled(
            move |mut stack: EntityWorldMut| apply_stack_resize(&mut stack, request),
            bevy::ecs::error::warn,
        )
    }

    fn resize_layers_in_cells(&mut self, size_in_cells: UVec2, fills: &[Cell]) -> &mut Self {
        let request = PendingStackResize::Cells {
            size_in_cells,
            fills: fills.to_vec(),
        };
        self.queue_handled(
            move |mut stack: EntityWorldMut| apply_stack_resize(&mut stack, request),
            bevy::ecs::error::warn,
        )
    }
}

/// A resize that is waiting for a font that is still loading. The stack keeps it until every font
/// it needs is ready, then the resize runs again (see [`resume_stack_resizes`]).
#[derive(Component, Clone, Debug)]
pub(super) enum PendingStackResize {
    /// A [`GridStackCommands::resize_layers`] call.
    Pixels { pixel_size: UVec2, fills: Vec<Cell> },
    /// A [`GridStackCommands::resize_layers_in_cells`] call.
    Cells {
        size_in_cells: UVec2,
        fills: Vec<Cell>,
    },
}

/// Whether `font` is registered and still loading, so a missing size is not a mistake yet.
fn font_is_pending(world: &World, font: &GridFont) -> bool {
    world
        .get_resource::<GlyphFonts>()
        .is_some_and(|fonts| fonts.status(font) == FontStatus::Pending)
}

/// Resizes the stack's layers as `request` says. A layer or stack font that is still loading is
/// skipped without a warning, and the request stays on the stack to run again when the fonts
/// finish.
///
/// The layers are resized even when `stack` has no [`GridStack`]; that is reported afterwards as
/// [`StackError::NotAStack`].
fn apply_stack_resize(
    stack: &mut EntityWorldMut,
    request: PendingStackResize,
) -> Result<(), StackError> {
    let not_a_stack = require_stack(stack);
    let own_grid_count = usize::from(stack.contains::<TerminalGrid>());
    let layers = resized_entities(stack);
    let stack_font = stack.get::<StackCellFont>().map(|font| font.font().clone());
    let waiting = stack.world_scope(|world| {
        let sizes = layer_cell_sizes(world, &layers);
        let mut waiting = layers.iter().any(|&layer| {
            world
                .get::<GridFont>(layer)
                .is_some_and(|font| font_is_pending(world, font))
        });
        let (pixel_size, fills) = match &request {
            PendingStackResize::Pixels { pixel_size, fills } => (Some(*pixel_size), fills),
            PendingStackResize::Cells {
                size_in_cells,
                fills,
            } => {
                let unit = match &stack_font {
                    Some(font) => {
                        let loaded = world
                            .get_resource::<GlyphFonts>()
                            .and_then(|fonts| fonts.get(font));
                        if loaded.is_none() {
                            if font_is_pending(world, font) {
                                waiting = true;
                            } else {
                                warn!(
                                    "Cannot resize stack: its cell font {} is not loaded",
                                    font.name()
                                );
                            }
                        }
                        loaded.map(LoadedFont::cell_size)
                    }
                    // Same bottom layer as `StackCellUnits`: the first child layer, not the own grid.
                    None => sizes.get(own_grid_count).and_then(|(_, size)| *size),
                };
                (pixel_size_of_stack_cells(unit, *size_in_cells), fills)
            }
        };
        if let Some(pixel_size) = pixel_size {
            resize_layer_grids(world, &sizes, pixel_size, fills);
        }
        waiting
    });
    if waiting {
        stack.insert(request);
    } else {
        stack.remove::<PendingStackResize>();
    }
    not_a_stack
}

/// Runs again every stack resize that was waiting for a font, after fonts finished loading.
pub(super) fn resume_stack_resizes(world: &mut World) {
    let stacks: Vec<Entity> = world
        .query_filtered::<Entity, With<PendingStackResize>>()
        .iter(world)
        .collect();
    for stack in stacks {
        if let Ok(mut stack_mut) = world.get_entity_mut(stack)
            && let Some(request) = stack_mut.take::<PendingStackResize>()
        {
            // The first call already reported a missing GridStack; a retry would only repeat it.
            let _already_reported = apply_stack_resize(&mut stack_mut, request);
        }
    }
}

/// The pixels that `size_in_cells` stack cells cover: `size_in_cells` times the stack's `unit`.
/// `None` when the unit is unknown. A size too big for `u32` saturates.
fn pixel_size_of_stack_cells(unit: Option<UVec2>, size_in_cells: UVec2) -> Option<UVec2> {
    let unit = unit?;
    Some(UVec2::new(
        size_in_cells.x.saturating_mul(unit.x),
        size_in_cells.y.saturating_mul(unit.y),
    ))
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
                if loaded.is_none() && !font_is_pending(world, font) {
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
pub(crate) fn cells_for_pixel_size(cell_size: UVec2, pixel_size: UVec2) -> UVec2 {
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
    // A caller may resize every frame, so a layer warns once until its size fits again.
    let mut warned = std::mem::take(
        &mut world
            .get_resource_or_insert_with(OversizedLayerWarnings::default)
            .0,
    );
    warned.retain(|&layer| world.get_entity(layer).is_ok());
    for (layer_index, &(layer, cell_size)) in layers.iter().enumerate() {
        let Some(wanted) = cell_size.map(|cell_size| cells_for_pixel_size(cell_size, pixel_size))
        else {
            continue;
        };
        let size = clamp_grid_size(wanted);
        if should_warn_too_large(&mut warned, layer, size == wanted) {
            warn!(
                "Layer {layer} would get {} by {} cells, which is too many, so it gets {} by {} \
                 cells",
                wanted.x, wanted.y, size.x, size.y
            );
        }
        let fill = fill_for_layer(fills, layer_index);
        if let Some(mut grid) = world.get_mut::<TerminalGrid>(layer) {
            grid.resize_shifted(size.x, size.y, IVec2::ZERO, fill);
        }
        if let Some(mut dirty_cells) = world.get_mut::<DirtyCells>(layer) {
            dirty_cells.mark_all();
        }
    }
    world
        .get_resource_or_insert_with(OversizedLayerWarnings::default)
        .0 = warned;
}

/// The layers a stack resize already warned about for an oversized grid. Created on first use.
#[derive(Resource, Default)]
struct OversizedLayerWarnings(EntityHashSet);

/// Spawns the layer now (so its entity can be returned) and queues its attachment.
fn spawn_layer(
    mut stack_commands: EntityCommands<'_>,
    at: LayerPosition,
    layer: impl Bundle,
) -> Entity {
    let stack = stack_commands.id();
    let mut commands = stack_commands.commands();
    let layer_entity = commands.spawn(layer).id();
    commands.queue(move |world: &mut World| -> Result {
        attach_layer(world, stack, layer_entity, at).with_severity(Severity::Warning)
    });
    layer_entity
}

/// Makes `layer_entity` a child of `stack` at `at`. A bad position still attaches the layer on
/// top, so the entity that was returned to the caller stays in the stack, and then reports the
/// error. When the stack was despawned before the commands ran, the layer is despawned so no
/// stray layer is left drawn.
fn attach_layer(
    world: &mut World,
    stack: Entity,
    layer_entity: Entity,
    at: LayerPosition,
) -> Result<(), StackError> {
    let Ok(mut stack_mut) = world.get_entity_mut(stack) else {
        if let Ok(layer) = world.get_entity_mut(layer_entity) {
            layer.despawn();
        }
        return Err(StackError::StackDespawned {
            stack,
            layer: layer_entity,
        });
    };
    let not_a_stack = require_stack(&stack_mut);
    let top = stack_mut.get::<Children>().map_or(0, Children::len);
    let (position, outcome) = match child_slot(&stack_mut, layer_entity, at) {
        Ok(Some(position)) => (position, Ok(())),
        Ok(None) => return not_a_stack,
        Err(error) => (top, Err(error)),
    };
    stack_mut.insert_related::<ChildOf>(position, &[layer_entity]);
    outcome.and(not_a_stack)
}

/// Reports [`StackError::NotAStack`] when `stack` has no [`GridStack`]. The commands do their work
/// anyway and report this afterwards, so a layer that was spawned still ends up attached.
fn require_stack(stack: &EntityWorldMut) -> Result<(), StackError> {
    if stack.contains::<GridStack>() {
        Ok(())
    } else {
        Err(StackError::NotAStack { entity: stack.id() })
    }
}

/// Moves `layer` to `to` among the layers of `stack`. See [`GridStackCommands::move_layer`].
fn move_layer_in(
    stack: &mut EntityWorldMut,
    layer: Entity,
    to: LayerPosition,
) -> Result<(), StackError> {
    if !layer_entities(stack).contains(&layer) {
        return Err(StackError::NotALayer {
            stack: stack.id(),
            entity: layer,
        });
    }
    let Some(position) = child_slot(stack, layer, to)? else {
        return Ok(());
    };
    // `insert_related` takes the child out before inserting, and `child_slot` counted the
    // children without it, so the position is right for moves in both directions.
    stack.insert_related::<ChildOf>(position, &[layer]);
    Ok(())
}

/// Despawns `layer` with its drawing child when it is a layer of `stack`.
fn remove_layer_in(stack: &mut EntityWorldMut, layer: Entity) -> Result<(), StackError> {
    if !layer_entities(stack).contains(&layer) {
        return Err(StackError::NotALayer {
            stack: stack.id(),
            entity: layer,
        });
    }
    stack.world_scope(|world| {
        world.entity_mut(layer).despawn();
    });
    Ok(())
}

/// The index in the stack's `Children` where `layer` has to be inserted (with `layer` itself
/// taken out first) to end up at `at`. `Ok(None)` means `layer` already is there, because `at`
/// names `layer` itself. `layer` may be a new entity that is not a child yet.
fn child_slot(
    stack: &EntityWorldMut,
    layer: Entity,
    at: LayerPosition,
) -> Result<Option<usize>, StackError> {
    let layers = layer_entities(stack);
    let is_member = layers.contains(&layer);
    let others: Vec<Entity> = layers.into_iter().filter(|&other| other != layer).collect();
    let not_a_layer = |entity: Entity| StackError::NotALayer {
        stack: stack.id(),
        entity,
    };
    let slot = match at {
        LayerPosition::Top => others.len(),
        LayerPosition::Bottom => 0,
        LayerPosition::Above(target) | LayerPosition::Below(target) if target == layer => {
            return if is_member {
                Ok(None)
            } else {
                Err(not_a_layer(target))
            };
        }
        LayerPosition::Above(target) => {
            others
                .iter()
                .position(|&other| other == target)
                .ok_or_else(|| not_a_layer(target))?
                + 1
        }
        LayerPosition::Below(target) => others
            .iter()
            .position(|&other| other == target)
            .ok_or_else(|| not_a_layer(target))?,
        LayerPosition::Index(index) if index <= others.len() => index,
        LayerPosition::Index(index) => {
            return Err(StackError::IndexPastTop {
                stack: stack.id(),
                index,
                highest_index: others.len(),
            });
        }
    };
    let children_without_layer: Vec<Entity> = stack
        .get::<Children>()
        .map(|children| children.iter().filter(|&child| child != layer).collect())
        .unwrap_or_default();
    Ok(Some(match others.get(slot) {
        Some(&above) => children_without_layer
            .iter()
            .position(|&child| child == above)
            .unwrap_or(children_without_layer.len()),
        None => children_without_layer.len(),
    }))
}

/// The grids a resize sizes, bottom first: the stack's own grid when it has one (a terminal's base
/// grid), then its child layers. Index 0 of `fills` is the first of them.
fn resized_entities(stack: &EntityWorldMut) -> Vec<Entity> {
    let own_grid = stack.contains::<TerminalGrid>().then_some(stack.id());
    own_grid.into_iter().chain(layer_entities(stack)).collect()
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

/// Reads the layers of [`GridStack`] entities: which grids a stack holds, their order, and the
/// neighbors of a layer.
///
/// A stack's layers are its children that have a [`TerminalGrid`], bottom first in child order;
/// children without a grid are skipped. It only reads, so it never conflicts with `GridWriter` or
/// `Commands` in the same system.
///
/// ```ignore
/// #[derive(Resource)]
/// struct Selection {
///     stack: Entity,
///     layer: Entity,
/// }
///
/// fn raise_selected(mut commands: Commands, layers: StackLayers, selection: Res<Selection>) {
///     if let Some(above) = layers.above(selection.layer) {
///         commands
///             .entity(selection.stack)
///             .move_layer(selection.layer, LayerPosition::Above(above));
///     }
/// }
/// ```
#[derive(SystemParam)]
pub struct StackLayers<'w, 's> {
    stacks: Query<'w, 's, &'static Children, With<GridStack>>,
    parents: Query<'w, 's, &'static ChildOf>,
    grids: Query<'w, 's, (), With<TerminalGrid>>,
}

impl StackLayers<'_, '_> {
    /// The grid layers of `stack`, bottom first. Empty when the entity is not a [`GridStack`] or
    /// has no grid children.
    pub fn of(&self, stack: Entity) -> Vec<Entity> {
        let Ok(children) = self.stacks.get(stack) else {
            return Vec::new();
        };
        children
            .iter()
            .filter(|&child| self.grids.contains(child))
            .collect()
    }

    /// The layer directly above `layer` in its stack. `None` when `layer` is the top layer or is
    /// not a grid layer of a [`GridStack`].
    pub fn above(&self, layer: Entity) -> Option<Entity> {
        let (layers, index) = self.siblings(layer)?;
        layers.get(index + 1).copied()
    }

    /// The layer directly below `layer` in its stack. `None` when `layer` is the bottom layer or
    /// is not a grid layer of a [`GridStack`].
    pub fn below(&self, layer: Entity) -> Option<Entity> {
        let (layers, index) = self.siblings(layer)?;
        layers.get(index.checked_sub(1)?).copied()
    }

    /// The index of `layer` in its stack, counted from 0 at the bottom (the same count as
    /// [`LayerPosition::Index`]). `None` when `layer` is not a grid layer of a [`GridStack`].
    pub fn index_of(&self, layer: Entity) -> Option<usize> {
        self.siblings(layer).map(|(_, index)| index)
    }

    /// The layers of the stack that holds `layer`, and where `layer` is among them.
    fn siblings(&self, layer: Entity) -> Option<(Vec<Entity>, usize)> {
        let stack = self.parents.get(layer).ok()?.parent();
        let layers = self.of(stack);
        let index = layers.iter().position(|&candidate| candidate == layer)?;
        Some((layers, index))
    }
}

/// The translation that puts the layer at `layer_index` at the stack's top-left corner.
fn layer_translation(layer_index: usize) -> Vec3 {
    let depth_index = layer_index.min(HIGHEST_DEPTH_LAYER);
    Vec3::new(0.0, 0.0, depth_index as f32 * LAYER_DEPTH_STEP)
}

/// A stack whose layers were added, removed, or reordered since the last placement, or that just
/// got a grid of its own (a [`Terminal`](super::Terminal)'s base grid), which moves every layer up
/// one depth step.
type ChangedStackFilter = (
    With<GridStack>,
    Or<(Changed<Children>, Added<TerminalGrid>)>,
);

/// Places the layers of every stack whose children changed.
///
/// A stack with a grid of its own draws that grid at the stack's own z, below every layer, so its
/// layers start at depth index 1 instead of 0.
///
/// A layer with a [`LayerPlacement`] only gets its z here: its x, y, rotation, and scale belong to
/// the placement system, so re-placing never wipes them, even for one frame.
pub(super) fn place_stack_layers(
    stacks: Query<(Entity, &Children, Has<TerminalGrid>), ChangedStackFilter>,
    grids: Query<(), With<TerminalGrid>>,
    placed: Query<(), With<LayerPlacement>>,
    mut transforms: Query<&mut Transform>,
    mut stacks_warned_too_deep: Local<EntityHashSet>,
) {
    for (stack, children, has_own_grid) in &stacks {
        let mut layer_count = usize::from(has_own_grid);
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

/// A saved stack whose layers changed, or that just became saved.
#[cfg(feature = "save_state")]
type SavedStackToMarkFilter = (
    With<GridStack>,
    With<Saved>,
    Or<(Changed<Children>, Added<Saved>)>,
);

/// A grid that has no font. A [`Panel`] layer is left to the panel system, which takes the stack's
/// font and warns for itself when there is none.
type GridWithoutFontFilter = (With<TerminalGrid>, Without<GridFont>, Without<Panel>);

/// Gives every grid layer of a `Saved` stack whose children changed the `Saved` marker, so a
/// savestate keeps the layers without the caller listing the marker on each one. Only the layer
/// entities get it, never their internal drawing children.
///
/// This runs in `PostUpdate`, so a layer gets `Saved` at the end of the frame it is spawned in. A
/// savestate taken earlier in that same frame misses it; put `Saved` on the layer yourself when
/// you save in the spawn frame.
#[cfg(feature = "save_state")]
fn save_stack_layers(
    stacks: Query<&Children, SavedStackToMarkFilter>,
    layers: Query<Has<Saved>, With<TerminalGrid>>,
    mut commands: Commands,
) {
    for children in &stacks {
        for &child in children {
            if matches!(layers.get(child), Ok(false)) {
                commands.entity(child).insert(Saved);
            }
        }
    }
}

/// Warns once per grid when it has no [`GridFont`], because it then draws nothing. A layer of a
/// [`GridStack`] gets the stack named in the message.
fn warn_grids_without_font(
    grids: Query<(Entity, Option<&ChildOf>), GridWithoutFontFilter>,
    stacks: Query<(), With<GridStack>>,
    mut grids_warned: Local<EntityHashSet>,
) {
    let missing = grids.iter().map(|(grid, child_of)| {
        let stack = child_of
            .map(ChildOf::parent)
            .filter(|&parent| stacks.contains(parent));
        (grid, stack)
    });
    for (grid, stack) in grids_not_yet_warned(missing, &mut grids_warned) {
        match stack {
            Some(stack) => warn!(
                "Grid layer {grid} of stack {stack} has no GridFont, so it draws nothing; add a \
                 font to the layer"
            ),
            None => {
                warn!("Grid {grid} has no GridFont, so it draws nothing; add a font to the grid")
            }
        }
    }
}

/// The `(grid, stack)` pairs of `missing` that `warned` has not seen yet, which are then added to
/// it; `stack` is the grid's stack, or `None` for a lone grid. A grid that is no longer in
/// `missing` is forgotten, so it can warn again if it loses its font later.
fn grids_not_yet_warned(
    missing: impl IntoIterator<Item = (Entity, Option<Entity>)>,
    warned: &mut EntityHashSet,
) -> Vec<(Entity, Option<Entity>)> {
    let missing: Vec<(Entity, Option<Entity>)> = missing.into_iter().collect();
    warned.retain(|&grid| {
        missing
            .iter()
            .any(|&(missing_grid, _)| missing_grid == grid)
    });
    missing
        .into_iter()
        .filter(|&(grid, _)| warned.insert(grid))
        .collect()
}

/// Registers the stack placement, `Saved` propagation (with the `save_state` feature), and
/// missing-font warning systems.
pub(super) fn add_stack_systems(app: &mut App) {
    app.add_systems(
        PostUpdate,
        (
            place_stack_layers.before(TerminalSystems::SyncGrids),
            warn_grids_without_font,
        )
            .before(TransformSystems::Propagate),
    );
    #[cfg(feature = "save_state")]
    app.add_systems(
        PostUpdate,
        save_stack_layers
            .after(place_stack_layers)
            .before(TransformSystems::Propagate),
    );
}

#[cfg(test)]
mod tests {
    use bevy::ecs::system::RunSystemOnce;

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

    /// A stack with three grid layers and a non-grid child between the first two.
    fn stack_with_plain_child(world: &mut World) -> (Entity, [Entity; 3], Entity) {
        let stack = world
            .spawn((
                GridStack,
                children![
                    layer_bundle(),
                    Name::new("plain"),
                    layer_bundle(),
                    layer_bundle()
                ],
            ))
            .id();
        let children: Vec<Entity> = world
            .get::<Children>(stack)
            .map_or_else(Vec::new, |children| children.iter().collect());
        (stack, [children[0], children[2], children[3]], children[1])
    }

    #[test]
    fn stack_layers_lists_grid_children_bottom_first() {
        let mut world = World::new();
        let (stack, layers, plain) = stack_with_plain_child(&mut world);
        let listed = world
            .run_system_once(move |stack_layers: StackLayers| stack_layers.of(stack))
            .expect("system runs");
        assert_eq!(listed, layers.to_vec());
        assert!(!listed.contains(&plain));
    }

    #[test]
    fn stack_layers_of_a_non_stack_or_empty_stack_is_empty() {
        let mut world = World::new();
        let (_, layers, plain) = stack_with_plain_child(&mut world);
        let empty_stack = world.spawn(GridStack).id();
        let lists = world
            .run_system_once(move |stack_layers: StackLayers| {
                [
                    stack_layers.of(layers[0]),
                    stack_layers.of(plain),
                    stack_layers.of(empty_stack),
                ]
            })
            .expect("system runs");
        assert!(lists.iter().all(Vec::is_empty));
    }

    #[test]
    fn stack_layers_finds_neighbors_and_indexes() {
        let mut world = World::new();
        let (_, layers, _) = stack_with_plain_child(&mut world);
        let found = world
            .run_system_once(move |stack_layers: StackLayers| {
                layers.map(|layer| {
                    (
                        stack_layers.below(layer),
                        stack_layers.above(layer),
                        stack_layers.index_of(layer),
                    )
                })
            })
            .expect("system runs");
        assert_eq!(found[0], (None, Some(layers[1]), Some(0)));
        assert_eq!(found[1], (Some(layers[0]), Some(layers[2]), Some(1)));
        assert_eq!(found[2], (Some(layers[1]), None, Some(2)));
    }

    #[test]
    fn stack_layers_gives_none_for_non_layers() {
        let mut world = World::new();
        let (stack, _, plain) = stack_with_plain_child(&mut world);
        let loose_grid = world.spawn(layer_bundle()).id();
        let plain_parent = world.spawn(children![layer_bundle()]).id();
        let grid_in_plain_parent = world
            .get::<Children>(plain_parent)
            .map(|children| children[0])
            .expect("child exists");
        let found = world
            .run_system_once(move |stack_layers: StackLayers| {
                [stack, plain, loose_grid, grid_in_plain_parent].map(|entity| {
                    (
                        stack_layers.above(entity),
                        stack_layers.below(entity),
                        stack_layers.index_of(entity),
                    )
                })
            })
            .expect("system runs");
        assert!(found.iter().all(|entry| *entry == (None, None, None)));
    }

    #[cfg(feature = "save_state")]
    fn has_saved(app: &App, entity: Entity) -> bool {
        app.world().get::<Saved>(entity).is_some()
    }

    #[cfg(feature = "save_state")]
    #[test]
    fn a_saved_stack_gives_each_grid_layer_saved_but_not_other_children() {
        let (mut app, _) = test_app();
        let stack = app
            .world_mut()
            .spawn((
                GridStack,
                Saved,
                children![layer_bundle(), Name::new("plain"), layer_bundle()],
            ))
            .id();
        app.update();
        let children = order(&app, stack);
        assert_eq!(children.len(), 3);
        assert!(has_saved(&app, children[0]));
        assert!(!has_saved(&app, children[1]));
        assert!(has_saved(&app, children[2]));
    }

    #[cfg(feature = "save_state")]
    #[test]
    fn a_saved_stack_gives_a_pushed_layer_saved() {
        let (mut app, _) = test_app();
        let stack = app.world_mut().spawn((GridStack, Saved)).id();
        let layer = push(&mut app, stack);
        app.update();
        assert!(has_saved(&app, layer));
    }

    #[cfg(feature = "save_state")]
    #[test]
    fn a_stack_that_gains_saved_later_gives_its_layers_saved() {
        let (mut app, _) = test_app();
        let stack = app
            .world_mut()
            .spawn((GridStack, children![layer_bundle(), layer_bundle()]))
            .id();
        app.update();
        let layers = order(&app, stack);
        assert!(layers.iter().all(|&layer| !has_saved(&app, layer)));
        app.world_mut().entity_mut(stack).insert(Saved);
        app.update();
        assert!(layers.iter().all(|&layer| has_saved(&app, layer)));
    }

    #[cfg(feature = "save_state")]
    #[test]
    fn a_stack_without_saved_leaves_its_layers_unsaved() {
        let (mut app, _) = test_app();
        let stack = app
            .world_mut()
            .spawn((GridStack, children![layer_bundle(), layer_bundle()]))
            .id();
        app.update();
        assert!(
            order(&app, stack)
                .iter()
                .all(|&layer| !has_saved(&app, layer))
        );
    }

    #[test]
    fn a_layer_without_a_font_warns_once_until_it_gets_one() {
        let mut world = World::new();
        let stack = world.spawn_empty().id();
        let layer = world.spawn_empty().id();
        let mut warned = EntityHashSet::default();
        let missing = [(layer, Some(stack))];
        assert_eq!(
            grids_not_yet_warned(missing, &mut warned),
            [(layer, Some(stack))]
        );
        assert!(grids_not_yet_warned(missing, &mut warned).is_empty());
        assert!(grids_not_yet_warned([], &mut warned).is_empty());
        assert_eq!(
            grids_not_yet_warned(missing, &mut warned),
            [(layer, Some(stack))],
            "a layer that gained and lost its font warns again"
        );
    }

    #[test]
    fn a_lone_grid_without_a_font_warns_once() {
        let mut world = World::new();
        let grid = world.spawn_empty().id();
        let mut warned = EntityHashSet::default();
        let missing = [(grid, None)];
        assert_eq!(grids_not_yet_warned(missing, &mut warned), [(grid, None)]);
        assert!(grids_not_yet_warned(missing, &mut warned).is_empty());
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
        app.world_mut()
            .commands()
            .entity(stack)
            .move_layer(layers[1], LayerPosition::Bottom);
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
            .insert_layer(LayerPosition::Index(1), layer_bundle());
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
        app.world_mut()
            .commands()
            .entity(stack)
            .move_layer(layers[0], LayerPosition::Top);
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
        app.world_mut()
            .commands()
            .entity(stack)
            .remove_layer(layers[1]);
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
        app.world_mut()
            .commands()
            .entity(stack)
            .move_layer(top, LayerPosition::Bottom);
        app.world_mut().flush();
        assert_eq!(depths(&mut app, &[top, bottom]), [0.0, depth_of(1)]);
    }

    fn move_in(app: &mut App, stack: Entity, layer: Entity, to: LayerPosition) -> Vec<Entity> {
        let mut stack_mut = app.world_mut().entity_mut(stack);
        assert_eq!(move_layer_in(&mut stack_mut, layer, to), Ok(()));
        order(app, stack)
    }

    fn three_layers() -> (App, Entity, [Entity; 3]) {
        let (mut app, stack) = test_app();
        let layers = [(); 3].map(|()| push(&mut app, stack));
        (app, stack, layers)
    }

    #[test]
    fn insert_puts_the_layer_at_each_position() {
        let (mut app, stack, [bottom, middle, top]) = three_layers();
        let insert = |app: &mut App, at| {
            let layer = app
                .world_mut()
                .commands()
                .entity(stack)
                .insert_layer(at, layer_bundle());
            app.world_mut().flush();
            layer
        };
        let at_top = insert(&mut app, LayerPosition::Top);
        let at_bottom = insert(&mut app, LayerPosition::Bottom);
        let above_middle = insert(&mut app, LayerPosition::Above(middle));
        let below_top = insert(&mut app, LayerPosition::Below(top));
        let layer_count = order(&app, stack).len();
        let at_count = insert(&mut app, LayerPosition::Index(layer_count));
        assert_eq!(
            order(&app, stack),
            [
                at_bottom,
                bottom,
                middle,
                above_middle,
                below_top,
                top,
                at_top,
                at_count
            ]
        );
    }

    #[test]
    fn move_to_each_position_moving_up_and_down() {
        let (mut app, stack, [bottom, middle, top]) = three_layers();
        assert_eq!(
            move_in(&mut app, stack, bottom, LayerPosition::Above(middle)),
            [middle, bottom, top]
        );
        assert_eq!(
            move_in(&mut app, stack, top, LayerPosition::Below(middle)),
            [top, middle, bottom]
        );
        assert_eq!(
            move_in(&mut app, stack, top, LayerPosition::Above(bottom)),
            [middle, bottom, top]
        );
        assert_eq!(
            move_in(&mut app, stack, top, LayerPosition::Bottom),
            [top, middle, bottom]
        );
        assert_eq!(
            move_in(&mut app, stack, top, LayerPosition::Top),
            [middle, bottom, top]
        );
        assert_eq!(
            move_in(&mut app, stack, top, LayerPosition::Index(1)),
            [middle, top, bottom]
        );
    }

    #[test]
    fn move_index_is_the_final_index_and_the_top_is_count_minus_one() {
        let (mut app, stack, [bottom, middle, top]) = three_layers();
        assert_eq!(
            move_in(&mut app, stack, bottom, LayerPosition::Index(2)),
            [middle, top, bottom]
        );
        assert_eq!(
            move_in(&mut app, stack, bottom, LayerPosition::Index(0)),
            [bottom, middle, top]
        );
        let mut stack_mut = app.world_mut().entity_mut(stack);
        assert_eq!(
            move_layer_in(&mut stack_mut, bottom, LayerPosition::Index(3)),
            Err(StackError::IndexPastTop {
                stack,
                index: 3,
                highest_index: 2
            })
        );
    }

    #[test]
    fn moving_a_layer_relative_to_itself_does_nothing() {
        let (mut app, stack, [bottom, middle, top]) = three_layers();
        for to in [LayerPosition::Above(middle), LayerPosition::Below(middle)] {
            assert_eq!(move_in(&mut app, stack, middle, to), [bottom, middle, top]);
        }
    }

    #[test]
    fn a_foreign_entity_or_non_layer_child_gives_an_error_and_changes_nothing() {
        let (mut app, stack, layers) = three_layers();
        let other_stack = app.world_mut().spawn(GridStack).id();
        let foreign = push(&mut app, other_stack);
        let plain_child = app.world_mut().spawn(ChildOf(stack)).id();
        let before = order(&app, stack);
        for bad in [foreign, plain_child] {
            let not_a_layer = || Err(StackError::NotALayer { stack, entity: bad });
            let mut stack_mut = app.world_mut().entity_mut(stack);
            assert_eq!(
                move_layer_in(&mut stack_mut, bad, LayerPosition::Top),
                not_a_layer()
            );
            assert_eq!(
                move_layer_in(&mut stack_mut, layers[0], LayerPosition::Above(bad)),
                not_a_layer()
            );
            assert_eq!(
                move_layer_in(&mut stack_mut, layers[0], LayerPosition::Below(bad)),
                not_a_layer()
            );
            assert_eq!(remove_layer_in(&mut stack_mut, bad), not_a_layer());
        }
        assert_eq!(order(&app, stack), before);
        assert!(app.world().get_entity(foreign).is_ok());
        assert!(app.world().get_entity(plain_child).is_ok());
    }

    #[test]
    fn insert_with_a_bad_target_still_spawns_the_layer_on_top_and_reports() {
        let (mut app, stack, layers) = three_layers();
        let foreign = app.world_mut().spawn_empty().id();
        let layer = app.world_mut().spawn(layer_bundle()).id();
        let outcome = attach_layer(app.world_mut(), stack, layer, LayerPosition::Above(foreign));
        assert_eq!(
            outcome,
            Err(StackError::NotALayer {
                stack,
                entity: foreign
            })
        );
        assert_eq!(order(&app, stack), [layers[0], layers[1], layers[2], layer]);
    }

    #[test]
    fn attaching_a_layer_to_a_plain_entity_still_attaches_and_reports_not_a_stack() {
        let mut app = App::new();
        let plain = app.world_mut().spawn(Transform::default()).id();
        let layer = app.world_mut().spawn(layer_bundle()).id();
        let outcome = attach_layer(app.world_mut(), plain, layer, LayerPosition::Top);
        assert_eq!(outcome, Err(StackError::NotAStack { entity: plain }));
        assert_eq!(order(&app, plain), [layer]);
        let message = StackError::NotAStack { entity: plain }.to_string();
        assert!(message.contains("GridStack"), "{message}");
    }

    #[test]
    fn a_real_stack_attaches_without_a_report() {
        let (mut app, stack) = test_app();
        let layer = app.world_mut().spawn(layer_bundle()).id();
        let outcome = attach_layer(app.world_mut(), stack, layer, LayerPosition::Top);
        assert_eq!(outcome, Ok(()));
    }

    #[test]
    fn a_resize_of_a_plain_entity_reports_not_a_stack_and_a_stack_reports_nothing() {
        let mut app = App::new();
        let plain = app.world_mut().spawn(Transform::default()).id();
        let stack = app.world_mut().spawn(GridStack).id();
        let request = || PendingStackResize::Pixels {
            pixel_size: UVec2::new(16, 16),
            fills: Vec::new(),
        };
        let mut plain_mut = app.world_mut().entity_mut(plain);
        assert_eq!(
            apply_stack_resize(&mut plain_mut, request()),
            Err(StackError::NotAStack { entity: plain })
        );
        let mut stack_mut = app.world_mut().entity_mut(stack);
        assert_eq!(apply_stack_resize(&mut stack_mut, request()), Ok(()));
    }

    #[test]
    fn the_stack_commands_report_not_a_stack_through_the_error_handler_and_still_work() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        use bevy::ecs::error::{BevyError, ErrorContext};

        static REPORTS: AtomicUsize = AtomicUsize::new(0);
        fn count_not_a_stack(error: BevyError, _context: ErrorContext) {
            if matches!(
                error.downcast_ref::<StackError>(),
                Some(StackError::NotAStack { .. })
            ) {
                REPORTS.fetch_add(1, Ordering::SeqCst);
            }
        }

        let mut app = App::new();
        app.set_error_handler(count_not_a_stack);
        let plain = app.world_mut().spawn(Transform::default()).id();
        let first = app.world_mut().spawn((layer_bundle(), ChildOf(plain))).id();
        let second = app.world_mut().spawn((layer_bundle(), ChildOf(plain))).id();
        app.world_mut()
            .commands()
            .entity(plain)
            .move_layer(first, LayerPosition::Top)
            .remove_layer(second);
        app.world_mut().flush();
        assert_eq!(REPORTS.load(Ordering::SeqCst), 2);
        assert_eq!(order(&app, plain), [first]);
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
                .and_then(|grid| grid.get(IVec2::new(x.cast_signed(), y.cast_signed())))
                .map(|cell| cell.glyph())
        };
        assert_eq!(glyph_at(layers[0], 5, 1), Some('a'));
        assert_eq!(glyph_at(layers[1], 11, 1), Some('b'));
        assert_eq!(glyph_at(layers[0], 0, 0), Some(' '));
    }

    #[test]
    fn stack_cells_give_each_layer_its_own_count_over_the_same_area() {
        let (mut app, stack) = test_app();
        let layers: Vec<Entity> = (0..2).map(|_| push(&mut app, stack)).collect();
        let cell_sizes = [
            (layers[0], Some(UVec2::new(16, 16))),
            (layers[1], Some(UVec2::new(8, 16))),
        ];
        let pixel_size = pixel_size_of_stack_cells(cell_sizes[0].1, UVec2::new(5, 3));
        assert_eq!(pixel_size, Some(UVec2::new(80, 48)));
        resize_layer_grids(
            app.world_mut(),
            &cell_sizes,
            pixel_size.unwrap_or_default(),
            &[],
        );
        assert_eq!(size_of_layer(&app, layers[0]), Some(UVec2::new(5, 3)));
        assert_eq!(size_of_layer(&app, layers[1]), Some(UVec2::new(10, 3)));
    }

    #[test]
    fn stack_cells_need_a_known_bottom_layer_size() {
        assert_eq!(pixel_size_of_stack_cells(None, UVec2::ONE), None);
        assert_eq!(
            pixel_size_of_stack_cells(Some(UVec2::new(16, 16)), UVec2::MAX),
            Some(UVec2::MAX)
        );
    }

    #[test]
    fn resize_layers_in_cells_with_a_font_that_is_not_loaded_leaves_the_layers_alone() {
        let (mut app, stack) = test_app();
        app.init_resource::<GlyphFonts>();
        let layer = push(&mut app, stack);
        app.world_mut()
            .commands()
            .entity(stack)
            .resize_layers_in_cells(UVec2::new(4, 4), &[]);
        app.world_mut().flush();
        assert_eq!(size_of_layer(&app, layer), Some(UVec2::new(2, 2)));
    }

    #[test]
    fn a_resize_waits_for_a_pending_font_and_runs_when_it_loads() {
        let (mut app, stack) = test_app();
        app.init_resource::<GlyphFonts>();
        app.world_mut()
            .resource_mut::<GlyphFonts>()
            .mark_pending_for_test(GridFont::SAIKSISTT_8X8);
        let layer = push(&mut app, stack);
        app.world_mut()
            .commands()
            .entity(stack)
            .resize_layers(UVec2::new(40, 24), &[]);
        app.world_mut().flush();
        assert_eq!(size_of_layer(&app, layer), Some(UVec2::new(2, 2)));
        assert!(app.world().get::<PendingStackResize>(stack).is_some());

        app.world_mut()
            .resource_mut::<GlyphFonts>()
            .insert_for_test(GridFont::SAIKSISTT_8X8, UVec2::new(8, 8));
        resume_stack_resizes(app.world_mut());

        assert_eq!(size_of_layer(&app, layer), Some(UVec2::new(5, 3)));
        assert!(app.world().get::<PendingStackResize>(stack).is_none());
    }

    #[test]
    fn a_resize_by_cells_waits_for_the_pending_stack_font() {
        let (mut app, stack) = test_app();
        app.init_resource::<GlyphFonts>();
        let font = GridFont::SAIKSISTT_16X16;
        app.world_mut()
            .resource_mut::<GlyphFonts>()
            .insert_for_test(GridFont::SAIKSISTT_8X8, UVec2::new(8, 8));
        app.world_mut()
            .resource_mut::<GlyphFonts>()
            .mark_pending_for_test(font.clone());
        app.world_mut()
            .entity_mut(stack)
            .insert(StackCellFont::new(font.clone()));
        let layer = push(&mut app, stack);
        app.world_mut()
            .commands()
            .entity(stack)
            .resize_layers_in_cells(UVec2::new(4, 4), &[]);
        app.world_mut().flush();
        assert_eq!(size_of_layer(&app, layer), Some(UVec2::new(2, 2)));

        app.world_mut()
            .resource_mut::<GlyphFonts>()
            .insert_for_test(font, UVec2::new(16, 16));
        resume_stack_resizes(app.world_mut());

        assert_eq!(size_of_layer(&app, layer), Some(UVec2::new(8, 8)));
    }

    #[test]
    fn an_oversized_resize_is_clamped_and_remembered_once_until_the_size_fits_again() {
        let (mut app, stack) = test_app();
        let layer = push(&mut app, stack);
        let cell_sizes = [(layer, Some(UVec2::ONE))];
        let warned = |app: &App| {
            app.world()
                .resource::<OversizedLayerWarnings>()
                .0
                .contains(&layer)
        };
        // No cells are held (width 0), so this is cheap, but the height is over the maximum.
        let oversized = UVec2::new(0, u32::MAX);
        for _ in 0..2 {
            resize_layer_grids(app.world_mut(), &cell_sizes, oversized, &[]);
            assert_eq!(size_of_layer(&app, layer), Some(UVec2::new(0, 16_777_216)));
            assert!(warned(&app), "the layer stays remembered, so it warns once");
        }
        resize_layer_grids(app.world_mut(), &cell_sizes, UVec2::new(2, 2), &[]);
        assert!(!warned(&app), "a fitting size forgets the layer");
        resize_layer_grids(app.world_mut(), &cell_sizes, oversized, &[]);
        assert!(warned(&app), "a later overflow is remembered again");
        app.world_mut().entity_mut(layer).despawn();
        resize_layer_grids(app.world_mut(), &[], UVec2::ONE, &[]);
        assert!(!warned(&app), "a despawned layer is forgotten");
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
    fn a_stack_with_its_own_grid_starts_its_layers_one_depth_step_up() {
        let (mut app, stack) = test_app();
        app.world_mut().entity_mut(stack).insert(layer_bundle());
        let layers: Vec<Entity> = (0..2).map(|_| push(&mut app, stack)).collect();
        assert_eq!(depths(&mut app, &layers), [depth_of(1), depth_of(2)]);
        let own_depth = app
            .world()
            .get::<Transform>(stack)
            .map(|transform| transform.translation.z);
        assert_eq!(own_depth, Some(0.0));
    }

    #[test]
    fn a_grid_added_to_a_stack_later_moves_its_layers_up() {
        let (mut app, stack) = test_app();
        let layers: Vec<Entity> = (0..2).map(|_| push(&mut app, stack)).collect();
        assert_eq!(depths(&mut app, &layers), [0.0, depth_of(1)]);
        app.world_mut().entity_mut(stack).insert(layer_bundle());
        assert_eq!(depths(&mut app, &layers), [depth_of(1), depth_of(2)]);
    }

    fn glyph_in_last_cell(app: &App, entity: Entity) -> Option<char> {
        let grid = app.world().get::<TerminalGrid>(entity)?;
        let corner = IVec2::new(
            grid.width().cast_signed() - 1,
            grid.height().cast_signed() - 1,
        );
        grid.get(corner).map(|cell| cell.glyph())
    }

    #[test]
    fn resizing_counts_the_stacks_own_grid_as_the_first_layer() {
        let (mut app, stack) = test_app();
        app.init_resource::<GlyphFonts>();
        app.world_mut()
            .resource_mut::<GlyphFonts>()
            .insert_for_test(GridFont::SAIKSISTT_8X8, UVec2::new(8, 8));
        app.world_mut().entity_mut(stack).insert(layer_bundle());
        let layer = push(&mut app, stack);
        let stack_mut = app.world_mut().entity_mut(stack);
        assert_eq!(resized_entities(&stack_mut), [stack, layer]);
        app.world_mut()
            .commands()
            .entity(stack)
            .resize_layers(UVec2::new(40, 24), &[fill_with('a'), fill_with('b')]);
        app.world_mut().flush();
        assert_eq!(size_of_layer(&app, stack), Some(UVec2::new(5, 3)));
        assert_eq!(size_of_layer(&app, layer), Some(UVec2::new(5, 3)));
        assert_eq!(glyph_in_last_cell(&app, stack), Some('a'));
        assert_eq!(glyph_in_last_cell(&app, layer), Some('b'));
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
            commands
                .entity(stack)
                .move_layer(layers[0], LayerPosition::Top)
                .remove_layer(layers[0]);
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
