//! Describes how many glyphs sit in each layer of an array texture.
//!
//! Storing one glyph per layer needs about 700 to 900 layers per font, but phones and WebGL2
//! allow only 256 layers (and 2048 pixels per side). Packing glyphs row by row into larger layers
//! keeps the layer count low: one 2048 by 2048 layer holds 32,768 glyphs of 8 by 16 pixels. A
//! shader finds glyph N from its layer and pixel origin ([`AtlasLayout::position`]).
//!
//! The growing atlas decides the spots; the font atlas fills the pixels. This module is pure CPU
//! arithmetic.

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

const BYTES_PER_PIXEL: u64 = 4;

/// The fewest array layers a glyph atlas texture gets, however few glyph layers it uses.
pub(crate) const MINIMUM_TEXTURE_LAYERS: u32 = 2;

/// The texture limits an atlas must stay within.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AtlasLimits {
    /// The largest width or height of one layer, in pixels.
    pub(crate) maximum_dimension: u32,
    /// The largest number of layers in the array texture.
    pub(crate) maximum_layers: u32,
}

/// Why an atlas could not be created.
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
    /// The atlas pixel data would be too large to address in memory.
    PackedSizeOverflow,
    /// The budget cannot hold even the smallest starting texture, or allows no glyphs.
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
            Self::PackedSizeOverflow => {
                write!(formatter, "the packed atlas is too large to hold in memory")
            }
            Self::BudgetTooSmall {
                maximum_bytes,
                bytes_needed,
            } => write!(
                formatter,
                "the atlas budget of {maximum_bytes} bytes is too small: the starting texture needs {bytes_needed} bytes and the glyph limit must be above zero"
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
    /// Builds a layout from explicit dimensions, for atlases that grow after they are created.
    /// The caller keeps `columns * cell_size.x` and `rows_per_layer * cell_size.y` within the
    /// texture limits and all three counts above zero.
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
    pub(crate) const fn rows_per_layer(&self) -> u32 {
        self.rows_per_layer
    }

    /// The number of layers in the atlas texture.
    pub(crate) const fn layer_count(&self) -> u32 {
        self.layer_count
    }

    /// The array layers of the GPU texture: the glyph layers, but never fewer than
    /// [`MINIMUM_TEXTURE_LAYERS`].
    ///
    /// The OpenGL backend picks a texture's kind when it is created, and a one-layer texture
    /// becomes a plain 2D texture, which the array-reading shader cannot sample correctly. The
    /// extra layer holds no glyphs, so [`Self::layer_count`] and the glyph capacity ignore it.
    pub(crate) const fn texture_layer_count(&self) -> u32 {
        if self.layer_count > MINIMUM_TEXTURE_LAYERS {
            self.layer_count
        } else {
            MINIMUM_TEXTURE_LAYERS
        }
    }

    /// The size of one layer in pixels.
    pub(crate) const fn layer_size(&self) -> UVec2 {
        UVec2::new(
            self.columns * self.cell_size.x,
            self.rows_per_layer * self.cell_size.y,
        )
    }

    /// The size of the whole atlas texture on the GPU in bytes (RGBA8), counting the padding
    /// layer of a one-layer atlas (see [`Self::texture_layer_count`]).
    pub(crate) fn byte_size(&self) -> u64 {
        let layer_size = self.layer_size();
        u64::from(layer_size.x)
            .saturating_mul(u64::from(layer_size.y))
            .saturating_mul(u64::from(self.texture_layer_count()))
            .saturating_mul(BYTES_PER_PIXEL)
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

/// An array texture image for `layout`, one texture layer per atlas layer (at least two), with no
/// pixel data.
///
/// The GPU zero-initializes the texture, so every spot starts transparent and glyphs arrive as
/// small writes. `copy_on_resize` is off because the first image has no earlier texture to copy
/// from; set it on an image that replaces a smaller one so the GPU copies the old texture over.
///
/// The view is always `D2Array`: Bevy gives a one-layer image a plain 2D view, which would not
/// match the shader's array binding.
pub(crate) fn atlas_image(layout: &AtlasLayout) -> Image {
    let layer_size = layout.layer_size();
    Image {
        data: None,
        copy_on_resize: false,
        texture_descriptor: TextureDescriptor {
            label: None,
            size: Extent3d {
                width: layer_size.x,
                height: layer_size.y,
                depth_or_array_layers: layout.texture_layer_count(),
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::Rgba8UnormSrgb,
            usage: TextureUsages::TEXTURE_BINDING
                | TextureUsages::COPY_DST
                | TextureUsages::COPY_SRC,
            view_formats: &[],
        },
        sampler: ImageSampler::nearest(),
        texture_view_descriptor: Some(TextureViewDescriptor {
            dimension: Some(TextureViewDimension::D2Array),
            ..TextureViewDescriptor::default()
        }),
        asset_usage: RenderAssetUsages::RENDER_WORLD,
        ..Image::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_layer_atlas_still_has_an_array_view() {
        let layout = AtlasLayout::with_dimensions(UVec2::new(2, 2), 3, 1, 1);
        let image = atlas_image(&layout);
        assert!(image.data.is_none());
        assert!(!image.copy_on_resize);
        assert!(
            image
                .texture_descriptor
                .usage
                .contains(TextureUsages::COPY_SRC)
        );
        let size = image.texture_descriptor.size;
        assert_eq!(size.depth_or_array_layers, 2);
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
    }

    #[test]
    fn byte_size_counts_every_layer() {
        let layout = AtlasLayout::with_dimensions(UVec2::new(8, 8), 4, 3, 2);
        assert_eq!(layout.byte_size(), 32 * 24 * 2 * 4);
    }

    #[test]
    fn byte_size_counts_the_padding_layer_of_a_one_layer_layout() {
        let layout = AtlasLayout::with_dimensions(UVec2::new(8, 8), 4, 3, 1);
        assert_eq!(layout.layer_count(), 1);
        assert_eq!(layout.byte_size(), 32 * 24 * 2 * 4);
    }

    #[test]
    fn texture_has_at_least_two_layers() {
        let one = AtlasLayout::with_dimensions(UVec2::new(8, 8), 4, 3, 1);
        assert_eq!(one.texture_layer_count(), 2);
        assert_eq!(
            atlas_image(&one)
                .texture_descriptor
                .size
                .depth_or_array_layers,
            2
        );
        let three = AtlasLayout::with_dimensions(UVec2::new(8, 8), 4, 3, 3);
        assert_eq!(three.texture_layer_count(), 3);
        assert_eq!(
            atlas_image(&three)
                .texture_descriptor
                .size
                .depth_or_array_layers,
            3
        );
    }

    #[test]
    fn positions_follow_rows_then_layers() {
        let layout = AtlasLayout::with_dimensions(UVec2::new(8, 8), 4, 3, 2);
        assert_eq!(layout.position(0).pixel_origin, UVec2::new(0, 0));
        assert_eq!(layout.position(3).pixel_origin, UVec2::new(24, 0));
        assert_eq!(layout.position(4).pixel_origin, UVec2::new(0, 8));
        let second_layer = layout.position(12);
        assert_eq!(second_layer.layer, 1);
        assert_eq!(second_layer.pixel_origin, UVec2::new(0, 0));
    }
}
