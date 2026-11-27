//! The glyph atlas of every font, filled on demand.
//!
//! A font starts with only its fallback glyph in the atlas. A glyph is cut from the font's sheet
//! pixels and added the first time a grid draws it, and the atlas grows when it runs out of room.
//! Cell data holds atlas spots, not sheet slots; a spot never moves once handed out.
//!
//! New glyphs reach the GPU as small writes ([`GlyphUpload`]). When the atlas grows, the whole
//! texture is rebuilt once per frame from the font's sheet copy and the list of glyph keys in each
//! spot, keeping the same image handle, and every material that uses it learns the new size. No
//! packed copy of the atlas stays in memory: each rebuilt buffer moves into the image, which the
//! main world frees after the upload.
//!
//! A glyph key is either a sheet slot or, for a generated font, a character its generator draws.
//! The generator is asked once per new character; a rebuild asks it again for every generated
//! glyph, which is why it must be deterministic. No copy of generated pixels is kept.

use std::{
    collections::{HashMap, HashSet},
    fmt,
};

use bevy::prelude::*;

use super::{
    atlas::{AtlasLayout, AtlasPosition, atlas_image},
    atlas_upload::{GlyphUpload, TextureSize},
    font::{GridFont, LoadedFont},
    glyph_generator::SharedGenerator,
    grid_material::{GridMaterial, GridMaterialSettings},
    growing_atlas::{AddGlyphError, GrowingAtlas},
};

const BYTES_PER_PIXEL: usize = 4;

/// What fills one atlas spot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum GlyphKey {
    /// The glyph in this slot of the font's sheet copy.
    SheetSlot(u32),
    /// The glyph the font's generator draws for this character.
    Generated(char),
}

/// The atlas texture after growth, ready to replace the old one.
pub(crate) struct AtlasRebuild {
    pub(crate) image: Image,
    pub(crate) layout: AtlasLayout,
    pub(crate) glyph_capacity: u32,
    pub(crate) rebuild_count: u32,
}

/// One font's atlas: the glyphs added so far, the sheet's glyph pixels they come from, and the
/// writes the GPU still needs.
#[derive(Debug)]
pub(crate) struct FontAtlas {
    font_name: String,
    atlas: GrowingAtlas,
    sent_layout: AtlasLayout,
    // One RGBA glyph per sheet slot, stacked in slot order.
    slot_pixels: Vec<u8>,
    glyph_bytes: usize,
    spot_by_key: HashMap<GlyphKey, u32>,
    // The key held by each spot, in spot order.
    key_by_spot: Vec<GlyphKey>,
    generator: Option<SharedGenerator>,
    // Characters the generator declined, so they are not offered to it again.
    declined_characters: HashSet<char>,
    fallback_spot: u32,
    image: Handle<Image>,
    pending_uploads: Vec<GlyphUpload>,
    grew: bool,
    // Set when a rebuild ran out of memory. The GPU texture stays as it was, so the atlas takes
    // no more glyphs and is not rebuilt again, which also keeps the error from repeating.
    rebuild_failed: bool,
    // Without a render app nothing takes the writes, so recording them would only hold memory.
    records_uploads: bool,
    full_warning_logged: bool,
    broken_glyph_warning_logged: bool,
    generator_declined_warning_logged: bool,
    rebuild_count: u32,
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

/// The memory for an atlas texture could not be allocated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TextureAllocationError {
    byte_count: u64,
}

impl fmt::Display for TextureAllocationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "not enough memory for an atlas texture of {} bytes",
            self.byte_count
        )
    }
}

impl std::error::Error for TextureAllocationError {}

/// Why a font's atlas texture could not be built.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FontAtlasError {
    /// A glyph could not be taken from the sheet or given a spot.
    Glyph(AddGlyphError),
    /// There is no memory for the texture.
    Allocation(TextureAllocationError),
}

impl fmt::Display for FontAtlasError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Glyph(error) => error.fmt(formatter),
            Self::Allocation(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for FontAtlasError {}

impl From<AddGlyphError> for FontAtlasError {
    fn from(error: AddGlyphError) -> Self {
        Self::Glyph(error)
    }
}

impl From<TextureAllocationError> for FontAtlasError {
    fn from(error: TextureAllocationError) -> Self {
        Self::Allocation(error)
    }
}

fn glyph_byte_count(layout: &AtlasLayout) -> usize {
    let cell_size = layout.cell_size();
    cell_size.x as usize * cell_size.y as usize * BYTES_PER_PIXEL
}

/// A zeroed (transparent) buffer of exactly `byte_count` bytes, or an error instead of an abort
/// when the memory is not there.
fn allocate_zeroed(byte_count: u64) -> Result<Vec<u8>, TextureAllocationError> {
    let error = TextureAllocationError { byte_count };
    let length = usize::try_from(byte_count).map_err(|_| error)?;
    let mut buffer = Vec::new();
    buffer.try_reserve_exact(length).map_err(|_| error)?;
    buffer.resize(length, 0);
    Ok(buffer)
}

/// Copies one glyph into the packed buffer, row by row. The position must come from `layout`
/// and the glyph must be one full cell.
fn place_glyph(buffer: &mut [u8], layout: &AtlasLayout, position: AtlasPosition, glyph: &[u8]) {
    let cell_row_bytes = layout.cell_size().x as usize * BYTES_PER_PIXEL;
    let layer_size = layout.layer_size();
    let layer_row_bytes = layer_size.x as usize * BYTES_PER_PIXEL;
    let layer_start = position.layer as usize * layer_row_bytes * layer_size.y as usize;
    for (row, source_row) in glyph.chunks_exact(cell_row_bytes).enumerate() {
        let pixel_y = position.pixel_origin.y as usize + row;
        let start = layer_start
            + pixel_y * layer_row_bytes
            + position.pixel_origin.x as usize * BYTES_PER_PIXEL;
        buffer[start..start + cell_row_bytes].copy_from_slice(source_row);
    }
}

/// A packed atlas buffer, and whether the generator declined a glyph it drew before.
struct AtlasPixels {
    buffer: Vec<u8>,
    generator_declined: bool,
}

/// The packed atlas pixels (`layout.byte_size()` bytes): the glyph of `key_by_spot[spot]` at each
/// spot, and transparent pixels elsewhere. A generated glyph the generator now declines stays
/// transparent.
fn build_atlas_pixels(
    layout: &AtlasLayout,
    slot_pixels: &[u8],
    key_by_spot: &[GlyphKey],
    generator: Option<&SharedGenerator>,
) -> Result<AtlasPixels, FontAtlasError> {
    let glyph_bytes = glyph_byte_count(layout);
    let mut buffer = allocate_zeroed(layout.byte_size())?;
    let mut generator_declined = false;
    for (spot, key) in (0_u32..).zip(key_by_spot) {
        let position = layout.position(spot);
        match key {
            GlyphKey::SheetSlot(slot) => {
                let glyph = cut_glyph(slot_pixels, glyph_bytes, *slot)?;
                place_glyph(&mut buffer, layout, position, glyph);
            }
            GlyphKey::Generated(character) => {
                let drawn =
                    generator.and_then(|generator| generator.draw(*character, layout.cell_size()));
                match drawn {
                    Some(glyph) => place_glyph(&mut buffer, layout, position, &glyph),
                    None => generator_declined = true,
                }
            }
        }
    }
    Ok(AtlasPixels {
        buffer,
        generator_declined,
    })
}

/// The key of the fallback glyph: the generator's drawing of `character` if it has one, else the
/// font's fallback slot.
fn fallback_key(
    generator: Option<&SharedGenerator>,
    cell_size: UVec2,
    character: char,
    slot: u32,
) -> GlyphKey {
    let drawn = generator.is_some_and(|generator| generator.draw(character, cell_size).is_some());
    if drawn {
        GlyphKey::Generated(character)
    } else {
        GlyphKey::SheetSlot(slot)
    }
}

impl FontAtlas {
    /// Starts the atlas of `font_name` with only the fallback glyph, as spot 0, and adds its
    /// texture to `images`. The fallback glyph is `generator`'s drawing of `fallback_character`
    /// if it draws one, else the glyph in `fallback_slot`.
    ///
    /// # Errors
    ///
    /// Returns an error when the fallback glyph comes from the sheet and the sheet has no glyph
    /// for `fallback_slot`, or the atlas cannot hold even one glyph.
    pub(crate) fn new(
        font_name: &str,
        slot_pixels: Vec<u8>,
        fallback: (char, u32),
        generator: Option<SharedGenerator>,
        mut atlas: GrowingAtlas,
        images: &mut Assets<Image>,
    ) -> Result<Self, FontAtlasError> {
        let (fallback_character, fallback_slot) = fallback;
        let glyph_bytes = glyph_byte_count(atlas.layout());
        let cell_size = atlas.layout().cell_size();
        let fallback_key = fallback_key(
            generator.as_ref(),
            cell_size,
            fallback_character,
            fallback_slot,
        );
        if let GlyphKey::SheetSlot(slot) = fallback_key {
            cut_glyph(&slot_pixels, glyph_bytes, slot)?;
        }
        let fallback_spot = atlas.add_glyph()?.glyph_index;
        let key_by_spot = vec![fallback_key];
        let built = build_atlas_pixels(
            atlas.layout(),
            &slot_pixels,
            &key_by_spot,
            generator.as_ref(),
        )?;
        let image = images.add(atlas_image(atlas.layout(), built.buffer));
        let sent_layout = *atlas.layout();
        Ok(Self {
            font_name: font_name.to_owned(),
            atlas,
            sent_layout,
            slot_pixels,
            glyph_bytes,
            spot_by_key: HashMap::from([(fallback_key, fallback_spot)]),
            key_by_spot,
            generator,
            declined_characters: HashSet::new(),
            fallback_spot,
            image,
            pending_uploads: Vec::new(),
            grew: false,
            rebuild_failed: false,
            records_uploads: false,
            full_warning_logged: false,
            broken_glyph_warning_logged: false,
            generator_declined_warning_logged: false,
            rebuild_count: 0,
        })
    }

    /// The atlas texture. The handle stays the same when the atlas grows.
    pub(crate) fn image(&self) -> &Handle<Image> {
        &self.image
    }

    /// How the glyphs are arranged in the last texture sent to the renderer. After growth this
    /// stays the old layout until the rebuild is taken, because a material must describe the
    /// texture the GPU really has.
    pub(crate) fn layout(&self) -> &AtlasLayout {
        &self.sent_layout
    }

    /// The glyphs the last sent texture has room for. Spots past the glyphs added so far are
    /// transparent.
    pub(crate) fn glyph_capacity(&self) -> u32 {
        capacity_of(&self.sent_layout)
    }

    /// The glyphs added so far.
    pub(crate) fn glyph_count(&self) -> u32 {
        self.atlas.glyph_count()
    }

    /// The atlas spot that draws `character`, adding its glyph on first use.
    ///
    /// A character the font lacks draws the fallback glyph. When the atlas is full, or the
    /// glyph's data is broken, the fallback spot is returned too, and each cause is logged once
    /// per font.
    ///
    /// A generated font asks its generator first. A character the generator draws gets its glyph
    /// from it; any other character is looked up in the font's sheet copy.
    pub(crate) fn spot_for_character(&mut self, font: &LoadedFont, character: char) -> u32 {
        if let Some(spot) = self.generated_spot(character) {
            return spot;
        }
        self.spot_for_slot(font.slot_for(character))
    }

    /// The spot of a glyph the generator draws for `character`, or `None` when the font has no
    /// generator or the generator declines the character.
    fn generated_spot(&mut self, character: char) -> Option<u32> {
        let generator = self.generator.as_ref()?;
        let key = GlyphKey::Generated(character);
        if let Some(spot) = self.spot_by_key.get(&key) {
            return Some(*spot);
        }
        if self.declined_characters.contains(&character) {
            return None;
        }
        let Some(pixels) = generator.draw(character, self.sent_cell_size()) else {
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
        match self.sheet_glyph_pixels(slot) {
            Ok(pixels) => self.spot_for_new_glyph(key, pixels),
            Err(error) => self.remember_fallback(key, &error),
        }
    }

    fn sheet_glyph_pixels(&self, slot: u32) -> Result<Vec<u8>, AddGlyphError> {
        self.check_can_add()?;
        Ok(cut_glyph(&self.slot_pixels, self.glyph_bytes, slot)?.to_vec())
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

    fn check_can_add(&self) -> Result<(), AddGlyphError> {
        if self.rebuild_failed {
            return Err(AddGlyphError::AtlasFull);
        }
        Ok(())
    }

    fn add_glyph(&mut self, key: GlyphKey, glyph_pixels: Vec<u8>) -> Result<u32, AddGlyphError> {
        self.check_can_add()?;
        let added = self.atlas.add_glyph()?;
        self.spot_by_key.insert(key, added.glyph_index);
        self.key_by_spot.push(key);
        self.grew |= added.grew;
        if self.records_uploads && added.glyph_index < self.glyph_capacity() {
            // Spots keep their position across growth, so the position is right for the sent
            // texture. Writes stay queued until a rebuild succeeds, in case it fails.
            self.pending_uploads.push(GlyphUpload {
                image: self.image.id(),
                target: TextureSize::of_layout(&self.sent_layout),
                layer: added.position.layer,
                origin: added.position.pixel_origin,
                size: self.sent_layout.cell_size(),
                pixels: glyph_pixels,
            });
        }
        Ok(added.glyph_index)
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

    /// The whole texture rebuilt from the sheet copy, if the atlas grew since the last call.
    ///
    /// # Errors
    ///
    /// Returns an error, once, when there is no memory for the texture. The atlas then stops
    /// growing and the old texture stays in use. Glyphs in spots past the old texture are
    /// dropped and draw the fallback glyph from then on, but cells that already hold one of
    /// those spots draw nothing, because the shader skips spots past the glyph capacity.
    fn take_rebuild(&mut self) -> Result<Option<AtlasRebuild>, FontAtlasError> {
        if !self.grew || self.rebuild_failed {
            return Ok(None);
        }
        let layout = *self.atlas.layout();
        let built = build_atlas_pixels(
            &layout,
            &self.slot_pixels,
            &self.key_by_spot,
            self.generator.as_ref(),
        )
        .inspect_err(|_| self.abandon_rebuild())?;
        if built.generator_declined {
            self.warn_generator_declined_once();
        }
        // The full texture already holds every queued glyph.
        self.pending_uploads.clear();
        self.grew = false;
        self.rebuild_count += 1;
        self.sent_layout = layout;
        Ok(Some(AtlasRebuild {
            image: atlas_image(&layout, built.buffer),
            layout,
            glyph_capacity: capacity_of(&layout),
            rebuild_count: self.rebuild_count,
        }))
    }

    /// Gives up on growing: keeps only the glyphs the sent texture has room for.
    fn abandon_rebuild(&mut self) {
        self.rebuild_failed = true;
        let sent_capacity = self.glyph_capacity() as usize;
        for key in self
            .key_by_spot
            .drain(sent_capacity.min(self.key_by_spot.len())..)
        {
            self.spot_by_key.insert(key, self.fallback_spot);
        }
    }

    fn warn_generator_declined_once(&mut self) {
        if std::mem::replace(&mut self.generator_declined_warning_logged, true) {
            return;
        }
        warn!(
            "font {}: its generator declined a glyph it drew before, so the glyph is blank; a \
             generator must draw the same characters every time",
            self.font_name
        );
    }

    /// The texture layers the atlas needs, counting growth that is not yet sent.
    pub(crate) fn layer_count(&self) -> u32 {
        self.atlas.layout().layer_count()
    }

    /// The bytes of texture memory the atlas uses, counting growth that is not yet sent.
    pub(crate) fn byte_size(&self) -> u64 {
        self.atlas.byte_size()
    }

    /// The testing cap on how many glyphs the atlas may hold, or `None` when it has no cap.
    pub(crate) const fn glyph_cap(&self) -> Option<u32> {
        self.atlas.budget().maximum_glyphs
    }

    /// The largest width or height of one atlas layer, in pixels.
    pub(crate) const fn maximum_layer_dimension(&self) -> u32 {
        self.atlas.limits().maximum_dimension
    }

    /// Whether the atlas has run out of room: an add failed with the atlas full, or a rebuild
    /// failed and the atlas stopped growing.
    pub(crate) fn is_full(&self) -> bool {
        self.full_warning_logged || self.rebuild_failed
    }
}

/// The atlas of every loaded font.
#[derive(Resource, Default, Debug)]
pub(crate) struct FontAtlases {
    atlases: HashMap<GridFont, FontAtlas>,
    records_uploads: bool,
}

impl FontAtlases {
    pub(crate) fn insert(&mut self, font: GridFont, mut atlas: FontAtlas) {
        atlas.records_uploads = self.records_uploads;
        self.atlases.insert(font, atlas);
    }

    /// Turns the recording of glyph writes on or off for every atlas, including ones added later.
    /// It is on only when a render app will take them.
    pub(crate) fn set_recording_uploads(&mut self, records_uploads: bool) {
        self.records_uploads = records_uploads;
        for atlas in self.atlases.values_mut() {
            atlas.records_uploads = records_uploads;
        }
    }

    /// The atlas of `font` for reading, or `None` if the font failed to load.
    pub(crate) fn get(&self, font: &GridFont) -> Option<&FontAtlas> {
        self.atlases.get(font)
    }

    /// The atlas of `font`, or `None` if the font failed to load.
    pub(crate) fn get_mut(&mut self, font: &GridFont) -> Option<&mut FontAtlas> {
        self.atlases.get_mut(font)
    }

    /// Every pending glyph write of every font, emptying the lists.
    pub(crate) fn take_uploads(&mut self) -> Vec<GlyphUpload> {
        self.atlases
            .values_mut()
            .flat_map(FontAtlas::take_uploads)
            .collect()
    }

    fn any_grown(&self) -> bool {
        self.atlases
            .values()
            .any(|atlas| atlas.grew && !atlas.rebuild_failed)
    }
}

/// Whether some atlas grew and still needs its texture rebuilt.
pub(super) fn any_atlas_grew(font_atlases: Res<FontAtlases>) -> bool {
    font_atlases.any_grown()
}

/// A rebuilt atlas could not be put in place.
#[derive(Debug)]
enum AtlasRebuildError {
    ImageNotReplaced { reason: String },
    MaterialMissing,
}

impl std::fmt::Display for AtlasRebuildError {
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

impl std::error::Error for AtlasRebuildError {}

/// Replaces the texture of every atlas that grew this frame, once, and tells the materials that
/// use it the new size.
///
/// Runs before the asset events are sent so the renderer sees the new image and the new material
/// settings in the same frame. The image keeps its handle, so grids keep their material.
///
/// # Errors
///
/// Returns an error when the atlas image cannot be replaced or a material disappears.
pub(super) fn rebuild_grown_atlases(
    mut font_atlases: ResMut<FontAtlases>,
    mut images: ResMut<Assets<Image>>,
    mut materials: ResMut<Assets<GridMaterial>>,
) -> Result {
    for (font, font_atlas) in &mut font_atlases.atlases {
        let rebuild = match font_atlas.take_rebuild() {
            Ok(Some(rebuild)) => rebuild,
            Ok(None) => continue,
            Err(error) => {
                // Running out of memory must not end the app; the atlas keeps its old texture.
                error!("font {}: {error}", font.name());
                continue;
            }
        };
        let layer_size = rebuild.layout.layer_size();
        info!(
            "font {}: atlas grew to {}x{} pixels in {} layers ({} glyph spots); full texture \
             rebuild number {}",
            font.name(),
            layer_size.x,
            layer_size.y,
            rebuild.layout.layer_count(),
            rebuild.glyph_capacity,
            rebuild.rebuild_count
        );
        images
            .insert(&font_atlas.image, rebuild.image)
            .map_err(|error| AtlasRebuildError::ImageNotReplaced {
                reason: error.to_string(),
            })?;
        let settings = GridMaterialSettings::new(&rebuild.layout, rebuild.glyph_capacity);
        update_material_settings(&mut materials, &font_atlas.image, settings)?;
    }
    Ok(())
}

fn update_material_settings(
    materials: &mut Assets<GridMaterial>,
    atlas: &Handle<Image>,
    settings: GridMaterialSettings,
) -> Result<(), AtlasRebuildError> {
    let affected: Vec<AssetId<GridMaterial>> = materials
        .iter()
        .filter(|(_, material)| material.atlas == *atlas)
        .map(|(id, _)| id)
        .collect();
    for id in affected {
        let mut material = materials
            .get_mut(id)
            .ok_or(AtlasRebuildError::MaterialMissing)?;
        material.settings = settings;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
    };

    use super::*;
    use crate::terminal::{
        font::{test_font_with_atlas, test_generated_font_with_atlas},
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
                layers: 1
            }
        );
        assert_eq!(second.image, atlas.image().id());
        assert!(atlas.take_uploads().is_empty());
    }

    #[test]
    fn growth_marks_the_font_grown_and_clears_pending_writes() {
        let (font, mut atlas) = font_and_atlas(None);
        for character in ['a', 'b', 'c'] {
            atlas.spot_for_character(&font, character);
        }
        assert_eq!(atlas.pending_uploads.len(), 3);
        assert!(!atlas.grew);

        // The fifth glyph needs a second row.
        assert_eq!(atlas.spot_for_character(&font, 'd'), 4);
        assert!(atlas.grew);
        assert_eq!(
            atlas.pending_uploads.len(),
            3,
            "spots past the sent capacity record no write"
        );

        atlas.spot_for_character(&font, 'e');
        assert_eq!(atlas.pending_uploads.len(), 3);

        let rebuild = take_grown_rebuild(&mut atlas);
        assert!(atlas.pending_uploads.is_empty());
        assert_eq!(rebuild.layout.rows_per_layer(), 2);
        assert_eq!(rebuild.glyph_capacity, 8);
        assert_eq!(rebuild.rebuild_count, 1);
        assert!(atlas.take_rebuild().unwrap().is_none());

        atlas.spot_for_character(&font, 'f');
        let uploads = atlas.take_uploads();
        assert_eq!(uploads.len(), 1);
        assert_eq!(uploads[0].target.height, 4);
    }

    #[test]
    fn the_sent_layout_changes_only_when_the_rebuild_is_taken() {
        let (font, mut atlas) = font_and_atlas(None);
        let old_layout = *atlas.layout();
        for character in ['a', 'b', 'c', 'd'] {
            atlas.spot_for_character(&font, character);
        }
        assert!(atlas.grew);
        assert_eq!(*atlas.layout(), old_layout);
        assert_eq!(atlas.glyph_capacity(), 4);

        let rebuild = take_grown_rebuild(&mut atlas);
        assert_ne!(*atlas.layout(), old_layout);
        assert_eq!(*atlas.layout(), rebuild.layout);
        assert_eq!(atlas.glyph_capacity(), 8);
    }

    #[test]
    fn the_rebuilt_texture_holds_every_added_glyph() {
        let (font, mut atlas) = font_and_atlas(None);
        for character in ['a', 'b', 'c', 'd', 'e'] {
            atlas.spot_for_character(&font, character);
        }
        let rebuild = take_grown_rebuild(&mut atlas);
        let data = rebuild.image.data.expect("the image has pixels");
        assert_eq!(data.len() as u64, rebuild.layout.byte_size());
        // Spot 5 ('e', slot 4, filled with 5) is the second glyph of the second row, which starts
        // at pixel row 2 of the 8 pixel wide layer.
        assert_eq!(data[(2 * 8 + 2) * BYTES_PER_PIXEL], 5);
        // Spot 0 is the fallback glyph, slot 7, filled with 8.
        assert_eq!(data[0], 8);
    }

    #[test]
    fn after_several_growths_every_spot_holds_its_sheet_glyph_and_unused_spots_are_zero() {
        // Slot N holds the value N + 1. Slot 15 is '?', the fallback, so it takes spot 0.
        let slots: Vec<Option<char>> = (0..30_u8)
            .map(|index| Some(char::from(48 + index)))
            .collect();
        let limits = small_limits();
        let (font, mut atlas) = test_font_with_atlas(UVec2::new(2, 2), &slots, '?', limits, None);
        for character in slots.iter().flatten() {
            atlas.spot_for_character(&font, *character);
        }
        assert_eq!(atlas.glyph_count(), 30);
        let rebuild = take_grown_rebuild(&mut atlas);
        assert_eq!(rebuild.layout.rows_per_layer(), 4);
        assert_eq!(rebuild.layout.layer_count(), 2);
        let data = rebuild.image.data.expect("the image has pixels");
        assert_eq!(data.len() as u64, rebuild.layout.byte_size());

        for spot in 0..rebuild.glyph_capacity {
            let expected = match atlas.key_by_spot.get(spot as usize) {
                Some(GlyphKey::SheetSlot(slot)) => u8::try_from(*slot + 1).unwrap(),
                _ => 0,
            };
            let position = rebuild.layout.position(spot);
            let layer_size = rebuild.layout.layer_size();
            for row in 0..2 {
                let start = (position.layer * layer_size.x * layer_size.y
                    + (position.pixel_origin.y + row) * layer_size.x
                    + position.pixel_origin.x) as usize
                    * BYTES_PER_PIXEL;
                assert!(
                    data[start..start + 2 * BYTES_PER_PIXEL]
                        .iter()
                        .all(|byte| *byte == expected),
                    "spot {spot} row {row} should be {expected}"
                );
            }
        }
        assert_eq!(atlas.key_by_spot.len(), 30);
        assert_eq!(atlas.key_by_spot[0], GlyphKey::SheetSlot(15));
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

    #[test]
    fn a_failed_rebuild_keeps_old_writes_and_drops_glyphs_past_the_sent_texture() {
        let (font, mut atlas) = font_and_atlas(None);
        for character in ['a', 'b', 'c', 'd', 'e'] {
            atlas.spot_for_character(&font, character);
        }
        assert_eq!(atlas.pending_uploads.len(), 3);

        atlas.abandon_rebuild();

        assert!(atlas.rebuild_failed);
        assert_eq!(atlas.pending_uploads.len(), 3);
        assert_eq!(atlas.key_by_spot.len(), 4);
        assert_eq!(atlas.spot_by_key.get(&GlyphKey::SheetSlot(3)), Some(&0));
        assert_eq!(atlas.spot_by_key.get(&GlyphKey::SheetSlot(4)), Some(&0));
        assert_eq!(atlas.spot_for_character(&font, 'd'), 0);
        assert_eq!(atlas.spot_for_character(&font, 'f'), 0);
        assert!(atlas.take_rebuild().unwrap().is_none());
    }

    fn take_grown_rebuild(atlas: &mut FontAtlas) -> AtlasRebuild {
        atlas
            .take_rebuild()
            .expect("the texture is built")
            .expect("the atlas grew")
    }

    /// Draws 'x', 'y', and 'z' as solid glyphs of 200, 201, and 202 and counts every call.
    #[derive(Default)]
    struct TestGenerator {
        calls: AtomicU32,
        declines_everything: AtomicBool,
    }

    impl TestGenerator {
        fn call_count(&self) -> u32 {
            self.calls.load(Ordering::SeqCst)
        }
    }

    impl GlyphGenerator for TestGenerator {
        fn draw_glyph(&self, character: char, pixels: &mut GlyphPixels) -> bool {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if self.declines_everything.load(Ordering::SeqCst) {
                return false;
            }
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
        (font, atlas, generator)
    }

    fn first_byte_at_spot(rebuild: &AtlasRebuild, data: &[u8], spot: u32) -> u8 {
        let position = rebuild.layout.position(spot);
        let layer_size = rebuild.layout.layer_size();
        let start = (position.layer * layer_size.x * layer_size.y
            + position.pixel_origin.y * layer_size.x
            + position.pixel_origin.x) as usize
            * BYTES_PER_PIXEL;
        data[start]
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

    #[test]
    fn a_rebuild_after_growth_draws_the_generated_pixels_in_their_spots() {
        let (font, mut atlas, _) = generated_font_and_atlas(None);
        let spots: Vec<u32> = ['x', 'y', 'z', 'a']
            .iter()
            .map(|character| atlas.spot_for_character(&font, *character))
            .collect();
        assert_eq!(spots, vec![1, 2, 3, 4]);
        let rebuild = take_grown_rebuild(&mut atlas);
        let data = rebuild.image.data.as_deref().expect("the image has pixels");
        let bytes: Vec<u8> = spots
            .iter()
            .map(|spot| first_byte_at_spot(&rebuild, data, *spot))
            .collect();
        assert_eq!(bytes, vec![200, 201, 202, 1]);
        assert_eq!(first_byte_at_spot(&rebuild, data, 0), 8);
        assert!(!atlas.generator_declined_warning_logged);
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
    fn a_generator_that_declines_during_a_rebuild_leaves_the_glyph_transparent() {
        let (font, mut atlas, generator) = generated_font_and_atlas(None);
        for character in ['x', 'y', 'z', 'a'] {
            atlas.spot_for_character(&font, character);
        }
        generator.declines_everything.store(true, Ordering::SeqCst);
        let rebuild = take_grown_rebuild(&mut atlas);
        let data = rebuild.image.data.as_deref().expect("the image has pixels");
        assert_eq!(first_byte_at_spot(&rebuild, data, 1), 0);
        assert_eq!(first_byte_at_spot(&rebuild, data, 4), 1);
        assert!(atlas.generator_declined_warning_logged);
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
