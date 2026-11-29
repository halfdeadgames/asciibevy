//! Drawing the Braille, square-font dot, quadrant, and octant glyphs at font load.
//!
//! Every font gets these glyphs drawn natively at its own cell size for the characters it lacks (see
//! `font.rs`), so a [`SubCellCanvas`](super::SubCellCanvas) stamps the same shapes in any font.
//!
//! # Layout of the dot areas
//!
//! A cell is cut into 2 columns of dot areas and 2 or 4 rows. Area edges sit at
//! `index * length / count` (integer division), so the areas always cover the whole cell, and when
//! the cell does not divide evenly the leftover pixels are spread: neighboring areas differ by at
//! most one pixel. Block glyphs fill their areas completely. Dot glyphs draw one dot inside each
//! area: the area minus a one-pixel margin on every side when it is at least 4 pixels wide and
//! high (no margin for smaller areas), then either the whole remainder (square) or the largest
//! circle that fits it, centered (round). An area that is only 1 pixel wide or high is filled.

use bevy::prelude::*;

use super::{
    glyph_sheet::DotShape,
    subcell::{SubCellGrid, SubCellMode, pattern_character},
};

const BYTES_PER_PIXEL: usize = 4;
/// The color of a drawn pixel: white with full alpha, so a cell's foreground color tints it.
const SET_PIXEL: [u8; BYTES_PER_PIXEL] = [255; BYTES_PER_PIXEL];
const DOT_MARGIN: u32 = 1;
/// An area must be at least this many pixels wide and high to get a margin around its dot.
const MINIMUM_SIDE_FOR_MARGIN: u32 = 4;

/// Every kind of generated glyph set with its grid and mode, in the order they are appended.
const GLYPH_SETS: [(SubCellGrid, SubCellMode); 4] = [
    (SubCellGrid::TwoByFour, SubCellMode::Dots),
    (SubCellGrid::TwoByTwo, SubCellMode::Dots),
    (SubCellGrid::TwoByTwo, SubCellMode::Blocks),
    (SubCellGrid::TwoByFour, SubCellMode::Blocks),
];

/// One glyph to draw: its character and the pattern of its dot areas.
#[derive(Clone, Copy, Debug)]
pub(crate) struct GeneratedGlyph {
    /// The character the glyph stands for.
    pub(crate) character: char,
    grid: SubCellGrid,
    mode: SubCellMode,
    /// Which dot areas are on, in row-major order (bit 0 top left).
    bits: u8,
}

/// Every generated glyph, in the order they are offered to a font: Braille (256), square-font dots
/// (16), quadrants (15), then octants (255). The space character is never included. A character
/// that appears twice, such as a quadrant that is also an octant, is offered twice; the caller
/// keeps the first.
pub(crate) fn generated_glyphs() -> impl Iterator<Item = GeneratedGlyph> {
    GLYPH_SETS
        .into_iter()
        .flat_map(|(grid, mode)| {
            let last_bits: u8 = match grid {
                SubCellGrid::TwoByTwo => 0x0F,
                SubCellGrid::TwoByFour => 0xFF,
            };
            (0..=last_bits).map(move |bits| GeneratedGlyph {
                character: pattern_character(grid, mode, bits),
                grid,
                mode,
                bits,
            })
        })
        .filter(|glyph| glyph.character != ' ')
}

impl GeneratedGlyph {
    /// The glyph's RGBA8 pixels for a cell of `cell_size`, row by row from the top: white with
    /// full alpha where drawn, fully transparent elsewhere.
    pub(crate) fn render(&self, cell_size: UVec2, dot_shape: DotShape) -> Vec<u8> {
        let mut pixels = vec![0; cell_size.x as usize * cell_size.y as usize * BYTES_PER_PIXEL];
        let divisions = self.grid.dots_per_cell();
        for bit in 0..divisions.x * divisions.y {
            if (self.bits >> bit) & 1 == 0 {
                continue;
            }
            let (column, row) = (bit % divisions.x, bit / divisions.x);
            let area = PixelArea::of_dot(cell_size, divisions, column, row);
            match self.mode {
                SubCellMode::Blocks => fill_area(&mut pixels, cell_size, area),
                SubCellMode::Dots => paint_dot(&mut pixels, cell_size, area, dot_shape),
            }
        }
        pixels
    }
}

/// A rectangle of pixels in a glyph, counted from its top-left pixel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PixelArea {
    left: u32,
    top: u32,
    width: u32,
    height: u32,
}

impl PixelArea {
    /// The area of the dot in `column` and `row` when the cell is cut into `divisions` areas.
    fn of_dot(cell_size: UVec2, divisions: UVec2, column: u32, row: u32) -> Self {
        let edge = |index: u32, length: u32, count: u32| index * length / count;
        let left = edge(column, cell_size.x, divisions.x);
        let top = edge(row, cell_size.y, divisions.y);
        Self {
            left,
            top,
            width: edge(column + 1, cell_size.x, divisions.x) - left,
            height: edge(row + 1, cell_size.y, divisions.y) - top,
        }
    }

    /// The area minus the dot margin, when the area is large enough for one.
    fn inside_margin(self) -> Self {
        if self.width < MINIMUM_SIDE_FOR_MARGIN || self.height < MINIMUM_SIDE_FOR_MARGIN {
            return self;
        }
        Self {
            left: self.left + DOT_MARGIN,
            top: self.top + DOT_MARGIN,
            width: self.width - 2 * DOT_MARGIN,
            height: self.height - 2 * DOT_MARGIN,
        }
    }
}

fn set_pixel(pixels: &mut [u8], cell_size: UVec2, x: u32, y: u32) {
    let start = (y as usize * cell_size.x as usize + x as usize) * BYTES_PER_PIXEL;
    pixels[start..start + BYTES_PER_PIXEL].copy_from_slice(&SET_PIXEL);
}

fn fill_area(pixels: &mut [u8], cell_size: UVec2, area: PixelArea) {
    for y in area.top..area.top + area.height {
        for x in area.left..area.left + area.width {
            set_pixel(pixels, cell_size, x, y);
        }
    }
}

fn paint_dot(pixels: &mut [u8], cell_size: UVec2, area: PixelArea, dot_shape: DotShape) {
    if area.width <= 1 || area.height <= 1 {
        fill_area(pixels, cell_size, area);
        return;
    }
    let inner = area.inside_margin();
    match dot_shape {
        DotShape::Square => fill_area(pixels, cell_size, inner),
        DotShape::Round => paint_circle(pixels, cell_size, inner),
    }
}

/// Draws the largest circle that fits `inner`, centered in it.
fn paint_circle(pixels: &mut [u8], cell_size: UVec2, inner: PixelArea) {
    let diameter = inner.width.min(inner.height);
    let left = inner.left + (inner.width - diameter) / 2;
    let top = inner.top + (inner.height - diameter) / 2;
    for offset_y in 0..diameter {
        for offset_x in 0..diameter {
            if circle_covers_pixel(diameter, offset_x, offset_y) {
                set_pixel(pixels, cell_size, left + offset_x, top + offset_y);
            }
        }
    }
}

/// Whether the center of the pixel at (`offset_x`, `offset_y`) lies inside the circle that fills a
/// `diameter` by `diameter` square. Works in doubled coordinates so no fractions are needed.
fn circle_covers_pixel(diameter: u32, offset_x: u32, offset_y: u32) -> bool {
    let diameter = i64::from(diameter);
    let from_center_x = 2 * i64::from(offset_x) + 1 - diameter;
    let from_center_y = 2 * i64::from(offset_y) + 1 - diameter;
    from_center_x * from_center_x + from_center_y * from_center_y <= diameter * diameter
}

#[cfg(test)]
mod tests {
    use super::*;

    const CELL_SIZES: [UVec2; 5] = [
        UVec2::new(8, 16),
        UVec2::new(16, 16),
        UVec2::new(5, 9),
        UVec2::new(12, 12),
        UVec2::new(16, 32),
    ];

    fn glyph(grid: SubCellGrid, mode: SubCellMode, bits: u8) -> GeneratedGlyph {
        GeneratedGlyph {
            character: pattern_character(grid, mode, bits),
            grid,
            mode,
            bits,
        }
    }

    fn is_set(pixels: &[u8], cell_size: UVec2, x: u32, y: u32) -> bool {
        let start = (y as usize * cell_size.x as usize + x as usize) * BYTES_PER_PIXEL;
        let pixel = &pixels[start..start + BYTES_PER_PIXEL];
        assert!(pixel == SET_PIXEL || pixel == [0; BYTES_PER_PIXEL]);
        pixel == SET_PIXEL
    }

    fn set_pixel_count(pixels: &[u8]) -> usize {
        pixels
            .chunks(BYTES_PER_PIXEL)
            .filter(|pixel| *pixel == SET_PIXEL)
            .count()
    }

    #[test]
    fn the_offered_glyphs_are_counted_and_never_a_space() {
        let glyphs: Vec<GeneratedGlyph> = generated_glyphs().collect();
        assert_eq!(glyphs.len(), 256 + 16 + 15 + 255);
        assert!(glyphs.iter().all(|glyph| glyph.character != ' '));
        assert_eq!(glyphs[0].character, '\u{2800}');
        assert_eq!(glyphs[256].character, '\u{F1000}');
    }

    #[test]
    fn dot_areas_cover_the_whole_cell_without_overlap() {
        for cell_size in CELL_SIZES {
            for divisions in [UVec2::new(2, 2), UVec2::new(2, 4)] {
                let mut covered = vec![0u32; (cell_size.x * cell_size.y) as usize];
                for row in 0..divisions.y {
                    for column in 0..divisions.x {
                        let area = PixelArea::of_dot(cell_size, divisions, column, row);
                        for y in area.top..area.top + area.height {
                            for x in area.left..area.left + area.width {
                                covered[(y * cell_size.x + x) as usize] += 1;
                            }
                        }
                    }
                }
                let all_once = covered.iter().all(|count| *count == 1);
                assert!(all_once, "{cell_size} {divisions}");
            }
        }
    }

    #[test]
    fn leftover_pixels_are_spread_over_neighboring_areas() {
        let cell_size = UVec2::new(5, 10);
        let heights: Vec<u32> = (0..4)
            .map(|row| PixelArea::of_dot(cell_size, UVec2::new(2, 4), 0, row).height)
            .collect();
        assert_eq!(heights, vec![2, 3, 2, 3]);
        let widths: Vec<u32> = (0..2)
            .map(|column| PixelArea::of_dot(cell_size, UVec2::new(2, 4), column, 0).width)
            .collect();
        assert_eq!(widths, vec![2, 3]);
    }

    #[test]
    fn every_octant_pattern_fills_or_clears_each_area() {
        for cell_size in CELL_SIZES {
            for bits in 0..=255u8 {
                let pixels = glyph(SubCellGrid::TwoByFour, SubCellMode::Blocks, bits)
                    .render(cell_size, DotShape::Round);
                let divisions = UVec2::new(2, 4);
                for bit in 0..8 {
                    let area = PixelArea::of_dot(cell_size, divisions, bit % 2, bit / 2);
                    let expected = (bits >> bit) & 1 == 1;
                    for y in area.top..area.top + area.height {
                        for x in area.left..area.left + area.width {
                            assert_eq!(is_set(&pixels, cell_size, x, y), expected, "{bits} {bit}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn every_quadrant_pattern_fills_or_clears_each_area() {
        let cell_size = UVec2::new(16, 16);
        for bits in 0..16u8 {
            let pixels = glyph(SubCellGrid::TwoByTwo, SubCellMode::Blocks, bits)
                .render(cell_size, DotShape::Square);
            for bit in 0..4 {
                let (x, y) = ((bit % 2) * 8, (bit / 2) * 8);
                assert_eq!(
                    is_set(&pixels, cell_size, x + 3, y + 5),
                    (bits >> bit) & 1 == 1
                );
            }
        }
    }

    #[test]
    fn a_full_block_fills_cells_that_do_not_divide_evenly() {
        let cell_size = UVec2::new(5, 9);
        let pixels = glyph(SubCellGrid::TwoByFour, SubCellMode::Blocks, 255)
            .render(cell_size, DotShape::Round);
        assert_eq!(set_pixel_count(&pixels), 45);
    }

    #[test]
    fn dots_stay_inside_their_area_minus_the_margin() {
        for (grid, cell_size) in [
            (SubCellGrid::TwoByFour, UVec2::new(8, 16)),
            (SubCellGrid::TwoByTwo, UVec2::new(16, 16)),
            (SubCellGrid::TwoByFour, UVec2::new(16, 32)),
        ] {
            for dot_shape in [DotShape::Round, DotShape::Square] {
                let pixels = glyph(grid, SubCellMode::Dots, 0xFF).render(cell_size, dot_shape);
                let divisions = grid.dots_per_cell();
                for bit in 0..divisions.x * divisions.y {
                    let area = PixelArea::of_dot(cell_size, divisions, bit % 2, bit / 2);
                    let inner = area.inside_margin();
                    assert_eq!(inner.left, area.left + 1);
                    for y in area.top..area.top + area.height {
                        for x in area.left..area.left + area.width {
                            let inside = (inner.left..inner.left + inner.width).contains(&x)
                                && (inner.top..inner.top + inner.height).contains(&y);
                            if !inside {
                                assert!(!is_set(&pixels, cell_size, x, y), "{x} {y}");
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_round_dot_is_smaller_than_a_square_dot_in_a_large_area() {
        let cell_size = UVec2::new(16, 16);
        let round =
            glyph(SubCellGrid::TwoByTwo, SubCellMode::Dots, 1).render(cell_size, DotShape::Round);
        let square =
            glyph(SubCellGrid::TwoByTwo, SubCellMode::Dots, 1).render(cell_size, DotShape::Square);
        assert_eq!(set_pixel_count(&square), 36);
        assert!(set_pixel_count(&round) < 36);
        assert!(set_pixel_count(&round) > 20);
        assert!(!is_set(&round, cell_size, 1, 1));
        assert!(is_set(&square, cell_size, 1, 1));
        assert!(is_set(&round, cell_size, 3, 3));
    }

    #[test]
    fn small_areas_get_no_margin_and_one_pixel_areas_fill() {
        let cell_size = UVec2::new(2, 2);
        let pixels = glyph(SubCellGrid::TwoByTwo, SubCellMode::Dots, 0b0110)
            .render(cell_size, DotShape::Round);
        assert!(!is_set(&pixels, cell_size, 0, 0));
        assert!(is_set(&pixels, cell_size, 1, 0));
        assert!(is_set(&pixels, cell_size, 0, 1));
        assert!(!is_set(&pixels, cell_size, 1, 1));
        let three = PixelArea::of_dot(UVec2::new(6, 6), UVec2::new(2, 2), 0, 0);
        assert_eq!(three.inside_margin(), three);
    }

    #[test]
    fn a_blank_dot_pattern_draws_nothing_and_a_one_pixel_cell_does_not_panic() {
        let blank = glyph(SubCellGrid::TwoByFour, SubCellMode::Dots, 0)
            .render(UVec2::new(8, 16), DotShape::Round);
        assert_eq!(set_pixel_count(&blank), 0);
        for generated in generated_glyphs() {
            let pixels = generated.render(UVec2::ONE, DotShape::Round);
            assert_eq!(pixels.len(), BYTES_PER_PIXEL);
        }
    }
}
