//! Packs many glyphs into each layer of an array texture.
//!
//! Storing one glyph per layer needs about 700 to 900 layers per font, but phones and WebGL2
//! allow only 256 layers (and 2048 pixels per side). Packing glyphs row by row into larger layers
//! keeps the layer count low: one 2048 by 2048 layer holds 32,768 glyphs of 8 by 16 pixels. A
//! shader finds glyph N from its layer and pixel origin ([`AtlasLayout::position`]).
//!
//! This module is pure CPU arithmetic and pixel copying.

use std::fmt;

use bevy::{
    asset::RenderAssetUsages,
    image::ImageSampler,
    prelude::{Image, UVec2},
    render::render_resource::{
        Extent3d, TextureDescriptor, TextureDimension, TextureFormat, TextureUsages,
        TextureViewDescriptor, TextureViewDimension,
    },
};

const BYTES_PER_PIXEL: usize = 4;

/// The texture limits an atlas must stay within.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AtlasLimits {
    /// The largest width or height of one layer, in pixels.
    pub(crate) maximum_dimension: u32,
    /// The largest number of layers in the array texture.
    pub(crate) maximum_layers: u32,
}

/// Why an atlas could not be planned or filled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AtlasError {
    /// The glyph cell has a width or height of zero.
    EmptyCell {
        /// The rejected cell size.
        cell_size: UVec2,
    },
    /// One glyph cell does not fit in a single layer.
    CellLargerThanTexture {
        /// The rejected cell size.
        cell_size: UVec2,
        /// The largest layer width or height.
        maximum_dimension: u32,
    },
    /// The glyphs need more layers than the texture allows.
    TooManyLayers {
        /// The layers the glyphs would need.
        layers_needed: u32,
        /// The layers the texture allows.
        layer_limit: u32,
    },
    /// The pixel data is not a whole number of glyphs.
    PixelDataMismatch {
        /// The length of the data, in bytes.
        data_length: usize,
        /// The size of one glyph, in bytes.
        glyph_bytes: usize,
    },
    /// The pixel data holds more glyphs than the layout has room for.
    GlyphsDoNotFit {
        /// The glyphs in the data.
        glyph_count: usize,
        /// The glyphs the layout holds.
        capacity: u64,
    },
    /// The packed pixel data would be too large to address in memory.
    PackedSizeOverflow,
    /// The budget cannot hold even the smallest starting texture, or allows no glyphs.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "only the growing atlas reports this")
    )]
    BudgetTooSmall {
        /// The byte budget that was given.
        maximum_bytes: u64,
        /// The bytes the starting texture needs.
        bytes_needed: u64,
    },
}

impl fmt::Display for AtlasError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyCell { cell_size } => {
                write!(
                    formatter,
                    "glyph cell {cell_size} has a side of zero pixels"
                )
            }
            Self::CellLargerThanTexture {
                cell_size,
                maximum_dimension,
            } => write!(
                formatter,
                "glyph cell {cell_size} is larger than the texture limit of {maximum_dimension} pixels"
            ),
            Self::TooManyLayers {
                layers_needed,
                layer_limit,
            } => write!(
                formatter,
                "the glyphs need {layers_needed} texture layers but only {layer_limit} are allowed"
            ),
            Self::PixelDataMismatch {
                data_length,
                glyph_bytes,
            } => write!(
                formatter,
                "pixel data of {data_length} bytes is not a whole number of {glyph_bytes}-byte glyphs"
            ),
            Self::GlyphsDoNotFit {
                glyph_count,
                capacity,
            } => write!(
                formatter,
                "{glyph_count} glyphs do not fit in an atlas that holds {capacity}"
            ),
            Self::PackedSizeOverflow => {
                write!(formatter, "the packed atlas is too large to hold in memory")
            }
            Self::BudgetTooSmall {
                maximum_bytes,
                bytes_needed,
            } => write!(
                formatter,
                "the atlas budget of {maximum_bytes} bytes is too small: the starting texture needs {bytes_needed} bytes and the glyph cap must be above zero"
            ),
        }
    }
}

impl std::error::Error for AtlasError {}

/// Where one glyph sits in the atlas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AtlasPosition {
    /// The array texture layer holding the glyph.
    pub(crate) layer: u32,
    /// The glyph's top-left pixel within its layer.
    pub(crate) pixel_origin: UVec2,
}

/// How glyphs are arranged across the layers of an atlas. All layers share one size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AtlasLayout {
    cell_size: UVec2,
    columns: u32,
    rows_per_layer: u32,
    layer_count: u32,
}

impl AtlasLayout {
    /// Plans the smallest layers that hold `glyph_count` glyphs of `cell_size` pixels using the
    /// fewest layers. A count of zero is treated as one, because a texture cannot be empty.
    ///
    /// # Errors
    ///
    /// Returns an error when the cell has a zero side, is larger than one layer, or the glyphs
    /// need more layers than `limits` allows.
    pub(crate) fn plan(
        cell_size: UVec2,
        glyph_count: u32,
        limits: AtlasLimits,
    ) -> Result<Self, AtlasError> {
        if cell_size.x == 0 || cell_size.y == 0 {
            return Err(AtlasError::EmptyCell { cell_size });
        }
        let maximum_columns = limits.maximum_dimension / cell_size.x;
        let maximum_rows = limits.maximum_dimension / cell_size.y;
        if maximum_columns == 0 || maximum_rows == 0 {
            return Err(AtlasError::CellLargerThanTexture {
                cell_size,
                maximum_dimension: limits.maximum_dimension,
            });
        }

        let count = u64::from(glyph_count.max(1));
        let capacity = u64::from(maximum_columns) * u64::from(maximum_rows);
        let layer_count = count.div_ceil(capacity);
        if layer_count > u64::from(limits.maximum_layers) {
            return Err(AtlasError::TooManyLayers {
                layers_needed: u32::try_from(layer_count).unwrap_or(u32::MAX),
                layer_limit: limits.maximum_layers,
            });
        }

        let columns = u64::from(maximum_columns).min(count);
        let glyphs_on_each_layer = count.div_ceil(layer_count);
        let rows_per_layer = glyphs_on_each_layer.div_ceil(columns);
        // Each value is bounded by a u32 input or by the per-side limit, so the conversions hold.
        Ok(Self {
            cell_size,
            columns: u32::try_from(columns).unwrap_or(u32::MAX),
            rows_per_layer: u32::try_from(rows_per_layer).unwrap_or(u32::MAX),
            layer_count: u32::try_from(layer_count).unwrap_or(u32::MAX),
        })
    }

    /// Builds a layout from explicit dimensions, for atlases that grow after they are created.
    /// The caller keeps `columns * cell_size.x` and `rows_per_layer * cell_size.y` within the
    /// texture limits and all three counts above zero.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "only the growing atlas builds layouts this way")
    )]
    pub(crate) const fn with_dimensions(
        cell_size: UVec2,
        columns: u32,
        rows_per_layer: u32,
        layer_count: u32,
    ) -> Self {
        Self {
            cell_size,
            columns,
            rows_per_layer,
            layer_count,
        }
    }

    /// The size of one glyph cell in pixels.
    pub(crate) const fn cell_size(&self) -> UVec2 {
        self.cell_size
    }

    /// The glyphs in each row of a layer.
    pub(crate) const fn columns(&self) -> u32 {
        self.columns
    }

    /// The rows of glyphs in each layer.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "only the atlas tests read the row count")
    )]
    pub(crate) const fn rows_per_layer(&self) -> u32 {
        self.rows_per_layer
    }

    /// The number of layers in the atlas texture.
    pub(crate) const fn layer_count(&self) -> u32 {
        self.layer_count
    }

    /// The size of one layer in pixels.
    pub(crate) const fn layer_size(&self) -> UVec2 {
        UVec2::new(
            self.columns * self.cell_size.x,
            self.rows_per_layer * self.cell_size.y,
        )
    }

    /// The glyphs one layer holds. A `u64` because a layer of tiny cells can exceed `u32`.
    pub(crate) const fn glyphs_per_layer(&self) -> u64 {
        self.columns as u64 * self.rows_per_layer as u64
    }

    /// Where glyph number `glyph_index` sits. Indices past the last layer give a layer number
    /// the atlas does not have, so check against [`Self::layer_count`] when the index is untrusted.
    pub(crate) fn position(&self, glyph_index: u32) -> AtlasPosition {
        let glyphs_per_layer = self.glyphs_per_layer();
        let glyph = u64::from(glyph_index);
        let index_in_layer = glyph % glyphs_per_layer;
        let column = index_in_layer % u64::from(self.columns);
        let row = index_in_layer / u64::from(self.columns);
        // Column and row are below the layer's dimensions, which fit in u32 pixels.
        AtlasPosition {
            layer: u32::try_from(glyph / glyphs_per_layer).unwrap_or(u32::MAX),
            pixel_origin: UVec2::new(
                u32::try_from(column).unwrap_or(u32::MAX) * self.cell_size.x,
                u32::try_from(row).unwrap_or(u32::MAX) * self.cell_size.y,
            ),
        }
    }
}

/// Copies glyphs stacked one per layer (RGBA8) into the atlas `layout`.
///
/// The result holds `layout.layer_count()` layers of `layout.layer_size()` RGBA8 pixels, one
/// after another, rows top to bottom. Pixels no glyph covers are zero (transparent).
///
/// # Errors
///
/// Returns an error when the data is not a whole number of glyphs, holds more glyphs than the
/// layout fits, or the result is too large to address.
pub(crate) fn pack_glyphs(
    layout: &AtlasLayout,
    stacked_glyph_pixels: &[u8],
) -> Result<Vec<u8>, AtlasError> {
    let cell_size = layout.cell_size();
    let cell_row_bytes = cell_size.x as usize * BYTES_PER_PIXEL;
    let glyph_bytes = cell_row_bytes * cell_size.y as usize;
    if glyph_bytes == 0 || !stacked_glyph_pixels.len().is_multiple_of(glyph_bytes) {
        return Err(AtlasError::PixelDataMismatch {
            data_length: stacked_glyph_pixels.len(),
            glyph_bytes,
        });
    }

    let glyph_count = stacked_glyph_pixels.len() / glyph_bytes;
    let capacity = layout.glyphs_per_layer() * u64::from(layout.layer_count());
    let does_not_fit = AtlasError::GlyphsDoNotFit {
        glyph_count,
        capacity,
    };
    if glyph_count as u64 > capacity {
        return Err(does_not_fit);
    }

    let layer_size = layout.layer_size();
    let layer_row_bytes = layer_size.x as usize * BYTES_PER_PIXEL;
    let layer_bytes = layer_row_bytes
        .checked_mul(layer_size.y as usize)
        .ok_or(AtlasError::PackedSizeOverflow)?;
    let total_bytes = layer_bytes
        .checked_mul(layout.layer_count() as usize)
        .ok_or(AtlasError::PackedSizeOverflow)?;

    let mut packed = vec![0_u8; total_bytes];
    for (glyph_index, glyph_pixels) in stacked_glyph_pixels.chunks_exact(glyph_bytes).enumerate() {
        let glyph_number = u32::try_from(glyph_index).map_err(|_| does_not_fit.clone())?;
        let position = layout.position(glyph_number);
        let layer_start = position.layer as usize * layer_bytes;
        for (row, source_row) in glyph_pixels.chunks_exact(cell_row_bytes).enumerate() {
            let pixel_y = position.pixel_origin.y as usize + row;
            let start = layer_start
                + pixel_y * layer_row_bytes
                + position.pixel_origin.x as usize * BYTES_PER_PIXEL;
            packed[start..start + cell_row_bytes].copy_from_slice(source_row);
        }
    }
    Ok(packed)
}

/// Wraps the output of [`pack_glyphs`] in an array texture image, one texture layer per atlas
/// layer.
///
/// The view is always `D2Array`: Bevy gives a one-layer image a plain 2D view, which would not
/// match the shader's array binding.
pub(crate) fn atlas_image(layout: &AtlasLayout, packed_pixels: Vec<u8>) -> Image {
    let layer_size = layout.layer_size();
    Image {
        data: Some(packed_pixels),
        texture_descriptor: TextureDescriptor {
            label: None,
            size: Extent3d {
                width: layer_size.x,
                height: layer_size.y,
                depth_or_array_layers: layout.layer_count(),
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::Rgba8UnormSrgb,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            view_formats: &[],
        },
        sampler: ImageSampler::nearest(),
        texture_view_descriptor: Some(TextureViewDescriptor {
            dimension: Some(TextureViewDimension::D2Array),
            ..TextureViewDescriptor::default()
        }),
        asset_usage: RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD,
        ..Image::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_layer_atlas_still_has_an_array_view() -> Result<(), AtlasError> {
        let layout = AtlasLayout::plan(UVec2::new(2, 2), 3, SMALL)?;
        let packed = pack_glyphs(&layout, &stacked_glyphs(3, 16))?;
        let image = atlas_image(&layout, packed);
        let size = image.texture_descriptor.size;
        assert_eq!(size.depth_or_array_layers, 1);
        assert_eq!(UVec2::new(size.width, size.height), layout.layer_size());
        assert_eq!(
            image.texture_descriptor.format,
            TextureFormat::Rgba8UnormSrgb
        );
        let view_dimension = image
            .texture_view_descriptor
            .as_ref()
            .and_then(|descriptor| descriptor.dimension);
        assert_eq!(view_dimension, Some(TextureViewDimension::D2Array));
        Ok(())
    }

    const WEBGL2: AtlasLimits = AtlasLimits {
        maximum_dimension: 2048,
        maximum_layers: 256,
    };

    const SMALL: AtlasLimits = AtlasLimits {
        maximum_dimension: 32,
        maximum_layers: 8,
    };

    fn plan_webgl2(width: u32, height: u32, glyph_count: u32) -> Result<AtlasLayout, AtlasError> {
        AtlasLayout::plan(UVec2::new(width, height), glyph_count, WEBGL2)
    }

    fn assert_one_layer(
        width: u32,
        height: u32,
        glyph_count: u32,
        columns: u32,
        rows: u32,
    ) -> Result<(), AtlasError> {
        let layout = plan_webgl2(width, height, glyph_count)?;
        assert_eq!(layout.layer_count(), 1);
        assert_eq!(layout.columns(), columns);
        assert_eq!(layout.rows_per_layer(), rows);
        Ok(())
    }

    #[test]
    fn real_fonts_fit_one_layer() -> Result<(), AtlasError> {
        assert_one_layer(8, 16, 881, 256, 4)?;
        assert_one_layer(16, 32, 881, 128, 7)?;
        assert_one_layer(8, 8, 897, 256, 4)?;
        assert_one_layer(16, 16, 897, 128, 8)?;
        assert_one_layer(12, 12, 705, 170, 5)
    }

    #[test]
    fn capacity_boundary_adds_a_layer() -> Result<(), AtlasError> {
        let cell = UVec2::new(8, 8);
        let full = AtlasLayout::plan(cell, 16, SMALL)?;
        assert_eq!(full.layer_count(), 1);
        assert_eq!(full.layer_size(), UVec2::new(32, 32));
        let over = AtlasLayout::plan(cell, 17, SMALL)?;
        assert_eq!(over.layer_count(), 2);
        assert_eq!(over.glyphs_per_layer(), 12);
        Ok(())
    }

    #[test]
    fn positions_follow_rows_then_layers() -> Result<(), AtlasError> {
        let layout = AtlasLayout::plan(UVec2::new(8, 8), 17, SMALL)?;
        assert_eq!(layout.position(0).pixel_origin, UVec2::new(0, 0));
        assert_eq!(layout.position(3).pixel_origin, UVec2::new(24, 0));
        assert_eq!(layout.position(4).pixel_origin, UVec2::new(0, 8));
        let second_layer = layout.position(12);
        assert_eq!(second_layer.layer, 1);
        assert_eq!(second_layer.pixel_origin, UVec2::new(0, 0));
        Ok(())
    }

    #[test]
    fn too_many_layers_reports_counts() {
        let result = AtlasLayout::plan(
            UVec2::new(8, 8),
            100,
            AtlasLimits {
                maximum_dimension: 32,
                maximum_layers: 3,
            },
        );
        assert_eq!(
            result,
            Err(AtlasError::TooManyLayers {
                layers_needed: 7,
                layer_limit: 3,
            })
        );
    }

    #[test]
    fn huge_count_does_not_overflow() {
        assert_eq!(
            plan_webgl2(8, 16, u32::MAX),
            Err(AtlasError::TooManyLayers {
                layers_needed: 131_072,
                layer_limit: 256,
            })
        );
    }

    #[test]
    fn huge_single_layer_does_not_overflow() -> Result<(), AtlasError> {
        let limits = AtlasLimits {
            maximum_dimension: u32::MAX,
            maximum_layers: 1,
        };
        let layout = AtlasLayout::plan(UVec2::ONE, u32::MAX, limits)?;
        assert_eq!(layout.layer_count(), 1);
        assert!(layout.glyphs_per_layer() >= u64::from(u32::MAX));
        Ok(())
    }

    #[test]
    fn rejects_bad_cells() {
        assert!(matches!(
            plan_webgl2(4096, 8, 1),
            Err(AtlasError::CellLargerThanTexture { .. })
        ));
        assert!(matches!(
            plan_webgl2(8, 4096, 1),
            Err(AtlasError::CellLargerThanTexture { .. })
        ));
        assert!(matches!(
            plan_webgl2(0, 8, 1),
            Err(AtlasError::EmptyCell { .. })
        ));
    }

    #[test]
    fn zero_glyphs_gives_one_glyph_layout() -> Result<(), AtlasError> {
        let layout = plan_webgl2(8, 8, 0)?;
        assert_eq!(layout.layer_count(), 1);
        assert_eq!(layout.layer_size(), UVec2::new(8, 8));
        assert_eq!(layout.glyphs_per_layer(), 1);
        Ok(())
    }

    #[test]
    fn layers_never_exceed_limits() {
        let limits = AtlasLimits {
            maximum_dimension: 64,
            maximum_layers: 8,
        };
        for cell_width in 1..=20 {
            for cell_height in 1..=20 {
                for glyph_count in 0..=300 {
                    let cell = UVec2::new(cell_width, cell_height);
                    let Ok(layout) = AtlasLayout::plan(cell, glyph_count, limits) else {
                        continue;
                    };
                    let size = layout.layer_size();
                    assert!(size.x <= 64 && size.y <= 64);
                    assert!(layout.layer_count() <= 8);
                    let slots = layout.glyphs_per_layer() * u64::from(layout.layer_count());
                    assert!(slots >= u64::from(glyph_count.max(1)));
                }
            }
        }
    }

    fn pixel_byte(packed: &[u8], layer: usize, x: usize, y: usize) -> u8 {
        packed[(layer * 16 + y * 4 + x) * BYTES_PER_PIXEL]
    }

    fn stacked_glyphs(glyph_count: u8, glyph_bytes: usize) -> Vec<u8> {
        (1..=glyph_count)
            .flat_map(|fill| std::iter::repeat_n(fill, glyph_bytes))
            .collect()
    }

    #[test]
    fn pack_places_each_glyph() -> Result<(), AtlasError> {
        let limits = AtlasLimits {
            maximum_dimension: 4,
            maximum_layers: 4,
        };
        let layout = AtlasLayout::plan(UVec2::new(2, 2), 5, limits)?;
        let packed = pack_glyphs(&layout, &stacked_glyphs(5, 16))?;
        assert_eq!(packed.len(), 2 * 16 * BYTES_PER_PIXEL);
        assert_eq!(pixel_byte(&packed, 0, 0, 0), 1);
        assert_eq!(pixel_byte(&packed, 0, 3, 1), 2);
        assert_eq!(pixel_byte(&packed, 0, 1, 3), 3);
        assert_eq!(pixel_byte(&packed, 0, 2, 2), 4);
        assert_eq!(pixel_byte(&packed, 1, 1, 1), 5);
        assert_eq!(pixel_byte(&packed, 1, 2, 0), 0);
        assert_eq!(pixel_byte(&packed, 1, 0, 2), 0);
        Ok(())
    }

    #[test]
    fn pack_rejects_mismatched_data() -> Result<(), AtlasError> {
        let layout = AtlasLayout::plan(UVec2::new(2, 2), 3, SMALL)?;
        assert!(matches!(
            pack_glyphs(&layout, &[0; 17]),
            Err(AtlasError::PixelDataMismatch { .. })
        ));
        assert!(matches!(
            pack_glyphs(&layout, &stacked_glyphs(4, 16)),
            Err(AtlasError::GlyphsDoNotFit { .. })
        ));
        Ok(())
    }
}
