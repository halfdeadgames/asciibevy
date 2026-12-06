//! Glyph sheet layouts: how a sheet image is cut into glyph cells, which character each cell
//! shows, and how a game registers its own sheet.
//!
//! A sheet is a grid of equally sized cells with an optional border (`margin`) around the whole
//! sheet and an optional gap (`spacing`) between neighboring cells. The column and row counts
//! come from the image size, so they are never written down.
//!
//! A layout is a RON file next to the sheet image:
//!
//! ```ron
//! (
//!     image: "fonts/my-font/my-font.png",
//!     cell_size: (12, 12),
//!     margin: 2,
//!     spacing: 1,
//!     character_order: CodePage437,
//!     fallback_glyph: '?',
//!     color_key: Some((255, 0, 255)),
//!     glyph_colors: White,
//!     dot_shape: Square,
//! )
//! ```
//!
//! `margin` and `spacing` default to 0, `fallback_glyph` to `?`, `color_key` to none,
//! `glyph_colors` to `AsDrawn`, and `dot_shape` to `Round`. A `color_key` turns every pixel of
//! exactly that RGB into a fully transparent one, and `glyph_colors: White` then makes every
//! pixel white while keeping its alpha, so the glyphs can be tinted. `dot_shape` is the shape
//! (`Round` or `Square`) of the dots in the Braille and square-font dot glyphs the font gets
//! generated for characters it lacks; block glyphs are always solid. Paths are relative to the
//! assets folder. Register the file with [`GlyphSheetAppExt::register_glyph_sheet`].
//!
//! A font with no sheet at all, whose glyphs a [`GlyphGenerator`] draws in code, is registered with
//! [`GlyphSheetAppExt::register_generated_font`].

use std::{path::PathBuf, sync::Arc};

use bevy::prelude::*;
use serde::{Deserialize, Deserializer};

use super::{
    font::{GridFont, mark_font_registered},
    glyph_generator::{GeneratedFontRegistrations, GlyphGenerator},
    true_type_font::TrueTypeSettings,
};

/// Slots in the standard code page 437 table.
pub(crate) const CODE_PAGE_437_SLOT_COUNT: usize = 256;
const BYTES_PER_PIXEL: usize = 4;
const DEFAULT_FALLBACK_GLYPH: char = '?';

/// The code page 437 characters, one string per sheet row of 16 slots. Slot 0 is the null
/// character and slot 255 the no-break space.
const CODE_PAGE_437_ROWS: [&str; 16] = [
    "\u{0}☺☻♥♦♣♠•◘○◙♂♀♪♫☼",
    "►◄↕‼¶§▬↨↑↓→←∟↔▲▼",
    " !\"#$%&'()*+,-./",
    "0123456789:;<=>?",
    "@ABCDEFGHIJKLMNO",
    "PQRSTUVWXYZ[\\]^_",
    "`abcdefghijklmno",
    "pqrstuvwxyz{|}~⌂",
    "ÇüéâäàåçêëèïîìÄÅ",
    "ÉæÆôöòûùÿÖÜ¢£¥₧ƒ",
    "áíóúñÑªº¿⌐¬½¼¡«»",
    "░▒▓│┤╡╢╖╕╣║╗╝╜╛┐",
    "└┴┬├─┼╞╟╚╔╩╦╠═╬╧",
    "╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀",
    "αßΓπΣσµτΦΘΩδ∞φε∩",
    "≡±≥≤⌠⌡÷≈°∙·√ⁿ²■\u{A0}",
];

/// Which character each cell of a sheet shows, in reading order (left to right, top to bottom).
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub enum CharacterOrder {
    /// The standard code page 437 table. A sheet with more than 256 cells leaves the extra cells
    /// empty, a sheet with fewer is an error.
    CodePage437,
    /// A character list file, relative to the assets folder. It must hold one character per cell
    /// and one line per sheet row; see the module docs of the character list parser.
    CharacterListFile(PathBuf),
}

/// How one sheet image is cut into glyph cells. See the module docs for the RON form.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct GlyphSheetLayout {
    /// The sheet image, relative to the assets folder. The file ending picks the image format: a
    /// `.png` file works as always, another image type works if Bevy supports it and its feature
    /// is on, and an unknown ending shows as [`FontStatus::Failed`](super::FontStatus::Failed)
    /// with the error in [`GlyphFonts::load_error`](super::GlyphFonts::load_error).
    pub image: PathBuf,
    /// Size of one glyph cell in pixels. Written in RON as `(width, height)`.
    #[serde(deserialize_with = "deserialize_cell_size")]
    pub cell_size: UVec2,
    /// Border around the whole sheet in pixels.
    #[serde(default)]
    pub margin: u32,
    /// Gap between neighboring cells in pixels.
    #[serde(default)]
    pub spacing: u32,
    /// Which character each cell shows.
    pub character_order: CharacterOrder,
    /// Drawn for characters that neither this font nor the matching Saiksistt font has.
    #[serde(default = "default_fallback_glyph")]
    pub fallback_glyph: char,
    /// Raw red, green, and blue bytes of a background color. Pixels that match it exactly become
    /// fully transparent; the pixel's own alpha is ignored for the match.
    #[serde(default)]
    pub color_key: Option<(u8, u8, u8)>,
    /// What happens to the colors of the glyph pixels, after the color key is applied.
    #[serde(default)]
    pub glyph_colors: GlyphColors,
    /// The shape of the dots in generated Braille and square-font dot glyphs.
    #[serde(default)]
    pub dot_shape: DotShape,
}

/// The shape of one dot in a generated dot glyph.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub enum DotShape {
    /// A round dot: the largest circle that fits the dot's area, minus a margin.
    #[default]
    Round,
    /// A square dot: the dot's area minus the same margin.
    Square,
}

/// What a sheet load does to the colors of the glyph pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub enum GlyphColors {
    /// The pixels are used as drawn.
    #[default]
    AsDrawn,
    /// Every pixel's red, green, and blue become 255 and its alpha is kept, so a cell's
    /// foreground color tints the glyph.
    White,
}

/// The color changes a sheet gets at load, before it is cut into glyphs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SheetColors {
    /// See [`GlyphSheetLayout::color_key`].
    pub color_key: Option<(u8, u8, u8)>,
    /// See [`GlyphSheetLayout::glyph_colors`].
    pub glyph_colors: GlyphColors,
}

impl SheetColors {
    /// Whether applying these changes would leave every pixel as it is.
    pub(crate) fn is_identity(self) -> bool {
        self.color_key.is_none() && self.glyph_colors == GlyphColors::AsDrawn
    }

    /// Changes RGBA8 `data` in place: the color key first, then the glyph colors. A pixel that
    /// matches the key becomes (0, 0, 0, 0) and is not whitened. A trailing partial pixel is left
    /// alone.
    pub(crate) fn apply(self, data: &mut [u8]) {
        for pixel in data.as_chunks_mut::<BYTES_PER_PIXEL>().0 {
            if let Some((red, green, blue)) = self.color_key
                && pixel[..3] == [red, green, blue]
            {
                pixel.copy_from_slice(&[0, 0, 0, 0]);
                continue;
            }
            if self.glyph_colors == GlyphColors::White {
                pixel[..3].copy_from_slice(&[255, 255, 255]);
            }
        }
    }
}

impl GlyphSheetLayout {
    /// The color changes of this layout.
    pub(crate) fn colors(&self) -> SheetColors {
        SheetColors {
            color_key: self.color_key,
            glyph_colors: self.glyph_colors,
        }
    }

    /// The cutting geometry of this layout.
    pub(crate) fn geometry(&self) -> SheetGeometry {
        SheetGeometry {
            cell_size: self.cell_size,
            margin: self.margin,
            spacing: self.spacing,
        }
    }
}

fn default_fallback_glyph() -> char {
    DEFAULT_FALLBACK_GLYPH
}

fn deserialize_cell_size<'de, D: Deserializer<'de>>(deserializer: D) -> Result<UVec2, D::Error> {
    let (width, height) = <(u32, u32)>::deserialize(deserializer)?;
    Ok(UVec2::new(width, height))
}

/// Where the cells sit in a sheet image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SheetGeometry {
    /// Size of one cell in pixels.
    pub cell_size: UVec2,
    /// Border around the whole sheet in pixels.
    pub margin: u32,
    /// Gap between neighboring cells in pixels.
    pub spacing: u32,
}

/// How many cells a sheet holds across and down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SheetGrid {
    /// Cells per row.
    pub columns: u32,
    /// Rows of cells.
    pub rows: u32,
}

impl SheetGrid {
    /// Total cells, which is the slot count of the sheet.
    pub fn slot_count(self) -> usize {
        self.columns as usize * self.rows as usize
    }
}

impl SheetGeometry {
    /// Derives the cell grid of a sheet image of `sheet_size` pixels.
    ///
    /// Returns `None` when the cell size has a zero side or the cells, margin, and spacing do
    /// not tile the image exactly in both directions.
    pub fn grid(self, sheet_size: UVec2) -> Option<SheetGrid> {
        if self.cell_size.x == 0 || self.cell_size.y == 0 {
            return None;
        }
        Some(SheetGrid {
            columns: self.cell_count(sheet_size.x, self.cell_size.x)?,
            rows: self.cell_count(sheet_size.y, self.cell_size.y)?,
        })
    }

    /// Cells along one axis: `(length - 2 * margin + spacing) / (cell + spacing)`, which must
    /// divide exactly and give at least one cell.
    fn cell_count(self, length: u32, cell: u32) -> Option<u32> {
        let inner = length.checked_sub(self.margin.checked_mul(2)?)?;
        let numerator = inner.checked_add(self.spacing)?;
        let step = cell.checked_add(self.spacing)?;
        (numerator % step == 0 && numerator >= step).then(|| numerator / step)
    }

    /// Top-left pixel of the cell in `column` and `row`.
    fn cell_origin(self, column: usize, row: usize) -> (usize, usize) {
        let step_x = (self.cell_size.x + self.spacing) as usize;
        let step_y = (self.cell_size.y + self.spacing) as usize;
        (
            self.margin as usize + column * step_x,
            self.margin as usize + row * step_y,
        )
    }
}

/// The 256 characters of code page 437, one entry per slot.
pub(crate) fn code_page_437_slots() -> Vec<Option<char>> {
    CODE_PAGE_437_ROWS
        .iter()
        .flat_map(|row| row.chars())
        .map(Some)
        .collect()
}

/// Copies the glyph cells out of an RGBA8 sheet into one tall column, one cell after the other in
/// reading order. `data` must be exactly `sheet_width` pixels wide and match `grid` for
/// `geometry`, which [`SheetGeometry::grid`] guarantees for a sheet it accepted.
pub(crate) fn restack_sheet(
    data: &[u8],
    sheet_width: u32,
    geometry: SheetGeometry,
    grid: SheetGrid,
) -> Vec<u8> {
    let sheet_width = sheet_width as usize;
    let (cell_width, cell_height) = (geometry.cell_size.x as usize, geometry.cell_size.y as usize);
    let mut stacked =
        Vec::with_capacity(grid.slot_count() * cell_width * cell_height * BYTES_PER_PIXEL);
    for row in 0..grid.rows as usize {
        for column in 0..grid.columns as usize {
            let (origin_x, origin_y) = geometry.cell_origin(column, row);
            for pixel_row in 0..cell_height {
                let start = ((origin_y + pixel_row) * sheet_width + origin_x) * BYTES_PER_PIXEL;
                stacked.extend_from_slice(&data[start..start + cell_width * BYTES_PER_PIXEL]);
            }
        }
    }
    stacked
}

/// Scales one RGBA8 glyph from `source_size` to `target_size` with nearest-neighbor sampling:
/// target pixel `t` takes source pixel `floor(t * source / target)` on each axis.
pub(crate) fn resize_nearest(data: &[u8], source_size: UVec2, target_size: UVec2) -> Vec<u8> {
    let (source_width, source_height) = (source_size.x as usize, source_size.y as usize);
    let (target_width, target_height) = (target_size.x as usize, target_size.y as usize);
    let mut resized = Vec::with_capacity(target_width * target_height * BYTES_PER_PIXEL);
    for target_y in 0..target_height {
        let source_y = target_y * source_height / target_height;
        for target_x in 0..target_width {
            let source_x = target_x * source_width / target_width;
            let start = (source_y * source_width + source_x) * BYTES_PER_PIXEL;
            resized.extend_from_slice(&data[start..start + BYTES_PER_PIXEL]);
        }
    }
    resized
}

/// Where a registered sheet's layout comes from.
#[derive(Clone, Debug, PartialEq)]
pub enum GlyphSheetSource {
    /// A RON layout file, relative to the assets folder.
    LayoutFile(PathBuf),
    /// A layout built in code.
    Layout(GlyphSheetLayout),
}

/// Sheets registered with [`GlyphSheetAppExt::register_glyph_sheet`], loaded at startup.
#[derive(Resource, Default, Debug)]
pub(crate) struct GlyphSheetRegistrations {
    entries: Vec<(GridFont, GlyphSheetSource)>,
    /// Set once `load_glyph_fonts` has read the entries.
    fonts_loaded: bool,
}

/// Warns and returns true when a registration comes after fonts were loaded, so it is ignored.
pub(crate) fn warn_if_registered_late(fonts_loaded: bool, font: &GridFont) -> bool {
    if fonts_loaded {
        warn!(
            "font {} was registered after fonts loaded and will be ignored; register fonts \
             before the app runs",
            font.name()
        );
    }
    fonts_loaded
}

impl GlyphSheetRegistrations {
    /// Every registration, in the order it was made.
    pub fn entries(&self) -> &[(GridFont, GlyphSheetSource)] {
        &self.entries
    }

    /// Records that `load_glyph_fonts` has read the entries, so later registrations are ignored.
    pub(crate) const fn mark_fonts_loaded(&mut self) {
        self.fonts_loaded = true;
    }

    /// True once `load_glyph_fonts` has read the entries.
    pub(crate) const fn fonts_loaded(&self) -> bool {
        self.fonts_loaded
    }
}

/// Adds glyph sheet registration to [`App`].
pub trait GlyphSheetAppExt {
    /// Registers a custom font under `font`. Its files load in the background through the asset
    /// server, starting in `TerminalStartup`, so register before the app runs. Until it is ready
    /// ([`FontStatus::Loaded`](super::FontStatus::Loaded)), grids that use it draw nothing; they
    /// appear on their own. Characters the sheet lacks come from the closest Saiksistt font. A
    /// name that is a Saiksistt name or is registered twice is reported at load, and the later
    /// registration is skipped.
    fn register_glyph_sheet(&mut self, font: GridFont, source: GlyphSheetSource) -> &mut Self;

    /// Registers a font whose glyphs `generator` draws on demand. Characters it does not draw
    /// come from the closest Saiksistt font, like a custom sheet's missing glyphs. Like sheets,
    /// it loads in `TerminalStartup`, and a name that is taken is reported at load and skipped.
    fn register_generated_font(
        &mut self,
        font: GridFont,
        cell_size: UVec2,
        generator: impl GlyphGenerator,
    ) -> &mut Self;

    /// Registers a TrueType font file under `font`. `path` is relative to the assets folder and is
    /// loaded in the background like a sheet, so register before the app runs. Cells are sized
    /// from the font at the pixel height of `settings`; characters the font lacks come from the
    /// closest Saiksistt font. A missing or unusable file, or a name that is taken, is reported at
    /// load and skipped.
    fn register_true_type_font(
        &mut self,
        font: GridFont,
        path: impl Into<String>,
        settings: TrueTypeSettings,
    ) -> &mut Self;
}

impl GlyphSheetAppExt for App {
    fn register_glyph_sheet(&mut self, font: GridFont, source: GlyphSheetSource) -> &mut Self {
        let late = {
            let mut registrations = self
                .world_mut()
                .get_resource_or_insert_with(GlyphSheetRegistrations::default);
            let late = warn_if_registered_late(registrations.fonts_loaded(), &font);
            registrations.entries.push((font.clone(), source));
            late
        };
        if !late {
            mark_font_registered(self.world_mut(), &font);
        }
        self
    }

    fn register_generated_font(
        &mut self,
        font: GridFont,
        cell_size: UVec2,
        generator: impl GlyphGenerator,
    ) -> &mut Self {
        let late = {
            let mut registrations = self
                .world_mut()
                .get_resource_or_insert_with(GeneratedFontRegistrations::default);
            let late = warn_if_registered_late(registrations.fonts_loaded(), &font);
            registrations
                .entries
                .push((font.clone(), cell_size, Arc::new(generator)));
            late
        };
        if !late {
            mark_font_registered(self.world_mut(), &font);
        }
        self
    }

    fn register_true_type_font(
        &mut self,
        font: GridFont,
        path: impl Into<String>,
        settings: TrueTypeSettings,
    ) -> &mut Self {
        let late = {
            let mut registrations = self
                .world_mut()
                .get_resource_or_insert_with(GeneratedFontRegistrations::default);
            let late = warn_if_registered_late(registrations.fonts_loaded(), &font);
            registrations.true_type_entries.push((
                font.clone(),
                PathBuf::from(path.into()),
                settings,
            ));
            late
        };
        if !late {
            mark_font_registered(self.world_mut(), &font);
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::character_list::parse_character_list;

    const LIST_8X16: &str = include_str!("../../assets/fonts/saiksistt/saiksistt-8x16.txt");

    #[test]
    fn late_registration_is_detected_and_stored() {
        let font = GridFont::named_static("late-font");
        assert!(!warn_if_registered_late(false, &font));
        assert!(warn_if_registered_late(true, &font));

        let mut app = App::new();
        let mut loaded_registrations = GlyphSheetRegistrations::default();
        loaded_registrations.mark_fonts_loaded();
        app.world_mut().insert_resource(loaded_registrations);
        app.register_glyph_sheet(
            font,
            GlyphSheetSource::LayoutFile(PathBuf::from("late.ron")),
        );
        let registrations = app.world().resource::<GlyphSheetRegistrations>();
        assert!(registrations.fonts_loaded());
        assert_eq!(registrations.entries().len(), 1);
    }

    fn geometry(cell: u32, margin: u32, spacing: u32) -> SheetGeometry {
        SheetGeometry {
            cell_size: UVec2::new(cell, cell),
            margin,
            spacing,
        }
    }

    #[test]
    fn grid_without_margin_or_spacing() {
        let grid = geometry(8, 0, 0).grid(UVec2::new(128, 64));
        assert_eq!(
            grid,
            Some(SheetGrid {
                columns: 16,
                rows: 8
            })
        );
    }

    #[test]
    fn grid_with_margin_and_spacing() {
        let grid = geometry(12, 2, 1).grid(UVec2::new(211, 211));
        assert_eq!(
            grid,
            Some(SheetGrid {
                columns: 16,
                rows: 16
            })
        );
        assert_eq!(grid.map(SheetGrid::slot_count), Some(256));
    }

    #[test]
    fn grid_rejects_sizes_that_do_not_tile() {
        let sheet = geometry(12, 2, 1);
        assert_eq!(sheet.grid(UVec2::new(210, 211)), None);
        assert_eq!(sheet.grid(UVec2::new(211, 212)), None);
        assert_eq!(sheet.grid(UVec2::new(3, 3)), None);
        assert_eq!(geometry(0, 0, 0).grid(UVec2::new(16, 16)), None);
        assert_eq!(geometry(8, u32::MAX, 0).grid(UVec2::new(16, 16)), None);
    }

    #[test]
    fn restack_honors_margin_and_spacing() {
        // 1x1 cells, margin 1, spacing 1: a 5x3 sheet holds 2 columns and 1 row of cells at
        // x = 1 and x = 3, y = 1. Every pixel's first byte is its own x coordinate.
        let mut sheet = Vec::new();
        for _row in 0..3 {
            for x in 0..5u8 {
                sheet.extend_from_slice(&[x, 0, 0, 255]);
            }
        }
        let sheet_geometry = geometry(1, 1, 1);
        let grid = sheet_geometry.grid(UVec2::new(5, 3));
        assert_eq!(
            grid,
            Some(SheetGrid {
                columns: 2,
                rows: 1
            })
        );
        let stacked = restack_sheet(
            &sheet,
            5,
            sheet_geometry,
            SheetGrid {
                columns: 2,
                rows: 1,
            },
        );
        let first_bytes: Vec<u8> = stacked.chunks(4).map(|pixel| pixel[0]).collect();
        assert_eq!(first_bytes, vec![1, 3]);
    }

    #[test]
    fn restack_keeps_rows_of_wider_cells_together() {
        // 2x2 cells, no margin: 2 columns and 1 row; value encodes slot and pixel row.
        let mut sheet = Vec::new();
        for pixel_row in 0..2u8 {
            for column in 0..4u8 {
                sheet.extend_from_slice(&[(column / 2) * 10 + pixel_row, 0, 0, 255]);
            }
        }
        let stacked = restack_sheet(
            &sheet,
            4,
            geometry(2, 0, 0),
            SheetGrid {
                columns: 2,
                rows: 1,
            },
        );
        let values: Vec<u8> = stacked.chunks(4).map(|pixel| pixel[0]).collect();
        assert_eq!(values, vec![0, 0, 1, 1, 10, 10, 11, 11]);
    }

    #[test]
    fn code_page_437_matches_the_start_of_the_saiksistt_list() {
        let table = code_page_437_slots();
        assert_eq!(table.len(), CODE_PAGE_437_SLOT_COUNT);
        let parsed = parse_character_list(LIST_8X16).unwrap();
        assert_eq!(parsed[..CODE_PAGE_437_SLOT_COUNT], table[..]);
    }

    #[test]
    fn resize_is_identity_at_the_same_size() {
        let data: Vec<u8> = (0..16).collect();
        let size = UVec2::new(2, 2);
        assert_eq!(resize_nearest(&data, size, size), data);
    }

    #[test]
    fn resize_doubles_pixels() {
        let data = vec![1, 1, 1, 1, 2, 2, 2, 2];
        let resized = resize_nearest(&data, UVec2::new(2, 1), UVec2::new(4, 2));
        let values: Vec<u8> = resized.chunks(4).map(|pixel| pixel[0]).collect();
        assert_eq!(values, vec![1, 1, 2, 2, 1, 1, 2, 2]);
    }

    #[test]
    fn resize_eight_to_twelve_uses_floor_of_scaled_index() {
        let data: Vec<u8> = (0..8u8).flat_map(|x| [x, 0, 0, 255]).collect();
        let resized = resize_nearest(&data, UVec2::new(8, 1), UVec2::new(12, 1));
        let values: Vec<u8> = resized.chunks(4).map(|pixel| pixel[0]).collect();
        let expected: Vec<u8> = (0..12u8).map(|target| target * 8 / 12).collect();
        assert_eq!(values, expected);
    }

    #[test]
    fn layout_parses_with_all_fields() {
        let text = r#"(
            image: "fonts/a/a.png",
            cell_size: (12, 10),
            margin: 2,
            spacing: 1,
            character_order: CharacterListFile("fonts/a/a.txt"),
            fallback_glyph: '!',
        )"#;
        let layout: GlyphSheetLayout = ron::from_str(text).unwrap();
        assert_eq!(layout.image, PathBuf::from("fonts/a/a.png"));
        assert_eq!(layout.cell_size, UVec2::new(12, 10));
        assert_eq!((layout.margin, layout.spacing), (2, 1));
        assert_eq!(
            layout.character_order,
            CharacterOrder::CharacterListFile(PathBuf::from("fonts/a/a.txt"))
        );
        assert_eq!(layout.fallback_glyph, '!');
    }

    const KEY: (u8, u8, u8) = (255, 0, 255);

    fn keyed_colors(glyph_colors: GlyphColors) -> SheetColors {
        SheetColors {
            color_key: Some(KEY),
            glyph_colors,
        }
    }

    #[test]
    fn color_key_clears_exact_matches_only() {
        let mut data = vec![
            255, 0, 255, 255, // exact key
            255, 0, 255, 7, // exact key with another alpha
            255, 0, 254, 255, // near the key
            64, 64, 64, 128, // glyph pixel
        ];
        keyed_colors(GlyphColors::AsDrawn).apply(&mut data);
        assert_eq!(
            data,
            vec![0, 0, 0, 0, 0, 0, 0, 0, 255, 0, 254, 255, 64, 64, 64, 128]
        );
    }

    #[test]
    fn white_keeps_alpha_and_runs_after_the_key() {
        let mut data = vec![255, 0, 255, 255, 64, 64, 64, 128, 1, 2, 3, 0];
        keyed_colors(GlyphColors::White).apply(&mut data);
        assert_eq!(data, vec![0, 0, 0, 0, 255, 255, 255, 128, 255, 255, 255, 0]);
    }

    #[test]
    fn default_colors_change_nothing_and_handle_empty_data() {
        let colors = SheetColors::default();
        assert!(colors.is_identity());
        let mut data = vec![255, 0, 255, 255, 9];
        colors.apply(&mut data);
        assert_eq!(data, vec![255, 0, 255, 255, 9]);
        keyed_colors(GlyphColors::White).apply(&mut []);
    }

    #[test]
    fn layout_parses_color_key_and_glyph_colors() {
        let text = r#"(image: "a.png", cell_size: (8, 8), character_order: CodePage437,
            color_key: Some((255, 0, 255)), glyph_colors: White)"#;
        let layout: GlyphSheetLayout = ron::from_str(text).unwrap();
        assert_eq!(layout.colors(), keyed_colors(GlyphColors::White));
    }

    #[test]
    fn the_test_sheet_layout_still_parses_with_default_colors() {
        let text = include_str!("../../assets/fonts/test-12x12/test-12x12.ron");
        let layout: GlyphSheetLayout = ron::from_str(text).unwrap();
        assert!(layout.colors().is_identity());
    }

    #[test]
    fn dot_shape_is_round_when_the_field_is_absent() {
        let text = r#"(image: "a.png", cell_size: (8, 8), character_order: CodePage437)"#;
        let layout: GlyphSheetLayout = ron::from_str(text).unwrap();
        assert_eq!(layout.dot_shape, DotShape::Round);
    }

    #[test]
    fn dot_shape_square_parses() {
        let text = r#"(image: "a.png", cell_size: (8, 8), character_order: CodePage437,
            dot_shape: Square)"#;
        let layout: GlyphSheetLayout = ron::from_str(text).unwrap();
        assert_eq!(layout.dot_shape, DotShape::Square);
    }

    #[test]
    fn the_existing_test_sheet_layouts_keep_round_dots() {
        for text in [
            include_str!("../../assets/fonts/test-12x12/test-12x12.ron"),
            include_str!("../../assets/fonts/test-12x12-keyed/test-12x12-keyed.ron"),
            include_str!("../../assets/fonts/test-12x12-colors/test-12x12-colors.ron"),
        ] {
            let layout: GlyphSheetLayout = ron::from_str(text).unwrap();
            assert_eq!(layout.dot_shape, DotShape::Round);
        }
    }

    #[test]
    fn layout_defaults_margin_spacing_and_fallback_glyph() {
        let text = r#"(image: "a.png", cell_size: (8, 8), character_order: CodePage437)"#;
        let layout: GlyphSheetLayout = ron::from_str(text).unwrap();
        assert_eq!((layout.margin, layout.spacing), (0, 0));
        assert_eq!(layout.fallback_glyph, '?');
        assert_eq!(layout.character_order, CharacterOrder::CodePage437);
    }
}
