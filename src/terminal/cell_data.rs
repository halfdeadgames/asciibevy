//! Packs grid cells into the texels of the cell data texture that the grid shader reads.
//!
//! Each cell is one `Rgba32Uint` texel, rows top-down in the grid's own order:
//! red is the glyph slot, green the foreground color, blue the background color, alpha spare.
//! A color is packed like Bevy's `TilemapChunk` does it: sRGB bytes, red in the lowest byte.

use bevy::{
    asset::RenderAssetUsages,
    color::ColorToPacked,
    image::ImageSampler,
    prelude::*,
    render::render_resource::{
        Extent3d, TextureDescriptor, TextureDimension, TextureFormat, TextureUsages,
    },
};

use super::{font::LoadedFont, grid::Cell};

/// The bytes one cell takes in the cell data texture.
pub(crate) const CELL_BYTES: usize = 16;

fn pack_color(color: Color) -> u32 {
    u32::from_le_bytes(color.to_srgba().to_u8_array())
}

/// The four texel channels of one cell: glyph slot, foreground, background, and a spare zero.
pub(crate) fn pack_cell(cell: &Cell, font: &LoadedFont) -> [u32; 4] {
    [
        u32::from(font.slot_for(cell.glyph)),
        pack_color(cell.foreground),
        pack_color(cell.background),
        0,
    ]
}

fn texel_bytes(texel: [u32; 4]) -> [u8; CELL_BYTES] {
    let mut bytes = [0_u8; CELL_BYTES];
    for (channel_bytes, channel) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(texel) {
        *channel_bytes = channel.to_le_bytes();
    }
    bytes
}

/// The texture bytes of every cell, in the order of `cells`.
pub(crate) fn pack_cells(cells: &[Cell], font: &LoadedFont) -> Vec<u8> {
    cells
        .iter()
        .flat_map(|cell| texel_bytes(pack_cell(cell, font)))
        .collect()
}

/// Rewrites the bytes of the cell at `cell_index` in `data`.
///
/// Returns whether the bytes differed. An index past the end of `data` changes nothing and
/// returns `false`.
pub(crate) fn rewrite_cell(
    data: &mut [u8],
    cell_index: usize,
    cell: &Cell,
    font: &LoadedFont,
) -> bool {
    let Some(start) = cell_index.checked_mul(CELL_BYTES) else {
        return false;
    };
    let Some(end) = start.checked_add(CELL_BYTES) else {
        return false;
    };
    let Some(current) = data.get_mut(start..end) else {
        return false;
    };
    let wanted = texel_bytes(pack_cell(cell, font));
    if current == wanted {
        return false;
    }
    current.copy_from_slice(&wanted);
    true
}

/// Builds the cell data texture for a grid of `width` by `height` cells from packed `data`.
pub(crate) fn cell_data_image(width: u32, height: u32, data: Vec<u8>) -> Image {
    Image {
        data: Some(data),
        texture_descriptor: TextureDescriptor {
            label: None,
            size: Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::Rgba32Uint,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            view_formats: &[],
        },
        sampler: ImageSampler::nearest(),
        asset_usage: RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD,
        ..Image::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_font() -> LoadedFont {
        let slots = vec![Some('a'), Some('b'), Some('?')];
        LoadedFont::new(Handle::default(), UVec2::new(8, 16), slots, '?', 2)
    }

    fn cell(glyph: char, foreground: Color, background: Color) -> Cell {
        Cell::new(glyph, foreground, background)
    }

    #[test]
    fn a_cell_packs_to_known_bytes() {
        let packed = cell(
            'b',
            Color::srgba_u8(1, 2, 3, 4),
            Color::srgba_u8(5, 6, 7, 8),
        );
        let texel = pack_cell(&packed, &test_font());
        assert_eq!(texel, [1, 0x0403_0201, 0x0807_0605, 0]);
        assert_eq!(
            texel_bytes(texel),
            [1, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8, 0, 0, 0, 0]
        );
    }

    #[test]
    fn missing_characters_use_the_fallback_slot() {
        let texel = pack_cell(&cell('z', Color::WHITE, Color::BLACK), &test_font());
        assert_eq!(texel[0], 2);
    }

    #[test]
    fn whole_grids_keep_cell_order() {
        let font = test_font();
        let cells = [
            cell('a', Color::WHITE, Color::BLACK),
            cell('b', Color::WHITE, Color::BLACK),
            cell('a', Color::WHITE, Color::BLACK),
        ];
        let data = pack_cells(&cells, &font);
        assert_eq!(data.len(), 3 * CELL_BYTES);
        assert_eq!(data[0], 0);
        assert_eq!(data[CELL_BYTES], 1);
        assert_eq!(data[2 * CELL_BYTES], 0);
    }

    #[test]
    fn image_describes_the_grid() {
        let image = cell_data_image(3, 2, vec![0; 6 * CELL_BYTES]);
        assert_eq!(image.texture_descriptor.size.width, 3);
        assert_eq!(image.texture_descriptor.size.height, 2);
        assert_eq!(image.texture_descriptor.size.depth_or_array_layers, 1);
        assert_eq!(image.texture_descriptor.format, TextureFormat::Rgba32Uint);
        assert_eq!(image.texture_descriptor.mip_level_count, 1);
        assert_eq!(image.data.map(|data| data.len()), Some(6 * CELL_BYTES));
    }

    #[test]
    fn rewriting_reports_whether_bytes_differed() {
        let font = test_font();
        let before = cell('a', Color::WHITE, Color::BLACK);
        let after = cell('b', Color::WHITE, Color::BLACK);
        let mut data = pack_cells(&[before, before], &font);

        assert!(!rewrite_cell(&mut data, 1, &before, &font));
        assert!(rewrite_cell(&mut data, 1, &after, &font));
        assert_eq!(data[CELL_BYTES], 1);
        assert_eq!(data[0], 0);
        assert!(!rewrite_cell(&mut data, 1, &after, &font));
    }

    #[test]
    fn rewriting_out_of_range_changes_nothing() {
        let font = test_font();
        let some_cell = cell('b', Color::WHITE, Color::BLACK);
        let mut data = vec![0; 2 * CELL_BYTES];
        assert!(!rewrite_cell(&mut data, 2, &some_cell, &font));
        assert!(!rewrite_cell(&mut data, usize::MAX, &some_cell, &font));
        assert!(data.iter().all(|byte| *byte == 0));
    }
}
