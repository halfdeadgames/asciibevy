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
    full_warning_logged: bool,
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
            full_warning_logged: false,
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
    /// A character the font lacks draws the fallback glyph. When the atlas is full the fallback
    /// spot is returned too, and one warning is logged per font.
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
                if self.should_warn_once() {
                    warn!(
                        "font {}: cannot add more glyphs to its atlas ({error}); it holds {} \
                         glyphs in {} bytes, so new characters draw the fallback glyph",
                        self.font_name,
                        self.glyph_count(),
                        self.atlas.byte_size()
                    );
                }
                self.fallback_spot
            }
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
        } else if !self.grew {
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

    /// `true` the first time it is called, `false` after.
    fn should_warn_once(&mut self) -> bool {
        !std::mem::replace(&mut self.full_warning_logged, true)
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
}

impl FontAtlases {
    pub(crate) fn insert(&mut self, font: GridFont, atlas: FontAtlas) {
        self.atlases.insert(font, atlas);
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
        test_font_with_atlas(
            UVec2::new(2, 2),
            &SLOTS,
            '?',
            small_limits(),
            maximum_glyphs,
        )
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
        assert!(!atlas.should_warn_once());
    }

    #[test]
    fn the_first_warning_request_wins() {
        let (_, mut atlas) = font_and_atlas(None);
        assert!(atlas.should_warn_once());
        assert!(!atlas.should_warn_once());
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
