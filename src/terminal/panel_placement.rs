//! Panel placement: a [`Panel`] whose rectangle comes from the stack or from another panel, so a
//! layout needs no system of its own.
//!
//! [`PanelPlacement`] names where a rectangle starts (the whole stack, the inside of another
//! panel, or beside another panel) and then cuts it down with steps such as "skip the top 2 rows"
//! or "the left half". The library writes the result into the layer's [`Panel`] every frame in
//! [`PanelSystems::Placement`], so panels follow a stack that grows or shrinks.

use bevy::{
    ecs::{
        entity::{EntityHashMap, EntityHashSet, EntityMapper, MapEntities},
        reflect::ReflectComponent,
        system::SystemParam,
    },
    prelude::*,
};

use super::{
    CellRectangle, DropShadowLayer, GridCellSize, GridStack, Panel, PanelSystems, StackCellUnits,
    TerminalGrid,
    stack::cells_for_pixel_size,
    window_fit::{FitState, fit_stacks_to_window},
};
use crate::save_support::SaveStateAppExt;

/// Which edge of the source panel a [`PanelPlacement::right_of`] style placement sits against.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq)]
enum PlacementSide {
    Right,
    Left,
    Below,
    Above,
}

/// Where the rectangle of a placement starts, before its steps cut it down.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq)]
enum PlacementSource {
    /// The whole stack, from its top-left cell.
    Stack,
    /// The content area of another panel (its rectangle, inset by its frame).
    Inside(Entity),
    /// A rectangle of `size` cells against one edge of another panel, with the top or left edges
    /// aligned.
    Beside {
        panel: Entity,
        side: PlacementSide,
        size: UVec2,
    },
}

impl PlacementSource {
    /// The panel this source reads, if it reads one.
    const fn panel(self) -> Option<Entity> {
        match self {
            Self::Stack => None,
            Self::Inside(panel) | Self::Beside { panel, .. } => Some(panel),
        }
    }
}

impl MapEntities for PlacementSource {
    fn map_entities<E: EntityMapper>(&mut self, entity_mapper: &mut E) {
        match self {
            Self::Stack => {}
            Self::Inside(panel) | Self::Beside { panel, .. } => {
                *panel = entity_mapper.get_mapped(*panel);
            }
        }
    }
}

/// One cut of a placement's rectangle. Every step saturates: asking for more rows or columns than
/// there are gives what there is.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq)]
enum PlacementStep {
    SkipTopRows(u32),
    SkipBottomRows(u32),
    SkipLeftColumns(u32),
    SkipRightColumns(u32),
    TopRows(u32),
    BottomRows(u32),
    LeftColumns(u32),
    RightColumns(u32),
    LeftPart { numerator: u32, denominator: u32 },
    RightPart { numerator: u32, denominator: u32 },
    Inset(u32),
}

/// Gives a [`Panel`] its rectangle from the stack or from another panel, so the layout needs no
/// system. Put it on a layer of a [`GridStack`] or a [`Terminal`](super::Terminal); it requires
/// the [`Panel`], and the library keeps that panel's rectangle current every frame (in
/// [`PanelSystems::Placement`], before the panel is sized and placed). The panel's frame and paint
/// stay yours.
///
/// A placement starts from a source rectangle and then applies steps in the order you write them
/// (each step method returns the placement, so they chain; none is a `with_` setter, and the order
/// matters: `top_rows(5).skip_top_rows(2)` is not `skip_top_rows(2).top_rows(5)`):
///
/// - [`in_stack`](Self::in_stack): the whole stack, in stack cells. For a `Terminal` that is its
///   base grid; for a stack with a [`FitToWindow`](super::FitToWindow) it is the fitted size, and
///   otherwise the size of the bottom layer that is not a panel.
/// - [`inside`](Self::inside): the content area of another panel, so it sits inside that panel's
///   frame.
/// - [`right_of`](Self::right_of), [`left_of`](Self::left_of), [`below`](Self::below), and
///   [`above`](Self::above): a rectangle of a given size against one edge of another panel, with
///   the top edges (beside) or the left edges (above and below) aligned.
///
/// The steps are [`skip_top_rows`](Self::skip_top_rows), [`skip_bottom_rows`](Self::skip_bottom_rows),
/// [`top_rows`](Self::top_rows), [`bottom_rows`](Self::bottom_rows),
/// [`skip_left_columns`](Self::skip_left_columns),
/// [`skip_right_columns`](Self::skip_right_columns),
/// [`left_columns`](Self::left_columns), [`right_columns`](Self::right_columns),
/// [`left_part`](Self::left_part), [`right_part`](Self::right_part), and [`inset`](Self::inset).
/// A step that asks for more than there is gives what there is, and a zero denominator in a part
/// gives an empty rectangle; nothing panics.
///
/// ```ignore
/// // A dialogue box over the bottom rows of the terminal, and its choices inside it:
/// let dialogue = terminal
///     .push_layer((
///         DIALOGUE_PANEL,
///         PanelPlacement::in_stack()
///             .skip_top_rows(HEADER_ROWS)
///             .skip_bottom_rows(HINT_ROWS)
///             .bottom_rows(DIALOGUE_ROWS)
///             .inset(1),
///     ));
/// terminal.push_layer((PanelPlacement::inside(dialogue).bottom_rows(CHOICE_ROWS), ChoicesPanel));
///
/// // A side panel right of a board:
/// stack.push_layer((PanelPlacement::right_of(board, UVec2::new(10, 8)), CapturedPanel));
/// ```
///
/// Placements that depend on other placements resolve in dependency order within one frame. A
/// loop (two panels placed relative to each other) logs one warning per panel and leaves those
/// panels as they are, as does a source that is not a panel. A stack whose size is not known yet
/// (its font is loading, or its [`FitToWindow`](super::FitToWindow) has not fitted) leaves its
/// panels as they are until it is. A placement on a layer that is not a layer of a stack warns
/// once.
///
/// Placements resolve in `PostUpdate`, in two passes around the window fit (see
/// [`PanelSystems::Placement`]), so a stack that the fit just resized moves its panels in the same
/// frame, and a placement you insert or change in `Update` (or any earlier schedule) is applied in
/// that frame too. Read the placed rectangle with [`Panel::rectangle`] from `PostUpdate` after
/// [`PanelSystems::Placement`], or in the next `Update`.
///
/// Change a placement by inserting a new one. [`source_panel`](Self::source_panel) tells which
/// panel it reads, so code can widen a pane without keeping its own copy of the layout:
///
/// ```ignore
/// fn widen(mut commands: Commands, placements: Query<(Entity, &PanelPlacement), With<RightPane>>) {
///     for (pane, placement) in &placements {
///         if let Some(left) = placement.source_panel() {
///             commands.entity(pane).insert(PanelPlacement::right_of(left, UVec2::new(60, 30)));
///         }
///     }
/// }
/// ```
///
/// Do not also change the panel's rectangle yourself: the placement writes it every frame. The
/// placement is saved with savestates, and the panel it follows is mapped when a save is loaded.
#[derive(Component, Reflect, Clone, Debug, PartialEq, Eq)]
#[reflect(Component)]
#[require(Panel)]
pub struct PanelPlacement {
    #[entities]
    source: PlacementSource,
    steps: Vec<PlacementStep>,
}

impl PanelPlacement {
    const fn from_source(source: PlacementSource) -> Self {
        Self {
            source,
            steps: Vec::new(),
        }
    }

    fn then(mut self, step: PlacementStep) -> Self {
        self.steps.push(step);
        self
    }

    /// Starts from the whole stack: its top-left cell and its size in stack cells.
    #[must_use]
    pub const fn in_stack() -> Self {
        Self::from_source(PlacementSource::Stack)
    }

    /// Starts from the content area of `panel`: its rectangle, one cell in from every edge when it
    /// has a frame.
    #[must_use]
    pub const fn inside(panel: Entity) -> Self {
        Self::from_source(PlacementSource::Inside(panel))
    }

    /// Starts from a rectangle of `size` cells right of `panel`, with its top edge aligned to the
    /// panel's top edge.
    #[must_use]
    pub const fn right_of(panel: Entity, size: UVec2) -> Self {
        Self::beside(panel, PlacementSide::Right, size)
    }

    /// Starts from a rectangle of `size` cells left of `panel`, with its top edge aligned to the
    /// panel's top edge.
    #[must_use]
    pub const fn left_of(panel: Entity, size: UVec2) -> Self {
        Self::beside(panel, PlacementSide::Left, size)
    }

    /// Starts from a rectangle of `size` cells below `panel`, with its left edge aligned to the
    /// panel's left edge.
    #[must_use]
    pub const fn below(panel: Entity, size: UVec2) -> Self {
        Self::beside(panel, PlacementSide::Below, size)
    }

    /// Starts from a rectangle of `size` cells above `panel`, with its left edge aligned to the
    /// panel's left edge.
    #[must_use]
    pub const fn above(panel: Entity, size: UVec2) -> Self {
        Self::beside(panel, PlacementSide::Above, size)
    }

    const fn beside(panel: Entity, side: PlacementSide, size: UVec2) -> Self {
        Self::from_source(PlacementSource::Beside { panel, side, size })
    }

    /// Then drops the top `rows` rows.
    #[must_use]
    pub fn skip_top_rows(self, rows: u32) -> Self {
        self.then(PlacementStep::SkipTopRows(rows))
    }

    /// Then drops the bottom `rows` rows.
    #[must_use]
    pub fn skip_bottom_rows(self, rows: u32) -> Self {
        self.then(PlacementStep::SkipBottomRows(rows))
    }

    /// Then drops the left `columns` columns.
    #[must_use]
    pub fn skip_left_columns(self, columns: u32) -> Self {
        self.then(PlacementStep::SkipLeftColumns(columns))
    }

    /// Then drops the right `columns` columns.
    #[must_use]
    pub fn skip_right_columns(self, columns: u32) -> Self {
        self.then(PlacementStep::SkipRightColumns(columns))
    }

    /// Then keeps only the top `rows` rows.
    #[must_use]
    pub fn top_rows(self, rows: u32) -> Self {
        self.then(PlacementStep::TopRows(rows))
    }

    /// Then keeps only the bottom `rows` rows.
    #[must_use]
    pub fn bottom_rows(self, rows: u32) -> Self {
        self.then(PlacementStep::BottomRows(rows))
    }

    /// Then keeps only the left `columns` columns.
    #[must_use]
    pub fn left_columns(self, columns: u32) -> Self {
        self.then(PlacementStep::LeftColumns(columns))
    }

    /// Then keeps only the right `columns` columns.
    #[must_use]
    pub fn right_columns(self, columns: u32) -> Self {
        self.then(PlacementStep::RightColumns(columns))
    }

    /// Then keeps the left `numerator` of `denominator` parts of the width, rounded down: the
    /// left half is `left_part(1, 2)`. A zero `denominator` gives an empty rectangle.
    #[must_use]
    pub fn left_part(self, numerator: u32, denominator: u32) -> Self {
        self.then(PlacementStep::LeftPart {
            numerator,
            denominator,
        })
    }

    /// Then keeps the right `numerator` of `denominator` parts of the width: whatever is left of
    /// the width after `left_part(denominator - numerator, denominator)`. So `left_part(1, 2)` and
    /// `right_part(1, 2)` side by side cover an odd width exactly, the right one taking the extra
    /// column. A zero `denominator` gives an empty rectangle.
    #[must_use]
    pub fn right_part(self, numerator: u32, denominator: u32) -> Self {
        self.then(PlacementStep::RightPart {
            numerator,
            denominator,
        })
    }

    /// Then shrinks the rectangle by `cells` on every side.
    #[must_use]
    pub fn inset(self, cells: u32) -> Self {
        self.then(PlacementStep::Inset(cells))
    }

    /// The panel this placement reads: the one it is inside of or beside. `None` for
    /// [`in_stack`](Self::in_stack), which reads the stack.
    #[must_use]
    pub const fn source_panel(&self) -> Option<Entity> {
        self.source.panel()
    }

    /// Whether this placement reads the stack or the inside of a panel, rather than being a fixed
    /// distance from a panel. `FitToWindow::around_panels` leaves such panels out.
    pub(super) const fn is_stack_relative(&self) -> bool {
        matches!(
            self.source,
            PlacementSource::Stack | PlacementSource::Inside(_)
        )
    }
}

fn clamp_to_i32(value: i64) -> i32 {
    i32::try_from(value).unwrap_or(if value < 0 { i32::MIN } else { i32::MAX })
}

/// The rectangle of `size` cells against `side` of `source`.
fn beside_rectangle(source: CellRectangle, side: PlacementSide, size: UVec2) -> CellRectangle {
    let (x, y) = match side {
        PlacementSide::Right => (
            i64::from(source.x) + i64::from(source.width),
            i64::from(source.y),
        ),
        PlacementSide::Left => (i64::from(source.x) - i64::from(size.x), i64::from(source.y)),
        PlacementSide::Below => (
            i64::from(source.x),
            i64::from(source.y) + i64::from(source.height),
        ),
        PlacementSide::Above => (i64::from(source.x), i64::from(source.y) - i64::from(size.y)),
    };
    CellRectangle::new(clamp_to_i32(x), clamp_to_i32(y), size.x, size.y)
}

/// `numerator` of `denominator` parts of `whole`, rounded down. A numerator past the denominator
/// counts as the whole, and a zero denominator as nothing.
fn part_of(whole: u32, numerator: u32, denominator: u32) -> u32 {
    let share =
        u64::from(whole) * u64::from(numerator.min(denominator)) / u64::from(denominator.max(1));
    u32::try_from(share).unwrap_or(whole)
}

fn apply_step(rectangle: CellRectangle, step: PlacementStep) -> CellRectangle {
    match step {
        PlacementStep::SkipTopRows(rows) => rectangle.split_rows(rows).1,
        PlacementStep::SkipBottomRows(rows) => {
            rectangle
                .split_rows(rectangle.height.saturating_sub(rows))
                .0
        }
        PlacementStep::SkipLeftColumns(columns) => rectangle.split_columns(columns).1,
        PlacementStep::SkipRightColumns(columns) => {
            rectangle
                .split_columns(rectangle.width.saturating_sub(columns))
                .0
        }
        PlacementStep::TopRows(rows) => rectangle.split_rows(rows).0,
        PlacementStep::BottomRows(rows) => {
            rectangle
                .split_rows(rectangle.height.saturating_sub(rows))
                .1
        }
        PlacementStep::LeftColumns(columns) => rectangle.split_columns(columns).0,
        PlacementStep::RightColumns(columns) => {
            rectangle
                .split_columns(rectangle.width.saturating_sub(columns))
                .1
        }
        PlacementStep::LeftPart { denominator: 0, .. }
        | PlacementStep::RightPart { denominator: 0, .. } => {
            CellRectangle::new(rectangle.x, rectangle.y, 0, 0)
        }
        PlacementStep::LeftPart {
            numerator,
            denominator,
        } => {
            rectangle
                .split_columns(part_of(rectangle.width, numerator, denominator))
                .0
        }
        PlacementStep::RightPart {
            numerator,
            denominator,
        } => {
            let left_parts = denominator - numerator.min(denominator);
            rectangle
                .split_columns(part_of(rectangle.width, left_parts, denominator))
                .1
        }
        PlacementStep::Inset(cells) => rectangle.inset(cells),
    }
}

fn apply_steps(rectangle: CellRectangle, steps: &[PlacementStep]) -> CellRectangle {
    steps
        .iter()
        .fold(rectangle, |current, step| apply_step(current, *step))
}

/// How many placed panels sit between `entity` and a panel that is not itself placed by a panel,
/// or `None` when the chain loops. `sources` maps each placed panel to the panel it reads.
fn dependency_depth(entity: Entity, sources: &EntityHashMap<Entity>) -> Option<usize> {
    let mut depth = 0;
    let mut current = entity;
    while let Some(&next) = sources.get(&current) {
        depth += 1;
        if depth > sources.len() {
            return None;
        }
        current = next;
    }
    Some(depth)
}

/// Why a placement could not be resolved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PlacementProblem {
    /// The layer is not a child of a stack.
    NotInStack,
    /// The panel the placement reads does not exist or has no `Panel`.
    MissingSource,
    /// The layer has no `Panel` to write.
    NoPanel,
    /// The chain of panels the placement reads leads back to it.
    Loop,
    /// The panel it is placed against could not be placed itself.
    SourceFailed,
}

impl std::fmt::Display for PlacementProblem {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match self {
            Self::NotInStack => "it is not a layer of a GridStack or Terminal",
            Self::MissingSource => "the panel it is placed against does not exist or has no Panel",
            Self::NoPanel => "it has no Panel to write",
            Self::Loop => "the panels it is placed against lead back to it",
            Self::SourceFailed => "the panel it is placed against could not be placed",
        };
        formatter.write_str(text)
    }
}

/// What the size lookup reads on a stack: its own grid, that grid's cell size, its fit, and layers.
type StackAreaData = (
    Option<&'static TerminalGrid>,
    Option<&'static GridCellSize>,
    Option<&'static FitState>,
    Option<&'static Children>,
);

/// Finds the size of a stack in stack cells.
#[derive(SystemParam)]
pub(super) struct StackAreas<'w, 's> {
    units: StackCellUnits<'w, 's>,
    stacks: Query<'w, 's, StackAreaData, With<GridStack>>,
    /// Plain grid layers only: a panel's own grid is sized from its rectangle, and a drop shadow
    /// layer's from the stack's size, so reading either for the stack's size would feed back into
    /// itself.
    layers: Query<'w, 's, (&'static TerminalGrid, &'static GridCellSize), PlainLayerFilter>,
}

/// Layers that are neither a panel nor a drop shadow layer.
type PlainLayerFilter = (Without<Panel>, Without<DropShadowLayer>);

impl StackAreas<'_, '_> {
    /// The size of `stack` in stack cells: a terminal's base grid, else the size its
    /// `FitToWindow` fitted, else the first layer that is not a panel or a drop shadow layer.
    /// `Ok(None)` while that is not known yet, including a stack whose only layers are panels.
    pub(super) fn area_of(&self, stack: Option<Entity>) -> Result<Option<UVec2>, PlacementProblem> {
        let stack = stack.ok_or(PlacementProblem::NotInStack)?;
        let (own_grid, own_size, fit, children) = self
            .stacks
            .get(stack)
            .map_err(|_| PlacementProblem::NotInStack)?;
        let Some(unit) = self.units.stack_unit(stack) else {
            return Ok(None);
        };
        if let Some(grid) = own_grid {
            return Ok(own_size
                .and_then(GridCellSize::get)
                .map(|cell_size| cells_in_unit(unit, cell_size, grid)));
        }
        if let Some(fit) = fit {
            return Ok(fit.fitted_cells());
        }
        let bottom =
            children.and_then(|layers| layers.iter().find_map(|layer| self.layers.get(layer).ok()));
        Ok(bottom.and_then(|(grid, size)| {
            size.get()
                .map(|cell_size| cells_in_unit(unit, cell_size, grid))
        }))
    }
}

/// The whole cells of `unit` pixels that `grid`, with cells of `cell_size` pixels, covers.
fn cells_in_unit(unit: UVec2, cell_size: UVec2, grid: &TerminalGrid) -> UVec2 {
    let pixels = UVec2::new(
        grid.width().saturating_mul(cell_size.x),
        grid.height().saturating_mul(cell_size.y),
    );
    cells_for_pixel_size(unit, pixels)
}

/// The rectangle a placement gives its panel, or `Ok(None)` while the stack's size is unknown.
fn placed_rectangle(
    placement: &PanelPlacement,
    stack: Option<Entity>,
    areas: &StackAreas,
    panels: &Query<&mut Panel>,
) -> Result<Option<CellRectangle>, PlacementProblem> {
    let source_panel = |panel: Entity| {
        panels
            .get(panel)
            .map_err(|_| PlacementProblem::MissingSource)
    };
    let source = match placement.source {
        PlacementSource::Stack => match areas.area_of(stack)? {
            Some(area) => CellRectangle::new(0, 0, area.x, area.y),
            None => return Ok(None),
        },
        PlacementSource::Inside(panel) => {
            let panel = source_panel(panel)?;
            panel.content_area(panel.rectangle())
        }
        PlacementSource::Beside { panel, side, size } => {
            beside_rectangle(source_panel(panel)?.rectangle(), side, size)
        }
    };
    Ok(Some(apply_steps(source, &placement.steps)))
}

/// Warns once for each panel that has a problem, and again only after the problem went away.
fn report(
    entity: Entity,
    problem: PlacementProblem,
    warned: &mut EntityHashSet,
    current: &mut EntityHashSet,
) {
    current.insert(entity);
    if warned.insert(entity) {
        warn!(
            "PanelPlacement on {entity} cannot be resolved: {problem}; its panel is left as it is"
        );
    }
}

/// Writes the rectangle of every panel that has a [`PanelPlacement`], the panels that others read
/// first. A panel whose source was left alone this pass (it failed, or its stack's size is not
/// known yet) is left alone too: it never reads that source's stale rectangle.
///
/// It runs twice a frame: with `AFTER_FIT` false before the window fit, so
/// `FitToWindow::around_panels` measures current panels, and with it true after the fit's commands
/// are applied, so panels in a resized stack follow it in the same frame. Both passes write only
/// what changed. Only the first pass warns, so each problem is logged once.
fn resolve_panel_placements<const AFTER_FIT: bool>(
    placements: Query<(Entity, &PanelPlacement, Option<&ChildOf>)>,
    mut panels: Query<&mut Panel>,
    areas: StackAreas,
    mut warned: Local<EntityHashSet>,
) {
    let mut current = EntityHashSet::default();
    // Left alone with a problem, and left alone while a stack's size is still unknown.
    let mut failed = EntityHashSet::default();
    let mut waiting = EntityHashSet::default();
    let sources: EntityHashMap<Entity> = placements
        .iter()
        .filter_map(|(entity, placement, _)| placement.source.panel().map(|panel| (entity, panel)))
        .collect();
    let mut ordered = Vec::new();
    for (entity, placement, parent) in &placements {
        match dependency_depth(entity, &sources) {
            Some(depth) => ordered.push((depth, entity, placement, parent.map(ChildOf::parent))),
            None => {
                failed.insert(entity);
                if !AFTER_FIT {
                    report(entity, PlacementProblem::Loop, &mut warned, &mut current);
                }
            }
        }
    }
    ordered.sort_by_key(|(depth, ..)| *depth);
    for (_, entity, placement, stack) in ordered {
        let source = placement.source.panel();
        let outcome = if source.is_some_and(|panel| failed.contains(&panel)) {
            Err(PlacementProblem::SourceFailed)
        } else if source.is_some_and(|panel| waiting.contains(&panel)) {
            Ok(None)
        } else {
            placed_rectangle(placement, stack, &areas, &panels)
        };
        let problem = match outcome {
            Ok(Some(rectangle)) => match panels.get_mut(entity) {
                Ok(mut panel) => {
                    if panel.rectangle() != rectangle {
                        panel.set_rectangle(rectangle);
                    }
                    None
                }
                Err(_) => Some(PlacementProblem::NoPanel),
            },
            // The stack's size is not known yet; the panel is placed when it is.
            Ok(None) => {
                waiting.insert(entity);
                None
            }
            Err(problem) => Some(problem),
        };
        if let Some(problem) = problem {
            failed.insert(entity);
            if !AFTER_FIT {
                report(entity, problem, &mut warned, &mut current);
            }
        }
    }
    if !AFTER_FIT {
        warned.retain(|entity| current.contains(entity));
    }
}

/// Saves [`PanelPlacement`] with savestates and registers the two passes that resolve placements.
/// Both run in [`PanelSystems::Placement`]: the first before the window fit, so a panel placed
/// beside another is in place when `FitToWindow::around_panels` measures the panels, and the
/// second after the fit, so panels follow a stack that the fit just resized in the same frame.
pub(super) fn add_panel_placement_systems(app: &mut App) {
    app.register_saved_component::<PanelPlacement>()
        .add_systems(
            PostUpdate,
            (
                resolve_panel_placements::<false>.before(fit_stacks_to_window),
                resolve_panel_placements::<true>.after(fit_stacks_to_window),
            )
                .in_set(PanelSystems::Placement),
        );
}

#[cfg(test)]
mod tests {
    use std::any::TypeId;

    use bevy::reflect::{FromReflect, PartialReflect};

    use super::*;
    use crate::terminal::{
        Cell, GlyphFonts, GridCanvas, GridFont, LineStyle, StackCellFont, Terminal,
        cell_layout::add_cell_layout_systems, panel::add_panel_systems, stack::add_stack_systems,
    };

    const WIDE: GridFont = GridFont::SAIKSISTT_16X16;
    const AREA: CellRectangle = CellRectangle::new(2, 3, 20, 10);

    fn step(rectangle: CellRectangle, step: PlacementStep) -> CellRectangle {
        apply_step(rectangle, step)
    }

    #[test]
    fn row_steps_keep_or_drop_rows_and_saturate() {
        assert_eq!(
            step(AREA, PlacementStep::SkipTopRows(2)),
            CellRectangle::new(2, 5, 20, 8)
        );
        assert_eq!(
            step(AREA, PlacementStep::SkipBottomRows(3)),
            CellRectangle::new(2, 3, 20, 7)
        );
        assert_eq!(
            step(AREA, PlacementStep::TopRows(4)),
            CellRectangle::new(2, 3, 20, 4)
        );
        assert_eq!(
            step(AREA, PlacementStep::BottomRows(4)),
            CellRectangle::new(2, 9, 20, 4)
        );
        assert_eq!(step(AREA, PlacementStep::SkipTopRows(99)).height, 0);
        assert_eq!(step(AREA, PlacementStep::SkipBottomRows(99)).height, 0);
        assert_eq!(step(AREA, PlacementStep::TopRows(99)), AREA);
        assert_eq!(step(AREA, PlacementStep::BottomRows(99)), AREA);
    }

    #[test]
    fn column_steps_keep_columns_from_either_side_and_saturate() {
        assert_eq!(
            step(AREA, PlacementStep::LeftColumns(5)),
            CellRectangle::new(2, 3, 5, 10)
        );
        assert_eq!(
            step(AREA, PlacementStep::RightColumns(5)),
            CellRectangle::new(17, 3, 5, 10)
        );
        assert_eq!(
            step(AREA, PlacementStep::SkipLeftColumns(8)),
            CellRectangle::new(10, 3, 12, 10)
        );
        assert_eq!(
            step(AREA, PlacementStep::SkipRightColumns(8)),
            CellRectangle::new(2, 3, 12, 10)
        );
        assert_eq!(step(AREA, PlacementStep::SkipLeftColumns(99)).width, 0);
        assert_eq!(step(AREA, PlacementStep::SkipRightColumns(99)).width, 0);
        assert_eq!(step(AREA, PlacementStep::LeftColumns(99)), AREA);
        assert_eq!(step(AREA, PlacementStep::RightColumns(99)), AREA);
    }

    #[test]
    fn the_two_halves_of_an_odd_width_tile_it() {
        let odd = CellRectangle::new(0, 0, 79, 4);
        let left = step(
            odd,
            PlacementStep::LeftPart {
                numerator: 1,
                denominator: 2,
            },
        );
        let right = step(
            odd,
            PlacementStep::RightPart {
                numerator: 1,
                denominator: 2,
            },
        );
        assert_eq!(left, CellRectangle::new(0, 0, 39, 4));
        assert_eq!(right, CellRectangle::new(39, 0, 40, 4));
        assert_eq!(
            step(
                odd,
                PlacementStep::LeftPart {
                    numerator: 2,
                    denominator: 3
                }
            )
            .width,
            52
        );
        assert_eq!(
            step(
                odd,
                PlacementStep::LeftPart {
                    numerator: 9,
                    denominator: 3
                }
            ),
            odd
        );
    }

    #[test]
    fn a_zero_denominator_gives_an_empty_rectangle() {
        for part in [
            PlacementStep::LeftPart {
                numerator: 1,
                denominator: 0,
            },
            PlacementStep::RightPart {
                numerator: 1,
                denominator: 0,
            },
        ] {
            assert_eq!(step(AREA, part), CellRectangle::new(2, 3, 0, 0));
        }
    }

    #[test]
    fn an_inset_shrinks_every_side() {
        assert_eq!(
            step(AREA, PlacementStep::Inset(1)),
            CellRectangle::new(3, 4, 18, 8)
        );
        assert_eq!(step(AREA, PlacementStep::Inset(99)).size(), UVec2::ZERO);
    }

    #[test]
    fn steps_apply_in_the_order_written() {
        let placement = PanelPlacement::in_stack()
            .skip_top_rows(2)
            .skip_bottom_rows(1)
            .bottom_rows(14)
            .inset(1);
        let area = CellRectangle::new(0, 0, 80, 45);
        assert_eq!(
            apply_steps(area, &placement.steps),
            CellRectangle::new(1, 31, 78, 12)
        );
        let swapped = apply_steps(
            area,
            &[PlacementStep::TopRows(5), PlacementStep::SkipTopRows(2)],
        );
        assert_eq!(swapped, CellRectangle::new(0, 2, 80, 3));
    }

    #[test]
    fn each_side_puts_the_rectangle_against_one_edge_of_the_source() {
        let source = CellRectangle::new(4, 2, 8, 6);
        let size = UVec2::new(10, 3);
        assert_eq!(
            beside_rectangle(source, PlacementSide::Right, size),
            CellRectangle::new(12, 2, 10, 3)
        );
        assert_eq!(
            beside_rectangle(source, PlacementSide::Left, size),
            CellRectangle::new(-6, 2, 10, 3)
        );
        assert_eq!(
            beside_rectangle(source, PlacementSide::Below, size),
            CellRectangle::new(4, 8, 10, 3)
        );
        assert_eq!(
            beside_rectangle(source, PlacementSide::Above, size),
            CellRectangle::new(4, -1, 10, 3)
        );
        let huge = CellRectangle::new(i32::MAX, 0, u32::MAX, 1);
        assert_eq!(
            beside_rectangle(huge, PlacementSide::Right, size).x,
            i32::MAX
        );
    }

    #[test]
    fn a_chain_has_one_more_step_per_placed_panel_and_a_loop_has_none() {
        let mut world = World::new();
        let [first, second, third, other] = [(); 4].map(|()| world.spawn_empty().id());
        let mut sources = EntityHashMap::default();
        sources.insert(second, first);
        sources.insert(third, second);
        assert_eq!(dependency_depth(first, &sources), Some(0));
        assert_eq!(dependency_depth(third, &sources), Some(2));
        sources.insert(first, third);
        assert_eq!(dependency_depth(first, &sources), None);
        assert_eq!(dependency_depth(third, &sources), None);
        sources.insert(other, first);
        assert_eq!(dependency_depth(other, &sources), None);
        sources.insert(first, first);
        assert_eq!(dependency_depth(first, &sources), None);
    }

    fn placement_app() -> App {
        let mut app = App::new();
        app.init_resource::<GlyphFonts>();
        add_stack_systems(&mut app);
        add_cell_layout_systems(&mut app);
        add_panel_systems(&mut app);
        add_panel_placement_systems(&mut app);
        app.world_mut()
            .resource_mut::<GlyphFonts>()
            .insert_for_test(WIDE, UVec2::new(16, 16));
        app
    }

    fn rectangle_of(app: &App, panel: Entity) -> Option<CellRectangle> {
        app.world().get::<Panel>(panel).map(Panel::rectangle)
    }

    fn spawn_terminal(app: &mut App, size: UVec2) -> Entity {
        app.world_mut().spawn(Terminal::new(size, WIDE)).id()
    }

    #[test]
    fn a_panel_fills_the_stack_and_follows_it_when_it_resizes() {
        let mut app = placement_app();
        let terminal = spawn_terminal(&mut app, UVec2::new(20, 10));
        let panel = app
            .world_mut()
            .spawn((
                PanelPlacement::in_stack()
                    .skip_top_rows(2)
                    .skip_bottom_rows(1),
                ChildOf(terminal),
            ))
            .id();
        app.update();
        assert_eq!(
            rectangle_of(&app, panel),
            Some(CellRectangle::new(0, 2, 20, 7))
        );
        if let Some(mut grid) = app.world_mut().get_mut::<TerminalGrid>(terminal) {
            grid.resize_shifted(30, 12, IVec2::ZERO, Cell::default());
        }
        app.update();
        assert_eq!(
            rectangle_of(&app, panel),
            Some(CellRectangle::new(0, 2, 30, 9))
        );
        assert_eq!(
            app.world()
                .get::<TerminalGrid>(panel)
                .map(|grid| (grid.width(), grid.height())),
            Some((30, 9))
        );
    }

    #[test]
    fn a_stack_without_a_terminal_uses_its_bottom_layer() {
        let mut app = placement_app();
        let stack = app
            .world_mut()
            .spawn((GridStack, StackCellFont::new(WIDE)))
            .id();
        app.world_mut().spawn((
            TerminalGrid::from(GridCanvas::new(12, 6, Cell::default())),
            WIDE,
            ChildOf(stack),
        ));
        let inner = app
            .world_mut()
            .spawn((PanelPlacement::in_stack().inset(1), ChildOf(stack)))
            .id();
        app.update();
        assert_eq!(
            rectangle_of(&app, inner),
            Some(CellRectangle::new(1, 1, 10, 4))
        );
    }

    #[test]
    fn a_panel_placed_against_a_panel_that_resolves_later_is_still_right_in_one_frame() {
        let mut app = placement_app();
        let terminal = spawn_terminal(&mut app, UVec2::new(20, 10));
        let [outer, inner, side] = [(); 3].map(|()| app.world_mut().spawn_empty().id());
        // The dependent panels are inserted first, so a naive order would read stale rectangles.
        app.world_mut().entity_mut(side).insert((
            PanelPlacement::right_of(inner, UVec2::new(3, 2)),
            ChildOf(terminal),
        ));
        app.world_mut()
            .entity_mut(inner)
            .insert((PanelPlacement::inside(outer), ChildOf(terminal)));
        app.world_mut().entity_mut(outer).insert((
            Panel::new(CellRectangle::new(0, 0, 0, 0)).with_frame(LineStyle::Single),
            PanelPlacement::in_stack().top_rows(5).left_columns(10),
            ChildOf(terminal),
        ));
        app.update();
        assert_eq!(
            rectangle_of(&app, outer),
            Some(CellRectangle::new(0, 0, 10, 5))
        );
        assert_eq!(
            rectangle_of(&app, inner),
            Some(CellRectangle::new(1, 1, 8, 3))
        );
        assert_eq!(
            rectangle_of(&app, side),
            Some(CellRectangle::new(9, 1, 3, 2))
        );
    }

    #[test]
    fn panels_in_a_loop_are_left_as_they_are() {
        let mut app = placement_app();
        let terminal = spawn_terminal(&mut app, UVec2::new(20, 10));
        let [first, second] = [(); 2].map(|()| app.world_mut().spawn_empty().id());
        let rectangle = CellRectangle::new(1, 1, 2, 2);
        for (panel, other) in [(first, second), (second, first)] {
            app.world_mut().entity_mut(panel).insert((
                Panel::new(rectangle),
                PanelPlacement::inside(other),
                ChildOf(terminal),
            ));
        }
        app.update();
        app.update();
        assert_eq!(rectangle_of(&app, first), Some(rectangle));
        assert_eq!(rectangle_of(&app, second), Some(rectangle));
    }

    #[test]
    fn a_placement_reads_the_panel_it_names_even_when_that_panel_is_fixed() {
        let mut app = placement_app();
        let terminal = spawn_terminal(&mut app, UVec2::new(30, 10));
        let board = app
            .world_mut()
            .spawn((
                Panel::new(CellRectangle::new(0, 0, 8, 8)),
                ChildOf(terminal),
            ))
            .id();
        let captured = app
            .world_mut()
            .spawn((
                PanelPlacement::right_of(board, UVec2::new(10, 8)),
                ChildOf(terminal),
            ))
            .id();
        app.update();
        assert_eq!(
            rectangle_of(&app, captured),
            Some(CellRectangle::new(8, 0, 10, 8))
        );
    }

    #[test]
    fn a_placement_round_trips_through_reflection_and_maps_its_panel() {
        let mut world = World::new();
        let [old, new] = [(); 2].map(|()| world.spawn_empty().id());
        let placements = [
            PanelPlacement::in_stack().skip_top_rows(2).inset(1),
            PanelPlacement::inside(old).bottom_rows(4),
            PanelPlacement::right_of(old, UVec2::new(10, 8))
                .left_part(1, 2)
                .right_part(1, 3),
        ];
        for placement in placements {
            let dynamic = placement
                .to_dynamic()
                .expect("a placement converts to a dynamic value");
            let mut loaded = PanelPlacement::from_reflect(&*dynamic).expect("the placement loads");
            assert_eq!(loaded, placement);
            let mut mapper = EntityHashMap::<Entity>::default();
            mapper.insert(old, new);
            <PanelPlacement as Component>::map_entities(&mut loaded, &mut mapper);
            let expected_source = placement.source.panel().map(|_| new);
            assert_eq!(loaded.source.panel(), expected_source);
            assert_eq!(loaded.steps, placement.steps);
        }
    }

    #[test]
    fn a_stack_whose_only_layer_is_a_placed_panel_waits_and_stays_stable() {
        let mut app = placement_app();
        let stack = app
            .world_mut()
            .spawn((GridStack, StackCellFont::new(WIDE)))
            .id();
        let panel = app
            .world_mut()
            .spawn((PanelPlacement::in_stack().inset(1), ChildOf(stack)))
            .id();
        for _ in 0..4 {
            app.update();
            assert_eq!(
                rectangle_of(&app, panel),
                Some(CellRectangle::new(0, 0, 0, 0))
            );
        }
        // A plain bottom grid gives the stack its size, and the panel then stays put too.
        app.world_mut().spawn((
            TerminalGrid::from(GridCanvas::new(12, 6, Cell::default())),
            WIDE,
            ChildOf(stack),
        ));
        for _ in 0..4 {
            app.update();
            assert_eq!(
                rectangle_of(&app, panel),
                Some(CellRectangle::new(1, 1, 10, 4))
            );
        }
    }

    #[test]
    fn panels_placed_against_a_failed_or_waiting_panel_are_left_alone() {
        let mut app = placement_app();
        let terminal = spawn_terminal(&mut app, UVec2::new(20, 10));
        let gone = app.world_mut().spawn_empty().id();
        app.world_mut().despawn(gone);
        let preset = CellRectangle::new(1, 1, 2, 2);
        let failed = app
            .world_mut()
            .spawn((
                Panel::new(CellRectangle::new(5, 5, 3, 3)),
                PanelPlacement::inside(gone),
                ChildOf(terminal),
            ))
            .id();
        let dependent = app
            .world_mut()
            .spawn((
                Panel::new(preset),
                PanelPlacement::right_of(failed, UVec2::new(4, 4)),
                ChildOf(terminal),
            ))
            .id();
        // A stack of only panels has no known size, so its panels wait.
        let waiting_stack = app
            .world_mut()
            .spawn((GridStack, StackCellFont::new(WIDE)))
            .id();
        let waiting = app
            .world_mut()
            .spawn((
                Panel::new(CellRectangle::new(7, 7, 3, 3)),
                PanelPlacement::in_stack(),
                ChildOf(waiting_stack),
            ))
            .id();
        let waiting_dependent = app
            .world_mut()
            .spawn((
                Panel::new(preset),
                PanelPlacement::inside(waiting),
                ChildOf(waiting_stack),
            ))
            .id();
        for _ in 0..2 {
            app.update();
            assert_eq!(
                rectangle_of(&app, failed),
                Some(CellRectangle::new(5, 5, 3, 3))
            );
            assert_eq!(rectangle_of(&app, dependent), Some(preset));
            assert_eq!(rectangle_of(&app, waiting_dependent), Some(preset));
        }
    }

    #[test]
    fn a_panel_follows_a_base_grid_that_the_fit_resizes_in_the_same_update() {
        use bevy::camera::Viewport;

        use crate::terminal::{FitToWindow, window_fit::add_window_fit_systems};

        let mut app = placement_app();
        add_window_fit_systems(&mut app);
        let size = UVec2::new(1280, 720);
        app.world_mut().spawn((
            Camera2d,
            Camera {
                viewport: Some(Viewport {
                    physical_position: UVec2::ZERO,
                    physical_size: size,
                    depth: 0.0..1.0,
                }),
                ..default()
            },
            Projection::Orthographic(OrthographicProjection {
                area: Rect::from_center_size(Vec2::ZERO, size.as_vec2()),
                ..OrthographicProjection::default_2d()
            }),
        ));
        let terminal = app
            .world_mut()
            .spawn((
                Terminal::new(UVec2::new(20, 10), WIDE),
                FitToWindow::new(UVec2::new(20, 10)).filling(&[]),
            ))
            .id();
        let panel = app
            .world_mut()
            .spawn((PanelPlacement::in_stack(), ChildOf(terminal)))
            .id();
        app.update();
        // Scale 4 fits 20 by 11 cells in the window, and the panel has them in the same update.
        assert_eq!(
            app.world()
                .get::<TerminalGrid>(terminal)
                .map(|grid| (grid.width(), grid.height())),
            Some((20, 11))
        );
        assert_eq!(
            rectangle_of(&app, panel),
            Some(CellRectangle::new(0, 0, 20, 11))
        );
    }

    #[test]
    fn the_source_panel_names_the_panel_a_placement_reads() {
        let mut world = World::new();
        let panel = world.spawn_empty().id();
        assert_eq!(PanelPlacement::in_stack().source_panel(), None);
        assert_eq!(PanelPlacement::inside(panel).source_panel(), Some(panel));
        assert_eq!(
            PanelPlacement::below(panel, UVec2::ONE).source_panel(),
            Some(panel)
        );
    }

    #[test]
    fn the_placement_is_registered_as_a_saved_component() {
        let app = placement_app();
        let registry = app.world().resource::<AppTypeRegistry>().read();
        let registration = registry.get(TypeId::of::<PanelPlacement>());
        assert!(registration.is_some_and(|data| data.data::<ReflectComponent>().is_some()));
    }
}
