//! Circles, diamonds, and squares around a center cell.
//!
//! A [`CenteredShape`] says which cells belong to a shape, [`shape_cells`] walks them lazily, and
//! [`DrawTarget::draw_shape`](super::DrawTarget::draw_shape) draws them.

use bevy::prelude::*;

use super::line::DistanceMeasure;

/// How far past the radius a cell center may be and still count as inside, so that radius 3 reaches
/// the cell three columns away. The comparison is strict, so a cell exactly at this reach is
/// outside, which keeps a radius of 0 to exactly the center cell even for cells wider than tall.
const EDGE_REACH: f64 = 0.5;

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
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CenteredShape {
    /// The middle cell of the shape.
    pub center: UVec2,
    /// The reach of the shape, measured in columns.
    pub radius: f32,
    /// Cell width divided by cell height, see
    /// [`LoadedFont::cell_aspect`](super::font::LoadedFont::cell_aspect). Use 1.0 for square cells.
    pub cell_aspect: f32,
    /// Picks the shape: a circle, a diamond, or a square.
    pub measure: DistanceMeasure,
}

impl CenteredShape {
    /// A shape with an explicit [`DistanceMeasure`].
    pub const fn new(
        center: UVec2,
        radius: f32,
        cell_aspect: f32,
        measure: DistanceMeasure,
    ) -> Self {
        Self {
            center,
            radius,
            cell_aspect,
            measure,
        }
    }

    /// A circle: a shape using [`DistanceMeasure::Euclidean`].
    pub const fn circle(center: UVec2, radius: f32, cell_aspect: f32) -> Self {
        Self::new(center, radius, cell_aspect, DistanceMeasure::Euclidean)
    }

    /// Whether `cell` is inside the shape. Works for any `u32` cell without overflow, and is
    /// `false` for every cell of an empty shape.
    pub fn contains(self, cell: UVec2) -> bool {
        self.contains_offset(
            signed_difference(cell.x, self.center.x),
            signed_difference(cell.y, self.center.y),
        )
    }

    fn is_valid(self) -> bool {
        self.radius >= 0.0 && self.cell_aspect.is_finite() && self.cell_aspect > 0.0
    }

    /// Whether the cell at the given signed offsets from the center is inside. Offsets are in `f64`
    /// so that positions left of column 0 or beyond `u32::MAX` follow the same math.
    fn contains_offset(self, column_offset: f64, row_offset: f64) -> bool {
        if !self.is_valid() {
            return false;
        }
        let scaled_row_difference = row_offset.abs() / f64::from(self.cell_aspect);
        let distance = self
            .measure
            .of_differences(column_offset.abs(), scaled_row_difference);
        distance < f64::from(self.radius) + EDGE_REACH
    }

    /// Whether any of the four side neighbors of `cell` is outside the shape. Neighbors are judged
    /// by the shape alone, so a cell at the grid edge is not an outline cell just because the
    /// grid ends there.
    fn has_outside_neighbor(self, cell: UVec2) -> bool {
        let column_offset = signed_difference(cell.x, self.center.x);
        let row_offset = signed_difference(cell.y, self.center.y);
        [(-1.0, 0.0), (1.0, 0.0), (0.0, -1.0), (0.0, 1.0)]
            .into_iter()
            .any(|(column_step, row_step)| {
                !self.contains_offset(column_offset + column_step, row_offset + row_step)
            })
    }

    /// Columns the shape reaches left and right of the center, at most.
    fn column_half_width(self) -> u32 {
        saturating_floor(f64::from(self.radius) + EDGE_REACH)
    }

    /// Rows the shape reaches above and below the center, at most.
    fn row_half_height(self) -> u32 {
        // One spare row: multiplying by the aspect here can round differently from dividing by it
        // in `contains_offset`, and visiting an extra row costs nothing since `contains` filters.
        saturating_floor((f64::from(self.radius) + EDGE_REACH) * f64::from(self.cell_aspect))
            .saturating_add(1)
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
pub struct ShapeCells {
    shape: CenteredShape,
    fill: ShapeFill,
    first_column: u32,
    last_column: u32,
    last_row: u32,
    next: Option<UVec2>,
}

/// Walks the cells of `shape` as selected by `fill`, top to bottom and left to right.
///
/// Cells left of column 0 or above row 0 are skipped, and cells right of or below `u32::MAX` do
/// not exist, so any shape is safe. Bad input (see [`CenteredShape`]) gives no cells and never
/// panics.
///
/// The walk visits every cell of the shape's bounding box, which has about `2 * radius + 1`
/// columns, so a huge radius means a very long walk, and an infinite radius is effectively endless
/// (it covers the whole `u32` plane). Use
/// [`DrawTarget::draw_shape`](super::DrawTarget::draw_shape) to draw such shapes: it only visits
/// the cells of the grid.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "public API that no game code uses yet")
)]
pub fn shape_cells(shape: CenteredShape, fill: ShapeFill) -> ShapeCells {
    ShapeCells::walking(shape, fill, u32::MAX, u32::MAX)
}

/// Like [`shape_cells`], but only the cells of a `width` by `height` grid.
pub(super) fn shape_cells_within(
    shape: CenteredShape,
    fill: ShapeFill,
    width: u32,
    height: u32,
) -> ShapeCells {
    match (width.checked_sub(1), height.checked_sub(1)) {
        (Some(last_column), Some(last_row)) => {
            ShapeCells::walking(shape, fill, last_column, last_row)
        }
        _ => ShapeCells {
            shape,
            fill,
            first_column: 0,
            last_column: 0,
            last_row: 0,
            next: None,
        },
    }
}

impl ShapeCells {
    /// Walks the bounding box of the shape, cut off at the inclusive `column_limit` and
    /// `row_limit`.
    fn walking(shape: CenteredShape, fill: ShapeFill, column_limit: u32, row_limit: u32) -> Self {
        let first_column = shape.center.x.saturating_sub(shape.column_half_width());
        let first_row = shape.center.y.saturating_sub(shape.row_half_height());
        let last_column = shape
            .center
            .x
            .saturating_add(shape.column_half_width())
            .min(column_limit);
        let last_row = shape
            .center
            .y
            .saturating_add(shape.row_half_height())
            .min(row_limit);
        let reachable = shape.is_valid() && first_column <= last_column && first_row <= last_row;
        Self {
            shape,
            fill,
            first_column,
            last_column,
            last_row,
            next: reachable.then_some(UVec2::new(first_column, first_row)),
        }
    }

    fn following(&self, position: UVec2) -> Option<UVec2> {
        if position.x < self.last_column {
            Some(UVec2::new(position.x + 1, position.y))
        } else if position.y < self.last_row {
            Some(UVec2::new(self.first_column, position.y + 1))
        } else {
            None
        }
    }

    fn selects(&self, position: UVec2) -> bool {
        self.shape.contains(position)
            && match self.fill {
                ShapeFill::Filled => true,
                ShapeFill::Outlined => self.shape.has_outside_neighbor(position),
            }
    }
}

impl Iterator for ShapeCells {
    type Item = UVec2;

    fn next(&mut self) -> Option<UVec2> {
        while let Some(position) = self.next {
            self.next = self.following(position);
            if self.selects(position) {
                return Some(position);
            }
        }
        None
    }
}

fn signed_difference(cell: u32, center: u32) -> f64 {
    f64::from(cell) - f64::from(center)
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
    };

    const MEASURES: [DistanceMeasure; 3] = [
        DistanceMeasure::Euclidean,
        DistanceMeasure::Manhattan,
        DistanceMeasure::Chebyshev,
    ];
    const RADII: [f32; 7] = [0.0, 1.0, 2.0, 2.5, 3.0, 5.0, 7.0];
    const ASPECTS: [f32; 2] = [1.0, 0.5];

    fn cell_set(shape: CenteredShape, fill: ShapeFill) -> HashSet<UVec2> {
        shape_cells(shape, fill).collect()
    }

    fn picture(shape: CenteredShape, fill: ShapeFill, width: u32, height: u32) -> Vec<String> {
        let cells = cell_set(shape, fill);
        (0..height)
            .map(|y| {
                let row: String = (0..width)
                    .map(|x| {
                        if cells.contains(&UVec2::new(x, y)) {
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

    fn is_connected(cells: &HashSet<UVec2>) -> bool {
        let Some(&first) = cells.iter().next() else {
            return true;
        };
        let mut visited = HashSet::from([first]);
        let mut pending = vec![first];
        while let Some(cell) = pending.pop() {
            for x_step in -1..=1i32 {
                for y_step in -1..=1i32 {
                    let neighbor = UVec2::new(
                        cell.x.wrapping_add_signed(x_step),
                        cell.y.wrapping_add_signed(y_step),
                    );
                    if cells.contains(&neighbor) && visited.insert(neighbor) {
                        pending.push(neighbor);
                    }
                }
            }
        }
        visited.len() == cells.len()
    }

    fn every_test_shape(center: UVec2) -> Vec<CenteredShape> {
        let mut shapes = Vec::new();
        for measure in MEASURES {
            for radius in RADII {
                for aspect in ASPECTS {
                    shapes.push(CenteredShape::new(center, radius, aspect, measure));
                }
            }
        }
        shapes
    }

    #[test]
    fn circle_of_radius_three_with_square_cells() {
        let shape = CenteredShape::circle(UVec2::new(3, 3), 3.0, 1.0);
        assert_eq!(
            picture(shape, ShapeFill::Filled, 7, 7),
            [
                "  ###", " #####", "#######", "#######", "#######", " #####", "  ###"
            ]
        );
    }

    #[test]
    fn circle_of_radius_three_with_half_width_cells() {
        let shape = CenteredShape::circle(UVec2::new(3, 1), 3.0, 0.5);
        assert_eq!(
            picture(shape, ShapeFill::Filled, 7, 3),
            [" #####", "#######", " #####"]
        );
    }

    #[test]
    fn radius_zero_is_exactly_the_center_cell() {
        for measure in MEASURES {
            for aspect in [1.0, 0.5, 2.0] {
                let shape = CenteredShape::new(UVec2::new(5, 6), 0.0, aspect, measure);
                for fill in [ShapeFill::Filled, ShapeFill::Outlined] {
                    let cells: Vec<UVec2> = shape_cells(shape, fill).collect();
                    assert_eq!(cells, [UVec2::new(5, 6)]);
                }
            }
        }
    }

    #[test]
    fn manhattan_makes_a_diamond_and_chebyshev_a_square() {
        let center = UVec2::new(2, 2);
        let diamond = CenteredShape::new(center, 2.0, 1.0, DistanceMeasure::Manhattan);
        assert_eq!(
            picture(diamond, ShapeFill::Filled, 5, 5),
            ["  #", " ###", "#####", " ###", "  #"]
        );
        let square = CenteredShape::new(center, 2.0, 1.0, DistanceMeasure::Chebyshev);
        assert_eq!(
            picture(square, ShapeFill::Filled, 5, 5),
            ["#####", "#####", "#####", "#####", "#####"]
        );
        assert_eq!(cell_set(square, ShapeFill::Filled).len(), 25);
    }

    #[test]
    fn shapes_are_mirror_symmetric() {
        let center = UVec2::new(20, 20);
        for shape in every_test_shape(center) {
            for fill in [ShapeFill::Filled, ShapeFill::Outlined] {
                let cells = cell_set(shape, fill);
                for cell in &cells {
                    let left_right = UVec2::new(2 * center.x - cell.x, cell.y);
                    let top_bottom = UVec2::new(cell.x, 2 * center.y - cell.y);
                    assert!(cells.contains(&left_right), "{shape:?} {fill:?} {cell}");
                    assert!(cells.contains(&top_bottom), "{shape:?} {fill:?} {cell}");
                }
            }
        }
    }

    #[test]
    fn outline_is_part_of_the_filled_shape_and_the_rest_is_surrounded() {
        for shape in every_test_shape(UVec2::new(20, 20)) {
            let filled = cell_set(shape, ShapeFill::Filled);
            let outline = cell_set(shape, ShapeFill::Outlined);
            assert!(outline.is_subset(&filled), "{shape:?}");
            for cell in filled.difference(&outline) {
                for neighbor in [
                    UVec2::new(cell.x - 1, cell.y),
                    UVec2::new(cell.x + 1, cell.y),
                    UVec2::new(cell.x, cell.y - 1),
                    UVec2::new(cell.x, cell.y + 1),
                ] {
                    assert!(shape.contains(neighbor), "{shape:?} {cell}");
                }
            }
        }
    }

    #[test]
    fn outline_ring_is_connected() {
        for shape in every_test_shape(UVec2::new(20, 20)) {
            let outline = cell_set(shape, ShapeFill::Outlined);
            assert!(!outline.is_empty(), "{shape:?}");
            assert!(is_connected(&outline), "{shape:?}");
        }
    }

    #[test]
    fn outlined_circle_has_a_hollow_middle() {
        let shape = CenteredShape::circle(UVec2::new(3, 3), 3.0, 1.0);
        assert_eq!(
            picture(shape, ShapeFill::Outlined, 7, 7),
            [
                "  ###", " #   #", "#     #", "#     #", "#     #", " #   #", "  ###"
            ]
        );
    }

    #[test]
    fn bad_input_gives_no_cells() {
        let center = UVec2::new(4, 4);
        let bad_shapes = [
            CenteredShape::circle(center, f32::NAN, 1.0),
            CenteredShape::circle(center, -1.0, 1.0),
            CenteredShape::circle(center, f32::NEG_INFINITY, 1.0),
            CenteredShape::circle(center, 3.0, 0.0),
            CenteredShape::circle(center, 3.0, -0.5),
            CenteredShape::circle(center, 3.0, f32::NAN),
            CenteredShape::circle(center, 3.0, f32::INFINITY),
            CenteredShape::circle(center, f32::INFINITY, f32::INFINITY),
        ];
        for shape in bad_shapes {
            assert!(!shape.contains(center), "{shape:?}");
            for fill in [ShapeFill::Filled, ShapeFill::Outlined] {
                assert_eq!(shape_cells(shape, fill).count(), 0, "{shape:?}");
            }
        }
    }

    #[test]
    fn center_at_the_origin_skips_negative_cells_and_keeps_column_zero_open() {
        let shape = CenteredShape::circle(UVec2::ZERO, 3.0, 1.0);
        let filled = cell_set(shape, ShapeFill::Filled);
        assert!(filled.iter().all(|cell| cell.x <= 3 && cell.y <= 3));
        assert!(filled.contains(&UVec2::ZERO));
        assert!(filled.contains(&UVec2::new(3, 0)));
        let outline = cell_set(shape, ShapeFill::Outlined);
        for row in 0..3 {
            assert!(filled.contains(&UVec2::new(0, row)));
            assert!(!outline.contains(&UVec2::new(0, row)), "row {row}");
        }
        assert!(outline.contains(&UVec2::new(0, 3)));
    }

    #[test]
    fn cells_come_in_rows_from_top_to_bottom_and_left_to_right() {
        for shape in every_test_shape(UVec2::new(9, 9)) {
            let order: Vec<(u32, u32)> = shape_cells(shape, ShapeFill::Filled)
                .map(|cell| (cell.y, cell.x))
                .collect();
            assert!(order.windows(2).all(|pair| pair[0] < pair[1]), "{shape:?}");
        }
    }

    #[test]
    fn shapes_at_the_largest_coordinates_do_not_overflow() {
        let corner = UVec2::MAX;
        let shape = CenteredShape::circle(corner, 2.0, 1.0);
        let cells = cell_set(shape, ShapeFill::Filled);
        assert!(cells.contains(&corner));
        assert!(cells.iter().all(|cell| cell.x >= u32::MAX - 2));
        let first_outline_cell = shape_cells(shape, ShapeFill::Outlined).next();
        assert_eq!(
            first_outline_cell,
            Some(UVec2::new(u32::MAX - 1, u32::MAX - 2))
        );
    }

    fn blank_canvas(width: u32, height: u32) -> GridCanvas {
        GridCanvas::new(width, height, Cell::default())
    }

    fn star() -> Cell {
        Cell::new('*', Color::WHITE, Color::BLACK)
    }

    fn star_positions(canvas: &GridCanvas) -> HashSet<UVec2> {
        let mut positions = HashSet::new();
        for y in 0..canvas.height() {
            for x in 0..canvas.width() {
                if canvas.get(x, y).is_some_and(|cell| cell.glyph == '*') {
                    positions.insert(UVec2::new(x, y));
                }
            }
        }
        positions
    }

    #[test]
    fn draw_shape_clips_at_every_grid_edge() {
        let centers = [
            UVec2::new(0, 0),
            UVec2::new(5, 0),
            UVec2::new(0, 3),
            UVec2::new(5, 3),
            UVec2::new(3, 0),
            UVec2::new(3, 3),
            UVec2::new(0, 2),
            UVec2::new(5, 2),
            UVec2::new(7, 1),
            UVec2::new(2, 6),
            UVec2::new(100, 100),
        ];
        for center in centers {
            for fill in [ShapeFill::Filled, ShapeFill::Outlined] {
                let shape = CenteredShape::circle(center, 2.0, 1.0);
                let mut canvas = blank_canvas(6, 4);
                canvas.draw_shape(shape, fill, star());
                let expected: HashSet<UVec2> = shape_cells(shape, fill)
                    .filter(|cell| cell.x < 6 && cell.y < 4)
                    .collect();
                assert_eq!(star_positions(&canvas), expected, "{center} {fill:?}");
            }
        }
        let mut corner = blank_canvas(6, 4);
        corner.draw_shape(
            CenteredShape::circle(UVec2::ZERO, 1.0, 1.0),
            ShapeFill::Filled,
            star(),
        );
        assert_eq!(star_positions(&corner).len(), 4);
    }

    #[test]
    fn draw_shape_overwrites_what_is_already_in_the_cells() {
        let mut canvas = GridCanvas::new(3, 1, Cell::new('─', Color::WHITE, Color::BLACK));
        let shape = CenteredShape::new(UVec2::new(1, 0), 1.0, 1.0, DistanceMeasure::Chebyshev);
        canvas.draw_shape(shape, ShapeFill::Filled, star());
        assert_eq!(star_positions(&canvas).len(), 3);
    }

    #[test]
    fn draw_shape_with_a_huge_or_infinite_radius_finishes_and_fills_the_grid() {
        for radius in [1.0e30, f32::MAX, f32::INFINITY] {
            for center in [UVec2::new(3, 2), UVec2::ZERO, UVec2::MAX] {
                let shape = CenteredShape::circle(center, radius, 0.5);
                let mut filled = blank_canvas(6, 4);
                filled.draw_shape(shape, ShapeFill::Filled, star());
                assert_eq!(star_positions(&filled).len(), 24, "{radius} at {center}");
                let mut outlined = blank_canvas(6, 4);
                outlined.draw_shape(shape, ShapeFill::Outlined, star());
                assert!(star_positions(&outlined).is_empty());
            }
        }
    }

    #[test]
    fn draw_shape_on_an_empty_grid_does_nothing() {
        let mut canvas = blank_canvas(0, 0);
        canvas.draw_shape(
            CenteredShape::circle(UVec2::ZERO, f32::INFINITY, 1.0),
            ShapeFill::Filled,
            star(),
        );
        assert_eq!(canvas.width(), 0);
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
                let diamond =
                    CenteredShape::new(UVec2::new(2, 1), 1.0, 1.0, DistanceMeasure::Manhattan);
                let faraway = CenteredShape::circle(UVec2::new(40, 40), 3.0, 1.0);
                for mut writer in &mut writers {
                    writer.draw_shape(diamond, ShapeFill::Filled, star());
                    writer.draw_shape(diamond, ShapeFill::Filled, star());
                    writer.draw_shape(faraway, ShapeFill::Filled, star());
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
