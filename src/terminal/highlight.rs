//! Highlight layers: a see-through layer that always covers another layer, for tints over a board.

use bevy::{
    ecs::{lifecycle::HookContext, reflect::ReflectComponent, world::DeferredWorld},
    prelude::*,
};

use super::{
    Cell, DirtyCells, GridCanvas, GridFont, LayerBounds, LayerOffset, LayerPlacement, MapView,
    MapViewWriter, OverlayLayer, TerminalGrid, TerminalSystems, follow_target::FollowTargetSystems,
    layers, panel::PanelSystems, stack::place_stack_layers,
};
use crate::save_support::SaveStateAppExt;
#[cfg(debug_assertions)]
use bevy::ecs::entity::EntityHashSet;

/// A see-through layer that always covers another layer, the target: the same grid size, the same
/// font, and the same place in the stack. Tint cells or shapes on it and clicks still reach the
/// layer below.
///
/// The layer is an [`OverlayLayer`], so it never receives pointer hits, and it needs no grid and no
/// font of its own: a fresh one is all [`Cell::TRANSPARENT`], and the library gives it the
/// target's size (new cells are transparent), [`GridFont`], and [`LayerBounds`] (so it follows a
/// [`Panel`](super::Panel), an [`InPanel`](super::InPanel), or bounds set by hand), and a copy of
/// the target's [`LayerPlacement`], if it has one. It keeps them in step every frame, so resizing
/// the target or moving its panel moves the highlights with it, and a bounds or placement the
/// target loses is removed from the highlight too. The layer has the target's size once the target
/// is sized (a target still waiting for its font has no size yet), so draw on it after that, for
/// example in a click handler.
///
/// The highlight's rectangle is in its [`LayerBounds`], copied from the target's; it has no
/// [`Panel`](super::Panel) component of its own, so do not look for one on it.
///
/// Push the highlight layer above its target in the same stack, so it is drawn over it. If the
/// target is despawned, the highlight layer stays as it is and stops following. A target that is
/// itself a `HighlightLayer` is not followed.
///
/// Draw on the layer through a [`GridWriter`](super::GridWriter) query with the
/// [`DrawTarget`](super::DrawTarget) methods; [`tint_cells`](super::DrawTarget::tint_cells) and
/// [`tint_shape`](super::DrawTarget::tint_shape) set only the background. They replace it: a
/// second tint on a cell overwrites the first, with no blending. Use a see-through color (an alpha
/// below 1) to let the board show.
///
/// ```ignore
/// let board = stack.push_layer((ChessBoardLayer, Panel::new(BOARD_RECTANGLE), build_board()));
/// stack.push_layer((ChessHighlights, HighlightLayer::over(board)));
///
/// // On a click:
/// highlights.clear(Cell::TRANSPARENT);
/// highlights.set_background(cell, SELECTED_TINT);
/// highlights.tint_cells(legal_moves(piece, &side_at), MOVE_TINT);
/// ```
///
/// A highlight over a [`MapView`] (a scrolling map) gets a [`MapView`] of its own, added when the
/// highlight is spawned, with a [`Cell::TRANSPARENT`] blank. Every frame the highlight takes the
/// map's origin and [`LayerOffset`], after a [`FollowTarget`](super::FollowTarget) has moved the
/// map, so the highlight scrolls with it and needs no `FollowTarget` of its own. Its cells are
/// grid cells of the map's window: write the tint with a
/// [`MapViewWriter`](super::MapViewWriter) and it stays on its map cell as the map scrolls. If the
/// target loses its `MapView`, the highlight keeps its own and stops mirroring. A target that gets
/// a `MapView` after the highlight was spawned does not give the highlight one (debug builds warn
/// once), so spawn the map's `MapView` before the highlight.
///
/// The mirror follows origin writes made in `Update` and by `FollowTarget`, in the same frame. A
/// system in `PostUpdate` that moves the map's origin runs too late for it, and the highlight
/// shows the move one frame later; the mirror's set is crate-private, so move the map in `Update`.
/// A move of a whole grid or more (a teleport) clears the highlight, so redraw your tint after it.
///
/// ```ignore
/// commands.spawn((HoverLayer, HighlightLayer::over(map), ChildOf(screen)));
///
/// fn tint_hovered_cell(
///     mut hover: Single<MapViewWriter, With<HoverLayer>>,
///     map: Single<&HoveredCell, With<MapLayer>>,
/// ) {
///     hover.clear(Cell::TRANSPARENT);
///     if let Some(cell) = map.cell() {
///         hover.set_background(cell, HOVER_TINT);
///     }
/// }
/// ```
///
/// The layer is saved with savestates, and its target is remapped when a save is loaded.
#[derive(Component, Reflect, Clone, Copy, Debug, PartialEq, Eq)]
#[reflect(Component)]
#[component(on_add = add_mirrored_map_view)]
#[require(
    OverlayLayer,
    TerminalGrid = TerminalGrid::from(GridCanvas::new(0, 0, Cell::TRANSPARENT))
)]
pub struct HighlightLayer {
    #[entities]
    target: Entity,
}

impl HighlightLayer {
    /// A highlight layer over `target`, which should be a layer of the same stack, below this one.
    ///
    /// ```ignore
    /// stack.push_layer((ChessHighlights, HighlightLayer::over(board)));
    /// ```
    pub const fn over(target: Entity) -> Self {
        Self { target }
    }

    /// The layer this one covers.
    pub const fn target(&self) -> Entity {
        self.target
    }
}

/// Gives a new highlight a [`MapView`] when its target has one. The insert is a command, applied
/// right after the spawn, so the view exists before any system runs. It never replaces a view the
/// highlight already has (a loaded savestate brings its own).
fn add_mirrored_map_view(mut world: DeferredWorld, context: HookContext) {
    let Some(highlight) = world.get::<HighlightLayer>(context.entity) else {
        return;
    };
    // A target without a map view is the ordinary highlight.
    let Some(target_view) = world.get::<MapView>(highlight.target()).copied() else {
        return;
    };
    let view = MapView::new(target_view.origin())
        .with_margin(target_view.margin())
        .with_blank(Cell::TRANSPARENT);
    world.commands().entity(context.entity).insert_if_new(view);
}

/// Scrolls each highlight's own map view with its target's: same origin (the cells scroll), same
/// layer offset, and same margin (which also corrects a margin the add hook copied before a
/// savestate load remapped the target). It sees origin writes made before it runs in the frame:
/// those of `Update` and of `FollowTarget`. A target that is gone or has no map view is left
/// alone.
fn mirror_target_map_views(
    mut highlights: Query<(&HighlightLayer, MapViewWriter)>,
    targets: Query<(&MapView, &LayerOffset), Without<HighlightLayer>>,
) {
    for (highlight, mut view) in &mut highlights {
        let Ok((target_view, target_offset)) = targets.get(highlight.target()) else {
            continue;
        };
        view.mirror(target_view.origin(), *target_offset, target_view.margin());
    }
}

/// What the follow system reads and writes on a highlight layer.
type HighlightData = (
    Entity,
    &'static HighlightLayer,
    &'static mut TerminalGrid,
    &'static mut DirtyCells,
    Option<&'static GridFont>,
    Option<&'static LayerBounds>,
    Option<&'static LayerPlacement>,
    Option<&'static mut FollowedShift>,
);

/// The target's accumulated resize shift the last time its highlight followed it. The difference
/// to the target's current value is how far the board moved since, so the tint can move with it.
/// It also remembers the target grid's serial: a different serial means the grid was replaced as a
/// whole (or loaded from a savestate), so the shift count is taken over without moving the tints.
/// It is not saved: a layer without it starts at the target's current shift (no move).
#[derive(Component, Clone, Copy, Debug)]
struct FollowedShift {
    shift: IVec2,
    serial: u64,
}

/// What the follow system reads on a target layer.
type TargetData = (
    &'static TerminalGrid,
    Option<&'static GridFont>,
    Option<&'static LayerBounds>,
    Option<&'static LayerPlacement>,
);

/// Makes every highlight layer match its target: grid size, font, bounds, and placement. It writes
/// only what differs, so a layer that already matches is not marked changed or redrawn.
///
/// When the target was resized with a shift (its cells moved), the highlight's cells move by the
/// same amount, so each tint stays on its board cell, also when only the shift changed. A target
/// grid that is replaced as a whole (`*grid = other`, or a savestate load) restarts its shift
/// count, so the highlight notices the new grid by its serial and moves no tints for it.
fn follow_highlight_targets(
    mut highlights: Query<HighlightData>,
    targets: Query<TargetData, Without<HighlightLayer>>,
    mut commands: Commands,
) {
    for (layer, highlight, mut grid, mut dirty_cells, font, bounds, placement, followed) in
        &mut highlights
    {
        // A despawned target is normal: the layer stays and stops following.
        let Ok((target_grid, target_font, target_bounds, target_placement)) =
            targets.get(highlight.target())
        else {
            continue;
        };
        let (width, height) = (target_grid.width(), target_grid.height());
        let target_shift = target_grid.accumulated_shift();
        let target_serial = target_grid.serial();
        let seen_shift = followed
            .as_ref()
            .filter(|followed| followed.serial == target_serial)
            .map_or(target_shift, |followed| followed.shift);
        let shift = target_shift.wrapping_sub(seen_shift);
        if grid.width() != width || grid.height() != height || shift != IVec2::ZERO {
            grid.resize_shifted(width, height, shift, Cell::TRANSPARENT);
            dirty_cells.mark_all();
        }
        match followed {
            Some(mut followed) => {
                if followed.shift != target_shift || followed.serial != target_serial {
                    followed.shift = target_shift;
                    followed.serial = target_serial;
                }
            }
            None => {
                commands.entity(layer).insert(FollowedShift {
                    shift: target_shift,
                    serial: target_serial,
                });
            }
        }
        if let Some(target_font) = target_font
            && font != Some(target_font)
        {
            commands.entity(layer).insert(target_font.clone());
        }
        if bounds != target_bounds {
            match target_bounds {
                Some(target_bounds) => commands.entity(layer).insert(*target_bounds),
                None => commands.entity(layer).remove::<LayerBounds>(),
            };
        }
        if placement != target_placement {
            match target_placement {
                Some(target_placement) => commands.entity(layer).insert(target_placement.clone()),
                None => commands.entity(layer).remove::<LayerPlacement>(),
            };
        }
    }
}

/// Whether `layer` comes before `target` in the stack's draw order (the order of `children`, first
/// is the bottom), which puts the highlight under the layer it should cover.
#[cfg(debug_assertions)]
fn is_below_target(children: &[Entity], layer: Entity, target: Entity) -> bool {
    let position = |wanted: Entity| children.iter().position(|&child| child == wanted);
    matches!((position(layer), position(target)), (Some(own), Some(other)) if own < other)
}

/// Warns once per highlight layer that is ordered below its target in the same stack, where the
/// target would hide it. Debug builds only.
#[cfg(debug_assertions)]
fn warn_highlights_below_targets(
    highlights: Query<(Entity, &HighlightLayer, &ChildOf)>,
    stacks: Query<&Children>,
    mut warned: Local<EntityHashSet>,
) {
    warned.retain(|&layer| highlights.contains(layer));
    for (layer, highlight, parent) in &highlights {
        let below = stacks
            .get(parent.parent())
            .is_ok_and(|children| is_below_target(children, layer, highlight.target()));
        if below && warned.insert(layer) {
            warn!(
                "Highlight layer {layer} is below its target {}, so the target hides it; push the \
                 highlight layer above the target",
                highlight.target()
            );
        } else if !below {
            warned.remove(&layer);
        }
    }
}

/// Warns once per highlight layer whose target has a [`MapView`] while the highlight has none (the
/// target got its view after the highlight spawned), because the tint would not scroll. Debug
/// builds only.
#[cfg(debug_assertions)]
fn warn_highlights_without_map_view(
    highlights: Query<(Entity, &HighlightLayer, Has<MapView>)>,
    mapped_targets: Query<(), (With<MapView>, Without<HighlightLayer>)>,
    mut warned: Local<EntityHashSet>,
) {
    warned.retain(|&layer| highlights.contains(layer));
    for (layer, highlight, has_view) in &highlights {
        let missing = !has_view && mapped_targets.contains(highlight.target());
        if missing && warned.insert(layer) {
            warn!(
                "Highlight layer {layer} has no MapView, but its target {} has one, so the tint \
                 will not scroll with the map; spawn the map's MapView before the highlight layer",
                highlight.target()
            );
        } else if !missing {
            warned.remove(&layer);
        }
    }
}

/// Saves [`HighlightLayer`] with savestates and registers the system that follows targets. It runs
/// before the stack places its layers, so the bounds are current when the layers are moved.
pub(super) fn add_highlight_systems(app: &mut App) {
    app.register_saved_component::<HighlightLayer>()
        .add_systems(
            PostUpdate,
            follow_highlight_targets
                .after(PanelSystems::Bounds)
                .after(PanelSystems::Sizing)
                .before(place_stack_layers)
                .before(TerminalSystems::SyncGrids),
        )
        .add_systems(
            PostUpdate,
            mirror_target_map_views
                .after(follow_highlight_targets)
                .after(FollowTargetSystems)
                .before(layers::apply_layer_offsets)
                .before(TerminalSystems::SyncGrids),
        );
    #[cfg(debug_assertions)]
    app.add_systems(
        PostUpdate,
        (
            warn_highlights_below_targets,
            warn_highlights_without_map_view.after(mirror_target_map_views),
        ),
    );
}

#[cfg(test)]
mod tests {
    use bevy::ecs::system::RunSystemOnce;
    #[cfg(feature = "save_state")]
    use bevy_save_state::{Saved, load_from_string, save_to_string};

    use super::*;
    use crate::terminal::{
        CellRectangle, DrawTarget, GlyphFonts, GridStack, InPanel, Panel, StackCellFont,
        StackPanels, Terminal, cell_layout::add_cell_layout_systems,
        layer_bounds::sync_panel_bounds, panel::add_panel_systems, shape::CenteredShape,
        stack::add_stack_systems,
    };

    const WIDE: GridFont = GridFont::SAIKSISTT_16X16;
    const HALF: GridFont = GridFont::SAIKSISTT_8X16;
    const TINT: Color = Color::srgba(0.2, 0.8, 0.2, 0.4);

    fn test_app() -> App {
        let mut app = App::new();
        app.init_resource::<GlyphFonts>();
        add_stack_systems(&mut app);
        add_cell_layout_systems(&mut app);
        add_panel_systems(&mut app);
        add_highlight_systems(&mut app);
        app.add_systems(PostUpdate, sync_panel_bounds.in_set(PanelSystems::Bounds));
        let mut fonts = app.world_mut().resource_mut::<GlyphFonts>();
        fonts.insert_for_test(WIDE, UVec2::new(16, 16));
        fonts.insert_for_test(HALF, UVec2::new(8, 16));
        app
    }

    fn grid_size(app: &App, layer: Entity) -> Option<UVec2> {
        app.world()
            .get::<TerminalGrid>(layer)
            .map(|grid| UVec2::new(grid.width(), grid.height()))
    }

    fn all_transparent(app: &App, layer: Entity) -> bool {
        app.world().get::<TerminalGrid>(layer).is_some_and(|grid| {
            (0..grid.height().cast_signed()).all(|y| {
                (0..grid.width().cast_signed())
                    .all(|x| grid.get(IVec2::new(x, y)) == Some(&Cell::TRANSPARENT))
            })
        })
    }

    fn bounds_of(app: &App, layer: Entity) -> Option<CellRectangle> {
        app.world()
            .get::<LayerBounds>(layer)
            .map(LayerBounds::rectangle)
    }

    fn board_and_highlight(app: &mut App, rectangle: CellRectangle) -> (Entity, Entity, Entity) {
        let stack = app
            .world_mut()
            .spawn((GridStack, StackCellFont::new(WIDE)))
            .id();
        let board = app
            .world_mut()
            .spawn((Panel::new(rectangle), ChildOf(stack)))
            .id();
        let highlight = app
            .world_mut()
            .spawn((HighlightLayer::over(board), ChildOf(stack)))
            .id();
        (stack, board, highlight)
    }

    fn tinted(canvas: &GridCanvas, x: i32, y: i32) -> bool {
        canvas
            .get(IVec2::new(x, y))
            .is_some_and(|cell| cell.background() == TINT)
    }

    #[test]
    fn tint_cells_sets_the_background_of_cells_inside_and_skips_cells_outside() {
        let mut canvas = GridCanvas::new(3, 3, Cell::new('x', Color::WHITE, Color::NONE));
        canvas.tint_cells(
            [IVec2::new(1, 1), IVec2::new(5, 5), IVec2::new(-1, 0)],
            TINT,
        );
        assert!(tinted(&canvas, 1, 1));
        assert_eq!(canvas.get(IVec2::new(1, 1)).map(Cell::glyph), Some('x'));
        assert!(!tinted(&canvas, 0, 0));
        assert!(!tinted(&canvas, 2, 2));
    }

    #[test]
    fn tint_shape_fills_the_shape_and_clips_it_at_the_grid_edge() {
        let mut canvas = GridCanvas::new(5, 5, Cell::TRANSPARENT);
        canvas.tint_shape(CenteredShape::circle(IVec2::new(0, 0), 1.0), TINT);
        assert!(tinted(&canvas, 0, 0));
        assert!(tinted(&canvas, 1, 0));
        assert!(tinted(&canvas, 0, 1));
        assert!(!tinted(&canvas, 2, 2));
        assert!(!tinted(&canvas, 4, 4));
    }

    #[test]
    fn a_highlight_over_a_panel_matches_its_size_font_and_rectangle() {
        let mut app = test_app();
        let rectangle = CellRectangle::new(2, 1, 5, 3);
        let (_, _, highlight) = board_and_highlight(&mut app, rectangle);
        app.update();
        app.update();
        assert_eq!(grid_size(&app, highlight), Some(UVec2::new(5, 3)));
        assert_eq!(app.world().get::<GridFont>(highlight), Some(&WIDE));
        assert_eq!(bounds_of(&app, highlight), Some(rectangle));
        assert!(all_transparent(&app, highlight));
    }

    #[test]
    fn a_highlight_follows_a_resized_panel() {
        let mut app = test_app();
        let (_, board, highlight) = board_and_highlight(&mut app, CellRectangle::new(0, 0, 5, 3));
        app.update();
        app.update();
        let larger = CellRectangle::new(1, 1, 7, 2);
        if let Some(mut panel) = app.world_mut().get_mut::<Panel>(board) {
            panel.set_rectangle(larger);
        }
        app.update();
        app.update();
        assert_eq!(grid_size(&app, highlight), Some(UVec2::new(7, 2)));
        assert_eq!(bounds_of(&app, highlight), Some(larger));
        assert!(all_transparent(&app, highlight));
    }

    fn tint_background_at(app: &App, highlight: Entity, x: i32) -> Option<Color> {
        app.world()
            .get::<TerminalGrid>(highlight)
            .and_then(|grid| grid.get(IVec2::new(x, 1)).map(|cell| cell.background()))
    }

    fn highlight_over_a_tinted_grid(app: &mut App) -> (Entity, Entity) {
        let target = app
            .world_mut()
            .spawn((
                TerminalGrid::from(GridCanvas::new(4, 4, Cell::default())),
                WIDE,
            ))
            .id();
        let highlight = app.world_mut().spawn(HighlightLayer::over(target)).id();
        app.update();
        app.update();
        if let Some(mut grid) = app.world_mut().get_mut::<TerminalGrid>(highlight) {
            grid.set(IVec2::new(1, 1), Cell::TRANSPARENT.with_background(TINT));
        }
        (target, highlight)
    }

    #[test]
    fn a_highlight_follows_a_shifted_target_resize() {
        let mut app = test_app();
        let (target, highlight) = highlight_over_a_tinted_grid(&mut app);
        // The target grows by two columns at the left: board cell (1, 1) is now at (3, 1).
        if let Some(mut grid) = app.world_mut().get_mut::<TerminalGrid>(target) {
            grid.resize_shifted(6, 4, IVec2::new(2, 0), Cell::default());
        }
        app.update();
        assert_ne!(tint_background_at(&app, highlight, 1), Some(TINT));
        assert_eq!(tint_background_at(&app, highlight, 3), Some(TINT));
    }

    #[test]
    fn replacing_the_target_grid_wholesale_moves_no_tints() {
        let mut app = test_app();
        let (target, highlight) = highlight_over_a_tinted_grid(&mut app);
        if let Some(mut grid) = app.world_mut().get_mut::<TerminalGrid>(target) {
            grid.resize_shifted(6, 4, IVec2::new(2, 0), Cell::default());
        }
        app.update();
        assert_eq!(tint_background_at(&app, highlight, 3), Some(TINT));
        app.world_mut()
            .entity_mut(target)
            .insert(TerminalGrid::from(GridCanvas::new(6, 4, Cell::default())));
        app.update();
        app.update();
        assert_eq!(tint_background_at(&app, highlight, 3), Some(TINT));
    }

    #[test]
    fn a_highlight_follows_a_shift_that_keeps_the_size() {
        let mut app = test_app();
        let (target, highlight) = highlight_over_a_tinted_grid(&mut app);
        if let Some(mut grid) = app.world_mut().get_mut::<TerminalGrid>(target) {
            grid.resize_shifted(4, 4, IVec2::new(1, 0), Cell::default());
        }
        app.update();
        assert_eq!(tint_background_at(&app, highlight, 2), Some(TINT));
        app.update();
        assert_eq!(
            tint_background_at(&app, highlight, 2),
            Some(TINT),
            "a shift is applied once"
        );
    }

    #[test]
    fn a_highlight_keeps_its_cells_when_nothing_changes() {
        let mut app = test_app();
        let (_, _, highlight) = board_and_highlight(&mut app, CellRectangle::new(0, 0, 4, 4));
        app.update();
        app.update();
        let mut canvas = GridCanvas::new(4, 4, Cell::TRANSPARENT);
        canvas.set_background(IVec2::new(1, 1), TINT);
        app.world_mut()
            .entity_mut(highlight)
            .insert(TerminalGrid::from(canvas));
        app.update();
        let cell = app
            .world()
            .get::<TerminalGrid>(highlight)
            .and_then(|grid| grid.get(IVec2::new(1, 1)).copied());
        assert_eq!(cell.map(|cell| cell.background()), Some(TINT));
    }

    #[test]
    fn a_highlight_over_a_panel_inside_a_terminal_follows_it() {
        let mut app = test_app();
        let terminal = app
            .world_mut()
            .spawn((
                Terminal::new(UVec2::new(20, 6), HALF),
                children![Panel::new(CellRectangle::new(4, 1, 8, 4))],
            ))
            .id();
        let map = app
            .world()
            .get::<Children>(terminal)
            .and_then(|children| children.first().copied());
        let Some(map) = map else {
            panic!("the terminal has a panel child");
        };
        let highlight = app
            .world_mut()
            .spawn((HighlightLayer::over(map), ChildOf(terminal)))
            .id();
        app.update();
        app.update();
        assert_eq!(grid_size(&app, highlight), Some(UVec2::new(8, 4)));
        assert_eq!(app.world().get::<GridFont>(highlight), Some(&HALF));
        assert_eq!(
            bounds_of(&app, highlight),
            Some(CellRectangle::new(4, 1, 8, 4))
        );
    }

    #[test]
    fn a_highlight_stays_when_its_target_is_despawned() {
        let mut app = test_app();
        let (_, board, highlight) = board_and_highlight(&mut app, CellRectangle::new(0, 0, 4, 4));
        app.update();
        app.update();
        app.world_mut().despawn(board);
        app.update();
        assert_eq!(grid_size(&app, highlight), Some(UVec2::new(4, 4)));
    }

    #[cfg(feature = "save_state")]
    #[test]
    fn loading_a_savestate_remaps_the_target_to_the_new_board() {
        let mut app = App::new();
        app.add_plugins(bevy_save_state::SaveStatePlugin)
            .register_saved_component::<Panel>()
            .register_saved_component::<HighlightLayer>();
        let world = app.world_mut();
        let board = world
            .spawn((Saved, Panel::new(CellRectangle::new(0, 0, 4, 4))))
            .id();
        world.spawn((Saved, HighlightLayer::over(board)));
        let text = save_to_string(world).expect("the world saves");
        load_from_string(world, &text).expect("the save loads");
        let mut highlights = world.query::<&HighlightLayer>();
        let target = highlights.single(world).expect("one highlight").target();
        assert_ne!(target, board, "the target was not remapped");
        assert!(world.get::<Panel>(target).is_some());
    }

    #[derive(Resource, Default)]
    struct ChangeRecord {
        grid_changed: bool,
        bounds_changed: bool,
    }

    fn record_changes(
        highlights: Query<(Ref<TerminalGrid>, Ref<LayerBounds>), With<HighlightLayer>>,
        mut record: ResMut<ChangeRecord>,
    ) {
        for (grid, bounds) in &highlights {
            record.grid_changed = grid.is_changed();
            record.bounds_changed = bounds.is_changed();
        }
    }

    #[test]
    fn a_settled_highlight_is_not_written_again() {
        let mut app = test_app();
        app.init_resource::<ChangeRecord>()
            .add_systems(PostUpdate, record_changes.after(follow_highlight_targets));
        board_and_highlight(&mut app, CellRectangle::new(0, 0, 4, 4));
        for _ in 0..3 {
            app.update();
        }
        app.update();
        let record = app.world().resource::<ChangeRecord>();
        assert!(!record.grid_changed);
        assert!(!record.bounds_changed);
    }

    #[test]
    fn a_highlight_over_an_in_panel_target_matches_a_moved_panel_in_the_same_update() {
        let mut app = test_app();
        let first = CellRectangle::new(0, 0, 5, 3);
        let stack = app
            .world_mut()
            .spawn((
                GridStack,
                StackCellFont::new(WIDE),
                StackPanels::new().with("map", first),
            ))
            .id();
        let board = app
            .world_mut()
            .spawn((
                InPanel::new("map"),
                TerminalGrid::from(GridCanvas::new(5, 3, Cell::default())),
                WIDE,
                ChildOf(stack),
            ))
            .id();
        let highlight = app
            .world_mut()
            .spawn((HighlightLayer::over(board), ChildOf(stack)))
            .id();
        app.update();
        app.update();
        assert_eq!(bounds_of(&app, highlight), Some(first));
        let moved = CellRectangle::new(3, 2, 5, 3);
        if let Some(mut panels) = app.world_mut().get_mut::<StackPanels>(stack) {
            panels.set("map", moved);
        }
        app.update();
        assert_eq!(bounds_of(&app, highlight), Some(moved));
    }

    #[test]
    fn a_highlight_loses_bounds_and_placement_that_its_target_loses() {
        let mut app = test_app();
        let (_, board, highlight) = board_and_highlight(&mut app, CellRectangle::new(0, 0, 4, 4));
        app.world_mut()
            .entity_mut(board)
            .insert(LayerPlacement::default());
        app.update();
        app.update();
        assert!(app.world().get::<LayerBounds>(highlight).is_some());
        assert!(app.world().get::<LayerPlacement>(highlight).is_some());
        app.world_mut()
            .entity_mut(board)
            .remove::<(LayerBounds, LayerPlacement)>();
        app.update();
        app.update();
        assert!(app.world().get::<LayerBounds>(highlight).is_none());
        assert!(app.world().get::<LayerPlacement>(highlight).is_none());
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_layer_listed_before_its_target_is_below_it() {
        let mut world = World::new();
        let lower = world.spawn_empty().id();
        let upper = world.spawn_empty().id();
        assert!(is_below_target(&[lower, upper], lower, upper));
        assert!(!is_below_target(&[lower, upper], upper, lower));
        assert!(!is_below_target(&[lower], upper, lower));
    }

    fn map_and_highlight(app: &mut App) -> (Entity, Entity) {
        let stack = app
            .world_mut()
            .spawn((GridStack, StackCellFont::new(WIDE)))
            .id();
        let map = app
            .world_mut()
            .spawn((
                Panel::new(CellRectangle::new(0, 0, 8, 6)),
                MapView::default(),
                ChildOf(stack),
            ))
            .id();
        let highlight = app
            .world_mut()
            .spawn((HighlightLayer::over(map), ChildOf(stack)))
            .id();
        (map, highlight)
    }

    fn scroll_map_to(app: &mut App, map: Entity, camera: Vec2) {
        app.world_mut()
            .run_system_once(move |mut maps: Query<MapViewWriter>| {
                maps.get_mut(map)
                    .expect("the map has a view")
                    .follow_camera(camera);
            })
            .expect("the scroll system runs");
    }

    fn view_state(app: &App, layer: Entity) -> (Option<IVec2>, Option<LayerOffset>) {
        (
            app.world().get::<MapView>(layer).map(MapView::origin),
            app.world().get::<LayerOffset>(layer).copied(),
        )
    }

    #[test]
    fn a_highlight_over_a_map_view_has_a_transparent_map_view_right_after_the_spawn() {
        let mut app = test_app();
        let (map, highlight) = map_and_highlight(&mut app);
        let view = app.world().get::<MapView>(highlight);
        assert_eq!(view.map(MapView::blank), Some(Cell::TRANSPARENT));
        assert_eq!(
            view.map(MapView::margin),
            app.world().get::<MapView>(map).map(MapView::margin)
        );
    }

    #[test]
    fn a_highlight_over_a_scrolled_map_has_the_maps_origin_and_offset() {
        let mut app = test_app();
        let (map, highlight) = map_and_highlight(&mut app);
        app.update();
        app.update();
        scroll_map_to(&mut app, map, Vec2::new(53.0, 37.0));
        app.update();
        let (origin, offset) = view_state(&app, map);
        assert_ne!(
            offset,
            Some(LayerOffset::default()),
            "the map did not scroll"
        );
        assert_eq!(view_state(&app, highlight), (origin, offset));
    }

    #[test]
    fn a_tint_stays_on_its_map_cell_after_the_origin_steps() {
        let mut app = test_app();
        let (map, highlight) = map_and_highlight(&mut app);
        app.update();
        app.update();
        scroll_map_to(&mut app, map, Vec2::new(48.0, 32.0));
        app.update();
        let world_cell = IVec2::new(3, 4);
        let grid_cell_of = |app: &App| {
            let grid = app.world().get::<TerminalGrid>(highlight)?;
            let view = app.world().get::<MapView>(highlight)?;
            view.grid_cell(world_cell, grid.width(), grid.height())
        };
        let Some(before) = grid_cell_of(&app) else {
            panic!("the world cell is in view before the scroll");
        };
        app.world_mut()
            .run_system_once(move |mut writers: Query<MapViewWriter>| {
                writers
                    .get_mut(highlight)
                    .expect("the highlight has a view")
                    .set_background(before, TINT);
            })
            .expect("the tint system runs");
        scroll_map_to(&mut app, map, Vec2::new(64.0, 32.0));
        app.update();
        let Some(after) = grid_cell_of(&app) else {
            panic!("the world cell is in view after the scroll");
        };
        assert_ne!(before, after, "the origin did not step");
        let tinted_cell = app
            .world()
            .get::<TerminalGrid>(highlight)
            .and_then(|grid| grid.get(after).copied());
        assert_eq!(tinted_cell.map(|cell| cell.background()), Some(TINT));
    }

    #[test]
    fn a_map_jump_of_more_than_the_grid_clears_the_highlight() {
        let mut app = test_app();
        let (map, highlight) = map_and_highlight(&mut app);
        app.update();
        app.update();
        app.world_mut()
            .run_system_once(move |mut writers: Query<MapViewWriter>| {
                writers
                    .get_mut(highlight)
                    .expect("the highlight has a view")
                    .set_background(IVec2::new(2, 2), TINT);
            })
            .expect("the tint system runs");
        scroll_map_to(&mut app, map, Vec2::new(1600.0, 1600.0));
        app.update();
        assert!(all_transparent(&app, highlight));
    }

    #[test]
    fn the_mirror_corrects_a_wrong_margin() {
        let mut app = test_app();
        let (map, highlight) = map_and_highlight(&mut app);
        app.update();
        app.world_mut()
            .entity_mut(highlight)
            .insert(MapView::default().with_margin(5));
        app.update();
        assert_eq!(
            app.world().get::<MapView>(highlight).map(MapView::margin),
            app.world().get::<MapView>(map).map(MapView::margin)
        );
    }

    #[test]
    fn a_target_without_a_map_view_gives_the_highlight_none() {
        let mut app = test_app();
        let (_, _, highlight) = board_and_highlight(&mut app, CellRectangle::new(0, 0, 4, 4));
        app.update();
        app.update();
        assert!(app.world().get::<MapView>(highlight).is_none());
        assert!(app.world().get::<LayerOffset>(highlight).is_none());
    }

    #[test]
    fn a_highlight_keeps_its_map_view_and_stops_mirroring_when_the_target_loses_its_view() {
        let mut app = test_app();
        let (map, highlight) = map_and_highlight(&mut app);
        app.update();
        app.update();
        scroll_map_to(&mut app, map, Vec2::new(53.0, 37.0));
        app.update();
        let mirrored = view_state(&app, highlight);
        app.world_mut().entity_mut(map).remove::<MapView>();
        app.update();
        assert_eq!(view_state(&app, highlight), mirrored);
        assert!(app.world().get::<MapView>(highlight).is_some());
    }

    #[test]
    fn the_highlight_reports_its_target() {
        let target = Entity::PLACEHOLDER;
        assert_eq!(HighlightLayer::over(target).target(), target);
    }
}
