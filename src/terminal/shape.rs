//! Circles, diamonds, and squares around a center cell, and ovals fitted into a rectangle.
//!
//! A [`CellShape`] says which cells belong to a shape and where to look for them.
//! [`CenteredShape`] and [`FittedShape`] are the built-in shapes, [`shape_cells`] walks the cells
//! of any shape lazily, and [`DrawTarget::draw_shape`](super::DrawTarget::draw_shape) draws them.
//! Positions are signed, so shapes may lie partly or wholly outside a grid.

use bevy::prelude::*;

use super::{
    draw::{CellRectangle, clamp_to_i32},
    line::DistanceMeasure,
};

/// How far past the radius a cell center may be and still count as inside, so that radius 3 reaches
/// the cell three columns away. The comparison is strict, so a cell exactly at this reach is
/// outside, which keeps a radius of 0 to exactly the center cell even for cells wider than tall.
const EDGE_REACH: f64 = 0.5;

/// A set of cells that [`shape_cells`] and
/// [`DrawTarget::draw_shape`](super::DrawTarget::draw_shape) can walk.
///
/// The walk only visits the cells inside [`bounds`](Self::bounds) and asks
/// [`contains`](Self::contains) about each of them.
pub trait CellShape {
    /// Whether `cell` belongs to the shape.
    ///
    /// Every cell for which this returns `true` must lie inside [`bounds`](Self::bounds), except
    /// cells in column or row `i32::MAX`, which saturated bounds cannot reach (see
    /// [`bounds`](Self::bounds)). Cells outside the bounds are never visited, so bounds that are
    /// too small silently lose cells.
    fn contains(&self, cell: IVec2) -> bool;

    /// A rectangle that holds every cell of the shape.
    ///
    /// The rectangle may be larger than needed, which only costs visits to cells that
    /// [`contains`](Self::contains) then rejects. An empty shape returns a rectangle with a width
    /// or height of 0. For huge shapes the rectangle saturates at the `i32` limits. Its width and
    /// height are `u32`, so even a rectangle over the whole `i32` range (which has `u32::MAX + 1`
    /// columns) falls one cell short, and the last column or row is left out.
    fn bounds(&self) -> CellRectangle;
}

/// A circle, diamond, or square of cells around a center cell.
///
/// A cell is inside when the shape's [`DistanceMeasure`], applied to the column difference and the
/// row difference divided by `cell_aspect`, is less than `radius + 0.5`. Dividing the row
/// difference makes shapes look round on screen when cells are taller than wide. A radius of 0 is
/// exactly the center cell at any aspect. Cells exactly on the edge are outside, so at fractional
/// radii a cell can drop out (a Chebyshev square of radius 0.5 is one cell).
///
/// A negative or NaN radius, or a `cell_aspect` that is NaN, infinite, zero, or negative, makes an
/// empty shape: no cell is inside it. An infinite radius covers every cell.
#[derive(Reflect, Clone, Copy, Debug, PartialEq)]
pub struct CenteredShape {
    /// The middle cell of the shape. May lie outside the grid it is drawn on.
    pub center: IVec2,
    /// The reach of the shape, measured in columns.
    pub radius: f32,
    /// Cell width divided by cell height, see
    /// [`GlyphFonts::cell_aspect`](super::GlyphFonts::cell_aspect). 1.0 for square cells,
    /// which is what [`CenteredShape::new`] starts with.
    pub cell_aspect: f32,
    /// Picks the shape: a circle, a diamond, or a square.
    pub measure: DistanceMeasure,
}

impl CenteredShape {
    /// A shape with an explicit [`DistanceMeasure`].
    ///
    /// The cell aspect starts at 1.0 (square cells). Call [`with_cell_aspect`](Self::with_cell_aspect)
    /// for cells that are taller than wide.
    pub const fn new(center: IVec2, radius: f32, measure: DistanceMeasure) -> Self {
        Self {
            center,
            radius,
            cell_aspect: 1.0,
            measure,
        }
    }

    /// A circle: a shape using [`DistanceMeasure::Euclidean`], with a cell aspect of 1.0 (square
    /// cells). Call [`with_cell_aspect`](Self::with_cell_aspect) so it looks round on screen when
    /// cells are taller than wide.
    pub const fn circle(center: IVec2, radius: f32) -> Self {
        Self::new(center, radius, DistanceMeasure::Euclidean)
    }

    /// The same shape with another cell width divided by cell height, for example from
    /// [`GlyphFonts::cell_aspect`](super::GlyphFonts::cell_aspect).
    #[must_use]
    pub const fn with_cell_aspect(self, cell_aspect: f32) -> Self {
        Self {
            cell_aspect,
            ..self
        }
    }

    fn is_valid(self) -> bool {
        self.radius >= 0.0 && self.cell_aspect.is_finite() && self.cell_aspect > 0.0
    }

    /// Columns the shape reaches left and right of the center, at most.
    fn column_half_width(self) -> u32 {
        saturating_floor(f64::from(self.radius) + EDGE_REACH)
    }

    /// Rows the shape reaches above and below the center, at most.
    fn row_half_height(self) -> u32 {
        // One spare row: multiplying by the aspect here can round differently from dividing by it
        // in `contains`, and visiting an extra row costs nothing since `contains` filters.
        saturating_floor((f64::from(self.radius) + EDGE_REACH) * f64::from(self.cell_aspect))
            .saturating_add(1)
    }
}

impl CellShape for CenteredShape {
    /// Works for any `i32` cell without overflow, and is `false` for every cell of an empty shape.
    fn contains(&self, cell: IVec2) -> bool {
        if !self.is_valid() {
            return false;
        }
        let column_difference = f64::from(cell.x) - f64::from(self.center.x);
        let row_difference = f64::from(cell.y) - f64::from(self.center.y);
        let scaled_row_difference = row_difference.abs() / f64::from(self.cell_aspect);
        let distance = self
            .measure
            .of_differences(column_difference.abs(), scaled_row_difference);
        distance < f64::from(self.radius) + EDGE_REACH
    }

    /// The box around the center that the radius reaches, with one spare row above and below. An
    /// empty shape gets a rectangle of size 0 at the center.
    fn bounds(&self) -> CellRectangle {
        if !self.is_valid() {
            return CellRectangle::new(self.center.x, self.center.y, 0, 0);
        }
        let half_width = i64::from(self.column_half_width());
        let half_height = i64::from(self.row_half_height());
        let center_x = i64::from(self.center.x);
        let center_y = i64::from(self.center.y);
        CellRectangle::from_inclusive_edges(
            center_x - half_width,
            center_y - half_height,
            center_x + half_width,
            center_y + half_height,
        )
    }
}

/// An oval, diamond, or full rectangle fitted into a rectangle of cells.
///
/// For the cell at (`x`, `y`), the horizontal distance is how far the cell's center, `x + 0.5`, is
/// from the middle of the rectangle, `rectangle.x + width / 2`, as a fraction of half the width.
/// The vertical distance is the same for rows and the height. A cell is inside when the shape's
/// [`DistanceMeasure`] applied to the two fractions is at most 1.0. So
/// [`Euclidean`](DistanceMeasure::Euclidean) gives an oval that touches the middle of each side,
/// [`Manhattan`](DistanceMeasure::Manhattan) a diamond, and
/// [`Chebyshev`](DistanceMeasure::Chebyshev) the whole rectangle.
///
/// Small rectangles stay solid: a 1 by 1 or 2 by 2 rectangle is every cell, a 3 by 3 oval is the
/// full square, and a rectangle one cell wide or tall is a full column or row. A rectangle with
/// width or height 0 has no cells. The rectangle may lie partly or wholly outside a grid, and
/// [`bounds`](CellShape::bounds) is the rectangle itself.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq)]
pub struct FittedShape {
    /// The rectangle the shape is fitted into.
    pub rectangle: CellRectangle,
    /// Picks the shape: an oval, a diamond, or the full rectangle.
    pub measure: DistanceMeasure,
}

impl FittedShape {
    /// A shape fitted into `rectangle` with an explicit [`DistanceMeasure`].
    pub const fn new(rectangle: CellRectangle, measure: DistanceMeasure) -> Self {
        Self { rectangle, measure }
    }

    /// An oval: a shape using [`DistanceMeasure::Euclidean`].
    pub const fn oval(rectangle: CellRectangle) -> Self {
        Self::new(rectangle, DistanceMeasure::Euclidean)
    }
}

impl CellShape for FittedShape {
    /// Works for any `i32` cell and any rectangle without overflow, and is `false` for every cell
    /// of a rectangle with width or height 0.
    fn contains(&self, cell: IVec2) -> bool {
        if self.rectangle.width == 0 || self.rectangle.height == 0 {
            return false;
        }
        let half_width = f64::from(self.rectangle.width) / 2.0;
        let half_height = f64::from(self.rectangle.height) / 2.0;
        let middle_x = f64::from(self.rectangle.x) + half_width;
        let middle_y = f64::from(self.rectangle.y) + half_height;
        let horizontal = (f64::from(cell.x) + 0.5 - middle_x).abs() / half_width;
        let vertical = (f64::from(cell.y) + 0.5 - middle_y).abs() / half_height;
        self.measure.of_differences(horizontal, vertical) <= 1.0
    }

    fn bounds(&self) -> CellRectangle {
        self.rectangle
    }
}

/// A set of cells stored as a bounding rectangle and one flag per cell inside it, so
/// [`contains`](CellShape::contains) is a single lookup and the set can be saved.
///
/// Make one from any [`CellShape`] with [`from_shape`](Self::from_shape), or collect cells into
/// it. Use it as a [`ZoneShape::Cells`](super::ZoneShape::Cells) to give an effect zone a shape of
/// your own.
///
/// A set stores one flag per cell of its bounding box, so build it once (when you spawn the zone
/// or when the shape changes) and never every frame.
///
/// ```ignore
/// let cone: CellSet = [IVec2::new(4, 4), IVec2::new(5, 3), IVec2::new(5, 4), IVec2::new(5, 5)]
///     .into_iter()
///     .collect();
/// commands.spawn(CellEffectZone::new(cone, [CellEffect::flash(RED)]));
/// ```
#[derive(Reflect, Clone, Debug, PartialEq)]
pub struct CellSet {
    bounds: CellRectangle,
    mask: Vec<bool>,
}

/// Why a [`CellSet`] could not be made: the flags for the bounds of the shape do not fit in memory.
/// The message names the bounds. It is not in the prelude: name it as `asciibevy::CellSetTooLarge`.
///
/// Returned by [`CellSet::try_from_shape`] and [`ZoneShape::try_cells`](super::ZoneShape::try_cells).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellSetTooLarge {
    bounds: CellRectangle,
}

impl std::fmt::Display for CellSetTooLarge {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "could not reserve memory for a cell set covering {} by {} cells at {},{}",
            self.bounds.width, self.bounds.height, self.bounds.x, self.bounds.y
        )
    }
}

impl std::error::Error for CellSetTooLarge {}

/// Lends a shape to [`shape_cells`] without giving it up.
struct BorrowedShape<'a, S>(&'a S);

impl<S: CellShape> CellShape for BorrowedShape<'_, S> {
    fn contains(&self, cell: IVec2) -> bool {
        self.0.contains(cell)
    }

    fn bounds(&self) -> CellRectangle {
        self.0.bounds()
    }
}

/// `rectangle` moved by `offset` cells. A coordinate that would pass the `i32` range stays at its
/// end.
pub(super) fn moved_rectangle(rectangle: CellRectangle, offset: IVec2) -> CellRectangle {
    CellRectangle::new(
        rectangle.x.saturating_add(offset.x),
        rectangle.y.saturating_add(offset.y),
        rectangle.width,
        rectangle.height,
    )
}

impl CellSet {
    /// The cells of `shape`, found by testing every cell of its bounds once.
    ///
    /// The set keeps one flag per cell of the shape's bounds, so a shape with huge bounds (such as
    /// a circle of infinite radius) needs a huge amount of memory. Even bounds that fit in memory
    /// are slow to fill, because every cell of them is tested.
    ///
    /// # Panics
    ///
    /// Panics when the memory for the bounds cannot be reserved, which is exactly when
    /// [`try_from_shape`](Self::try_from_shape) returns an error. Use that version for shapes
    /// whose size you do not control.
    pub fn from_shape(shape: &impl CellShape) -> Self {
        match Self::try_from_shape(shape) {
            Ok(set) => set,
            Err(error) => panic!("{error}"),
        }
    }

    /// Like [`from_shape`](Self::from_shape), but returns an error when the memory for the shape's
    /// bounds cannot be reserved, instead of panicking.
    ///
    /// ```ignore
    /// let Ok(cells) = CellSet::try_from_shape(&blast) else {
    ///     warn!("blast too large");
    ///     return;
    /// };
    /// ```
    ///
    /// The check is only about memory: bounds that fit are still slow to fill when they are huge,
    /// because every cell of them is tested.
    ///
    /// # Errors
    ///
    /// Returns [`CellSetTooLarge`] when the flags for the bounds do not fit in memory.
    pub fn try_from_shape(shape: &impl CellShape) -> Result<Self, CellSetTooLarge> {
        let bounds = shape.bounds();
        let cell_count = Self::cell_count(bounds);
        let mut mask = Vec::new();
        mask.try_reserve_exact(cell_count)
            .map_err(|_| CellSetTooLarge { bounds })?;
        mask.resize(cell_count, false);
        let mut set = Self { bounds, mask };
        for cell in shape_cells(BorrowedShape(shape), ShapeFill::Filled) {
            if let Some(slot) = set.index_of(cell).and_then(|index| set.mask.get_mut(index)) {
                *slot = true;
            }
        }
        Ok(set)
    }

    fn cell_count(bounds: CellRectangle) -> usize {
        usize::try_from(u64::from(bounds.width) * u64::from(bounds.height)).unwrap_or(usize::MAX)
    }

    fn index_of(&self, cell: IVec2) -> Option<usize> {
        let column = u64::try_from(i64::from(cell.x) - i64::from(self.bounds.x)).ok()?;
        let row = u64::try_from(i64::from(cell.y) - i64::from(self.bounds.y)).ok()?;
        let width = u64::from(self.bounds.width);
        if column >= width || row >= u64::from(self.bounds.height) {
            return None;
        }
        usize::try_from(row * width + column).ok()
    }

    /// The same set moved by `offset` cells, with the saturating rule of
    /// [`ZoneShape::shifted_by`](super::ZoneShape::shifted_by).
    pub(super) fn shifted_by(&self, offset: IVec2) -> Self {
        Self {
            bounds: moved_rectangle(self.bounds, offset),
            mask: self.mask.clone(),
        }
    }
}

impl FromIterator<IVec2> for CellSet {
    /// The set of the given cells, in any order, repeats allowed.
    ///
    /// The set keeps one flag per cell of the box around the cells, so cells that lie far apart
    /// need a lot of memory.
    fn from_iter<I: IntoIterator<Item = IVec2>>(cells: I) -> Self {
        let cells: Vec<IVec2> = cells.into_iter().collect();
        let Some(&first) = cells.first() else {
            return Self {
                bounds: CellRectangle::new(0, 0, 0, 0),
                mask: Vec::new(),
            };
        };
        let (low, high) = cells.iter().fold((first, first), |(low, high), cell| {
            (low.min(*cell), high.max(*cell))
        });
        let bounds = CellRectangle::from_inclusive_edges(
            i64::from(low.x),
            i64::from(low.y),
            i64::from(high.x),
            i64::from(high.y),
        );
        let mut set = Self {
            bounds,
            mask: vec![false; Self::cell_count(bounds)],
        };
        for cell in cells {
            if let Some(slot) = set.index_of(cell).and_then(|index| set.mask.get_mut(index)) {
                *slot = true;
            }
        }
        set
    }
}

impl CellShape for CellSet {
    fn contains(&self, cell: IVec2) -> bool {
        self.index_of(cell)
            .and_then(|index| self.mask.get(index))
            .is_some_and(|&flag| flag)
    }

    fn bounds(&self) -> CellRectangle {
        self.bounds
    }
}

/// Whether a shape is drawn solid or as a ring.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShapeFill {
    /// Every cell inside the shape.
    Filled,
    /// Only the inside cells that have at least one side neighbor (up, down, left, or right)
    /// outside the shape. That ring is connected with no gaps.
    Outlined,
}

/// The cells of a shape, in order, from [`shape_cells`].
///
/// Walks lazily: rows from top to bottom, and left to right within each row.
#[derive(Clone, Debug)]
pub struct ShapeCells<S> {
    shape: S,
    fill: ShapeFill,
    first_column: i32,
    last_column: i32,
    last_row: i32,
    next: Option<IVec2>,
}

/// Walks the cells of `shape` as selected by `fill`, top to bottom and left to right.
///
/// The walk covers [`CellShape::bounds`] and keeps the cells for which
/// [`CellShape::contains`] is true. Cells beyond the `i32` range do not exist, so any shape is
/// safe, and a shape with bad input (see [`CenteredShape`]) gives no cells and never panics.
/// [`ShapeFill::Outlined`] keeps the cells that have a side neighbor outside the shape, judged by
/// the shape alone and not by any grid. A neighbor beyond the `i32` range counts as outside.
///
/// The walk visits every cell of the shape's bounds, so a huge shape means a very long walk, and
/// an infinite radius is effectively endless (it covers the whole `i32` plane). Use
/// [`DrawTarget::draw_shape`](super::DrawTarget::draw_shape) to draw such shapes: it only visits
/// the cells of the grid.
pub fn shape_cells<S: CellShape>(shape: S, fill: ShapeFill) -> ShapeCells<S> {
    let bounds = shape.bounds();
    ShapeCells::walking(
        shape,
        fill,
        (
            i64::from(bounds.x),
            i64::from(bounds.y),
            bounds.last_column(),
            bounds.last_row(),
        ),
    )
}

/// Like [`shape_cells`], but only the cells of a `width` by `height` grid.
pub(super) fn shape_cells_within<S: CellShape>(
    shape: S,
    fill: ShapeFill,
    width: u32,
    height: u32,
) -> ShapeCells<S> {
    let bounds = shape.bounds();
    ShapeCells::walking(
        shape,
        fill,
        (
            i64::from(bounds.x).max(0),
            i64::from(bounds.y).max(0),
            bounds.last_column().min(i64::from(width) - 1),
            bounds.last_row().min(i64::from(height) - 1),
        ),
    )
}

impl<S: CellShape> ShapeCells<S> {
    /// Walks the cells between the inclusive edges `(first_column, first_row, last_column,
    /// last_row)`. Edges past the `i32` range are cut off at it, and no cells remain when a last
    /// edge lies before its first.
    fn walking(shape: S, fill: ShapeFill, edges: (i64, i64, i64, i64)) -> Self {
        let (first_column, first_row, last_column, last_row) = edges;
        let reachable = first_column <= last_column && first_row <= last_row;
        let first_column = clamp_to_i32(first_column);
        Self {
            shape,
            fill,
            first_column,
            last_column: clamp_to_i32(last_column),
            last_row: clamp_to_i32(last_row),
            next: reachable.then(|| IVec2::new(first_column, clamp_to_i32(first_row))),
        }
    }

    fn following(&self, position: IVec2) -> Option<IVec2> {
        if position.x < self.last_column {
            Some(IVec2::new(position.x + 1, position.y))
        } else if position.y < self.last_row {
            Some(IVec2::new(self.first_column, position.y + 1))
        } else {
            None
        }
    }

    fn selects(&self, position: IVec2) -> bool {
        self.shape.contains(position)
            && match self.fill {
                ShapeFill::Filled => true,
                ShapeFill::Outlined => self.has_outside_neighbor(position),
            }
    }

    /// Whether any of the four side neighbors of `cell` is outside the shape. Neighbors are judged
    /// by the shape alone, so a cell at the grid edge is not an outline cell just because the
    /// grid ends there. A neighbor beyond the `i32` range counts as outside.
    fn has_outside_neighbor(&self, cell: IVec2) -> bool {
        [IVec2::NEG_X, IVec2::X, IVec2::NEG_Y, IVec2::Y]
            .into_iter()
            .any(|step| {
                cell.checked_add(step)
                    .is_none_or(|neighbor| !self.shape.contains(neighbor))
            })
    }
}

impl<S: CellShape> Iterator for ShapeCells<S> {
    type Item = IVec2;

    fn next(&mut self) -> Option<IVec2> {
        while let Some(position) = self.next {
            self.next = self.following(position);
            if self.selects(position) {
                return Some(position);
            }
        }
        None
    }
}

/// Rounds down and clamps into `u32`. Float to integer casts saturate, and NaN becomes 0.
fn saturating_floor(value: f64) -> u32 {
    value.floor() as u32
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use bevy::ecs::system::RunSystemOnce;

    use super::*;
    use crate::terminal::{
        DrawTarget,
        grid::{Cell, DirtyCells, GridCanvas, GridWriter, PendingCells, TerminalGrid},
        paint::CellPaint,
    };

    const MEASURES: [DistanceMeasure; 3] = [
        DistanceMeasure::Euclidean,
        DistanceMeasure::Manhattan,
        DistanceMeasure::Chebyshev,
    ];
    const RADII: [f32; 7] = [0.0, 1.0, 2.0, 2.5, 3.0, 5.0, 7.0];
    const ASPECTS: [f32; 2] = [1.0, 0.5];

    #[test]
    fn a_cell_set_collects_from_an_iterator() {
        let cells = [IVec2::new(4, -2), IVec2::new(6, 0), IVec2::new(4, -2)];
        let set: CellSet = cells.into_iter().collect();
        assert_eq!(set.bounds(), CellRectangle::new(4, -2, 3, 3));
        assert!(set.contains(IVec2::new(4, -2)));
        assert!(set.contains(IVec2::new(6, 0)));
        assert!(!set.contains(IVec2::new(5, -1)));
        assert!(!set.contains(IVec2::new(7, 0)));
        let empty: CellSet = std::iter::empty().collect();
        assert_eq!(empty.bounds().width, 0);
        assert!(!empty.contains(IVec2::ZERO));
    }

    #[test]
    fn try_from_shape_makes_the_set_of_a_normal_shape() {
        let shape = FittedShape::oval(CellRectangle::new(2, 3, 7, 5));
        let set = CellSet::try_from_shape(&shape).unwrap();
        assert_eq!(set, CellSet::from_shape(&shape));
    }

    #[test]
    fn try_from_shape_reports_bounds_too_large_for_memory() {
        let bounds = CellRectangle::new(0, 0, u32::MAX, u32::MAX);
        let error = CellSet::try_from_shape(&FittedShape::oval(bounds)).unwrap_err();
        assert_eq!(error, CellSetTooLarge { bounds });
        assert!(error.to_string().contains(&u32::MAX.to_string()));
    }

    #[test]
    fn a_cell_set_from_a_shape_has_the_same_cells() {
        for measure in MEASURES {
            let shape = CenteredShape::new(IVec2::new(1, 2), 3.0, measure);
            let set = CellSet::from_shape(&shape);
            assert_eq!(
                shape_cells(set, ShapeFill::Filled).collect::<Vec<_>>(),
                shape_cells(shape, ShapeFill::Filled).collect::<Vec<_>>(),
                "{measure:?}"
            );
        }
    }

    fn cell_set<S: CellShape>(shape: S, fill: ShapeFill) -> HashSet<IVec2> {
        shape_cells(shape, fill).collect()
    }

    fn picture<S: CellShape>(shape: S, fill: ShapeFill, width: i32, height: i32) -> Vec<String> {
        let cells = cell_set(shape, fill);
        (0..height)
            .map(|y| {
                let row: String = (0..width)
                    .map(|x| {
                        if cells.contains(&IVec2::new(x, y)) {
                            '#'
                        } else {
                            ' '
                        }
                    })
                    .collect();
                row.trim_end().to_owned()
            })
            .collect()
    }

    fn is_connected(cells: &HashSet<IVec2>) -> bool {
        let Some(&first) = cells.iter().next() else {
            return true;
        };
        let mut visited = HashSet::from([first]);
        let mut pending = vec![first];
        while let Some(cell) = pending.pop() {
            for x_step in -1..=1 {
                for y_step in -1..=1 {
                    let neighbor = cell + IVec2::new(x_step, y_step);
                    if cells.contains(&neighbor) && visited.insert(neighbor) {
                        pending.push(neighbor);
                    }
                }
            }
        }
        visited.len() == cells.len()
    }

    fn every_test_shape(center: IVec2) -> Vec<CenteredShape> {
        let mut shapes = Vec::new();
        for measure in MEASURES {
            for radius in RADII {
                for aspect in ASPECTS {
                    shapes
                        .push(CenteredShape::new(center, radius, measure).with_cell_aspect(aspect));
                }
            }
        }
        shapes
    }

    #[test]
    fn circle_defaults_to_square_cells_and_with_cell_aspect_changes_it() {
        let circle = CenteredShape::circle(IVec2::ZERO, 2.0);
        assert!((circle.cell_aspect - 1.0).abs() < f32::EPSILON);
        let tall = circle.with_cell_aspect(0.5);
        assert!((tall.cell_aspect - 0.5).abs() < f32::EPSILON);
        assert_eq!(tall.radius.to_bits(), 2.0_f32.to_bits());
        let diamond = CenteredShape::new(IVec2::ZERO, 2.0, DistanceMeasure::Manhattan);
        assert!((diamond.cell_aspect - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn circle_of_radius_three_with_square_cells() {
        let shape = CenteredShape::circle(IVec2::new(3, 3), 3.0);
        assert_eq!(
            picture(shape, ShapeFill::Filled, 7, 7),
            [
                "  ###", " #####", "#######", "#######", "#######", " #####", "  ###"
            ]
        );
    }

    #[test]
    fn circle_of_radius_three_with_half_width_cells() {
        let shape = CenteredShape::circle(IVec2::new(3, 1), 3.0).with_cell_aspect(0.5);
        assert_eq!(
            picture(shape, ShapeFill::Filled, 7, 3),
            [" #####", "#######", " #####"]
        );
    }

    #[test]
    fn radius_zero_is_exactly_the_center_cell() {
        for measure in MEASURES {
            for aspect in [1.0, 0.5, 2.0] {
                let shape =
                    CenteredShape::new(IVec2::new(5, 6), 0.0, measure).with_cell_aspect(aspect);
                for fill in [ShapeFill::Filled, ShapeFill::Outlined] {
                    let cells: Vec<IVec2> = shape_cells(shape, fill).collect();
                    assert_eq!(cells, [IVec2::new(5, 6)]);
                }
            }
        }
    }

    #[test]
    fn manhattan_makes_a_diamond_and_chebyshev_a_square() {
        let center = IVec2::new(2, 2);
        let diamond = CenteredShape::new(center, 2.0, DistanceMeasure::Manhattan);
        assert_eq!(
            picture(diamond, ShapeFill::Filled, 5, 5),
            ["  #", " ###", "#####", " ###", "  #"]
        );
        let square = CenteredShape::new(center, 2.0, DistanceMeasure::Chebyshev);
        assert_eq!(
            picture(square, ShapeFill::Filled, 5, 5),
            ["#####", "#####", "#####", "#####", "#####"]
        );
        assert_eq!(cell_set(square, ShapeFill::Filled).len(), 25);
    }

    #[test]
    fn shapes_are_mirror_symmetric() {
        let center = IVec2::new(20, 20);
        for shape in every_test_shape(center) {
            for fill in [ShapeFill::Filled, ShapeFill::Outlined] {
                let cells = cell_set(shape, fill);
                for cell in &cells {
                    let left_right = IVec2::new(2 * center.x - cell.x, cell.y);
                    let top_bottom = IVec2::new(cell.x, 2 * center.y - cell.y);
                    assert!(cells.contains(&left_right), "{shape:?} {fill:?} {cell}");
                    assert!(cells.contains(&top_bottom), "{shape:?} {fill:?} {cell}");
                }
            }
        }
    }

    #[test]
    fn outline_is_part_of_the_filled_shape_and_the_rest_is_surrounded() {
        for shape in every_test_shape(IVec2::new(20, 20)) {
            let filled = cell_set(shape, ShapeFill::Filled);
            let outline = cell_set(shape, ShapeFill::Outlined);
            assert!(outline.is_subset(&filled), "{shape:?}");
            for cell in filled.difference(&outline) {
                for neighbor in [
                    IVec2::new(cell.x - 1, cell.y),
                    IVec2::new(cell.x + 1, cell.y),
                    IVec2::new(cell.x, cell.y - 1),
                    IVec2::new(cell.x, cell.y + 1),
                ] {
                    assert!(shape.contains(neighbor), "{shape:?} {cell}");
                }
            }
        }
    }

    #[test]
    fn outline_ring_is_connected() {
        for shape in every_test_shape(IVec2::new(20, 20)) {
            let outline = cell_set(shape, ShapeFill::Outlined);
            assert!(!outline.is_empty(), "{shape:?}");
            assert!(is_connected(&outline), "{shape:?}");
        }
    }

    #[test]
    fn outlined_circle_has_a_hollow_middle() {
        let shape = CenteredShape::circle(IVec2::new(3, 3), 3.0);
        assert_eq!(
            picture(shape, ShapeFill::Outlined, 7, 7),
            [
                "  ###", " #   #", "#     #", "#     #", "#     #", " #   #", "  ###"
            ]
        );
    }

    #[test]
    fn bad_input_gives_no_cells() {
        let center = IVec2::new(4, 4);
        let bad_shapes = [
            CenteredShape::circle(center, f32::NAN),
            CenteredShape::circle(center, -1.0),
            CenteredShape::circle(center, f32::NEG_INFINITY),
            CenteredShape::circle(center, 3.0).with_cell_aspect(0.0),
            CenteredShape::circle(center, 3.0).with_cell_aspect(-0.5),
            CenteredShape::circle(center, 3.0).with_cell_aspect(f32::NAN),
            CenteredShape::circle(center, 3.0).with_cell_aspect(f32::INFINITY),
            CenteredShape::circle(center, f32::INFINITY).with_cell_aspect(f32::INFINITY),
        ];
        for shape in bad_shapes {
            assert!(!shape.contains(center), "{shape:?}");
            let bounds = shape.bounds();
            assert!(bounds.width == 0 || bounds.height == 0, "{shape:?}");
            for fill in [ShapeFill::Filled, ShapeFill::Outlined] {
                assert_eq!(shape_cells(shape, fill).count(), 0, "{shape:?}");
            }
        }
    }

    #[test]
    fn a_center_at_the_origin_reaches_negative_cells() {
        let shape = CenteredShape::circle(IVec2::ZERO, 3.0);
        let filled = cell_set(shape, ShapeFill::Filled);
        assert!(filled.contains(&IVec2::new(-3, 0)));
        assert!(filled.contains(&IVec2::new(0, -3)));
        assert!(filled.contains(&IVec2::ZERO));
        let outline = cell_set(shape, ShapeFill::Outlined);
        assert!(outline.contains(&IVec2::new(-3, 0)));
        assert!(!outline.contains(&IVec2::new(0, 0)));
    }

    #[test]
    fn cells_come_in_rows_from_top_to_bottom_and_left_to_right() {
        for shape in every_test_shape(IVec2::new(9, 9)) {
            let order: Vec<(i32, i32)> = shape_cells(shape, ShapeFill::Filled)
                .map(|cell| (cell.y, cell.x))
                .collect();
            assert!(order.windows(2).all(|pair| pair[0] < pair[1]), "{shape:?}");
        }
    }

    #[test]
    fn shapes_at_the_largest_coordinates_do_not_overflow() {
        let corner = IVec2::MAX;
        let shape = CenteredShape::circle(corner, 2.0);
        let cells = cell_set(shape, ShapeFill::Filled);
        assert!(cells.contains(&corner));
        assert!(cells.iter().all(|cell| cell.x >= i32::MAX - 2));
        let first_outline_cell = shape_cells(shape, ShapeFill::Outlined).next();
        assert_eq!(
            first_outline_cell,
            Some(IVec2::new(i32::MAX - 1, i32::MAX - 2))
        );
    }

    #[test]
    fn shapes_at_the_smallest_coordinates_do_not_overflow() {
        let corner = IVec2::MIN;
        let shape = CenteredShape::circle(corner, 2.0);
        let cells = cell_set(shape, ShapeFill::Filled);
        assert!(cells.contains(&corner));
        assert!(cells.iter().all(|cell| cell.x <= i32::MIN + 2));
        assert!(cell_set(shape, ShapeFill::Outlined).contains(&corner));
    }

    #[test]
    fn a_neighbor_beyond_the_i32_range_counts_as_outside() {
        for corner in [IVec2::MAX, IVec2::MIN] {
            let square = CenteredShape::new(corner, 1.0, DistanceMeasure::Chebyshev);
            assert_eq!(cell_set(square, ShapeFill::Filled).len(), 4);
            assert_eq!(cell_set(square, ShapeFill::Outlined).len(), 4);
            let single = CenteredShape::new(corner, 0.0, DistanceMeasure::Chebyshev);
            assert_eq!(
                shape_cells(single, ShapeFill::Outlined).collect::<Vec<_>>(),
                [corner]
            );
        }
    }

    #[test]
    fn centered_bounds_hold_every_cell_and_nothing_is_missed_outside_them() {
        let center = IVec2::new(20, 20);
        for shape in every_test_shape(center) {
            let bounds = shape.bounds();
            let inside_bounds = |cell: IVec2| {
                let columns = i64::from(bounds.x)..=bounds.last_column();
                let rows = i64::from(bounds.y)..=bounds.last_row();
                columns.contains(&i64::from(cell.x)) && rows.contains(&i64::from(cell.y))
            };
            for y in 0..41 {
                for x in 0..41 {
                    let cell = IVec2::new(x, y);
                    if shape.contains(cell) {
                        assert!(inside_bounds(cell), "{shape:?} loses {cell}");
                    }
                }
            }
        }
    }

    #[test]
    fn centered_bounds_have_the_expected_size() {
        let shape = CenteredShape::circle(IVec2::new(3, 3), 3.0);
        assert_eq!(shape.bounds(), CellRectangle::new(0, -1, 7, 9));
        let empty = CenteredShape::circle(IVec2::new(3, 3), -1.0);
        assert_eq!(empty.bounds(), CellRectangle::new(3, 3, 0, 0));
    }

    #[test]
    fn huge_radii_saturate_the_bounds_at_the_i32_limits() {
        for radius in [1.0e30, f32::MAX, f32::INFINITY] {
            for center in [IVec2::new(3, 2), IVec2::MAX, IVec2::MIN] {
                let bounds = CenteredShape::circle(center, radius)
                    .with_cell_aspect(0.5)
                    .bounds();
                assert_eq!(bounds.x, i32::MIN, "{radius} at {center}");
                assert_eq!(bounds.y, i32::MIN, "{radius} at {center}");
                assert_eq!(bounds.width, u32::MAX, "{radius} at {center}");
                assert_eq!(bounds.height, u32::MAX, "{radius} at {center}");
            }
        }
    }

    #[test]
    fn huge_shapes_keep_every_cell_below_i32_maximum_inside_their_bounds() {
        let shape = CenteredShape::circle(IVec2::ZERO, f32::INFINITY);
        let bounds = shape.bounds();
        for cell in [
            IVec2::MIN,
            IVec2::new(i32::MAX - 1, i32::MAX - 1),
            IVec2::new(i32::MIN, i32::MAX - 1),
        ] {
            assert!(shape.contains(cell));
            assert!(i64::from(cell.x) <= bounds.last_column(), "{cell}");
            assert!(i64::from(cell.y) <= bounds.last_row(), "{cell}");
        }
        assert!(i64::from(i32::MAX) > bounds.last_column());
    }

    fn fitted_picture(
        width: u32,
        height: u32,
        measure: DistanceMeasure,
        fill: ShapeFill,
    ) -> Vec<String> {
        let shape = FittedShape::new(CellRectangle::new(0, 0, width, height), measure);
        picture(shape, fill, width.cast_signed(), height.cast_signed())
    }

    fn oval_picture(width: u32, height: u32, fill: ShapeFill) -> Vec<String> {
        fitted_picture(width, height, DistanceMeasure::Euclidean, fill)
    }

    #[test]
    fn tiny_fitted_ovals_are_solid() {
        assert_eq!(oval_picture(1, 1, ShapeFill::Filled), ["#"]);
        assert_eq!(oval_picture(2, 2, ShapeFill::Filled), ["##", "##"]);
        assert_eq!(oval_picture(3, 3, ShapeFill::Filled), ["###", "###", "###"]);
        assert_eq!(oval_picture(1, 1, ShapeFill::Outlined), ["#"]);
        assert_eq!(oval_picture(2, 2, ShapeFill::Outlined), ["##", "##"]);
        assert_eq!(
            oval_picture(3, 3, ShapeFill::Outlined),
            ["###", "# #", "###"]
        );
    }

    #[test]
    fn a_ten_by_six_oval_filled_and_outlined() {
        assert_eq!(
            oval_picture(10, 6, ShapeFill::Filled),
            [
                "  ######",
                " ########",
                "##########",
                "##########",
                " ########",
                "  ######",
            ]
        );
        assert_eq!(
            oval_picture(10, 6, ShapeFill::Outlined),
            [
                "  ######",
                " #      #",
                "#        #",
                "#        #",
                " #      #",
                "  ######",
            ]
        );
    }

    #[test]
    fn a_fitted_shape_one_cell_wide_or_tall_is_a_full_column_or_row() {
        assert_eq!(
            oval_picture(1, 5, ShapeFill::Filled),
            ["#", "#", "#", "#", "#"]
        );
        assert_eq!(oval_picture(5, 1, ShapeFill::Filled), ["#####"]);
        assert_eq!(
            oval_picture(1, 5, ShapeFill::Outlined),
            ["#", "#", "#", "#", "#"]
        );
    }

    #[test]
    fn a_manhattan_fitted_shape_is_a_diamond() {
        assert_eq!(
            fitted_picture(5, 5, DistanceMeasure::Manhattan, ShapeFill::Filled),
            ["  #", " ###", "#####", " ###", "  #"]
        );
    }

    #[test]
    fn a_chebyshev_fitted_shape_is_the_whole_rectangle() {
        let rows = fitted_picture(6, 3, DistanceMeasure::Chebyshev, ShapeFill::Filled);
        assert_eq!(rows, ["######", "######", "######"]);
        let outline = fitted_picture(6, 3, DistanceMeasure::Chebyshev, ShapeFill::Outlined);
        assert_eq!(outline, ["######", "#    #", "######"]);
    }

    #[test]
    fn a_fitted_shape_with_no_width_or_height_has_no_cells() {
        for rectangle in [
            CellRectangle::new(2, 2, 0, 5),
            CellRectangle::new(2, 2, 5, 0),
            CellRectangle::new(-4, -4, 0, 0),
        ] {
            for measure in MEASURES {
                let shape = FittedShape::new(rectangle, measure);
                assert!(!shape.contains(IVec2::new(2, 2)));
                assert_eq!(shape.bounds(), rectangle);
                assert_eq!(shape_cells(shape, ShapeFill::Filled).count(), 0);
                assert_eq!(shape_cells(shape, ShapeFill::Outlined).count(), 0);
            }
        }
    }

    #[test]
    fn a_fitted_shape_keeps_its_cells_inside_its_rectangle() {
        let rectangle = CellRectangle::new(-3, -2, 10, 6);
        let shape = FittedShape::oval(rectangle);
        assert_eq!(shape.bounds(), rectangle);
        for cell in cell_set(shape, ShapeFill::Filled) {
            assert!(
                (-3..7).contains(&cell.x) && (-2..4).contains(&cell.y),
                "{cell}"
            );
        }
        assert_eq!(cell_set(shape, ShapeFill::Filled).len(), 48);
    }

    #[test]
    fn a_fitted_shape_has_the_same_picture_wherever_it_sits() {
        let at_origin = oval_picture(10, 6, ShapeFill::Filled);
        let moved = FittedShape::oval(CellRectangle::new(-20, 30, 10, 6));
        let cells = cell_set(moved, ShapeFill::Filled);
        let rows: Vec<String> = (30..36)
            .map(|y| {
                let row: String = (-20..-10)
                    .map(|x| {
                        if cells.contains(&IVec2::new(x, y)) {
                            '#'
                        } else {
                            ' '
                        }
                    })
                    .collect();
                row.trim_end().to_owned()
            })
            .collect();
        assert_eq!(rows, at_origin);
    }

    #[test]
    fn extreme_fitted_rectangles_do_not_panic() {
        let rectangles = [
            CellRectangle::new(i32::MAX, i32::MAX, u32::MAX, u32::MAX),
            CellRectangle::new(i32::MIN, i32::MIN, u32::MAX, u32::MAX),
            CellRectangle::new(i32::MIN, i32::MAX, 1, u32::MAX),
            CellRectangle::new(i32::MAX, i32::MIN, u32::MAX, 1),
            CellRectangle::new(i32::MAX, i32::MAX, 1, 1),
            CellRectangle::new(i32::MIN, i32::MIN, 1, 1),
        ];
        for rectangle in rectangles {
            for measure in MEASURES {
                let shape = FittedShape::new(rectangle, measure);
                let mut canvas = blank_canvas(5, 5);
                canvas.draw_shape(shape, ShapeFill::Filled, '*', STAR_PAINT);
                canvas.draw_shape(shape, ShapeFill::Outlined, '*', STAR_PAINT);
                for cell in [IVec2::MIN, IVec2::MAX, IVec2::ZERO] {
                    let columns = i64::from(rectangle.x)..=rectangle.last_column();
                    let rows = i64::from(rectangle.y)..=rectangle.last_row();
                    if shape.contains(cell) {
                        assert!(columns.contains(&i64::from(cell.x)), "{rectangle:?} {cell}");
                        assert!(rows.contains(&i64::from(cell.y)), "{rectangle:?} {cell}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_huge_fitted_oval_around_the_grid_fills_it() {
        let shape = FittedShape::oval(CellRectangle::new(i32::MIN, i32::MIN, u32::MAX, u32::MAX));
        let mut canvas = blank_canvas(5, 5);
        canvas.draw_shape(shape, ShapeFill::Filled, '*', STAR_PAINT);
        assert_eq!(star_positions(&canvas).len(), 25);
        let mut ring = blank_canvas(5, 5);
        ring.draw_shape(shape, ShapeFill::Outlined, '*', STAR_PAINT);
        assert!(star_positions(&ring).is_empty());
    }

    #[test]
    fn single_cell_fitted_shapes_at_the_i32_limits_are_that_cell() {
        for corner in [IVec2::MIN, IVec2::MAX] {
            let shape = FittedShape::oval(CellRectangle::new(corner.x, corner.y, 1, 1));
            assert_eq!(
                shape_cells(shape, ShapeFill::Filled).collect::<Vec<_>>(),
                [corner]
            );
            assert_eq!(
                shape_cells(shape, ShapeFill::Outlined).collect::<Vec<_>>(),
                [corner]
            );
        }
    }

    fn blank_canvas(width: u32, height: u32) -> GridCanvas {
        GridCanvas::new(width, height, Cell::default())
    }

    const STAR_PAINT: CellPaint = CellPaint::new(Color::WHITE, Color::BLACK);

    fn star_positions(canvas: &GridCanvas) -> HashSet<IVec2> {
        let mut positions = HashSet::new();
        for y in 0..canvas.height() {
            for x in 0..canvas.width() {
                let position = IVec2::new(x.cast_signed(), y.cast_signed());
                if canvas.get(position).is_some_and(|cell| cell.glyph() == '*') {
                    positions.insert(position);
                }
            }
        }
        positions
    }

    fn is_on_the_grid(cell: &IVec2, width: i32, height: i32) -> bool {
        (0..width).contains(&cell.x) && (0..height).contains(&cell.y)
    }

    #[test]
    fn draw_shape_clips_at_every_grid_edge() {
        let centers = [
            IVec2::new(0, 0),
            IVec2::new(5, 0),
            IVec2::new(0, 3),
            IVec2::new(5, 3),
            IVec2::new(3, 0),
            IVec2::new(3, 3),
            IVec2::new(0, 2),
            IVec2::new(5, 2),
            IVec2::new(7, 1),
            IVec2::new(2, 6),
            IVec2::new(100, 100),
            IVec2::new(-1, -1),
            IVec2::new(-2, 2),
            IVec2::new(2, -2),
            IVec2::new(-100, -100),
            IVec2::new(4, -3),
        ];
        for center in centers {
            for fill in [ShapeFill::Filled, ShapeFill::Outlined] {
                let shape = CenteredShape::circle(center, 2.0);
                let mut canvas = blank_canvas(6, 4);
                canvas.draw_shape(shape, fill, '*', STAR_PAINT);
                let expected: HashSet<IVec2> = shape_cells(shape, fill)
                    .filter(|cell| is_on_the_grid(cell, 6, 4))
                    .collect();
                assert_eq!(star_positions(&canvas), expected, "{center} {fill:?}");
            }
        }
        let mut corner = blank_canvas(6, 4);
        corner.draw_shape(
            CenteredShape::circle(IVec2::ZERO, 1.0),
            ShapeFill::Filled,
            '*',
            STAR_PAINT,
        );
        assert_eq!(star_positions(&corner).len(), 4);
    }

    #[test]
    fn a_circle_centered_off_the_grid_shows_only_its_visible_part() {
        let shape = CenteredShape::circle(IVec2::new(-1, -1), 2.0);
        let mut filled = blank_canvas(6, 4);
        filled.draw_shape(shape, ShapeFill::Filled, '*', STAR_PAINT);
        let expected = HashSet::from([IVec2::new(0, 0), IVec2::new(1, 0), IVec2::new(0, 1)]);
        assert_eq!(star_positions(&filled), expected);
        let mut outlined = blank_canvas(6, 4);
        outlined.draw_shape(shape, ShapeFill::Outlined, '*', STAR_PAINT);
        // The visible corner cell has all four neighbors inside the shape, even those off the grid.
        let ring = HashSet::from([IVec2::new(1, 0), IVec2::new(0, 1)]);
        assert_eq!(star_positions(&outlined), ring);
    }

    #[test]
    fn an_outline_at_the_grid_edge_is_not_closed_by_the_grid() {
        let mut canvas = blank_canvas(6, 4);
        let shape = CenteredShape::circle(IVec2::ZERO, 3.0);
        canvas.draw_shape(shape, ShapeFill::Outlined, '*', STAR_PAINT);
        let drawn = star_positions(&canvas);
        for row in 0..3 {
            assert!(!drawn.contains(&IVec2::new(0, row)), "row {row}");
        }
        assert!(drawn.contains(&IVec2::new(0, 3)));
    }

    #[test]
    fn draw_shape_overwrites_what_is_already_in_the_cells() {
        let mut canvas = GridCanvas::new(3, 1, Cell::new('─', Color::WHITE, Color::BLACK));
        let shape = CenteredShape::new(IVec2::new(1, 0), 1.0, DistanceMeasure::Chebyshev);
        canvas.draw_shape(shape, ShapeFill::Filled, '*', STAR_PAINT);
        assert_eq!(star_positions(&canvas).len(), 3);
    }

    #[test]
    fn draw_shape_with_a_huge_or_infinite_radius_finishes_and_fills_the_grid() {
        for radius in [1.0e30, f32::MAX, f32::INFINITY] {
            for center in [IVec2::new(3, 2), IVec2::ZERO, IVec2::MAX, IVec2::MIN] {
                let shape = CenteredShape::circle(center, radius).with_cell_aspect(0.5);
                let mut filled = blank_canvas(6, 4);
                filled.draw_shape(shape, ShapeFill::Filled, '*', STAR_PAINT);
                assert_eq!(star_positions(&filled).len(), 24, "{radius} at {center}");
                let mut outlined = blank_canvas(6, 4);
                outlined.draw_shape(shape, ShapeFill::Outlined, '*', STAR_PAINT);
                assert!(star_positions(&outlined).is_empty());
            }
        }
    }

    #[test]
    fn draw_shape_on_an_empty_grid_does_nothing() {
        let mut canvas = blank_canvas(0, 0);
        canvas.draw_shape(
            CenteredShape::circle(IVec2::ZERO, f32::INFINITY),
            ShapeFill::Filled,
            '*',
            STAR_PAINT,
        );
        assert_eq!(canvas.width(), 0);
    }

    #[test]
    fn a_fitted_shape_partly_off_the_left_and_top_edges_is_clipped() {
        let shape = FittedShape::oval(CellRectangle::new(-3, -2, 10, 6));
        let mut canvas = blank_canvas(7, 4);
        canvas.draw_shape(shape, ShapeFill::Filled, '*', STAR_PAINT);
        let expected: HashSet<IVec2> = shape_cells(shape, ShapeFill::Filled)
            .filter(|cell| is_on_the_grid(cell, 7, 4))
            .collect();
        assert_eq!(star_positions(&canvas), expected);
        let row_lengths: Vec<usize> = (0..4)
            .map(|y| {
                (0..7)
                    .filter(|&x| expected.contains(&IVec2::new(x, y)))
                    .count()
            })
            .collect();
        // The 10 by 6 oval's rows 2 to 5 at columns 3 to 9 are what stays on the grid.
        assert_eq!(row_lengths, [7, 7, 6, 5]);
    }

    #[test]
    fn writer_draw_shape_records_only_the_cells_that_changed() {
        let mut world = World::new();
        let grid = TerminalGrid::from(blank_canvas(8, 3));
        let entity = world.spawn(grid).id();
        world
            .get_mut::<DirtyCells>(entity)
            .expect("the require adds DirtyCells")
            .mark_clean();
        world
            .run_system_once(|mut writers: Query<GridWriter>| {
                let diamond = CenteredShape::new(IVec2::new(2, 1), 1.0, DistanceMeasure::Manhattan);
                let faraway = CenteredShape::circle(IVec2::new(40, 40), 3.0);
                let negative = FittedShape::oval(CellRectangle::new(-50, -50, 4, 4));
                for mut writer in &mut writers {
                    writer.draw_shape(diamond, ShapeFill::Filled, '*', STAR_PAINT);
                    writer.draw_shape(diamond, ShapeFill::Filled, '*', STAR_PAINT);
                    writer.draw_shape(faraway, ShapeFill::Filled, '*', STAR_PAINT);
                    writer.draw_shape(negative, ShapeFill::Filled, '*', STAR_PAINT);
                }
            })
            .expect("system runs");
        let dirty = world
            .get::<DirtyCells>(entity)
            .expect("grid has DirtyCells");
        assert_eq!(
            dirty.pending(),
            &PendingCells::Indices(vec![2, 9, 10, 11, 18])
        );
    }
}
