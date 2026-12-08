//! Picks the largest whole-number scale, and the first font, that fit a window.
//!
//! Whole-number scaling draws every glyph pixel as an exact square of screen pixels: 1 by 1, 2 by
//! 2, 3 by 3, and so on, never 1.5. Pixel fonts stay crisp that way, because no glyph pixel is
//! blurred or stretched unevenly. The functions here only do the arithmetic. They read no window
//! and own no state.
//!
//! Pass physical window pixels (`Window::physical_size`), not logical pixels. Display scaling such
//! as 125% turns one logical pixel into a fraction of a physical pixel, so a scale chosen from
//! logical pixels cannot give exact squares.
//!
//! The system that applies this arithmetic to a stack lives in `FitToWindow`, not here.

use bevy::prelude::*;

use super::font::{GlyphFonts, GridFont};

/// The result of fitting a grid of cells into a window at a whole-number scale.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WholeScaleFit {
    scale: u32,
    cells: UVec2,
    used_pixels: UVec2,
    leftover_pixels: UVec2,
}

impl WholeScaleFit {
    /// How many screen pixels one glyph pixel covers on each side. Always 1 or more.
    pub fn scale(&self) -> u32 {
        self.scale
    }

    /// The columns (x) and rows (y) that fit at this scale. This is at least the minimum that was
    /// asked for, and more when the window has room for extra columns or rows.
    pub fn cells(&self) -> UVec2 {
        self.cells
    }

    /// The screen pixels the cells cover: cells times cell size times scale.
    pub fn used_pixels(&self) -> UVec2 {
        self.used_pixels
    }

    /// The screen pixels the cells leave unused: the available pixels minus the used pixels.
    pub fn leftover_pixels(&self) -> UVec2 {
        self.leftover_pixels
    }

    /// Half of the leftover pixels, rounded down. Shift the grid by this to center it.
    pub fn centering_offset(&self) -> UVec2 {
        self.leftover_pixels / 2
    }
}

/// Finds the largest whole-number scale at which at least `minimum_cells` columns and rows of
/// `cell_size` pixels fit into `available_pixels`, and then how many cells fit at that scale.
///
/// A minimum of 0 on an axis counts as 1. Returns `None` when a cell size is 0 on either axis,
/// when the window is empty, or when even scale 1 does not fit the minimum.
pub fn largest_whole_scale(
    available_pixels: UVec2,
    cell_size: UVec2,
    minimum_cells: UVec2,
) -> Option<WholeScaleFit> {
    if cell_size.x == 0 || cell_size.y == 0 {
        return None;
    }
    let minimum_cells = minimum_cells.max(UVec2::ONE);
    // A product that overflows u32 is larger than any window, so the scale on that axis is 0.
    let scale_on_axis = |available: u32, cell: u32, minimum: u32| {
        cell.checked_mul(minimum)
            .map_or(0, |needed| available / needed)
    };
    let scale = scale_on_axis(available_pixels.x, cell_size.x, minimum_cells.x).min(scale_on_axis(
        available_pixels.y,
        cell_size.y,
        minimum_cells.y,
    ));
    if scale == 0 {
        return None;
    }
    // cell * scale is at most cell * minimum * scale, which is at most the available pixels.
    let scaled_cell_size = cell_size * scale;
    let cells = available_pixels / scaled_cell_size;
    let used_pixels = cells * scaled_cell_size;
    Some(WholeScaleFit {
        scale,
        cells,
        used_pixels,
        leftover_pixels: available_pixels - used_pixels,
    })
}

/// The largest scale below 1 at which `minimum_cells` columns and rows of `cell_size` pixels fit
/// into `available_pixels`, for a window too small for [`largest_whole_scale`]. Glyphs drawn at
/// such a scale are blurred. Returns `None` when a cell size or the window is 0 on either axis. A
/// minimum of 0 on an axis counts as 1.
pub(super) fn fractional_scale_below_one(
    available_pixels: UVec2,
    cell_size: UVec2,
    minimum_cells: UVec2,
) -> Option<f32> {
    let needed = cell_size.as_u64vec2() * minimum_cells.max(UVec2::ONE).as_u64vec2();
    if needed.x == 0 || needed.y == 0 || available_pixels.x == 0 || available_pixels.y == 0 {
        return None;
    }
    let ratio = available_pixels.as_vec2() / needed.as_vec2();
    Some(ratio.min_element().min(1.0))
}

/// Tries each font of `ladder` in order and returns the first one whose cell size fits at least
/// `minimum_cells` into `available_pixels` at scale 1 or more, with its fit. Put the largest font
/// first to get the biggest text that fits.
///
/// Fonts that `fonts` does not have (failed to load or never registered) are skipped.
pub fn first_fitting_font(
    ladder: &[GridFont],
    fonts: &GlyphFonts,
    available_pixels: UVec2,
    minimum_cells: UVec2,
) -> Option<(GridFont, WholeScaleFit)> {
    first_fitting_by_cell_size(
        ladder,
        |font| fonts.get(font).map(|loaded| loaded.cell_size()),
        available_pixels,
        minimum_cells,
    )
}

/// [`first_fitting_font`] with the cell size lookup passed in, so tests need no loaded fonts.
fn first_fitting_by_cell_size(
    ladder: &[GridFont],
    cell_size_of: impl Fn(&GridFont) -> Option<UVec2>,
    available_pixels: UVec2,
    minimum_cells: UVec2,
) -> Option<(GridFont, WholeScaleFit)> {
    ladder.iter().find_map(|font| {
        let cell_size = cell_size_of(font)?;
        let fit = largest_whole_scale(available_pixels, cell_size, minimum_cells)?;
        Some((font.clone(), fit))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_fit_has_no_leftover() {
        let fit = largest_whole_scale(UVec2::new(640, 480), UVec2::new(8, 16), UVec2::new(40, 15))
            .unwrap();
        assert_eq!(fit.scale(), 2);
        assert_eq!(fit.cells(), UVec2::new(40, 15));
        assert_eq!(fit.used_pixels(), UVec2::new(640, 480));
        assert_eq!(fit.leftover_pixels(), UVec2::ZERO);
        assert_eq!(fit.centering_offset(), UVec2::ZERO);
    }

    #[test]
    fn leftover_and_centering_offset_on_each_axis() {
        // Scale 2: 8x16 cells are 16x32 pixels, so 107 / 16 = 6 columns, 71 / 32 = 2 rows.
        let fit =
            largest_whole_scale(UVec2::new(107, 71), UVec2::new(8, 16), UVec2::new(6, 2)).unwrap();
        assert_eq!(fit.scale(), 2);
        assert_eq!(fit.cells(), UVec2::new(6, 2));
        assert_eq!(fit.used_pixels(), UVec2::new(96, 64));
        assert_eq!(fit.leftover_pixels(), UVec2::new(11, 7));
        assert_eq!(fit.centering_offset(), UVec2::new(5, 3));
    }

    #[test]
    fn extra_columns_and_rows_are_used() {
        let fit = largest_whole_scale(UVec2::new(100, 100), UVec2::new(10, 10), UVec2::new(2, 2))
            .unwrap();
        assert_eq!(fit.scale(), 5);
        assert_eq!(fit.cells(), UVec2::new(2, 2));
        let fit =
            largest_whole_scale(UVec2::new(100, 60), UVec2::new(10, 10), UVec2::new(2, 2)).unwrap();
        assert_eq!(fit.scale(), 3);
        assert_eq!(fit.cells(), UVec2::new(3, 2));
    }

    #[test]
    fn minimum_that_does_not_fit_gives_none() {
        let fit = largest_whole_scale(UVec2::new(100, 100), UVec2::new(8, 16), UVec2::new(13, 1));
        assert_eq!(fit, None);
    }

    #[test]
    fn zero_size_window_gives_none() {
        assert_eq!(
            largest_whole_scale(UVec2::ZERO, UVec2::new(8, 16), UVec2::ONE),
            None
        );
        assert_eq!(
            largest_whole_scale(UVec2::new(100, 0), UVec2::new(8, 16), UVec2::ONE),
            None
        );
    }

    #[test]
    fn zero_cell_size_gives_none() {
        let available = UVec2::new(100, 100);
        assert_eq!(
            largest_whole_scale(available, UVec2::new(0, 16), UVec2::ONE),
            None
        );
        assert_eq!(
            largest_whole_scale(available, UVec2::new(8, 0), UVec2::ONE),
            None
        );
    }

    #[test]
    fn minimum_of_zero_counts_as_one() {
        let zero = largest_whole_scale(UVec2::new(32, 32), UVec2::new(8, 8), UVec2::ZERO);
        let one = largest_whole_scale(UVec2::new(32, 32), UVec2::new(8, 8), UVec2::ONE);
        assert_eq!(zero, one);
        assert_eq!(zero.unwrap().scale(), 4);
    }

    #[test]
    fn huge_values_do_not_overflow() {
        let huge = UVec2::splat(u32::MAX);
        assert_eq!(largest_whole_scale(huge, huge, UVec2::new(2, 2)), None);
        assert_eq!(
            largest_whole_scale(UVec2::new(100, 100), UVec2::new(8, 8), huge),
            None
        );
        let fit = largest_whole_scale(huge, UVec2::ONE, UVec2::ONE).unwrap();
        assert_eq!(fit.scale(), u32::MAX);
        assert_eq!(fit.cells(), UVec2::ONE);
        assert_eq!(fit.leftover_pixels(), UVec2::ZERO);
    }

    #[test]
    fn fractional_scale_is_the_tighter_axis_and_never_above_one() {
        let scale =
            fractional_scale_below_one(UVec2::new(64, 200), UVec2::splat(16), UVec2::splat(8));
        assert_eq!(scale, Some(0.5));
        let roomy =
            fractional_scale_below_one(UVec2::splat(1000), UVec2::splat(16), UVec2::splat(8));
        assert_eq!(roomy, Some(1.0));
    }

    #[test]
    fn fractional_scale_needs_a_window_and_a_cell() {
        let cell = UVec2::splat(8);
        assert_eq!(
            fractional_scale_below_one(UVec2::ZERO, cell, UVec2::ONE),
            None
        );
        assert_eq!(
            fractional_scale_below_one(cell, UVec2::ZERO, UVec2::ONE),
            None
        );
    }

    fn cell_size_table(font: &GridFont) -> Option<UVec2> {
        match font.name() {
            "large" => Some(UVec2::new(16, 32)),
            "small" => Some(UVec2::new(8, 16)),
            _ => None,
        }
    }

    #[test]
    fn ladder_skips_a_font_too_large_to_fit() {
        let ladder = [GridFont::named("large"), GridFont::named("small")];
        let (font, fit) = first_fitting_by_cell_size(
            &ladder,
            cell_size_table,
            UVec2::new(160, 160),
            UVec2::new(20, 10),
        )
        .unwrap();
        assert_eq!(font, GridFont::named("small"));
        assert_eq!(fit.scale(), 1);
    }

    #[test]
    fn ladder_skips_a_font_that_is_not_loaded() {
        let ladder = [GridFont::named("missing"), GridFont::named("small")];
        let (font, _) = first_fitting_by_cell_size(
            &ladder,
            cell_size_table,
            UVec2::new(640, 480),
            UVec2::new(20, 10),
        )
        .unwrap();
        assert_eq!(font, GridFont::named("small"));
    }

    #[test]
    fn ladder_with_nothing_that_fits_gives_none() {
        let ladder = [GridFont::named("large"), GridFont::named("missing")];
        let result = first_fitting_by_cell_size(
            &ladder,
            cell_size_table,
            UVec2::new(100, 100),
            UVec2::new(20, 10),
        );
        assert_eq!(result, None);
    }
}
