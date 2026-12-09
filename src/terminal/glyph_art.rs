//! Image art drawn with half-block glyphs.
//!
//! A [`GlyphArt`] component loads an image and draws it on its own grid layer. Each cell shows two
//! vertical pixels: the upper half block (U+2580) has the top pixel as its foreground and the
//! bottom pixel as its background.

use std::collections::HashSet;

use bevy::{
    asset::{AssetId, LoadState, RenderAssetUsages},
    ecs::reflect::ReflectComponent,
    image::ImageLoaderSettings,
    prelude::*,
};
use bevy_save_state::SaveStateAppExt;

use super::{
    Cell, CellPaint, DrawTarget, FontStatus, GlyphFonts, GridFont, GridWriter, Panel,
    panel::{content_area, draw_panel_frame},
};

const UPPER_HALF_BLOCK: char = '\u{2580}';
const LOWER_HALF_BLOCK: char = '\u{2584}';
const DEFAULT_ALPHA_THRESHOLD: u8 = 128;
/// The cell size assumed for a layer without a font: square pixels.
const SQUARE_PIXEL_CELL: UVec2 = UVec2::new(1, 2);

/// Ordering labels for the systems of [`GlyphArt`]. Both run in `Update`.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub enum GlyphArtSystems {
    /// Starts the load of images given by path.
    Load,
    /// Redraws the layers whose art, size, or font changed.
    Draw,
}

/// How the image is fitted to the layer.
///
/// A half-block pixel is one cell wide and half a cell tall, so its shape follows the layer's
/// font: in an 8 by 16 font pixels are square, in an 8 by 8 font they are twice as wide as tall.
/// [`Clip`](Self::Clip) and [`Scale`](Self::Scale) ignore that; [`Fit`](Self::Fit) respects it.
#[derive(Reflect, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GlyphArtFit {
    /// One pixel per half cell: the layer shows the image's top-left corner at full detail, and
    /// what lies past the layer's columns or rows is cut off. A smaller image leaves the rest of
    /// the layer clear. Use it for pixel art that is already the size you want.
    #[default]
    Clip,
    /// Nearest-neighbor scaling to the layer's columns by two pixels per row, so the whole image
    /// shows, stretched when the shapes differ. It fills the layer, so [`GlyphArtAnchor`] has no
    /// effect.
    Scale,
    /// Nearest-neighbor scaling as large as fits, without stretching: the image keeps its shape
    /// on screen, using the layer font's cell size for the shape of a pixel. The rest of the layer
    /// stays clear. Use it for portraits and maps that must not look squashed.
    Fit,
}

/// Where [`GlyphArtFit::Clip`] and [`GlyphArtFit::Fit`] place the image in the layer.
/// [`GlyphArtFit::Scale`] fills the layer, so the anchor does not matter there.
#[derive(Reflect, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GlyphArtAnchor {
    /// The image's top-left corner at the layer's top-left corner.
    #[default]
    TopLeft,
    /// The image's center at the layer's center. A clipped image that is larger than the layer
    /// shows its middle.
    Center,
}

#[derive(Clone, Debug, Default)]
enum ArtSource {
    /// A component that came from a savestate: the load system starts the image from
    /// `image_path`.
    #[default]
    Unset,
    Path(String),
    Handle(Handle<Image>),
}

impl ArtSource {
    /// The asset path that a savestate keeps for this source, `None` for a handle without one.
    fn image_path(&self) -> Option<String> {
        match self {
            Self::Unset => None,
            Self::Path(path) => Some(path.clone()),
            Self::Handle(handle) => handle.path().map(ToString::to_string),
        }
    }
}

/// One flag for each cause of a warning, so each is logged once.
#[derive(Clone, Copy, Debug, Default)]
struct Warned {
    no_image_path: bool,
    load_failed: bool,
    no_pixel_data: bool,
    unreadable_format: bool,
    font_failed: bool,
    no_half_blocks: bool,
}

/// An image that draws itself on its grid layer with half-block glyphs. It owns the whole layer:
/// every redraw clears the layer first. On a layer whose [`Panel`] has a frame, the art fits the
/// cells inside the frame, and the frame is drawn over the edge cells after each redraw.
///
/// Pixels with an alpha below the threshold (128 unless changed with
/// [`with_alpha_threshold`](Self::with_alpha_threshold)) are transparent: the cell half stays
/// clear, so layers below show through. It redraws when the image loads or changes, when the layer
/// changes size, when the fit, anchor, or threshold changes, and when the layer's font finishes
/// loading.
///
/// The art needs U+2580 and U+2584 in the layer's font; all built-in fonts and every font that
/// borrows from them have both. A font without them, or a font that failed to load, shows each
/// cell as one solid color (the average of its two pixels), and one warning is logged. Warnings
/// are also logged once each when the image fails to load, has no pixel data, or has a format
/// that cannot be read.
///
/// ```no_run
/// use asciibevy::prelude::*;
/// use bevy::prelude::*;
///
/// fn spawn(mut commands: Commands) {
///     commands.spawn((
///         TerminalGrid::from(GridCanvas::new(40, 22, Cell::default())),
///         GridFont::SAIKSISTT_8X16,
///         GlyphArt::from_image("art/map.png")
///             .with_fit(GlyphArtFit::Fit)
///             .with_anchor(GlyphArtAnchor::Center),
///     ));
/// }
/// # fn main() {}
/// ```
///
/// The image must keep its pixels in main memory: images that [`from_image`](Self::from_image)
/// loads do. A handle given to [`from_handle`](Self::from_handle) must come from an image loaded or
/// built with `RenderAssetUsages::MAIN_WORLD`, or nothing is drawn and one warning is logged.
///
/// Savestates keep the asset path of the image (from the path given to
/// [`from_image`](Self::from_image), or the path of the handle given to
/// [`from_handle`](Self::from_handle)), the fit, the anchor, and the alpha threshold. After a load
/// the image is loaded again through the asset server. Art whose handle has no path (an image
/// built in memory) comes back empty, with one warning.
#[derive(Component, Reflect, Clone, Debug)]
#[reflect(Component)]
pub struct GlyphArt {
    /// Not reflected: it holds a handle. `image_path` is what a savestate keeps.
    #[reflect(ignore)]
    source: ArtSource,
    /// The asset path of `source`, `None` for a handle that has none.
    image_path: Option<String>,
    fit: GlyphArtFit,
    anchor: GlyphArtAnchor,
    alpha_threshold: u8,
    #[reflect(ignore)]
    #[reflect(default = "starts_true")]
    needs_draw: bool,
    /// The layer size of the last draw, `ZERO` before the first.
    #[reflect(ignore)]
    drawn_size: UVec2,
    #[reflect(ignore)]
    drawn_with_font: Option<LayerFont>,
    #[reflect(ignore)]
    warned: Warned,
}

/// The value of a flag that is true on a fresh or loaded art, for the fields savestates skip.
const fn starts_true() -> bool {
    true
}

impl GlyphArt {
    fn new(source: ArtSource) -> Self {
        Self {
            image_path: source.image_path(),
            source,
            fit: GlyphArtFit::default(),
            anchor: GlyphArtAnchor::default(),
            alpha_threshold: DEFAULT_ALPHA_THRESHOLD,
            needs_draw: true,
            drawn_size: UVec2::ZERO,
            drawn_with_font: None,
            warned: Warned::default(),
        }
    }

    /// Art from the image at `path`, relative to the assets folder. It loads through the asset
    /// server, so the art appears a few frames after spawning.
    pub fn from_image(path: impl Into<String>) -> Self {
        Self::new(ArtSource::Path(path.into()))
    }

    /// Art from an image you already hold. See the type documentation for the pixel-memory rule.
    pub fn from_handle(image: Handle<Image>) -> Self {
        Self::new(ArtSource::Handle(image))
    }

    /// This art showing the image at `path` instead; see [`set_image`](Self::set_image).
    #[must_use]
    pub fn with_image(mut self, path: impl Into<String>) -> Self {
        self.set_image(path);
        self
    }

    /// This art showing `image` instead; see [`set_handle`](Self::set_handle).
    #[must_use]
    pub fn with_handle(mut self, image: Handle<Image>) -> Self {
        self.set_handle(image);
        self
    }

    /// This art with `fit` instead of [`GlyphArtFit::Clip`].
    #[must_use]
    pub fn with_fit(mut self, fit: GlyphArtFit) -> Self {
        self.set_fit(fit);
        self
    }

    /// This art with `anchor` instead of [`GlyphArtAnchor::TopLeft`].
    #[must_use]
    pub fn with_anchor(mut self, anchor: GlyphArtAnchor) -> Self {
        self.set_anchor(anchor);
        self
    }

    /// This art with pixels below `alpha_threshold` (0 to 255) treated as transparent.
    #[must_use]
    pub fn with_alpha_threshold(mut self, alpha_threshold: u8) -> Self {
        self.set_alpha_threshold(alpha_threshold);
        self
    }

    /// How the image is fitted to the layer.
    pub const fn fit(&self) -> GlyphArtFit {
        self.fit
    }

    /// Replaces the fit; the layer redraws.
    pub fn set_fit(&mut self, fit: GlyphArtFit) {
        if self.fit != fit {
            self.fit = fit;
            self.needs_draw = true;
        }
    }

    /// Where the image sits in the layer. It does not matter for [`GlyphArtFit::Scale`].
    pub const fn anchor(&self) -> GlyphArtAnchor {
        self.anchor
    }

    /// Replaces the anchor; the layer redraws.
    pub fn set_anchor(&mut self, anchor: GlyphArtAnchor) {
        if self.anchor != anchor {
            self.anchor = anchor;
            self.needs_draw = true;
        }
    }

    /// The alpha below which a pixel is transparent.
    pub const fn alpha_threshold(&self) -> u8 {
        self.alpha_threshold
    }

    /// Replaces the alpha threshold; the layer redraws.
    pub fn set_alpha_threshold(&mut self, alpha_threshold: u8) {
        if self.alpha_threshold != alpha_threshold {
            self.alpha_threshold = alpha_threshold;
            self.needs_draw = true;
        }
    }

    /// Replaces the image with the one at `path`; the layer redraws once it loads.
    pub fn set_image(&mut self, path: impl Into<String>) {
        self.source = ArtSource::Path(path.into());
        self.image_path = self.source.image_path();
        self.needs_draw = true;
        self.warned = Warned::default();
    }

    /// Replaces the image with `image`; the layer redraws.
    pub fn set_handle(&mut self, image: Handle<Image>) {
        self.source = ArtSource::Handle(image);
        self.image_path = self.source.image_path();
        self.needs_draw = true;
        self.warned = Warned::default();
    }

    /// The image handle. It is `None` for art made with a path until the first run of
    /// [`GlyphArtSystems::Load`] after spawning, which starts the load and keeps the handle.
    pub const fn handle(&self) -> Option<&Handle<Image>> {
        match &self.source {
            ArtSource::Handle(handle) => Some(handle),
            ArtSource::Path(_) | ArtSource::Unset => None,
        }
    }
}

/// What the layer's font gives the art: which half blocks it can draw and the cell size that
/// shapes a pixel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LayerFont {
    upper: bool,
    lower: bool,
    cell_size: UVec2,
}

/// Which half blocks the layer's font can draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BlockSupport {
    upper: bool,
    lower: bool,
}

/// The average of two colors, weighted by alpha, so a see-through pixel counts for less.
fn average_color(first: Color, second: Color) -> Color {
    let (first, second) = (first.to_srgba(), second.to_srgba());
    let weight = first.alpha + second.alpha;
    if weight <= 0.0 {
        return Color::NONE;
    }
    let mix = |a: f32, b: f32| (a * first.alpha + b * second.alpha) / weight;
    Color::srgba(
        mix(first.red, second.red),
        mix(first.green, second.green),
        mix(first.blue, second.blue),
        weight / 2.0,
    )
}

/// The cell for two vertical pixels, `None` when both are transparent. Pixels are `None` when
/// transparent.
fn art_cell(top: Option<Color>, bottom: Option<Color>, support: BlockSupport) -> Option<Cell> {
    let clear = Color::NONE;
    let solid = |color: Color| Cell::new(' ', Color::WHITE, color);
    match (top, bottom) {
        (None, None) => None,
        (Some(top), Some(bottom)) if support.upper => {
            Some(Cell::new(UPPER_HALF_BLOCK, top, bottom))
        }
        (Some(top), None) if support.upper => Some(Cell::new(UPPER_HALF_BLOCK, top, clear)),
        (None, Some(bottom)) if support.lower => Some(Cell::new(LOWER_HALF_BLOCK, bottom, clear)),
        (Some(top), Some(bottom)) => Some(solid(average_color(top, bottom))),
        (Some(color), None) | (None, Some(color)) => Some(solid(color)),
    }
}

/// Everything that places the image on the layer.
#[derive(Clone, Copy, Debug)]
struct ArtLayout {
    fit: GlyphArtFit,
    anchor: GlyphArtAnchor,
    image_size: UVec2,
    layer_size: UVec2,
    cell_size: UVec2,
}

/// The pixel that half row `half_row` of column `column` shows, or `None` outside the image.
fn source_pixel(layout: &ArtLayout, column: u32, half_row: u32) -> Option<UVec2> {
    let image = layout.image_size;
    let layer = layout.layer_size;
    if image.x == 0 || image.y == 0 || layer.x == 0 || layer.y == 0 {
        return None;
    }
    let centered = layout.anchor == GlyphArtAnchor::Center;
    match layout.fit {
        GlyphArtFit::Clip => {
            let (offset_x, offset_y) = if centered {
                (
                    (i64::from(layer.x) - i64::from(image.x)).div_euclid(2),
                    (i64::from(layer.y) * 2 - i64::from(image.y)).div_euclid(2),
                )
            } else {
                (0, 0)
            };
            let x = i64::from(column) - offset_x;
            let y = i64::from(half_row) - offset_y;
            inside_image(x, y, image)
        }
        GlyphArtFit::Scale => {
            let half_rows = u64::from(layer.y) * 2;
            let x = u64::from(column) * u64::from(image.x) / u64::from(layer.x);
            let y = u64::from(half_row) * u64::from(image.y) / half_rows;
            inside_image(i64::try_from(x).ok()?, i64::try_from(y).ok()?, image)
        }
        GlyphArtFit::Fit => {
            let cell = layout.cell_size.as_vec2().as_dvec2();
            let layer_pixels = layer.as_vec2().as_dvec2() * cell;
            let image_pixels = image.as_vec2().as_dvec2();
            let scale = (layer_pixels / image_pixels).min_element();
            let shown = image_pixels * scale;
            let origin = if centered {
                (layer_pixels - shown) / 2.0
            } else {
                bevy::math::DVec2::ZERO
            };
            let center_x = (f64::from(column) + 0.5) * cell.x;
            let center_y = (f64::from(half_row) + 0.5) * cell.y / 2.0;
            let x = ((center_x - origin.x) / scale).floor();
            let y = ((center_y - origin.y) / scale).floor();
            inside_image(x as i64, y as i64, image)
        }
    }
}

fn inside_image(x: i64, y: i64, image: UVec2) -> Option<UVec2> {
    let x = u32::try_from(x).ok().filter(|x| *x < image.x)?;
    let y = u32::try_from(y).ok().filter(|y| *y < image.y)?;
    Some(UVec2::new(x, y))
}

/// The color at `pixel`, or `None` when it is transparent or unreadable.
fn visible_pixel(image: &Image, pixel: Option<UVec2>, alpha_threshold: u8) -> Option<Color> {
    let pixel = pixel?;
    let color = image.get_color_at(pixel.x, pixel.y).ok()?;
    let alpha = (color.alpha() * 255.0).round();
    (alpha >= f32::from(alpha_threshold)).then_some(color)
}

/// What the layer's font gives the art, or `None` while the font is still loading. A font that
/// failed to load gives solid cells, and `font_failed` is set so the caller can warn.
fn read_layer_font(
    fonts: &GlyphFonts,
    font: Option<&GridFont>,
    font_failed: &mut bool,
) -> Option<LayerFont> {
    let Some(font) = font else {
        return Some(LayerFont {
            upper: true,
            lower: true,
            cell_size: SQUARE_PIXEL_CELL,
        });
    };
    if let Some(loaded) = fonts.get(font) {
        return Some(LayerFont {
            upper: loaded.has_character(UPPER_HALF_BLOCK),
            lower: loaded.has_character(LOWER_HALF_BLOCK),
            cell_size: loaded.cell_size(),
        });
    }
    if fonts.status(font) == FontStatus::Failed {
        *font_failed = true;
        return Some(LayerFont {
            upper: false,
            lower: false,
            cell_size: SQUARE_PIXEL_CELL,
        });
    }
    None
}

/// Starts the loads of images given by path. The pixels stay in main memory, because the glyphs
/// are chosen on the CPU.
fn load_glyph_art_images(mut arts: Query<&mut GlyphArt>, asset_server: Res<AssetServer>) {
    for mut art in &mut arts {
        let path = match art.source.clone() {
            ArtSource::Path(path) => path,
            ArtSource::Unset => match art.image_path.clone() {
                Some(path) => path,
                None => {
                    warn_once(
                        &mut art.bypass_change_detection().warned.no_image_path,
                        "a GlyphArt came from a savestate without an image path, so it draws nothing; give the image a path with GlyphArt::from_image",
                    );
                    continue;
                }
            },
            ArtSource::Handle(_) => continue,
        };
        let handle = asset_server
            .load_builder()
            .with_settings(|settings: &mut ImageLoaderSettings| {
                settings.asset_usage = RenderAssetUsages::MAIN_WORLD;
            })
            .load(path);
        art.source = ArtSource::Handle(handle);
        art.needs_draw = true;
    }
}

/// Logs `message` once per flag.
fn warn_once(flag: &mut bool, message: &str) {
    if !*flag {
        warn!("{message}");
        *flag = true;
    }
}

/// What the draw system reads and writes on an art layer: the art, its grid writer, its font, and
/// the panel whose frame it fits inside.
type GlyphArtLayerData = (
    &'static mut GlyphArt,
    GridWriter,
    Option<&'static GridFont>,
    Option<Ref<'static, Panel>>,
);

/// Clears each art layer and draws the image when anything that shows changed.
fn draw_glyph_art(
    mut arts: Query<GlyphArtLayerData>,
    images: Res<Assets<Image>>,
    fonts: Res<GlyphFonts>,
    asset_server: Res<AssetServer>,
    mut asset_events: MessageReader<AssetEvent<Image>>,
) {
    let modified: HashSet<AssetId<Image>> = asset_events
        .read()
        .filter_map(|event| match event {
            AssetEvent::Modified { id } => Some(*id),
            _ => None,
        })
        .collect();
    for (mut art, mut writer, font, panel) in &mut arts {
        let art = art.bypass_change_detection();
        let ArtSource::Handle(handle) = art.source.clone() else {
            continue;
        };
        let area = writer.area();
        let content = content_area(panel.as_deref(), area);
        // The art fits the cells inside the frame of a framed panel.
        let layer_size = content.size();
        if panel.as_ref().is_some_and(DetectChanges::is_changed) {
            art.needs_draw = true;
        }
        let mut font_failed = false;
        let layer_font = read_layer_font(&fonts, font, &mut font_failed);
        if font_failed {
            warn_once(
                &mut art.warned.font_failed,
                "the font of a GlyphArt layer failed to load; the art shows in solid cells",
            );
        }
        if modified.contains(&handle.id())
            || layer_size != art.drawn_size
            || layer_font != art.drawn_with_font
        {
            art.needs_draw = true;
        }
        if !art.needs_draw {
            continue;
        }
        let Some(layer_font) = layer_font else {
            continue;
        };
        let Some(image) = images.get(&handle) else {
            if matches!(asset_server.load_state(handle.id()), LoadState::Failed(_)) {
                warn_once(
                    &mut art.warned.load_failed,
                    "a GlyphArt image failed to load; check its path and format",
                );
            }
            continue;
        };
        if image.data.is_none() {
            warn_once(
                &mut art.warned.no_pixel_data,
                "a GlyphArt image has no pixel data; load it with MAIN_WORLD usage",
            );
            continue;
        }
        let image_size = image.size();
        if image_size.x > 0 && image_size.y > 0 && image.get_color_at(0, 0).is_err() {
            warn_once(
                &mut art.warned.unreadable_format,
                "a GlyphArt image has a pixel format that cannot be read; use an uncompressed one",
            );
            continue;
        }
        if !(layer_font.upper && layer_font.lower) && !art.warned.font_failed {
            warn_once(
                &mut art.warned.no_half_blocks,
                "the font of a GlyphArt layer lacks half blocks; the art shows in solid cells",
            );
        }
        art.needs_draw = false;
        art.drawn_size = layer_size;
        art.drawn_with_font = Some(layer_font);
        let support = BlockSupport {
            upper: layer_font.upper,
            lower: layer_font.lower,
        };
        let clear = Cell::new(' ', Color::WHITE, Color::NONE);
        writer.fill_rectangle(
            area,
            clear.glyph(),
            CellPaint::new(clear.foreground(), clear.background()),
        );
        let layout = ArtLayout {
            fit: art.fit,
            anchor: art.anchor,
            image_size,
            layer_size,
            cell_size: layer_font.cell_size,
        };
        for row in 0..layer_size.y {
            for column in 0..layer_size.x {
                let pixel = |half_row: u32| {
                    let source = source_pixel(&layout, column, row * 2 + half_row);
                    visible_pixel(image, source, art.alpha_threshold)
                };
                if let Some(cell) = art_cell(pixel(0), pixel(1), support) {
                    let position = IVec2::new(
                        content.left() + column.cast_signed(),
                        content.top() + row.cast_signed(),
                    );
                    writer.set(position, cell);
                }
            }
        }
        draw_panel_frame(panel.as_deref(), &mut writer);
    }
}

/// Registers the load and draw systems of [`GlyphArt`].
pub(super) fn add_glyph_art_systems(app: &mut App) {
    app.register_saved_component::<GlyphArt>()
        .configure_sets(
            Update,
            (GlyphArtSystems::Load, GlyphArtSystems::Draw).chain(),
        )
        .add_systems(
            Update,
            (
                load_glyph_art_images.in_set(GlyphArtSystems::Load),
                draw_glyph_art.in_set(GlyphArtSystems::Draw),
            ),
        );
}

#[cfg(test)]
mod tests {
    use bevy::{
        app::TaskPoolPlugin,
        asset::AssetPlugin,
        ecs::system::RunSystemOnce,
        render::render_resource::{Extent3d, TextureDimension, TextureFormat},
    };

    use super::*;
    use crate::terminal::{GridCanvas, TerminalGrid};

    const BOTH: BlockSupport = BlockSupport {
        upper: true,
        lower: true,
    };

    fn red() -> Color {
        Color::srgb(1.0, 0.0, 0.0)
    }

    fn blue() -> Color {
        Color::srgb(0.0, 0.0, 1.0)
    }

    fn saving_app() -> App {
        let mut app = App::new();
        add_glyph_art_systems(&mut app);
        app
    }

    #[test]
    fn art_from_a_path_keeps_its_path_and_settings_through_a_save() {
        let app = saving_app();
        let saved = GlyphArt::from_image("art/journal-map.png")
            .with_fit(GlyphArtFit::Fit)
            .with_anchor(GlyphArtAnchor::Center)
            .with_alpha_threshold(7);
        let loaded = crate::terminal::wrapped_text::reflect_round_trip(&app, &saved);
        assert_eq!(loaded.image_path.as_deref(), Some("art/journal-map.png"));
        assert_eq!(loaded.fit(), GlyphArtFit::Fit);
        assert_eq!(loaded.anchor(), GlyphArtAnchor::Center);
        assert_eq!(loaded.alpha_threshold(), 7);
        assert!(loaded.handle().is_none());
        assert!(matches!(loaded.source, ArtSource::Unset));
        assert!(loaded.needs_draw);
    }

    #[test]
    fn art_from_a_handle_without_a_path_saves_no_path() {
        let app = saving_app();
        let saved = GlyphArt::from_handle(Handle::default());
        let loaded = crate::terminal::wrapped_text::reflect_round_trip(&app, &saved);
        assert_eq!(loaded.image_path, None);
    }

    #[test]
    fn replacing_the_image_updates_the_saved_path() {
        let mut art = GlyphArt::from_image("a.png");
        art.set_image("b.png");
        assert_eq!(art.image_path.as_deref(), Some("b.png"));
        art.set_handle(Handle::default());
        assert_eq!(art.image_path, None);
    }

    #[test]
    fn two_opaque_pixels_make_an_upper_block_with_both_colors() {
        let cell = art_cell(Some(red()), Some(blue()), BOTH).unwrap();
        assert_eq!(cell.glyph(), UPPER_HALF_BLOCK);
        assert_eq!(cell.foreground(), red());
        assert_eq!(cell.background(), blue());
    }

    #[test]
    fn a_transparent_top_pixel_makes_a_lower_block() {
        let cell = art_cell(None, Some(blue()), BOTH).unwrap();
        assert_eq!(cell.glyph(), LOWER_HALF_BLOCK);
        assert_eq!(cell.foreground(), blue());
        assert_eq!(cell.background(), Color::NONE);
    }

    #[test]
    fn a_transparent_bottom_pixel_keeps_the_background_clear() {
        let cell = art_cell(Some(red()), None, BOTH).unwrap();
        assert_eq!(cell.glyph(), UPPER_HALF_BLOCK);
        assert_eq!(cell.foreground(), red());
        assert_eq!(cell.background(), Color::NONE);
    }

    #[test]
    fn two_transparent_pixels_draw_nothing() {
        assert!(art_cell(None, None, BOTH).is_none());
    }

    #[test]
    fn a_font_without_half_blocks_gets_solid_cells_of_the_average_color() {
        let none = BlockSupport {
            upper: false,
            lower: false,
        };
        let cell = art_cell(Some(red()), Some(blue()), none).unwrap();
        assert_eq!(cell.glyph(), ' ');
        assert_eq!(cell.background(), Color::srgba(0.5, 0.0, 0.5, 1.0));
        let single = art_cell(None, Some(blue()), none).unwrap();
        assert_eq!(single.background(), blue());
    }

    #[test]
    fn the_average_counts_a_faint_pixel_for_less() {
        let faint_red = Color::srgba(1.0, 0.0, 0.0, 0.25);
        let average = average_color(faint_red, blue()).to_srgba();
        assert!((average.red - 0.2).abs() < 1e-6);
        assert!((average.blue - 0.8).abs() < 1e-6);
    }

    fn layout(fit: GlyphArtFit, anchor: GlyphArtAnchor, cell_size: UVec2) -> ArtLayout {
        ArtLayout {
            fit,
            anchor,
            image_size: UVec2::new(4, 4),
            layer_size: UVec2::new(8, 2),
            cell_size,
        }
    }

    #[test]
    fn clip_maps_one_pixel_per_half_cell_and_scale_stretches() {
        let mut clip = layout(
            GlyphArtFit::Clip,
            GlyphArtAnchor::TopLeft,
            UVec2::new(8, 16),
        );
        clip.layer_size = UVec2::new(2, 1);
        let mut scale = clip;
        scale.fit = GlyphArtFit::Scale;
        assert_eq!(source_pixel(&clip, 1, 1), Some(UVec2::new(1, 1)));
        assert_eq!(source_pixel(&clip, 5, 0), None);
        assert_eq!(source_pixel(&scale, 1, 1), Some(UVec2::new(2, 2)));
        assert_eq!(source_pixel(&scale, 0, 0), Some(UVec2::ZERO));
    }

    #[test]
    fn fit_keeps_the_shape_of_a_square_image_on_a_tall_cell_font() {
        // 8 by 16 cells: a pixel is 8 by 8, so a square image is as many columns as half rows.
        let fit = layout(GlyphArtFit::Fit, GlyphArtAnchor::TopLeft, UVec2::new(8, 16));
        assert_eq!(source_pixel(&fit, 3, 3), Some(UVec2::new(3, 3)));
        assert_eq!(source_pixel(&fit, 4, 0), None);
        assert_eq!(source_pixel(&fit, 0, 4), None);
        // 8 by 8 cells: a pixel is 8 by 4 on screen, so the square image is 2 columns wide by 4
        // half rows tall; each pixel is half a column wide.
        let wide = layout(GlyphArtFit::Fit, GlyphArtAnchor::TopLeft, UVec2::new(8, 8));
        assert_eq!(source_pixel(&wide, 0, 0), Some(UVec2::new(1, 0)));
        assert_eq!(source_pixel(&wide, 1, 3), Some(UVec2::new(3, 3)));
        assert_eq!(source_pixel(&wide, 2, 0), None);
    }

    #[test]
    fn center_moves_clip_and_fit_output() {
        let top_left = layout(GlyphArtFit::Fit, GlyphArtAnchor::TopLeft, UVec2::new(8, 16));
        let center = layout(GlyphArtFit::Fit, GlyphArtAnchor::Center, UVec2::new(8, 16));
        assert_eq!(source_pixel(&top_left, 0, 0), Some(UVec2::ZERO));
        assert_eq!(source_pixel(&center, 0, 0), None);
        assert_eq!(source_pixel(&center, 2, 0), Some(UVec2::ZERO));
        assert_eq!(source_pixel(&center, 5, 3), Some(UVec2::new(3, 3)));
        assert_eq!(source_pixel(&center, 6, 3), None);
        let clip = layout(GlyphArtFit::Clip, GlyphArtAnchor::Center, UVec2::new(8, 16));
        assert_eq!(source_pixel(&clip, 2, 0), Some(UVec2::ZERO));
        assert_eq!(source_pixel(&clip, 1, 0), None);
    }

    #[test]
    fn the_anchor_does_not_move_a_scaled_image() {
        let top_left = layout(
            GlyphArtFit::Scale,
            GlyphArtAnchor::TopLeft,
            UVec2::new(8, 16),
        );
        let center = layout(
            GlyphArtFit::Scale,
            GlyphArtAnchor::Center,
            UVec2::new(8, 16),
        );
        for column in 0..8 {
            assert_eq!(
                source_pixel(&top_left, column, 1),
                source_pixel(&center, column, 1)
            );
        }
    }

    fn art_app(
        image_size: UVec2,
        layer: UVec2,
        art: impl FnOnce(Handle<Image>) -> GlyphArt,
    ) -> (App, Entity) {
        let mut app = App::new();
        app.add_plugins((TaskPoolPlugin::default(), AssetPlugin::default()))
            .init_asset::<Image>()
            .init_resource::<GlyphFonts>();
        app.add_systems(Update, draw_glyph_art);
        // The red channel of a pixel is ten times its index, so tests can tell pixels apart.
        let mut data = Vec::new();
        for index in 0..image_size.x * image_size.y {
            data.extend([u8::try_from(index * 10).unwrap(), 0, 0, 255]);
        }
        let image = Image::new(
            Extent3d {
                width: image_size.x,
                height: image_size.y,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            data,
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::MAIN_WORLD,
        );
        let handle = app.world_mut().resource_mut::<Assets<Image>>().add(image);
        let canvas = GridCanvas::new(layer.x, layer.y, Cell::default());
        let entity = app
            .world_mut()
            .spawn((TerminalGrid::from(canvas), art(handle)))
            .id();
        (app, entity)
    }

    fn red_levels(app: &App, entity: Entity, column: i32) -> (u32, u32) {
        let grid = app.world().get::<TerminalGrid>(entity).unwrap();
        let cell = grid.get(IVec2::new(column, 0)).unwrap();
        let level = |color: Color| (color.to_srgba().red * 255.0).round() as u32;
        (level(cell.foreground()), level(cell.background()))
    }

    #[test]
    fn clip_shows_the_corner_and_scale_shows_the_whole_image() {
        let (mut app, clip) = art_app(UVec2::new(4, 4), UVec2::new(2, 1), |handle| {
            GlyphArt::from_handle(handle).with_fit(GlyphArtFit::Clip)
        });
        app.update();
        assert_eq!(red_levels(&app, clip, 0), (0, 40));
        assert_eq!(red_levels(&app, clip, 1), (10, 50));

        let (mut app, scale) = art_app(UVec2::new(4, 4), UVec2::new(2, 1), |handle| {
            GlyphArt::from_handle(handle).with_fit(GlyphArtFit::Scale)
        });
        app.update();
        assert_eq!(red_levels(&app, scale, 0), (0, 80));
        assert_eq!(red_levels(&app, scale, 1), (20, 100));
    }

    #[test]
    fn a_centered_image_is_drawn_in_the_middle_of_the_layer() {
        let (mut app, entity) = art_app(UVec2::new(2, 2), UVec2::new(4, 2), |handle| {
            GlyphArt::from_handle(handle).with_anchor(GlyphArtAnchor::Center)
        });
        app.update();
        let grid = app.world().get::<TerminalGrid>(entity).unwrap();
        let glyph = |column| grid.get(IVec2::new(column, 0)).unwrap().glyph();
        assert_eq!(glyph(0), ' ');
        assert_eq!(glyph(1), LOWER_HALF_BLOCK);
        assert_eq!(glyph(2), LOWER_HALF_BLOCK);
        assert_eq!(glyph(3), ' ');
    }

    #[test]
    fn resizing_the_layer_redraws_the_art() {
        let (mut app, entity) = art_app(UVec2::new(4, 4), UVec2::new(1, 1), |handle| {
            GlyphArt::from_handle(handle)
        });
        app.update();
        let grid = app.world().get::<TerminalGrid>(entity).unwrap();
        assert!(grid.get(IVec2::new(1, 0)).is_none());
        let resized = |mut writers: Query<GridWriter>| {
            for mut writer in &mut writers {
                writer.resize(2, 1, Cell::default());
            }
        };
        app.world_mut().run_system_once(resized).unwrap();
        app.update();
        assert_eq!(red_levels(&app, entity, 1), (10, 50));
    }
}
