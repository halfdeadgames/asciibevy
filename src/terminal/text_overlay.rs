//! Words laid over a drawing: a see-through text grid that you position in drawing cells.

use bevy::prelude::*;

use super::{
    Cell, CellPaint, CellRectangle, DrawTarget, FontLookupError, GlyphFonts, GridCanvas, GridFont,
    TerminalGrid, TextLine, WideCharacters,
};

/// Text columns per drawing column when the text font is half as wide as the drawing font.
const HALF_WIDTH_COLUMNS_PER_DRAWING_COLUMN: u32 = 2;

/// A see-through text grid that lies over a drawing grid and takes positions in the drawing's
/// cells.
///
/// A drawing grid in a wide font (16 by 16 pixel cells, say) looks best with words in a narrower
/// font (8 by 16), so a word can start at any half cell. A `TextOverlay` hides that: you give it
/// the cell of the drawing where a word starts, and it works out which text column lies over it.
/// Coordinates are drawing cells, x to the right and y down. Empty cells have no background, so the
/// drawing shows through between the words.
///
/// Only 1 or 2 text columns per drawing column are supported: 2 with a half-width text font, 1
/// when the text uses the drawing font itself.
///
/// Turn it into a layer with [`into_layer`](Self::into_layer) and spawn it on top of the drawing
/// in a [`GridStack`](super::GridStack):
///
/// ```ignore
/// let mut text = TextOverlay::new(&fonts, &GridFont::SAIKSISTT_16X16, 40, 12)?;
/// text.label(IVec2::new(2, 1), "Word wrap");
/// commands.spawn((
///     GridStack,
///     children![
///         (TerminalGrid::from(drawing), GridFont::SAIKSISTT_16X16),
///         text.into_layer(),
///     ],
/// ));
/// ```
#[derive(Debug)]
pub struct TextOverlay {
    canvas: GridCanvas,
    font: GridFont,
    columns_per_drawing_column: u32,
}

impl TextOverlay {
    /// An overlay for a drawing of `drawing_columns` by `rows` cells in `drawing_font`.
    ///
    /// The text font is found with [`GlyphFonts::text_font_for`]: a font with the same cell height
    /// and half the cell width, so there are two text columns for each drawing column. When there
    /// is no such font, the overlay uses `drawing_font` itself (one text column per drawing
    /// column) and a warning is logged.
    ///
    /// # Errors
    /// Returns [`FontLookupError`] when `drawing_font` is not loaded.
    pub fn new(
        fonts: &GlyphFonts,
        drawing_font: &GridFont,
        drawing_columns: u32,
        rows: u32,
    ) -> Result<Self, FontLookupError> {
        let text_font = fonts.text_font_for(drawing_font)?;
        let drawing_width = fonts.cell_size(drawing_font)?.x;
        let text_width = fonts.cell_size(&text_font)?.x;
        let is_half_width = text_width * HALF_WIDTH_COLUMNS_PER_DRAWING_COLUMN == drawing_width;
        let columns_per_drawing_column = if is_half_width {
            HALF_WIDTH_COLUMNS_PER_DRAWING_COLUMN
        } else {
            1
        };
        Ok(Self::from_text_font(
            text_font,
            columns_per_drawing_column,
            drawing_columns,
            rows,
        ))
    }

    /// An overlay that writes in `text_font`, which you chose yourself.
    ///
    /// `columns_per_drawing_column` says how many text columns span one drawing column (2 when the
    /// text font is half as wide as the drawing font, 1 when they are equal). The overlay covers
    /// `drawing_columns` by `rows` cells of the drawing, so its canvas is
    /// `drawing_columns * columns_per_drawing_column` columns wide. Nothing here checks that the
    /// number matches the fonts.
    pub fn from_text_font(
        text_font: GridFont,
        columns_per_drawing_column: u32,
        drawing_columns: u32,
        rows: u32,
    ) -> Self {
        let empty = Cell::new(' ', Color::WHITE, Color::NONE);
        Self {
            canvas: GridCanvas::new(
                drawing_columns.saturating_mul(columns_per_drawing_column),
                rows,
                empty,
            ),
            font: text_font,
            columns_per_drawing_column,
        }
    }

    /// The same overlay whose text canvas gives wide characters the cells `wide_characters` says.
    /// Use [`WideCharacters::TwoCells`] with a half-width text font that draws CJK text, so each
    /// wide character takes two text columns. The grid keeps the setting for life. Call it right
    /// after building the overlay, before writing text.
    ///
    /// ```ignore
    /// let text = TextOverlay::from_text_font(font, 2, 40, 12)
    ///     .with_wide_characters(WideCharacters::TwoCells);
    /// ```
    #[must_use]
    pub fn with_wide_characters(mut self, wide_characters: WideCharacters) -> Self {
        self.canvas = self.canvas.with_wide_characters(wide_characters);
        self
    }

    /// The font the overlay writes in.
    pub const fn font(&self) -> &GridFont {
        &self.font
    }

    /// Text columns that span one drawing column: 2 for a half-width text font, 1 when the text
    /// uses the drawing font.
    pub const fn columns_per_drawing_column(&self) -> u32 {
        self.columns_per_drawing_column
    }

    /// Writes white text on an opaque black background (not see-through) starting at the text
    /// column that lies over the drawing cell `position`. Use [`write`](Self::write) with a
    /// `Color::NONE` background for words that let the drawing show through.
    pub fn label(&mut self, position: IVec2, text: &str) {
        self.write(position, text, CellPaint::new(Color::WHITE, Color::BLACK));
    }

    /// Writes text in `paint` starting at the text column over the drawing cell `position`. A
    /// background of `Color::NONE` lets the drawing behind the text show.
    pub fn write(&mut self, position: IVec2, text: &str, paint: CellPaint) {
        let text_position = self.text_position(position);
        self.canvas.write_text(text_position, text, paint);
    }

    /// Writes `text` in `paint` into a window of `width_text_columns` that starts at the text
    /// column over the drawing cell `position`. The width counts text columns, not drawing
    /// columns, so a window over 10 drawing columns is 20 text columns wide with a half-width
    /// font. The rest of the window is cleared with spaces in the same paint, so a readout always
    /// covers the one before it.
    pub fn write_line(
        &mut self,
        position: IVec2,
        width_text_columns: u32,
        text: &str,
        paint: CellPaint,
    ) {
        let text_position = self.text_position(position);
        self.canvas.write_truncated_text(
            TextLine::new(text_position, width_text_columns),
            text,
            paint,
        );
    }

    /// Darkens the text cells over `drawing_rectangle` (in drawing cells) by `amount`, so words dim
    /// together with the drawing behind them.
    ///
    /// Foreground and background colors are mixed toward black in linear RGB, keeping glyphs and
    /// alpha. `amount` is clamped to `0.0..=1.0`: 0.0 changes nothing and 1.0 gives black. Parts
    /// outside the overlay are skipped.
    pub fn dim_rectangle(&mut self, drawing_rectangle: CellRectangle, amount: f32) {
        let text_rectangle = CellRectangle::new(
            drawing_rectangle
                .x
                .saturating_mul(self.columns_per_drawing_column.cast_signed()),
            drawing_rectangle.y,
            drawing_rectangle
                .width
                .saturating_mul(self.columns_per_drawing_column),
            drawing_rectangle.height,
        );
        self.canvas.dim_rectangle(text_rectangle, amount);
    }

    /// The text grid and its font, ready to spawn as a layer: put the result in `children![]` of a
    /// [`GridStack`](super::GridStack), or pass it to `push_layer`. Add a `Name` next to it if you
    /// want one.
    pub fn into_layer(self) -> impl Bundle {
        (TerminalGrid::from(self.canvas), self.font)
    }

    /// The text canvas alone, in text columns, without its font.
    pub fn into_canvas(self) -> GridCanvas {
        self.canvas
    }

    /// The text column that lies over the drawing cell `position`.
    fn text_position(&self, position: IVec2) -> IVec2 {
        IVec2::new(
            position
                .x
                .saturating_mul(self.columns_per_drawing_column.cast_signed()),
            position.y,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn half_width_overlay(drawing_columns: u32, rows: u32) -> TextOverlay {
        TextOverlay::from_text_font(GridFont::SAIKSISTT_8X16, 2, drawing_columns, rows)
    }

    #[test]
    fn labels_land_over_the_scaled_column() {
        let mut overlay = half_width_overlay(10, 3);
        assert_eq!(overlay.canvas.width(), 20);
        overlay.label(IVec2::new(3, 1), "Hi");
        let glyph_at = |x, y| {
            overlay
                .canvas
                .get(IVec2::new(x, y))
                .map(|cell| cell.glyph())
        };
        assert_eq!(glyph_at(6, 1), Some('H'));
        assert_eq!(glyph_at(7, 1), Some('i'));
    }

    #[test]
    fn a_two_cell_overlay_stores_a_wide_character_as_a_pair() {
        let mut overlay = half_width_overlay(10, 1).with_wide_characters(WideCharacters::TwoCells);
        assert_eq!(overlay.canvas.wide_characters(), WideCharacters::TwoCells);
        overlay.write(
            IVec2::ZERO,
            "中a",
            CellPaint::new(Color::WHITE, Color::NONE),
        );
        let at = |x| overlay.canvas.get(IVec2::new(x, 0)).copied();
        assert_eq!(at(0).map(|cell| cell.glyph()), Some('中'));
        assert_eq!(at(1).map(|cell| cell.glyph()), Some(' '));
        assert_eq!(at(2).map(|cell| cell.glyph()), Some('a'));
        assert_eq!(
            half_width_overlay(2, 1).canvas.wide_characters(),
            WideCharacters::OneCell
        );
    }

    #[test]
    fn dimming_covers_the_scaled_columns_only() {
        let mut overlay = half_width_overlay(4, 1);
        overlay.write(
            IVec2::ZERO,
            "abcdefgh",
            CellPaint::new(Color::WHITE, Color::NONE),
        );
        overlay.dim_rectangle(CellRectangle::new(1, 0, 2, 1), 0.5);
        let foreground_at = |column| {
            overlay
                .canvas
                .get(IVec2::new(column, 0))
                .map(|cell| cell.foreground())
        };
        assert_eq!(foreground_at(1), Some(Color::WHITE));
        assert_ne!(foreground_at(2), Some(Color::WHITE));
        assert_ne!(foreground_at(5), Some(Color::WHITE));
        assert_eq!(foreground_at(6), Some(Color::WHITE));
        let background = overlay
            .canvas
            .get(IVec2::new(3, 0))
            .map(|cell| cell.background().alpha());
        assert_eq!(background, Some(0.0));
    }

    #[test]
    fn dimming_a_huge_rectangle_does_not_overflow() {
        let mut overlay = half_width_overlay(4, 1);
        overlay.write(
            IVec2::ZERO,
            "abcdefgh",
            CellPaint::new(Color::WHITE, Color::NONE),
        );
        overlay.dim_rectangle(CellRectangle::new(-5, 0, 3_000_000_000, 1), 0.5);
        let foreground_at = |column| {
            overlay
                .canvas
                .get(IVec2::new(column, 0))
                .map(|cell| cell.foreground())
        };
        assert_ne!(foreground_at(0), Some(Color::WHITE));
        assert_ne!(foreground_at(7), Some(Color::WHITE));
    }

    #[test]
    fn write_line_clears_the_rest_of_its_window() {
        let mut overlay = half_width_overlay(4, 1);
        let paint = CellPaint::new(Color::WHITE, Color::BLACK);
        overlay.write_line(IVec2::new(1, 0), 4, "abcdefgh", paint);
        overlay.write_line(IVec2::new(1, 0), 4, "z", paint);
        let glyph_at = |x| {
            overlay
                .canvas
                .get(IVec2::new(x, 0))
                .map(|cell| cell.glyph())
        };
        assert_eq!(glyph_at(1), Some(' '));
        assert_eq!(glyph_at(2), Some('z'));
        assert_eq!(glyph_at(3), Some(' '));
    }

    #[test]
    fn empty_text_cells_are_see_through() {
        let overlay = TextOverlay::from_text_font(GridFont::SAIKSISTT_16X16, 1, 4, 2);
        assert_eq!(overlay.canvas.width(), 4);
        let background = overlay
            .canvas
            .get(IVec2::ZERO)
            .map(|cell| cell.background());
        assert_eq!(background, Some(Color::NONE));
    }

    #[test]
    fn from_text_font_keeps_the_font_and_the_column_count() {
        let overlay = half_width_overlay(5, 2);
        assert_eq!(overlay.font(), &GridFont::SAIKSISTT_8X16);
        assert_eq!(overlay.columns_per_drawing_column(), 2);
        assert_eq!(overlay.canvas.width(), 10);
        assert_eq!(overlay.canvas.height(), 2);
    }

    fn loaded_fonts() -> GlyphFonts {
        let mut fonts = GlyphFonts::default();
        fonts.insert_for_test(GridFont::SAIKSISTT_8X16, UVec2::new(8, 16));
        fonts.insert_for_test(GridFont::SAIKSISTT_16X16, UVec2::new(16, 16));
        fonts.insert_for_test(GridFont::SAIKSISTT_16X32, UVec2::new(16, 32));
        fonts
    }

    #[test]
    fn new_picks_the_half_width_font_and_two_columns() -> Result<(), FontLookupError> {
        let overlay = TextOverlay::new(&loaded_fonts(), &GridFont::SAIKSISTT_16X16, 6, 2)?;
        assert_eq!(overlay.font(), &GridFont::SAIKSISTT_8X16);
        assert_eq!(overlay.columns_per_drawing_column(), 2);
        assert_eq!(overlay.canvas.width(), 12);
        Ok(())
    }

    #[test]
    fn new_without_a_half_width_font_uses_the_drawing_font() -> Result<(), FontLookupError> {
        let overlay = TextOverlay::new(&loaded_fonts(), &GridFont::SAIKSISTT_16X32, 6, 2)?;
        assert_eq!(overlay.font(), &GridFont::SAIKSISTT_16X32);
        assert_eq!(overlay.columns_per_drawing_column(), 1);
        assert_eq!(overlay.canvas.width(), 6);
        Ok(())
    }

    #[test]
    fn new_with_an_unloaded_drawing_font_is_an_error() {
        let outcome = TextOverlay::new(&GlyphFonts::default(), &GridFont::SAIKSISTT_16X16, 6, 2);
        assert_eq!(
            outcome.err(),
            Some(FontLookupError::NotLoaded(GridFont::SAIKSISTT_16X16))
        );
    }

    #[test]
    fn into_layer_gives_a_grid_with_the_text_font() {
        let mut overlay = half_width_overlay(3, 1);
        overlay.label(IVec2::ZERO, "ab");
        let mut world = World::new();
        let layer = world.spawn(overlay.into_layer()).id();
        assert_eq!(
            world.get::<GridFont>(layer),
            Some(&GridFont::SAIKSISTT_8X16)
        );
        let glyph = world
            .get::<TerminalGrid>(layer)
            .and_then(|grid| grid.get(IVec2::new(1, 0)))
            .map(|cell| cell.glyph());
        assert_eq!(glyph, Some('b'));
    }

    #[test]
    fn into_canvas_gives_the_text_canvas() {
        let mut overlay = half_width_overlay(3, 1);
        overlay.label(IVec2::ZERO, "ab");
        let canvas = overlay.into_canvas();
        assert_eq!(canvas.width(), 6);
        assert_eq!(canvas.get(IVec2::ZERO).map(|cell| cell.glyph()), Some('a'));
    }
}
