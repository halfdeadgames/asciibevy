//! The glyph atlas of every font, filled on demand.
//!
//! A font starts with only its fallback glyph in the atlas. A glyph is cut from the font's sheet
//! pixels and added the first time a grid draws it, and the atlas grows when it runs out of room.
//! Cell data holds atlas spots, not sheet slots; a spot never moves once handed out.
//!
//! New glyphs reach the GPU as small writes ([`GlyphUpload`]). When the atlas grows, the whole
//! texture is rebuilt once per frame from the CPU copy, keeping the same image handle, and every
//! material that uses it learns the new size.

use std::collections::HashMap;

use bevy::prelude::*;

use super::{
    atlas::{AtlasLayout, atlas_image},
    atlas_upload::{GlyphUpload, TextureSize},
    font::{GridFont, LoadedFont},
    grid_material::{GridMaterial, GridMaterialSettings},
    growing_atlas::{AddGlyphError, GrowingAtlas},
};

const BYTES_PER_PIXEL: usize = 4;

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
    spot_by_slot: HashMap<u32, u32>,
    fallback_spot: u32,
    image: Handle<Image>,
    pending_uploads: Vec<GlyphUpload>,
    grew: bool,
    // Without a render app nothing takes the writes, so recording them would only hold memory.
    records_uploads: bool,
    full_warning_logged: bool,
    broken_glyph_warning_logged: bool,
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

impl FontAtlas {
    /// Starts the atlas of `font_name` with only the glyph in `fallback_slot`, as spot 0, and adds
    /// its texture to `images`.
    ///
    /// # Errors
    ///
    /// Returns an error when the sheet has no glyph for `fallback_slot` or the atlas cannot hold
    /// even one glyph.
    pub(crate) fn new(
        font_name: &str,
        slot_pixels: Vec<u8>,
        fallback_slot: u32,
        mut atlas: GrowingAtlas,
        images: &mut Assets<Image>,
    ) -> Result<Self, AddGlyphError> {
        let cell_size = atlas.layout().cell_size();
        let glyph_bytes = cell_size.x as usize * cell_size.y as usize * BYTES_PER_PIXEL;
        let fallback_glyph = cut_glyph(&slot_pixels, glyph_bytes, fallback_slot)?;
        let fallback_spot = atlas.add_glyph(fallback_glyph)?.glyph_index;
        let image = images.add(atlas_image(atlas.layout(), atlas.pixels().to_vec()));
        let sent_layout = *atlas.layout();
        Ok(Self {
            font_name: font_name.to_owned(),
            atlas,
            sent_layout,
            slot_pixels,
            glyph_bytes,
            spot_by_slot: HashMap::from([(fallback_slot, fallback_spot)]),
            fallback_spot,
            image,
            pending_uploads: Vec::new(),
            grew: false,
            records_uploads: false,
            full_warning_logged: false,
            broken_glyph_warning_logged: false,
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
    pub(crate) fn spot_for_character(&mut self, font: &LoadedFont, character: char) -> u32 {
        self.spot_for_slot(font.slot_for(character))
    }

    fn spot_for_slot(&mut self, slot: u32) -> u32 {
        if let Some(spot) = self.spot_by_slot.get(&slot) {
            return *spot;
        }
        match self.add_slot(slot) {
            Ok(spot) => spot,
            Err(error) => {
                self.warn_once(&error);
                // Remembered so later draws skip the failed add; the slot keeps drawing the
                // fallback glyph, so no spot moves.
                self.spot_by_slot.insert(slot, self.fallback_spot);
                self.fallback_spot
            }
        }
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

    fn add_slot(&mut self, slot: u32) -> Result<u32, AddGlyphError> {
        let glyph_pixels = cut_glyph(&self.slot_pixels, self.glyph_bytes, slot)?;
        let added = self.atlas.add_glyph(glyph_pixels)?;
        self.spot_by_slot.insert(slot, added.glyph_index);
        if added.grew {
            // The full rebuild holds every glyph added so far, so earlier writes are obsolete.
            self.grew = true;
            self.pending_uploads.clear();
        } else if self.records_uploads && !self.grew {
            self.pending_uploads.push(GlyphUpload {
                image: self.image.id(),
                target: TextureSize::of_layout(self.atlas.layout()),
                layer: added.position.layer,
                origin: added.position.pixel_origin,
                size: self.atlas.layout().cell_size(),
                pixels: glyph_pixels.to_vec(),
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

    /// The whole texture rebuilt from the CPU copy, if the atlas grew since the last call.
    fn take_rebuild(&mut self) -> Option<AtlasRebuild> {
        if !self.grew {
            return None;
        }
        self.grew = false;
        self.rebuild_count += 1;
        let layout = *self.atlas.layout();
        self.sent_layout = layout;
        Some(AtlasRebuild {
            image: atlas_image(&layout, self.atlas.pixels().to_vec()),
            layout,
            glyph_capacity: capacity_of(&layout),
            rebuild_count: self.rebuild_count,
        })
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
        self.atlases.values().any(|atlas| atlas.grew)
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
        let Some(rebuild) = font_atlas.take_rebuild() else {
            continue;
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
    use super::*;
    use crate::terminal::font::test_font_with_atlas;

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
        assert_eq!(atlas.spot_by_slot.get(&1), Some(&0));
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
        assert!(atlas.pending_uploads.is_empty());

        atlas.spot_for_character(&font, 'e');
        assert!(
            atlas.pending_uploads.is_empty(),
            "the rebuild will carry glyphs added after growth in the same frame"
        );

        let rebuild = atlas.take_rebuild().expect("the atlas grew");
        assert_eq!(rebuild.layout.rows_per_layer(), 2);
        assert_eq!(rebuild.glyph_capacity, 8);
        assert_eq!(rebuild.rebuild_count, 1);
        assert!(atlas.take_rebuild().is_none());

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

        let rebuild = atlas.take_rebuild().expect("the atlas grew");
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
        let rebuild = atlas.take_rebuild().expect("the atlas grew");
        let data = rebuild.image.data.expect("the image has pixels");
        assert_eq!(data.len() as u64, rebuild.layout.byte_size());
        // Spot 5 ('e', slot 4, filled with 5) is the second glyph of the second row, which starts
        // at pixel row 2 of the 8 pixel wide layer.
        assert_eq!(data[(2 * 8 + 2) * BYTES_PER_PIXEL], 5);
        // Spot 0 is the fallback glyph, slot 7, filled with 8.
        assert_eq!(data[0], 8);
    }
}
