//! Font choice per grid, the loaded glyph textures, and how fonts are built.
//!
//! A [`GridFont`] is only a name. The four Saiksistt fonts are embedded in the program and always
//! present. Register your own sheet with
//! [`GlyphSheetAppExt::register_glyph_sheet`](super::GlyphSheetAppExt::register_glyph_sheet); see
//! [`GlyphSheetLayout`] for the layout file.
//!
//! Every loaded font gets one atlas array texture that packs many glyphs into each layer, so
//! it fits GPUs that allow only 256 layers of 2048 pixels (WebGL2, phones). The atlas starts with
//! only the fallback glyph and takes in each other glyph the first time a grid draws it (see
//! `font_atlas`), so a font with thousands of glyphs costs texture memory only for the ones in
//! use. The grid shader paints cell backgrounds itself, so no glyph is spent on them. A custom
//! font also gets every character it lacks from the Saiksistt font whose cells look most like its
//! own, resized to its cell size, so a sheet only needs to hold the glyphs it wants to change. A
//! generated font (see [`GlyphGenerator`](super::GlyphGenerator)) has no sheet: its glyph set is
//! that closest Saiksistt font, and its generator draws glyphs on top of it on demand. A font that
//! fails to load is logged and stays absent.

use std::{
    borrow::Cow,
    cmp::Ordering,
    collections::{HashMap, HashSet, hash_map::Entry},
    fmt, io,
    path::{Component, Path, PathBuf},
    sync::Arc,
};

use bevy::{
    asset::{AssetLoader, LoadContext, LoadState, RenderAssetUsages, io::Reader},
    ecs::{reflect::ReflectComponent, system::SystemParam},
    image::{CompressedImageFormats, ImageLoaderSettings, ImageSampler, ImageType, TextureError},
    prelude::*,
    reflect::TypePath,
    render::{render_resource::TextureFormat, renderer::RenderDevice},
};

use super::atlas::{AtlasError, AtlasLimits};
use super::character_list::{
    CharacterListError, first_row_with_wrong_length, first_slot_per_character, parse_character_list,
};
use super::dot_glyphs;
use super::font_atlas::{FontAtlas, FontAtlases};
use super::glyph_generator::{GeneratedFontRegistrations, GlyphGenerator, SharedGenerator};
use super::glyph_sheet::{
    CODE_PAGE_437_SLOT_COUNT, CharacterOrder, DotShape, GlyphSheetLayout, GlyphSheetRegistrations,
    GlyphSheetSource, SheetColors, SheetGeometry, code_page_437_slots, resize_nearest,
    restack_sheet,
};
use super::growing_atlas::{AtlasBudget, GrowingAtlas};
use super::true_type_font::{TrueTypeError, TrueTypeGlyphGenerator, TrueTypeSettings};

/// Largest slot count the cell data texture's `u32` glyph channel can address.
const MAXIMUM_SLOT_COUNT: usize = u32::MAX as usize;
const WEBGL2_MAXIMUM_TEXTURE_DIMENSION: u32 = 2048;
const WEBGL2_MAXIMUM_TEXTURE_LAYERS: u32 = 256;
const ASSETS_FOLDER: &str = "assets";
const FALLBACK_GLYPH: char = '?';
const BYTES_PER_PIXEL: usize = 4;
const DEFAULT_MEMORY_BUDGET_BYTES_PER_FONT: u64 = 256 * 1024 * 1024;

/// How much texture memory each font's glyph atlas may use.
///
/// Read when the fonts start loading in [`TerminalStartup`](super::TerminalStartup), so insert or
/// change it before the app runs. [`TerminalPlugin`](super::TerminalPlugin) keeps a value
/// inserted earlier.
/// The GPU's texture limits apply as well. A budget smaller than one starting row of glyphs makes
/// that font fail with [`FontLoadError::AtlasBudgetTooSmall`].
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq)]
pub struct GlyphAtlasSettings {
    /// The most texture memory one font's glyph atlas may use, in bytes.
    pub memory_budget_bytes_per_font: u64,
}

impl Default for GlyphAtlasSettings {
    fn default() -> Self {
        Self {
            memory_budget_bytes_per_font: DEFAULT_MEMORY_BUDGET_BYTES_PER_FONT,
        }
    }
}

const NAME_8X8: &str = "saiksistt-8x8";
const NAME_8X16: &str = "saiksistt-8x16";
const NAME_16X16: &str = "saiksistt-16x16";
const NAME_16X32: &str = "saiksistt-16x32";

/// A built-in font: its name, cell size, and the embedded sheet and character list.
struct EmbeddedFont {
    name: &'static str,
    cell_size: UVec2,
    sheet: &'static [u8],
    list: &'static str,
}

const EMBEDDED_FONTS: [EmbeddedFont; 4] = [
    EmbeddedFont {
        name: NAME_8X8,
        cell_size: UVec2::new(8, 8),
        sheet: include_bytes!("../../assets/fonts/saiksistt/saiksistt-8x8.png"),
        list: include_str!("../../assets/fonts/saiksistt/saiksistt-8x8.txt"),
    },
    EmbeddedFont {
        name: NAME_8X16,
        cell_size: UVec2::new(8, 16),
        sheet: include_bytes!("../../assets/fonts/saiksistt/saiksistt-8x16.png"),
        list: include_str!("../../assets/fonts/saiksistt/saiksistt-8x16.txt"),
    },
    EmbeddedFont {
        name: NAME_16X16,
        cell_size: UVec2::new(16, 16),
        sheet: include_bytes!("../../assets/fonts/saiksistt/saiksistt-16x16.png"),
        list: include_str!("../../assets/fonts/saiksistt/saiksistt-16x16.txt"),
    },
    EmbeddedFont {
        name: NAME_16X32,
        cell_size: UVec2::new(16, 32),
        sheet: include_bytes!("../../assets/fonts/saiksistt/saiksistt-16x32.png"),
        list: include_str!("../../assets/fonts/saiksistt/saiksistt-16x32.txt"),
    },
];

/// Which bitmap font a grid is drawn with, by name. Replace the component to switch fonts.
///
/// The name must belong to a built-in or registered font. Until a loaded font is set, the grid
/// draws nothing and a warning is logged. A registered font whose files are still loading
/// ([`FontStatus::Pending`]) draws nothing without a warning, and the grid appears on its own once
/// the font is ready. Ask [`GlyphFonts::status`] or [`GlyphFonts::all_settled`] to wait for it.
#[derive(Component, Reflect, Clone, Debug, PartialEq, Eq, Hash)]
#[reflect(Component)]
pub struct GridFont(Cow<'static, str>);

impl GridFont {
    /// Saiksistt with 8 by 8 pixel cells.
    pub const SAIKSISTT_8X8: Self = Self::named_static(NAME_8X8);
    /// Saiksistt with 8 by 16 pixel cells.
    pub const SAIKSISTT_8X16: Self = Self::named_static(NAME_8X16);
    /// Saiksistt with 16 by 16 pixel cells.
    pub const SAIKSISTT_16X16: Self = Self::named_static(NAME_16X16);
    /// Saiksistt with 16 by 32 pixel cells.
    pub const SAIKSISTT_16X32: Self = Self::named_static(NAME_16X32);
    /// Every Saiksistt font, smallest first.
    pub const SAIKSISTT_ALL: [Self; 4] = [
        Self::SAIKSISTT_8X8,
        Self::SAIKSISTT_8X16,
        Self::SAIKSISTT_16X16,
        Self::SAIKSISTT_16X32,
    ];

    /// A font name known at compile time. Usable in `const` items.
    pub const fn named_static(name: &'static str) -> Self {
        Self(Cow::Borrowed(name))
    }

    /// A font name built at run time.
    pub fn named(name: impl Into<Cow<'static, str>>) -> Self {
        Self(name.into())
    }

    /// The font's name.
    pub fn name(&self) -> &str {
        &self.0
    }
}

/// One loaded font: its cell size and its character map. The glyph pixels live in the font's
/// atlas, which is filled as glyphs are drawn.
#[derive(Clone, Debug)]
pub struct LoadedFont {
    cell_size: UVec2,
    slots: Vec<Option<char>>,
    slot_by_character: HashMap<char, u32>,
    fallback_glyph: char,
}

impl LoadedFont {
    /// Builds a font from its cell size and its slot list.
    pub(crate) fn new(cell_size: UVec2, slots: Vec<Option<char>>, fallback_glyph: char) -> Self {
        let slot_by_character = first_slot_per_character(&slots);
        Self {
            cell_size,
            slots,
            slot_by_character,
            fallback_glyph,
        }
    }

    /// Size of one cell in pixels.
    pub fn cell_size(&self) -> UVec2 {
        self.cell_size
    }

    /// Cell width divided by cell height: 1.0 for square cells, 0.5 for cells twice as tall as
    /// wide. Pass it to [`CenteredShape`](super::CenteredShape) so shapes look round on screen.
    pub fn cell_aspect(&self) -> f32 {
        let cell_size = self.cell_size();
        cell_size.x as f32 / cell_size.y as f32
    }

    /// The character in each slot, in slot order. `None` is an empty slot.
    pub fn slots(&self) -> &[Option<char>] {
        &self.slots
    }

    /// Sheet slot of `character`. A character missing from the font gives the slot of the font's
    /// fallback glyph, and slot 0 if the font has no fallback glyph either. This is the slot in
    /// [`Self::slots`], not the spot the glyph has in the font's atlas texture.
    pub fn slot_for(&self, character: char) -> u32 {
        self.slot_by_character
            .get(&character)
            .or_else(|| self.slot_by_character.get(&self.fallback_glyph))
            .copied()
            .unwrap_or(0)
    }

    /// Whether the font has its own slot for `character`, so it is not drawn as the fallback.
    pub fn has_character(&self, character: char) -> bool {
        self.slot_by_character.contains_key(&character)
    }

    /// The character drawn for characters the font lacks.
    pub fn fallback_glyph(&self) -> char {
        self.fallback_glyph
    }

    /// Whether the fallback glyph has a slot. If not, missing characters draw slot 0.
    pub fn has_fallback_glyph(&self) -> bool {
        self.slot_by_character.contains_key(&self.fallback_glyph)
    }
}

/// Where a font is in its loading, from [`GlyphFonts::status`].
///
/// Fonts with files (sheets, layouts, TrueType) load in the background, so a registered font is
/// [`Pending`](Self::Pending) for a few frames. [`GlyphFonts::load_error`] gives the reason for a
/// [`Failed`](Self::Failed) font.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FontStatus {
    /// No font with this name is registered, and none is built in, so it will never load. Often a
    /// misspelled name; a grid with such a font logs a warning.
    Unknown,
    /// The font is registered and still loading. Grids that use it draw nothing yet and appear on
    /// their own once it is ready.
    Pending,
    /// The font is ready to draw with.
    Loaded,
    /// The font could not load. [`GlyphFonts::load_error`] says why, for example
    /// `if let Some(error) = fonts.load_error(&font) { warn!("{error}") }`.
    Failed,
}

/// Every font that loaded. A font that failed to load is absent, and [`GlyphFonts::load_error`]
/// says why. A font that is still loading is absent too; [`GlyphFonts::status`] tells the cases
/// apart.
#[derive(Resource, Default, Debug)]
pub struct GlyphFonts {
    fonts: HashMap<GridFont, LoadedFont>,
    load_errors: HashMap<GridFont, FontLoadError>,
    pending: HashSet<GridFont>,
    /// Fonts that left the pending list and have no [`FontSettled`] message yet.
    unannounced: Vec<GridFont>,
}

impl GlyphFonts {
    /// Takes `font` off the pending list and queues its [`FontSettled`] message. A font that was
    /// not pending announces nothing, so each registration is announced once.
    fn settle_pending(&mut self, font: &GridFont) {
        if self.pending.remove(font) {
            self.unannounced.push(font.clone());
        }
    }

    /// Forgets the failure of `font`, so it can be registered again.
    fn clear_failure(&mut self, font: &GridFont) {
        self.load_errors.remove(font);
    }

    /// Where `font` is in its loading. A name registered twice reports the first registration's
    /// progress; its rejected duplicate is only visible through [`GlyphFonts::load_error`].
    ///
    /// ```ignore
    /// fn title_ready(fonts: Res<GlyphFonts>) -> bool {
    ///     matches!(fonts.status(&GridFont::named_static("mira")), FontStatus::Loaded)
    /// }
    /// ```
    pub fn status(&self, font: &GridFont) -> FontStatus {
        if self.fonts.contains_key(font) {
            FontStatus::Loaded
        } else if self.pending.contains(font) {
            FontStatus::Pending
        } else if self.load_errors.contains_key(font) {
            FontStatus::Failed
        } else {
            FontStatus::Unknown
        }
    }

    /// True when no registered font is still loading: every one has loaded or failed.
    ///
    /// A font counts as loading from the moment it is registered with the app, so this is false
    /// in `Startup` and `OnEnter` too. A failed font counts as finished; check
    /// [`GlyphFonts::status`] for success.
    pub fn all_settled(&self) -> bool {
        self.pending.is_empty()
    }

    /// The loaded font, or `None` if it failed to load or was never registered. For a font that
    /// failed, [`GlyphFonts::load_error`] gives the reason.
    pub fn get(&self, font: &GridFont) -> Option<&LoadedFont> {
        self.fonts.get(font)
    }

    /// Size of one cell of `font` in pixels (x is the width, y the height).
    ///
    /// # Errors
    /// Returns [`FontLookupError::NotLoaded`] when `font` was never registered, and
    /// [`FontLookupError::FailedToLoad`] when it was registered but could not load.
    pub fn cell_size(&self, font: &GridFont) -> Result<UVec2, FontLookupError> {
        self.loaded(font).map(LoadedFont::cell_size)
    }

    /// Cell width divided by cell height of `font`: 1.0 for square cells, 0.5 for cells twice as
    /// tall as wide. Pass it to [`CenteredShape::with_cell_aspect`](super::CenteredShape).
    ///
    /// # Errors
    /// Returns [`FontLookupError::NotLoaded`] when `font` was never registered, and
    /// [`FontLookupError::FailedToLoad`] when it was registered but could not load.
    pub fn cell_aspect(&self, font: &GridFont) -> Result<f32, FontLookupError> {
        self.loaded(font).map(LoadedFont::cell_aspect)
    }

    /// The size in pixels of a block of `cells` (columns in x, rows in y) drawn in `font`.
    ///
    /// A size too big for `u32` saturates at `u32::MAX` instead of wrapping around.
    ///
    /// # Errors
    /// Returns [`FontLookupError::NotLoaded`] when `font` was never registered, and
    /// [`FontLookupError::FailedToLoad`] when it was registered but could not load.
    pub fn pixel_size(&self, font: &GridFont, cells: UVec2) -> Result<UVec2, FontLookupError> {
        let cell_size = self.cell_size(font)?;
        Ok(UVec2::new(
            cells.x.saturating_mul(cell_size.x),
            cells.y.saturating_mul(cell_size.y),
        ))
    }

    /// The loaded font whose cell size is closest to `wanted` (x is the width, y the height in
    /// pixels).
    ///
    /// A font with exactly that cell size wins. Otherwise the closest cell shape (width divided
    /// by height) wins, then the closest height, and at the same distance the taller cell. If
    /// fonts are still equally close, the one whose name comes first alphabetically wins, so the
    /// answer never depends on load order. `None` only when no font is loaded.
    pub fn closest_to_cell_size(&self, wanted: UVec2) -> Option<&GridFont> {
        let mut candidates: Vec<(&GridFont, UVec2)> = self
            .fonts
            .iter()
            .map(|(font, loaded)| (font, loaded.cell_size()))
            .collect();
        candidates.sort_by(|(left, _), (right, _)| left.name().cmp(right.name()));
        let sizes: Vec<UVec2> = candidates.iter().map(|(_, size)| *size).collect();
        closest_cell_size(wanted, &sizes).map(|index| candidates[index].0)
    }

    /// The font to write words in over a grid drawn in `drawing_font`: a loaded font with the same
    /// cell height and half the cell width, so two text columns span one drawing column.
    ///
    /// A Saiksistt font wins over other matches, so fonts a scene registers (such as TrueType
    /// ones) never take over the text of other scenes. Other ties go to the lowest name, so the
    /// answer does not depend on load order. When no font matches, `drawing_font` itself is
    /// returned and a warning is logged, so words still show, only wider.
    ///
    /// # Errors
    /// Returns [`FontLookupError`] when `drawing_font` is not loaded.
    pub fn text_font_for(&self, drawing_font: &GridFont) -> Result<GridFont, FontLookupError> {
        let drawing_size = self.cell_size(drawing_font)?;
        let candidates = self.iter().map(|(font, loaded)| (font, loaded.cell_size()));
        Ok(match pick_half_width_font(drawing_size, candidates) {
            Some(font) => font.clone(),
            None => {
                warn!(
                    "no half-width text font for {}; labels use the drawing font and may be cut off",
                    drawing_font.name()
                );
                drawing_font.clone()
            }
        })
    }

    /// The loaded font, or the reason there is none.
    ///
    /// Use this when you need more than the cell size, such as the slot list.
    ///
    /// # Errors
    /// Returns [`FontLookupError::NotLoaded`] when `font` was never registered, and
    /// [`FontLookupError::FailedToLoad`] when it was registered but could not load.
    pub fn loaded(&self, font: &GridFont) -> Result<&LoadedFont, FontLookupError> {
        self.get(font).ok_or_else(|| {
            if self.load_errors.contains_key(font) {
                FontLookupError::FailedToLoad(font.clone())
            } else {
                FontLookupError::NotLoaded(font.clone())
            }
        })
    }

    /// Why `font` failed to load, or `None` if it loaded or was never registered.
    ///
    /// When two registrations share a name, the second is rejected with
    /// [`FontLoadError::DuplicateName`]: that name then has a loaded font (the first) and, unless
    /// the first one also failed, this error. Only the first error of a name is kept.
    pub fn load_error(&self, font: &GridFont) -> Option<&FontLoadError> {
        self.load_errors.get(font)
    }

    /// Every font that failed to load with the reason, in no particular order.
    pub fn load_errors(&self) -> impl Iterator<Item = (&GridFont, &FontLoadError)> {
        self.load_errors.iter()
    }

    /// Adds a font with only a cell size, so tests in other modules (and in the widget crate,
    /// through the hidden `dev` module) can look sizes up without loading real fonts.
    pub(crate) fn insert_for_test(&mut self, font: GridFont, cell_size: UVec2) {
        self.pending.remove(&font);
        self.fonts
            .insert(font, LoadedFont::new(cell_size, vec![None], '?'));
    }

    /// Adds a finished font, so tests can play the end of a load.
    #[cfg(test)]
    pub(crate) fn insert_loaded_for_test(&mut self, font: GridFont, loaded: LoadedFont) {
        self.pending.remove(&font);
        self.fonts.insert(font, loaded);
    }

    /// Marks `font` as still loading, so tests can check what pending fonts do.
    #[cfg(test)]
    pub(crate) fn mark_pending_for_test(&mut self, font: GridFont) {
        self.pending.insert(font);
    }

    /// Records that a pending font failed, which also ends its pending state.
    fn fail_pending(&mut self, font: &GridFont, error: FontLoadError) {
        self.record_failure(font, error);
        self.settle_pending(font);
    }

    /// Logs a load failure and keeps it for [`GlyphFonts::load_error`]. The first failure of a
    /// name wins, except that a real failure replaces a [`FontLoadError::DuplicateName`], which
    /// is recorded when the second registration arrives, before the first one has finished.
    fn record_failure(&mut self, font: &GridFont, error: FontLoadError) {
        error!("failed to load font {}: {error}", font.name());
        match self.load_errors.entry(font.clone()) {
            Entry::Vacant(slot) => {
                slot.insert(error);
            }
            Entry::Occupied(mut slot) => {
                let was_duplicate = matches!(slot.get(), FontLoadError::DuplicateName);
                if was_duplicate && !matches!(error, FontLoadError::DuplicateName) {
                    slot.insert(error);
                }
            }
        }
    }

    /// Every loaded font with its name, in no particular order.
    pub fn iter(&self) -> impl Iterator<Item = (&GridFont, &LoadedFont)> {
        self.fonts.iter()
    }
}

/// Why [`GlyphFonts`] has no loaded font for a name. Use [`GlyphFonts::load_error`] for the reason
/// a [`FailedToLoad`](Self::FailedToLoad) font failed.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FontLookupError {
    /// No font with this name was ever registered.
    NotLoaded(GridFont),
    /// A font with this name was registered but failed to load.
    FailedToLoad(GridFont),
}

impl fmt::Display for FontLookupError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotLoaded(font) => write!(formatter, "font {} is not loaded", font.name()),
            Self::FailedToLoad(font) => write!(formatter, "font {} failed to load", font.name()),
        }
    }
}

impl std::error::Error for FontLookupError {}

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
        source: Box<TextureError>,
    },
    /// The character list is malformed.
    CharacterList {
        /// The file.
        path: PathBuf,
        /// The parse error.
        source: CharacterListError,
    },
    /// The RON layout file is malformed.
    LayoutParse {
        /// The file.
        path: PathBuf,
        /// The parse error, with its position.
        source: Box<ron::error::SpannedError>,
    },
    /// The decoded sheet has no CPU pixel data.
    MissingPixelData,
    /// The decoded sheet is not 8-bit RGBA and could not be converted to it.
    NotRgba8 {
        /// Sheet width in pixels.
        width: u32,
        /// Sheet height in pixels.
        height: u32,
        /// The texture format the PNG decoded to.
        format: TextureFormat,
    },
    /// A path from a layout is absolute or leaves the assets folder.
    UnsafePath {
        /// The rejected path, as written.
        path: PathBuf,
    },
    /// The cells, margin, and spacing do not tile the sheet exactly.
    SheetGrid {
        /// Sheet width in pixels.
        width: u32,
        /// Sheet height in pixels.
        height: u32,
        /// The cell size in pixels that was tried.
        cell_size: UVec2,
        /// The border around the whole sheet in pixels that was tried.
        margin: u32,
        /// The gap between neighboring cells in pixels that was tried.
        spacing: u32,
    },
    /// A character list row does not hold one slot per sheet column.
    CharacterListRowLength {
        /// The character list file.
        path: PathBuf,
        /// The 1-based line number of the first bad row.
        line: usize,
        /// How many slots that row holds.
        slot_count: usize,
        /// How many columns the sheet has.
        columns: u32,
    },
    /// The character list and the sheet hold different numbers of slots.
    SlotCountMismatch {
        /// The character list file.
        path: PathBuf,
        /// Slots in the character list.
        list_slots: usize,
        /// Cells in the sheet.
        sheet_slots: usize,
    },
    /// A code page 437 sheet has fewer than 256 cells.
    TooFewSlots {
        /// Cells in the sheet.
        sheet_slots: usize,
    },
    /// More slots than a `u32` glyph number can address.
    TooManySlots {
        /// Slots in the font.
        slot_count: usize,
    },
    /// The glyphs need more atlas layers than this graphics card allows in one array texture.
    AtlasTooLarge {
        /// The layers the glyphs would need.
        layers_needed: u32,
        /// The card's `max_texture_array_layers`.
        layer_limit: u32,
    },
    /// The memory budget cannot hold even the smallest starting atlas (one row of glyphs).
    AtlasBudgetTooSmall {
        /// The budget from [`GlyphAtlasSettings`], in bytes.
        budget_bytes: u64,
        /// The bytes the smallest starting atlas needs.
        bytes_needed: u64,
    },
    /// One glyph cell has a zero side or does not fit in a single texture layer.
    CellSizeUnusable {
        /// Size of one cell in pixels.
        cell_size: UVec2,
        /// The largest width or height of a texture layer.
        maximum_dimension: u32,
    },
    /// A generated font's cell has a zero side or a side beyond the texture size limit.
    CellSizeOutOfRange {
        /// Requested size of one cell in pixels.
        cell_size: UVec2,
        /// The largest width or height a cell may have.
        maximum_dimension: u32,
    },
    /// The glyph pixels could not be packed into the atlas.
    AtlasPacking {
        /// What went wrong.
        reason: String,
    },
    /// The font name is a built-in name or was registered before.
    DuplicateName,
    /// A TrueType file was read but cannot be used as a font.
    TrueType {
        /// The file.
        path: PathBuf,
        /// What is wrong with it.
        source: TrueTypeError,
    },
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
            Self::LayoutParse { path, source } => {
                write!(formatter, "bad layout file {}: {source}", path.display())
            }
            Self::MissingPixelData => write!(formatter, "decoded sheet has no pixel data"),
            Self::NotRgba8 {
                width,
                height,
                format,
            } => write!(
                formatter,
                "sheet {width}x{height} decoded as {format:?} and cannot be converted; an 8-bit \
                 RGBA PNG is required"
            ),
            Self::UnsafePath { path } => write!(
                formatter,
                "path {} must be relative to the assets folder and must not contain `..`",
                path.display()
            ),
            Self::SheetGrid {
                width,
                height,
                cell_size,
                margin,
                spacing,
            } => write!(
                formatter,
                "sheet {width}x{height} cannot be cut into {}x{} cells with margin {margin} and \
                 spacing {spacing}; the cells must tile the sheet exactly",
                cell_size.x, cell_size.y
            ),
            Self::CharacterListRowLength {
                path,
                line,
                slot_count,
                columns,
            } => write!(
                formatter,
                "{} line {line} has {slot_count} slots instead of {columns}; look for a stray \
                 or invisible character",
                path.display()
            ),
            Self::SlotCountMismatch {
                path,
                list_slots,
                sheet_slots,
            } => write!(
                formatter,
                "{} has {list_slots} slots but the sheet has {sheet_slots} cells",
                path.display()
            ),
            Self::TooFewSlots { sheet_slots } => write!(
                formatter,
                "code page 437 needs {CODE_PAGE_437_SLOT_COUNT} cells but the sheet has \
                 {sheet_slots}"
            ),
            Self::TooManySlots { slot_count } => write!(
                formatter,
                "{slot_count} slots exceed the {MAXIMUM_SLOT_COUNT} a glyph number can address"
            ),
            Self::AtlasTooLarge {
                layers_needed,
                layer_limit,
            } => write!(
                formatter,
                "the glyphs need {layers_needed} atlas layers but this graphics card allows \
                 {layer_limit} texture array layers"
            ),
            Self::AtlasBudgetTooSmall {
                budget_bytes,
                bytes_needed,
            } => write!(
                formatter,
                "the glyph atlas memory budget of {budget_bytes} bytes is too small; even one row \
                 of glyphs needs {bytes_needed} bytes"
            ),
            Self::CellSizeUnusable {
                cell_size,
                maximum_dimension,
            } => write!(
                formatter,
                "glyph cells of {}x{} pixels cannot be stored in textures of at most \
                 {maximum_dimension} pixels per side",
                cell_size.x, cell_size.y
            ),
            Self::CellSizeOutOfRange {
                cell_size,
                maximum_dimension,
            } => write!(
                formatter,
                "cell size {}x{} is out of range; both sides must be between 1 and \
                 {maximum_dimension} pixels",
                cell_size.x, cell_size.y
            ),
            Self::AtlasPacking { reason } => {
                write!(formatter, "cannot pack the glyph atlas: {reason}")
            }
            Self::DuplicateName => write!(
                formatter,
                "the name is a built-in font or was registered before; keeping the first"
            ),
            Self::TrueType { path, source } => {
                write!(formatter, "bad TrueType font {}: {source}", path.display())
            }
        }
    }
}

impl std::error::Error for FontLoadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Read { source, .. } => Some(source),
            Self::Decode { source, .. } => Some(source.as_ref()),
            Self::CharacterList { source, .. } => Some(source),
            Self::LayoutParse { source, .. } => Some(source.as_ref()),
            Self::TrueType { source, .. } => Some(source),
            Self::MissingPixelData
            | Self::NotRgba8 { .. }
            | Self::UnsafePath { .. }
            | Self::SheetGrid { .. }
            | Self::CharacterListRowLength { .. }
            | Self::SlotCountMismatch { .. }
            | Self::TooFewSlots { .. }
            | Self::TooManySlots { .. }
            | Self::AtlasTooLarge { .. }
            | Self::AtlasBudgetTooSmall { .. }
            | Self::CellSizeUnusable { .. }
            | Self::CellSizeOutOfRange { .. }
            | Self::AtlasPacking { .. }
            | Self::DuplicateName => None,
        }
    }
}

impl FontLoadError {
    fn from_atlas_error(error: AtlasError, limits: AtlasLimits) -> Self {
        match error {
            AtlasError::EmptyCell { cell_size } => Self::CellSizeUnusable {
                cell_size,
                maximum_dimension: limits.maximum_dimension,
            },
            AtlasError::CellLargerThanTexture {
                cell_size,
                maximum_dimension,
            } => Self::CellSizeUnusable {
                cell_size,
                maximum_dimension,
            },
            AtlasError::TooManyLayers {
                layers_needed,
                layer_limit,
            } => Self::AtlasTooLarge {
                layers_needed,
                layer_limit,
            },
            AtlasError::BudgetTooSmall {
                maximum_bytes,
                bytes_needed,
            } => Self::AtlasBudgetTooSmall {
                budget_bytes: maximum_bytes,
                bytes_needed,
            },
            overflow @ AtlasError::PackedSizeOverflow => Self::AtlasPacking {
                reason: overflow.to_string(),
            },
        }
    }
}

/// Glyphs on the CPU: one RGBA layer per slot, stacked in slot order.
#[derive(Clone)]
struct GlyphSet {
    cell_size: UVec2,
    fallback_glyph: char,
    slots: Vec<Option<char>>,
    pixels: Vec<u8>,
}

impl GlyphSet {
    fn layer_length(&self) -> usize {
        self.cell_size.x as usize * self.cell_size.y as usize * BYTES_PER_PIXEL
    }

    fn layer(&self, slot: usize) -> &[u8] {
        let length = self.layer_length();
        &self.pixels[slot * length..(slot + 1) * length]
    }

    /// Appends, in the donor's slot order, every character this set lacks, resized to this set's
    /// cell size. Own glyphs are never replaced.
    fn append_missing_from(&mut self, donor: &Self) {
        let mut known: HashSet<char> = self.slots.iter().flatten().copied().collect();
        for (donor_slot, character) in donor.slots.iter().enumerate() {
            let Some(character) = character else {
                continue;
            };
            if !known.insert(*character) {
                continue;
            }
            let layer = resize_nearest(donor.layer(donor_slot), donor.cell_size, self.cell_size);
            self.slots.push(Some(*character));
            self.pixels.extend_from_slice(&layer);
        }
    }
}

/// Where a font's characters come from.
enum CharacterSource<'a> {
    CodePage437,
    List { path: &'a Path, text: &'a str },
}

impl CharacterSource<'_> {
    /// One entry per cell of a sheet with `columns` columns and `slot_count` cells.
    fn slots(&self, columns: u32, slot_count: usize) -> Result<Vec<Option<char>>, FontLoadError> {
        match self {
            Self::CodePage437 => {
                if slot_count < CODE_PAGE_437_SLOT_COUNT {
                    return Err(FontLoadError::TooFewSlots {
                        sheet_slots: slot_count,
                    });
                }
                let mut slots = code_page_437_slots();
                slots.resize(slot_count, None);
                Ok(slots)
            }
            Self::List { path, text } => {
                let slots =
                    parse_character_list(text).map_err(|source| FontLoadError::CharacterList {
                        path: path.to_path_buf(),
                        source,
                    })?;
                if let Some((line, row_slots)) = first_row_with_wrong_length(text, columns as usize)
                {
                    return Err(FontLoadError::CharacterListRowLength {
                        path: path.to_path_buf(),
                        line,
                        slot_count: row_slots,
                        columns,
                    });
                }
                if slots.len() != slot_count {
                    return Err(FontLoadError::SlotCountMismatch {
                        path: path.to_path_buf(),
                        list_slots: slots.len(),
                        sheet_slots: slot_count,
                    });
                }
                Ok(slots)
            }
        }
    }
}

/// The raw bytes of a font file read through the asset server: a TrueType or OpenType font, a
/// RON layout, or a character list. The files are decoded when the font is built.
#[derive(Asset, TypePath, Debug)]
pub(crate) struct FontFile(Vec<u8>);

/// Reads font files as [`FontFile`] bytes, so every font file goes through the asset server.
#[derive(Default, TypePath)]
pub(crate) struct FontFileLoader;

impl AssetLoader for FontFileLoader {
    type Asset = FontFile;
    type Settings = ();
    type Error = io::Error;

    async fn load(
        &self,
        reader: &mut dyn Reader,
        _settings: &Self::Settings,
        _load_context: &mut LoadContext<'_>,
    ) -> Result<FontFile, io::Error> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        Ok(FontFile(bytes))
    }

    fn extensions(&self) -> &[&str] {
        &["ttf", "otf", "ron", "txt"]
    }
}

/// The GPU limits and memory budget every atlas is planned with. Computed once when the fonts
/// first start loading, so fonts added later use the same numbers.
#[derive(Resource, Clone, Copy)]
pub(crate) struct AtlasPlan {
    limits: AtlasLimits,
    budget: AtlasBudget,
}

impl Default for AtlasPlan {
    fn default() -> Self {
        Self {
            limits: atlas_limits(None),
            budget: plan_atlas_budget(&GlyphAtlasSettings::default()),
        }
    }
}

/// One font to load: the same data the registration methods of the app record.
pub(crate) enum FontRequest {
    /// A glyph sheet, from a layout file or a layout built in code.
    Sheet(GlyphSheetSource),
    /// A font whose glyphs a generator draws, with no files.
    Generated {
        cell_size: UVec2,
        generator: Arc<dyn GlyphGenerator>,
    },
    /// A TrueType file, relative to the assets folder.
    TrueType {
        path: PathBuf,
        settings: TrueTypeSettings,
    },
}

/// A font whose files are being read by the asset server.
struct InFlightFont {
    font: GridFont,
    stage: LoadStage,
}

/// The files a sheet font waits for.
struct SheetFiles {
    layout: GlyphSheetLayout,
    image_path: PathBuf,
    image: Handle<Image>,
    list: Option<(PathBuf, Handle<FontFile>)>,
}

/// What an in-flight font is waiting for.
enum LoadStage {
    Layout {
        path: PathBuf,
        file: Handle<FontFile>,
    },
    Sheet(Box<SheetFiles>),
    TrueType {
        path: PathBuf,
        settings: TrueTypeSettings,
        file: Handle<FontFile>,
    },
}

/// The fonts waiting to load and the ones loading. Registrations made before the app runs enter
/// it when `TerminalStartup` runs; later ones can push into it during play.
#[derive(Resource)]
pub(crate) struct FontLoadQueue {
    taken_names: HashSet<GridFont>,
    builtins: Vec<(GridFont, GlyphSet)>,
    waiting: Vec<(GridFont, FontRequest)>,
    in_flight: Vec<InFlightFont>,
}

impl Default for FontLoadQueue {
    fn default() -> Self {
        Self {
            taken_names: EMBEDDED_FONTS
                .iter()
                .map(|embedded| GridFont::named_static(embedded.name))
                .collect(),
            builtins: Vec::new(),
            waiting: Vec::new(),
            in_flight: Vec::new(),
        }
    }
}

impl FontLoadQueue {
    /// Queues `font` to load. A name that is a built-in name or was queued before is recorded as
    /// a [`FontLoadError::DuplicateName`] failure and not queued. Otherwise the font shows as
    /// [`FontStatus::Pending`] until it loads or fails.
    pub(crate) fn push(
        &mut self,
        glyph_fonts: &mut GlyphFonts,
        font: GridFont,
        request: FontRequest,
    ) {
        if !self.taken_names.insert(font.clone()) {
            glyph_fonts.record_failure(&font, FontLoadError::DuplicateName);
            // Registering marked the name pending. A built-in name, or one whose first font is
            // done, has nothing left to wait for.
            if !self.is_queued(&font) {
                glyph_fonts.settle_pending(&font);
            }
            return;
        }
        glyph_fonts.pending.insert(font.clone());
        self.waiting.push((font, request));
    }

    /// Queues `font` during play, for [`GlyphFontRegistry`]. A name that is pending or loaded is
    /// refused. A name that failed is forgotten first, so the registration is a retry.
    fn register(
        &mut self,
        glyph_fonts: &mut GlyphFonts,
        font: GridFont,
        request: FontRequest,
    ) -> Result<(), GlyphFontRegistryError> {
        match glyph_fonts.status(&font) {
            FontStatus::Pending => return Err(GlyphFontRegistryError::Pending(font)),
            FontStatus::Loaded => return Err(GlyphFontRegistryError::AlreadyLoaded(font)),
            FontStatus::Failed => {
                glyph_fonts.clear_failure(&font);
                self.taken_names.remove(&font);
            }
            FontStatus::Unknown => {}
        }
        self.push(glyph_fonts, font, request);
        Ok(())
    }

    /// True while a font with this name waits to start or is loading.
    fn is_queued(&self, font: &GridFont) -> bool {
        self.waiting.iter().any(|(queued, _)| queued == font)
            || self.in_flight.iter().any(|loading| &loading.font == font)
    }

    /// True while some font still has to start or finish loading.
    pub(crate) fn has_work(&self) -> bool {
        !self.waiting.is_empty() || !self.in_flight.is_empty()
    }
}

/// Loads the built-in fonts, which are compiled in, and queues every registered font. Generated
/// fonts have no files, so they are ready at once; fonts with files start loading in the next
/// system and finish in [`finish_font_loads`]. Without a render device (headless runs) the atlas
/// is planned for the WebGL2 minimum limits, which every GPU meets.
#[expect(
    clippy::too_many_arguments,
    reason = "each argument is a distinct resource of the loading system"
)]
pub(crate) fn load_glyph_fonts(
    mut glyph_fonts: ResMut<GlyphFonts>,
    mut font_atlases: ResMut<FontAtlases>,
    mut registrations: ResMut<GlyphSheetRegistrations>,
    mut generated_registrations: ResMut<GeneratedFontRegistrations>,
    mut images: ResMut<Assets<Image>>,
    mut queue: ResMut<FontLoadQueue>,
    mut plan: ResMut<AtlasPlan>,
    render_device: Option<Res<RenderDevice>>,
    settings: Res<GlyphAtlasSettings>,
) {
    *plan = AtlasPlan {
        limits: plan_atlas_limits(render_device.as_deref()),
        budget: plan_atlas_budget(&settings),
    };
    let builtins = build_builtin_sets(&mut glyph_fonts);
    for (font, set) in &builtins {
        register_font_atlas(
            font.clone(),
            set.clone(),
            None,
            plan.limits,
            plan.budget,
            &mut images,
            &mut font_atlases,
            &mut glyph_fonts,
        );
    }
    queue.builtins = builtins;
    for (font, source) in registrations.entries() {
        queue.push(
            &mut glyph_fonts,
            font.clone(),
            FontRequest::Sheet(source.clone()),
        );
    }
    for (font, cell_size, generator) in &generated_registrations.entries {
        let request = FontRequest::Generated {
            cell_size: *cell_size,
            generator: generator.clone(),
        };
        queue.push(&mut glyph_fonts, font.clone(), request);
    }
    for (font, path, settings) in &generated_registrations.true_type_entries {
        let request = FontRequest::TrueType {
            path: path.clone(),
            settings: *settings,
        };
        queue.push(&mut glyph_fonts, font.clone(), request);
    }
    mark_all_fonts_loaded(&mut registrations, &mut generated_registrations);
    settle_generated_fonts(
        &mut queue,
        *plan,
        &mut images,
        &mut font_atlases,
        &mut glyph_fonts,
    );
}

/// Starts the asset server loads of every queued font that has files.
pub(crate) fn start_font_loads(
    mut queue: ResMut<FontLoadQueue>,
    mut glyph_fonts: ResMut<GlyphFonts>,
    asset_server: Res<AssetServer>,
) {
    if queue.waiting.is_empty() {
        return;
    }
    let queue = &mut *queue;
    for (font, request) in std::mem::take(&mut queue.waiting) {
        let started = match request {
            FontRequest::Sheet(source) => start_sheet_load(&source, &asset_server),
            FontRequest::TrueType { path, settings } => {
                start_true_type_load(path, settings, &asset_server)
            }
            generated @ FontRequest::Generated { .. } => {
                queue.waiting.push((font, generated));
                continue;
            }
        };
        match started {
            Ok(stage) => queue.in_flight.push(InFlightFont { font, stage }),
            Err(error) => glyph_fonts.fail_pending(&font, error),
        }
    }
}

/// Builds the fonts whose files have been read, uploads their atlases, and redraws the grids and
/// stacks that were waiting for them.
#[expect(
    clippy::too_many_arguments,
    reason = "each argument is a distinct resource of the loading system"
)]
pub(crate) fn finish_font_loads(
    mut queue: ResMut<FontLoadQueue>,
    mut glyph_fonts: ResMut<GlyphFonts>,
    mut font_atlases: ResMut<FontAtlases>,
    plan: Res<AtlasPlan>,
    mut images: ResMut<Assets<Image>>,
    files: Res<Assets<FontFile>>,
    asset_server: Res<AssetServer>,
    mut commands: Commands,
) {
    let queue = &mut *queue;
    let mut settled = settle_generated_fonts(
        queue,
        *plan,
        &mut images,
        &mut font_atlases,
        &mut glyph_fonts,
    );
    for loading in std::mem::take(&mut queue.in_flight) {
        let environment = LoadEnvironment {
            asset_server: &asset_server,
            files: &files,
            images: &images,
            builtins: &queue.builtins,
            limits: plan.limits,
        };
        match advance_load(loading.stage, &environment) {
            Advance::Waiting(stage) => queue.in_flight.push(InFlightFont {
                font: loading.font,
                stage,
            }),
            Advance::Finished(built) => {
                settle_font(
                    loading.font.clone(),
                    built,
                    *plan,
                    &mut images,
                    &mut font_atlases,
                    &mut glyph_fonts,
                );
                settled.push(loading.font);
            }
        }
    }
    if !settled.is_empty() {
        commands.queue(move |world: &mut World| redraw_after_font_loads(world, &settled));
    }
}

/// Marks a font as pending the moment it is registered, so [`GlyphFonts::status`] and
/// [`GlyphFonts::all_settled`] are right before `TerminalStartup` has run.
pub(crate) fn mark_font_registered(world: &mut World, font: &GridFont) {
    world
        .get_resource_or_insert_with(GlyphFonts::default)
        .pending
        .insert(font.clone());
}

/// Run condition that is true once every registered font has loaded or failed, for
/// `.run_if(fonts_settled)`. A failed font counts as settled; check [`GlyphFonts::status`] for
/// success.
///
/// ```ignore
/// app.add_systems(Update, spawn_title.run_if(fonts_settled).run_if(run_once));
/// ```
pub fn fonts_settled(fonts: Res<GlyphFonts>) -> bool {
    fonts.all_settled()
}

/// Run condition: some font has not finished loading.
pub(crate) fn fonts_are_loading(queue: Res<FontLoadQueue>) -> bool {
    queue.has_work()
}

/// Run condition: a font settled and its [`FontSettled`] message is not written yet.
pub(crate) fn fonts_await_announcement(fonts: Res<GlyphFonts>) -> bool {
    !fonts.unannounced.is_empty()
}

/// Sent once for each font registration when it stops loading, with the status it ended in.
///
/// It fires for fonts registered with the [`App`] methods and with [`GlyphFontRegistry`] alike:
/// when a generated font is built, when a font with files loads or fails, and when its start
/// fails (for example an unsafe path). A registration whose name is already taken (a built-in
/// name, or a font registered twice) is refused at load: it is announced when it no longer waits
/// for another font of that name, with that name's status, so a refused duplicate of a loaded
/// font reports [`FontStatus::Loaded`]. A [`GlyphFontRegistry`] call that returns an error
/// registers nothing and sends nothing.
///
/// The message is written during `Update`, and Bevy keeps a message for two frames. A reader in
/// `Update` that runs every frame sees it; a system gated by a state or a run condition, or one in
/// `FixedUpdate`, can miss it. Such systems should poll [`GlyphFonts::status`] instead.
///
/// ```no_run
/// use asciibevy::prelude::*;
/// use bevy::prelude::*;
///
/// fn show_portrait(mut settled: MessageReader<FontSettled>) {
///     for message in settled.read() {
///         if message.font == GridFont::named_static("mira") && message.status == FontStatus::Loaded
///         {
///             // spawn the portrait
///         }
///     }
/// }
/// # fn main() {}
/// ```
#[derive(Message, Clone, Debug, PartialEq, Eq)]
pub struct FontSettled {
    /// The font that stopped loading.
    pub font: GridFont,
    /// [`FontStatus::Loaded`] or [`FontStatus::Failed`]. [`GlyphFonts::load_error`] gives the
    /// reason for a failure.
    pub status: FontStatus,
}

/// Writes a [`FontSettled`] message for every font that settled since the last run.
pub(crate) fn announce_settled_fonts(
    mut glyph_fonts: ResMut<GlyphFonts>,
    mut writer: MessageWriter<FontSettled>,
) {
    for font in std::mem::take(&mut glyph_fonts.unannounced) {
        let status = glyph_fonts.status(&font);
        writer.write(FontSettled { font, status });
    }
}

/// Why [`GlyphFontRegistry`] refused a font.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum GlyphFontRegistryError {
    /// A font with this name is registered and still loading.
    Pending(GridFont),
    /// A font with this name is loaded, or is built in.
    AlreadyLoaded(GridFont),
}

impl fmt::Display for GlyphFontRegistryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Pending(font) => write!(formatter, "font {} is still loading", font.name()),
            Self::AlreadyLoaded(font) => {
                write!(formatter, "font {} is already loaded", font.name())
            }
        }
    }
}

impl std::error::Error for GlyphFontRegistryError {}

/// A system parameter that registers fonts while the game runs, for example a portrait sheet
/// when a scene starts. It queues the font like the [`App`] methods do, so the font is
/// [`FontStatus::Pending`] at once and loads in the background; watch [`GlyphFonts::status`],
/// the [`fonts_settled`] run condition, or the [`FontSettled`] message.
///
/// A name that is pending or loaded (built-in names included) is refused with a
/// [`GlyphFontRegistryError`]. A name registered with the [`App`] methods counts as taken from the
/// moment of that call, so it is pending here too. A name whose font failed may be registered
/// again, which retries it.
///
/// Registering in `Startup` is safe: `TerminalStartup` runs before it, so the queue is ready.
///
/// ```no_run
/// use asciibevy::{GlyphSheetSource, prelude::*};
/// use bevy::prelude::*;
///
/// fn load_portrait(mut fonts: GlyphFontRegistry) -> Result {
///     fonts.register_glyph_sheet(
///         GridFont::named("mira"),
///         GlyphSheetSource::LayoutFile("art/mira.ron".into()),
///     )?;
///     Ok(())
/// }
/// # fn main() {}
/// ```
#[derive(SystemParam)]
pub struct GlyphFontRegistry<'w> {
    glyph_fonts: ResMut<'w, GlyphFonts>,
    queue: ResMut<'w, FontLoadQueue>,
}

impl GlyphFontRegistry<'_> {
    /// Registers a glyph sheet under `font`.
    ///
    /// # Errors
    /// Returns [`GlyphFontRegistryError`] when `font` is pending or loaded.
    pub fn register_glyph_sheet(
        &mut self,
        font: GridFont,
        source: GlyphSheetSource,
    ) -> Result<(), GlyphFontRegistryError> {
        self.queue
            .register(&mut self.glyph_fonts, font, FontRequest::Sheet(source))
    }

    /// Registers a font whose glyphs `generator` draws. It is ready within the same frame.
    ///
    /// # Errors
    /// Returns [`GlyphFontRegistryError`] when `font` is pending or loaded.
    pub fn register_generated_font(
        &mut self,
        font: GridFont,
        cell_size: UVec2,
        generator: impl GlyphGenerator,
    ) -> Result<(), GlyphFontRegistryError> {
        let request = FontRequest::Generated {
            cell_size,
            generator: Arc::new(generator),
        };
        self.queue.register(&mut self.glyph_fonts, font, request)
    }

    /// Registers a TrueType file, relative to the assets folder.
    ///
    /// # Errors
    /// Returns [`GlyphFontRegistryError`] when `font` is pending or loaded.
    pub fn register_true_type_font(
        &mut self,
        font: GridFont,
        path: impl Into<String>,
        settings: TrueTypeSettings,
    ) -> Result<(), GlyphFontRegistryError> {
        let request = FontRequest::TrueType {
            path: PathBuf::from(path.into()),
            settings,
        };
        self.queue.register(&mut self.glyph_fonts, font, request)
    }

    /// Where `font` is in its loading, like [`GlyphFonts::status`].
    pub fn status(&self, font: &GridFont) -> FontStatus {
        self.glyph_fonts.status(font)
    }

    /// Why `font` failed to load, like [`GlyphFonts::load_error`].
    pub fn load_error(&self, font: &GridFont) -> Option<&FontLoadError> {
        self.glyph_fonts.load_error(font)
    }
}

/// Finishes the queued generated fonts, which need no files. Returns the names that settled.
fn settle_generated_fonts(
    queue: &mut FontLoadQueue,
    plan: AtlasPlan,
    images: &mut Assets<Image>,
    font_atlases: &mut FontAtlases,
    glyph_fonts: &mut GlyphFonts,
) -> Vec<GridFont> {
    let mut settled = Vec::new();
    for (font, request) in std::mem::take(&mut queue.waiting) {
        match request {
            FontRequest::Generated {
                cell_size,
                generator,
            } => {
                let built =
                    build_generated_font(cell_size, generator, plan.limits, &queue.builtins);
                settle_font(font.clone(), built, plan, images, font_atlases, glyph_fonts);
                settled.push(font);
            }
            other => queue.waiting.push((font, other)),
        }
    }
    settled
}

/// Registers a built font, or records why it failed, and takes it off the pending list.
fn settle_font(
    font: GridFont,
    built: Result<BuiltFont, FontLoadError>,
    plan: AtlasPlan,
    images: &mut Assets<Image>,
    font_atlases: &mut FontAtlases,
    glyph_fonts: &mut GlyphFonts,
) {
    match built {
        Ok((set, generator)) => register_font_atlas(
            font.clone(),
            set,
            generator,
            plan.limits,
            plan.budget,
            images,
            font_atlases,
            glyph_fonts,
        ),
        Err(error) => glyph_fonts.record_failure(&font, error),
    }
    glyph_fonts.settle_pending(&font);
}

/// A built glyph set with the generator that draws on top of it, if any.
type BuiltFont = (GlyphSet, Option<SharedGenerator>);

/// The shared inputs for checking whether a font's files are ready.
struct LoadEnvironment<'a> {
    asset_server: &'a AssetServer,
    files: &'a Assets<FontFile>,
    images: &'a Assets<Image>,
    builtins: &'a [(GridFont, GlyphSet)],
    limits: AtlasLimits,
}

enum Advance {
    Waiting(LoadStage),
    Finished(Result<BuiltFont, FontLoadError>),
}

/// How far the asset server is with one file.
enum FileProgress {
    Waiting,
    Ready,
    Failed(String),
}

fn file_progress<A: Asset>(asset_server: &AssetServer, handle: &Handle<A>) -> FileProgress {
    match asset_server.load_state(handle.id()) {
        LoadState::Loaded => FileProgress::Ready,
        LoadState::Failed(error) => FileProgress::Failed(error.to_string()),
        LoadState::NotLoaded | LoadState::Loading => FileProgress::Waiting,
    }
}

fn read_error(relative: &Path, message: &str) -> FontLoadError {
    FontLoadError::Read {
        path: Path::new(ASSETS_FOLDER).join(relative),
        source: io::Error::other(message.to_owned()),
    }
}

/// Checks a font file's path and starts loading it.
fn load_font_file(
    relative: &Path,
    asset_server: &AssetServer,
) -> Result<Handle<FontFile>, FontLoadError> {
    join_asset_path(Path::new(ASSETS_FOLDER), relative)?;
    Ok(asset_server.load(relative.to_path_buf()))
}

fn start_sheet_load(
    source: &GlyphSheetSource,
    asset_server: &AssetServer,
) -> Result<LoadStage, FontLoadError> {
    match source {
        GlyphSheetSource::LayoutFile(relative) => Ok(LoadStage::Layout {
            path: relative.clone(),
            file: load_font_file(relative, asset_server)?,
        }),
        GlyphSheetSource::Layout(layout) => Ok(LoadStage::Sheet(Box::new(start_sheet_files(
            layout.clone(),
            asset_server,
        )?))),
    }
}

/// Starts loading the sheet image, and the character list when the layout names one. The image
/// keeps its pixels in main memory only, because the glyphs are cut out of it on the CPU.
fn start_sheet_files(
    layout: GlyphSheetLayout,
    asset_server: &AssetServer,
) -> Result<SheetFiles, FontLoadError> {
    join_asset_path(Path::new(ASSETS_FOLDER), &layout.image)?;
    let image = asset_server
        .load_builder()
        .with_settings(|settings: &mut ImageLoaderSettings| {
            settings.asset_usage = RenderAssetUsages::MAIN_WORLD;
        })
        .load(layout.image.clone());
    let list = match &layout.character_order {
        CharacterOrder::CodePage437 => None,
        CharacterOrder::CharacterListFile(relative) => {
            Some((relative.clone(), load_font_file(relative, asset_server)?))
        }
    };
    Ok(SheetFiles {
        image_path: layout.image.clone(),
        layout,
        image,
        list,
    })
}

fn start_true_type_load(
    path: PathBuf,
    settings: TrueTypeSettings,
    asset_server: &AssetServer,
) -> Result<LoadStage, FontLoadError> {
    let file = load_font_file(&path, asset_server)?;
    Ok(LoadStage::TrueType {
        path,
        settings,
        file,
    })
}

/// Moves one font along: still waiting, or finished with a built glyph set or an error.
fn advance_load(stage: LoadStage, environment: &LoadEnvironment<'_>) -> Advance {
    match stage {
        LoadStage::Layout { path, file } => match file_progress(environment.asset_server, &file) {
            FileProgress::Waiting => Advance::Waiting(LoadStage::Layout { path, file }),
            FileProgress::Failed(message) => Advance::Finished(Err(read_error(&path, &message))),
            FileProgress::Ready => {
                let started = parse_layout(environment.files.get(&file), &path)
                    .and_then(|layout| start_sheet_files(layout, environment.asset_server));
                match started {
                    Ok(files) => Advance::Waiting(LoadStage::Sheet(Box::new(files))),
                    Err(error) => Advance::Finished(Err(error)),
                }
            }
        },
        LoadStage::Sheet(files) => advance_sheet(files, environment),
        LoadStage::TrueType {
            path,
            settings,
            file,
        } => match file_progress(environment.asset_server, &file) {
            FileProgress::Waiting => Advance::Waiting(LoadStage::TrueType {
                path,
                settings,
                file,
            }),
            FileProgress::Failed(message) => Advance::Finished(Err(read_error(&path, &message))),
            FileProgress::Ready => Advance::Finished(build_true_type_font(
                &path,
                settings,
                environment.files.get(&file),
                environment.limits,
                environment.builtins,
            )),
        },
    }
}

fn advance_sheet(files: Box<SheetFiles>, environment: &LoadEnvironment<'_>) -> Advance {
    let image_progress = file_progress(environment.asset_server, &files.image);
    let list_progress = files
        .list
        .as_ref()
        .map(|(_, handle)| file_progress(environment.asset_server, handle));
    if let FileProgress::Failed(message) = &image_progress {
        return Advance::Finished(Err(read_error(&files.image_path, message)));
    }
    if let (Some((path, _)), Some(FileProgress::Failed(message))) = (&files.list, &list_progress) {
        return Advance::Finished(Err(read_error(path, message)));
    }
    let list_waiting = matches!(list_progress, Some(FileProgress::Waiting));
    if matches!(image_progress, FileProgress::Waiting) || list_waiting {
        return Advance::Waiting(LoadStage::Sheet(files));
    }
    Advance::Finished(build_sheet_font(&files, environment))
}

/// Cuts the loaded sheet into glyphs and adds the generated and donor glyphs.
fn build_sheet_font(
    files: &SheetFiles,
    environment: &LoadEnvironment<'_>,
) -> Result<BuiltFont, FontLoadError> {
    let sheet = environment
        .images
        .get(&files.image)
        .ok_or(FontLoadError::MissingPixelData)?;
    let list_text = match &files.list {
        Some((path, handle)) => {
            let bytes = environment
                .files
                .get(handle)
                .ok_or_else(|| read_error(path, "the file is no longer loaded"))?;
            let text = std::str::from_utf8(&bytes.0)
                .map_err(|error| read_error(path, &error.to_string()))?;
            Some((path.as_path(), text))
        }
        None => None,
    };
    let mut set = build_custom_set(&files.layout, sheet, list_text)?;
    append_dot_glyphs(&mut set, files.layout.dot_shape);
    append_donor_glyphs(&mut set, environment.builtins);
    Ok((set, None))
}

/// Reads the GPU limits (or the WebGL2 minimums without a device) and applies the dev override.
fn plan_atlas_limits(render_device: Option<&RenderDevice>) -> AtlasLimits {
    let limits = atlas_limits(render_device);
    if render_device.is_some() {
        info!(
            "GPU max_texture_dimension_2d: {}, max_texture_array_layers: {}",
            limits.maximum_dimension, limits.maximum_layers
        );
    }
    #[cfg(feature = "dev_tools")]
    let limits = with_dimension_override(limits);
    limits
}

/// Builds the per-font memory budget, with the dev glyph count override when enabled.
fn plan_atlas_budget(settings: &GlyphAtlasSettings) -> AtlasBudget {
    #[cfg(feature = "dev_tools")]
    let maximum_glyphs = glyph_limit_override();
    #[cfg(not(feature = "dev_tools"))]
    let maximum_glyphs: Option<u32> = None;
    AtlasBudget {
        maximum_bytes: settings.memory_budget_bytes_per_font,
        maximum_glyphs,
    }
}

/// Builds a generated font's glyph set, which has no files.
fn build_generated_font(
    cell_size: UVec2,
    generator: Arc<dyn GlyphGenerator>,
    limits: AtlasLimits,
    builtins: &[(GridFont, GlyphSet)],
) -> Result<BuiltFont, FontLoadError> {
    check_generated_cell_size(cell_size, limits)?;
    let set = build_generated_set(cell_size, builtins);
    Ok((set, Some(SharedGenerator::new(generator))))
}

/// Redraws what was waiting for the fonts in `fonts`: stack resizes first, because they change
/// grid sizes, then every grid that uses one of the fonts.
fn redraw_after_font_loads(world: &mut World, fonts: &[GridFont]) -> Result {
    super::stack::resume_stack_resizes(world);
    super::layers::rebuild_grids_with_fonts(world, fonts)
}

/// Builds one font's atlas and stores it; a failure is logged and the font stays absent.
#[expect(
    clippy::too_many_arguments,
    reason = "each argument is a distinct resource of the loading system"
)]
fn register_font_atlas(
    font: GridFont,
    set: GlyphSet,
    generator: Option<SharedGenerator>,
    limits: AtlasLimits,
    budget: AtlasBudget,
    images: &mut Assets<Image>,
    font_atlases: &mut FontAtlases,
    glyph_fonts: &mut GlyphFonts,
) {
    match finish_font_with(font.name(), set, generator, limits, budget, images) {
        Ok((loaded, font_atlas)) => {
            let layout = font_atlas.layout();
            let layer_size = layout.layer_size();
            info!(
                "font {}: {} slots, starting atlas {}x{} pixels in {} glyph layers, {} bytes, {} \
                 glyphs",
                font.name(),
                loaded.slots().len(),
                layer_size.x,
                layer_size.y,
                layout.layer_count(),
                layout.byte_size(),
                font_atlas.glyph_count()
            );
            if !loaded.has_fallback_glyph() {
                warn!(
                    "font {} has no slot for its fallback glyph {:?}; missing characters \
                     draw slot 0",
                    font.name(),
                    loaded.fallback_glyph()
                );
            }
            font_atlases.insert(font.clone(), font_atlas);
            glyph_fonts.fonts.insert(font, loaded);
        }
        Err(error) => glyph_fonts.record_failure(&font, error),
    }
}

/// Marks both registration lists as read, so a late registration is reported in either one.
fn mark_all_fonts_loaded(
    registrations: &mut GlyphSheetRegistrations,
    generated_registrations: &mut GeneratedFontRegistrations,
) {
    registrations.mark_fonts_loaded();
    generated_registrations.mark_fonts_loaded();
}

/// Builds the glyph set and generator of a TrueType font from its loaded bytes, which flow
/// through the same path as a generated font.
fn build_true_type_font(
    relative: &Path,
    settings: TrueTypeSettings,
    file: Option<&FontFile>,
    limits: AtlasLimits,
    builtins: &[(GridFont, GlyphSet)],
) -> Result<BuiltFont, FontLoadError> {
    let path = Path::new(ASSETS_FOLDER).join(relative);
    let bytes = file
        .ok_or_else(|| read_error(relative, "the file is no longer loaded"))?
        .0
        .clone();
    let generator = TrueTypeGlyphGenerator::from_bytes(bytes, settings)
        .map_err(|source| FontLoadError::TrueType { path, source })?;
    let cell_size = generator.cell_size();
    check_generated_cell_size(cell_size, limits)?;
    let set = build_generated_set(cell_size, builtins);
    Ok((set, Some(SharedGenerator::new(Arc::new(generator)))))
}

/// Rejects a size before any glyph is resized to it, so a huge size cannot allocate.
fn check_generated_cell_size(cell_size: UVec2, limits: AtlasLimits) -> Result<(), FontLoadError> {
    let maximum_dimension = limits.maximum_dimension;
    let in_range = |side: u32| (1..=maximum_dimension).contains(&side);
    if in_range(cell_size.x) && in_range(cell_size.y) {
        Ok(())
    } else {
        Err(FontLoadError::CellSizeOutOfRange {
            cell_size,
            maximum_dimension,
        })
    }
}

fn build_builtin_sets(glyph_fonts: &mut GlyphFonts) -> Vec<(GridFont, GlyphSet)> {
    let mut sets = Vec::new();
    for embedded in &EMBEDDED_FONTS {
        let font = GridFont::named_static(embedded.name);
        match build_embedded_set(embedded) {
            Ok(set) => sets.push((font, set)),
            Err(error) => glyph_fonts.record_failure(&font, error),
        }
    }
    sets
}

fn build_embedded_set(embedded: &EmbeddedFont) -> Result<GlyphSet, FontLoadError> {
    let path = Path::new(embedded.name);
    let sheet = decode_sheet(embedded.sheet, path)?;
    let geometry = SheetGeometry {
        cell_size: embedded.cell_size,
        margin: 0,
        spacing: 0,
    };
    let characters = CharacterSource::List {
        path,
        text: embedded.list,
    };
    let mut set = build_glyph_set(
        &sheet,
        geometry,
        &characters,
        FALLBACK_GLYPH,
        SheetColors::default(),
    )?;
    append_dot_glyphs(&mut set, DotShape::default());
    Ok(set)
}

/// The glyph set of a generated font: no sheet glyphs of its own, only the closest Saiksistt
/// font's glyphs, resized to `cell_size`.
fn build_generated_set(cell_size: UVec2, builtins: &[(GridFont, GlyphSet)]) -> GlyphSet {
    let mut set = GlyphSet {
        cell_size,
        fallback_glyph: FALLBACK_GLYPH,
        slots: Vec::new(),
        pixels: Vec::new(),
    };
    append_dot_glyphs(&mut set, DotShape::default());
    append_donor_glyphs(&mut set, builtins);
    set
}

/// Draws the Braille, square-font dot, quadrant, and octant glyphs this set lacks at its own cell
/// size. Own glyphs are never replaced. Runs before the donor glyphs are added, so these are drawn
/// natively instead of resized.
fn append_dot_glyphs(set: &mut GlyphSet, dot_shape: DotShape) {
    let mut known: HashSet<char> = set.slots.iter().flatten().copied().collect();
    for glyph in dot_glyphs::generated_glyphs() {
        if known.insert(glyph.character) {
            set.slots.push(Some(glyph.character));
            set.pixels
                .extend_from_slice(&glyph.render(set.cell_size, dot_shape));
        }
    }
}

fn append_donor_glyphs(set: &mut GlyphSet, builtins: &[(GridFont, GlyphSet)]) {
    let donor_sizes: Vec<UVec2> = builtins.iter().map(|(_, donor)| donor.cell_size).collect();
    // No donor only happens when every built-in failed, which was already logged.
    if let Some(index) = closest_cell_size(set.cell_size, &donor_sizes) {
        set.append_missing_from(&builtins[index].1);
    }
}

/// Joins a layout's relative path onto the assets folder. Rejects absolute paths, drive or root
/// components, and `..`, so a layout cannot read files outside the assets folder.
fn join_asset_path(assets_folder: &Path, relative: &Path) -> Result<PathBuf, FontLoadError> {
    let stays_inside = !relative.is_absolute()
        && relative
            .components()
            .all(|component| matches!(component, Component::Normal(_) | Component::CurDir));
    if stays_inside {
        Ok(assets_folder.join(relative))
    } else {
        Err(FontLoadError::UnsafePath {
            path: relative.to_path_buf(),
        })
    }
}

/// Parses the bytes of a RON layout file. `relative` names the file in errors.
fn parse_layout(
    file: Option<&FontFile>,
    relative: &Path,
) -> Result<GlyphSheetLayout, FontLoadError> {
    let file = file.ok_or_else(|| read_error(relative, "the file is no longer loaded"))?;
    parse_layout_bytes(&file.0, &Path::new(ASSETS_FOLDER).join(relative))
}

fn parse_layout_bytes(bytes: &[u8], path: &Path) -> Result<GlyphSheetLayout, FontLoadError> {
    let text = std::str::from_utf8(bytes).map_err(|error| FontLoadError::Read {
        path: path.to_path_buf(),
        source: io::Error::new(io::ErrorKind::InvalidData, error),
    })?;
    ron::from_str(text).map_err(|source| FontLoadError::LayoutParse {
        path: path.to_path_buf(),
        source: Box::new(source),
    })
}

/// Cuts a loaded sheet into the glyphs the layout describes. `list` is the character list file's
/// path and text, which is present exactly when the layout names one.
fn build_custom_set(
    layout: &GlyphSheetLayout,
    sheet: &Image,
    list: Option<(&Path, &str)>,
) -> Result<GlyphSet, FontLoadError> {
    let characters = match list {
        Some((path, text)) => CharacterSource::List { path, text },
        None => CharacterSource::CodePage437,
    };
    build_glyph_set(
        sheet,
        layout.geometry(),
        &characters,
        layout.fallback_glyph,
        layout.colors(),
    )
}

fn decode_sheet(bytes: &[u8], path: &Path) -> Result<Image, FontLoadError> {
    Image::from_buffer(
        bytes,
        ImageType::Extension("png"),
        CompressedImageFormats::NONE,
        true,
        ImageSampler::nearest(),
        RenderAssetUsages::default(),
    )
    .map_err(|source| FontLoadError::Decode {
        path: path.to_path_buf(),
        source: Box::new(source),
    })
}

/// The sheet itself if it is 8-bit RGBA, else a converted copy (grayscale and 16-bit PNGs
/// decode to other formats). Fails when Bevy cannot convert it.
fn as_rgba8(sheet: &Image) -> Result<Cow<'_, Image>, FontLoadError> {
    let format = sheet.texture_descriptor.format;
    let is_rgba8 = matches!(
        format,
        TextureFormat::Rgba8UnormSrgb | TextureFormat::Rgba8Unorm
    );
    if is_rgba8 {
        return Ok(Cow::Borrowed(sheet));
    }
    let not_rgba8 = || FontLoadError::NotRgba8 {
        width: sheet.width(),
        height: sheet.height(),
        format,
    };
    let converted = sheet
        .convert(TextureFormat::Rgba8UnormSrgb)
        .ok_or_else(not_rgba8)?;
    let data_length = converted.data.as_deref().map(<[u8]>::len);
    let expected = sheet.width() as usize * sheet.height() as usize * BYTES_PER_PIXEL;
    if data_length == Some(expected) {
        Ok(Cow::Owned(converted))
    } else {
        Err(not_rgba8())
    }
}

/// Cuts a decoded sheet into glyph layers and pairs them with their characters.
fn build_glyph_set(
    sheet: &Image,
    geometry: SheetGeometry,
    characters: &CharacterSource<'_>,
    fallback_glyph: char,
    colors: SheetColors,
) -> Result<GlyphSet, FontLoadError> {
    let sheet = as_rgba8(sheet)?;
    let source_data = sheet
        .data
        .as_deref()
        .ok_or(FontLoadError::MissingPixelData)?;
    // The raw decoded bytes are compared, before any sRGB-to-linear step.
    let converted;
    let data = if colors.is_identity() {
        source_data
    } else {
        let mut copy = source_data.to_vec();
        colors.apply(&mut copy);
        converted = copy;
        &converted
    };
    let (width, height) = (sheet.width(), sheet.height());
    let grid = geometry
        .grid(UVec2::new(width, height))
        .ok_or(FontLoadError::SheetGrid {
            width,
            height,
            cell_size: geometry.cell_size,
            margin: geometry.margin,
            spacing: geometry.spacing,
        })?;
    let slot_count = grid.slot_count();
    if slot_count > MAXIMUM_SLOT_COUNT {
        return Err(FontLoadError::TooManySlots { slot_count });
    }
    Ok(GlyphSet {
        cell_size: geometry.cell_size,
        fallback_glyph,
        slots: characters.slots(grid.columns, slot_count)?,
        pixels: restack_sheet(data, width, geometry, grid),
    })
}

/// Checks the slot ceiling and builds the font's character map and its atlas, which starts with
/// only the fallback glyph. The atlas texture is added to `images`.
#[cfg(test)]
fn finish_font(
    font_name: &str,
    set: GlyphSet,
    limits: AtlasLimits,
    budget: AtlasBudget,
    images: &mut Assets<Image>,
) -> Result<(LoadedFont, FontAtlas), FontLoadError> {
    finish_font_with(font_name, set, None, limits, budget, images)
}

/// [`finish_font`] for a font that may have a generator drawing glyphs on demand.
fn finish_font_with(
    font_name: &str,
    set: GlyphSet,
    generator: Option<SharedGenerator>,
    limits: AtlasLimits,
    budget: AtlasBudget,
    images: &mut Assets<Image>,
) -> Result<(LoadedFont, FontAtlas), FontLoadError> {
    let slot_count = set.slots.len();
    if slot_count > MAXIMUM_SLOT_COUNT {
        return Err(FontLoadError::TooManySlots { slot_count });
    }
    let growing_atlas = GrowingAtlas::new(set.cell_size, limits, budget)
        .map_err(|error| FontLoadError::from_atlas_error(error, limits))?;
    let loaded = LoadedFont::new(set.cell_size, set.slots, set.fallback_glyph);
    // A font without its fallback glyph draws slot 0 for missing characters, so that is the glyph
    // every atlas starts with.
    let fallback_slot = loaded.slot_for(loaded.fallback_glyph());
    let fallback = (loaded.fallback_glyph(), fallback_slot);
    let font_atlas = FontAtlas::new(
        font_name,
        set.pixels,
        fallback,
        generator,
        growing_atlas,
        images,
    )
    .map_err(|error| FontLoadError::AtlasPacking {
        reason: error.to_string(),
    })?;
    Ok((loaded, font_atlas))
}

/// A font and its atlas built from `slots`, each slot's glyph filled with its slot number plus
/// one, so tests can tell which glyph sits where.
#[cfg(test)]
pub(crate) fn test_font_with_atlas(
    cell_size: UVec2,
    slots: &[Option<char>],
    fallback_glyph: char,
    limits: AtlasLimits,
    maximum_glyphs: Option<u32>,
) -> (LoadedFont, FontAtlas) {
    let set = glyph_set_with_fallback(cell_size, slots, fallback_glyph, 1);
    finish_test_font(set, None, limits, maximum_glyphs)
}

/// [`test_font_with_atlas`] for a generated font whose `generator` draws on top of the slots.
#[cfg(test)]
pub(crate) fn test_generated_font_with_atlas(
    cell_size: UVec2,
    slots: &[Option<char>],
    generator: std::sync::Arc<dyn super::glyph_generator::GlyphGenerator>,
    limits: AtlasLimits,
    maximum_glyphs: Option<u32>,
) -> (LoadedFont, FontAtlas) {
    let set = glyph_set_with_fallback(cell_size, slots, FALLBACK_GLYPH, 1);
    let generator = SharedGenerator::new(generator);
    finish_test_font(set, Some(generator), limits, maximum_glyphs)
}

#[cfg(test)]
fn finish_test_font(
    set: GlyphSet,
    generator: Option<SharedGenerator>,
    limits: AtlasLimits,
    maximum_glyphs: Option<u32>,
) -> (LoadedFont, FontAtlas) {
    let budget = AtlasBudget {
        maximum_bytes: u64::MAX,
        maximum_glyphs,
    };
    let mut images = Assets::<Image>::default();
    finish_font_with("test-font", set, generator, limits, budget, &mut images).unwrap()
}

/// [`test_font_with_atlas`] with room for a few hundred glyphs of 8 by 16 pixels.
#[cfg(test)]
pub(crate) fn roomy_test_font_with_atlas(
    slots: &[Option<char>],
    fallback_glyph: char,
) -> (LoadedFont, FontAtlas) {
    let limits = AtlasLimits {
        maximum_dimension: 256,
        maximum_layers: 4,
    };
    test_font_with_atlas(UVec2::new(8, 16), slots, fallback_glyph, limits, None)
}

#[cfg(test)]
fn glyph_set_with_fallback(
    cell_size: UVec2,
    characters: &[Option<char>],
    fallback_glyph: char,
    first_value: u8,
) -> GlyphSet {
    let length = cell_size.x as usize * cell_size.y as usize * BYTES_PER_PIXEL;
    let mut pixels = Vec::new();
    for slot in 0..characters.len() {
        let value = first_value + u8::try_from(slot).unwrap();
        pixels.extend(std::iter::repeat_n(value, length));
    }
    GlyphSet {
        cell_size,
        fallback_glyph,
        slots: characters.to_vec(),
        pixels,
    }
}

/// The limits of the render device, or the smallest limits any supported GPU has (WebGL2) when
/// there is no device, which is the case in tests and headless runs.
fn atlas_limits(render_device: Option<&RenderDevice>) -> AtlasLimits {
    match render_device {
        Some(device) => {
            let limits = device.limits();
            AtlasLimits {
                maximum_dimension: limits.max_texture_dimension_2d,
                maximum_layers: limits.max_texture_array_layers,
            }
        }
        None => AtlasLimits {
            maximum_dimension: WEBGL2_MAXIMUM_TEXTURE_DIMENSION,
            maximum_layers: WEBGL2_MAXIMUM_TEXTURE_LAYERS,
        },
    }
}

/// Dev builds only. Setting this to a pixel count makes font loading treat the GPU's largest
/// texture as that size, so tests can force every font to span several atlas layers.
#[cfg(feature = "dev_tools")]
const ATLAS_DIMENSION_OVERRIDE_VARIABLE: &str = "ASCIIBEVY_ATLAS_MAXIMUM_DIMENSION";

#[cfg(feature = "dev_tools")]
fn with_dimension_override(limits: AtlasLimits) -> AtlasLimits {
    let Ok(text) = std::env::var(ATLAS_DIMENSION_OVERRIDE_VARIABLE) else {
        return limits;
    };
    let Some(dimension) = parse_positive_whole_number(&text) else {
        warn!("{ATLAS_DIMENSION_OVERRIDE_VARIABLE}={text} is not a positive whole number; ignored");
        return limits;
    };
    let maximum_dimension = dimension.min(limits.maximum_dimension);
    info!(
        "{ATLAS_DIMENSION_OVERRIDE_VARIABLE}: atlas layers limited to {maximum_dimension} pixels"
    );
    AtlasLimits {
        maximum_dimension,
        ..limits
    }
}

/// Dev builds only. Setting this to a number caps how many glyphs each font's atlas may hold,
/// fallback glyph included, so tests can fill an atlas and reach the full-atlas fallback.
#[cfg(feature = "dev_tools")]
const ATLAS_GLYPH_LIMIT_OVERRIDE_VARIABLE: &str = "ASCIIBEVY_ATLAS_BUDGET_GLYPHS";

#[cfg(feature = "dev_tools")]
fn glyph_limit_override() -> Option<u32> {
    let text = std::env::var(ATLAS_GLYPH_LIMIT_OVERRIDE_VARIABLE).ok()?;
    let Some(glyph_limit) = parse_positive_whole_number(&text) else {
        warn!(
            "{ATLAS_GLYPH_LIMIT_OVERRIDE_VARIABLE}={text} is not a positive whole number; ignored"
        );
        return None;
    };
    info!(
        "{ATLAS_GLYPH_LIMIT_OVERRIDE_VARIABLE}: each font atlas holds at most {glyph_limit} glyphs"
    );
    Some(glyph_limit)
}

#[cfg(any(feature = "dev_tools", test))]
fn parse_positive_whole_number(text: &str) -> Option<u32> {
    text.trim().parse::<u32>().ok().filter(|number| *number > 0)
}

/// The font among `candidates` with the drawing font's cell height and exactly half its width.
/// A Saiksistt font wins over other matches. Other ties resolve to the lowest name, so the
/// choice does not depend on map order.
fn pick_half_width_font<'a>(
    drawing_size: UVec2,
    candidates: impl IntoIterator<Item = (&'a GridFont, UVec2)>,
) -> Option<&'a GridFont> {
    candidates
        .into_iter()
        .filter(|(_, size)| size.y == drawing_size.y && size.x * 2 == drawing_size.x)
        .map(|(font, _)| font)
        .min_by_key(|font| (!GridFont::SAIKSISTT_ALL.contains(font), font.name()))
}

/// Index of the candidate that best matches `target`: the closest cell aspect ratio (width over
/// height) first, then the closest cell height, and at equal distance the taller one. So 8x8
/// picks 8x8, 12x12 picks 16x16, and 10x20 picks 8x16 (aspect 0.5 beats 16x32 on height).
/// `None` when there are no candidates.
fn closest_cell_size(target: UVec2, candidates: &[UVec2]) -> Option<usize> {
    candidates
        .iter()
        .enumerate()
        .min_by(|(_, left), (_, right)| compare_matches(target, **left, **right))
        .map(|(index, _)| index)
}

fn compare_matches(target: UVec2, left: UVec2, right: UVec2) -> Ordering {
    let (left_gap, left_scale) = aspect_gap(target, left);
    let (right_gap, right_scale) = aspect_gap(target, right);
    // Compares left_gap / left_scale with right_gap / right_scale without dividing.
    (left_gap * right_scale)
        .cmp(&(right_gap * left_scale))
        .then_with(|| height_rank(target, left).cmp(&height_rank(target, right)))
}

/// The distance between the aspect ratios of `target` and `candidate` as a fraction.
fn aspect_gap(target: UVec2, candidate: UVec2) -> (u64, u64) {
    let crossed_left = u64::from(candidate.x) * u64::from(target.y);
    let crossed_right = u64::from(target.x) * u64::from(candidate.y);
    let scale = u64::from(candidate.y) * u64::from(target.y);
    (crossed_left.abs_diff(crossed_right), scale.max(1))
}

/// Closer height first; at equal distance a cell at or above the target height wins.
fn height_rank(target: UVec2, candidate: UVec2) -> (u32, bool) {
    (candidate.y.abs_diff(target.y), candidate.y < target.y)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use bevy::{
        app::TaskPoolPlugin,
        ecs::system::RunSystemOnce,
        render::render_resource::{Extent3d, TextureDimension},
    };

    use super::*;
    use crate::terminal::{
        GlyphSheetAppExt,
        glyph_generator::{GlyphGenerator, GlyphPixels},
    };

    fn glyph_set(cell_size: UVec2, characters: &[Option<char>], first_value: u8) -> GlyphSet {
        glyph_set_with_fallback(cell_size, characters, '?', first_value)
    }

    fn small_image(format: TextureFormat, data: Vec<u8>) -> Image {
        Image::new(
            Extent3d {
                width: 2,
                height: 2,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            data,
            format,
            RenderAssetUsages::default(),
        )
    }

    #[test]
    fn asset_paths_must_stay_inside_the_assets_folder() {
        let assets = Path::new("assets");
        assert!(join_asset_path(assets, Path::new("fonts/a/a.png")).is_ok());
        assert!(join_asset_path(assets, Path::new("./a.png")).is_ok());
        let outside = std::env::temp_dir().join("a.png");
        for bad in [
            Path::new("../a.png"),
            Path::new("fonts/../../a.png"),
            &outside,
        ] {
            assert!(matches!(
                join_asset_path(assets, bad),
                Err(FontLoadError::UnsafePath { .. })
            ));
        }
    }

    #[test]
    fn grayscale_sheet_is_converted_to_rgba8() {
        let gray = small_image(TextureFormat::R8Unorm, vec![0, 85, 170, 255]);
        let converted = as_rgba8(&gray).unwrap();
        assert_eq!(converted.data.as_deref().map(<[u8]>::len), Some(16));
        assert_eq!(
            converted.texture_descriptor.format,
            TextureFormat::Rgba8UnormSrgb
        );
    }

    #[test]
    fn unconvertible_sheet_names_its_format() {
        let float = small_image(TextureFormat::Rgba32Float, vec![0; 64]);
        let error = as_rgba8(&float).unwrap_err();
        assert!(matches!(
            error,
            FontLoadError::NotRgba8 {
                format: TextureFormat::Rgba32Float,
                ..
            }
        ));
        assert!(error.to_string().contains("Rgba32Float"));
    }

    #[test]
    fn missing_fallback_glyph_is_detected() {
        let slots = vec![Some('a'), None];
        let with = LoadedFont::new(UVec2::new(8, 8), slots.clone(), 'a');
        let without = LoadedFont::new(UVec2::new(8, 8), slots, '?');
        assert!(with.has_fallback_glyph());
        assert!(!without.has_fallback_glyph());
        assert_eq!(without.fallback_glyph(), '?');
    }

    #[test]
    fn grid_font_names_and_constants() {
        assert_eq!(GridFont::SAIKSISTT_8X16.name(), "saiksistt-8x16");
        assert_eq!(
            GridFont::named("saiksistt-16x32"),
            GridFont::SAIKSISTT_16X32
        );
        assert_eq!(GridFont::SAIKSISTT_ALL.len(), 4);
    }

    #[test]
    fn loaded_font_reports_cell_size_and_aspect() {
        let font = LoadedFont::new(UVec2::new(8, 16), vec![None], '?');
        assert_eq!(font.cell_size(), UVec2::new(8, 16));
        assert!((font.cell_aspect() - 0.5).abs() < f32::EPSILON);
    }

    fn fonts_with_sizes(sizes: &[(&'static str, UVec2)]) -> GlyphFonts {
        let mut fonts = GlyphFonts::default();
        for &(name, size) in sizes {
            fonts.fonts.insert(
                GridFont::named_static(name),
                LoadedFont::new(size, vec![None], '?'),
            );
        }
        fonts
    }

    #[test]
    fn lookups_of_a_loaded_font_give_size_aspect_and_pixels() {
        let fonts = fonts_with_sizes(&[("tall", UVec2::new(8, 16))]);
        let font = GridFont::named_static("tall");
        assert_eq!(fonts.cell_size(&font), Ok(UVec2::new(8, 16)));
        assert!((fonts.cell_aspect(&font).unwrap() - 0.5).abs() < f32::EPSILON);
        assert_eq!(
            fonts.pixel_size(&font, UVec2::new(60, 40)),
            Ok(UVec2::new(480, 640))
        );
    }

    #[test]
    fn lookups_of_a_missing_font_say_not_loaded() {
        let fonts = GlyphFonts::default();
        let font = GridFont::named_static("missing");
        let expected = FontLookupError::NotLoaded(font.clone());
        assert_eq!(fonts.cell_size(&font), Err(expected.clone()));
        assert_eq!(fonts.cell_aspect(&font), Err(expected.clone()));
        assert_eq!(fonts.pixel_size(&font, UVec2::ONE), Err(expected.clone()));
        assert!(expected.to_string().contains("missing"));
    }

    #[test]
    fn lookups_of_a_failed_font_say_failed_to_load() {
        let mut fonts = GlyphFonts::default();
        let font = GridFont::named_static("broken");
        fonts
            .load_errors
            .insert(font.clone(), FontLoadError::DuplicateName);
        let expected = FontLookupError::FailedToLoad(font.clone());
        assert_eq!(fonts.cell_size(&font), Err(expected.clone()));
        assert_eq!(fonts.cell_aspect(&font), Err(expected.clone()));
        assert_eq!(fonts.pixel_size(&font, UVec2::ONE), Err(expected));
    }

    #[test]
    fn loaded_gives_the_font_or_the_reason() {
        let mut fonts = fonts_with_sizes(&[("tall", UVec2::new(8, 16))]);
        let broken = GridFont::named_static("broken");
        fonts
            .load_errors
            .insert(broken.clone(), FontLoadError::DuplicateName);
        let tall = GridFont::named_static("tall");
        assert_eq!(
            fonts.loaded(&tall).map(LoadedFont::cell_size).unwrap(),
            UVec2::new(8, 16)
        );
        assert!(matches!(
            fonts.loaded(&broken),
            Err(FontLookupError::FailedToLoad(_))
        ));
        assert!(matches!(
            fonts.loaded(&GridFont::named_static("none")),
            Err(FontLookupError::NotLoaded(_))
        ));
    }

    #[test]
    fn pixel_size_saturates_instead_of_overflowing() {
        let fonts = fonts_with_sizes(&[("wide", UVec2::new(16, 16))]);
        let font = GridFont::named_static("wide");
        assert_eq!(
            fonts.pixel_size(&font, UVec2::new(u32::MAX, 2)),
            Ok(UVec2::new(u32::MAX, 32))
        );
    }

    #[test]
    fn closest_font_prefers_exact_then_nearest() {
        let fonts = fonts_with_sizes(&[
            ("small", UVec2::new(8, 8)),
            ("tall", UVec2::new(8, 16)),
            ("big", UVec2::new(16, 32)),
        ]);
        let name = |wanted| fonts.closest_to_cell_size(wanted).map(GridFont::name);
        assert_eq!(name(UVec2::new(8, 16)), Some("tall"));
        assert_eq!(name(UVec2::new(10, 20)), Some("tall"));
        assert_eq!(name(UVec2::new(9, 9)), Some("small"));
    }

    #[test]
    fn closest_font_breaks_ties_by_name_and_is_none_when_empty() {
        let fonts = fonts_with_sizes(&[
            ("zeta", UVec2::new(8, 8)),
            ("alpha", UVec2::new(8, 8)),
            ("mid", UVec2::new(8, 8)),
        ]);
        let closest = fonts.closest_to_cell_size(UVec2::new(8, 8));
        assert_eq!(closest.map(GridFont::name), Some("alpha"));
        assert!(
            GlyphFonts::default()
                .closest_to_cell_size(UVec2::new(8, 8))
                .is_none()
        );
    }

    #[test]
    fn closest_cell_size_matches_aspect_then_height() {
        let sizes = [
            UVec2::new(8, 8),
            UVec2::new(8, 16),
            UVec2::new(16, 16),
            UVec2::new(16, 32),
        ];
        assert_eq!(closest_cell_size(UVec2::new(8, 8), &sizes), Some(0));
        assert_eq!(closest_cell_size(UVec2::new(12, 12), &sizes), Some(2));
        assert_eq!(closest_cell_size(UVec2::new(10, 20), &sizes), Some(1));
        assert_eq!(closest_cell_size(UVec2::new(16, 32), &sizes), Some(3));
        assert_eq!(closest_cell_size(UVec2::new(8, 8), &[]), None);
    }

    #[test]
    fn merge_appends_only_missing_characters_and_keeps_own_glyphs() {
        let mut own = glyph_set(UVec2::new(2, 2), &[Some('a'), None, Some('b')], 1);
        let donor = glyph_set(
            UVec2::new(1, 1),
            &[Some('b'), Some('c'), Some('c'), None, Some('d')],
            10,
        );
        own.append_missing_from(&donor);
        assert_eq!(
            own.slots,
            vec![Some('a'), None, Some('b'), Some('c'), Some('d')]
        );
        assert_eq!(own.layer(0), &[1u8; 16][..]);
        assert_eq!(own.layer(2), &[3u8; 16][..]);
        assert_eq!(own.layer(3), &[11u8; 16][..]);
        assert_eq!(own.layer(4), &[14u8; 16][..]);
        assert_eq!(own.pixels.len(), 5 * 16);
    }

    #[test]
    fn dot_glyphs_never_replace_a_sets_own_glyphs() {
        let mut set = glyph_set(UVec2::new(2, 4), &[Some('\u{2580}'), Some('\u{2800}')], 7);
        append_dot_glyphs(&mut set, DotShape::Round);
        assert_eq!(set.layer(0), &[7u8; 32][..]);
        assert_eq!(set.layer(1), &[8u8; 32][..]);
        for character in ['\u{2580}', '\u{2800}'] {
            let count = set
                .slots
                .iter()
                .filter(|slot| **slot == Some(character))
                .count();
            assert_eq!(count, 1, "{character:?}");
        }
        assert_eq!(set.pixels.len(), set.slots.len() * 32);
        assert!(set.slots.contains(&Some('\u{1CD00}')));
        assert!(set.slots.contains(&Some('\u{F100F}')));
        assert!(!set.slots.contains(&Some(' ')));
    }

    #[test]
    fn dot_glyphs_come_before_donor_glyphs_and_use_the_sets_cell_size() {
        let builtins = build_builtin_sets(&mut GlyphFonts::default());
        let set = build_generated_set(UVec2::new(8, 16), &builtins);
        let braille_slot = set.slots.iter().position(|slot| *slot == Some('\u{2801}'));
        let donor_slot = set.slots.iter().position(|slot| *slot == Some('A'));
        assert!(braille_slot.is_some());
        assert!(braille_slot < donor_slot);
        assert_eq!(set.pixels.len(), set.slots.len() * set.layer_length());
        let braille_slot = braille_slot.unwrap();
        let lit = set
            .layer(braille_slot)
            .chunks(4)
            .filter(|pixel| pixel[3] == 255)
            .count();
        assert!(lit > 0);
    }

    #[test]
    fn square_dot_shape_draws_larger_dots_than_round() {
        let lit_pixels = |dot_shape| {
            let mut set = glyph_set(UVec2::new(16, 16), &[], 0);
            append_dot_glyphs(&mut set, dot_shape);
            let slot = set
                .slots
                .iter()
                .position(|slot| *slot == Some('\u{F1001}'))
                .unwrap();
            set.layer(slot)
                .chunks(4)
                .filter(|pixel| pixel[3] == 255)
                .count()
        };
        assert!(lit_pixels(DotShape::Square) > lit_pixels(DotShape::Round));
    }

    #[test]
    fn every_generated_character_is_in_all_four_saiksistt_fonts() {
        let builtins = build_builtin_sets(&mut GlyphFonts::default());
        assert_eq!(builtins.len(), 4);
        for (font, set) in &builtins {
            let known: HashSet<char> = set.slots.iter().flatten().copied().collect();
            for glyph in dot_glyphs::generated_glyphs() {
                assert!(
                    known.contains(&glyph.character),
                    "{} lacks {:?}",
                    font.name(),
                    glyph.character
                );
            }
        }
    }

    /// A dot character that a Saiksistt font already owns would keep the font's own glyph, so the
    /// canvas would draw that glyph instead of dots. This once hit the custom junctions at
    /// U+F0000 to U+F00FF.
    #[test]
    fn no_saiksistt_font_owns_a_dot_character() {
        use super::super::subcell::{SubCellGrid, SubCellMode, pattern_character};
        let dot_characters: Vec<char> = (0..=u8::MAX)
            .map(|bits| pattern_character(SubCellGrid::TwoByFour, SubCellMode::Dots, bits))
            .chain(
                (0..=0x0F)
                    .map(|bits| pattern_character(SubCellGrid::TwoByTwo, SubCellMode::Dots, bits)),
            )
            .collect();
        for embedded in &EMBEDDED_FONTS {
            let own: HashSet<char> = parse_character_list(embedded.list)
                .unwrap()
                .into_iter()
                .flatten()
                .collect();
            for character in &dot_characters {
                assert!(
                    !own.contains(character),
                    "{} already owns {:?} (U+{:X})",
                    embedded.name,
                    character,
                    u32::from(*character)
                );
            }
        }
    }

    #[test]
    fn the_saiksistt_quadrant_glyphs_stay_their_own() {
        let builtins = build_builtin_sets(&mut GlyphFonts::default());
        let (_, set) = &builtins[1];
        let own_slots = parse_character_list(EMBEDDED_FONTS[1].list).unwrap();
        let slot = own_slots
            .iter()
            .position(|character| *character == Some('\u{2580}'))
            .unwrap();
        assert_eq!(set.slots[slot], Some('\u{2580}'));
        let count = set
            .slots
            .iter()
            .filter(|slot| **slot == Some('\u{2580}'))
            .count();
        assert_eq!(count, 1);
    }

    const fn budget(maximum_bytes: u64) -> AtlasBudget {
        AtlasBudget {
            maximum_bytes,
            maximum_glyphs: None,
        }
    }

    #[test]
    fn font_without_any_texture_layer_is_rejected() {
        let mut images = Assets::<Image>::default();
        let limits = AtlasLimits {
            maximum_dimension: 2,
            maximum_layers: 0,
        };
        let one_glyph = glyph_set(UVec2::new(2, 2), &[Some('a')], 1);
        let rejected = finish_font("test", one_glyph, limits, budget(u64::MAX), &mut images);
        assert!(matches!(
            rejected,
            Err(FontLoadError::AtlasTooLarge { layer_limit: 0, .. })
        ));
    }

    fn small_limits() -> AtlasLimits {
        // Four 2x2 glyphs per row, and four rows per layer.
        AtlasLimits {
            maximum_dimension: 8,
            maximum_layers: 4,
        }
    }

    fn six_glyphs() -> GlyphSet {
        glyph_set(UVec2::new(2, 2), &[Some('a'); 6], 1)
    }

    #[test]
    fn finished_font_starts_with_only_the_fallback_glyph() {
        let mut images = Assets::<Image>::default();
        let (loaded, font_atlas) = finish_font(
            "test",
            six_glyphs(),
            small_limits(),
            budget(u64::MAX),
            &mut images,
        )
        .unwrap();
        assert_eq!(loaded.slots().len(), 6);
        assert_eq!(font_atlas.glyph_count(), 1);
        let layout = font_atlas.layout();
        assert_eq!(layout.columns(), 4);
        assert_eq!(layout.rows_per_layer(), 1);
        assert_eq!(layout.layer_count(), 1);
        assert_eq!(font_atlas.glyph_capacity(), 4);
        let image = images.get(font_atlas.image()).unwrap();
        assert!(image.data.is_none());
        let mut font_atlases = FontAtlases::default();
        font_atlases.set_recording_uploads(true);
        font_atlases.insert(GridFont::named("test"), font_atlas);
        let uploads = font_atlases.take_uploads();
        assert_eq!(uploads.len(), 1);
        // The font has no '?', so slot 0 (filled with 1) is the fallback glyph at spot 0.
        assert_eq!(uploads[0].origin, UVec2::ZERO);
        assert_eq!(uploads[0].pixels.len(), 2 * 2 * BYTES_PER_PIXEL);
        assert!(uploads[0].pixels.iter().all(|&byte| byte == 1));
    }

    #[test]
    fn budget_below_one_row_fails_with_budget_too_small() {
        let mut images = Assets::<Image>::default();
        // One row is 8 pixels wide, 2 high, 4 bytes each: 64 bytes in each of the 2 texture
        // layers.
        let result = finish_font(
            "test",
            six_glyphs(),
            small_limits(),
            budget(127),
            &mut images,
        );
        assert!(matches!(
            result,
            Err(FontLoadError::AtlasBudgetTooSmall {
                budget_bytes: 127,
                bytes_needed: 128
            })
        ));
    }

    #[test]
    fn budget_for_one_row_still_loads_the_font() {
        let mut images = Assets::<Image>::default();
        let result = finish_font(
            "test",
            six_glyphs(),
            small_limits(),
            budget(128),
            &mut images,
        );
        assert!(result.is_ok());
    }

    #[test]
    fn default_atlas_budget_is_256_mebibytes() {
        assert_eq!(
            GlyphAtlasSettings::default().memory_budget_bytes_per_font,
            256 * 1024 * 1024
        );
    }

    #[test]
    fn a_font_fits_one_webgl2_layer_when_the_glyphs_are_small() {
        let mut images = Assets::<Image>::default();
        let slots = vec![Some('a'); 900];
        let set = GlyphSet {
            cell_size: UVec2::new(8, 16),
            fallback_glyph: '?',
            pixels: vec![0; slots.len() * 8 * 16 * BYTES_PER_PIXEL],
            slots,
        };
        let limits = atlas_limits(None);
        let (loaded, font_atlas) =
            finish_font("test", set, limits, budget(u64::MAX), &mut images).unwrap();
        assert_eq!(font_atlas.layout().layer_count(), 1);
        assert_eq!(loaded.slots().len(), 900);
        assert_eq!(font_atlas.glyph_count(), 1);
        assert!(images.get(font_atlas.image()).is_some());
    }

    #[test]
    fn atlas_errors_map_to_font_errors() {
        let limits = atlas_limits(None);
        let empty = AtlasError::EmptyCell {
            cell_size: UVec2::new(0, 8),
        };
        assert!(matches!(
            FontLoadError::from_atlas_error(empty, limits),
            FontLoadError::CellSizeUnusable {
                maximum_dimension: WEBGL2_MAXIMUM_TEXTURE_DIMENSION,
                ..
            }
        ));
        assert!(matches!(
            FontLoadError::from_atlas_error(AtlasError::PackedSizeOverflow, limits),
            FontLoadError::AtlasPacking { .. }
        ));
        let too_small = AtlasError::BudgetTooSmall {
            maximum_bytes: 1,
            bytes_needed: 2,
        };
        assert!(matches!(
            FontLoadError::from_atlas_error(too_small, limits),
            FontLoadError::AtlasBudgetTooSmall {
                budget_bytes: 1,
                bytes_needed: 2
            }
        ));
    }

    #[test]
    fn slot_for_falls_back_to_the_fallback_glyph_then_slot_zero() {
        let slots = vec![Some('a'), Some('?'), Some('!'), None];
        let font = LoadedFont::new(UVec2::new(8, 8), slots.clone(), '!');
        assert_eq!(font.slot_for('a'), 0);
        assert_eq!(font.slot_for('Z'), 2);
        let without_fallback = LoadedFont::new(UVec2::new(8, 8), slots, 'x');
        assert_eq!(without_fallback.slot_for('Z'), 0);
    }

    #[test]
    fn slot_for_reaches_slots_beyond_sixteen_bits() {
        let slot_count = 70_000;
        let slots: Vec<Option<char>> = (0x1_0000..0x1_0000 + slot_count)
            .map(char::from_u32)
            .collect();
        let font = LoadedFont::new(UVec2::new(1, 1), slots, '?');
        let last_character = char::from_u32(0x1_0000 + slot_count - 1).unwrap();
        assert_eq!(font.slot_for(last_character), slot_count - 1);
    }

    #[test]
    fn code_page_437_needs_256_cells() {
        let source = CharacterSource::CodePage437;
        assert!(matches!(
            source.slots(16, 255),
            Err(FontLoadError::TooFewSlots { sheet_slots: 255 })
        ));
        let slots = source.slots(16, 300).unwrap();
        assert_eq!(slots.len(), 300);
        assert_eq!(slots[65], Some('A'));
        assert_eq!(slots[299], None);
    }

    #[test]
    fn character_list_must_match_columns_and_cells() {
        let path = Path::new("list.txt");
        let source = CharacterSource::List {
            path,
            text: "ab\ncd\n",
        };
        assert_eq!(source.slots(2, 4).unwrap().len(), 4);
        assert!(matches!(
            source.slots(3, 4),
            Err(FontLoadError::CharacterListRowLength { line: 1, .. })
        ));
        assert!(matches!(
            source.slots(2, 6),
            Err(FontLoadError::SlotCountMismatch { .. })
        ));
    }

    struct DecliningGenerator;

    impl GlyphGenerator for DecliningGenerator {
        fn draw_glyph(&self, _character: char, _pixels: &mut GlyphPixels) -> bool {
            false
        }
    }

    #[test]
    fn a_generated_font_with_a_taken_name_is_skipped() {
        let name = GridFont::named_static("generated-test");
        let mut app = App::new();
        app.register_generated_font(name.clone(), UVec2::new(8, 8), DecliningGenerator)
            .register_generated_font(name.clone(), UVec2::new(8, 16), DecliningGenerator)
            .register_generated_font(
                GridFont::SAIKSISTT_8X8,
                UVec2::new(4, 4),
                DecliningGenerator,
            );
        let world = app.world_mut();
        world.init_resource::<GlyphFonts>();
        world.init_resource::<FontAtlases>();
        world.init_resource::<GlyphAtlasSettings>();
        world.init_resource::<GlyphSheetRegistrations>();
        world.init_resource::<Assets<Image>>();
        world.init_resource::<FontLoadQueue>();
        world.init_resource::<AtlasPlan>();

        world.run_system_once(load_glyph_fonts).unwrap();

        let fonts = world.resource::<GlyphFonts>();
        assert_eq!(fonts.iter().count(), 5);
        assert_eq!(fonts.get(&name).unwrap().cell_size(), UVec2::new(8, 8));
        let builtin = fonts.get(&GridFont::SAIKSISTT_8X8).unwrap();
        assert_eq!(builtin.cell_size(), UVec2::new(8, 8));
        assert!(world.resource::<FontAtlases>().get(&name).is_some());
    }

    #[test]
    fn generated_fonts_with_unusable_cell_sizes_are_skipped() {
        let huge = GridFont::named_static("generated-huge");
        let flat = GridFont::named_static("generated-flat");
        let normal = GridFont::named_static("generated-normal");
        let mut app = App::new();
        app.register_generated_font(
            huge.clone(),
            UVec2::new(100_000, 100_000),
            DecliningGenerator,
        )
        .register_generated_font(flat.clone(), UVec2::new(0, 16), DecliningGenerator)
        .register_generated_font(normal.clone(), UVec2::new(16, 16), DecliningGenerator);
        let world = app.world_mut();
        world.init_resource::<GlyphFonts>();
        world.init_resource::<FontAtlases>();
        world.init_resource::<GlyphAtlasSettings>();
        world.init_resource::<GlyphSheetRegistrations>();
        world.init_resource::<Assets<Image>>();
        world.init_resource::<FontLoadQueue>();
        world.init_resource::<AtlasPlan>();

        world.run_system_once(load_glyph_fonts).unwrap();

        let fonts = world.resource::<GlyphFonts>();
        assert!(fonts.get(&huge).is_none());
        assert!(fonts.get(&flat).is_none());
        assert_eq!(fonts.get(&normal).unwrap().cell_size(), UVec2::new(16, 16));
        assert!(world.resource::<GlyphSheetRegistrations>().fonts_loaded());
    }

    #[test]
    fn a_broken_font_shows_its_reason_in_load_error() {
        let huge = GridFont::named_static("generated-huge-error");
        let normal = GridFont::named_static("generated-normal-error");
        let mut app = App::new();
        app.register_generated_font(
            huge.clone(),
            UVec2::new(100_000, 100_000),
            DecliningGenerator,
        )
        .register_generated_font(normal.clone(), UVec2::new(16, 16), DecliningGenerator)
        .register_generated_font(normal.clone(), UVec2::new(8, 8), DecliningGenerator);
        let world = app.world_mut();
        world.init_resource::<GlyphFonts>();
        world.init_resource::<FontAtlases>();
        world.init_resource::<GlyphAtlasSettings>();
        world.init_resource::<GlyphSheetRegistrations>();
        world.init_resource::<Assets<Image>>();
        world.init_resource::<FontLoadQueue>();
        world.init_resource::<AtlasPlan>();

        world.run_system_once(load_glyph_fonts).unwrap();

        let fonts = world.resource::<GlyphFonts>();
        assert!(matches!(
            fonts.load_error(&huge),
            Some(FontLoadError::CellSizeOutOfRange { .. })
        ));
        assert!(fonts.get(&normal).is_some());
        assert!(matches!(
            fonts.load_error(&normal),
            Some(FontLoadError::DuplicateName)
        ));
        assert!(fonts.load_error(&GridFont::SAIKSISTT_8X8).is_none());
        assert_eq!(fonts.load_errors().count(), 2);
    }

    #[test]
    fn status_follows_a_font_from_pending_to_loaded() {
        let mut fonts = GlyphFonts::default();
        let font = GridFont::named_static("status-font");
        assert_eq!(fonts.status(&font), FontStatus::Unknown);
        assert!(fonts.all_settled());

        fonts.mark_pending_for_test(font.clone());
        assert_eq!(fonts.status(&font), FontStatus::Pending);
        assert!(!fonts.all_settled());

        fonts.insert_for_test(font.clone(), UVec2::new(8, 8));
        assert_eq!(fonts.status(&font), FontStatus::Loaded);
        assert!(fonts.all_settled());
    }

    #[test]
    fn a_failed_font_has_the_failed_status_and_settles() {
        let mut fonts = GlyphFonts::default();
        let font = GridFont::named_static("failing-font");
        fonts.mark_pending_for_test(font.clone());
        fonts.fail_pending(&font, FontLoadError::MissingPixelData);
        assert_eq!(fonts.status(&font), FontStatus::Failed);
        assert!(matches!(
            fonts.load_error(&font),
            Some(FontLoadError::MissingPixelData)
        ));
        assert!(fonts.all_settled());
    }

    #[test]
    fn a_duplicate_or_built_in_name_fails_and_the_first_font_stays_pending() {
        let mut fonts = GlyphFonts::default();
        let mut queue = FontLoadQueue::default();
        let name = GridFont::named_static("twice");
        let request = || FontRequest::Sheet(GlyphSheetSource::LayoutFile(PathBuf::from("a.ron")));
        queue.push(&mut fonts, name.clone(), request());
        queue.push(&mut fonts, name.clone(), request());
        queue.push(&mut fonts, GridFont::SAIKSISTT_8X8, request());

        assert_eq!(fonts.status(&name), FontStatus::Pending);
        assert!(matches!(
            fonts.load_error(&name),
            Some(FontLoadError::DuplicateName)
        ));
        assert!(matches!(
            fonts.load_error(&GridFont::SAIKSISTT_8X8),
            Some(FontLoadError::DuplicateName)
        ));
        assert_eq!(queue.waiting.len(), 1);
        assert!(queue.has_work());
    }

    #[test]
    fn generated_fonts_are_loaded_by_the_startup_system_and_settle_at_once() {
        let generated = GridFont::named_static("generated-status");
        let mut app = App::new();
        app.register_generated_font(generated.clone(), UVec2::new(8, 8), DecliningGenerator);
        let world = app.world_mut();
        world.init_resource::<GlyphFonts>();
        world.init_resource::<FontAtlases>();
        world.init_resource::<GlyphAtlasSettings>();
        world.init_resource::<GlyphSheetRegistrations>();
        world.init_resource::<Assets<Image>>();
        world.init_resource::<FontLoadQueue>();
        world.init_resource::<AtlasPlan>();

        world.run_system_once(load_glyph_fonts).unwrap();

        let fonts = world.resource::<GlyphFonts>();
        assert_eq!(fonts.status(&generated), FontStatus::Loaded);
        assert_eq!(fonts.status(&GridFont::SAIKSISTT_16X16), FontStatus::Loaded);
        assert!(fonts.all_settled());
        assert!(!world.resource::<FontLoadQueue>().has_work());
    }

    #[test]
    fn a_sheet_font_is_pending_after_the_startup_system() {
        let mut app = font_loading_app();
        let sheet = GridFont::named_static("pending-sheet");
        app.register_glyph_sheet(
            sheet.clone(),
            GlyphSheetSource::LayoutFile(PathBuf::from("fonts/missing/pending.ron")),
        );
        app.world_mut().run_system_once(load_glyph_fonts).unwrap();

        let fonts = app.world().resource::<GlyphFonts>();
        assert_eq!(fonts.status(&sheet), FontStatus::Pending);
        assert!(!fonts.all_settled());
        assert!(app.world().resource::<FontLoadQueue>().has_work());
    }

    #[test]
    fn the_real_failure_of_a_first_registration_replaces_the_duplicate_error() {
        let mut fonts = GlyphFonts::default();
        let mut queue = FontLoadQueue::default();
        let name = GridFont::named_static("fails-then-duplicated");
        let request = || FontRequest::Sheet(GlyphSheetSource::LayoutFile(PathBuf::from("a.ron")));
        queue.push(&mut fonts, name.clone(), request());
        queue.push(&mut fonts, name.clone(), request());
        assert!(matches!(
            fonts.load_error(&name),
            Some(FontLoadError::DuplicateName)
        ));

        fonts.fail_pending(&name, FontLoadError::MissingPixelData);

        assert!(matches!(
            fonts.load_error(&name),
            Some(FontLoadError::MissingPixelData)
        ));
        assert_eq!(fonts.status(&name), FontStatus::Failed);
    }

    #[test]
    fn a_registered_font_is_pending_before_startup_runs() {
        let mut app = App::new();
        let sheet = GridFont::named_static("early-sheet");
        let generated = GridFont::named_static("early-generated");
        let true_type = GridFont::named_static("early-true-type");
        app.register_glyph_sheet(
            sheet.clone(),
            GlyphSheetSource::LayoutFile(PathBuf::from("a.ron")),
        )
        .register_generated_font(generated.clone(), UVec2::new(8, 8), DecliningGenerator)
        .register_true_type_font(true_type.clone(), "a.ttf", TrueTypeSettings::new(16));

        let fonts = app.world().resource::<GlyphFonts>();
        for font in [&sheet, &generated, &true_type] {
            assert_eq!(fonts.status(font), FontStatus::Pending);
        }
        assert!(!fonts.all_settled());
    }

    #[test]
    fn a_late_registration_is_ignored_and_never_pending() {
        let mut app = App::new();
        app.world_mut().init_resource::<GlyphFonts>();
        let mut registrations = GlyphSheetRegistrations::default();
        registrations.mark_fonts_loaded();
        app.world_mut().insert_resource(registrations);
        let font = GridFont::named_static("too-late");
        app.register_glyph_sheet(
            font.clone(),
            GlyphSheetSource::LayoutFile(PathBuf::from("a.ron")),
        );

        let fonts = app.world().resource::<GlyphFonts>();
        assert_eq!(fonts.status(&font), FontStatus::Unknown);
        assert!(fonts.all_settled());
    }

    #[test]
    fn registering_a_built_in_name_does_not_leave_it_pending() {
        let mut app = font_loading_app();
        app.register_glyph_sheet(
            GridFont::SAIKSISTT_8X8,
            GlyphSheetSource::LayoutFile(PathBuf::from("a.ron")),
        );
        assert!(!app.world().resource::<GlyphFonts>().all_settled());

        app.world_mut().run_system_once(load_glyph_fonts).unwrap();

        let fonts = app.world().resource::<GlyphFonts>();
        assert!(fonts.all_settled());
        assert_eq!(fonts.status(&GridFont::SAIKSISTT_8X8), FontStatus::Loaded);
        assert!(matches!(
            fonts.load_error(&GridFont::SAIKSISTT_8X8),
            Some(FontLoadError::DuplicateName)
        ));
    }

    fn font_loading_app() -> App {
        let mut app = App::new();
        app.add_plugins((TaskPoolPlugin::default(), AssetPlugin::default()))
            .init_asset::<Image>()
            .init_asset::<FontFile>()
            .init_asset_loader::<FontFileLoader>()
            .init_resource::<GlyphFonts>()
            .init_resource::<FontAtlases>()
            .init_resource::<GlyphAtlasSettings>()
            .init_resource::<GlyphSheetRegistrations>()
            .init_resource::<GeneratedFontRegistrations>()
            .init_resource::<AtlasPlan>()
            .init_resource::<FontLoadQueue>()
            .add_systems(Update, (start_font_loads, finish_font_loads).chain());
        app
    }

    /// Updates the app until no font is loading, or panics after a few seconds.
    fn update_until_settled(app: &mut App) {
        for _ in 0..500 {
            app.update();
            if app.world().resource::<GlyphFonts>().all_settled() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the fonts did not settle");
    }

    #[test]
    fn a_missing_font_file_becomes_failed_with_a_read_error() {
        let mut app = font_loading_app();
        let sheet = GridFont::named_static("missing-sheet");
        let true_type = GridFont::named_static("missing-true-type");
        app.register_glyph_sheet(
            sheet.clone(),
            GlyphSheetSource::LayoutFile(PathBuf::from("fonts/missing/none.ron")),
        )
        .register_true_type_font(
            true_type.clone(),
            "fonts/missing/none.ttf",
            TrueTypeSettings::new(16),
        );
        app.world_mut().run_system_once(load_glyph_fonts).unwrap();

        update_until_settled(&mut app);

        let fonts = app.world().resource::<GlyphFonts>();
        for font in [&sheet, &true_type] {
            assert_eq!(fonts.status(font), FontStatus::Failed);
            assert!(matches!(
                fonts.load_error(font),
                Some(FontLoadError::Read { .. })
            ));
        }
        assert!(!app.world().resource::<FontLoadQueue>().has_work());
    }

    #[test]
    fn a_true_type_file_loads_in_the_background_and_gets_an_atlas() {
        let mut app = font_loading_app();
        let font = GridFont::named_static("background-true-type");
        app.register_true_type_font(
            font.clone(),
            "fonts/fira-mono/FiraMono-subset.ttf",
            TrueTypeSettings::new(16),
        );
        app.world_mut().run_system_once(load_glyph_fonts).unwrap();
        assert_eq!(
            app.world().resource::<GlyphFonts>().status(&font),
            FontStatus::Pending
        );

        update_until_settled(&mut app);

        let fonts = app.world().resource::<GlyphFonts>();
        assert_eq!(fonts.status(&font), FontStatus::Loaded);
        assert!(fonts.get(&font).is_some());
        assert!(app.world().resource::<FontAtlases>().get(&font).is_some());
    }

    #[test]
    fn a_layout_with_an_unsafe_path_fails_without_loading_anything() {
        let mut app = font_loading_app();
        let font = GridFont::named_static("unsafe-layout");
        app.register_glyph_sheet(
            font.clone(),
            GlyphSheetSource::LayoutFile(PathBuf::from("../outside.ron")),
        );
        app.world_mut().run_system_once(load_glyph_fonts).unwrap();

        update_until_settled(&mut app);

        let fonts = app.world().resource::<GlyphFonts>();
        assert!(matches!(
            fonts.load_error(&font),
            Some(FontLoadError::UnsafePath { .. })
        ));
    }

    #[test]
    fn layout_bytes_must_be_text_in_the_layout_format() {
        let path = Path::new("fonts/a/a.ron");
        let shipped = include_bytes!("../../assets/fonts/test-12x12/test-12x12.ron");
        assert!(parse_layout_bytes(shipped, path).is_ok());
        assert!(matches!(
            parse_layout_bytes(b"(image: ", path),
            Err(FontLoadError::LayoutParse { .. })
        ));
        assert!(matches!(
            parse_layout_bytes(&[0xFF, 0xFE], path),
            Err(FontLoadError::Read { .. })
        ));
    }

    fn saiksistt_sizes() -> Vec<(GridFont, UVec2)> {
        vec![
            (GridFont::SAIKSISTT_8X8, UVec2::new(8, 8)),
            (GridFont::SAIKSISTT_8X16, UVec2::new(8, 16)),
            (GridFont::SAIKSISTT_16X16, UVec2::new(16, 16)),
            (GridFont::SAIKSISTT_16X32, UVec2::new(16, 32)),
        ]
    }

    fn pick(drawing_size: UVec2, candidates: &[(GridFont, UVec2)]) -> Option<&GridFont> {
        pick_half_width_font(
            drawing_size,
            candidates.iter().map(|(font, size)| (font, *size)),
        )
    }

    #[test]
    fn half_width_font_has_the_same_height_and_half_the_width() {
        let candidates = saiksistt_sizes();
        assert_eq!(
            pick(UVec2::new(16, 16), &candidates),
            Some(&GridFont::SAIKSISTT_8X16)
        );
        assert_eq!(
            pick(UVec2::new(16, 32), &candidates),
            None,
            "no 8x32 font exists"
        );
    }

    #[test]
    fn saiksistt_wins_over_other_matches_with_a_lower_name() {
        let mut candidates = saiksistt_sizes();
        candidates.push((GridFont::named("Fira Mono hard"), UVec2::new(8, 16)));
        candidates.reverse();
        assert_eq!(
            pick(UVec2::new(16, 16), &candidates),
            Some(&GridFont::SAIKSISTT_8X16)
        );
    }

    #[test]
    fn several_other_matches_resolve_to_the_lowest_name() {
        let candidates = vec![
            (GridFont::named("bbb"), UVec2::new(8, 16)),
            (GridFont::named("aaa"), UVec2::new(8, 16)),
        ];
        assert_eq!(
            pick(UVec2::new(16, 16), &candidates).map(GridFont::name),
            Some("aaa")
        );
    }

    fn fonts_with(sizes: &[(GridFont, UVec2)]) -> GlyphFonts {
        let mut fonts = GlyphFonts::default();
        for (font, size) in sizes {
            fonts.insert_for_test(font.clone(), *size);
        }
        fonts
    }

    #[test]
    fn text_font_for_finds_the_half_width_font() {
        let fonts = fonts_with(&saiksistt_sizes());
        assert_eq!(
            fonts.text_font_for(&GridFont::SAIKSISTT_16X16),
            Ok(GridFont::SAIKSISTT_8X16)
        );
    }

    #[test]
    fn text_font_for_falls_back_to_the_drawing_font() {
        let fonts = fonts_with(&saiksistt_sizes());
        assert_eq!(
            fonts.text_font_for(&GridFont::SAIKSISTT_16X32),
            Ok(GridFont::SAIKSISTT_16X32)
        );
    }

    #[test]
    fn text_font_for_an_unloaded_drawing_font_is_an_error() {
        let fonts = GlyphFonts::default();
        assert_eq!(
            fonts.text_font_for(&GridFont::SAIKSISTT_16X16),
            Err(FontLookupError::NotLoaded(GridFont::SAIKSISTT_16X16))
        );
    }

    #[test]
    fn cell_size_check_names_the_limit() {
        let limits = atlas_limits(None);
        let maximum_dimension = limits.maximum_dimension;
        assert!(check_generated_cell_size(UVec2::splat(maximum_dimension), limits).is_ok());
        let error =
            check_generated_cell_size(UVec2::new(maximum_dimension + 1, 8), limits).unwrap_err();
        assert!(matches!(error, FontLoadError::CellSizeOutOfRange { .. }));
        assert!(error.to_string().contains("out of range"));
    }

    #[test]
    fn dimension_override_accepts_only_positive_whole_numbers() {
        assert_eq!(parse_positive_whole_number("256"), Some(256));
        assert_eq!(parse_positive_whole_number(" 512\n"), Some(512));
        assert_eq!(parse_positive_whole_number("0"), None);
        assert_eq!(parse_positive_whole_number("-1"), None);
        assert_eq!(parse_positive_whole_number("big"), None);
        assert_eq!(parse_positive_whole_number(""), None);
    }

    #[test]
    fn glyph_limit_override_accepts_only_positive_whole_numbers() {
        // ASCIIBEVY_ATLAS_BUDGET_GLYPHS is read through the same parser.
        assert_eq!(parse_positive_whole_number("1"), Some(1));
        assert_eq!(parse_positive_whole_number("  40 "), Some(40));
        assert_eq!(parse_positive_whole_number("0"), None);
        assert_eq!(parse_positive_whole_number("3.5"), None);
        assert_eq!(parse_positive_whole_number("4294967296"), None);
    }

    fn missing_sheet() -> GlyphSheetSource {
        GlyphSheetSource::LayoutFile(PathBuf::from("fonts/missing/registry.ron"))
    }

    fn announcing_app() -> App {
        let mut app = font_loading_app();
        app.add_message::<FontSettled>()
            .add_systems(Update, announce_settled_fonts.after(finish_font_loads));
        app
    }

    fn drain_settled(app: &mut App) -> Vec<FontSettled> {
        app.world_mut()
            .resource_mut::<Messages<FontSettled>>()
            .drain()
            .collect()
    }

    #[test]
    fn the_registry_refuses_pending_and_loaded_names() {
        let mut app = font_loading_app();
        let pending = GridFont::named_static("registry-pending");
        let loaded = GridFont::named_static("registry-loaded");
        app.world_mut()
            .resource_mut::<GlyphFonts>()
            .insert_for_test(loaded.clone(), UVec2::new(8, 8));
        let results = app
            .world_mut()
            .run_system_once(move |mut registry: GlyphFontRegistry| {
                (
                    registry.register_glyph_sheet(pending.clone(), missing_sheet()),
                    registry.register_glyph_sheet(pending.clone(), missing_sheet()),
                    registry.register_glyph_sheet(loaded.clone(), missing_sheet()),
                )
            })
            .unwrap();
        assert_eq!(results.0, Ok(()));
        assert_eq!(
            results.1,
            Err(GlyphFontRegistryError::Pending(GridFont::named_static(
                "registry-pending"
            )))
        );
        assert_eq!(
            results.2,
            Err(GlyphFontRegistryError::AlreadyLoaded(
                GridFont::named_static("registry-loaded")
            ))
        );
        let fonts = app.world().resource::<GlyphFonts>();
        assert_eq!(
            fonts.status(&GridFont::named_static("registry-pending")),
            FontStatus::Pending
        );
    }

    #[test]
    fn a_failed_font_can_be_registered_again_as_a_retry() {
        let mut app = announcing_app();
        let font = GridFont::named_static("registry-retry");
        let first = font.clone();
        app.world_mut()
            .run_system_once(move |mut registry: GlyphFontRegistry| {
                registry.register_glyph_sheet(first.clone(), missing_sheet())
            })
            .unwrap()
            .unwrap();
        update_until_settled(&mut app);
        assert_eq!(
            app.world().resource::<GlyphFonts>().status(&font),
            FontStatus::Failed
        );

        let second = font.clone();
        app.world_mut()
            .run_system_once(move |mut registry: GlyphFontRegistry| {
                registry.register_glyph_sheet(second.clone(), missing_sheet())
            })
            .unwrap()
            .unwrap();
        let fonts = app.world().resource::<GlyphFonts>();
        assert_eq!(fonts.status(&font), FontStatus::Pending);
        assert!(fonts.load_error(&font).is_none());
    }

    #[test]
    fn a_generated_font_from_the_registry_settles_and_announces_once() {
        let mut app = announcing_app();
        let font = GridFont::named_static("registry-generated");
        let name = font.clone();
        app.world_mut()
            .run_system_once(move |mut registry: GlyphFontRegistry| {
                registry.register_generated_font(name.clone(), UVec2::new(8, 8), DecliningGenerator)
            })
            .unwrap()
            .unwrap();
        assert_eq!(
            app.world().resource::<GlyphFonts>().status(&font),
            FontStatus::Pending
        );
        app.update();
        let mut messages = drain_settled(&mut app);
        app.update();
        messages.extend(drain_settled(&mut app));
        assert_eq!(
            messages,
            vec![FontSettled {
                font: font.clone(),
                status: FontStatus::Loaded
            }]
        );
        assert_eq!(
            app.world().resource::<GlyphFonts>().status(&font),
            FontStatus::Loaded
        );
    }

    #[test]
    fn a_failed_load_announces_the_failed_status() {
        let mut app = announcing_app();
        let font = GridFont::named_static("registry-failing");
        app.register_glyph_sheet(font.clone(), missing_sheet());
        app.world_mut().run_system_once(load_glyph_fonts).unwrap();
        update_until_settled(&mut app);
        let mut messages = drain_settled(&mut app);
        app.update();
        messages.extend(drain_settled(&mut app));
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].font, font);
        assert_eq!(messages[0].status, FontStatus::Failed);
    }
}
