//! TrueType fonts as a glyph source: a `.ttf` file is drawn into glyph cells on demand.
//!
//! Register one with
//! [`GlyphSheetAppExt::register_true_type_font`](super::GlyphSheetAppExt::register_true_type_font).
//! The font's outlines are drawn at a fixed pixel height into cells whose size comes from the font
//! itself: the width is the advance of `0` and the height is ascent plus descent, both rounded up.
//! Every glyph sits on one shared baseline. A character the font does not map, and a glyph that
//! only has a color bitmap, is declined, so the closest Saiksistt font draws it instead.
//! Shaping, ligatures, right-to-left text, and color fonts are not supported.

use std::{
    fmt,
    sync::{Mutex, PoisonError},
};

use bevy::prelude::*;
use swash::{
    CacheKey, FontRef,
    scale::{Render, ScaleContext, Source, image::Content},
    zeno::Format,
};

use super::glyph_generator::{GlyphGenerator, GlyphPixels};

const BYTES_PER_PIXEL: usize = 4;
const MINIMUM_PIXEL_HEIGHT: u32 = 1;
/// Glyph id 0 is the font's "missing glyph" box, which is never drawn.
const MISSING_GLYPH: u16 = 0;
const OUTLINE_ONLY: [Source; 1] = [Source::Outline];

/// How the soft edge of a glyph's outline becomes pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TrueTypeEdges {
    /// Pixels are white with an alpha equal to how much of the pixel the outline covers, so
    /// edges are anti-aliased.
    #[default]
    Smooth,
    /// Pixels are fully opaque white where the coverage (0 to 255) is at least `threshold`, and
    /// fully clear elsewhere, so edges are crisp like a pixel font.
    Hard {
        /// The least coverage, from 1 to 255, that still draws a pixel. A pixel with no coverage
        /// never draws, so 0 acts like 1.
        threshold: u8,
    },
}

/// How a TrueType font is drawn: the pixel height and the edge mode.
///
/// Fields are private; build one with [`TrueTypeSettings::new`] and the `with_*` methods.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrueTypeSettings {
    pixel_height: u32,
    edges: TrueTypeEdges,
}

impl TrueTypeSettings {
    /// Settings for glyphs drawn `pixel_height` pixels per em, with smooth edges. A height of 0 is
    /// raised to 1.
    pub fn new(pixel_height: u32) -> Self {
        Self {
            pixel_height: pixel_height.max(MINIMUM_PIXEL_HEIGHT),
            edges: TrueTypeEdges::default(),
        }
    }

    /// These settings with another edge mode.
    #[must_use]
    pub fn with_edges(mut self, edges: TrueTypeEdges) -> Self {
        self.edges = edges;
        self
    }

    /// These settings with another pixel height. A height of 0 is raised to 1.
    #[must_use]
    pub fn with_pixel_height(mut self, pixel_height: u32) -> Self {
        self.pixel_height = pixel_height.max(MINIMUM_PIXEL_HEIGHT);
        self
    }

    /// The pixels per em, at least 1.
    pub fn pixel_height(&self) -> u32 {
        self.pixel_height
    }

    /// The edge mode.
    pub fn edges(&self) -> TrueTypeEdges {
        self.edges
    }
}

/// Why font bytes cannot be used as a TrueType font.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrueTypeError {
    /// The bytes are not a TrueType or OpenType font file.
    NotAFont,
    /// The font has no glyph for `0`, which sets the cell width.
    NoZeroGlyph,
}

impl fmt::Display for TrueTypeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAFont => write!(formatter, "the data is not a TrueType or OpenType font"),
            Self::NoZeroGlyph => write!(
                formatter,
                "the font has no glyph for '0', which sets the cell width"
            ),
        }
    }
}

impl std::error::Error for TrueTypeError {}

/// Draws the glyphs of one TrueType font into cells.
///
/// The scaling context sits in a `Mutex` because [`GlyphGenerator`] takes `&self` and must be
/// `Sync`; drawing runs on the main thread, so the lock is never contended.
pub struct TrueTypeGlyphGenerator {
    data: Vec<u8>,
    offset: u32,
    key: CacheKey,
    settings: TrueTypeSettings,
    cell_size: UVec2,
    baseline_row: i32,
    scale_context: Mutex<ScaleContext>,
}

impl TrueTypeGlyphGenerator {
    /// Reads the first font of `data` (a `.ttf`, `.otf`, or collection file) and measures its
    /// cells at the pixel height of `settings`.
    ///
    /// # Errors
    /// Returns [`TrueTypeError::NotAFont`] when `data` is not a font, and
    /// [`TrueTypeError::NoZeroGlyph`] when the font has no glyph for `0`.
    pub fn from_bytes(data: Vec<u8>, settings: TrueTypeSettings) -> Result<Self, TrueTypeError> {
        let (offset, key, cell_size, baseline_row) = {
            let font = FontRef::from_index(&data, 0).ok_or(TrueTypeError::NotAFont)?;
            let zero_glyph = font.charmap().map('0');
            if zero_glyph == MISSING_GLYPH {
                return Err(TrueTypeError::NoZeroGlyph);
            }
            let pixels_per_em = settings.pixel_height as f32;
            let metrics = font.metrics(&[]).scale(pixels_per_em);
            let advance = font
                .glyph_metrics(&[])
                .scale(pixels_per_em)
                .advance_width(zero_glyph);
            let ascent = metrics.ascent.abs();
            let descent = metrics.descent.abs();
            let cell_size = UVec2::new(
                (advance.ceil() as u32).max(1),
                ((ascent + descent).ceil() as u32).max(1),
            );
            let baseline_row = (ascent.ceil() as u32).min(cell_size.y);
            (
                font.offset,
                font.key,
                cell_size,
                i32::try_from(baseline_row).unwrap_or(i32::MAX),
            )
        };
        Ok(Self {
            data,
            offset,
            key,
            settings,
            cell_size,
            baseline_row,
            scale_context: Mutex::new(ScaleContext::new()),
        })
    }

    /// The size in pixels of one glyph cell: width, then height.
    pub fn cell_size(&self) -> UVec2 {
        self.cell_size
    }

    fn font_ref(&self) -> FontRef<'_> {
        FontRef {
            data: &self.data,
            offset: self.offset,
            // The same key every time lets the scaling context reuse its cached font data.
            key: self.key,
        }
    }

    /// The alpha byte for a coverage byte, or `None` when the pixel stays clear.
    fn alpha_for(&self, coverage: u8) -> Option<u8> {
        let alpha = match self.settings.edges {
            TrueTypeEdges::Smooth => coverage,
            TrueTypeEdges::Hard { threshold } => {
                // A pixel with no coverage never draws, so a threshold of 0 acts like 1.
                if coverage > 0 && coverage >= threshold {
                    u8::MAX
                } else {
                    0
                }
            }
        };
        (alpha > 0).then_some(alpha)
    }
}

/// The x offset of a glyph's pen start: 0, or negative to center a glyph wider than the cell.
fn horizontal_origin(advance: f32, cell_width: u32) -> i32 {
    let overflow = advance - cell_width as f32;
    if overflow > 0.0 {
        -((overflow / 2.0).round() as i32)
    } else {
        0
    }
}

impl GlyphGenerator for TrueTypeGlyphGenerator {
    fn draw_glyph(&self, character: char, pixels: &mut GlyphPixels) -> bool {
        let font = self.font_ref();
        let glyph_id = font.charmap().map(character);
        if glyph_id == MISSING_GLYPH {
            return false;
        }
        let pixels_per_em = self.settings.pixel_height as f32;
        let advance = font
            .glyph_metrics(&[])
            .scale(pixels_per_em)
            .advance_width(glyph_id);
        let mut context = self
            .scale_context
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut scaler = context
            .builder(font)
            .size(pixels_per_em)
            .hint(false)
            .build();
        let mut render = Render::new(&OUTLINE_ONLY);
        render.format(Format::Alpha);
        let Some(image) = render.render(&mut scaler, glyph_id) else {
            return false;
        };
        if image.content != Content::Mask {
            return false;
        }
        let placement = image.placement;
        let width = placement.width as usize;
        if width == 0 || placement.height == 0 {
            return true;
        }
        let cell_size = pixels.size();
        let origin_x = horizontal_origin(advance, cell_size.x);
        let top_row = self.baseline_row.saturating_sub(placement.top);
        let bytes = pixels.rgba_bytes_mut();
        for (row, line) in image.data.chunks(width).enumerate() {
            let Some(cell_y) = clipped_position(top_row, row, cell_size.y) else {
                continue;
            };
            for (column, coverage) in line.iter().enumerate() {
                let Some(alpha) = self.alpha_for(*coverage) else {
                    continue;
                };
                let first_column = origin_x.saturating_add(placement.left);
                let Some(cell_x) = clipped_position(first_column, column, cell_size.x) else {
                    continue;
                };
                let start =
                    (cell_y as usize * cell_size.x as usize + cell_x as usize) * BYTES_PER_PIXEL;
                if let Some(target) = bytes.get_mut(start..start + BYTES_PER_PIXEL) {
                    target.copy_from_slice(&[u8::MAX, u8::MAX, u8::MAX, alpha]);
                }
            }
        }
        true
    }
}

/// `start + offset` as a position inside `0..limit`, or `None` when it falls outside, which
/// clips the glyph to the cell.
fn clipped_position(start: i32, offset: usize, limit: u32) -> Option<u32> {
    let position = i64::from(start) + i64::try_from(offset).ok()?;
    u32::try_from(position)
        .ok()
        .filter(|inside| *inside < limit)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIRA_BYTES: &[u8] = include_bytes!("../../assets/fonts/fira-mono/FiraMono-subset.ttf");

    fn fira(settings: TrueTypeSettings) -> TrueTypeGlyphGenerator {
        TrueTypeGlyphGenerator::from_bytes(FIRA_BYTES.to_vec(), settings).unwrap()
    }

    fn draw(generator: &TrueTypeGlyphGenerator, character: char) -> (bool, Vec<u8>) {
        let size = generator.cell_size();
        let mut bytes = vec![0; size.x as usize * size.y as usize * BYTES_PER_PIXEL];
        let drawn = {
            let mut pixels = GlyphPixels::new(size, &mut bytes);
            generator.draw_glyph(character, &mut pixels)
        };
        (drawn, bytes)
    }

    fn alphas(bytes: &[u8]) -> Vec<u8> {
        bytes
            .chunks(BYTES_PER_PIXEL)
            .map(|pixel| pixel[3])
            .collect()
    }

    #[test]
    fn cell_size_comes_from_the_font_and_grows_with_the_pixel_height() {
        let small = fira(TrueTypeSettings::new(13)).cell_size();
        let large = fira(TrueTypeSettings::new(26)).cell_size();
        assert!(small.x >= 1 && small.y > small.x, "{small}");
        assert!(large.x > small.x && large.y > small.y, "{small} {large}");
    }

    #[test]
    fn a_mapped_character_draws_some_pixels() {
        let (drawn, bytes) = draw(&fira(TrueTypeSettings::new(16)), 'A');
        assert!(drawn);
        assert!(alphas(&bytes).iter().any(|alpha| *alpha > 0));
    }

    #[test]
    fn an_unmapped_character_is_declined() {
        let (drawn, bytes) = draw(&fira(TrueTypeSettings::new(16)), '\u{65E5}');
        assert!(!drawn);
        assert!(bytes.iter().all(|byte| *byte == 0));
    }

    #[test]
    fn hard_edges_write_only_clear_or_opaque_pixels() {
        let settings = TrueTypeSettings::new(16).with_edges(TrueTypeEdges::Hard { threshold: 128 });
        let (drawn, bytes) = draw(&fira(settings), 'g');
        assert!(drawn);
        let values = alphas(&bytes);
        assert!(values.iter().all(|alpha| *alpha == 0 || *alpha == 255));
        assert!(values.contains(&255));
    }

    #[test]
    fn smooth_edges_keep_partial_coverage() {
        let (_, bytes) = draw(&fira(TrueTypeSettings::new(13)), 'o');
        assert!(
            alphas(&bytes)
                .iter()
                .any(|alpha| *alpha > 0 && *alpha < 255)
        );
    }

    #[test]
    fn a_bad_byte_buffer_is_an_error() {
        let result = TrueTypeGlyphGenerator::from_bytes(vec![1, 2, 3], TrueTypeSettings::new(16));
        assert!(matches!(result, Err(TrueTypeError::NotAFont)));
    }

    #[test]
    fn a_pixel_height_of_zero_is_raised_to_one() {
        assert_eq!(TrueTypeSettings::new(0).pixel_height(), 1);
        assert_eq!(
            TrueTypeSettings::new(9).with_pixel_height(0).pixel_height(),
            1
        );
        assert_eq!(TrueTypeSettings::new(9).edges(), TrueTypeEdges::Smooth);
    }

    #[test]
    fn glyphs_wider_than_a_tiny_cell_are_clipped_without_writing_outside() {
        let generator = fira(TrueTypeSettings::new(1));
        let (drawn, bytes) = draw(&generator, 'W');
        assert!(drawn);
        let size = generator.cell_size();
        assert_eq!(
            bytes.len(),
            size.x as usize * size.y as usize * BYTES_PER_PIXEL
        );
    }

    #[test]
    fn wide_glyphs_are_centered_and_narrow_ones_start_at_the_left() {
        assert_eq!(horizontal_origin(10.0, 8), -1);
        assert_eq!(horizontal_origin(8.0, 8), 0);
        assert_eq!(horizontal_origin(5.0, 8), 0);
    }

    #[test]
    fn a_double_width_canvas_splits_into_halves_that_rejoin_to_the_same_pixels() {
        use crate::terminal::font_atlas::split_halves;

        let generator = fira(TrueTypeSettings::new(16));
        let cell = generator.cell_size();
        let doubled_size = UVec2::new(cell.x * 2, cell.y);
        let mut doubled = vec![0; doubled_size.x as usize * doubled_size.y as usize * 4];
        let drawn = {
            let mut pixels = GlyphPixels::new(doubled_size, &mut doubled);
            generator.draw_glyph('W', &mut pixels)
        };
        assert!(drawn);
        let (left, right) = split_halves(&doubled, cell);
        let half_row = cell.x as usize * 4;
        let rejoined: Vec<u8> = left
            .chunks(half_row)
            .zip(right.chunks(half_row))
            .flat_map(|(left_row, right_row)| left_row.iter().chain(right_row).copied())
            .collect();
        assert_eq!(rejoined, doubled);
        // The glyph is not clipped or centered into one cell: it starts at the canvas's left.
        assert!(alphas(&left).iter().any(|alpha| *alpha > 0));
    }

    #[test]
    fn positions_outside_the_cell_are_clipped() {
        assert_eq!(clipped_position(-2, 1, 4), None);
        assert_eq!(clipped_position(-2, 2, 4), Some(0));
        assert_eq!(clipped_position(2, 1, 4), Some(3));
        assert_eq!(clipped_position(2, 2, 4), None);
    }
}
