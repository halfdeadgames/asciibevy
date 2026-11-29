//! An atlas that starts small and grows as glyphs are added.
//!
//! Columns are fixed at full width from the start, so a glyph's atlas spot (its glyph index) never
//! moves. The atlas first doubles its rows within one layer, then adds whole layers. Storage is
//! row-major within a layer and layers are stacked, so both kinds of growth only append room and
//! the spots already handed out stay where they are.
//!
//! This module only decides spots, layouts, and growth. It holds no pixels; the caller builds the
//! texture from the layout.

use std::fmt;

use bevy::prelude::UVec2;

use super::atlas::{AtlasError, AtlasLayout, AtlasLimits, AtlasPosition};

const BYTES_PER_PIXEL: usize = 4;

/// How much memory the atlas may use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AtlasBudget {
    /// The total size of the atlas texture, in bytes.
    pub(crate) maximum_bytes: u64,
    /// A testing limit on the number of glyphs. `None` means no limit.
    pub(crate) maximum_glyphs: Option<u32>,
}

/// Why a glyph could not be added.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AddGlyphError {
    /// The pixel data is not exactly one glyph.
    WrongPixelLength {
        /// The bytes one glyph needs.
        expected: usize,
        /// The bytes that were given.
        actual: usize,
    },
    /// The atlas cannot grow any further within its limits and budget.
    AtlasFull,
}

impl fmt::Display for AddGlyphError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WrongPixelLength { expected, actual } => write!(
                formatter,
                "glyph pixel data has {actual} bytes but one glyph needs {expected}"
            ),
            Self::AtlasFull => write!(formatter, "the atlas is full"),
        }
    }
}

impl std::error::Error for AddGlyphError {}

/// The result of adding one glyph.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AddedGlyph {
    /// The glyph's atlas spot: its index in the atlas, handed out in order from zero.
    pub(crate) glyph_index: u32,
    /// Where the glyph sits in the atlas.
    pub(crate) position: AtlasPosition,
    /// Whether the atlas grew, so the GPU texture must be resized.
    pub(crate) grew: bool,
}

/// A glyph atlas that grows on demand within texture limits and a memory budget.
#[derive(Debug, Clone)]
pub(crate) struct GrowingAtlas {
    layout: AtlasLayout,
    glyph_count: u32,
    limits: AtlasLimits,
    budget: AtlasBudget,
    maximum_rows: u32,
    // The size of one row of cells across one layer.
    row_bytes: u64,
}

impl GrowingAtlas {
    /// Creates an atlas with one layer and one row of glyph spots.
    ///
    /// # Errors
    ///
    /// Returns an error when the cell has a zero side or is larger than one layer, when the
    /// limits allow no layer, or when the starting texture does not fit the budget.
    pub(crate) fn new(
        cell_size: UVec2,
        limits: AtlasLimits,
        budget: AtlasBudget,
    ) -> Result<Self, AtlasError> {
        if cell_size.x == 0 || cell_size.y == 0 {
            return Err(AtlasError::EmptyCell { cell_size });
        }
        let columns = limits.maximum_dimension / cell_size.x;
        let maximum_rows = limits.maximum_dimension / cell_size.y;
        if columns == 0 || maximum_rows == 0 {
            return Err(AtlasError::CellLargerThanTexture {
                cell_size,
                maximum_dimension: limits.maximum_dimension,
            });
        }
        if limits.maximum_layers == 0 {
            return Err(AtlasError::TooManyLayers {
                layers_needed: 1,
                layer_limit: 0,
            });
        }

        (cell_size.x as usize)
            .checked_mul(cell_size.y as usize)
            .and_then(|pixel_count| pixel_count.checked_mul(BYTES_PER_PIXEL))
            .ok_or(AtlasError::PackedSizeOverflow)?;
        // Saturating, because a huge dimension limit with tiny cells can pass u64; a saturated
        // size never fits a budget below u64::MAX and fails to allocate otherwise.
        let row_bytes = u64::from(columns)
            .saturating_mul(u64::from(cell_size.x))
            .saturating_mul(BYTES_PER_PIXEL as u64)
            .saturating_mul(u64::from(cell_size.y));
        let start_layout = AtlasLayout::with_dimensions(cell_size, columns, 1, 1);
        let start_bytes = start_layout.byte_size();
        if start_bytes > budget.maximum_bytes || budget.maximum_glyphs == Some(0) {
            return Err(AtlasError::BudgetTooSmall {
                maximum_bytes: budget.maximum_bytes,
                bytes_needed: start_bytes,
            });
        }

        let start_length =
            usize::try_from(start_bytes).map_err(|_| AtlasError::PackedSizeOverflow)?;
        Vec::<u8>::new()
            .try_reserve_exact(start_length)
            .map_err(|_| AtlasError::PackedSizeOverflow)?;

        Ok(Self {
            layout: start_layout,
            glyph_count: 0,
            limits,
            budget,
            maximum_rows,
            row_bytes,
        })
    }

    /// The current layout. It changes whenever [`AddedGlyph::grew`] is true.
    pub(crate) const fn layout(&self) -> &AtlasLayout {
        &self.layout
    }

    /// The glyphs added so far.
    pub(crate) const fn glyph_count(&self) -> u32 {
        self.glyph_count
    }

    /// The size of the atlas texture in bytes.
    pub(crate) fn byte_size(&self) -> u64 {
        self.layout.byte_size()
    }

    /// The texture limits the atlas grows within.
    pub(crate) const fn limits(&self) -> AtlasLimits {
        self.limits
    }

    /// The memory budget the atlas grows within.
    pub(crate) const fn budget(&self) -> AtlasBudget {
        self.budget
    }

    /// Hands out the next atlas spot, growing the atlas when it is full. Nothing changes when
    /// this returns an error.
    ///
    /// # Errors
    ///
    /// Returns an error when the atlas cannot grow.
    pub(crate) fn add_glyph(&mut self) -> Result<AddedGlyph, AddGlyphError> {
        if self.budget.maximum_glyphs == Some(self.glyph_count) || self.glyph_count == u32::MAX {
            return Err(AddGlyphError::AtlasFull);
        }

        let capacity = self.layout.glyphs_per_layer() * u64::from(self.layout.layer_count());
        let grew = u64::from(self.glyph_count) >= capacity;
        if grew {
            self.grow().ok_or(AddGlyphError::AtlasFull)?;
        }

        let glyph_index = self.glyph_count;
        self.glyph_count += 1;
        Ok(AddedGlyph {
            glyph_index,
            position: self.layout.position(glyph_index),
            grew,
        })
    }

    /// Grows the atlas by more rows or one layer. Returns `None` and changes nothing when the
    /// limits, the budget, or available memory forbid it.
    fn grow(&mut self) -> Option<()> {
        let layout = self.layout;
        let new_layout = if layout.layer_count() == 1 && layout.rows_per_layer() < self.maximum_rows
        {
            // Every row is paid for in each texture layer, padding layer included.
            let rows_budget_allows = self.budget.maximum_bytes
                / self
                    .row_bytes
                    .saturating_mul(u64::from(layout.texture_layer_count()));
            let new_rows = u64::from(layout.rows_per_layer())
                .saturating_mul(2)
                .min(u64::from(self.maximum_rows))
                .min(rows_budget_allows);
            if new_rows <= u64::from(layout.rows_per_layer()) {
                return None;
            }
            AtlasLayout::with_dimensions(
                layout.cell_size(),
                layout.columns(),
                u32::try_from(new_rows).ok()?,
                1,
            )
        } else {
            let new_layer_count = layout.layer_count().checked_add(1)?;
            if new_layer_count > self.limits.maximum_layers {
                return None;
            }
            let new_layout = AtlasLayout::with_dimensions(
                layout.cell_size(),
                layout.columns(),
                layout.rows_per_layer(),
                new_layer_count,
            );
            if new_layout.byte_size() > self.budget.maximum_bytes {
                return None;
            }
            new_layout
        };

        let new_bytes = new_layout.byte_size();
        let new_length = usize::try_from(new_bytes).ok()?;
        // The texture lives on the GPU and the main world never allocates it, so this probe is
        // only a rough guard. It keeps running out of memory an ordinary AtlasFull; the probe is
        // freed at once.
        Vec::<u8>::new().try_reserve_exact(new_length).ok()?;
        self.layout = new_layout;
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const CELL: UVec2 = UVec2::new(8, 8);
    // Four columns and four rows of 8 by 8 cells fill one 32 by 32 layer.
    const ROW_BYTES: u64 = 32 * 8 * 4;
    const LAYER_BYTES: u64 = ROW_BYTES * 4;
    // A one-layer atlas still has a two-layer texture, so every row costs this much until the
    // atlas has more than two glyph layers.
    const PADDED_ROW_BYTES: u64 = ROW_BYTES * 2;

    fn limits(maximum_layers: u32) -> AtlasLimits {
        AtlasLimits {
            maximum_dimension: 32,
            maximum_layers,
        }
    }

    const fn budget(maximum_bytes: u64) -> AtlasBudget {
        AtlasBudget {
            maximum_bytes,
            maximum_glyphs: None,
        }
    }

    fn atlas(maximum_layers: u32, maximum_bytes: u64) -> Result<GrowingAtlas, AtlasError> {
        GrowingAtlas::new(CELL, limits(maximum_layers), budget(maximum_bytes))
    }

    #[test]
    fn starts_with_one_row_of_spots() -> TestResult {
        let atlas = atlas(3, u64::MAX)?;
        assert_eq!(atlas.layout().layer_count(), 1);
        assert_eq!(atlas.layout().rows_per_layer(), 1);
        assert_eq!(atlas.layout().columns(), 4);
        assert_eq!(atlas.layout().layer_size(), UVec2::new(32, 8));
        assert_eq!(atlas.byte_size(), PADDED_ROW_BYTES);
        assert_eq!(atlas.glyph_count(), 0);
        Ok(())
    }

    #[test]
    fn spots_are_handed_out_in_order() -> TestResult {
        let mut atlas = atlas(3, u64::MAX)?;
        for expected in 0..4 {
            let added = atlas.add_glyph()?;
            assert_eq!(added.glyph_index, expected);
            assert_eq!(added.position.pixel_origin, UVec2::new(expected * 8, 0));
            assert!(!added.grew);
        }
        assert_eq!(atlas.glyph_count(), 4);
        Ok(())
    }

    #[test]
    fn first_growth_doubles_rows() -> TestResult {
        let mut atlas = atlas(3, u64::MAX)?;
        for _ in 0..4 {
            atlas.add_glyph()?;
        }
        let added = atlas.add_glyph()?;
        assert!(added.grew);
        assert_eq!(added.glyph_index, 4);
        assert_eq!(added.position.pixel_origin, UVec2::new(0, 8));
        assert_eq!(atlas.layout().rows_per_layer(), 2);
        assert_eq!(atlas.byte_size(), PADDED_ROW_BYTES * 2);
        Ok(())
    }

    #[test]
    fn rows_stop_at_maximum_then_layers_are_added() -> TestResult {
        let mut atlas = atlas(3, u64::MAX)?;
        let mut growth_row_counts = Vec::new();
        for index in 0..17 {
            let added = atlas.add_glyph()?;
            if added.grew {
                growth_row_counts.push((
                    index,
                    atlas.layout().rows_per_layer(),
                    atlas.layout().layer_count(),
                ));
            }
        }
        assert_eq!(growth_row_counts, vec![(4, 2, 1), (8, 4, 1), (16, 4, 2)]);
        assert_eq!(atlas.byte_size(), LAYER_BYTES * 2);
        assert_eq!(atlas.layout().position(16).layer, 1);
        Ok(())
    }

    #[test]
    fn growth_keeps_positions() -> TestResult {
        let mut atlas = atlas(3, u64::MAX)?;
        let mut positions = Vec::new();
        for _ in 0..20 {
            let size_before = atlas.byte_size();
            let added = atlas.add_glyph()?;
            if added.grew {
                // Adding the second glyph layer only fills the padding layer, so the size stays.
                assert!(atlas.byte_size() >= size_before);
            }
            positions.push(added.position);
            for (earlier, position) in positions.iter().enumerate() {
                assert_eq!(atlas.layout().position(u32::try_from(earlier)?), *position);
            }
        }
        Ok(())
    }

    #[test]
    fn layer_limit_stops_growth_without_changes() -> TestResult {
        let mut atlas = atlas(2, u64::MAX)?;
        for _ in 0..32 {
            atlas.add_glyph()?;
        }
        let layout_before = *atlas.layout();
        assert_eq!(atlas.add_glyph(), Err(AddGlyphError::AtlasFull));
        assert_eq!(*atlas.layout(), layout_before);
        assert_eq!(atlas.glyph_count(), 32);
        assert_eq!(atlas.layout().layer_count(), 2);
        Ok(())
    }

    #[test]
    fn byte_budget_stops_growth() -> TestResult {
        let mut atlas = atlas(8, LAYER_BYTES * 2)?;
        for _ in 0..32 {
            atlas.add_glyph()?;
        }
        assert_eq!(atlas.add_glyph(), Err(AddGlyphError::AtlasFull));
        assert_eq!(atlas.byte_size(), LAYER_BYTES * 2);
        Ok(())
    }

    #[test]
    fn second_glyph_layer_costs_no_extra_bytes() -> TestResult {
        let mut atlas = atlas(8, LAYER_BYTES * 2)?;
        for _ in 0..16 {
            atlas.add_glyph()?;
        }
        let bytes_before = atlas.byte_size();
        let added = atlas.add_glyph()?;
        assert!(added.grew);
        assert_eq!(atlas.layout().layer_count(), 2);
        assert_eq!(atlas.byte_size(), bytes_before);
        Ok(())
    }

    #[test]
    fn budget_can_limit_a_doubling() -> TestResult {
        let mut atlas = atlas(8, PADDED_ROW_BYTES * 3)?;
        for _ in 0..12 {
            atlas.add_glyph()?;
        }
        assert_eq!(atlas.layout().rows_per_layer(), 3);
        assert_eq!(atlas.add_glyph(), Err(AddGlyphError::AtlasFull));
        assert_eq!(atlas.layout().rows_per_layer(), 3);
        assert_eq!(atlas.byte_size(), PADDED_ROW_BYTES * 3);
        assert_eq!(atlas.glyph_count(), 12);
        Ok(())
    }

    #[test]
    fn budget_can_stop_a_new_layer() -> TestResult {
        let mut atlas = atlas(8, LAYER_BYTES * 3 - 1)?;
        for _ in 0..32 {
            atlas.add_glyph()?;
        }
        assert_eq!(atlas.add_glyph(), Err(AddGlyphError::AtlasFull));
        Ok(())
    }

    #[test]
    fn glyph_limit_stops_adding() -> TestResult {
        let capped = AtlasBudget {
            maximum_bytes: u64::MAX,
            maximum_glyphs: Some(2),
        };
        let mut atlas = GrowingAtlas::new(CELL, limits(3), capped)?;
        atlas.add_glyph()?;
        atlas.add_glyph()?;
        assert_eq!(atlas.add_glyph(), Err(AddGlyphError::AtlasFull));
        assert_eq!(atlas.glyph_count(), 2);
        Ok(())
    }

    #[test]
    fn tiny_budgets_are_rejected() {
        assert_eq!(
            atlas(3, PADDED_ROW_BYTES - 1).err(),
            Some(AtlasError::BudgetTooSmall {
                maximum_bytes: PADDED_ROW_BYTES - 1,
                bytes_needed: PADDED_ROW_BYTES,
            })
        );
        let no_glyphs = AtlasBudget {
            maximum_bytes: u64::MAX,
            maximum_glyphs: Some(0),
        };
        assert!(matches!(
            GrowingAtlas::new(CELL, limits(3), no_glyphs),
            Err(AtlasError::BudgetTooSmall { .. })
        ));
    }

    #[test]
    fn bad_cells_are_rejected() {
        let new = |cell| GrowingAtlas::new(cell, limits(3), budget(u64::MAX)).err();
        assert!(matches!(
            new(UVec2::new(0, 8)),
            Some(AtlasError::EmptyCell { .. })
        ));
        assert!(matches!(
            new(UVec2::new(8, 0)),
            Some(AtlasError::EmptyCell { .. })
        ));
        assert!(matches!(
            new(UVec2::new(33, 8)),
            Some(AtlasError::CellLargerThanTexture { .. })
        ));
        assert!(matches!(
            new(UVec2::new(8, 33)),
            Some(AtlasError::CellLargerThanTexture { .. })
        ));
    }

    #[test]
    fn layers_never_exceed_the_dimension_limit() -> TestResult {
        let mut atlas = atlas(4, u64::MAX)?;
        for _ in 0..40 {
            atlas.add_glyph()?;
            let size = atlas.layout().layer_size();
            assert!(size.x <= 32 && size.y <= 32);
        }
        Ok(())
    }

    #[test]
    fn tiny_cells_and_huge_budgets_do_not_panic() -> TestResult {
        let mut atlas = GrowingAtlas::new(UVec2::ONE, limits(2), budget(u64::MAX))?;
        for _ in 0..100 {
            atlas.add_glyph()?;
        }
        assert_eq!(atlas.glyph_count(), 100);
        Ok(())
    }
}
