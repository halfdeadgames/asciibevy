//! Terminals: a grid you draw on that is also a [`GridStack`], so panels can sit on top of it.

use std::fmt;

use bevy::{
    ecs::{lifecycle::HookContext, world::DeferredWorld},
    prelude::*,
};

use super::{Cell, GridCanvas, GridFont, GridStack, StackCellFont, TerminalGrid};
use crate::save_support::SaveStateAppExt;

/// A grid you draw on that is also a [`GridStack`]: one entity with a base grid of its own and
/// [`Panel`](super::Panel) layers drawn above it.
///
/// When a `Terminal` is added, its entity also gets a [`GridStack`], a [`StackCellFont`] of the
/// terminal's font, a [`TerminalGrid`] of the given size (every cell [`Cell::default`]), and a
/// [`GridFont`] of the terminal's font. A size of more than
/// [`MAXIMUM_GRID_CELLS`](super::MAXIMUM_GRID_CELLS) cells is shrunk to fit, with a warning. The
/// [`GridFont`] component is the font that draws; the
/// font given to [`new`](Self::new) only makes the first components. A component that is already
/// on the entity stays as it is, so a caller may give its own [`GridFont`] or grid, and a
/// savestate that puts the saved components back is not overwritten.
///
/// Draw on the base grid through the entity itself, for example with a `GridWriter` query:
///
/// ```ignore
/// const SIZE: UVec2 = UVec2::new(80, 43);
///
/// #[derive(Component)]
/// struct Screen;
///
/// commands.spawn((
///     Screen,
///     Terminal::new(SIZE, GridFont::SAIKSISTT_8X16),
///     FitToWindow::new(SIZE).filling(&[]),
///     Saved,
///     children![
///         (Panel::new(CellRectangle::new(0, 0, 40, 40)), PickEmptyCells),
///         (Panel::new(CellRectangle::new(40, 0, 40, 40)), PickEmptyCells),
///     ],
/// ));
///
/// fn draw(mut screen: Single<GridWriter, With<Screen>>) {
///     let area = screen.area();
///     screen.write_row(area, 0, "Files", TextPaint::default());
/// }
/// ```
///
/// The panel children are layers above the base grid, in child order. Their rectangles count in
/// the terminal's cells (the cell size of its font), and they are sized, placed, and clipped as in
/// any [`GridStack`]. Pointer events such as `CellClicked` arrive on the base grid and on each
/// panel, each in its own cells. A [`FitToWindow`](super::FitToWindow) on the terminal scales it,
/// and with `filling` it grows the base grid too (the panels keep their rectangles until you move
/// them). The `Saved` marker on a terminal keeps it and its panels.
///
/// Always lay out from the grid's `area()`, never from the size you spawned the terminal with: the
/// size given to [`new`](Self::new) only makes the first grid, and a terminal never reports it,
/// because a fit or a resize changes the grid later. A [`FitToWindow`](super::FitToWindow) raises
/// the grid to at least its minimum size, and with `filling` to every whole cell of the window.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component)]
#[require(GridStack)]
#[component(on_add = add_terminal_parts)]
pub struct Terminal {
    columns: u32,
    rows: u32,
    font: GridFont,
}

impl Terminal {
    /// A terminal of `size` cells (columns in x, rows in y) of `font`. The font is also the unit
    /// of its panels.
    #[must_use]
    pub const fn new(size: UVec2, font: GridFont) -> Self {
        Self {
            columns: size.x,
            rows: size.y,
            font,
        }
    }

    /// The components the terminal brings to its entity.
    fn parts(&self) -> (StackCellFont, GridFont, TerminalGrid) {
        (
            StackCellFont::new(self.font.clone()),
            self.font.clone(),
            TerminalGrid::from(GridCanvas::new(self.columns, self.rows, Cell::default())),
        )
    }
}

/// The terminal was removed before the commands that finish setting it up ran.
#[derive(Debug)]
struct TerminalRemoved(Entity);

impl fmt::Display for TerminalRemoved {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "the Terminal on {} was removed before its grid was added",
            self.0
        )
    }
}

impl std::error::Error for TerminalRemoved {}

/// Hook of [`Terminal`]: a hook cannot insert next to its own component, so the work is queued.
/// A terminal that is gone before the command runs only logs a warning.
fn add_terminal_parts(mut world: DeferredWorld, context: HookContext) {
    world
        .commands()
        .entity(context.entity)
        .queue_handled(insert_terminal_parts, bevy::ecs::error::warn);
}

/// Adds what the terminal brings, leaving components that are already there alone.
fn insert_terminal_parts(mut entity: EntityWorldMut) -> Result {
    let parts = entity
        .get::<Terminal>()
        .ok_or(TerminalRemoved(entity.id()))?
        .parts();
    entity.insert_if_new(parts);
    Ok(())
}

/// Saves [`Terminal`] with savestates.
pub(super) fn add_terminal_support(app: &mut App) {
    app.register_saved_component::<Terminal>();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::{
        CellRectangle, GlyphFonts, GridCellSize, LAYER_DEPTH_STEP, Panel,
        cell_layout::add_cell_layout_systems, panel::add_panel_systems, stack::add_stack_systems,
    };

    const WIDE: GridFont = GridFont::SAIKSISTT_16X16;
    const HALF: GridFont = GridFont::SAIKSISTT_8X16;

    fn terminal_app() -> App {
        let mut app = App::new();
        app.init_resource::<GlyphFonts>();
        add_stack_systems(&mut app);
        add_cell_layout_systems(&mut app);
        add_panel_systems(&mut app);
        let mut fonts = app.world_mut().resource_mut::<GlyphFonts>();
        fonts.insert_for_test(WIDE, UVec2::new(16, 16));
        fonts.insert_for_test(HALF, UVec2::new(8, 16));
        app
    }

    fn grid_size(app: &App, entity: Entity) -> Option<UVec2> {
        app.world()
            .get::<TerminalGrid>(entity)
            .map(|grid| UVec2::new(grid.width(), grid.height()))
    }

    fn depth_of(app: &App, entity: Entity) -> Option<f32> {
        app.world()
            .get::<Transform>(entity)
            .map(|transform| transform.translation.z)
    }

    #[test]
    fn a_terminal_makes_a_grid_of_its_size_and_its_fonts() {
        let terminal = Terminal::new(UVec2::new(7, 3), HALF);
        let (stack_font, font, grid) = terminal.parts();
        assert_eq!(stack_font.font(), &HALF);
        assert_eq!(font, HALF);
        assert_eq!((grid.width(), grid.height()), (7, 3));
        assert_eq!(grid.get(IVec2::new(6, 2)), Some(&Cell::default()));
    }

    #[test]
    fn adding_a_terminal_adds_a_stack_a_stack_font_a_grid_and_a_font() {
        let mut app = terminal_app();
        let entity = app
            .world_mut()
            .spawn(Terminal::new(UVec2::new(10, 4), HALF))
            .id();
        let world = app.world();
        assert!(world.get::<GridStack>(entity).is_some());
        assert_eq!(
            world.get::<StackCellFont>(entity),
            Some(&StackCellFont::new(HALF))
        );
        assert_eq!(world.get::<GridFont>(entity), Some(&HALF));
        assert_eq!(grid_size(&app, entity), Some(UVec2::new(10, 4)));
        let cell_size = world
            .get::<GridCellSize>(entity)
            .and_then(GridCellSize::get);
        assert_eq!(cell_size, Some(UVec2::new(8, 16)));
    }

    #[test]
    fn components_already_on_the_entity_are_not_overwritten() {
        let mut app = terminal_app();
        let own_grid = TerminalGrid::from(GridCanvas::new(2, 2, Cell::default()));
        let entity = app
            .world_mut()
            .spawn((Terminal::new(UVec2::new(10, 4), HALF), WIDE, own_grid))
            .id();
        assert_eq!(app.world().get::<GridFont>(entity), Some(&WIDE));
        assert_eq!(grid_size(&app, entity), Some(UVec2::new(2, 2)));
        assert_eq!(
            app.world().get::<StackCellFont>(entity),
            Some(&StackCellFont::new(HALF))
        );
    }

    #[test]
    fn the_base_grid_sits_below_both_panels_and_the_panels_size_from_the_terminal_font() {
        let mut app = terminal_app();
        let terminal = app
            .world_mut()
            .spawn((
                Terminal::new(UVec2::new(20, 6), HALF),
                children![
                    Panel::new(CellRectangle::new(0, 0, 8, 6)),
                    Panel::new(CellRectangle::new(8, 0, 12, 6)),
                ],
            ))
            .id();
        app.update();
        let panels: Vec<Entity> = app
            .world()
            .get::<Children>(terminal)
            .map_or_else(Vec::new, |children| children.iter().collect());
        assert_eq!(panels.len(), 2);
        assert_eq!(depth_of(&app, terminal), Some(0.0));
        assert_eq!(depth_of(&app, panels[0]), Some(LAYER_DEPTH_STEP));
        assert_eq!(depth_of(&app, panels[1]), Some(2.0 * LAYER_DEPTH_STEP));
        assert_eq!(grid_size(&app, panels[0]), Some(UVec2::new(8, 6)));
        assert_eq!(grid_size(&app, panels[1]), Some(UVec2::new(12, 6)));
        assert_eq!(app.world().get::<GridFont>(panels[0]), Some(&HALF));
        assert_eq!(grid_size(&app, terminal), Some(UVec2::new(20, 6)));
    }
}
