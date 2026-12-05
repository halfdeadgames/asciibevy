//! Generated fonts: glyphs drawn by code the first time a grid shows them.
//!
//! Implement [`GlyphGenerator`] and register it with
//! [`GlyphSheetAppExt::register_generated_font`](super::GlyphSheetAppExt::register_generated_font).
//! A generated font has no sheet image. Characters the generator does not draw come from the
//! Saiksistt font whose cells look most like the font's own, and characters nobody has draw the
//! fallback glyph.

use std::{fmt, path::PathBuf, sync::Arc};

use bevy::prelude::*;

use super::{font::GridFont, true_type_font::TrueTypeSettings};

const BYTES_PER_PIXEL: usize = 4;

/// Draws a generated font's glyphs on demand.
///
/// The generator runs on the main thread, during drawing, the first time a character is shown
/// in a font. Keep it fast.
pub trait GlyphGenerator: Send + Sync + 'static {
    /// Draws `character` into `pixels` (starting fully transparent) and returns true,
    /// or returns false when this generator does not draw `character`.
    ///
    /// Each character is drawn once; atlas growth copies the old texture on the GPU. Stay
    /// deterministic anyway, because a redraw after graphics device loss would call this again.
    ///
    /// On a grid with [`WideCharacters::TwoCells`](super::WideCharacters::TwoCells), a character
    /// that is two columns wide is drawn once into a canvas twice as wide as a cell
    /// (`pixels.size()` is then `2 * cell width` by `cell height`), and the atlas cuts it into a
    /// left and a right half. Draw to `pixels.size()`, and wide glyphs need no special case. A
    /// generator that declines a character at double width draws it in one cell, as before.
    ///
    /// A panic counts as declining `character`: a warning names the font and the character, and
    /// the generator is not asked for that character again. Rust's panic hook still prints the
    /// panic message. Catching needs panics to unwind: a build with `panic = "abort"` still
    /// crashes.
    fn draw_glyph(&self, character: char, pixels: &mut GlyphPixels) -> bool;
}

/// One glyph's pixels. White pixels take the cell's foreground color.
///
/// The pixels are 8-bit RGBA in the sRGB encoding, row by row from the top, like the pixels of a
/// glyph sheet PNG. Transparent pixels show the cell's background.
pub struct GlyphPixels<'a> {
    size: UVec2,
    rgba: &'a mut [u8],
}

impl<'a> GlyphPixels<'a> {
    /// Wraps a pixel buffer of `size` pixels, for example to unit test your own
    /// [`GlyphGenerator`] by calling its `draw_glyph` on a buffer you then inspect.
    ///
    /// `rgba` holds 4 bytes per pixel (red, green, blue, and alpha), row by row from the top.
    ///
    /// # Panics
    ///
    /// Panics if `rgba` does not hold exactly `size.x * size.y * 4` bytes.
    pub fn new(size: UVec2, rgba: &'a mut [u8]) -> Self {
        let expected_length = size.x as usize * size.y as usize * 4;
        assert_eq!(
            rgba.len(),
            expected_length,
            "GlyphPixels::new needs {expected_length} bytes for a {}x{} glyph, got {}",
            size.x,
            size.y,
            rgba.len()
        );
        Self { size, rgba }
    }
}

impl GlyphPixels<'_> {
    /// The glyph's width and height in pixels, which is the font's cell size.
    pub fn size(&self) -> UVec2 {
        self.size
    }

    /// Sets one pixel; coordinates outside the glyph are ignored.
    pub fn set_pixel(&mut self, x: u32, y: u32, color: Color) {
        if x >= self.size.x || y >= self.size.y {
            return;
        }
        let start = (y as usize * self.size.x as usize + x as usize) * BYTES_PER_PIXEL;
        if let Some(target) = self.rgba.get_mut(start..start + BYTES_PER_PIXEL) {
            target.copy_from_slice(&color.to_srgba().to_u8_array());
        }
    }

    /// The raw RGBA bytes, row by row from the top, for fast bulk drawing.
    pub fn rgba_bytes_mut(&mut self) -> &mut [u8] {
        self.rgba
    }
}

/// A generator shared between the registration and the font's atlas.
#[derive(Clone)]
pub(crate) struct SharedGenerator(Arc<dyn GlyphGenerator>);

impl SharedGenerator {
    pub(crate) fn new(generator: Arc<dyn GlyphGenerator>) -> Self {
        Self(generator)
    }

    /// The RGBA bytes of `character` for cells of `cell_size`, or `None` when the generator does
    /// not draw it. A generator that panics counts as declining, and a warning names
    /// `font_name` and the character.
    pub(crate) fn draw(
        &self,
        font_name: &str,
        character: char,
        cell_size: UVec2,
    ) -> Option<Vec<u8>> {
        let length = cell_size.x as usize * cell_size.y as usize * BYTES_PER_PIXEL;
        let mut rgba = vec![0; length];
        // AssertUnwindSafe is sound: the pixel buffer is a fresh local that is thrown away when
        // the generator panics, so no broken state is seen afterward.
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut pixels = GlyphPixels::new(cell_size, &mut rgba);
            self.0.draw_glyph(character, &mut pixels)
        }));
        match outcome {
            Ok(drawn) => drawn.then_some(rgba),
            Err(_) => {
                warn!(
                    "The glyph generator of font {font_name} panicked on U+{:04X}; \
                     treating the character as declined",
                    u32::from(character)
                );
                None
            }
        }
    }
}

impl fmt::Debug for SharedGenerator {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SharedGenerator")
    }
}

/// Fonts registered with `register_generated_font`, loaded at startup.
#[derive(Resource, Default)]
pub(crate) struct GeneratedFontRegistrations {
    pub(crate) entries: Vec<(GridFont, UVec2, Arc<dyn GlyphGenerator>)>,
    /// TrueType fonts, whose files are read at load because their cell size comes from the file.
    pub(crate) true_type_entries: Vec<(GridFont, PathBuf, TrueTypeSettings)>,
    /// Set once `load_glyph_fonts` has read the entries.
    fonts_loaded: bool,
}

impl GeneratedFontRegistrations {
    /// Records that `load_glyph_fonts` has read the entries, so later registrations are ignored.
    pub(crate) const fn mark_fonts_loaded(&mut self) {
        self.fonts_loaded = true;
    }

    /// True once `load_glyph_fonts` has read the entries.
    pub(crate) const fn fonts_loaded(&self) -> bool {
        self.fonts_loaded
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixels_of(bytes: &mut [u8], size: UVec2) -> GlyphPixels<'_> {
        GlyphPixels::new(size, bytes)
    }

    #[test]
    #[should_panic(expected = "GlyphPixels::new needs 24 bytes for a 3x2 glyph, got 23")]
    fn new_panics_when_the_buffer_has_the_wrong_length() {
        let mut bytes = vec![0; 3 * 2 * 4 - 1];
        let _pixels = GlyphPixels::new(UVec2::new(3, 2), &mut bytes);
    }

    #[test]
    fn size_is_the_cell_size() {
        let mut bytes = vec![0; 3 * 2 * 4];
        let pixels = pixels_of(&mut bytes, UVec2::new(3, 2));
        assert_eq!(pixels.size(), UVec2::new(3, 2));
    }

    #[test]
    fn set_pixel_writes_srgb_bytes_at_the_pixel() {
        let mut bytes = vec![0; 3 * 2 * 4];
        let mut pixels = pixels_of(&mut bytes, UVec2::new(3, 2));
        pixels.set_pixel(2, 1, Color::srgba_u8(10, 20, 30, 40));
        let start = (3 + 2) * 4;
        assert_eq!(&bytes[start..start + 4], &[10, 20, 30, 40]);
        assert_eq!(bytes.iter().filter(|byte| **byte != 0).count(), 4);
    }

    #[test]
    fn set_pixel_outside_the_glyph_is_ignored() {
        let mut bytes = vec![0; 3 * 2 * 4];
        let mut pixels = pixels_of(&mut bytes, UVec2::new(3, 2));
        pixels.set_pixel(3, 0, Color::WHITE);
        pixels.set_pixel(0, 2, Color::WHITE);
        pixels.set_pixel(u32::MAX, u32::MAX, Color::WHITE);
        assert!(bytes.iter().all(|byte| *byte == 0));
    }

    #[test]
    fn raw_bytes_cover_the_whole_glyph() {
        let mut bytes = vec![0; 3 * 2 * 4];
        let mut pixels = pixels_of(&mut bytes, UVec2::new(3, 2));
        assert_eq!(pixels.rgba_bytes_mut().len(), 3 * 2 * 4);
    }
}
