//! Finding the [`GridGlyph`] that sits on a cell of a layer.

use bevy::{
    ecs::{
        query::{ROQueryItem, ReadOnlyQueryData},
        system::SystemParam,
    },
    prelude::*,
};

use super::{GridCell, GridGlyph, GridSlide};

/// Finds the [`GridGlyph`] entities that sit on a cell of a layer, for a click or a hover.
///
/// Add it as a system parameter. Both methods name the layer (the entity with the glyphs as
/// children) and the cell, and answer from the world as it is when the system runs: a glyph
/// spawned by commands that have been applied, moved with its [`GridCell`], reparented to another
/// layer, or despawned is found or gone at once, even in the same frame, in an observer, and after
/// a savestate load.
///
/// It works like [`Query`]: the type parameter names the data you want from each glyph. Plain
/// `GlyphsOnCells` gives the glyph entities. `GlyphsOnCells<(Entity, &ChessPiece)>` gives each
/// glyph's entity and its `ChessPiece`, and `GlyphsOnCells<&Goblin>` only the `Goblin`. A glyph
/// that does not have the required data is skipped, so a decoration glyph drawn on top of a piece
/// does not hide the piece. Optional data (`Option<&Goblin>`, `Has<Goblin>`) matches every glyph,
/// as it does in a `Query`. The data must be read-only.
///
/// It reads [`GridCell`], [`GridSlide`], and [`Children`], so a system that also takes a
/// `Query<&mut GridCell>` (or `&mut GridSlide`, or `&mut Children`) cannot take it: Bevy refuses
/// the system when it starts. Look the glyph up, then move it with commands (insert a new
/// `GridCell` or a `GridSlide`), or put the two in a `ParamSet`.
///
/// ```ignore
/// // Plain: the glyph entities.
/// fn on_cell_clicked(click: On<CellClicked>, glyphs: GlyphsOnCells, pieces: Query<&ChessPiece>) {
///     let Some(piece_entity) = glyphs.top_at(click.layer, click.cell) else { return };
///     let Ok(piece) = pieces.get(piece_entity) else { return };
///     // ...
/// }
///
/// for glyph in glyphs.at(board, cell) {
///     // every glyph on the cell, topmost first
/// }
///
/// // Typed: name the data you want, as in a Query.
/// fn on_board_clicked(click: On<CellClicked>, glyphs: GlyphsOnCells<(Entity, &ChessPiece)>) {
///     let Some((entity, piece)) = glyphs.top_at(click.layer, click.cell) else { return };
///     // ...
/// }
///
/// fn show_tooltip(glyphs: GlyphsOnCells<&Goblin>) {
///     if let Some(goblin) = glyphs.top_at(map, cell) {
///         // the topmost glyph on the cell that is a goblin
///     }
/// }
/// ```
///
/// A glyph that is sliding counts as sitting on the slide's target cell, not on the cell it left
/// or the cell it is drawn over now. Pieces that are about to land are already where the game
/// logic says they are.
///
/// Glyphs on one cell are ordered by their place among the layer's children: the glyph that was
/// added to the layer last is the topmost, and moving a glyph to another layer puts it last there.
/// The drawing follows the same order: each glyph is drawn a little above the one before it among
/// the layer's children, so the glyph `top_at` names is the one you see. Only the first 1024
/// children of a layer get their own depth (every child counts, not only glyphs: drawings, panel
/// layers, and more); later ones draw at the depth of the 1024th.
///
/// The answers go by the glyph's [`GridCell`] (or its slide's target), not by the drawn pixel
/// position or the pixel offset. While a glyph plays a moving or growing effect (bump, shake,
/// pop, bounce), it is drawn raised above its neighbors, so for that moment the picture can
/// differ from `top_at`.
///
/// Removing or reparenting one glyph shifts the depth of every later sibling, which sorts their
/// drawings again in that frame. That is fine for a board, and noticeable for thousands of glyphs
/// on one layer.
///
/// Each call walks the children of the one layer, so its cost grows with the glyphs of that layer,
/// not with the glyphs of the whole world. A glyph whose parent is not that layer is never found
/// through it.
#[derive(SystemParam)]
pub struct GlyphsOnCells<'w, 's, D: ReadOnlyQueryData + 'static = Entity> {
    layers: Query<'w, 's, &'static Children>,
    placements: Query<'w, 's, (&'static GridCell, Option<&'static GridSlide>), With<GridGlyph>>,
    data: Query<'w, 's, D, With<GridGlyph>>,
}

impl<'s, D: ReadOnlyQueryData + 'static> GlyphsOnCells<'_, 's, D> {
    /// The data of every glyph on `cell` of `layer` that has it, topmost first. The cell counts
    /// a sliding glyph at the slide's target. A layer with no glyphs, or an entity that is not a
    /// layer, gives none.
    ///
    /// ```ignore
    /// for glyph in glyphs.at(board, cell) {
    ///     commands.entity(glyph).insert(GridPop::new(0.15));
    /// }
    /// ```
    pub fn at<'a>(
        &'a self,
        layer: Entity,
        cell: IVec2,
    ) -> impl Iterator<Item = ROQueryItem<'a, 's, D>> + 'a {
        self.layers
            .get(layer)
            .into_iter()
            .flat_map(|children| children.iter().rev())
            .filter(move |&child| {
                self.placements
                    .get(child)
                    .is_ok_and(|(glyph_cell, slide)| Self::resting_cell(glyph_cell, slide) == cell)
            })
            .filter_map(move |child| self.data.get(child).ok())
    }

    /// The data of the topmost glyph on `cell` of `layer` that has it, or `None` when no glyph
    /// on the cell does.
    ///
    /// ```ignore
    /// let Some(piece) = glyphs.top_at(click.layer, click.cell) else { return };
    /// ```
    pub fn top_at(&self, layer: Entity, cell: IVec2) -> Option<ROQueryItem<'_, 's, D>> {
        self.at(layer, cell).next()
    }

    /// The cell a glyph counts as sitting on: the slide's target while it slides.
    fn resting_cell(cell: &GridCell, slide: Option<&GridSlide>) -> IVec2 {
        slide.map_or_else(|| cell.cell(), GridSlide::target)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use bevy::{
        ecs::system::SystemState,
        picking::pointer::{PointerButton, PointerId},
        time::TimeUpdateStrategy,
    };
    #[cfg(feature = "save_state")]
    use bevy_save_state::{
        SaveStateAppExt, SaveStatePlugin, Saved, load_from_string, save_to_string,
    };

    use super::*;
    #[cfg(feature = "save_state")]
    use crate::terminal::{Cell, TerminalGrid};
    use crate::terminal::{
        CellClicked, GridFont, HeadlessTerminalPlugin, Terminal, grid_glyph::advance_grid_slides,
    };

    fn glyph_app() -> (App, Entity) {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, HeadlessTerminalPlugin));
        let layer = spawn_layer(&mut app);
        app.update();
        (app, layer)
    }

    fn spawn_layer(app: &mut App) -> Entity {
        app.world_mut()
            .spawn(Terminal::new(UVec2::new(8, 8), GridFont::SAIKSISTT_8X16))
            .id()
    }

    fn spawn_glyph(app: &mut App, layer: Entity, cell: IVec2) -> Entity {
        app.world_mut()
            .spawn((
                GridGlyph::new('a', Color::WHITE),
                GridCell::at(cell),
                ChildOf(layer),
            ))
            .id()
    }

    fn glyphs_at(world: &mut World, layer: Entity, cell: IVec2) -> Vec<Entity> {
        let mut state = SystemState::<GlyphsOnCells>::new(world);
        let glyphs = state
            .get(world)
            .expect("the glyph index parameter is valid");
        glyphs.at(layer, cell).collect()
    }

    fn top_glyph_at(world: &mut World, layer: Entity, cell: IVec2) -> Option<Entity> {
        let mut state = SystemState::<GlyphsOnCells>::new(world);
        let glyphs = state
            .get(world)
            .expect("the glyph index parameter is valid");
        glyphs.top_at(layer, cell)
    }

    const CELL: IVec2 = IVec2::new(2, 3);

    #[test]
    fn a_spawned_glyph_is_found_and_a_despawned_one_is_gone() {
        let (mut app, layer) = glyph_app();
        assert_eq!(top_glyph_at(app.world_mut(), layer, CELL), None);
        let glyph = spawn_glyph(&mut app, layer, CELL);
        assert_eq!(top_glyph_at(app.world_mut(), layer, CELL), Some(glyph));
        assert!(glyphs_at(app.world_mut(), layer, IVec2::ZERO).is_empty());
        app.world_mut().despawn(glyph);
        assert_eq!(top_glyph_at(app.world_mut(), layer, CELL), None);
    }

    #[test]
    fn changing_the_cell_in_place_or_by_insert_moves_the_glyph() {
        let (mut app, layer) = glyph_app();
        let glyph = spawn_glyph(&mut app, layer, CELL);
        app.world_mut()
            .get_mut::<GridCell>(glyph)
            .expect("the glyph has a cell")
            .set_cell(IVec2::new(5, 5));
        assert_eq!(top_glyph_at(app.world_mut(), layer, CELL), None);
        assert_eq!(
            top_glyph_at(app.world_mut(), layer, IVec2::new(5, 5)),
            Some(glyph)
        );
        app.world_mut().entity_mut(glyph).insert(GridCell::at(CELL));
        assert_eq!(top_glyph_at(app.world_mut(), layer, CELL), Some(glyph));
    }

    #[test]
    fn a_reparented_glyph_follows_its_new_layer() {
        let (mut app, layer) = glyph_app();
        let other = spawn_layer(&mut app);
        let glyph = spawn_glyph(&mut app, layer, CELL);
        app.world_mut().entity_mut(glyph).insert(ChildOf(other));
        assert_eq!(top_glyph_at(app.world_mut(), layer, CELL), None);
        assert_eq!(top_glyph_at(app.world_mut(), other, CELL), Some(glyph));
    }

    #[test]
    fn glyphs_on_two_layers_are_kept_apart() {
        let (mut app, layer) = glyph_app();
        let other = spawn_layer(&mut app);
        let first = spawn_glyph(&mut app, layer, CELL);
        let second = spawn_glyph(&mut app, other, CELL);
        assert_eq!(glyphs_at(app.world_mut(), layer, CELL), vec![first]);
        assert_eq!(glyphs_at(app.world_mut(), other, CELL), vec![second]);
    }

    #[test]
    fn two_glyphs_on_one_cell_come_topmost_first() {
        let (mut app, layer) = glyph_app();
        let lower = spawn_glyph(&mut app, layer, CELL);
        let upper = spawn_glyph(&mut app, layer, CELL);
        assert_eq!(glyphs_at(app.world_mut(), layer, CELL), vec![upper, lower]);
        assert_eq!(top_glyph_at(app.world_mut(), layer, CELL), Some(upper));
        // Moving the lower glyph to another layer and back makes it the last child, so the top.
        let other = spawn_layer(&mut app);
        app.world_mut().entity_mut(lower).insert(ChildOf(other));
        app.world_mut().entity_mut(lower).insert(ChildOf(layer));
        assert_eq!(glyphs_at(app.world_mut(), layer, CELL), vec![lower, upper]);
    }

    #[test]
    fn a_sliding_glyph_sits_at_its_target_until_the_slide_ends() {
        let (mut app, layer) = glyph_app();
        app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs(2)))
            .add_systems(Update, advance_grid_slides);
        let glyph = spawn_glyph(&mut app, layer, IVec2::ZERO);
        app.update();
        app.world_mut().entity_mut(glyph).insert(GridSlide::to(
            IVec2::new(4, 0),
            0.1, // shorter than one frame: virtual time caps a frame at 0.25 seconds
            EaseFunction::Linear,
        ));
        assert_eq!(top_glyph_at(app.world_mut(), layer, IVec2::ZERO), None);
        assert_eq!(
            top_glyph_at(app.world_mut(), layer, IVec2::new(4, 0)),
            Some(glyph)
        );
        app.update();
        app.update();
        assert!(app.world().get::<GridSlide>(glyph).is_none());
        assert_eq!(top_glyph_at(app.world_mut(), layer, IVec2::ZERO), None);
        assert_eq!(
            top_glyph_at(app.world_mut(), layer, IVec2::new(4, 0)),
            Some(glyph)
        );
    }

    #[cfg(feature = "save_state")]
    #[test]
    fn a_savestate_load_keeps_the_glyphs_findable() {
        let mut app = App::new();
        app.add_plugins(SaveStatePlugin)
            .register_saved_component::<TerminalGrid>()
            .register_saved_component::<GridGlyph>()
            .register_saved_component::<GridCell>()
            .register_saved_component::<GridSlide>();
        let world = app.world_mut();
        let layer = world
            .spawn((Saved, TerminalGrid::new(8, 8, Cell::default())))
            .id();
        world.spawn((
            Saved,
            GridGlyph::new('a', Color::WHITE),
            GridCell::at(CELL),
            ChildOf(layer),
        ));
        world.spawn((
            Saved,
            GridGlyph::new('b', Color::WHITE),
            GridCell::at(IVec2::ZERO),
            GridSlide::to(IVec2::new(4, 0), 1.0, EaseFunction::Linear),
            ChildOf(layer),
        ));
        let text = save_to_string(world).expect("the world saves");
        load_from_string(world, &text).expect("the save loads");
        let loaded_layer = world
            .query_filtered::<Entity, With<TerminalGrid>>()
            .single(world)
            .expect("one layer is loaded");
        assert_eq!(glyphs_at(world, loaded_layer, CELL).len(), 1);
        assert_eq!(glyphs_at(world, loaded_layer, IVec2::ZERO).len(), 0);
        assert_eq!(glyphs_at(world, loaded_layer, IVec2::new(4, 0)).len(), 1);
    }

    #[derive(Component)]
    struct TestPiece(char);

    fn spawn_piece(app: &mut App, layer: Entity, character: char) -> Entity {
        let glyph = spawn_glyph(app, layer, CELL);
        app.world_mut()
            .entity_mut(glyph)
            .insert(TestPiece(character));
        glyph
    }

    fn typed_pieces_at(world: &mut World, layer: Entity) -> Vec<(Entity, char)> {
        let mut state = SystemState::<GlyphsOnCells<(Entity, &TestPiece)>>::new(world);
        let glyphs = state
            .get(world)
            .expect("the glyph index parameter is valid");
        glyphs
            .at(layer, CELL)
            .map(|(entity, piece)| (entity, piece.0))
            .collect()
    }

    fn top_piece_character(world: &mut World, layer: Entity) -> Option<char> {
        let mut state = SystemState::<GlyphsOnCells<&TestPiece>>::new(world);
        let glyphs = state
            .get(world)
            .expect("the glyph index parameter is valid");
        glyphs.top_at(layer, CELL).map(|piece| piece.0)
    }

    #[test]
    fn a_typed_lookup_skips_a_glyph_without_the_data_on_top() {
        let (mut app, layer) = glyph_app();
        let piece = spawn_piece(&mut app, layer, 'p');
        let decoration = spawn_glyph(&mut app, layer, CELL);
        assert_eq!(top_glyph_at(app.world_mut(), layer, CELL), Some(decoration));
        assert_eq!(top_piece_character(app.world_mut(), layer), Some('p'));
        assert_eq!(typed_pieces_at(app.world_mut(), layer), vec![(piece, 'p')]);
    }

    #[test]
    fn a_typed_lookup_lists_matching_glyphs_topmost_first() {
        let (mut app, layer) = glyph_app();
        let lower = spawn_piece(&mut app, layer, 'l');
        spawn_glyph(&mut app, layer, CELL);
        let upper = spawn_piece(&mut app, layer, 'u');
        assert_eq!(
            typed_pieces_at(app.world_mut(), layer),
            vec![(upper, 'u'), (lower, 'l')]
        );
        assert_eq!(top_piece_character(app.world_mut(), layer), Some('u'));
    }

    #[test]
    fn the_plain_form_still_lists_every_glyph() {
        let (mut app, layer) = glyph_app();
        let lower = spawn_piece(&mut app, layer, 'l');
        let upper = spawn_glyph(&mut app, layer, CELL);
        assert_eq!(glyphs_at(app.world_mut(), layer, CELL), vec![upper, lower]);
    }

    #[cfg(feature = "save_state")]
    #[test]
    fn a_savestate_round_trip_keeps_the_child_order_of_a_layer() {
        let mut app = App::new();
        app.add_plugins(SaveStatePlugin)
            .register_saved_component::<TerminalGrid>()
            .register_saved_component::<GridGlyph>()
            .register_saved_component::<GridCell>();
        let world = app.world_mut();
        let layer = world
            .spawn((Saved, TerminalGrid::new(8, 8, Cell::default())))
            .id();
        let spawn = |world: &mut World, character: char| {
            world
                .spawn((
                    Saved,
                    GridGlyph::new(character, Color::WHITE),
                    GridCell::at(CELL),
                    ChildOf(layer),
                ))
                .id()
        };
        let first = spawn(world, 'a');
        spawn(world, 'b');
        // Reorder: the first glyph leaves and comes back, so it is the last child and the top,
        // although the second glyph was created later.
        let other = world
            .spawn((Saved, TerminalGrid::new(8, 8, Cell::default())))
            .id();
        world.entity_mut(first).insert(ChildOf(other));
        world.entity_mut(first).insert(ChildOf(layer));
        let top_character = |world: &mut World, layer: Entity| {
            let top = top_glyph_at(world, layer, CELL).expect("a glyph is on the cell");
            world
                .get::<GridGlyph>(top)
                .expect("the top is a glyph")
                .character()
        };
        assert_eq!(top_character(world, layer), 'a');
        let text = save_to_string(world).expect("the world saves");
        load_from_string(world, &text).expect("the save loads");
        let mut layers = world.query::<(Entity, &Children)>();
        let loaded_layer = layers
            .iter(world)
            .find(|(_, children)| children.len() == 2)
            .map(|(entity, _)| entity)
            .expect("the layer with two glyphs is loaded");
        assert_eq!(top_character(world, loaded_layer), 'a');
    }

    #[derive(Resource, Default)]
    struct ClickedGlyph(Option<Entity>);

    #[test]
    fn a_click_observer_finds_a_glyph_spawned_earlier_in_the_same_update() {
        let (mut app, layer) = glyph_app();
        app.init_resource::<ClickedGlyph>()
            .add_observer(
                |click: On<CellClicked>,
                 glyphs: GlyphsOnCells,
                 mut clicked: ResMut<ClickedGlyph>| {
                    clicked.0 = glyphs.top_at(click.layer, click.cell);
                },
            )
            .add_systems(
                Update,
                (
                    move |mut commands: Commands| {
                        commands.spawn((
                            GridGlyph::new('a', Color::WHITE),
                            GridCell::at(CELL),
                            ChildOf(layer),
                        ));
                    },
                    move |mut commands: Commands| {
                        commands.trigger(CellClicked {
                            layer,
                            cell: CELL,
                            pointer: PointerId::Mouse,
                            button: PointerButton::Primary,
                        });
                    },
                )
                    .chain(),
            );
        app.update();
        let clicked = app.world().resource::<ClickedGlyph>().0;
        let glyph = clicked.expect("the click found the glyph spawned in the same frame");
        assert!(app.world().get::<GridGlyph>(glyph).is_some());
    }
}
