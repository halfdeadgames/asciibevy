//! Font choice per grid and the loaded glyph textures.

use std::{
    collections::HashMap,
    fmt, fs, io,
    path::{Path, PathBuf},
};

use bevy::{
    asset::{RenderAssetUsages, io::file::FileAssetReader},
    ecs::reflect::ReflectComponent,
    image::{
        CompressedImageFormats, ImageSampler, ImageType, TextureError, TextureReinterpretationError,
    },
    prelude::*,
    render::{
        render_resource::{Extent3d, TextureDimension},
        renderer::RenderDevice,
    },
};

use super::character_list::{
    CharacterListError, first_row_with_wrong_length, first_slot_per_character, parse_character_list,
};

/// Glyphs per row of a sheet PNG.
const SHEET_COLUMNS: u32 = 16;
/// Largest slot count a tile index (`u16`) can address.
const MAXIMUM_SLOT_COUNT: usize = u16::MAX as usize + 1;
const FONT_FOLDER: &str = "assets/fonts/saiksistt";
const FULL_BLOCK: char = '█';
const FALLBACK_CHARACTER: char = '?';

/// Which bitmap font a grid is drawn with. Replace the component to switch fonts.
#[derive(Component, Reflect, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[reflect(Component)]
pub enum GridFont {
    /// 8 by 8 pixel cells.
    Saiksistt8x8,
    /// 8 by 16 pixel cells.
    Saiksistt8x16,
    /// 16 by 16 pixel cells.
    Saiksistt16x16,
    /// 16 by 32 pixel cells.
    Saiksistt16x32,
}

impl GridFont {
    /// Every font, in cycling order.
    pub const ALL: [Self; 4] = [
        Self::Saiksistt8x8,
        Self::Saiksistt8x16,
        Self::Saiksistt16x16,
        Self::Saiksistt16x32,
    ];

    /// Size of one cell in pixels.
    pub const fn cell_size(self) -> UVec2 {
        match self {
            Self::Saiksistt8x8 => UVec2::new(8, 8),
            Self::Saiksistt8x16 => UVec2::new(8, 16),
            Self::Saiksistt16x16 => UVec2::new(16, 16),
            Self::Saiksistt16x32 => UVec2::new(16, 32),
        }
    }

    /// Cell width divided by cell height: 1.0 for square cells, 0.5 for cells twice as tall as
    /// wide. Pass it to [`CenteredShape`](super::CenteredShape) so shapes look round on screen.
    pub fn cell_aspect(self) -> f32 {
        let size = self.cell_size();
        size.x as f32 / size.y as f32
    }

    /// File name without extension, shared by the sheet PNG and the character list.
    pub const fn file_stem(self) -> &'static str {
        match self {
            Self::Saiksistt8x8 => "saiksistt-8x8",
            Self::Saiksistt8x16 => "saiksistt-8x16",
            Self::Saiksistt16x16 => "saiksistt-16x16",
            Self::Saiksistt16x32 => "saiksistt-16x32",
        }
    }

    /// The next font in [`GridFont::ALL`], wrapping around after the last.
    pub const fn next(self) -> Self {
        match self {
            Self::Saiksistt8x8 => Self::Saiksistt8x16,
            Self::Saiksistt8x16 => Self::Saiksistt16x16,
            Self::Saiksistt16x16 => Self::Saiksistt16x32,
            Self::Saiksistt16x32 => Self::Saiksistt8x8,
        }
    }
}

/// One loaded font: a 2D array texture with one layer per glyph slot, and the character map.
#[derive(Clone, Debug)]
pub struct LoadedFont {
    tileset: Handle<Image>,
    slots: Vec<Option<char>>,
    slot_by_character: HashMap<char, u16>,
}

impl LoadedFont {
    /// Builds a font from its array texture and slot list.
    pub fn new(tileset: Handle<Image>, slots: Vec<Option<char>>) -> Self {
        let slot_by_character = first_slot_per_character(&slots);
        Self {
            tileset,
            slots,
            slot_by_character,
        }
    }

    /// The array texture, one layer per slot.
    pub fn tileset(&self) -> &Handle<Image> {
        &self.tileset
    }

    /// The character in each slot, in slot order. `None` is an empty slot.
    pub fn slots(&self) -> &[Option<char>] {
        &self.slots
    }

    /// Slot of `character`. A character missing from the font gives the slot of `?`, and slot 0
    /// if the font has no `?` either.
    pub fn slot_for(&self, character: char) -> u16 {
        self.slot_by_character
            .get(&character)
            .or_else(|| self.slot_by_character.get(&FALLBACK_CHARACTER))
            .copied()
            .unwrap_or(0)
    }

    /// Slot of the full block `█`, used to paint cell backgrounds.
    pub fn background_slot(&self) -> u16 {
        self.slot_for(FULL_BLOCK)
    }
}

/// Every font that loaded. A font that failed to load is absent.
#[derive(Resource, Default, Debug)]
pub struct GlyphFonts {
    fonts: HashMap<GridFont, LoadedFont>,
}

impl GlyphFonts {
    /// The loaded font, or `None` if it failed to load.
    pub fn get(&self, font: GridFont) -> Option<&LoadedFont> {
        self.fonts.get(&font)
    }
}

/// Why a font could not be loaded.
#[derive(Debug)]
pub enum FontLoadError {
    /// A file could not be read.
    Read {
        /// The file.
        path: PathBuf,
        /// The operating system error.
        source: io::Error,
    },
    /// The PNG could not be decoded.
    Decode {
        /// The file.
        path: PathBuf,
        /// The decoder error.
        source: TextureError,
    },
    /// The character list is malformed.
    CharacterList {
        /// The file.
        path: PathBuf,
        /// The parse error.
        source: CharacterListError,
    },
    /// The decoded sheet has no CPU pixel data.
    MissingPixelData,
    /// A character list row does not hold one slot per sheet column.
    CharacterListRowLength {
        /// The character list file.
        path: PathBuf,
        /// The 1-based line number of the first bad row.
        line: usize,
        /// How many slots that row holds.
        slot_count: usize,
    },
    /// Sheet size, pixel size, and slot count do not agree.
    SheetShape {
        /// Sheet width in pixels.
        width: u32,
        /// Sheet height in pixels.
        height: u32,
        /// Length of the pixel data in bytes.
        data_length: usize,
        /// Slots in the character list.
        slot_count: usize,
    },
    /// More slots than a `u16` tile index can address.
    TooManySlots {
        /// Slots in the character list.
        slot_count: usize,
    },
    /// The restacked image could not become an array texture.
    Reinterpret(TextureReinterpretationError),
}

impl fmt::Display for FontLoadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read { path, source } => {
                write!(formatter, "cannot read {}: {source}", path.display())
            }
            Self::Decode { path, source } => {
                write!(formatter, "cannot decode {}: {source}", path.display())
            }
            Self::CharacterList { path, source } => {
                write!(formatter, "bad character list {}: {source}", path.display())
            }
            Self::MissingPixelData => write!(formatter, "decoded sheet has no pixel data"),
            Self::CharacterListRowLength {
                path,
                line,
                slot_count,
            } => write!(
                formatter,
                "{} line {line} has {slot_count} slots instead of {SHEET_COLUMNS}; look for a \
                 stray or invisible character",
                path.display()
            ),
            Self::SheetShape {
                width,
                height,
                data_length,
                slot_count,
            } => write!(
                formatter,
                "sheet {width}x{height} with {data_length} bytes does not fit the {slot_count} \
                 slots in the character list"
            ),
            Self::TooManySlots { slot_count } => write!(
                formatter,
                "{slot_count} slots exceed the {MAXIMUM_SLOT_COUNT} a tile can address"
            ),
            Self::Reinterpret(source) => write!(formatter, "cannot build array texture: {source}"),
        }
    }
}

impl std::error::Error for FontLoadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Read { source, .. } => Some(source),
            Self::Decode { source, .. } => Some(source),
            Self::CharacterList { source, .. } => Some(source),
            Self::Reinterpret(source) => Some(source),
            Self::MissingPixelData
            | Self::CharacterListRowLength { .. }
            | Self::SheetShape { .. }
            | Self::TooManySlots { .. } => None,
        }
    }
}

/// Loads all four fonts from the asset folder, synchronously. A failure is logged and that font
/// stays absent.
pub fn load_glyph_fonts(mut glyph_fonts: ResMut<GlyphFonts>, mut images: ResMut<Assets<Image>>) {
    let folder = FileAssetReader::get_base_path().join(FONT_FOLDER);
    for font in GridFont::ALL {
        match load_font(font, &folder, &mut images) {
            Ok(loaded) => {
                glyph_fonts.fonts.insert(font, loaded);
            }
            Err(error) => error!("failed to load font {}: {error}", font.file_stem()),
        }
    }
}

/// Logs each font's slot count and the GPU array layer limit, and errors for a font over it.
pub fn report_font_capacity(glyph_fonts: Res<GlyphFonts>, render_device: Res<RenderDevice>) {
    let layer_limit = render_device.limits().max_texture_array_layers;
    info!("GPU max_texture_array_layers: {layer_limit}");
    for font in GridFont::ALL {
        let Some(loaded) = glyph_fonts.get(font) else {
            warn!("font {} is not loaded", font.file_stem());
            continue;
        };
        let slot_count = loaded.slots().len();
        info!("font {}: {slot_count} slots", font.file_stem());
        if !u32::try_from(slot_count).is_ok_and(|count| count <= layer_limit) {
            error!(
                "font {} has {slot_count} slots, over the GPU limit of {layer_limit} array layers",
                font.file_stem()
            );
        }
    }
}

fn load_font(
    font: GridFont,
    folder: &Path,
    images: &mut Assets<Image>,
) -> Result<LoadedFont, FontLoadError> {
    let list_path = folder.join(format!("{}.txt", font.file_stem()));
    let sheet_path = folder.join(format!("{}.png", font.file_stem()));

    let list_text = fs::read_to_string(&list_path).map_err(|source| FontLoadError::Read {
        path: list_path.clone(),
        source,
    })?;
    let slots =
        parse_character_list(&list_text).map_err(|source| FontLoadError::CharacterList {
            path: list_path.clone(),
            source,
        })?;
    if let Some((line, slot_count)) =
        first_row_with_wrong_length(&list_text, SHEET_COLUMNS as usize)
    {
        return Err(FontLoadError::CharacterListRowLength {
            path: list_path,
            line,
            slot_count,
        });
    }
    let sheet_bytes = fs::read(&sheet_path).map_err(|source| FontLoadError::Read {
        path: sheet_path.clone(),
        source,
    })?;
    let sheet = Image::from_buffer(
        &sheet_bytes,
        ImageType::Extension("png"),
        CompressedImageFormats::NONE,
        true,
        ImageSampler::nearest(),
        RenderAssetUsages::default(),
    )
    .map_err(|source| FontLoadError::Decode {
        path: sheet_path,
        source,
    })?;

    let tileset = stack_glyph_layers(&sheet, font.cell_size(), slots.len())?;
    Ok(LoadedFont::new(images.add(tileset), slots))
}

fn stack_glyph_layers(
    sheet: &Image,
    cell_size: UVec2,
    slot_count: usize,
) -> Result<Image, FontLoadError> {
    if slot_count > MAXIMUM_SLOT_COUNT {
        return Err(FontLoadError::TooManySlots { slot_count });
    }
    let data = sheet
        .data
        .as_deref()
        .ok_or(FontLoadError::MissingPixelData)?;
    check_sheet_shape(
        sheet.width(),
        sheet.height(),
        data.len(),
        cell_size,
        slot_count,
    )?;

    let stacked = restack_sheet(data, sheet.width(), cell_size, slot_count);
    let layer_count =
        u32::try_from(slot_count).map_err(|_| FontLoadError::TooManySlots { slot_count })?;
    let mut tileset = Image::new(
        Extent3d {
            width: cell_size.x,
            height: cell_size.y * layer_count,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        stacked,
        sheet.texture_descriptor.format,
        RenderAssetUsages::default(),
    );
    tileset.sampler = ImageSampler::nearest();
    tileset
        .reinterpret_stacked_2d_as_array(layer_count)
        .map_err(FontLoadError::Reinterpret)?;
    Ok(tileset)
}

/// Checks the sheet is 16 glyphs wide, whole rows tall, 4 bytes per pixel, and holds exactly
/// `slot_count` slots.
fn check_sheet_shape(
    width: u32,
    height: u32,
    data_length: usize,
    cell_size: UVec2,
    slot_count: usize,
) -> Result<(), FontLoadError> {
    let rows = (height / cell_size.y) as usize;
    let fits = width == SHEET_COLUMNS * cell_size.x
        && height.is_multiple_of(cell_size.y)
        && rows * SHEET_COLUMNS as usize == slot_count
        && data_length == width as usize * height as usize * 4;
    if fits {
        Ok(())
    } else {
        Err(FontLoadError::SheetShape {
            width,
            height,
            data_length,
            slot_count,
        })
    }
}

/// Copies glyph cells out of the 16-column sheet into one tall column, slot order preserved.
/// The shape must have passed [`check_sheet_shape`].
fn restack_sheet(data: &[u8], sheet_width: u32, cell_size: UVec2, slot_count: usize) -> Vec<u8> {
    const BYTES_PER_PIXEL: usize = 4;
    let sheet_width = sheet_width as usize;
    let (cell_width, cell_height) = (cell_size.x as usize, cell_size.y as usize);
    let columns = SHEET_COLUMNS as usize;
    let mut stacked = Vec::with_capacity(slot_count * cell_width * cell_height * BYTES_PER_PIXEL);
    for slot in 0..slot_count {
        let (sheet_row, sheet_column) = (slot / columns, slot % columns);
        for pixel_row in 0..cell_height {
            let start = ((sheet_row * cell_height + pixel_row) * sheet_width
                + sheet_column * cell_width)
                * BYTES_PER_PIXEL;
            stacked.extend_from_slice(&data[start..start + cell_width * BYTES_PER_PIXEL]);
        }
    }
    stacked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_cycles_through_all_fonts() {
        let mut font = GridFont::ALL[0];
        for expected in GridFont::ALL.iter().skip(1).chain(GridFont::ALL.first()) {
            font = font.next();
            assert_eq!(font, *expected);
        }
    }

    #[test]
    fn file_stems_and_sizes() {
        assert_eq!(GridFont::Saiksistt8x16.file_stem(), "saiksistt-8x16");
        assert_eq!(GridFont::Saiksistt16x32.cell_size(), UVec2::new(16, 32));
    }

    #[test]
    fn cell_aspect_is_width_over_height() {
        let expected = [
            (GridFont::Saiksistt8x8, 1.0),
            (GridFont::Saiksistt8x16, 0.5),
            (GridFont::Saiksistt16x16, 1.0),
            (GridFont::Saiksistt16x32, 0.5),
        ];
        for (font, aspect) in expected {
            assert!(
                (font.cell_aspect() - aspect).abs() < f32::EPSILON,
                "{font:?}"
            );
        }
    }

    #[test]
    fn restack_moves_each_slot_into_its_own_layer() {
        // 1x1 cells: a 16x2 sheet holds 32 slots, each pixel's first byte is its slot number.
        let mut sheet = Vec::new();
        for slot in 0..32u8 {
            sheet.extend_from_slice(&[slot, 0, 0, 255]);
        }
        let stacked = restack_sheet(&sheet, 16, UVec2::new(1, 1), 32);
        let first_bytes: Vec<u8> = stacked.chunks(4).map(|pixel| pixel[0]).collect();
        assert_eq!(first_bytes, (0..32).collect::<Vec<u8>>());
    }

    #[test]
    fn restack_keeps_rows_of_wider_cells_together() {
        // 2x2 cells, 2 slots in one 32x2 sheet row: pixel value encodes slot and pixel row.
        let mut sheet = Vec::new();
        for pixel_row in 0..2u8 {
            for column in 0..32u8 {
                let slot = column / 2;
                sheet.extend_from_slice(&[slot * 10 + pixel_row, 0, 0, 255]);
            }
        }
        let stacked = restack_sheet(&sheet, 32, UVec2::new(2, 2), 2);
        let values: Vec<u8> = stacked.chunks(4).map(|pixel| pixel[0]).collect();
        assert_eq!(values, vec![0, 0, 1, 1, 10, 10, 11, 11]);
    }

    #[test]
    fn shape_check_accepts_matching_and_rejects_others() {
        let cell = UVec2::new(8, 16);
        let good = check_sheet_shape(128, 736, 128 * 736 * 4, cell, 736);
        assert!(good.is_ok());
        assert!(check_sheet_shape(128, 736, 128 * 736 * 4, cell, 735).is_err());
        assert!(check_sheet_shape(120, 736, 120 * 736 * 4, cell, 736).is_err());
        assert!(check_sheet_shape(128, 736, 128 * 736 * 3, cell, 736).is_err());
    }

    #[test]
    fn missing_character_falls_back_to_question_mark() {
        let slots = vec![Some('a'), Some('?'), Some('█')];
        let font = LoadedFont::new(Handle::default(), slots);
        assert_eq!(font.slot_for('a'), 0);
        assert_eq!(font.slot_for('Z'), 1);
        assert_eq!(font.background_slot(), 2);
    }
}
