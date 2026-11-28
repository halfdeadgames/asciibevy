//! The two generated fonts of the atlas stress scene. Both draw only the characters from
//! U+4E00 up, so everything below comes from the Saiksistt fallback.

use bevy::prelude::*;

use crate::terminal::{GlyphGenerator, GlyphPixels};

/// The first code point either generator draws.
pub const FIRST_GENERATED_CODE_POINT: u32 = 0x4E00;

const WHITE_BYTES: [u8; 4] = [255; 4];
const BYTES_PER_PIXEL: usize = 4;
const DIGIT_WIDTH: u32 = 3;
const DIGIT_HEIGHT: u32 = 5;
const DIGIT_GAP: u32 = 1;
const BLOCK_ROWS: u32 = 2;
const SHORT_DIGIT_COUNT: u32 = 4;
const LONG_DIGIT_COUNT: u32 = 6;
const FIRST_LONG_CODE_POINT: u32 = 0x1_0000;
const BITS_PER_HEX_DIGIT: u32 = 4;

/// Hex digits 0 to F, five rows each, with the left pixel in bit 2.
const DIGIT_ROWS: [[u8; 5]; 16] = [
    [0b111, 0b101, 0b101, 0b101, 0b111],
    [0b010, 0b110, 0b010, 0b010, 0b111],
    [0b111, 0b001, 0b111, 0b100, 0b111],
    [0b111, 0b001, 0b111, 0b001, 0b111],
    [0b101, 0b101, 0b111, 0b001, 0b001],
    [0b111, 0b100, 0b111, 0b001, 0b111],
    [0b111, 0b100, 0b111, 0b101, 0b111],
    [0b111, 0b001, 0b001, 0b001, 0b001],
    [0b111, 0b101, 0b111, 0b101, 0b111],
    [0b111, 0b101, 0b111, 0b001, 0b111],
    [0b010, 0b101, 0b111, 0b101, 0b101],
    [0b110, 0b101, 0b110, 0b101, 0b110],
    [0b011, 0b100, 0b100, 0b100, 0b011],
    [0b110, 0b101, 0b101, 0b101, 0b110],
    [0b111, 0b100, 0b110, 0b100, 0b111],
    [0b111, 0b100, 0b110, 0b100, 0b100],
];

/// Fills about half of each glyph's pixels with a pattern that depends only on the character.
pub struct NoiseGenerator;

impl GlyphGenerator for NoiseGenerator {
    fn draw_glyph(&self, character: char, pixels: &mut GlyphPixels) -> bool {
        let code_point = u64::from(character);
        if code_point < u64::from(FIRST_GENERATED_CODE_POINT) {
            return false;
        }
        let bytes = pixels.rgba_bytes_mut();
        for (index, pixel) in bytes
            .as_chunks_mut::<BYTES_PER_PIXEL>()
            .0
            .iter_mut()
            .enumerate()
        {
            if pixel_is_set(code_point, index as u64) {
                *pixel = WHITE_BYTES;
            }
        }
        true
    }
}

// Each character is drawn once, but a redraw after graphics device loss would call the generator
// again, so the pattern must be a pure function of the character: a random stream would draw
// different pixels the second time.
fn pixel_is_set(code_point: u64, pixel_index: u64) -> bool {
    mix((code_point << 16) | pixel_index) & 1 == 1
}

/// The splitmix64 finalizer: spreads every input bit over the whole output.
fn mix(seed: u64) -> u64 {
    let mut value = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
    value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    value ^ (value >> 31)
}

/// Draws a box outline with the character's code point in hex inside it.
pub struct CodePointBoxGenerator;

impl GlyphGenerator for CodePointBoxGenerator {
    fn draw_glyph(&self, character: char, pixels: &mut GlyphPixels) -> bool {
        let code_point = u32::from(character);
        if code_point < FIRST_GENERATED_CODE_POINT {
            return false;
        }
        draw_outline(pixels);
        draw_hex_digits(pixels, code_point);
        true
    }
}

fn draw_outline(pixels: &mut GlyphPixels) {
    let size = pixels.size();
    for x in 0..size.x {
        pixels.set_pixel(x, 0, Color::WHITE);
        pixels.set_pixel(x, size.y - 1, Color::WHITE);
    }
    for y in 0..size.y {
        pixels.set_pixel(0, y, Color::WHITE);
        pixels.set_pixel(size.x - 1, y, Color::WHITE);
    }
}

fn digit_count(code_point: u32) -> u32 {
    if code_point < FIRST_LONG_CODE_POINT {
        SHORT_DIGIT_COUNT
    } else {
        LONG_DIGIT_COUNT
    }
}

/// The top-left corner and size of the digit block, centered in a cell of `cell_size`.
pub fn digit_block(code_point: u32, cell_size: UVec2) -> (UVec2, UVec2) {
    let columns = digit_count(code_point) / BLOCK_ROWS;
    let size = UVec2::new(
        columns * DIGIT_WIDTH + (columns - 1) * DIGIT_GAP,
        BLOCK_ROWS * DIGIT_HEIGHT + (BLOCK_ROWS - 1) * DIGIT_GAP,
    );
    (cell_size.saturating_sub(size) / 2, size)
}

fn draw_hex_digits(pixels: &mut GlyphPixels, code_point: u32) {
    let count = digit_count(code_point);
    let columns = count / BLOCK_ROWS;
    let (origin, _) = digit_block(code_point, pixels.size());
    for position in 0..count {
        let shift = BITS_PER_HEX_DIGIT * (count - 1 - position);
        let digit = ((code_point >> shift) & 0xF) as usize;
        let digit_origin = UVec2::new(
            origin.x + (position % columns) * (DIGIT_WIDTH + DIGIT_GAP),
            origin.y + (position / columns) * (DIGIT_HEIGHT + DIGIT_GAP),
        );
        draw_digit(pixels, DIGIT_ROWS[digit], digit_origin);
    }
}

fn draw_digit(pixels: &mut GlyphPixels, rows: [u8; 5], origin: UVec2) {
    for (row, bits) in (0..DIGIT_HEIGHT).zip(rows) {
        for column in 0..DIGIT_WIDTH {
            if (bits >> (DIGIT_WIDTH - 1 - column)) & 1 == 1 {
                pixels.set_pixel(origin.x + column, origin.y + row, Color::WHITE);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CELL: UVec2 = UVec2::new(16, 16);

    fn render(generator: &impl GlyphGenerator, character: char) -> Option<Vec<u8>> {
        let mut bytes = vec![0; (CELL.x * CELL.y) as usize * BYTES_PER_PIXEL];
        let drawn = generator.draw_glyph(character, &mut GlyphPixels::new(CELL, &mut bytes));
        drawn.then_some(bytes)
    }

    fn set_pixel_count(bytes: &[u8]) -> usize {
        bytes
            .as_chunks::<BYTES_PER_PIXEL>()
            .0
            .iter()
            .filter(|pixel| **pixel == WHITE_BYTES)
            .count()
    }

    #[test]
    fn both_generators_decline_below_the_first_code_point() {
        for character in ['A', '\u{4DFF}', '\u{0}'] {
            assert!(render(&NoiseGenerator, character).is_none());
            assert!(render(&CodePointBoxGenerator, character).is_none());
        }
    }

    #[test]
    fn both_generators_draw_the_same_pixels_twice() {
        for character in ['\u{4E00}', '\u{10FFFF}'] {
            let noise = render(&NoiseGenerator, character);
            assert!(noise.is_some());
            assert_eq!(noise, render(&NoiseGenerator, character));
            let boxed = render(&CodePointBoxGenerator, character);
            assert!(boxed.is_some());
            assert_eq!(boxed, render(&CodePointBoxGenerator, character));
        }
    }

    #[test]
    fn digit_block_lies_inside_the_outline() {
        for code_point in [0x4E00, 0xFFFF, 0x1_0000, 0x10_FFFF] {
            let (origin, size) = digit_block(code_point, CELL);
            assert!(origin.x >= 1 && origin.y >= 1);
            assert!(origin.x + size.x < CELL.x);
            assert!(origin.y + size.y < CELL.y);
        }
    }

    #[test]
    fn box_glyph_draws_the_outline_and_digits() {
        for character in ['\u{4E00}', '\u{10FFFF}'] {
            let bytes = render(&CodePointBoxGenerator, character).unwrap_or_default();
            let outline = 4 * 16 - 4;
            assert!(set_pixel_count(&bytes) > outline);
            let (origin, size) = digit_block(u32::from(character), CELL);
            let digit_pixels = (origin.y..origin.y + size.y)
                .flat_map(|y| (origin.x..origin.x + size.x).map(move |x| (x, y)))
                .filter(|(x, y)| {
                    let start = ((y * CELL.x + x) as usize) * BYTES_PER_PIXEL;
                    bytes[start..start + BYTES_PER_PIXEL] == WHITE_BYTES
                })
                .count();
            assert!(digit_pixels > 0);
        }
    }

    #[test]
    fn noise_glyph_sets_roughly_half_its_pixels() {
        for character in ['\u{4E00}', '\u{9999}', '\u{10FFFF}'] {
            let bytes = render(&NoiseGenerator, character).unwrap_or_default();
            let share = set_pixel_count(&bytes) as f32 / 256.0;
            assert!((0.3..=0.7).contains(&share), "{character:?} set {share}");
        }
    }
}
