//! Straight lines between two cells, and distances between cells.
//!
//! [`line_cells`] walks the cells of a line lazily and is the base of
//! [`DrawTarget::draw_line`](super::DrawTarget::draw_line). [`DistanceMeasure`] compares cells by
//! the three common grid metrics. Positions are signed, so lines and distances may lie partly or
//! wholly outside a grid.

use std::ops::Range;

use bevy::prelude::*;

/// How a line moves from one cell to the next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineSteps {
    /// Bresenham style: a step may move diagonally, so consecutive cells share an edge or just a
    /// corner (8-connected). A line has `max(|x difference|, |y difference|) + 1` cells.
    WithDiagonals,
    /// Every step moves only horizontally or only vertically, so consecutive cells share an edge
    /// (4-connected). A line has `|x difference| + |y difference| + 1` cells.
    ///
    /// Where the ideal line passes exactly through a cell corner, the walk steps horizontally
    /// first and vertically second. That rule is defined on the walk from the endpoint with the
    /// smaller `x` (the smaller `y` when the `x` values are equal), so both directions of one line
    /// give the same cells.
    SidesOnly,
}

/// The cells of a line, in order, from [`line_cells`].
///
/// Walks lazily and from both ends, so `.rev()` works. It never builds the whole line in memory.
#[derive(Clone, Debug)]
pub struct LineCells {
    /// The endpoint the line is computed from: the lexicographically smaller one by (x, y).
    canonical_start: IVec2,
    /// Whether `y` grows while walking from `canonical_start` to the other endpoint.
    ascending: bool,
    steps: LineSteps,
    /// Whether the caller's start is the canonical end, so cells come out backwards.
    reversed: bool,
    total: u64,
    horizontal_distance: u64,
    vertical_distance: u64,
    remaining: Range<u64>,
}

/// Walks the cells of the line from `start` to `end`, both endpoints included.
///
/// `start == end` gives exactly one cell. The cells of `line_cells(a, b, steps)` are the same as
/// those of `line_cells(b, a, steps)`, in reverse order. Works for any `i32` endpoints, including
/// `i32::MIN` and `i32::MAX`, without overflow or panic. Every cell is computed from its index, so
/// walking costs nothing up front and `.rev()` is as cheap as walking forward.
pub fn line_cells(start: IVec2, end: IVec2, steps: LineSteps) -> LineCells {
    let reversed = (start.x, start.y) > (end.x, end.y);
    let (canonical_start, canonical_end) = if reversed { (end, start) } else { (start, end) };
    let horizontal_distance = u64::from(canonical_end.x.abs_diff(canonical_start.x));
    let vertical_distance = u64::from(canonical_start.y.abs_diff(canonical_end.y));
    let total = match steps {
        LineSteps::WithDiagonals => horizontal_distance.max(vertical_distance) + 1,
        LineSteps::SidesOnly => horizontal_distance + vertical_distance + 1,
    };
    LineCells {
        canonical_start,
        ascending: canonical_end.y >= canonical_start.y,
        steps,
        reversed,
        total,
        horizontal_distance,
        vertical_distance,
        remaining: 0..total,
    }
}

impl LineCells {
    /// The cell at `output_index` counted from the caller's start.
    fn cell_at(&self, output_index: u64) -> IVec2 {
        let path_index = if self.reversed {
            self.total - 1 - output_index
        } else {
            output_index
        };
        let (across, down) = match self.steps {
            LineSteps::WithDiagonals => {
                diagonal_offsets(self.horizontal_distance, self.vertical_distance, path_index)
            }
            LineSteps::SidesOnly => {
                side_offsets(self.horizontal_distance, self.vertical_distance, path_index)
            }
        };
        let x = i64::from(self.canonical_start.x) + across.cast_signed();
        let start_y = i64::from(self.canonical_start.y);
        let y = if self.ascending {
            start_y + down.cast_signed()
        } else {
            start_y - down.cast_signed()
        };
        // The offsets never pass the other endpoint, so both coordinates fit in `i32`.
        IVec2::new(x as i32, y as i32)
    }

    /// Narrows the remaining cells to those inside a `width` by `height` grid.
    ///
    /// Along the walk each coordinate only moves one way, so "coordinate inside the grid" holds
    /// on one contiguous run of indices per axis, and the cells inside the grid are the overlap
    /// of the two runs. Binary searches find the ends of each run, so the cost does not depend on
    /// how far the line reaches outside the grid. When there is no overlap, no cells remain.
    pub(super) fn skip_to_inside(&mut self, width: u32, height: u32) {
        let columns = self.indices_inside(width, |cell| cell.x, !self.reversed);
        let rows = self.indices_inside(height, |cell| cell.y, self.ascending != self.reversed);
        let first = self.remaining.start.max(columns.start).max(rows.start);
        let end = self.remaining.end.min(columns.end).min(rows.end);
        self.remaining = first.min(end)..end;
    }

    /// The run of remaining indices whose coordinate lies in `0..limit`. `grows` tells whether
    /// the coordinate moves up along the walk (a constant coordinate counts as growing).
    fn indices_inside(
        &self,
        limit: u32,
        coordinate: impl Fn(IVec2) -> i32,
        grows: bool,
    ) -> Range<u64> {
        let limit = i64::from(limit);
        let value = |index: u64| i64::from(coordinate(self.cell_at(index)));
        if grows {
            let first = self.first_index_where(|index| value(index) >= 0);
            let end = self.first_index_where(|index| value(index) >= limit);
            first..end
        } else {
            let first = self.first_index_where(|index| value(index) < limit);
            let end = self.first_index_where(|index| value(index) < 0);
            first..end
        }
    }

    /// The first remaining index for which `predicate` holds, or the end of the remaining range
    /// when there is none. The predicate must be false before it is true along the walk.
    fn first_index_where(&self, predicate: impl Fn(u64) -> bool) -> u64 {
        let mut low = self.remaining.start;
        let mut high = self.remaining.end;
        while low < high {
            let middle = low + (high - low) / 2;
            if predicate(middle) {
                high = middle;
            } else {
                low = middle + 1;
            }
        }
        low
    }
}

impl Iterator for LineCells {
    type Item = IVec2;

    fn next(&mut self) -> Option<IVec2> {
        let index = self.remaining.next()?;
        Some(self.cell_at(index))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let length = self.remaining.end - self.remaining.start;
        usize::try_from(length).map_or((usize::MAX, None), |exact| (exact, Some(exact)))
    }
}

impl DoubleEndedIterator for LineCells {
    fn next_back(&mut self) -> Option<IVec2> {
        let index = self.remaining.next_back()?;
        Some(self.cell_at(index))
    }
}

/// `round(index * numerator / denominator)` with halves rounded up. `denominator` must not be 0.
fn rounded_ratio(index: u64, numerator: u64, denominator: u64) -> u64 {
    let scaled = 2 * u128::from(index) * u128::from(numerator) + u128::from(denominator);
    (scaled / (2 * u128::from(denominator))) as u64
}

/// Offsets from the canonical start after `index` Bresenham steps. The longer axis advances one
/// cell per step and the shorter axis follows the rounded ratio.
fn diagonal_offsets(horizontal: u64, vertical: u64, index: u64) -> (u64, u64) {
    let longest = horizontal.max(vertical);
    if longest == 0 {
        return (0, 0);
    }
    let shorter_offset = rounded_ratio(index, horizontal.min(vertical), longest);
    if horizontal >= vertical {
        (index, shorter_offset)
    } else {
        (shorter_offset, index)
    }
}

/// Offsets from the canonical start after `index` side steps.
fn side_offsets(horizontal: u64, vertical: u64, index: u64) -> (u64, u64) {
    let horizontal_steps = horizontal_steps_before(horizontal, vertical, index);
    (horizontal_steps, index - horizontal_steps)
}

/// The index of the step that is the `horizontal_number`-th (counted from 0) horizontal step.
///
/// The walk steps horizontally when `(2 * done_horizontal + 1) * vertical` is at most
/// `(2 * done_vertical + 1) * horizontal`, so a tie goes to the horizontal step. Solving that for
/// the number of vertical steps done before the horizontal step gives a closed form.
fn horizontal_step_index(horizontal: u64, vertical: u64, horizontal_number: u64) -> u64 {
    let numerator =
        i128::from(2 * horizontal_number + 1) * i128::from(vertical) - i128::from(horizontal);
    let vertical_before = if numerator <= 0 {
        0
    } else {
        let denominator = 2 * i128::from(horizontal);
        ((numerator + denominator - 1) / denominator) as u64
    };
    horizontal_number + vertical_before
}

/// How many of the first `steps_taken` side steps are horizontal. The index of the horizontal
/// steps grows with their number, so a binary search finds the count.
fn horizontal_steps_before(horizontal: u64, vertical: u64, steps_taken: u64) -> u64 {
    let mut low = 0;
    let mut high = horizontal;
    while low < high {
        let middle = low + (high - low) / 2;
        if horizontal_step_index(horizontal, vertical, middle) < steps_taken {
            low = middle + 1;
        } else {
            high = middle;
        }
    }
    low
}

/// A way to measure how far apart two cells are.
///
/// Values are in cells and ignore the cell aspect ratio (terminal cells are usually taller than
/// wide). They are `f32`, so whole numbers above about 16 million are rounded.
///
/// For "all cells within distance `r` of a center", each measure makes a different shape:
/// [`Euclidean`](Self::Euclidean) a circle, [`Manhattan`](Self::Manhattan) a diamond, and
/// [`Chebyshev`](Self::Chebyshev) a square.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq)]
pub enum DistanceMeasure {
    /// Straight-line distance, `sqrt(x difference squared + y difference squared)`. Cells within
    /// a distance form a circle.
    Euclidean,
    /// `|x difference| + |y difference|`, the steps needed when moving only along sides. Cells
    /// within a distance form a diamond.
    Manhattan,
    /// The larger of `|x difference|` and `|y difference|`, the steps needed when diagonal moves
    /// are allowed. Cells within a distance form a square.
    Chebyshev,
}

impl DistanceMeasure {
    /// The distance between cells `first` and `second` under this measure.
    ///
    /// Symmetric, and 0.0 for equal cells. Differences are computed without overflow for any
    /// `i32` coordinates (including `i32::MIN` and `i32::MAX`) and converted to `f32` last.
    pub fn between(self, first: IVec2, second: IVec2) -> f32 {
        let horizontal = f64::from(first.x.abs_diff(second.x));
        let vertical = f64::from(first.y.abs_diff(second.y));
        self.of_differences(horizontal, vertical) as f32
    }

    /// The distance for non-negative horizontal and vertical differences. Shared with
    /// [`CenteredShape`](super::CenteredShape) and [`FittedShape`](super::FittedShape) so that
    /// distances and shapes agree.
    pub(super) fn of_differences(self, horizontal: f64, vertical: f64) -> f64 {
        match self {
            Self::Euclidean => horizontal.hypot(vertical),
            Self::Manhattan => horizontal + vertical,
            Self::Chebyshev => horizontal.max(vertical),
        }
    }
}

#[cfg(test)]
mod tests {
    use bevy::ecs::system::RunSystemOnce;

    use super::*;
    use crate::terminal::{
        DrawTarget,
        grid::{Cell, DirtyCells, GridCanvas, GridWriter, PendingCells, TerminalGrid},
        paint::CellPaint,
    };

    const BOTH_STEPS: [LineSteps; 2] = [LineSteps::WithDiagonals, LineSteps::SidesOnly];

    fn walk(start: (i32, i32), end: (i32, i32), steps: LineSteps) -> Vec<(i32, i32)> {
        line_cells(
            IVec2::new(start.0, start.1),
            IVec2::new(end.0, end.1),
            steps,
        )
        .map(|cell| (cell.x, cell.y))
        .collect()
    }

    fn reversed_copy(cells: &[(i32, i32)]) -> Vec<(i32, i32)> {
        cells.iter().rev().copied().collect()
    }

    fn assert_close(actual: f32, expected: f32) {
        assert!(
            (actual - expected).abs() < 1e-3,
            "{actual} is not close to {expected}"
        );
    }

    #[test]
    fn horizontal_and_vertical_lines_include_both_endpoints() {
        for steps in BOTH_STEPS {
            assert_eq!(
                walk((1, 2), (4, 2), steps),
                [(1, 2), (2, 2), (3, 2), (4, 2)]
            );
            assert_eq!(
                walk((4, 2), (1, 2), steps),
                [(4, 2), (3, 2), (2, 2), (1, 2)]
            );
            assert_eq!(walk((3, 0), (3, 2), steps), [(3, 0), (3, 1), (3, 2)]);
            assert_eq!(walk((3, 2), (3, 0), steps), [(3, 2), (3, 1), (3, 0)]);
        }
    }

    #[test]
    fn forty_five_degree_lines_with_diagonals_go_corner_to_corner() {
        let steps = LineSteps::WithDiagonals;
        assert_eq!(
            walk((0, 0), (3, 3), steps),
            [(0, 0), (1, 1), (2, 2), (3, 3)]
        );
        assert_eq!(
            walk((3, 3), (0, 0), steps),
            [(3, 3), (2, 2), (1, 1), (0, 0)]
        );
        assert_eq!(
            walk((0, 3), (3, 0), steps),
            [(0, 3), (1, 2), (2, 1), (3, 0)]
        );
        assert_eq!(
            walk((3, 0), (0, 3), steps),
            [(3, 0), (2, 1), (1, 2), (0, 3)]
        );
    }

    #[test]
    fn shallow_and_steep_lines_with_diagonals_in_all_four_directions() {
        let steps = LineSteps::WithDiagonals;
        let shallow_down = [(0, 0), (1, 0), (2, 1), (3, 1), (4, 2), (5, 2)];
        let shallow_up = [(0, 2), (1, 2), (2, 1), (3, 1), (4, 0), (5, 0)];
        let steep_down = [(0, 0), (0, 1), (1, 2), (1, 3), (2, 4), (2, 5)];
        let steep_up = [(0, 5), (0, 4), (1, 3), (1, 2), (2, 1), (2, 0)];
        assert_eq!(walk((0, 0), (5, 2), steps), shallow_down);
        assert_eq!(walk((5, 2), (0, 0), steps), reversed_copy(&shallow_down));
        assert_eq!(walk((0, 2), (5, 0), steps), shallow_up);
        assert_eq!(walk((5, 0), (0, 2), steps), reversed_copy(&shallow_up));
        assert_eq!(walk((0, 0), (2, 5), steps), steep_down);
        assert_eq!(walk((2, 5), (0, 0), steps), reversed_copy(&steep_down));
        assert_eq!(walk((0, 5), (2, 0), steps), steep_up);
        assert_eq!(walk((2, 0), (0, 5), steps), reversed_copy(&steep_up));
    }

    #[test]
    fn sides_only_shallow_and_steep_lines_follow_the_ideal_line() {
        let steps = LineSteps::SidesOnly;
        assert_eq!(
            walk((0, 0), (5, 2), steps),
            [
                (0, 0),
                (1, 0),
                (1, 1),
                (2, 1),
                (3, 1),
                (4, 1),
                (4, 2),
                (5, 2)
            ]
        );
        assert_eq!(
            walk((0, 6), (3, 0), steps),
            [
                (0, 6),
                (0, 5),
                (1, 5),
                (1, 4),
                (1, 3),
                (2, 3),
                (2, 2),
                (2, 1),
                (3, 1),
                (3, 0)
            ]
        );
    }

    #[test]
    fn a_single_point_line_is_one_cell() {
        for steps in BOTH_STEPS {
            assert_eq!(walk((7, 9), (7, 9), steps), [(7, 9)]);
            assert_eq!(walk((0, 0), (0, 0), steps), [(0, 0)]);
            assert_eq!(
                walk((i32::MAX, i32::MAX), (i32::MAX, i32::MAX), steps),
                [(i32::MAX, i32::MAX)]
            );
            assert_eq!(
                walk((i32::MIN, i32::MIN), (i32::MIN, i32::MIN), steps),
                [(i32::MIN, i32::MIN)]
            );
            assert_eq!(walk((-4, -9), (-4, -9), steps), [(-4, -9)]);
        }
    }

    #[test]
    fn lines_through_negative_positions_follow_the_same_rules() {
        let steps = LineSteps::WithDiagonals;
        assert_eq!(
            walk((-2, -1), (3, 1), steps),
            [(-2, -1), (-1, -1), (0, 0), (1, 0), (2, 1), (3, 1)]
        );
        assert_eq!(
            walk((-3, -3), (0, 0), steps),
            [(-3, -3), (-2, -2), (-1, -1), (0, 0)]
        );
        assert_eq!(
            walk((0, -2), (-5, -2), LineSteps::SidesOnly),
            [(0, -2), (-1, -2), (-2, -2), (-3, -2), (-4, -2), (-5, -2)]
        );
    }

    #[test]
    fn sides_only_corner_ties_step_horizontally_first_from_the_smaller_x() {
        let steps = LineSteps::SidesOnly;
        assert_eq!(
            walk((0, 0), (2, 2), steps),
            [(0, 0), (1, 0), (1, 1), (2, 1), (2, 2)]
        );
        assert_eq!(
            walk((0, 2), (2, 0), steps),
            [(0, 2), (1, 2), (1, 1), (2, 1), (2, 0)]
        );
        assert_eq!(
            walk((2, 0), (0, 2), steps),
            [(2, 0), (2, 1), (1, 1), (1, 2), (0, 2)]
        );
        assert_eq!(
            walk((0, 0), (12, 4), steps)[..5],
            [(0, 0), (1, 0), (2, 0), (2, 1), (3, 1)]
        );
    }

    #[test]
    fn line_lengths_match_the_step_style() {
        for start_x in -3..3i32 {
            for start_y in -3..3i32 {
                for end_x in -3..3i32 {
                    for end_y in -3..3i32 {
                        let start = (start_x, start_y);
                        let end = (end_x, end_y);
                        let horizontal = start_x.abs_diff(end_x) as usize;
                        let vertical = start_y.abs_diff(end_y) as usize;
                        let with_diagonals = walk(start, end, LineSteps::WithDiagonals);
                        let sides_only = walk(start, end, LineSteps::SidesOnly);
                        assert_eq!(with_diagonals.len(), horizontal.max(vertical) + 1);
                        assert_eq!(sides_only.len(), horizontal + vertical + 1);
                        assert_eq!(with_diagonals.first(), Some(&start));
                        assert_eq!(with_diagonals.last(), Some(&end));
                        assert_eq!(sides_only.first(), Some(&start));
                        assert_eq!(sides_only.last(), Some(&end));
                    }
                }
            }
        }
    }

    #[test]
    fn steps_move_by_one_cell_and_sides_only_never_moves_diagonally() {
        for start_x in -3..3i32 {
            for start_y in -3..3i32 {
                for end_x in -3..3i32 {
                    for end_y in -3..3i32 {
                        let start = (start_x, start_y);
                        let end = (end_x, end_y);
                        for pair in walk(start, end, LineSteps::SidesOnly).windows(2) {
                            let horizontal = pair[0].0.abs_diff(pair[1].0);
                            let vertical = pair[0].1.abs_diff(pair[1].1);
                            assert_eq!(horizontal + vertical, 1, "{start:?} to {end:?}");
                        }
                        for pair in walk(start, end, LineSteps::WithDiagonals).windows(2) {
                            let horizontal = pair[0].0.abs_diff(pair[1].0);
                            let vertical = pair[0].1.abs_diff(pair[1].1);
                            assert!(horizontal <= 1 && vertical <= 1);
                            assert!(horizontal + vertical > 0);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn reversing_the_endpoints_gives_the_same_cells_reversed() {
        for steps in BOTH_STEPS {
            for start_x in -3..4i32 {
                for start_y in -3..4i32 {
                    for end_x in -3..4i32 {
                        for end_y in -3..4i32 {
                            let start = (start_x, start_y);
                            let end = (end_x, end_y);
                            assert_eq!(
                                walk(end, start, steps),
                                reversed_copy(&walk(start, end, steps)),
                                "{steps:?} {start:?} to {end:?}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn walking_from_the_back_matches_reversing_the_forward_walk() {
        for steps in BOTH_STEPS {
            let forward = walk((1, 7), (9, 2), steps);
            let backward: Vec<(i32, i32)> = line_cells(IVec2::new(1, 7), IVec2::new(9, 2), steps)
                .rev()
                .map(|cell| (cell.x, cell.y))
                .collect();
            assert_eq!(backward, reversed_copy(&forward));
        }
    }

    #[test]
    fn huge_endpoints_do_not_overflow_or_panic() {
        let corner = IVec2::MAX;
        let diagonal_start: Vec<IVec2> = line_cells(IVec2::ZERO, corner, LineSteps::WithDiagonals)
            .take(3)
            .collect();
        assert_eq!(
            diagonal_start,
            [IVec2::new(0, 0), IVec2::new(1, 1), IVec2::new(2, 2)]
        );
        let sides_start: Vec<IVec2> = line_cells(IVec2::ZERO, corner, LineSteps::SidesOnly)
            .take(3)
            .collect();
        assert_eq!(
            sides_start,
            [IVec2::new(0, 0), IVec2::new(1, 0), IVec2::new(1, 1)]
        );
        for steps in BOTH_STEPS {
            assert_eq!(
                line_cells(IVec2::ZERO, corner, steps).next_back(),
                Some(corner)
            );
            assert_eq!(line_cells(corner, IVec2::ZERO, steps).next(), Some(corner));
            let anti_diagonal = line_cells(IVec2::new(0, i32::MAX), IVec2::new(i32::MAX, 0), steps)
                .take(2)
                .count();
            assert_eq!(anti_diagonal, 2);
            let mut long_horizontal = line_cells(IVec2::ZERO, IVec2::new(i32::MAX, 0), steps);
            assert_eq!(long_horizontal.next_back(), Some(IVec2::new(i32::MAX, 0)));
            assert_eq!(
                long_horizontal.next_back(),
                Some(IVec2::new(i32::MAX - 1, 0))
            );
        }
    }

    #[test]
    fn lines_across_the_whole_signed_range_do_not_overflow_or_panic() {
        let (smallest, largest) = (IVec2::MIN, IVec2::MAX);
        for steps in BOTH_STEPS {
            assert_eq!(line_cells(smallest, largest, steps).next(), Some(smallest));
            assert_eq!(
                line_cells(smallest, largest, steps).next_back(),
                Some(largest)
            );
            assert_eq!(line_cells(largest, smallest, steps).next(), Some(largest));
            assert_eq!(
                line_cells(largest, smallest, steps).next_back(),
                Some(smallest)
            );
            let across = IVec2::new(i32::MIN, 0);
            let mut long_horizontal = line_cells(across, IVec2::new(i32::MAX, 0), steps);
            assert_eq!(long_horizontal.next(), Some(across));
            assert_eq!(long_horizontal.next_back(), Some(IVec2::new(i32::MAX, 0)));
        }
        let middle: Vec<IVec2> = line_cells(smallest, largest, LineSteps::WithDiagonals)
            .skip(1)
            .take(2)
            .collect();
        assert_eq!(
            middle,
            [
                IVec2::new(i32::MIN + 1, i32::MIN + 1),
                IVec2::new(i32::MIN + 2, i32::MIN + 2)
            ]
        );
    }

    fn blank_canvas(width: u32, height: u32) -> GridCanvas {
        GridCanvas::new(width, height, Cell::default())
    }

    fn row_text(canvas: &GridCanvas, y: u32) -> String {
        (0..canvas.width())
            .map(|x| {
                canvas
                    .get(IVec2::new(x.cast_signed(), y.cast_signed()))
                    .map_or('?', |cell| cell.glyph())
            })
            .collect()
    }

    const STAR_CELL: Cell = Cell::new('*', Color::WHITE, Color::BLACK);
    const STAR_PAINT: CellPaint = CellPaint::new(Color::WHITE, Color::BLACK);

    fn count_stars(canvas: &GridCanvas) -> usize {
        (0..canvas.height())
            .map(|y| row_text(canvas, y).matches('*').count())
            .sum()
    }

    #[test]
    fn draw_line_writes_every_line_cell_into_the_canvas() {
        let mut canvas = blank_canvas(6, 3);
        canvas.draw_line(
            IVec2::new(0, 0),
            IVec2::new(5, 2),
            LineSteps::WithDiagonals,
            '*',
            STAR_PAINT,
        );
        assert_eq!(row_text(&canvas, 0), "**    ");
        assert_eq!(row_text(&canvas, 1), "  **  ");
        assert_eq!(row_text(&canvas, 2), "    **");
    }

    #[test]
    fn draw_line_overwrites_what_is_already_in_the_cells() {
        let mut canvas = GridCanvas::new(3, 1, Cell::new('─', Color::WHITE, Color::BLACK));
        canvas.draw_line(
            IVec2::new(0, 0),
            IVec2::new(2, 0),
            LineSteps::SidesOnly,
            '*',
            STAR_PAINT,
        );
        assert_eq!(row_text(&canvas, 0), "***");
    }

    #[test]
    fn draw_line_clips_lines_that_leave_or_enter_the_grid() {
        let mut leaving = blank_canvas(4, 3);
        leaving.draw_line(
            IVec2::new(2, 1),
            IVec2::new(9, 1),
            LineSteps::SidesOnly,
            '*',
            STAR_PAINT,
        );
        assert_eq!(row_text(&leaving, 1), "  **");
        let mut diagonal = blank_canvas(4, 3);
        diagonal.draw_line(
            IVec2::new(0, 0),
            IVec2::new(7, 7),
            LineSteps::WithDiagonals,
            '*',
            STAR_PAINT,
        );
        assert_eq!(row_text(&diagonal, 0), "*   ");
        assert_eq!(row_text(&diagonal, 1), " *  ");
        assert_eq!(row_text(&diagonal, 2), "  * ");
        let mut entering = blank_canvas(4, 3);
        entering.draw_line(
            IVec2::new(7, 1),
            IVec2::new(0, 1),
            LineSteps::WithDiagonals,
            '*',
            STAR_PAINT,
        );
        assert_eq!(row_text(&entering, 1), "****");
    }

    #[test]
    fn draw_line_fully_outside_the_grid_draws_nothing() {
        for steps in BOTH_STEPS {
            let mut canvas = blank_canvas(4, 3);
            canvas.draw_line(
                IVec2::new(10, 10),
                IVec2::new(20, 20),
                steps,
                '*',
                STAR_PAINT,
            );
            canvas.draw_line(IVec2::new(0, 5), IVec2::new(5, 5), steps, '*', STAR_PAINT);
            canvas.draw_line(IVec2::new(5, 0), IVec2::new(5, 9), steps, '*', STAR_PAINT);
            canvas.draw_line(IVec2::MAX, IVec2::MAX, steps, '*', STAR_PAINT);
            assert_eq!(count_stars(&canvas), 0);
        }
    }

    #[test]
    fn draw_line_with_huge_endpoints_stops_once_it_leaves_the_grid() {
        let mut with_diagonals = blank_canvas(10, 10);
        with_diagonals.draw_line(
            IVec2::ZERO,
            IVec2::MAX,
            LineSteps::WithDiagonals,
            '*',
            STAR_PAINT,
        );
        assert_eq!(count_stars(&with_diagonals), 10);
        let mut sides_only = blank_canvas(10, 10);
        sides_only.draw_line(
            IVec2::ZERO,
            IVec2::MAX,
            LineSteps::SidesOnly,
            '*',
            STAR_PAINT,
        );
        assert_eq!(count_stars(&sides_only), 19);
        let mut across = blank_canvas(10, 10);
        across.draw_line(
            IVec2::new(0, 3),
            IVec2::new(i32::MAX, 3),
            LineSteps::WithDiagonals,
            '*',
            STAR_PAINT,
        );
        assert_eq!(row_text(&across, 3), "**********");
    }

    #[test]
    fn writer_draw_line_records_only_the_cells_that_changed() {
        let mut world = World::new();
        let grid = TerminalGrid::from(blank_canvas(8, 3));
        let entity = world.spawn(grid).id();
        world
            .get_mut::<DirtyCells>(entity)
            .expect("the require adds DirtyCells")
            .mark_clean();
        world
            .run_system_once(|mut writers: Query<GridWriter>| {
                for mut writer in &mut writers {
                    let steps = LineSteps::SidesOnly;
                    writer.draw_line(IVec2::new(1, 1), IVec2::new(3, 1), steps, '*', STAR_PAINT);
                    writer.draw_line(IVec2::new(1, 1), IVec2::new(3, 1), steps, '*', STAR_PAINT);
                    writer.draw_line(
                        IVec2::new(20, 20),
                        IVec2::new(30, 30),
                        steps,
                        '*',
                        STAR_PAINT,
                    );
                }
            })
            .expect("system runs");
        let dirty = world
            .get::<DirtyCells>(entity)
            .expect("grid has DirtyCells");
        assert_eq!(dirty.pending(), &PendingCells::Indices(vec![9, 10, 11]));
    }

    fn assert_draws_only_the_cells_inside(start: IVec2, end: IVec2, steps: LineSteps) {
        let mut canvas = blank_canvas(10, 10);
        canvas.draw_line(start, end, steps, '*', STAR_PAINT);
        let mut expected = blank_canvas(10, 10);
        for cell in line_cells(start, end, steps) {
            expected.set(cell, STAR_CELL);
        }
        for y in 0..10 {
            assert_eq!(
                row_text(&canvas, y),
                row_text(&expected, y),
                "{steps:?} {start} to {end}, row {y}"
            );
        }
    }

    #[test]
    fn draw_line_from_far_right_and_below_matches_filtering_the_whole_line() {
        for steps in BOTH_STEPS {
            assert_draws_only_the_cells_inside(IVec2::new(1000, 700), IVec2::ZERO, steps);
            assert_draws_only_the_cells_inside(IVec2::new(1000, 3), IVec2::new(2, 8), steps);
            assert_draws_only_the_cells_inside(IVec2::new(40, 900), IVec2::new(7, 1), steps);
        }
    }

    #[test]
    fn draw_line_entering_from_the_left_only_the_top_only_or_both() {
        for steps in BOTH_STEPS {
            assert_draws_only_the_cells_inside(IVec2::new(0, 5), IVec2::new(500, 2), steps);
            assert_draws_only_the_cells_inside(IVec2::new(4, 0), IVec2::new(6, 400), steps);
            assert_draws_only_the_cells_inside(IVec2::ZERO, IVec2::new(300, 200), steps);
            assert_draws_only_the_cells_inside(IVec2::new(500, 2), IVec2::new(0, 5), steps);
            assert_draws_only_the_cells_inside(IVec2::new(6, 400), IVec2::new(4, 0), steps);
            assert_draws_only_the_cells_inside(IVec2::new(300, 200), IVec2::ZERO, steps);
        }
    }

    #[test]
    fn draw_line_from_the_largest_corner_finishes_and_reaches_the_origin_cell() {
        for steps in BOTH_STEPS {
            let mut canvas = blank_canvas(10, 10);
            canvas.draw_line(IVec2::MAX, IVec2::ZERO, steps, '*', STAR_PAINT);
            assert_eq!(canvas.get(IVec2::ZERO).map(|cell| cell.glyph()), Some('*'));
            let expected_count = match steps {
                LineSteps::WithDiagonals => 10,
                LineSteps::SidesOnly => 19,
            };
            assert_eq!(count_stars(&canvas), expected_count);
        }
    }

    #[test]
    fn draw_line_passing_beside_the_grid_draws_nothing() {
        for steps in BOTH_STEPS {
            let mut canvas = blank_canvas(10, 10);
            canvas.draw_line(
                IVec2::new(1000, 20),
                IVec2::new(0, 12),
                steps,
                '*',
                STAR_PAINT,
            );
            canvas.draw_line(
                IVec2::new(20, 1000),
                IVec2::new(12, 0),
                steps,
                '*',
                STAR_PAINT,
            );
            canvas.draw_line(
                IVec2::new(1000, 1000),
                IVec2::new(11, 11),
                steps,
                '*',
                STAR_PAINT,
            );
            assert_eq!(count_stars(&canvas), 0, "{steps:?}");
        }
    }

    #[test]
    fn distances_have_the_known_values() {
        let origin = IVec2::new(0, 0);
        let target = IVec2::new(3, 4);
        assert_close(DistanceMeasure::Euclidean.between(origin, target), 5.0);
        assert_close(DistanceMeasure::Manhattan.between(origin, target), 7.0);
        assert_close(DistanceMeasure::Chebyshev.between(origin, target), 4.0);
    }

    #[test]
    fn distances_are_symmetric_and_zero_for_equal_cells() {
        let measures = [
            DistanceMeasure::Euclidean,
            DistanceMeasure::Manhattan,
            DistanceMeasure::Chebyshev,
        ];
        let first = IVec2::new(10, 2);
        let second = IVec2::new(4, 9);
        for measure in measures {
            assert_close(
                measure.between(first, second),
                measure.between(second, first),
            );
            assert_close(measure.between(first, first), 0.0);
        }
    }

    #[test]
    fn distances_survive_the_largest_coordinates() {
        let corner = IVec2::MAX;
        let euclidean = DistanceMeasure::Euclidean.between(IVec2::ZERO, corner);
        assert!(euclidean.is_finite() && euclidean > 3.0e9);
        let manhattan = DistanceMeasure::Manhattan.between(IVec2::ZERO, corner);
        assert!(manhattan.is_finite() && manhattan > 4.2e9);
        let chebyshev = DistanceMeasure::Chebyshev.between(corner, IVec2::ZERO);
        assert!((chebyshev - 2_147_483_647.0).abs() <= 256.0);
        assert_close(DistanceMeasure::Manhattan.between(corner, corner), 0.0);
        assert_close(
            DistanceMeasure::Manhattan.between(IVec2::MIN, IVec2::MIN),
            0.0,
        );
    }

    #[test]
    fn distances_span_the_whole_signed_range_without_overflow() {
        let (smallest, largest) = (IVec2::MIN, IVec2::MAX);
        let euclidean = DistanceMeasure::Euclidean.between(smallest, largest);
        assert!(euclidean.is_finite() && euclidean > 6.0e9);
        let manhattan = DistanceMeasure::Manhattan.between(largest, smallest);
        assert!(manhattan.is_finite() && manhattan > 8.5e9);
        let chebyshev = DistanceMeasure::Chebyshev.between(smallest, largest);
        assert!((chebyshev - 4_294_967_295.0).abs() <= 256.0);
    }

    #[test]
    fn distances_between_negative_cells_use_the_differences() {
        let first = IVec2::new(-3, -4);
        let second = IVec2::new(0, 0);
        assert_close(DistanceMeasure::Euclidean.between(first, second), 5.0);
        assert_close(DistanceMeasure::Manhattan.between(second, first), 7.0);
        assert_close(DistanceMeasure::Chebyshev.between(first, second), 4.0);
        let across_zero = DistanceMeasure::Manhattan.between(IVec2::new(-2, 5), IVec2::new(3, -1));
        assert_close(across_zero, 11.0);
    }

    #[test]
    fn draw_line_from_the_smallest_corner_runs_fast_and_draws_the_visible_cells() {
        for steps in BOTH_STEPS {
            let mut canvas = blank_canvas(10, 10);
            canvas.draw_line(IVec2::MIN, IVec2::new(9, 9), steps, '*', STAR_PAINT);
            assert_eq!(
                canvas.get(IVec2::new(9, 9)).map(|cell| cell.glyph()),
                Some('*')
            );
            let expected_count = match steps {
                LineSteps::WithDiagonals => 10,
                LineSteps::SidesOnly => 19,
            };
            assert_eq!(count_stars(&canvas), expected_count, "{steps:?}");
        }
        let mut across = blank_canvas(10, 10);
        across.draw_line(
            IVec2::new(i32::MIN, 3),
            IVec2::new(i32::MAX, 3),
            LineSteps::SidesOnly,
            '*',
            STAR_PAINT,
        );
        assert_eq!(row_text(&across, 3), "**********");
        assert_eq!(count_stars(&across), 10);
        let mut down = blank_canvas(10, 10);
        down.draw_line(
            IVec2::new(4, i32::MIN),
            IVec2::new(4, i32::MAX),
            LineSteps::WithDiagonals,
            '*',
            STAR_PAINT,
        );
        assert_eq!(count_stars(&down), 10);
    }

    #[test]
    fn draw_line_across_the_whole_signed_range_draws_only_the_cells_on_the_grid() {
        let mut through_the_corner = blank_canvas(10, 10);
        through_the_corner.draw_line(
            IVec2::MIN,
            IVec2::MAX,
            LineSteps::WithDiagonals,
            '*',
            STAR_PAINT,
        );
        assert_eq!(count_stars(&through_the_corner), 10);
        let mut above = blank_canvas(10, 10);
        above.draw_line(
            IVec2::new(i32::MIN, -100),
            IVec2::new(i32::MAX, -100),
            LineSteps::SidesOnly,
            '*',
            STAR_PAINT,
        );
        assert_eq!(count_stars(&above), 0);
    }

    #[test]
    fn draw_line_starting_left_of_or_above_the_grid_matches_filtering_the_whole_line() {
        for steps in BOTH_STEPS {
            assert_draws_only_the_cells_inside(IVec2::new(-20, -3), IVec2::new(15, 12), steps);
            assert_draws_only_the_cells_inside(IVec2::new(-500, 4), IVec2::new(9, 6), steps);
            assert_draws_only_the_cells_inside(IVec2::new(3, -400), IVec2::new(5, 9), steps);
            assert_draws_only_the_cells_inside(IVec2::new(-30, -30), IVec2::new(30, 30), steps);
            assert_draws_only_the_cells_inside(IVec2::new(15, 12), IVec2::new(-20, -3), steps);
            assert_draws_only_the_cells_inside(IVec2::new(9, 6), IVec2::new(-500, 4), steps);
            assert_draws_only_the_cells_inside(IVec2::new(5, 9), IVec2::new(3, -400), steps);
            assert_draws_only_the_cells_inside(IVec2::new(30, -30), IVec2::new(-30, 30), steps);
            assert_draws_only_the_cells_inside(IVec2::new(-30, 30), IVec2::new(30, -30), steps);
        }
    }

    #[test]
    fn draw_line_with_negative_endpoints_is_the_same_both_ways() {
        for steps in BOTH_STEPS {
            let mut forward = blank_canvas(10, 10);
            forward.draw_line(
                IVec2::new(-12, -7),
                IVec2::new(8, 9),
                steps,
                '*',
                STAR_PAINT,
            );
            let mut backward = blank_canvas(10, 10);
            backward.draw_line(
                IVec2::new(8, 9),
                IVec2::new(-12, -7),
                steps,
                '*',
                STAR_PAINT,
            );
            for y in 0..10 {
                assert_eq!(
                    row_text(&forward, y),
                    row_text(&backward, y),
                    "{steps:?} {y}"
                );
            }
            assert!(count_stars(&forward) > 0);
        }
    }

    #[test]
    fn draw_line_passing_beside_the_grid_on_the_left_or_top_draws_nothing() {
        for steps in BOTH_STEPS {
            let mut canvas = blank_canvas(10, 10);
            canvas.draw_line(
                IVec2::new(-20, 3),
                IVec2::new(-1, 3),
                steps,
                '*',
                STAR_PAINT,
            );
            canvas.draw_line(
                IVec2::new(3, -20),
                IVec2::new(3, -1),
                steps,
                '*',
                STAR_PAINT,
            );
            canvas.draw_line(
                IVec2::new(-1000, -1000),
                IVec2::new(-11, 5),
                steps,
                '*',
                STAR_PAINT,
            );
            canvas.draw_line(
                IVec2::new(-5, -1000),
                IVec2::new(500, -1),
                steps,
                '*',
                STAR_PAINT,
            );
            assert_eq!(count_stars(&canvas), 0, "{steps:?}");
        }
    }
}
