//! The glyph atlas of every font, filled on demand.
//!
//! A font starts with only its fallback glyph in the atlas. A glyph is cut from the font's sheet
//! pixels and added the first time a grid draws it, and the atlas grows when it runs out of room.
//! Cell data holds atlas spots, not sheet slots; a spot never moves once handed out.
//!
//! Glyphs reach the GPU only as small writes ([`GlyphUpload`]), and the atlas image never holds
//! pixels in the main world. When the atlas grows, a bigger data-less image replaces the old one
//! under the same handle once per frame, the GPU copies the old texture into it, and every
//! material that uses it learns the new size.
//!
//! A glyph key is either a sheet slot or, for a generated font, a character its generator draws.
//! The generator is asked once per new character. `key_by_spot` lists the key of every spot so a
//! later recovery from graphics device loss can redraw the atlas.

use std::{
    collections::{HashMap, HashSet},
    fmt,
};

use bevy::prelude::*;

use super::{
    atlas::{AtlasLayout, atlas_image},
    atlas_upload::{GlyphUpload, TextureSize},
    font::{GridFont, LoadedFont},
    glyph_generator::SharedGenerator,
    grid_glyph::GridGlyphMaterial,
    grid_material::{GridMaterial, GridMaterialSettings},
    growing_atlas::{AddGlyphError, AddedGlyph, GrowingAtlas},
};

const BYTES_PER_PIXEL: usize = 4;

/// Which part of a character's glyph an atlas spot holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum GlyphHalf {
    /// The whole glyph, drawn in one cell.
    Whole,
    /// The left half of a wide glyph that was drawn at twice the cell width.
    Left,
    /// The right half of a wide glyph that was drawn at twice the cell width.
    Right,
}

/// What fills one atlas spot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum GlyphKey {
    /// The glyph in this slot of the font's sheet copy.
    SheetSlot(u32),
    /// The glyph the font's generator draws for this character, or one half of it.
    Generated(char, GlyphHalf),
}

/// Cuts a glyph drawn `2 * cell_size.x` pixels wide into its left and right halves, each
/// `cell_size` pixels. Both halves are RGBA, row by row from the top.
pub(super) fn split_halves(doubled: &[u8], cell_size: UVec2) -> (Vec<u8>, Vec<u8>) {
    let half_row = cell_size.x as usize * BYTES_PER_PIXEL;
    let mut left = Vec::with_capacity(half_row * cell_size.y as usize);
    let mut right = Vec::with_capacity(half_row * cell_size.y as usize);
    for row in doubled.chunks_exact(half_row * 2) {
        let (left_row, right_row) = row.split_at(half_row);
        left.extend_from_slice(left_row);
        right.extend_from_slice(right_row);
    }
    (left, right)
}

/// The atlas image after growth, ready to replace the old one.
pub(crate) struct AtlasResize {
    /// A data-less image of the new size that copies the old texture on the GPU.
    pub(crate) image: Image,
    pub(crate) layout: AtlasLayout,
    pub(crate) glyph_capacity: u32,
    pub(crate) resize_count: u32,
}

/// One font's atlas: the glyphs added so far, the sheet's glyph pixels they come from, and the
/// writes the GPU still needs.
#[derive(Debug)]
pub struct FontAtlas {
    font_name: String,
    atlas: GrowingAtlas,
    sent_layout: AtlasLayout,
    // One RGBA glyph per sheet slot, stacked in slot order.
    slot_pixels: Vec<u8>,
    glyph_bytes: usize,
    spot_by_key: HashMap<GlyphKey, u32>,
    // The key held by each spot, in spot order. Nothing reads it yet: it is kept so the atlas can
    // be redrawn after graphics device loss once that recovery exists.
    key_by_spot: Vec<GlyphKey>,
    generator: Option<SharedGenerator>,
    // Characters the generator declined, so they are not offered to it again.
    declined_characters: HashSet<char>,
    // Characters the generator declined at double width, so wide drawing falls back to the whole
    // glyph without asking again.
    declined_wide_characters: HashSet<char>,
    fallback_spot: u32,
    image: Handle<Image>,
    pending_uploads: Vec<GlyphUpload>,
    grew: bool,
    // Without a render app nothing takes the writes, so recording them would only hold memory.
    records_uploads: bool,
    full_warning_logged: bool,
    broken_glyph_warning_logged: bool,
    resize_count: u32,
    /// Counts changes of the sent layout and glyph capacity, wrapping around.
    generation: u32,
}

fn capacity_of(layout: &AtlasLayout) -> u32 {
    let capacity = layout
        .glyphs_per_layer()
        .saturating_mul(u64::from(layout.layer_count()));
    u32::try_from(capacity).unwrap_or(u32::MAX)
}

/// The bytes of glyph `slot`, or an error when the sheet has no such slot.
fn cut_glyph(slot_pixels: &[u8], glyph_bytes: usize, slot: u32) -> Result<&[u8], AddGlyphError> {
    let missing = || AddGlyphError::WrongPixelLength {
        expected: glyph_bytes,
        actual: 0,
    };
    let start = (slot as usize)
        .checked_mul(glyph_bytes)
        .ok_or_else(missing)?;
    let end = start.checked_add(glyph_bytes).ok_or_else(missing)?;
    slot_pixels.get(start..end).ok_or_else(missing)
}

/// Why a font's atlas could not be built.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FontAtlasError {
    /// A glyph could not be taken from the sheet or given a spot.
    Glyph(AddGlyphError),
}

impl fmt::Display for FontAtlasError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Glyph(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for FontAtlasError {}

impl From<AddGlyphError> for FontAtlasError {
    fn from(error: AddGlyphError) -> Self {
        Self::Glyph(error)
    }
}

fn glyph_byte_count(layout: &AtlasLayout) -> usize {
    let cell_size = layout.cell_size();
    cell_size.x as usize * cell_size.y as usize * BYTES_PER_PIXEL
}

/// The key and pixels of the fallback glyph: the generator's drawing of `character` if it has
/// one, else the font's fallback slot. The last value is true when a generator was asked for
/// `character` and declined it (or panicked), so the caller can remember not to ask again.
fn fallback_glyph(
    font_name: &str,
    generator: Option<&SharedGenerator>,
    slot_pixels: &[u8],
    cell_size: UVec2,
    fallback: (char, u32),
) -> Result<(GlyphKey, Vec<u8>, bool), AddGlyphError> {
    let (character, slot) = fallback;
    let drawn = generator.and_then(|generator| generator.draw(font_name, character, cell_size));
    if let Some(pixels) = drawn {
        return Ok((
            GlyphKey::Generated(character, GlyphHalf::Whole),
            pixels,
            false,
        ));
    }
    let glyph_bytes = cell_size.x as usize * cell_size.y as usize * BYTES_PER_PIXEL;
    let pixels = cut_glyph(slot_pixels, glyph_bytes, slot)?.to_vec();
    Ok((GlyphKey::SheetSlot(slot), pixels, generator.is_some()))
}

impl FontAtlas {
    /// Starts the atlas of `font_name` with only the fallback glyph, as spot 0, and adds its
    /// data-less texture to `images`. The fallback glyph is `generator`'s drawing of
    /// `fallback.0` if it draws one, else the glyph in slot `fallback.1`. Its write is queued
    /// like any other glyph's, and [`FontAtlases::insert`] drops it when nothing records writes.
    ///
    /// # Errors
    ///
    /// Returns an error when the fallback glyph comes from the sheet and the sheet has no glyph
    /// for the fallback slot, or the atlas cannot hold even one glyph.
    pub(crate) fn new(
        font_name: &str,
        slot_pixels: Vec<u8>,
        fallback: (char, u32),
        generator: Option<SharedGenerator>,
        mut atlas: GrowingAtlas,
        images: &mut Assets<Image>,
    ) -> Result<Self, FontAtlasError> {
        let glyph_bytes = glyph_byte_count(atlas.layout());
        let (fallback_key, fallback_pixels, fallback_declined) = fallback_glyph(
            font_name,
            generator.as_ref(),
            &slot_pixels,
            atlas.layout().cell_size(),
            fallback,
        )?;
        let added = atlas.add_glyph()?;
        let image = images.add(atlas_image(atlas.layout()));
        let sent_layout = *atlas.layout();
        let mut font_atlas = Self {
            font_name: font_name.to_owned(),
            atlas,
            sent_layout,
            slot_pixels,
            glyph_bytes,
            spot_by_key: HashMap::from([(fallback_key, added.glyph_index)]),
            key_by_spot: vec![fallback_key],
            generator,
            declined_characters: if fallback_declined {
                HashSet::from([fallback.0])
            } else {
                HashSet::new()
            },
            declined_wide_characters: HashSet::new(),
            fallback_spot: added.glyph_index,
            image,
            pending_uploads: Vec::new(),
            grew: false,
            records_uploads: false,
            full_warning_logged: false,
            broken_glyph_warning_logged: false,
            resize_count: 0,
            generation: 0,
        };
        font_atlas.queue_upload(&added, fallback_pixels);
        Ok(font_atlas)
    }

    /// The atlas texture. The handle stays the same when the atlas grows.
    pub fn image(&self) -> &Handle<Image> {
        &self.image
    }

    /// How the glyphs are arranged in the last texture sent to the renderer. After growth this
    /// stays the old layout until the resize is taken, because a material must describe the
    /// texture the GPU really has.
    pub fn layout(&self) -> &AtlasLayout {
        &self.sent_layout
    }

    /// A number that changes whenever the sent layout and glyph capacity change, so a material
    /// built earlier can tell it is out of date. It wraps around.
    pub(crate) fn generation(&self) -> u32 {
        self.generation
    }

    /// The glyphs the last sent texture has room for. Spots past the glyphs added so far are
    /// transparent.
    pub fn glyph_capacity(&self) -> u32 {
        capacity_of(&self.sent_layout)
    }

    /// How many times the atlas texture was replaced by a bigger one.
    #[cfg(feature = "input_driver")]
    pub const fn resize_count(&self) -> u32 {
        self.resize_count
    }

    /// The glyph writes recorded in the main world that the extract step has not taken yet.
    #[cfg(feature = "input_driver")]
    pub fn pending_upload_count(&self) -> u32 {
        u32::try_from(self.pending_uploads.len()).unwrap_or(u32::MAX)
    }

    /// The glyphs added so far.
    pub fn glyph_count(&self) -> u32 {
        self.atlas.glyph_count()
    }

    /// The atlas spot that draws `character`, adding its glyph on first use.
    ///
    /// A character the font lacks draws the glyph of the font's fallback character, or the glyph
    /// in slot 0 when the font has no slot for its fallback character (see
    /// [`LoadedFont::slot_for`]). When the atlas is full, or the glyph's data is broken, the
    /// atlas's own fallback spot (spot 0, the fallback glyph the atlas starts with) is returned
    /// instead, and each cause is logged once per font.
    ///
    /// A generated font asks its generator first. A character the generator draws gets its glyph
    /// from it; any other character is looked up in the font's sheet copy.
    pub(crate) fn spot_for_character(&mut self, font: &LoadedFont, character: char) -> u32 {
        if let Some(spot) = self.generated_spot(character) {
            return spot;
        }
        self.spot_for_slot(font.slot_for(character))
    }

    /// The atlas spot that draws one half of the wide character `character`.
    ///
    /// A generated font draws the glyph once at twice the cell width and keeps its left and right
    /// halves in two spots, added together. `GlyphHalf::Whole` is the same as
    /// [`spot_for_character`](Self::spot_for_character). When the font has no generator, or its
    /// generator declines the character, there are no halves: the left half is the whole glyph
    /// drawn in one cell, as for a narrow character, and the right half is a blank cell.
    pub(crate) fn spot_for_half(
        &mut self,
        font: &LoadedFont,
        character: char,
        half: GlyphHalf,
    ) -> u32 {
        if half == GlyphHalf::Whole {
            return self.spot_for_character(font, character);
        }
        if let Some(spot) = self.wide_spot(character, half) {
            return spot;
        }
        match half {
            GlyphHalf::Right => self.spot_for_character(font, ' '),
            GlyphHalf::Left | GlyphHalf::Whole => self.spot_for_character(font, character),
        }
    }

    /// The spot of `half` of the double-width drawing of `character`, adding both halves on first
    /// use, or `None` when the font has no generator or the generator declines the character.
    fn wide_spot(&mut self, character: char, half: GlyphHalf) -> Option<u32> {
        let key = GlyphKey::Generated(character, half);
        if let Some(spot) = self.spot_by_key.get(&key) {
            return Some(*spot);
        }
        let generator = self.generator.as_ref()?;
        if self.declined_wide_characters.contains(&character) {
            return None;
        }
        let cell_size = self.sent_cell_size();
        let doubled_size = UVec2::new(cell_size.x.saturating_mul(2), cell_size.y);
        let Some(doubled) = generator.draw(&self.font_name, character, doubled_size) else {
            self.declined_wide_characters.insert(character);
            return None;
        };
        let (left, right) = split_halves(&doubled, cell_size);
        match self.add_wide_pair(character, left, right) {
            Ok((left_spot, right_spot)) => Some(if half == GlyphHalf::Right {
                right_spot
            } else {
                left_spot
            }),
            Err(error) => {
                // All or nothing: the character is not offered at double width again, and it
                // draws like a character without halves.
                self.declined_wide_characters.insert(character);
                self.warn_once(&error);
                None
            }
        }
    }

    /// Adds the left and right halves of `character` as two neighboring spots, or neither: when
    /// the glyph budget lacks room for both, or the second add fails, no half is remembered.
    /// (A spot already taken by the first half stays blank, because spots never move.)
    fn add_wide_pair(
        &mut self,
        character: char,
        left: Vec<u8>,
        right: Vec<u8>,
    ) -> Result<(u32, u32), AddGlyphError> {
        let has_room = self
            .atlas
            .budget()
            .maximum_glyphs
            .is_none_or(|maximum| self.atlas.glyph_count().saturating_add(2) <= maximum);
        if !has_room {
            return Err(AddGlyphError::AtlasFull);
        }
        let left_key = GlyphKey::Generated(character, GlyphHalf::Left);
        let left_spot = self.add_glyph(left_key, left)?;
        match self.add_glyph(GlyphKey::Generated(character, GlyphHalf::Right), right) {
            Ok(right_spot) => Ok((left_spot, right_spot)),
            Err(error) => {
                self.spot_by_key.remove(&left_key);
                Err(error)
            }
        }
    }

    /// The spot of a glyph the generator draws for `character`, or `None` when the font has no
    /// generator or the generator declines the character.
    fn generated_spot(&mut self, character: char) -> Option<u32> {
        let generator = self.generator.as_ref()?;
        let key = GlyphKey::Generated(character, GlyphHalf::Whole);
        if let Some(spot) = self.spot_by_key.get(&key) {
            return Some(*spot);
        }
        if self.declined_characters.contains(&character) {
            return None;
        }
        let Some(pixels) = generator.draw(&self.font_name, character, self.sent_cell_size()) else {
            self.declined_characters.insert(character);
            return None;
        };
        Some(self.spot_for_new_glyph(key, pixels))
    }

    fn sent_cell_size(&self) -> UVec2 {
        self.sent_layout.cell_size()
    }

    fn spot_for_slot(&mut self, slot: u32) -> u32 {
        let key = GlyphKey::SheetSlot(slot);
        if let Some(spot) = self.spot_by_key.get(&key) {
            return *spot;
        }
        match cut_glyph(&self.slot_pixels, self.glyph_bytes, slot) {
            Ok(pixels) => self.spot_for_new_glyph(key, pixels.to_vec()),
            Err(error) => self.remember_fallback(key, &error),
        }
    }

    /// Adds the glyph for `key`, or gives the fallback spot and logs why it could not be added.
    fn spot_for_new_glyph(&mut self, key: GlyphKey, pixels: Vec<u8>) -> u32 {
        match self.add_glyph(key, pixels) {
            Ok(spot) => spot,
            Err(error) => self.remember_fallback(key, &error),
        }
    }

    /// Remembered so later draws skip the failed add; the key keeps drawing the fallback glyph,
    /// so no spot moves.
    fn remember_fallback(&mut self, key: GlyphKey, error: &AddGlyphError) -> u32 {
        self.warn_once(error);
        self.spot_by_key.insert(key, self.fallback_spot);
        self.fallback_spot
    }

    fn warn_once(&mut self, error: &AddGlyphError) {
        if !self.should_warn_once(error) {
            return;
        }
        match error {
            AddGlyphError::AtlasFull => warn!(
                "font {}: its atlas is full with {} glyphs in {} bytes, so new characters draw \
                 the fallback glyph",
                self.font_name,
                self.glyph_count(),
                self.atlas.byte_size()
            ),
            AddGlyphError::WrongPixelLength { .. } => warn!(
                "font {}: a glyph could not be added because its pixel data is broken ({error}); \
                 it draws the fallback glyph",
                self.font_name
            ),
        }
    }

    fn add_glyph(&mut self, key: GlyphKey, glyph_pixels: Vec<u8>) -> Result<u32, AddGlyphError> {
        let added = self.atlas.add_glyph()?;
        self.spot_by_key.insert(key, added.glyph_index);
        self.key_by_spot.push(key);
        self.grew |= added.grew;
        if self.records_uploads {
            self.queue_upload(&added, glyph_pixels);
        }
        Ok(added.glyph_index)
    }

    /// Queues the write of a glyph into its spot. The target is the current layout, which may
    /// not be on the GPU yet; the write waits for a texture that large.
    fn queue_upload(&mut self, added: &AddedGlyph, pixels: Vec<u8>) {
        self.pending_uploads.push(GlyphUpload {
            image: self.image.id(),
            target: TextureSize::of_layout(self.atlas.layout()),
            layer: added.position.layer,
            origin: added.position.pixel_origin,
            size: self.atlas.layout().cell_size(),
            pixels,
        });
    }

    /// `true` the first time a failure of this cause is reported, `false` after.
    fn should_warn_once(&mut self, error: &AddGlyphError) -> bool {
        let logged = match error {
            AddGlyphError::AtlasFull => &mut self.full_warning_logged,
            AddGlyphError::WrongPixelLength { .. } => &mut self.broken_glyph_warning_logged,
        };
        !std::mem::replace(logged, true)
    }

    fn take_uploads(&mut self) -> Vec<GlyphUpload> {
        std::mem::take(&mut self.pending_uploads)
    }

    fn set_recording_uploads(&mut self, records_uploads: bool) {
        self.records_uploads = records_uploads;
        if !records_uploads {
            self.pending_uploads.clear();
        }
    }

    /// The bigger image that replaces the old texture, if the atlas grew since the last call.
    /// Pending writes stay queued: they wait for a texture at least as large as their target.
    pub(super) fn take_resize(&mut self) -> Option<AtlasResize> {
        if !self.grew {
            return None;
        }
        let layout = *self.atlas.layout();
        self.grew = false;
        self.resize_count += 1;
        self.sent_layout = layout;
        self.generation = self.generation.wrapping_add(1);
        let mut image = atlas_image(&layout);
        image.copy_on_resize = true;
        Some(AtlasResize {
            image,
            layout,
            glyph_capacity: capacity_of(&layout),
            resize_count: self.resize_count,
        })
    }

    /// The texture layers the atlas needs, counting growth that is not yet sent.
    pub fn layer_count(&self) -> u32 {
        self.atlas.layout().layer_count()
    }

    /// The bytes of texture memory the atlas uses, counting growth that is not yet sent.
    pub fn byte_size(&self) -> u64 {
        self.atlas.byte_size()
    }

    /// The testing limit on how many glyphs the atlas may hold, or `None` when it has no limit.
    pub const fn glyph_limit(&self) -> Option<u32> {
        self.atlas.budget().maximum_glyphs
    }

    /// The largest width or height of one atlas layer, in pixels.
    pub const fn maximum_layer_dimension(&self) -> u32 {
        self.atlas.limits().maximum_dimension
    }

    /// Whether the atlas has run out of room: an add failed with the atlas full.
    pub fn is_full(&self) -> bool {
        self.full_warning_logged
    }
}

/// The atlas of every loaded font.
#[derive(Resource, Default, Debug)]
pub struct FontAtlases {
    atlases: HashMap<GridFont, FontAtlas>,
    records_uploads: bool,
}

impl FontAtlases {
    pub(crate) fn insert(&mut self, font: GridFont, mut atlas: FontAtlas) {
        atlas.set_recording_uploads(self.records_uploads);
        self.atlases.insert(font, atlas);
    }

    /// Turns the recording of glyph writes on or off for every atlas, including ones added later.
    /// It is on only when a render app will take them. Turning it off discards queued writes.
    pub(crate) fn set_recording_uploads(&mut self, records_uploads: bool) {
        self.records_uploads = records_uploads;
        for atlas in self.atlases.values_mut() {
            atlas.set_recording_uploads(records_uploads);
        }
    }

    /// The atlas of `font` for reading, or `None` if the font failed to load.
    pub fn get(&self, font: &GridFont) -> Option<&FontAtlas> {
        self.atlases.get(font)
    }

    /// The atlas of `font`, or `None` if the font failed to load.
    pub(crate) fn get_mut(&mut self, font: &GridFont) -> Option<&mut FontAtlas> {
        self.atlases.get_mut(font)
    }

    /// Every font that has an atlas, with that atlas, in no particular order.
    #[cfg(feature = "input_driver")]
    pub fn iter(&self) -> impl Iterator<Item = (&GridFont, &FontAtlas)> {
        self.atlases.iter()
    }

    /// Every pending glyph write of every font, emptying the lists.
    pub(crate) fn take_uploads(&mut self) -> Vec<GlyphUpload> {
        self.atlases
            .values_mut()
            .flat_map(FontAtlas::take_uploads)
            .collect()
    }

    fn any_grown(&self) -> bool {
        self.atlases.values().any(|atlas| atlas.grew)
    }
}

/// Whether some atlas grew and still needs its texture resized.
pub(super) fn any_atlas_grew(font_atlases: Res<FontAtlases>) -> bool {
    font_atlases.any_grown()
}

/// A resized atlas could not be put in place.
#[derive(Debug)]
enum AtlasResizeError {
    ImageNotReplaced { reason: String },
    MaterialMissing,
}

impl std::fmt::Display for AtlasResizeError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ImageNotReplaced { reason } => {
                write!(formatter, "cannot replace the grown atlas image: {reason}")
            }
            Self::MaterialMissing => write!(
                formatter,
                "a grid material vanished while its atlas was being updated"
            ),
        }
    }
}

impl std::error::Error for AtlasResizeError {}

/// Replaces the image of every atlas that grew this frame, once, with a bigger one the GPU fills
/// from the old texture, and tells the grid materials and the glyph materials that use it the new
/// size.
///
/// Runs before the asset events are sent so the renderer sees the new image and the new material
/// settings in the same frame. The image keeps its handle, so grids keep their material.
///
/// # Errors
///
/// Returns an error when the atlas image cannot be replaced or a material disappears.
pub(super) fn resize_grown_atlases(
    mut font_atlases: ResMut<FontAtlases>,
    mut images: ResMut<Assets<Image>>,
    mut materials: ResMut<Assets<GridMaterial>>,
    mut glyph_materials: ResMut<Assets<GridGlyphMaterial>>,
) -> Result {
    for (font, font_atlas) in &mut font_atlases.atlases {
        let Some(resize) = font_atlas.take_resize() else {
            continue;
        };
        let layer_size = resize.layout.layer_size();
        info!(
            "font {}: atlas grew to {}x{} pixels in {} layers ({} glyph spots) on the GPU; \
             resize number {}",
            font.name(),
            layer_size.x,
            layer_size.y,
            resize.layout.layer_count(),
            resize.glyph_capacity,
            resize.resize_count
        );
        images
            .insert(&font_atlas.image, resize.image)
            .map_err(|error| AtlasResizeError::ImageNotReplaced {
                reason: error.to_string(),
            })?;
        let settings = GridMaterialSettings::new(&resize.layout, resize.glyph_capacity);
        update_material_settings(&mut materials, &font_atlas.image, settings)?;
        update_glyph_material_settings(&mut glyph_materials, &font_atlas.image, settings)?;
    }
    Ok(())
}

/// [`update_material_settings`] for the materials of glyphs that sit on cells.
fn update_glyph_material_settings(
    materials: &mut Assets<GridGlyphMaterial>,
    atlas: &Handle<Image>,
    settings: GridMaterialSettings,
) -> Result<(), AtlasResizeError> {
    let affected: Vec<AssetId<GridGlyphMaterial>> = materials
        .iter()
        .filter(|(_, material)| material.atlas == *atlas)
        .map(|(id, _)| id)
        .collect();
    for id in affected {
        let mut material = materials
            .get_mut(id)
            .ok_or(AtlasResizeError::MaterialMissing)?;
        material.settings = settings;
    }
    Ok(())
}

fn update_material_settings(
    materials: &mut Assets<GridMaterial>,
    atlas: &Handle<Image>,
    settings: GridMaterialSettings,
) -> Result<(), AtlasResizeError> {
    let affected: Vec<AssetId<GridMaterial>> = materials
        .iter()
        .filter(|(_, material)| material.atlas == *atlas)
        .map(|(id, _)| id)
        .collect();
    for id in affected {
        let mut material = materials
            .get_mut(id)
            .ok_or(AtlasResizeError::MaterialMissing)?;
        material.settings = settings;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicU32, AtomicUsize, Ordering},
    };

    use super::*;
    use crate::terminal::{
        font::{roomy_test_font_with_atlas, test_font_with_atlas, test_generated_font_with_atlas},
        glyph_generator::{GlyphGenerator, GlyphPixels},
    };

    const SLOTS: [Option<char>; 8] = [
        Some('a'),
        Some('b'),
        Some('c'),
        Some('d'),
        Some('e'),
        Some('f'),
        Some('g'),
        Some('?'),
    ];

    /// Four 2x2 glyphs per row, up to four rows per layer, and two layers.
    fn small_limits() -> crate::terminal::atlas::AtlasLimits {
        crate::terminal::atlas::AtlasLimits {
            maximum_dimension: 8,
            maximum_layers: 2,
        }
    }

    fn font_and_atlas(maximum_glyphs: Option<u32>) -> (LoadedFont, FontAtlas) {
        let (font, mut atlas) = test_font_with_atlas(
            UVec2::new(2, 2),
            &SLOTS,
            '?',
            small_limits(),
            maximum_glyphs,
        );
        atlas.records_uploads = true;
        // Most tests count only the writes of glyphs they add themselves.
        atlas.take_uploads();
        (font, atlas)
    }

    #[test]
    fn the_fallback_glyph_is_spot_zero_and_missing_characters_use_it() {
        let (font, mut atlas) = font_and_atlas(None);
        assert_eq!(atlas.glyph_count(), 1);
        assert_eq!(atlas.spot_for_character(&font, '?'), 0);
        assert_eq!(atlas.spot_for_character(&font, 'z'), 0);
        assert_eq!(atlas.glyph_count(), 1);
    }

    #[test]
    fn spots_go_out_in_first_use_order() {
        let (font, mut atlas) = font_and_atlas(None);
        assert_eq!(atlas.spot_for_character(&font, 'c'), 1);
        assert_eq!(atlas.spot_for_character(&font, 'a'), 2);
        assert_eq!(atlas.spot_for_character(&font, 'b'), 3);
    }

    #[test]
    fn the_same_character_twice_gets_one_spot() {
        let (font, mut atlas) = font_and_atlas(None);
        let first = atlas.spot_for_character(&font, 'b');
        assert_eq!(atlas.spot_for_character(&font, 'b'), first);
        assert_eq!(atlas.glyph_count(), 2);
        assert_eq!(atlas.pending_uploads.len(), 1);
    }

    #[test]
    fn a_full_atlas_gives_the_fallback_spot_and_warns_once() {
        let (font, mut atlas) = font_and_atlas(Some(2));
        assert_eq!(atlas.spot_for_character(&font, 'a'), 1);
        assert!(!atlas.full_warning_logged);
        assert_eq!(atlas.spot_for_character(&font, 'b'), 0);
        assert!(atlas.full_warning_logged);
        assert_eq!(atlas.spot_for_character(&font, 'c'), 0);
        assert_eq!(atlas.glyph_count(), 2);
        assert!(!atlas.should_warn_once(&AddGlyphError::AtlasFull));
    }

    #[test]
    fn the_first_warning_request_per_cause_wins() {
        let (_, mut atlas) = font_and_atlas(None);
        let broken = AddGlyphError::WrongPixelLength {
            expected: 16,
            actual: 0,
        };
        assert!(atlas.should_warn_once(&broken));
        assert!(!atlas.should_warn_once(&broken));
        assert!(atlas.should_warn_once(&AddGlyphError::AtlasFull));
        assert!(!atlas.should_warn_once(&AddGlyphError::AtlasFull));
    }

    #[test]
    fn broken_glyph_data_does_not_hide_the_full_atlas_warning() {
        let (font, mut atlas) = font_and_atlas(Some(2));
        let slot_without_pixels = 99;
        assert_eq!(atlas.spot_for_slot(slot_without_pixels), 0);
        assert!(atlas.broken_glyph_warning_logged);
        assert!(!atlas.full_warning_logged);
        atlas.spot_for_character(&font, 'a');
        atlas.spot_for_character(&font, 'b');
        assert!(atlas.full_warning_logged);
    }

    #[test]
    fn a_failed_add_is_remembered_as_the_fallback_spot() {
        let (font, mut atlas) = font_and_atlas(Some(2));
        atlas.spot_for_character(&font, 'a');
        assert_eq!(atlas.spot_for_character(&font, 'b'), 0);
        assert_eq!(atlas.spot_by_key.get(&GlyphKey::SheetSlot(1)), Some(&0));
        assert_eq!(atlas.spot_for_character(&font, 'b'), 0);
        assert_eq!(atlas.spot_for_character(&font, 'a'), 1);
    }

    #[test]
    fn writes_are_recorded_only_when_a_render_app_takes_them() {
        let (font, mut atlas) = font_and_atlas(None);
        atlas.records_uploads = false;
        atlas.spot_for_character(&font, 'a');
        assert!(atlas.pending_uploads.is_empty());
        assert_eq!(atlas.glyph_count(), 2);
    }

    #[test]
    fn the_recording_switch_reaches_atlases_added_later() {
        let (_, atlas) = font_and_atlas(None);
        let mut font_atlases = FontAtlases::default();
        font_atlases.set_recording_uploads(true);
        font_atlases.insert(GridFont::SAIKSISTT_8X8, atlas);
        let stored = font_atlases.get_mut(&GridFont::SAIKSISTT_8X8).unwrap();
        assert!(stored.records_uploads);
        font_atlases.set_recording_uploads(false);
        let stored = font_atlases.get_mut(&GridFont::SAIKSISTT_8X8).unwrap();
        assert!(!stored.records_uploads);
    }

    #[test]
    fn pending_writes_know_their_rectangle_and_target_texture() {
        let (font, mut atlas) = font_and_atlas(None);
        atlas.spot_for_character(&font, 'a');
        atlas.spot_for_character(&font, 'b');
        let uploads = atlas.take_uploads();
        assert_eq!(uploads.len(), 2);
        let second = &uploads[1];
        assert_eq!(second.origin, UVec2::new(4, 0));
        assert_eq!(second.layer, 0);
        assert_eq!(second.size, UVec2::new(2, 2));
        assert_eq!(second.pixels, vec![2; 16]);
        assert_eq!(
            second.target,
            TextureSize {
                width: 8,
                height: 2,
                layers: 2
            }
        );
        assert_eq!(second.image, atlas.image().id());
        assert!(atlas.take_uploads().is_empty());
    }

    #[test]
    fn growth_records_the_growing_glyphs_upload_with_the_grown_target() {
        let (font, mut atlas) = font_and_atlas(None);
        for character in ['a', 'b', 'c'] {
            atlas.spot_for_character(&font, character);
        }
        assert!(!atlas.grew);
        atlas.take_uploads();

        // The fifth glyph needs a second row.
        assert_eq!(atlas.spot_for_character(&font, 'd'), 4);
        assert!(atlas.grew);
        let uploads = atlas.take_uploads();
        assert_eq!(uploads.len(), 1);
        assert_eq!(uploads[0].origin, UVec2::new(0, 2));
        assert_eq!(
            uploads[0].target,
            TextureSize {
                width: 8,
                height: 4,
                layers: 2
            }
        );
    }

    #[test]
    fn pending_uploads_survive_taking_the_resize() {
        let (font, mut atlas) = font_and_atlas(None);
        for character in ['a', 'b', 'c', 'd'] {
            atlas.spot_for_character(&font, character);
        }
        let resize = atlas.take_resize().expect("the atlas grew");
        assert_eq!(atlas.pending_uploads.len(), 4);
        assert_eq!(resize.layout.rows_per_layer(), 2);
        assert_eq!(resize.glyph_capacity, 8);
        assert_eq!(resize.resize_count, 1);
        assert!(atlas.take_resize().is_none());
    }

    #[test]
    fn the_sent_layout_changes_only_when_the_resize_is_taken() {
        let (font, mut atlas) = font_and_atlas(None);
        let old_layout = *atlas.layout();
        for character in ['a', 'b', 'c', 'd'] {
            atlas.spot_for_character(&font, character);
        }
        assert_eq!(*atlas.layout(), old_layout);
        assert_eq!(atlas.glyph_capacity(), 4);

        let resize = atlas.take_resize().expect("the atlas grew");
        assert_eq!(*atlas.layout(), resize.layout);
        assert_eq!(atlas.glyph_capacity(), 8);
    }

    #[test]
    fn the_resized_image_is_data_less_and_copies_the_old_texture() {
        let (font, mut atlas) = font_and_atlas(None);
        for character in ['a', 'b', 'c', 'd'] {
            atlas.spot_for_character(&font, character);
        }
        let resize = atlas.take_resize().expect("the atlas grew");
        assert!(resize.image.data.is_none());
        assert!(resize.image.copy_on_resize);
        let size = resize.image.texture_descriptor.size;
        assert_eq!((size.width, size.height), (8, 4));
        assert_eq!(size.depth_or_array_layers, 2);
    }

    #[test]
    fn the_fallback_upload_is_queued_only_when_recording() {
        let (_, atlas) = test_font_with_atlas(UVec2::new(2, 2), &SLOTS, '?', small_limits(), None);
        let mut recording = FontAtlases::default();
        recording.set_recording_uploads(true);
        recording.insert(GridFont::SAIKSISTT_8X8, atlas);
        let uploads = recording.take_uploads();
        assert_eq!(uploads.len(), 1);
        assert_eq!(uploads[0].origin, UVec2::ZERO);
        assert_eq!(uploads[0].pixels, vec![8; 16]);

        let (_, atlas) = test_font_with_atlas(UVec2::new(2, 2), &SLOTS, '?', small_limits(), None);
        let mut silent = FontAtlases::default();
        silent.insert(GridFont::SAIKSISTT_8X8, atlas);
        assert!(silent.take_uploads().is_empty());
    }

    #[test]
    fn a_failed_add_does_not_take_a_spot() {
        let (font, mut atlas) = font_and_atlas(None);
        let slot_without_pixels = 99;
        assert_eq!(atlas.spot_for_slot(slot_without_pixels), 0);
        assert_eq!(atlas.glyph_count(), 1);
        assert_eq!(atlas.key_by_spot, vec![GlyphKey::SheetSlot(7)]);
        assert_eq!(atlas.spot_for_character(&font, 'a'), 1);
        assert_eq!(
            atlas.key_by_spot,
            vec![GlyphKey::SheetSlot(7), GlyphKey::SheetSlot(0)]
        );
    }

    /// Draws 'x', 'y', and 'z' as solid glyphs of 200, 201, and 202 and counts every call.
    #[derive(Default)]
    struct TestGenerator {
        calls: AtomicU32,
    }

    impl TestGenerator {
        fn call_count(&self) -> u32 {
            self.calls.load(Ordering::SeqCst)
        }
    }

    impl GlyphGenerator for TestGenerator {
        fn draw_glyph(&self, character: char, pixels: &mut GlyphPixels) -> bool {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let value = match character {
                'x' => 200,
                'y' => 201,
                'z' => 202,
                _ => return false,
            };
            pixels.rgba_bytes_mut().fill(value);
            true
        }
    }

    fn generated_font_and_atlas(
        maximum_glyphs: Option<u32>,
    ) -> (LoadedFont, FontAtlas, Arc<TestGenerator>) {
        let generator = Arc::new(TestGenerator::default());
        let (font, mut atlas) = test_generated_font_with_atlas(
            UVec2::new(2, 2),
            &SLOTS,
            generator.clone(),
            small_limits(),
            maximum_glyphs,
        );
        atlas.records_uploads = true;
        atlas.take_uploads();
        (font, atlas, generator)
    }

    #[test]
    fn a_generated_glyph_is_added_once_and_the_generator_is_not_asked_again() {
        let (font, mut atlas, generator) = generated_font_and_atlas(None);
        let baseline = generator.call_count();
        assert_eq!(atlas.spot_for_character(&font, 'x'), 1);
        assert_eq!(atlas.spot_for_character(&font, 'x'), 1);
        assert_eq!(generator.call_count() - baseline, 1);
        assert_eq!(atlas.glyph_count(), 2);
        assert_eq!(atlas.pending_uploads.len(), 1);
        assert_eq!(atlas.pending_uploads[0].pixels, vec![200; 16]);
    }

    #[test]
    fn a_declined_character_uses_the_donor_slot_and_an_unknown_one_the_fallback() {
        let (font, mut atlas, generator) = generated_font_and_atlas(None);
        let baseline = generator.call_count();
        assert_eq!(atlas.spot_for_character(&font, 'a'), 1);
        assert_eq!(atlas.spot_for_character(&font, 'a'), 1);
        assert_eq!(generator.call_count() - baseline, 1);
        assert_eq!(atlas.spot_for_character(&font, 'q'), 0);
        assert_eq!(atlas.spot_for_character(&font, 'q'), 0);
        assert_eq!(generator.call_count() - baseline, 2);
        assert_eq!(atlas.glyph_count(), 2);
        assert_eq!(atlas.pending_uploads[0].pixels, vec![1; 16]);
    }

    /// Draws '中' with value 10 in the left half of its canvas and 20 in the right half, and counts
    /// every call. Other characters are declined.
    #[derive(Default)]
    struct WideGenerator {
        calls: AtomicU32,
    }

    impl GlyphGenerator for WideGenerator {
        fn draw_glyph(&self, character: char, pixels: &mut GlyphPixels) -> bool {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if character != '中' {
                return false;
            }
            let width = pixels.size().x as usize;
            for (index, pixel) in pixels.rgba_bytes_mut().chunks_mut(4).enumerate() {
                pixel.fill(if index % width < width / 2 { 10 } else { 20 });
            }
            true
        }
    }

    fn wide_font_and_atlas() -> (LoadedFont, FontAtlas, Arc<WideGenerator>) {
        let generator = Arc::new(WideGenerator::default());
        let (font, mut atlas) = test_generated_font_with_atlas(
            UVec2::new(2, 2),
            &SLOTS,
            generator.clone(),
            small_limits(),
            None,
        );
        atlas.records_uploads = true;
        atlas.take_uploads();
        (font, atlas, generator)
    }

    #[test]
    fn split_halves_cuts_each_row_in_two() {
        let doubled: Vec<u8> = (0..16).collect();
        // A 1x2 cell: the doubled drawing is 2 pixels (8 bytes) wide and 2 rows tall.
        let (left, right) = split_halves(&doubled, UVec2::new(1, 2));
        // Rows of 8 bytes: the first 4 bytes of each row are the left half.
        assert_eq!(left, [0, 1, 2, 3, 8, 9, 10, 11]);
        assert_eq!(right, [4, 5, 6, 7, 12, 13, 14, 15]);
    }

    #[test]
    fn the_halves_of_a_wide_glyph_get_two_spots_from_one_drawing() {
        let (font, mut atlas, generator) = wide_font_and_atlas();
        let baseline = generator.calls.load(Ordering::SeqCst);
        let left = atlas.spot_for_half(&font, '中', GlyphHalf::Left);
        let right = atlas.spot_for_half(&font, '中', GlyphHalf::Right);
        assert_eq!((left, right), (1, 2));
        assert_eq!(atlas.spot_for_half(&font, '中', GlyphHalf::Left), 1);
        assert_eq!(atlas.spot_for_half(&font, '中', GlyphHalf::Right), 2);
        assert_eq!(generator.calls.load(Ordering::SeqCst) - baseline, 1);
        assert_eq!(atlas.pending_uploads.len(), 2);
        assert_eq!(atlas.pending_uploads[0].pixels, vec![10; 16]);
        assert_eq!(atlas.pending_uploads[1].pixels, vec![20; 16]);
        assert_eq!(
            atlas.key_by_spot[1..],
            [
                GlyphKey::Generated('中', GlyphHalf::Left),
                GlyphKey::Generated('中', GlyphHalf::Right)
            ]
        );
    }

    #[test]
    fn halves_are_all_or_nothing_when_the_atlas_has_room_for_only_one_spot() {
        let generator = Arc::new(WideGenerator::default());
        // The fallback glyph takes spot 0, so only one more glyph fits.
        let (font, mut atlas) = test_generated_font_with_atlas(
            UVec2::new(2, 2),
            &SLOTS,
            generator.clone(),
            small_limits(),
            Some(2),
        );
        let left = atlas.spot_for_half(&font, '中', GlyphHalf::Left);
        // No half was added; the left half is the whole glyph in the one free spot.
        assert_eq!(atlas.glyph_count(), 2);
        assert_eq!(left, atlas.spot_for_character(&font, '中'));
        assert!(
            !atlas
                .spot_by_key
                .contains_key(&GlyphKey::Generated('中', GlyphHalf::Left))
        );
        assert!(
            !atlas
                .spot_by_key
                .contains_key(&GlyphKey::Generated('中', GlyphHalf::Right))
        );
        // The right half is the blank spot, and the failed pair is not tried again.
        let blank = atlas.spot_for_character(&font, ' ');
        assert_eq!(atlas.spot_for_half(&font, '中', GlyphHalf::Right), blank);
        assert_eq!(atlas.glyph_count(), 2);
    }

    #[test]
    fn a_whole_glyph_and_its_halves_are_different_spots() {
        let (font, mut atlas, _generator) = wide_font_and_atlas();
        let whole = atlas.spot_for_half(&font, '中', GlyphHalf::Whole);
        let left = atlas.spot_for_half(&font, '中', GlyphHalf::Left);
        assert_eq!(whole, atlas.spot_for_character(&font, '中'));
        assert_ne!(whole, left);
    }

    #[test]
    fn a_declined_wide_character_draws_whole_on_the_left_and_blank_on_the_right() {
        let (font, mut atlas, generator) = wide_font_and_atlas();
        let baseline = generator.calls.load(Ordering::SeqCst);
        let left = atlas.spot_for_half(&font, 'a', GlyphHalf::Left);
        assert_eq!(left, atlas.spot_for_character(&font, 'a'));
        atlas.spot_for_half(&font, 'a', GlyphHalf::Right);
        atlas.spot_for_half(&font, 'a', GlyphHalf::Left);
        // One wide ask, one whole ask, and one ask for the space; none repeated.
        assert!(generator.calls.load(Ordering::SeqCst) - baseline <= 3);
    }

    #[test]
    fn a_font_without_a_generator_has_no_halves() {
        let (font, mut atlas) = roomy_test_font_with_atlas(&[Some('a'), Some('?')], '?');
        let whole = atlas.spot_for_character(&font, 'a');
        assert_eq!(atlas.spot_for_half(&font, 'a', GlyphHalf::Left), whole);
        let blank = atlas.spot_for_character(&font, ' ');
        assert_eq!(atlas.spot_for_half(&font, 'a', GlyphHalf::Right), blank);
    }

    /// Draws 'x' as a solid glyph, panics on 'p', declines everything else, and counts calls.
    #[derive(Default)]
    struct PanickingGenerator {
        calls: AtomicUsize,
    }

    impl GlyphGenerator for PanickingGenerator {
        fn draw_glyph(&self, character: char, pixels: &mut GlyphPixels) -> bool {
            self.calls.fetch_add(1, Ordering::SeqCst);
            match character {
                'p' | '?' => panic!("test generator panics on purpose"),
                'x' => {
                    pixels.rgba_bytes_mut().fill(200);
                    true
                }
                _ => false,
            }
        }
    }

    #[test]
    fn a_panicking_generator_declines_the_character_and_is_not_asked_again() {
        let generator = Arc::new(PanickingGenerator::default());
        let (font, mut atlas) = test_generated_font_with_atlas(
            UVec2::new(2, 2),
            &SLOTS,
            generator.clone(),
            small_limits(),
            None,
        );
        let baseline = generator.calls.load(Ordering::SeqCst);
        // 'p' has no sheet slot either, so a declined 'p' falls back to spot 0.
        assert_eq!(atlas.spot_for_character(&font, 'p'), 0);
        assert_eq!(atlas.spot_for_character(&font, 'p'), 0);
        assert_eq!(generator.calls.load(Ordering::SeqCst) - baseline, 1);
        assert_eq!(atlas.spot_for_character(&font, 'x'), 1);
        assert_eq!(atlas.spot_for_character(&font, 'x'), 1);
        assert_eq!(generator.calls.load(Ordering::SeqCst) - baseline, 2);
    }

    #[test]
    fn a_panicking_fallback_character_is_not_asked_again_after_construction() {
        let generator = Arc::new(PanickingGenerator::default());
        let (font, mut atlas) = test_generated_font_with_atlas(
            UVec2::new(2, 2),
            &SLOTS,
            generator.clone(),
            small_limits(),
            None,
        );
        let baseline = generator.calls.load(Ordering::SeqCst);
        assert_eq!(baseline, 1);
        assert_eq!(atlas.spot_for_character(&font, '?'), 0);
        assert_eq!(generator.calls.load(Ordering::SeqCst), baseline);
    }

    #[test]
    fn a_full_atlas_gives_new_generated_characters_the_fallback_spot() {
        let (font, mut atlas, _) = generated_font_and_atlas(Some(2));
        assert!(!atlas.is_full());
        assert_eq!(atlas.spot_for_character(&font, 'x'), 1);
        assert!(!atlas.is_full());
        assert_eq!(atlas.spot_for_character(&font, 'y'), 0);
        assert!(atlas.is_full());
        assert_eq!(atlas.spot_for_character(&font, 'x'), 1);
        assert_eq!(atlas.glyph_count(), 2);
    }

    #[test]
    fn a_font_atlas_reports_its_size_and_layers() {
        let (_, atlas, _) = generated_font_and_atlas(None);
        assert_eq!(atlas.layer_count(), 1);
        assert_eq!(atlas.byte_size(), atlas.layout().byte_size());
        let mut font_atlases = FontAtlases::default();
        font_atlases.insert(GridFont::SAIKSISTT_8X8, atlas);
        assert!(font_atlases.get(&GridFont::SAIKSISTT_8X8).is_some());
        assert!(font_atlases.get(&GridFont::SAIKSISTT_8X16).is_none());
    }
}
