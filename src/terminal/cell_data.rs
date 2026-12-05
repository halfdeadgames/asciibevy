//! Packs grid cells into the texels of the cell data texture that the grid shader reads.
//!
//! Each cell is one `Rgba32Uint` texel, rows top-down in the grid's own order:
//! red is the glyph's atlas spot, green the foreground color, blue the background color, and
//! alpha holds the glyph tint and the text decoration flags:
//!
//! - bit 0 is the tint: 0 multiplies the glyph by the foreground, 1 keeps the glyph's own colors;
//! - bits 1 to 8 are the [`CellStyle`](super::CellStyle) bits (bit 1 underline, bit 2
//!   strikethrough, the rest reserved);
//! - bits 9 to 31 are reserved and zero.
//!
//! A color is packed as sRGB bytes, red in the lowest byte. sRGB keeps more precision in
//! dark shades than 8-bit linear would; the shader decodes the bytes to linear light.
//!
//! Packing a cell may add its glyph to the font's atlas, so it needs the atlas mutably.

use bevy::{
    asset::RenderAssetUsages,
    color::ColorToPacked,
    image::ImageSampler,
    prelude::*,
    render::render_resource::{
        Extent3d, TextureDescriptor, TextureDimension, TextureFormat, TextureUsages,
    },
};

use super::{
    cell_style::CellWidth,
    font::LoadedFont,
    font_atlas::{FontAtlas, GlyphHalf},
    grid::{Cell, GlyphTint},
};

/// The bytes one cell takes in the cell data texture.
pub(crate) const CELL_BYTES: usize = 16;

fn pack_color(color: Color) -> u32 {
    u32::from_le_bytes(color.to_srgba().to_u8_array())
}

/// How far the style bits are shifted up in the alpha channel; bit 0 holds the tint.
const STYLE_SHIFT: u32 = 1;

/// The atlas spot that draws `cell`. A wide lead draws the left half of its glyph. A wide
/// continuation stores a space, so it draws the right half of the glyph of `left`, the cell on its
/// left, when that cell is a wide lead; any other cell draws its glyph whole.
fn spot_for_cell(
    cell: &Cell,
    left: Option<&Cell>,
    font: &LoadedFont,
    atlas: &mut FontAtlas,
) -> u32 {
    match (cell.width(), left) {
        (CellWidth::WideLead, _) => atlas.spot_for_half(font, cell.glyph(), GlyphHalf::Left),
        (CellWidth::WideContinuation, Some(lead)) if lead.width() == CellWidth::WideLead => {
            atlas.spot_for_half(font, lead.glyph(), GlyphHalf::Right)
        }
        _ => atlas.spot_for_character(font, cell.glyph()),
    }
}

/// The four texel channels of one cell: glyph spot, foreground, background, and the tint with
/// the style flags (see the module docs for the bit layout). `left` is the cell to the left in
/// the same row, if any; a wide continuation needs it to find its glyph.
pub(crate) fn pack_cell(
    cell: &Cell,
    left: Option<&Cell>,
    font: &LoadedFont,
    atlas: &mut FontAtlas,
) -> [u32; 4] {
    let tint_bit = match cell.tint() {
        GlyphTint::Foreground => 0,
        GlyphTint::OwnColors => 1,
    };
    [
        spot_for_cell(cell, left, font, atlas),
        pack_color(cell.foreground()),
        pack_color(cell.background()),
        tint_bit | (u32::from(cell.style().bits()) << STYLE_SHIFT),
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
///
/// `row_width` is the grid's width in cells: the first cell of a row has no left neighbor, even
/// though the cell before it in `cells` exists.
pub(crate) fn pack_cells(
    cells: &[Cell],
    row_width: usize,
    font: &LoadedFont,
    atlas: &mut FontAtlas,
) -> Vec<u8> {
    cells
        .iter()
        .enumerate()
        .flat_map(|(index, cell)| {
            let left = (row_width != 0 && index % row_width != 0)
                .then(|| cells.get(index - 1))
                .flatten();
            texel_bytes(pack_cell(cell, left, font, atlas))
        })
        .collect()
}

/// Rewrites the bytes of the cell at `cell_index` in `data`. `left` is the cell to its left in
/// the same row, as for [`pack_cell`]. Rewriting a wide lead does not touch its continuation:
/// the caller rewrites that cell too, so both halves stay in step.
///
/// Returns whether the bytes differed. An index past the end of `data` changes nothing and
/// returns `false`.
pub(crate) fn rewrite_cell(
    data: &mut [u8],
    cell_index: usize,
    cell: &Cell,
    left: Option<&Cell>,
    font: &LoadedFont,
    atlas: &mut FontAtlas,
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
    let wanted = texel_bytes(pack_cell(cell, left, font, atlas));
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
    use crate::terminal::{
        cell_style::CellStyle,
        font::{roomy_test_font_with_atlas, test_generated_font_with_atlas},
        glyph_generator::{GlyphGenerator, GlyphPixels},
    };

    /// `pack_cell` for a cell with no left neighbor.
    fn pack_cell(cell: &Cell, font: &LoadedFont, atlas: &mut FontAtlas) -> [u32; 4] {
        super::pack_cell(cell, None, font, atlas)
    }

    /// `pack_cells` for cells that form one row.
    fn pack_cells(cells: &[Cell], font: &LoadedFont, atlas: &mut FontAtlas) -> Vec<u8> {
        super::pack_cells(cells, cells.len(), font, atlas)
    }

    /// `rewrite_cell` for a cell with no left neighbor.
    fn rewrite_cell(
        data: &mut [u8],
        cell_index: usize,
        cell: &Cell,
        font: &LoadedFont,
        atlas: &mut FontAtlas,
    ) -> bool {
        super::rewrite_cell(data, cell_index, cell, None, font, atlas)
    }

    /// Draws only '中', in a canvas of any width.
    struct WideGenerator;

    impl GlyphGenerator for WideGenerator {
        fn draw_glyph(&self, character: char, pixels: &mut GlyphPixels) -> bool {
            if character == '中' {
                pixels.rgba_bytes_mut().fill(9);
            }
            character == '中'
        }
    }

    fn wide_font() -> (LoadedFont, FontAtlas) {
        let limits = crate::terminal::atlas::AtlasLimits {
            maximum_dimension: 64,
            maximum_layers: 2,
        };
        test_generated_font_with_atlas(
            UVec2::new(2, 2),
            &[Some('a'), Some('?')],
            std::sync::Arc::new(WideGenerator),
            limits,
            None,
        )
    }

    fn wide_pair() -> (Cell, Cell) {
        let lead = cell('中', Color::WHITE, Color::BLACK).with_width(CellWidth::WideLead);
        let continuation = lead.with_glyph(' ').with_width(CellWidth::WideContinuation);
        (lead, continuation)
    }

    #[test]
    fn a_wide_lead_packs_the_left_half_and_its_continuation_the_right_half() {
        let (font, mut atlas) = wide_font();
        let (lead, continuation) = wide_pair();
        let lead_spot = super::pack_cell(&lead, None, &font, &mut atlas)[0];
        let continuation_spot = super::pack_cell(&continuation, Some(&lead), &font, &mut atlas)[0];
        assert_ne!(lead_spot, continuation_spot);
        assert_eq!(lead_spot, atlas.spot_for_half(&font, '中', GlyphHalf::Left));
        assert_eq!(
            continuation_spot,
            atlas.spot_for_half(&font, '中', GlyphHalf::Right)
        );
    }

    #[test]
    fn a_continuation_without_a_lead_draws_a_blank_space() {
        let (font, mut atlas) = wide_font();
        let (_, continuation) = wide_pair();
        let alone = super::pack_cell(&continuation, None, &font, &mut atlas)[0];
        assert_eq!(alone, atlas.spot_for_character(&font, ' '));
    }

    #[test]
    fn a_single_cell_never_uses_halves() {
        let (font, mut atlas) = wide_font();
        let single = cell('中', Color::WHITE, Color::BLACK);
        let spot = super::pack_cell(&single, None, &font, &mut atlas)[0];
        assert_eq!(spot, atlas.spot_for_character(&font, '中'));
    }

    #[test]
    fn whole_grids_pack_a_wide_pair_as_two_halves() {
        let (font, mut atlas) = wide_font();
        let (lead, continuation) = wide_pair();
        let data = pack_cells(&[lead, continuation], &font, &mut atlas);
        let left = atlas.spot_for_half(&font, '中', GlyphHalf::Left);
        let right = atlas.spot_for_half(&font, '中', GlyphHalf::Right);
        assert_eq!(data[0], u8::try_from(left).unwrap());
        assert_eq!(data[CELL_BYTES], u8::try_from(right).unwrap());
    }

    #[test]
    fn a_continuation_at_the_start_of_a_row_ignores_the_last_cell_of_the_row_above() {
        let (font, mut atlas) = wide_font();
        let (lead, continuation) = wide_pair();
        // A grid one cell wide: the "lead" is the row above the "continuation".
        let data = super::pack_cells(&[lead, continuation], 1, &font, &mut atlas);
        let blank = atlas.spot_for_character(&font, ' ');
        assert_eq!(data[CELL_BYTES], u8::try_from(blank).unwrap());
    }

    #[test]
    fn rewriting_a_lead_and_then_its_continuation_keeps_the_halves_in_step() {
        let (font, mut atlas) = wide_font();
        let (lead, continuation) = wide_pair();
        let plain = cell('a', Color::WHITE, Color::BLACK);
        let mut data = pack_cells(&[plain, plain], &font, &mut atlas);
        assert!(super::rewrite_cell(
            &mut data, 0, &lead, None, &font, &mut atlas
        ));
        assert!(super::rewrite_cell(
            &mut data,
            1,
            &continuation,
            Some(&lead),
            &font,
            &mut atlas
        ));
        let left = atlas.spot_for_half(&font, '中', GlyphHalf::Left);
        let right = atlas.spot_for_half(&font, '中', GlyphHalf::Right);
        assert_eq!(data[0], u8::try_from(left).unwrap());
        assert_eq!(data[CELL_BYTES], u8::try_from(right).unwrap());
    }

    /// 'a', 'b', and the fallback glyph '?' (sheet slot 2, atlas spot 0).
    fn test_font() -> (LoadedFont, FontAtlas) {
        roomy_test_font_with_atlas(&[Some('a'), Some('b'), Some('?')], '?')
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
        let (font, mut atlas) = test_font();
        let texel = pack_cell(&packed, &font, &mut atlas);
        assert_eq!(texel, [1, 0x0403_0201, 0x0807_0605, 0]);
        assert_eq!(
            texel_bytes(texel),
            [1, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8, 0, 0, 0, 0]
        );
    }

    #[test]
    fn the_tint_is_packed_into_the_fourth_channel() {
        let (font, mut atlas) = test_font();
        let plain = cell('a', Color::WHITE, Color::BLACK);
        let own_colors = plain.with_tint(GlyphTint::OwnColors);
        assert_eq!(pack_cell(&plain, &font, &mut atlas)[3], 0);
        assert_eq!(pack_cell(&own_colors, &font, &mut atlas)[3], 1);
    }

    #[test]
    fn the_tint_and_style_bits_share_the_fourth_channel() {
        let (font, mut atlas) = test_font();
        let plain = cell('a', Color::WHITE, Color::BLACK);
        let expectations = [
            (CellStyle::NONE, GlyphTint::Foreground, 0b000),
            (CellStyle::NONE, GlyphTint::OwnColors, 0b001),
            (CellStyle::UNDERLINE, GlyphTint::Foreground, 0b010),
            (CellStyle::UNDERLINE, GlyphTint::OwnColors, 0b011),
            (CellStyle::STRIKETHROUGH, GlyphTint::Foreground, 0b100),
            (CellStyle::STRIKETHROUGH, GlyphTint::OwnColors, 0b101),
            (
                CellStyle::UNDERLINE | CellStyle::STRIKETHROUGH,
                GlyphTint::Foreground,
                0b110,
            ),
            (
                CellStyle::UNDERLINE | CellStyle::STRIKETHROUGH,
                GlyphTint::OwnColors,
                0b111,
            ),
        ];
        for (style, tint, expected) in expectations {
            let styled = plain.with_style(style).with_tint(tint);
            assert_eq!(pack_cell(&styled, &font, &mut atlas)[3], expected);
        }
    }

    #[test]
    fn the_style_survives_rewriting_a_cell() {
        let (font, mut atlas) = test_font();
        let plain = cell('a', Color::WHITE, Color::BLACK);
        let underlined = plain.with_style(CellStyle::UNDERLINE);
        let mut data = pack_cells(&[plain], &font, &mut atlas);
        assert!(rewrite_cell(&mut data, 0, &underlined, &font, &mut atlas));
        let alpha_bytes = &data[12..16];
        assert_eq!(alpha_bytes, 0b010_u32.to_le_bytes());
        assert!(!rewrite_cell(&mut data, 0, &underlined, &font, &mut atlas));
        assert!(rewrite_cell(&mut data, 0, &plain, &font, &mut atlas));
        assert_eq!(&data[12..16], 0_u32.to_le_bytes());
    }

    #[test]
    fn missing_characters_use_the_fallback_spot() {
        let (font, mut atlas) = test_font();
        let texel = pack_cell(&cell('z', Color::WHITE, Color::BLACK), &font, &mut atlas);
        assert_eq!(texel[0], 0);
    }

    #[test]
    fn whole_grids_keep_cell_order() {
        let (font, mut atlas) = test_font();
        let cells = [
            cell('a', Color::WHITE, Color::BLACK),
            cell('b', Color::WHITE, Color::BLACK),
            cell('a', Color::WHITE, Color::BLACK),
        ];
        let data = pack_cells(&cells, &font, &mut atlas);
        assert_eq!(data.len(), 3 * CELL_BYTES);
        // Spots go out in first-use order after the fallback glyph's spot 0.
        assert_eq!(data[0], 1);
        assert_eq!(data[CELL_BYTES], 2);
        assert_eq!(data[2 * CELL_BYTES], 1);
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
        let (font, mut atlas) = test_font();
        let before = cell('a', Color::WHITE, Color::BLACK);
        let after = cell('b', Color::WHITE, Color::BLACK);
        let mut data = pack_cells(&[before, before], &font, &mut atlas);

        assert!(!rewrite_cell(&mut data, 1, &before, &font, &mut atlas));
        assert!(rewrite_cell(&mut data, 1, &after, &font, &mut atlas));
        assert_eq!(data[CELL_BYTES], 2);
        assert_eq!(data[0], 1);
        assert!(!rewrite_cell(&mut data, 1, &after, &font, &mut atlas));
    }

    #[test]
    fn rewriting_out_of_range_changes_nothing() {
        let (font, mut atlas) = test_font();
        let some_cell = cell('b', Color::WHITE, Color::BLACK);
        let mut data = vec![0; 2 * CELL_BYTES];
        assert!(!rewrite_cell(&mut data, 2, &some_cell, &font, &mut atlas));
        assert!(!rewrite_cell(
            &mut data,
            usize::MAX,
            &some_cell,
            &font,
            &mut atlas
        ));
        assert!(data.iter().all(|byte| *byte == 0));
        assert_eq!(atlas.glyph_count(), 1, "no glyph is added for a bad index");
    }
}
