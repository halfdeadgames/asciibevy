//! Sends glyphs that were added to a font's atlas after it was created to the GPU texture, one
//! small rectangle at a time, so a new glyph costs about one glyph of bytes and not a whole atlas.
//!
//! The main world records a [`GlyphUpload`] for each added glyph. Every frame the extract step moves
//! them to the render world, and a render system writes each one with `RenderQueue::write_texture`
//! after Bevy has prepared the atlas image.
//!
//! Glyph spots never move and the texture only grows, and Bevy copies the old texture into a bigger
//! one on the GPU. So a write is correct in any GPU texture at least as large as the layout it was
//! recorded for, and [`decide_upload`] only has to wait for such a texture. Each upload records the
//! size of the texture it targets for that comparison.

use std::collections::HashMap;

use bevy::{
    platform::collections::HashSet,
    prelude::*,
    render::{
        ExtractSchedule, MainWorld, Render, RenderApp, RenderSystems,
        erased_render_asset::prepare_erased_assets,
        render_asset::{ExtractedAssets, RenderAssets, prepare_assets},
        render_resource::{Extent3d, Origin3d, TexelCopyBufferLayout},
        renderer::RenderQueue,
        texture::GpuImage,
    },
    sprite_render::MeshMaterial2d,
};

use super::{
    atlas::AtlasLayout, font_atlas::FontAtlases, grid_glyph::GridGlyphMaterial,
    grid_material::GridMaterial,
};

const BYTES_PER_PIXEL: u32 = 4;

/// The size of an array texture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextureSize {
    /// Width of one layer in pixels.
    pub width: u32,
    /// Height of one layer in pixels.
    pub height: u32,
    /// Number of array layers.
    pub layers: u32,
}

impl TextureSize {
    /// The size of the texture that holds `layout`.
    pub fn of_layout(layout: &AtlasLayout) -> Self {
        let layer_size = layout.layer_size();
        Self {
            width: layer_size.x,
            height: layer_size.y,
            layers: layout.texture_layer_count(),
        }
    }

    fn of_extent(extent: Extent3d) -> Self {
        Self {
            width: extent.width,
            height: extent.height,
            layers: extent.depth_or_array_layers,
        }
    }

    /// The texel count. Atlas growth only adds rows or layers, so a larger volume is a newer
    /// texture.
    fn volume(self) -> u64 {
        u64::from(self.width) * u64::from(self.height) * u64::from(self.layers)
    }
}

/// One glyph to copy into the atlas texture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GlyphUpload {
    /// The atlas image to write into.
    pub(crate) image: AssetId<Image>,
    /// The size of the texture this write was made for.
    pub(crate) target: TextureSize,
    /// The array layer to write into.
    pub(crate) layer: u32,
    /// The top-left pixel of the glyph within its layer.
    pub(crate) origin: UVec2,
    /// The glyph's size in pixels.
    pub(crate) size: UVec2,
    /// The glyph's RGBA8 rows, top to bottom.
    pub(crate) pixels: Vec<u8>,
}

/// What to do with a queued write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UploadDecision {
    /// The GPU texture is at least as large as the one the write was made for: write it now.
    Apply,
    /// The texture it needs is not on the GPU yet: try again next frame.
    Keep,
}

/// Chooses what to do with a write that targets `target`, given the size of the atlas texture on
/// the GPU (`None` when it is not prepared yet).
pub(crate) fn decide_upload(target: TextureSize, prepared: Option<TextureSize>) -> UploadDecision {
    match prepared {
        Some(prepared) if prepared.volume() >= target.volume() => UploadDecision::Apply,
        _ => UploadDecision::Keep,
    }
}

/// Frames a write may wait for its texture before it is given up on, so an atlas image that never
/// prepares cannot make the queue grow without bound.
const MAXIMUM_WAITING_FRAMES: u32 = 600;

/// Whether a write that has waited `frames_waited` frames for its texture must be dropped.
const fn waited_too_long(frames_waited: u32) -> bool {
    frames_waited >= MAXIMUM_WAITING_FRAMES
}

/// A write in the render world's queue and how long it has been waiting.
struct QueuedUpload {
    upload: GlyphUpload,
    frames_waited: u32,
}

/// Writes waiting in the render world.
#[derive(Resource, Default)]
struct QueuedGlyphUploads(Vec<QueuedUpload>);

/// What the render world holds for one atlas image.
#[cfg(feature = "input_driver")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenderedAtlasState {
    /// The size of the prepared GPU texture, or `None` when it is not prepared yet.
    pub texture: Option<TextureSize>,
    /// The glyph writes queued in the render world for the image and not yet on the GPU.
    pub waiting_writes: u32,
    /// The running count of glyph writes for the image that the render world gave up on.
    pub dropped_writes: u32,
}

/// The running count of dropped glyph writes per atlas image, for the `atlas_stats` driver check.
///
/// Counts only the drops of `apply_glyph_uploads` (writes that waited too long for a texture).
#[cfg(feature = "input_driver")]
#[derive(Resource, Default)]
struct DroppedGlyphWrites(HashMap<AssetId<Image>, u32>);

/// The render world's view of every atlas image, for the `atlas_stats` driver check.
///
/// Replaced every frame by the extract step, so the numbers are one frame old. It is missing when
/// there is no render app (headless runs).
#[cfg(feature = "input_driver")]
#[derive(Resource, Debug, Default)]
pub struct RenderedAtlasStates(HashMap<AssetId<Image>, RenderedAtlasState>);

#[cfg(feature = "input_driver")]
impl RenderedAtlasStates {
    /// The state of `image`, or `None` when no atlas uses that image.
    pub fn get(&self, image: AssetId<Image>) -> Option<&RenderedAtlasState> {
        self.0.get(&image)
    }
}

/// The state of each of `images`, given the waiting writes and a lookup of prepared texture sizes.
#[cfg(feature = "input_driver")]
fn collect_rendered_states(
    images: impl IntoIterator<Item = AssetId<Image>>,
    queued: &[QueuedUpload],
    dropped_totals: &HashMap<AssetId<Image>, u32>,
    prepared_size: impl Fn(AssetId<Image>) -> Option<TextureSize>,
) -> HashMap<AssetId<Image>, RenderedAtlasState> {
    images
        .into_iter()
        .map(|image| {
            let waiting_writes = queued
                .iter()
                .filter(|waiting| waiting.upload.image == image)
                .count();
            let state = RenderedAtlasState {
                texture: prepared_size(image),
                waiting_writes: u32::try_from(waiting_writes).unwrap_or(u32::MAX),
                dropped_writes: dropped_totals.get(&image).copied().unwrap_or(0),
            };
            (image, state)
        })
        .collect()
}

/// Copies the render world's view of each atlas image into the main world.
///
/// The queue and the prepared textures are read as they were at the end of the previous render, so
/// the numbers are one frame old.
#[cfg(feature = "input_driver")]
fn publish_rendered_atlas_states(
    mut main_world: ResMut<MainWorld>,
    queued: Res<QueuedGlyphUploads>,
    dropped_totals: Res<DroppedGlyphWrites>,
    gpu_images: Res<RenderAssets<GpuImage>>,
) -> Result {
    let font_atlases = main_world
        .get_resource::<FontAtlases>()
        .ok_or(FontAtlasesMissing)?;
    let states = collect_rendered_states(
        font_atlases.iter().map(|(_, atlas)| atlas.image().id()),
        &queued.0,
        &dropped_totals.0,
        |image| gpu_images.get(image).map(gpu_texture_size),
    );
    main_world.insert_resource(RenderedAtlasStates(states));
    Ok(())
}

/// Why the extract step could not collect uploads.
#[derive(Debug)]
struct FontAtlasesMissing;

impl std::fmt::Display for FontAtlasesMissing {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "the FontAtlases resource is missing from the main world"
        )
    }
}

impl std::error::Error for FontAtlasesMissing {}

/// Adds the extract and write steps to the render app. Without a render app (headless runs) there
/// is no GPU to write to, so nothing is added and no uploads are recorded.
pub(crate) struct GlyphUploadPlugin;

impl Plugin for GlyphUploadPlugin {
    // The render app only exists once every plugin is built, whatever order they were added in.
    fn build(&self, _app: &mut App) {}

    fn finish(&self, app: &mut App) {
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render_app
            .init_resource::<QueuedGlyphUploads>()
            .add_systems(ExtractSchedule, extract_glyph_uploads)
            .add_systems(
                Render,
                (
                    drop_writes_for_removed_images
                        .in_set(RenderSystems::PrepareAssets)
                        .before(prepare_assets::<GpuImage>),
                    skip_copies_without_a_previous_texture
                        .in_set(RenderSystems::PrepareAssets)
                        .before(prepare_assets::<GpuImage>),
                    apply_glyph_uploads
                        .in_set(RenderSystems::PrepareAssets)
                        .after(prepare_assets::<GpuImage>),
                    order_grid_materials_after_images
                        .in_set(RenderSystems::PrepareAssets)
                        .after(prepare_assets::<GpuImage>)
                        .before(prepare_erased_assets::<MeshMaterial2d<GridMaterial>>)
                        .before(prepare_erased_assets::<MeshMaterial2d<GridGlyphMaterial>>),
                ),
            );
        #[cfg(feature = "input_driver")]
        app.sub_app_mut(RenderApp)
            .init_resource::<DroppedGlyphWrites>()
            .add_systems(
                ExtractSchedule,
                publish_rendered_atlas_states.after(extract_glyph_uploads),
            );
        app.init_resource::<FontAtlases>()
            .world_mut()
            .resource_mut::<FontAtlases>()
            .set_recording_uploads(true);
    }
}

/// Moves the uploads recorded this frame out of the main world.
///
/// Runs in the same extract step that sends a resized atlas image, so the recorded target sizes
/// and the image Bevy prepares this frame come from the same moment.
fn extract_glyph_uploads(
    mut main_world: ResMut<MainWorld>,
    mut queued: ResMut<QueuedGlyphUploads>,
) -> Result {
    let mut font_atlases = main_world
        .get_resource_mut::<FontAtlases>()
        .ok_or(FontAtlasesMissing)?;
    queued.0.extend(
        font_atlases
            .take_uploads()
            .into_iter()
            .map(|upload| QueuedUpload {
                upload,
                frames_waited: 0,
            }),
    );
    Ok(())
}

/// Does nothing; its ordering makes Bevy prepare grid materials and glyph materials after images.
///
/// Bevy 0.20.1 leaves the two unordered. A material prepared first in the frame an atlas grows
/// binds the old, smaller texture and keeps it, so glyphs written into the new texture never show.
/// Recheck after Bevy upgrades.
const fn order_grid_materials_after_images() {}

/// Drops the queued writes of every image Bevy reports as removed this frame.
///
/// Bevy fills `ExtractedAssets::removed` during extraction and drains it inside
/// `prepare_assets::<GpuImage>`, so this must run before that system. An image that is merely not
/// prepared yet is not in the set, so its writes keep waiting.
fn drop_writes_for_removed_images(
    mut queued: ResMut<QueuedGlyphUploads>,
    extracted_images: Res<ExtractedAssets<GpuImage>>,
) {
    let dropped_writes_by_image = drop_writes_for_images(&mut queued.0, &extracted_images.removed);
    warn_about_writes_for_removed_images(&dropped_writes_by_image);
}

/// Removes the writes that target one of `removed_images` and counts them per image.
fn drop_writes_for_images(
    queued: &mut Vec<QueuedUpload>,
    removed_images: &HashSet<AssetId<Image>>,
) -> HashMap<AssetId<Image>, u32> {
    let mut dropped_writes_by_image: HashMap<AssetId<Image>, u32> = HashMap::new();
    queued.retain(|waiting| {
        let image = waiting.upload.image;
        if !removed_images.contains(&image) {
            return true;
        }
        *dropped_writes_by_image.entry(image).or_default() += 1;
        false
    });
    dropped_writes_by_image
}

/// One log line per removed image, not per write.
fn warn_about_writes_for_removed_images(dropped_writes_by_image: &HashMap<AssetId<Image>, u32>) {
    for (image, dropped_count) in dropped_writes_by_image {
        warn!(
            "{dropped_count} glyph writes for atlas image {image:?} were dropped because the image was removed"
        );
    }
}

/// Turns off the resize copy of an image that has no texture on the GPU yet.
///
/// An atlas can grow before its first texture was ever prepared. Bevy would then warn that it has
/// nothing to copy from; nothing is lost, because a write only lands in a texture that exists.
fn skip_copies_without_a_previous_texture(
    mut extracted_images: ResMut<ExtractedAssets<GpuImage>>,
    gpu_images: Res<RenderAssets<GpuImage>>,
) {
    for (image_id, image) in &mut extracted_images.extracted {
        if image.copy_on_resize && gpu_images.get(*image_id).is_none() {
            image.copy_on_resize = false;
        }
    }
}

fn gpu_texture_size(gpu_image: &GpuImage) -> TextureSize {
    TextureSize::of_extent(gpu_image.texture_descriptor.size)
}

/// Writes every queued glyph whose texture is on the GPU and keeps the rest, as
/// [`decide_upload`] says.
///
/// Runs after `prepare_assets::<GpuImage>`, which submits a resize copy right away, while
/// `RenderQueue::write_texture` is applied at the next submit. So a write never lands before the
/// copy and is never overwritten by it.
fn apply_glyph_uploads(
    mut queued: ResMut<QueuedGlyphUploads>,
    gpu_images: Res<RenderAssets<GpuImage>>,
    render_queue: Res<RenderQueue>,
    #[cfg(feature = "input_driver")] mut dropped_totals: ResMut<DroppedGlyphWrites>,
) {
    let mut dropped_writes_by_image: HashMap<AssetId<Image>, u32> = HashMap::new();
    queued.0.retain_mut(|waiting| {
        let upload = &waiting.upload;
        let gpu_image = gpu_images.get(upload.image);
        let decision = decide_upload(upload.target, gpu_image.map(gpu_texture_size));
        match (decision, gpu_image) {
            (UploadDecision::Apply, Some(gpu_image)) => {
                write_glyph(&render_queue, gpu_image, upload);
                false
            }
            // Apply without an image cannot happen, and waiting is the safe answer.
            (UploadDecision::Apply | UploadDecision::Keep, _) => {
                if waited_too_long(waiting.frames_waited) {
                    *dropped_writes_by_image.entry(upload.image).or_default() += 1;
                    return false;
                }
                waiting.frames_waited += 1;
                true
            }
        }
    });
    warn_about_dropped_writes(&dropped_writes_by_image);
    #[cfg(feature = "input_driver")]
    for (image, dropped_count) in &dropped_writes_by_image {
        *dropped_totals.0.entry(*image).or_default() += dropped_count;
    }
}

/// Every drop is logged, because nothing writes a dropped glyph again: its spot stays blank.
fn warn_about_dropped_writes(dropped_writes_by_image: &HashMap<AssetId<Image>, u32>) {
    for (image, dropped_count) in dropped_writes_by_image {
        warn!(
            "{dropped_count} glyph writes for atlas image {image:?} waited              {MAXIMUM_WAITING_FRAMES} frames for a large enough texture and were dropped; those              glyphs stay blank"
        );
    }
}

fn write_glyph(render_queue: &RenderQueue, gpu_image: &GpuImage, upload: &GlyphUpload) {
    let mut destination = gpu_image.texture.as_image_copy();
    destination.origin = Origin3d {
        x: upload.origin.x,
        y: upload.origin.y,
        z: upload.layer,
    };
    render_queue.write_texture(
        destination,
        &upload.pixels,
        TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(upload.size.x * BYTES_PER_PIXEL),
            rows_per_image: Some(upload.size.y),
        },
        Extent3d {
            width: upload.size.x,
            height: upload.size.y,
            depth_or_array_layers: 1,
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn size(width: u32, height: u32, layers: u32) -> TextureSize {
        TextureSize {
            width,
            height,
            layers,
        }
    }

    #[test]
    fn a_write_for_the_prepared_texture_is_applied() {
        let target = size(32, 16, 1);
        assert_eq!(decide_upload(target, Some(target)), UploadDecision::Apply);
    }

    #[test]
    fn a_write_waits_while_its_texture_is_not_on_the_gpu() {
        assert_eq!(decide_upload(size(32, 16, 1), None), UploadDecision::Keep);
    }

    #[test]
    fn a_write_waits_while_the_gpu_still_holds_a_smaller_texture() {
        assert_eq!(
            decide_upload(size(32, 32, 1), Some(size(32, 16, 1))),
            UploadDecision::Keep
        );
        assert_eq!(
            decide_upload(size(32, 32, 2), Some(size(32, 32, 1))),
            UploadDecision::Keep
        );
    }

    #[test]
    fn a_write_is_applied_into_a_larger_texture() {
        assert_eq!(
            decide_upload(size(32, 16, 1), Some(size(32, 32, 1))),
            UploadDecision::Apply
        );
        assert_eq!(
            decide_upload(size(32, 32, 1), Some(size(32, 32, 2))),
            UploadDecision::Apply
        );
    }

    #[test]
    fn a_write_gives_up_after_the_waiting_limit() {
        assert!(!waited_too_long(0));
        assert!(!waited_too_long(MAXIMUM_WAITING_FRAMES - 1));
        assert!(waited_too_long(MAXIMUM_WAITING_FRAMES));
        assert!(waited_too_long(u32::MAX));
    }

    fn image_id(number: u128) -> AssetId<Image> {
        AssetId::Uuid {
            uuid: bevy::asset::uuid::Uuid::from_u128(number),
        }
    }

    fn queued_write(image: AssetId<Image>) -> QueuedUpload {
        QueuedUpload {
            upload: GlyphUpload {
                image,
                target: size(32, 16, 1),
                layer: 0,
                origin: UVec2::ZERO,
                size: UVec2::ONE,
                pixels: vec![0; 4],
            },
            frames_waited: 0,
        }
    }

    #[test]
    fn writes_for_a_removed_image_are_dropped_and_others_are_kept() {
        let removed = image_id(1);
        let not_prepared_yet = image_id(2);
        let mut queued = vec![
            queued_write(removed),
            queued_write(not_prepared_yet),
            queued_write(removed),
        ];
        let dropped = drop_writes_for_images(&mut queued, &HashSet::from_iter([removed]));
        assert_eq!(dropped, HashMap::from([(removed, 2)]));
        assert_eq!(queued.len(), 1);
        assert_eq!(queued[0].upload.image, not_prepared_yet);
    }

    #[cfg(feature = "input_driver")]
    #[test]
    fn rendered_states_count_waiting_writes_per_image_and_report_prepared_sizes() {
        let prepared = image_id(1);
        let not_prepared_yet = image_id(2);
        let queued = vec![
            queued_write(not_prepared_yet),
            queued_write(prepared),
            queued_write(not_prepared_yet),
        ];
        let dropped = HashMap::from([(not_prepared_yet, 3)]);
        let states =
            collect_rendered_states([prepared, not_prepared_yet], &queued, &dropped, |image| {
                (image == prepared).then_some(size(32, 16, 1))
            });
        assert_eq!(
            states[&prepared],
            RenderedAtlasState {
                texture: Some(size(32, 16, 1)),
                waiting_writes: 1,
                dropped_writes: 0
            }
        );
        assert_eq!(
            states[&not_prepared_yet],
            RenderedAtlasState {
                texture: None,
                waiting_writes: 2,
                dropped_writes: 3
            }
        );
        assert_eq!(states.len(), 2);
    }

    #[test]
    fn texture_size_follows_the_layout() {
        let layout = AtlasLayout::with_dimensions(UVec2::new(8, 16), 4, 2, 3);
        assert_eq!(TextureSize::of_layout(&layout), size(32, 32, 3));
    }

    #[test]
    fn a_one_layer_layout_makes_a_two_layer_texture() {
        let layout = AtlasLayout::with_dimensions(UVec2::new(8, 16), 4, 2, 1);
        assert_eq!(TextureSize::of_layout(&layout), size(32, 32, 2));
    }
}
