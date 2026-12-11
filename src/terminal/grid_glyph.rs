//! Glyphs that sit on one cell of a layer and slide smoothly to another cell.
//!
//! A [`GridGlyph`] is an entity of its own, a child of a layer (an entity with a
//! [`TerminalGrid`] and a [`GridFont`]), so a puzzle or board game can move a piece without
//! rewriting cells. Its [`GridCell`] says where it sits, and a [`GridSlide`] eases it to another
//! cell and ends with a [`GridSlideFinished`] event.
//!
//! ```ignore
//! commands.spawn((
//!     Piece,
//!     GridGlyph::new('@', Color::WHITE),
//!     GridCell::at(IVec2::new(x, y)),
//!     ChildOf(board_layer),
//! ));
//! commands
//!     .entity(piece)
//!     .insert(GridSlide::to(IVec2::new(4, 2), 0.2, EaseFunction::QuadraticOut));
//!
//! fn on_slide_finished(finished: On<GridSlideFinished>, pieces: Query<&GridCell, With<Piece>>) {
//!     // resolve matches
//! }
//! ```
//!
//! Each glyph draws as one small quad that samples the layer font's atlas, with its own material.
//! The quad is a child of the glyph entity and is rebuilt from the glyph's data, so savestates only
//! keep the glyph, its cell, and its slide.

use std::{collections::HashMap, fmt};

use bevy::{
    asset::{AssetEventSystems, AssetPath, embedded_asset, embedded_path},
    ecs::{
        entity::{EntityHashMap, EntityHashSet},
        reflect::ReflectComponent,
        system::SystemParam,
    },
    prelude::*,
    render::render_resource::{AsBindGroup, ShaderType},
    shader::ShaderRef,
    sprite_render::{AlphaMode2d, Material2d, Material2dPlugin},
    transform::TransformSystems,
};
use unicode_width::UnicodeWidthChar;

use super::{
    GlyphFonts, GridCellSize, GridFont, LAYER_DEPTH_STEP, LayerBounds, LayerOffset, TerminalGrid,
    TerminalSystems,
    atlas::AtlasLayout,
    font::LoadedFont,
    font_atlas::{FontAtlas, FontAtlases, GlyphHalf},
    grid_glyph_effects::{GridGlyphEffectsPlugin, add_glyph_effect_logic},
    grid_material::{GridMaterialClip, GridMaterialEffects, GridMaterialSettings},
    layer_bounds::{LayerClip, LayerClips},
    layers::DrawnDepth,
};
use crate::save_support::{SaveStateAppExt, rebuilt_child};

/// How far above its layer's drawing a glyph sits, in z. Half a layer step, so a glyph is above
/// the cells of its own layer and below the next layer of the stack.
const GLYPH_DEPTH: f32 = LAYER_DEPTH_STEP / 2.0;

/// A character with a foreground color that sits on one cell of a layer and can slide to another.
///
/// Spawn it with `ChildOf(layer)`, a child of a layer: an entity with a [`TerminalGrid`] and a [`GridFont`]. The glyph
/// draws with that layer's font, above that layer's cells and below the next layer of a stack.
/// Give it a [`GridCell`] for the cell it sits on (without one it sits on cell 0, 0) and a
/// [`GridSlide`] to move it. Put the `Saved` marker on it when savestates should keep it.
///
/// ```ignore
/// commands.spawn((
///     GridGlyph::new('@', Color::WHITE),
///     GridCell::at(IVec2::new(3, 2)),
///     ChildOf(board_layer),
/// ));
/// ```
///
/// # What the library controls
///
/// The library writes only the glyph's `Transform::translation`, every frame. Rotation, scale,
/// and mirroring (a negative scale) stay yours: put them on the glyph's own `Transform`. The glyph
/// turns about the center of its cell. The effects ([`GridPop`](super::GridPop),
/// [`GridFlash`](super::GridFlash), [`GridFade`](super::GridFade), and the others) change only the
/// glyph's drawing quad, so they stack on top of your rotation and scale. They are for glyphs; for
/// plain grid cells use [`CellEffect`](super::CellEffect).
///
/// The foreground color of a glyph follows the [`LayerEffect`](super::LayerEffect) of its layer
/// and its stack and the [`ScreenEffect`](super::ScreenEffect), like the foreground of a cell.
///
/// # Limits
///
/// - A layer clipped by a [`LayerBounds`](super::LayerBounds), or a layer of a
///   [`Panel`](super::Panel) or [`InPanel`](super::InPanel), also clips its glyphs.
/// - A glyph has no background color: only the foreground draws.
/// - A glyph is one cell wide. A wide (two-cell) character draws its left half when its font has
///   one, else the whole glyph squeezed in one cell.
/// - A glyph whose parent is not a layer logs one warning and does not draw.
#[derive(Component, Reflect, Clone, Copy, Debug, PartialEq)]
#[reflect(Component)]
#[require(GridCell, GlyphDrawnCell, Transform, Visibility)]
pub struct GridGlyph {
    character: char,
    foreground: Color,
}

impl GridGlyph {
    /// A glyph that draws `character` in the `foreground` color.
    pub const fn new(character: char, foreground: Color) -> Self {
        Self {
            character,
            foreground,
        }
    }

    /// The character that is drawn.
    pub const fn character(&self) -> char {
        self.character
    }

    /// The color of the character.
    pub const fn foreground(&self) -> Color {
        self.foreground
    }

    /// Replaces the character that is drawn.
    pub const fn set_character(&mut self, character: char) {
        self.character = character;
    }

    /// Replaces the color of the character.
    pub const fn set_foreground(&mut self, foreground: Color) {
        self.foreground = foreground;
    }
}

/// The cell of its layer that a [`GridGlyph`] sits on, plus an optional nudge in pixels.
///
/// The cell counts cells of the layer's own font: `x` grows right and `y` grows down from the
/// layer's top-left cell, like every cell position in the library. While a [`GridSlide`] runs,
/// this is still the cell the glyph left; the slide sets it to the target when it ends. Changing
/// it with no slide moves the glyph at once.
///
/// Move a glyph with its `GridCell` or a [`GridSlide`], never with `Transform::translation`: the
/// library overwrites the translation every frame. Rotation and scale on the `Transform` are
/// yours.
#[derive(Component, Reflect, Clone, Copy, Debug, Default, PartialEq)]
#[reflect(Component, Default)]
pub struct GridCell {
    cell: IVec2,
    pixel_offset: Vec2,
}

impl GridCell {
    /// The cell `cell` of the layer.
    pub const fn at(cell: IVec2) -> Self {
        Self {
            cell,
            pixel_offset: Vec2::ZERO,
        }
    }

    /// The same cell nudged by `pixels`, `x` right and `y` down, for a glyph that sits a little
    /// off the center of its cell. A non-finite nudge counts as none.
    #[must_use]
    pub const fn with_pixel_offset(mut self, pixels: Vec2) -> Self {
        self.pixel_offset = pixels;
        self
    }

    /// The cell, `x` right and `y` down.
    pub const fn cell(&self) -> IVec2 {
        self.cell
    }

    /// The nudge in pixels, `x` right and `y` down.
    pub const fn pixel_offset(&self) -> Vec2 {
        self.pixel_offset
    }

    /// Replaces the cell. With no [`GridSlide`] running, the glyph jumps there.
    pub const fn set_cell(&mut self, cell: IVec2) {
        self.cell = cell;
    }

    /// Replaces the nudge, in pixels with `x` right and `y` down.
    pub const fn set_pixel_offset(&mut self, pixels: Vec2) {
        self.pixel_offset = pixels;
    }

    /// The nudge that drawing uses: zero when it is not finite.
    fn effective_pixel_offset(&self) -> Vec2 {
        if self.pixel_offset.is_finite() {
            self.pixel_offset
        } else {
            Vec2::ZERO
        }
    }
}

/// Moves a [`GridGlyph`] smoothly to another cell.
///
/// Insert it on a glyph. While it runs, the glyph's drawn position eases from where it is drawn
/// now to the center of the target cell, following `easing`, over `seconds` of virtual game time
/// (`Time` in `Update`). When it ends, the library sets the glyph's [`GridCell`] to the target,
/// removes the `GridSlide`, and triggers a [`GridSlideFinished`] event on the glyph.
///
/// ```ignore
/// commands
///     .entity(piece)
///     .insert(GridSlide::to(IVec2::new(4, 2), 0.2, EaseFunction::QuadraticOut));
/// ```
///
/// Inserting a new slide while one runs starts the new one from the current drawn position, so
/// the glyph does not jump. A duration of zero or less, or one that is not finite, makes the
/// glyph jump at once; the event still fires, and a duration that is not finite also logs one
/// warning. A glyph that is despawned mid-slide fires no event.
///
/// A slide that is replaced fires no [`GridSlideFinished`]: only the last slide's event arrives.
/// The glyph's [`GridCell`] keeps the old cell until the slide that finishes sets it.
///
/// A projectile flies at a steady speed and is gone when it arrives:
/// [`at_speed`](Self::at_speed) works out the time from the distance, and
/// [`then_despawn`](Self::then_despawn) removes the glyph after its [`GridSlideFinished`] event.
///
/// ```ignore
/// commands.spawn((
///     Fireball { target: goblin },
///     GridGlyph::new('*', Color::srgb(1.0, 0.5, 0.0)),
///     GridCell::at(player_cell),
///     GridSlide::at_speed(clicked_cell, 20.0).then_despawn(),
///     ChildOf(map_layer),
/// ));
/// ```
///
/// A savestate keeps the elapsed time, so a load mid-slide resumes it.
#[derive(Component, Reflect, Clone, Copy, Debug, PartialEq)]
#[reflect(Component)]
pub struct GridSlide {
    target: IVec2,
    duration_seconds: f32,
    easing: EaseFunction,
    /// Where the slide started, in cells. `None` until the first frame the slide runs, when it
    /// takes the position the glyph was drawn at.
    start: Option<Vec2>,
    elapsed_seconds: f32,
    /// For a slide made by `at_speed`: the speed that sets the duration when the slide starts.
    cells_per_second: Option<f32>,
    /// Whether the glyph is despawned after its finished event was delivered.
    despawn_when_finished: bool,
}

impl GridSlide {
    /// A slide to the cell `target` that takes `seconds` and follows `easing`.
    pub const fn to(target: IVec2, seconds: f32, easing: EaseFunction) -> Self {
        Self {
            target,
            duration_seconds: seconds,
            easing,
            start: None,
            elapsed_seconds: 0.0,
            cells_per_second: None,
            despawn_when_finished: false,
        }
    }

    /// A slide to the cell `target` at a steady `cells_per_second`, for a projectile.
    ///
    /// The duration is worked out on the first frame the slide runs: the straight-line distance
    /// between the place where the glyph is drawn at that moment (its [`GridCell`] when it is not
    /// sliding, or the point it has reached when this slide replaces one in flight, so the speed
    /// stays steady) and `target`, counted in cells of the
    /// glyph's layer (so a diagonal step is about 1.41 cells, and a cell of a narrow font counts as
    /// one cell like any other), divided by the speed. The easing is linear, so the glyph keeps
    /// one speed from start to end. A glyph that is already on the target ends at once. A speed that is zero, negative, or not finite makes the glyph jump at once, and the
    /// event still fires; one warning is logged. Until the slide starts,
    /// [`duration_seconds`](Self::duration_seconds) is 0.
    ///
    /// ```ignore
    /// commands
    ///     .entity(arrow)
    ///     .insert(GridSlide::at_speed(IVec2::new(12, 3), 20.0));
    /// ```
    pub const fn at_speed(target: IVec2, cells_per_second: f32) -> Self {
        Self {
            target,
            duration_seconds: 0.0,
            easing: EaseFunction::Linear,
            start: None,
            elapsed_seconds: 0.0,
            cells_per_second: Some(cells_per_second),
            despawn_when_finished: false,
        }
    }

    /// This slide, and the glyph is despawned (with its children) after the slide ends.
    ///
    /// The despawn comes after the [`GridSlideFinished`] event has been delivered to every
    /// observer, so an observer can still read the glyph's components, such as a projectile's
    /// payload, to start a burst. Commands that an observer queues run before the despawn too. If
    /// an observer gives the glyph a new [`GridSlide`], the glyph stays, and that slide's own
    /// setting decides. An observer may also despawn the glyph itself.
    ///
    /// A slide that replaces this one while it is running (an insert on the glyph) inherits the
    /// despawn, so the glyph still despawns when the replacement ends. Removing the slide, or
    /// letting it end, does not pass the despawn on. To cancel an inherited despawn, call
    /// `remove::<GridSlide>()` on the glyph first, then insert the new slide.
    ///
    /// ```ignore
    /// GridSlide::to(IVec2::new(4, 2), 0.3, EaseFunction::Linear).then_despawn()
    /// ```
    #[must_use]
    pub const fn then_despawn(mut self) -> Self {
        self.despawn_when_finished = true;
        self
    }

    /// The cell the glyph ends on.
    pub const fn target(&self) -> IVec2 {
        self.target
    }

    /// How long the slide takes, in seconds. For a slide made by [`at_speed`](Self::at_speed) it
    /// is 0 until the slide starts.
    pub const fn duration_seconds(&self) -> f32 {
        self.duration_seconds
    }

    /// The speed of a slide made by [`at_speed`](Self::at_speed), or `None` for a slide with a
    /// fixed duration.
    pub const fn cells_per_second(&self) -> Option<f32> {
        self.cells_per_second
    }

    /// Whether the glyph is despawned when the slide ends (see
    /// [`then_despawn`](Self::then_despawn)).
    pub const fn despawns_when_finished(&self) -> bool {
        self.despawn_when_finished
    }

    /// The easing curve.
    pub const fn easing(&self) -> EaseFunction {
        self.easing
    }

    /// How much of the duration has passed, in seconds.
    pub const fn elapsed_seconds(&self) -> f32 {
        self.elapsed_seconds
    }

    /// Whether the duration is a finite number above zero. Any other duration jumps at once.
    fn has_usable_duration(&self) -> bool {
        self.duration_seconds.is_finite() && self.duration_seconds > 0.0
    }

    /// The elapsed time, repaired to zero if a savestate left it not finite or negative.
    fn usable_elapsed_seconds(&self) -> f32 {
        if self.elapsed_seconds.is_finite() {
            self.elapsed_seconds.max(0.0)
        } else {
            0.0
        }
    }

    /// Sets the duration of a slide made by `at_speed` from the distance between `from`, where
    /// the glyph is drawn when the slide starts, and the target. Returns `false` when the speed is not a positive finite
    /// number, in which case the duration is 0 and the glyph jumps. A slide with a fixed duration
    /// is left alone and counts as fine.
    fn resolve_duration(&mut self, from: Vec2) -> bool {
        let Some(speed) = self.cells_per_second else {
            return true;
        };
        if !(speed.is_finite() && speed > 0.0) {
            self.duration_seconds = 0.0;
            return false;
        }
        self.duration_seconds = (self.target.as_vec2() - from).length() / speed;
        true
    }

    /// Whether this is an `at_speed` slide that has not started, so its duration is not known yet.
    const fn awaits_start(&self) -> bool {
        self.start.is_none() && self.cells_per_second.is_some()
    }

    /// Fixes the start of a slide that has not run yet to `current`, the position the glyph is
    /// drawn at. Returns whether this call started the slide.
    fn begin(&mut self, current: Vec2) -> bool {
        if self.start.is_some() {
            return false;
        }
        self.start = Some(current);
        true
    }

    fn is_finished(&self) -> bool {
        !self.has_usable_duration() || self.usable_elapsed_seconds() >= self.duration_seconds
    }

    /// The eased share of the way from the start to the target: 0 at the start, 1 at the end.
    fn progress(&self) -> f32 {
        if self.awaits_start() {
            // The duration is set on the first frame the slide runs; until then the glyph stays put.
            return 0.0;
        }
        if !self.has_usable_duration() {
            return 1.0;
        }
        let linear = (self.usable_elapsed_seconds() / self.duration_seconds).min(1.0);
        self.easing.sample_clamped(linear)
    }

    /// Where the glyph is drawn now, in cells (fractional while it moves). A slide that has not
    /// started yet begins at `fallback_start`.
    fn position(&self, fallback_start: Vec2) -> Vec2 {
        let target = self.target.as_vec2();
        let start = self
            .start
            .filter(|start| start.is_finite())
            .unwrap_or(fallback_start);
        let position = start.lerp(target, self.progress());
        if position.is_finite() {
            position
        } else {
            target
        }
    }
}

/// Triggered on a [`GridGlyph`] entity when its [`GridSlide`] ends. The glyph's [`GridCell`] is
/// already the target cell and the `GridSlide` is already removed, so an observer can start the
/// next slide.
///
/// ```ignore
/// fn on_slide_finished(finished: On<GridSlideFinished>, pieces: Query<&GridCell, With<Piece>>) {
///     let cell = pieces.get(finished.entity);
/// }
/// ```
#[derive(EntityEvent, Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridSlideFinished {
    /// The glyph whose slide ended.
    #[event_target]
    pub entity: Entity,
}

/// Where a glyph was drawn last frame, in cells, so a new slide can start from there. It is NaN
/// until the glyph has been placed once. Derived each frame, so savestates do not keep it.
#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub(super) struct GlyphDrawnCell(Vec2);

impl Default for GlyphDrawnCell {
    fn default() -> Self {
        Self(Vec2::NAN)
    }
}

impl GlyphDrawnCell {
    /// The drawn position, or `cell` for a glyph that was never placed.
    fn or_cell(self, cell: IVec2) -> Vec2 {
        if self.0.is_finite() {
            self.0
        } else {
            cell.as_vec2()
        }
    }
}

/// Marks the quad child that draws its parent glyph. It keeps the quad's size for the cell, so the
/// timed effects can scale the quad on top of it.
#[derive(Component, Debug)]
pub(super) struct GlyphDrawing {
    /// The quad's scale that fits it to the cell, before any effect.
    pub(super) base_scale: Vec3,
}

#[cfg(test)]
impl Default for GlyphDrawing {
    fn default() -> Self {
        Self {
            base_scale: Vec3::ONE,
        }
    }
}

/// The glyph's color and atlas spot as the shader reads them. Only a `vec4` and a `u32`, so the
/// layout is the same under WebGL2's uniform rules.
#[derive(ShaderType, Clone, Copy, Debug, PartialEq)]
pub(crate) struct GridGlyphPaint {
    /// Linear RGBA.
    color: Vec4,
    /// The atlas spot of the glyph to draw.
    spot: u32,
}

impl GridGlyphPaint {
    fn new(spot: u32, foreground: Color) -> Self {
        Self {
            color: Self::vector_of(foreground),
            spot,
        }
    }

    /// The linear RGBA the shader reads for `color`.
    pub(super) fn vector_of(color: Color) -> Vec4 {
        let linear = color.to_linear();
        Vec4::new(linear.red, linear.green, linear.blue, linear.alpha)
    }

    /// The linear RGBA that is drawn now.
    pub(super) const fn color(&self) -> Vec4 {
        self.color
    }

    /// Replaces the linear RGBA that is drawn.
    pub(super) const fn set_color(&mut self, color: Vec4) {
        self.color = color;
    }
}

/// Draws one glyph of the font's atlas, tinted with the foreground color, on a quad.
#[derive(Asset, TypePath, AsBindGroup, Clone, Debug)]
pub(crate) struct GridGlyphMaterial {
    /// The glyph atlas of the layer's font, an array texture with many glyphs per layer.
    #[texture(0, dimension = "2d_array")]
    pub(crate) atlas: Handle<Image>,
    /// Where each glyph sits in the atlas.
    #[uniform(1)]
    pub(crate) settings: GridMaterialSettings,
    /// The glyph to draw and its color.
    #[uniform(2)]
    pub(crate) glyph: GridGlyphPaint,
    /// The rectangle the glyph is clipped to, if its layer has bounds.
    #[uniform(3)]
    pub(crate) clip: GridMaterialClip,
    /// The layer's, the stack's, and the screen's color effects. Only the foreground part is used.
    /// A new material has none; the effects system writes the current ones in the same frame,
    /// before the first draw.
    #[uniform(4)]
    pub(crate) effects: GridMaterialEffects,
}

impl GridGlyphMaterial {
    /// A material for the atlas laid out as `layout` with `glyph_count` spots that draws the spot
    /// `spot` in `foreground`, with no clip.
    pub(super) fn new(
        atlas: Handle<Image>,
        layout: &AtlasLayout,
        glyph_count: u32,
        spot: u32,
        foreground: Color,
    ) -> Self {
        Self {
            atlas,
            settings: GridMaterialSettings::new(layout, glyph_count),
            glyph: GridGlyphPaint::new(spot, foreground),
            clip: GridMaterialClip::NONE,
            effects: GridMaterialEffects::NEUTRAL,
        }
    }

    /// Whether `other` draws the same pixels, ignoring the clip and the color effects.
    fn paints_like(&self, other: &Self) -> bool {
        self.atlas == other.atlas && self.settings == other.settings && self.glyph == other.glyph
    }
}

impl Material2d for GridGlyphMaterial {
    fn fragment_shader() -> ShaderRef {
        ShaderRef::Path(
            AssetPath::from_path_buf(embedded_path!("grid_glyph.wesl")).with_source("embedded"),
        )
    }

    fn alpha_mode(&self) -> AlphaMode2d {
        AlphaMode2d::Blend
    }
}

/// A glyph's material is not in `Assets<GridGlyphMaterial>`.
#[derive(Debug)]
pub(super) struct GlyphMaterialMissing;

impl fmt::Display for GlyphMaterialMissing {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "a glyph's material is not in Assets<GridGlyphMaterial>"
        )
    }
}

impl std::error::Error for GlyphMaterialMissing {}

/// Left on a glyph when a [`GridSlide`] that despawned it is replaced, until the replacing slide
/// takes the despawn over. Saved, so a load between the two still ends with the despawn.
#[derive(Component, Reflect, Clone, Copy, Debug, Default)]
#[reflect(Component, Default)]
pub(super) struct CarriedSlideDespawn;

/// Everything glyphs do without a renderer: the saved and rebuilt types, slides, the orphan
/// warning, and (through the effects half) glyph effects and their despawns. It is added by
/// `add_headless_parts`, which both terminal plugins call, so [`GridGlyphPlugin`] must not repeat
/// any of it and a headless app sees slides and effects finish.
pub(super) fn add_grid_glyph_logic(app: &mut App) {
    app.register_saved_component::<GridGlyph>()
        .register_saved_component::<GridCell>()
        .register_saved_component::<GridSlide>()
        .register_saved_component::<CarriedSlideDespawn>()
        .register_rebuilt_component::<GlyphDrawnCell>()
        .register_rebuilt_component::<GlyphDrawing>()
        .register_rebuilt_component::<MeshMaterial2d<GridGlyphMaterial>>()
        .add_observer(carry_slide_despawn)
        .add_observer(drop_carried_slide_despawn)
        .add_systems(Update, (advance_grid_slides, warn_orphan_glyphs));
    add_glyph_effect_logic(app);
}

/// Remembers that a slide which is about to be replaced or removed despawned its glyph, so the
/// slide that replaces it keeps doing so.
fn carry_slide_despawn(
    replaced: On<Discard<GridSlide>>,
    slides: Query<&GridSlide>,
    mut commands: Commands,
) {
    if slides
        .get(replaced.entity)
        .is_ok_and(|slide| slide.despawn_when_finished)
    {
        // The glyph may be despawning right now, so a missing entity is expected here.
        commands
            .entity(replaced.entity)
            .try_insert(CarriedSlideDespawn);
    }
}

/// Forgets the carried despawn when the slide is removed for good, so a slide that ended or was
/// cancelled does not pass its despawn on to a much later one.
///
/// A removal fires `Discard` first, whose observer only queues the marker, so the marker is not
/// there yet when this runs. The removal is queued unconditionally and runs after that insert;
/// `try_remove` does nothing when the marker or the entity is already gone. A replacement fires
/// only `Discard`, so the marker stays for the new slide.
fn drop_carried_slide_despawn(removed: On<Remove<GridSlide>>, mut commands: Commands) {
    commands
        .entity(removed.entity)
        .try_remove::<CarriedSlideDespawn>();
}

/// Embeds the glyph shader, registers the glyph material, and runs the systems that place, draw,
/// and clip glyphs. The slide and effect logic lives in `add_grid_glyph_logic`.
pub(crate) struct GridGlyphPlugin;

impl Plugin for GridGlyphPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "grid_glyph.wesl");
        app.add_plugins((
            Material2dPlugin::<GridGlyphMaterial>::default(),
            GridGlyphEffectsPlugin,
        ))
        .add_systems(
            PostUpdate,
            (
                // Glyph drawings look glyphs up in atlases that the grid sync fills, and the atlas
                // resize must see what they add. New quads must get their visibility this frame.
                sync_glyph_drawings
                    .after(TerminalSystems::SyncGrids)
                    .before(super::font_atlas::resize_grown_atlases)
                    .before(TransformSystems::Propagate)
                    .before(bevy::camera::visibility::VisibilitySystems::VisibilityPropagate),
                place_grid_glyphs.before(TransformSystems::Propagate),
                update_glyph_clips
                    .after(TransformSystems::Propagate)
                    .before(AssetEventSystems),
            ),
        );
    }
}

type SlidingGlyphs = (
    Entity,
    &'static mut GridCell,
    &'static mut GridSlide,
    &'static GlyphDrawnCell,
    Has<CarriedSlideDespawn>,
);

/// Moves every running slide on by the frame's virtual time, and ends the ones that are done:
/// the glyph gets its target cell, loses the slide, and gets a [`GridSlideFinished`].
pub(super) fn advance_grid_slides(
    time: Res<Time>,
    mut glyphs: Query<SlidingGlyphs>,
    mut commands: Commands,
) {
    let delta_seconds = if time.delta_secs().is_finite() {
        time.delta_secs().max(0.0)
    } else {
        0.0
    };
    for (entity, mut cell, mut slide, drawn, carried_despawn) in &mut glyphs {
        if slide.start.is_none() {
            if carried_despawn {
                slide.despawn_when_finished = true;
                commands.entity(entity).try_remove::<CarriedSlideDespawn>();
            }
            if !slide.resolve_duration(drawn.or_cell(cell.cell())) {
                warn!(
                    "GridSlide on {entity} has a speed that is not a positive finite number; the \
                     glyph jumps"
                );
            }
        }
        if slide.begin(drawn.or_cell(cell.cell())) && !slide.duration_seconds.is_finite() {
            warn!("GridSlide on {entity} has a duration that is not finite; the glyph jumps");
        }
        slide.elapsed_seconds = slide.usable_elapsed_seconds() + delta_seconds;
        if slide.is_finished() {
            if cell.cell() != slide.target {
                cell.set_cell(slide.target);
            }
            commands.queue(move |world: &mut World| end_finished_slide(world, entity));
        }
    }
}

/// Removes the glyph's slide and triggers [`GridSlideFinished`], but only if the slide still on
/// the entity is one that ran and is done. A caller may have inserted a replacement after this
/// frame's advance; that one must survive and end with its own event.
///
/// A slide that asked to despawn its glyph does so after the observers have run, so they can read
/// the glyph's components. The glyph stays if an observer gave it a new slide.
fn end_finished_slide(world: &mut World, entity: Entity) {
    let despawn_after = world
        .get::<GridSlide>(entity)
        .filter(|slide| slide.start.is_some() && slide.is_finished())
        .map(|slide| slide.despawn_when_finished);
    let Some(despawn_after) = despawn_after else {
        return;
    };
    world.entity_mut(entity).remove::<GridSlide>();
    world.trigger(GridSlideFinished { entity });
    if despawn_after {
        // Queued after the commands that the observers queued, so those still find the glyph.
        world.commands().queue(move |world: &mut World| {
            // An observer may have despawned the glyph itself, which is a normal way to end a
            // projectile; one that sent it on with a new slide keeps it alive.
            if let Ok(glyph) = world.get_entity_mut(entity)
                && !glyph.contains::<GridSlide>()
            {
                glyph.despawn();
            }
        });
    }
}

/// Warns once for each glyph that has no parent at all.
fn warn_orphan_glyphs(
    glyphs: Query<Entity, (With<GridGlyph>, Without<ChildOf>)>,
    mut warned: Local<EntityHashSet>,
) {
    warned.retain(|&glyph| glyphs.contains(glyph));
    for glyph in &glyphs {
        if warned.insert(glyph) {
            warn!(
                "GridGlyph {glyph} has no parent layer, so it is not drawn; spawn it with \
                 ChildOf(layer)"
            );
        }
    }
}

/// The z step between two sibling glyphs of one layer: later children draw above earlier ones.
const GLYPH_SIBLING_STEP: f32 = LAYER_DEPTH_STEP / 4096.0;

/// How many sibling glyphs get distinct depths. With `GLYPH_SIBLING_STEP`, the last one still
/// sits below three quarters of a layer step, so no glyph reaches the next layer. Glyphs after
/// that many siblings share the depth of the last one.
const DISTINCT_GLYPH_SIBLINGS: usize = 1024;

/// The depth of the glyph that is the `sibling_index`-th child of its layer (0 for the first):
/// `GLYPH_DEPTH + min(sibling_index, 1023) * GLYPH_SIBLING_STEP`. It always lies inside
/// (0, `LAYER_DEPTH_STEP`), above the layer's cells and below the next layer.
fn glyph_depth(sibling_index: usize) -> f32 {
    let capped = sibling_index.min(DISTINCT_GLYPH_SIBLINGS - 1);
    // The cap is below `u16::MAX`, so the conversion cannot fail.
    GLYPH_DEPTH + f32::from(u16::try_from(capped).unwrap_or(u16::MAX)) * GLYPH_SIBLING_STEP
}

/// The glyph's translation inside its layer: the center of the cell at `cells` (fractional while
/// sliding), moved by the glyph's and the layer's pixel offsets, at the depth of its place among
/// the layer's children. The layer's origin is its top-left corner, so `y` grows down in cells and
/// up in the world.
fn glyph_translation(
    cells: Vec2,
    pixel_offset: Vec2,
    cell_size: UVec2,
    layer_pixel_offset: Vec2,
    sibling_index: usize,
) -> Vec3 {
    let center =
        (cells + Vec2::splat(0.5)) * cell_size.as_vec2() + pixel_offset + layer_pixel_offset;
    Vec3::new(center.x, -center.y, glyph_depth(sibling_index))
}

type PlacedGlyphs = (
    Entity,
    &'static GridCell,
    Option<&'static GridSlide>,
    &'static mut GlyphDrawnCell,
    &'static ChildOf,
    &'static mut Transform,
);

/// Puts every glyph at its drawn position in its layer, and at the depth of its place among the
/// layer's children (see [`glyph_depth`]). Runs before transform propagation, and writes only
/// when the wanted value differs.
///
/// The places are worked out again whenever the children of any layer changed (a spawn, a despawn,
/// a reparent, or a reorder all change them), or an entity became a layer (it may have had
/// children before), so a glyph's depth follows its place at once. Watching only the entities
/// that are layers keeps the check cheap: glyph drawings and other entities with children are
/// not visited.
///
/// A glyph whose parent is not a layer, or whose layer's font is not loaded yet (so its cell size
/// is unknown), is left alone. [`sync_glyph_drawings`] warns about a parent that is not a layer.
fn place_grid_glyphs(
    mut glyphs: Query<PlacedGlyphs, With<GridGlyph>>,
    layers: Query<(&GridCellSize, Option<&LayerOffset>), With<TerminalGrid>>,
    families: Query<Ref<Children>, With<TerminalGrid>>,
    new_layers: Query<(), Added<TerminalGrid>>,
    mut sibling_indices: Local<EntityHashMap<usize>>,
) {
    if !new_layers.is_empty() || families.iter().any(|children| children.is_changed()) {
        sibling_indices.clear();
        for children in &families {
            for (index, child) in children.iter().enumerate() {
                sibling_indices.insert(child, index);
            }
        }
    }
    for (entity, cell, slide, mut drawn, parent, mut transform) in &mut glyphs {
        let Ok((cell_size, layer_offset)) = layers.get(parent.parent()) else {
            continue;
        };
        let Some(cell_size) = cell_size.get() else {
            continue;
        };
        let position = match slide {
            Some(slide) => slide.position(drawn.or_cell(cell.cell())),
            None => cell.cell().as_vec2(),
        };
        let layer_pixel_offset = layer_offset.map_or(Vec2::ZERO, LayerOffset::effective_pixels);
        let translation = glyph_translation(
            position,
            cell.effective_pixel_offset(),
            cell_size,
            layer_pixel_offset,
            sibling_indices.get(&entity).copied().unwrap_or_default(),
        );
        if transform.translation != translation {
            transform.translation = translation;
        }
        if drawn.0 != position {
            drawn.0 = position;
        }
    }
}

/// What a glyph's drawing needs from its layer's font.
struct GlyphLook {
    material: GridGlyphMaterial,
    cell_size: UVec2,
}

/// The atlas spot that draws `character`: the left half for a wide character, else the whole
/// glyph.
fn spot_for_glyph(atlas: &mut FontAtlas, font: &LoadedFont, character: char) -> u32 {
    let half = if character.width() == Some(2) {
        GlyphHalf::Left
    } else {
        GlyphHalf::Whole
    };
    atlas.spot_for_half(font, character, half)
}

/// Finds the font, atlas, and cell size of a glyph's layer.
#[derive(SystemParam)]
pub(super) struct GlyphAtlasAccess<'w, 's> {
    layers: Query<'w, 's, (), With<TerminalGrid>>,
    layer_fonts: Query<'w, 's, Ref<'static, GridFont>, With<TerminalGrid>>,
    glyph_fonts: Res<'w, GlyphFonts>,
    font_atlases: ResMut<'w, FontAtlases>,
    /// The generation of each font's atlas when its glyphs last looked at it.
    seen_generations: Local<'s, HashMap<GridFont, u32>>,
}

impl GlyphAtlasAccess<'_, '_> {
    /// The font of `layer` and its atlas generation, when that generation differs from the one
    /// the glyphs last saw. The atlas grows (and its sent layout and capacity change) without
    /// `GlyphFonts` changing, and a glyph material built from the old layout would then describe a
    /// texture the GPU no longer has. Watching the generation, not whether `FontAtlases` was
    /// touched, keeps glyphs idle while other systems only add glyphs within the capacity.
    fn stale_generation(&self, layer: Entity) -> Option<(GridFont, u32)> {
        let font = self.layer_fonts.get(layer).ok()?;
        let generation = self.font_atlases.get(&font)?.generation();
        (self.seen_generations.get(&*font) != Some(&generation))
            .then(|| ((*font).clone(), generation))
    }

    fn record_generations(&mut self, seen: HashMap<GridFont, u32>) {
        self.seen_generations.extend(seen);
    }

    fn is_layer(&self, layer: Entity) -> bool {
        self.layers.contains(layer)
    }

    fn layer_font_changed(&self, layer: Entity) -> bool {
        self.layer_fonts
            .get(layer)
            .is_ok_and(|font| font.is_changed())
    }

    fn fonts_changed(&self) -> bool {
        self.glyph_fonts.is_changed()
    }

    /// The material and cell size for `glyph` on `layer`, adding the glyph to the font's atlas
    /// the first time it is drawn. `None` while the layer has no font yet or the font is still
    /// loading, which is normal at startup: the glyph is drawn when the font is ready.
    fn look(&mut self, layer: Entity, glyph: &GridGlyph) -> Option<GlyphLook> {
        let font = self.layer_fonts.get(layer).ok()?;
        let loaded = self.glyph_fonts.get(&font)?;
        let atlas = self.font_atlases.get_mut(&font)?;
        let spot = spot_for_glyph(atlas, loaded, glyph.character());
        Some(GlyphLook {
            material: GridGlyphMaterial::new(
                atlas.image().clone(),
                atlas.layout(),
                atlas.glyph_capacity(),
                spot,
                glyph.foreground(),
            ),
            cell_size: loaded.cell_size(),
        })
    }
}

/// The one quad every glyph drawing shares: 1 by 1, scaled to the cell size by each drawing.
#[derive(SystemParam)]
pub(super) struct GlyphQuad<'w, 's> {
    meshes: ResMut<'w, Assets<Mesh>>,
    cached: Local<'s, Option<Handle<Mesh>>>,
}

impl GlyphQuad<'_, '_> {
    fn handle(&mut self) -> Handle<Mesh> {
        let meshes = &mut self.meshes;
        self.cached
            .get_or_insert_with(|| meshes.add(Rectangle::new(1.0, 1.0)))
            .clone()
    }
}

type GlyphData = (Entity, Ref<'static, GridGlyph>, Ref<'static, ChildOf>);

type GlyphDrawingData = (
    Entity,
    &'static ChildOf,
    &'static MeshMaterial2d<GridGlyphMaterial>,
    &'static mut GlyphDrawing,
);

/// Gives every glyph its quad child and keeps the quad's material and size current.
///
/// The work runs for glyphs without a quad, and for glyphs whose character, color, parent, layer
/// font, or loaded fonts changed. A glyph whose parent is not a layer logs one warning. A glyph
/// whose layer's font is still loading is tried again when the fonts change. The quad of a glyph
/// that is no longer a [`GridGlyph`] under a layer (reparented, orphaned, or stripped of the
/// component) is despawned.
///
/// # Errors
///
/// Returns an error when a glyph's material is gone from its asset collection.
pub(super) fn sync_glyph_drawings(
    glyphs: Query<GlyphData>,
    mut drawings: Query<GlyphDrawingData, With<GlyphDrawing>>,
    mut access: GlyphAtlasAccess,
    mut materials: ResMut<Assets<GridGlyphMaterial>>,
    mut quad: GlyphQuad,
    mut commands: Commands,
    mut warned: Local<EntityHashSet>,
) -> Result {
    warned.retain(|&glyph| glyphs.contains(glyph));
    let mut seen_now: HashMap<GridFont, u32> = HashMap::new();
    let drawing_of_glyph: EntityHashMap<Entity> = drawings
        .iter()
        .map(|(drawing, parent, _, _)| (parent.parent(), drawing))
        .collect();
    let mut laid_out = EntityHashSet::default();
    for (glyph_entity, glyph, parent) in &glyphs {
        let layer = parent.parent();
        if !access.is_layer(layer) {
            if warned.insert(glyph_entity) {
                warn!(
                    "GridGlyph {glyph_entity} is not a child of a layer (an entity with a \
                     TerminalGrid), so it is not drawn; a likely mistake is making it a child \
                     of a GridStack instead of one of the stack's layers"
                );
            }
            continue;
        }
        laid_out.insert(glyph_entity);
        warned.remove(&glyph_entity);
        let drawing = drawing_of_glyph.get(&glyph_entity).copied();
        let stale_generation = access.stale_generation(layer);
        let up_to_date = drawing.is_some()
            && !glyph.is_changed()
            && !parent.is_changed()
            && !access.layer_font_changed(layer)
            && !access.fonts_changed()
            && stale_generation.is_none();
        seen_now.extend(stale_generation);
        if up_to_date {
            continue;
        }
        let Some(look) = access.look(layer, &glyph) else {
            continue;
        };
        let scale = look.cell_size.as_vec2().extend(1.0);
        match drawing {
            Some(drawing_entity) => {
                let (_, _, handle, mut drawing) = drawings.get_mut(drawing_entity)?;
                if drawing.base_scale != scale {
                    drawing.base_scale = scale;
                }
                let current = materials.get(&handle.0).ok_or(GlyphMaterialMissing)?;
                if !current.paints_like(&look.material) {
                    let mut material = materials.get_mut(&handle.0).ok_or(GlyphMaterialMissing)?;
                    material.atlas = look.material.atlas;
                    material.settings = look.material.settings;
                    material.glyph = look.material.glyph;
                }
            }
            None => {
                commands.spawn((
                    ChildOf(glyph_entity),
                    rebuilt_child(),
                    GlyphDrawing { base_scale: scale },
                    // The glyph entity is what a caller works with; the quad must not be hit by
                    // mesh picking.
                    Pickable::IGNORE,
                    DrawnDepth::default(),
                    Mesh2d(quad.handle()),
                    MeshMaterial2d(materials.add(look.material)),
                    Transform::from_scale(scale),
                    Visibility::Inherited,
                ));
            }
        }
    }
    despawn_unplaced_drawings(&drawing_of_glyph, &laid_out, commands.reborrow());
    access.record_generations(seen_now);
    Ok(())
}

/// Despawns the drawing of every glyph that is not laid out under a layer now: one that moved to a
/// parent that is not a layer, lost its parent, or lost its [`GridGlyph`]. Without this the quad
/// stays on the glyph entity and keeps drawing a glyph that is no longer shown. A glyph that
/// becomes valid again gets a new drawing from [`sync_glyph_drawings`].
fn despawn_unplaced_drawings(
    drawing_of_glyph: &EntityHashMap<Entity>,
    laid_out: &EntityHashSet,
    mut commands: Commands,
) {
    for (glyph, drawing) in drawing_of_glyph {
        if !laid_out.contains(glyph) {
            commands.entity(*drawing).try_despawn();
        }
    }
}

type GlyphDrawingClipData = (&'static ChildOf, &'static MeshMaterial2d<GridGlyphMaterial>);

/// Writes each glyph drawing's clip into its material, only when it differs. A glyph on a layer
/// with no bounds, or whose clip cannot be known yet, gets no clip.
///
/// A drawing whose glyph is not a child of a layer yet is skipped: [`sync_glyph_drawings`] warns
/// about a parent that is not a layer, and a savestate load restores a glyph before its layer.
///
/// # Errors
///
/// Returns an error when a glyph's material is gone from its asset collection.
fn update_glyph_clips(
    drawings: Query<GlyphDrawingClipData, With<GlyphDrawing>>,
    glyphs: Query<&ChildOf, With<GridGlyph>>,
    layers: Query<Option<&LayerBounds>, With<TerminalGrid>>,
    clips: LayerClips,
    mut materials: ResMut<Assets<GridGlyphMaterial>>,
) -> Result {
    for (drawing_parent, material) in &drawings {
        let Ok(glyph_parent) = glyphs.get(drawing_parent.parent()) else {
            continue;
        };
        let layer = glyph_parent.parent();
        let Ok(bounds) = layers.get(layer) else {
            continue;
        };
        let wanted = bounds
            .and_then(|bounds| clips.clip_for(layer, bounds))
            .map_or(GridMaterialClip::NONE, LayerClip::to_uniform);
        // Bevy uploads a flagged material again, so only a real change may take `get_mut`.
        if materials.get(&material.0).ok_or(GlyphMaterialMissing)?.clip != wanted {
            materials
                .get_mut(&material.0)
                .ok_or(GlyphMaterialMissing)?
                .clip = wanted;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use bevy::{
        ecs::system::RunSystemOnce,
        reflect::{FromReflect, PartialReflect},
    };

    use super::*;
    use crate::terminal::{Cell, font::roomy_test_font_with_atlas};

    #[derive(Resource, Default)]
    struct FinishedCount(u32);

    fn slide_app() -> App {
        let mut app = App::new();
        app.init_resource::<Time>().init_resource::<FinishedCount>();
        add_grid_glyph_logic(&mut app);
        app.add_observer(
            |_finished: On<GridSlideFinished>, mut count: ResMut<FinishedCount>| {
                count.0 += 1;
            },
        );
        app
    }

    fn spawn_despawning_slide(app: &mut App, target: IVec2) -> Entity {
        app.world_mut()
            .spawn((
                GridGlyph::new('a', Color::WHITE),
                GridCell::at(IVec2::ZERO),
                GridSlide::to(target, 1.0, EaseFunction::Linear).then_despawn(),
            ))
            .id()
    }

    fn tick(app: &mut App, seconds: f32) {
        app.world_mut()
            .resource_mut::<Time>()
            .advance_by(Duration::from_secs_f32(seconds));
        app.update();
    }

    fn finished_count(app: &App) -> u32 {
        app.world().resource::<FinishedCount>().0
    }

    fn assert_near(actual: Vec2, expected: Vec2) {
        assert!(
            actual.abs_diff_eq(expected, 1e-4),
            "{actual} is not near {expected}"
        );
    }

    #[test]
    fn a_slide_eases_from_its_start_to_its_target() {
        let start = Vec2::new(0.0, 0.0);
        let mut slide = GridSlide::to(IVec2::new(4, 2), 1.0, EaseFunction::Linear);
        assert_near(slide.position(start), start);
        slide.elapsed_seconds = 0.5;
        assert_near(slide.position(start), Vec2::new(2.0, 1.0));
        slide.elapsed_seconds = 1.0;
        assert_near(slide.position(start), Vec2::new(4.0, 2.0));
        slide.elapsed_seconds = 9.0;
        assert_near(slide.position(start), Vec2::new(4.0, 2.0));

        let mut eased = GridSlide::to(IVec2::new(4, 0), 1.0, EaseFunction::QuadraticOut);
        eased.elapsed_seconds = 0.5;
        assert_near(eased.position(start), Vec2::new(3.0, 0.0));
    }

    #[test]
    fn a_started_slide_keeps_its_own_start() {
        let mut slide = GridSlide::to(IVec2::new(2, 0), 1.0, EaseFunction::Linear);
        assert!(slide.begin(Vec2::new(1.0, 1.0)));
        assert!(!slide.begin(Vec2::new(9.0, 9.0)));
        assert_near(slide.position(Vec2::new(5.0, 5.0)), Vec2::new(1.0, 1.0));
    }

    #[test]
    fn finishing_sets_the_cell_removes_the_slide_and_triggers_once() {
        let mut app = slide_app();
        let glyph = app
            .world_mut()
            .spawn((
                GridGlyph::new('a', Color::WHITE),
                GridCell::at(IVec2::ZERO),
                GridSlide::to(IVec2::new(2, 0), 1.0, EaseFunction::Linear),
            ))
            .id();
        tick(&mut app, 0.5);
        assert!(app.world().get::<GridSlide>(glyph).is_some());
        assert_eq!(finished_count(&app), 0);
        assert_eq!(
            app.world().get::<GridCell>(glyph).map(GridCell::cell),
            Some(IVec2::ZERO)
        );
        tick(&mut app, 0.6);
        assert!(app.world().get::<GridSlide>(glyph).is_none());
        assert_eq!(finished_count(&app), 1);
        assert_eq!(
            app.world().get::<GridCell>(glyph).map(GridCell::cell),
            Some(IVec2::new(2, 0))
        );
        tick(&mut app, 0.5);
        assert_eq!(finished_count(&app), 1);
    }

    #[test]
    fn a_replacement_slide_survives_the_end_of_the_slide_it_replaced() {
        let mut app = slide_app();
        let glyph = app
            .world_mut()
            .spawn((
                GridGlyph::new('a', Color::WHITE),
                GridCell::at(IVec2::ZERO),
                GridSlide::to(IVec2::new(1, 0), 1.0, EaseFunction::Linear),
            ))
            .id();
        // The first slide ran and is done; the caller then inserts a replacement in the same
        // frame, before the queued end of the first slide is applied.
        let mut done = GridSlide::to(IVec2::new(1, 0), 1.0, EaseFunction::Linear);
        done.start = Some(Vec2::ZERO);
        done.elapsed_seconds = 1.0;
        app.world_mut().entity_mut(glyph).insert(done);
        app.world_mut().entity_mut(glyph).insert(GridSlide::to(
            IVec2::new(0, 3),
            1.0,
            EaseFunction::Linear,
        ));
        end_finished_slide(app.world_mut(), glyph);
        assert!(app.world().get::<GridSlide>(glyph).is_some());
        assert_eq!(finished_count(&app), 0);

        tick(&mut app, 0.0);
        tick(&mut app, 1.5);
        assert!(app.world().get::<GridSlide>(glyph).is_none());
        assert_eq!(finished_count(&app), 1);
        assert_eq!(
            app.world().get::<GridCell>(glyph).map(GridCell::cell),
            Some(IVec2::new(0, 3))
        );

        // A slide that ran and is done is ended by the same function.
        app.world_mut().entity_mut(glyph).insert(done);
        end_finished_slide(app.world_mut(), glyph);
        assert!(app.world().get::<GridSlide>(glyph).is_none());
        assert_eq!(finished_count(&app), 2);
    }

    #[test]
    fn drawings_of_glyphs_that_are_not_laid_out_are_despawned() {
        let mut world = World::new();
        let kept_glyph = world.spawn_empty().id();
        let lost_glyph = world.spawn_empty().id();
        let kept_drawing = world.spawn(ChildOf(kept_glyph)).id();
        let lost_drawing = world.spawn(ChildOf(lost_glyph)).id();
        let drawing_of_glyph: EntityHashMap<Entity> =
            [(kept_glyph, kept_drawing), (lost_glyph, lost_drawing)]
                .into_iter()
                .collect();
        let laid_out: EntityHashSet = [kept_glyph].into_iter().collect();
        world
            .run_system_once(move |commands: Commands| {
                despawn_unplaced_drawings(&drawing_of_glyph, &laid_out, commands);
            })
            .expect("the sweep runs");
        assert!(world.get_entity(kept_drawing).is_ok());
        assert!(world.get_entity(lost_drawing).is_err());
    }

    #[test]
    fn a_finished_despawning_slide_still_despawns_its_glyph() {
        let mut app = slide_app();
        let glyph = spawn_despawning_slide(&mut app, IVec2::new(2, 0));
        tick(&mut app, 0.5);
        assert!(app.world().get_entity(glyph).is_ok());
        tick(&mut app, 0.6);
        tick(&mut app, 0.0);
        assert_eq!(finished_count(&app), 1);
        assert!(app.world().get_entity(glyph).is_err());
    }

    #[test]
    fn a_slide_that_replaces_a_despawning_slide_inherits_the_despawn() {
        let mut app = slide_app();
        let glyph = spawn_despawning_slide(&mut app, IVec2::new(2, 0));
        tick(&mut app, 0.5);
        app.world_mut().entity_mut(glyph).insert(GridSlide::to(
            IVec2::new(0, 3),
            1.0,
            EaseFunction::Linear,
        ));
        tick(&mut app, 0.0);
        let inherits = app
            .world()
            .get::<GridSlide>(glyph)
            .map(GridSlide::despawns_when_finished);
        assert_eq!(inherits, Some(true));
        assert!(!app.world().entity(glyph).contains::<CarriedSlideDespawn>());
        tick(&mut app, 1.5);
        tick(&mut app, 0.0);
        assert_eq!(finished_count(&app), 1);
        assert!(app.world().get_entity(glyph).is_err());
    }

    #[test]
    fn a_removed_despawning_slide_does_not_pass_its_despawn_on() {
        let mut app = slide_app();
        let glyph = spawn_despawning_slide(&mut app, IVec2::new(2, 0));
        tick(&mut app, 0.5);
        app.world_mut().entity_mut(glyph).remove::<GridSlide>();
        tick(&mut app, 0.0);
        assert!(!app.world().entity(glyph).contains::<CarriedSlideDespawn>());
        app.world_mut().entity_mut(glyph).insert(GridSlide::to(
            IVec2::new(1, 0),
            1.0,
            EaseFunction::Linear,
        ));
        tick(&mut app, 0.0);
        tick(&mut app, 1.5);
        tick(&mut app, 0.0);
        assert!(app.world().get_entity(glyph).is_ok());
        assert_eq!(finished_count(&app), 1);
    }

    #[test]
    fn despawning_a_glyph_mid_slide_does_not_panic() {
        let mut app = slide_app();
        let glyph = spawn_despawning_slide(&mut app, IVec2::new(2, 0));
        tick(&mut app, 0.5);
        app.world_mut().entity_mut(glyph).despawn();
        tick(&mut app, 0.1);
        tick(&mut app, 0.1);
        assert!(app.world().get_entity(glyph).is_err());
        assert_eq!(finished_count(&app), 0);
    }

    #[test]
    fn a_zero_second_or_non_finite_slide_jumps_at_once_and_still_triggers() {
        for seconds in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            let mut app = slide_app();
            let glyph = app
                .world_mut()
                .spawn((
                    GridGlyph::new('a', Color::WHITE),
                    GridSlide::to(IVec2::new(3, 1), seconds, EaseFunction::Linear),
                ))
                .id();
            tick(&mut app, 0.016);
            assert!(app.world().get::<GridSlide>(glyph).is_none(), "{seconds}");
            assert_eq!(finished_count(&app), 1, "{seconds}");
            assert_eq!(
                app.world().get::<GridCell>(glyph).map(GridCell::cell),
                Some(IVec2::new(3, 1)),
                "{seconds}"
            );
        }
    }

    #[test]
    fn a_speed_slide_that_replaces_one_in_flight_measures_from_the_drawn_position() {
        let mut app = slide_app();
        app.add_systems(PostUpdate, place_grid_glyphs);
        let layer = app
            .world_mut()
            .spawn((
                TerminalGrid::new(8, 8, Cell::default()),
                GridCellSize::known(UVec2::new(16, 16)),
            ))
            .id();
        let glyph = app
            .world_mut()
            .spawn((
                GridGlyph::new('a', Color::WHITE),
                GridCell::at(IVec2::ZERO),
                GridSlide::to(IVec2::new(4, 0), 1.0, EaseFunction::Linear),
                ChildOf(layer),
            ))
            .id();
        tick(&mut app, 0.0);
        tick(&mut app, 0.5);
        // The glyph is drawn at cell 2, 0 while its GridCell is still 0, 0.
        app.world_mut()
            .entity_mut(glyph)
            .insert(GridSlide::at_speed(IVec2::new(2, 4), 2.0));
        tick(&mut app, 0.0);
        // 4 cells from the drawn position at 2 cells a second; from 0, 0 it would be 2.24 s.
        let duration = app
            .world()
            .get::<GridSlide>(glyph)
            .map(GridSlide::duration_seconds);
        assert_eq!(duration, Some(2.0));
    }

    #[test]
    fn a_second_slide_mid_way_starts_from_the_drawn_position() {
        let mut app = slide_app();
        app.add_systems(PostUpdate, place_grid_glyphs);
        let layer = app
            .world_mut()
            .spawn((
                TerminalGrid::new(8, 8, Cell::default()),
                GridCellSize::known(UVec2::new(16, 16)),
            ))
            .id();
        let glyph = app
            .world_mut()
            .spawn((
                GridGlyph::new('a', Color::WHITE),
                GridCell::at(IVec2::ZERO),
                GridSlide::to(IVec2::new(4, 0), 1.0, EaseFunction::Linear),
                ChildOf(layer),
            ))
            .id();
        tick(&mut app, 0.0);
        tick(&mut app, 0.5);
        let translation = |app: &App| {
            app.world()
                .get::<Transform>(glyph)
                .map(|transform| transform.translation)
        };
        // Cell 2 is drawn centered: (2 + 0.5) * 16 pixels right, half a cell down.
        assert_eq!(translation(&app), Some(Vec3::new(40.0, -8.0, GLYPH_DEPTH)));

        app.world_mut().entity_mut(glyph).insert(GridSlide::to(
            IVec2::new(2, 4),
            1.0,
            EaseFunction::Linear,
        ));
        tick(&mut app, 0.0);
        let started_from = app
            .world()
            .get::<GridSlide>(glyph)
            .and_then(|slide| slide.start);
        assert_eq!(started_from, Some(Vec2::new(2.0, 0.0)));
        assert_eq!(translation(&app), Some(Vec3::new(40.0, -8.0, GLYPH_DEPTH)));
        tick(&mut app, 0.5);
        assert_eq!(translation(&app), Some(Vec3::new(40.0, -40.0, GLYPH_DEPTH)));
    }

    #[test]
    fn a_glyph_sits_at_the_center_of_its_cell_above_its_layer_and_below_the_next() {
        assert_eq!(
            glyph_translation(
                Vec2::new(1.0, 2.0),
                Vec2::ZERO,
                UVec2::new(16, 16),
                Vec2::ZERO,
                0
            ),
            Vec3::new(24.0, -40.0, GLYPH_DEPTH)
        );
        assert_eq!(
            glyph_translation(
                Vec2::ZERO,
                Vec2::new(1.0, 2.0),
                UVec2::new(8, 16),
                Vec2::new(-3.0, 4.0),
                0
            ),
            Vec3::new(2.0, -14.0, GLYPH_DEPTH)
        );
        const { assert!(GLYPH_DEPTH > 0.0 && GLYPH_DEPTH < LAYER_DEPTH_STEP) };
    }

    #[test]
    fn sibling_depths_grow_with_the_place_and_stay_inside_the_layer_step() {
        assert_eq!(glyph_depth(0), GLYPH_DEPTH);
        assert!(glyph_depth(1) > glyph_depth(0));
        for index in [0, 1, 1023, 1024, 100_000] {
            let depth = glyph_depth(index);
            assert!(depth > 0.0 && depth < LAYER_DEPTH_STEP, "{index}");
        }
        assert_eq!(glyph_depth(1023), glyph_depth(100_000));
    }

    #[test]
    fn the_later_child_draws_above_and_a_reparent_moves_a_glyph_to_the_top() {
        let mut app = slide_app();
        app.add_systems(PostUpdate, place_grid_glyphs);
        let spawn_layer = |app: &mut App| {
            app.world_mut()
                .spawn((
                    TerminalGrid::new(8, 8, Cell::default()),
                    GridCellSize::known(UVec2::new(16, 16)),
                ))
                .id()
        };
        let layer = spawn_layer(&mut app);
        let other = spawn_layer(&mut app);
        let spawn_glyph = |app: &mut App| {
            app.world_mut()
                .spawn((
                    GridGlyph::new('a', Color::WHITE),
                    GridCell::at(IVec2::ZERO),
                    ChildOf(layer),
                ))
                .id()
        };
        let first = spawn_glyph(&mut app);
        let second = spawn_glyph(&mut app);
        let depth = |app: &App, glyph: Entity| {
            app.world()
                .get::<Transform>(glyph)
                .map(|transform| transform.translation.z)
                .expect("the glyph was placed")
        };
        app.update();
        assert!(depth(&app, second) > depth(&app, first));
        app.world_mut().entity_mut(first).insert(ChildOf(other));
        app.update();
        app.world_mut().entity_mut(first).insert(ChildOf(layer));
        app.update();
        assert!(depth(&app, first) > depth(&app, second));
    }

    #[test]
    fn a_layer_that_gains_its_grid_after_its_children_still_orders_their_depths() {
        let mut app = slide_app();
        app.add_systems(PostUpdate, place_grid_glyphs);
        let layer = app
            .world_mut()
            .spawn(GridCellSize::known(UVec2::new(16, 16)))
            .id();
        let mut glyphs = Vec::new();
        for _ in 0..2 {
            glyphs.push(
                app.world_mut()
                    .spawn((
                        GridGlyph::new('a', Color::WHITE),
                        GridCell::at(IVec2::ZERO),
                        ChildOf(layer),
                    ))
                    .id(),
            );
        }
        app.update();
        app.world_mut()
            .entity_mut(layer)
            .insert(TerminalGrid::new(8, 8, Cell::default()));
        app.update();
        let depth = |glyph: Entity| {
            app.world()
                .get::<Transform>(glyph)
                .map(|transform| transform.translation.z)
                .expect("the glyph has a transform")
        };
        assert!(depth(glyphs[1]) > depth(glyphs[0]));
    }

    #[test]
    fn a_non_finite_pixel_offset_counts_as_none() {
        let cell = GridCell::at(IVec2::ONE).with_pixel_offset(Vec2::new(f32::NAN, 1.0));
        assert_eq!(cell.effective_pixel_offset(), Vec2::ZERO);
        let nudged = GridCell::at(IVec2::ONE).with_pixel_offset(Vec2::new(2.0, -1.0));
        assert_eq!(nudged.effective_pixel_offset(), Vec2::new(2.0, -1.0));
    }

    #[test]
    fn a_glyph_on_a_bounded_layer_gets_the_layers_clip() -> Result {
        let mut world = World::new();
        world.init_resource::<Assets<GridGlyphMaterial>>();
        let layer = world
            .spawn((
                TerminalGrid::new(4, 4, Cell::default()),
                GridCellSize::known(UVec2::new(16, 16)),
                LayerBounds::cells(1, 1, 2, 2),
            ))
            .id();
        let glyph = world
            .spawn((GridGlyph::new('a', Color::WHITE), ChildOf(layer)))
            .id();
        let material =
            world
                .resource_mut::<Assets<GridGlyphMaterial>>()
                .add(GridGlyphMaterial::new(
                    Handle::default(),
                    &AtlasLayout::with_dimensions(UVec2::new(16, 16), 4, 4, 1),
                    1,
                    0,
                    Color::WHITE,
                ));
        world.spawn((
            ChildOf(glyph),
            GlyphDrawing::default(),
            MeshMaterial2d(material.clone()),
        ));
        let applied: Result = world
            .run_system_once(update_glyph_clips)
            .expect("the system parameters exist");
        applied?;
        let clip = world
            .resource::<Assets<GridGlyphMaterial>>()
            .get(&material)
            .map(|material| material.clip);
        let wanted = clip.ok_or(GlyphMaterialMissing)?;
        assert_eq!(wanted.enabled, 1);
        assert_eq!(wanted.rectangle, Vec4::new(16.0, 16.0, 48.0, 48.0));
        Ok(())
    }

    #[test]
    fn a_layer_without_bounds_gives_no_clip() -> Result {
        let mut world = World::new();
        world.init_resource::<Assets<GridGlyphMaterial>>();
        let layer = world
            .spawn((
                TerminalGrid::new(4, 4, Cell::default()),
                GridCellSize::known(UVec2::new(16, 16)),
            ))
            .id();
        let glyph = world
            .spawn((GridGlyph::new('a', Color::WHITE), ChildOf(layer)))
            .id();
        let mut unclipped = GridGlyphMaterial::new(
            Handle::default(),
            &AtlasLayout::with_dimensions(UVec2::new(16, 16), 4, 4, 1),
            1,
            0,
            Color::WHITE,
        );
        unclipped.clip.enabled = 1;
        let material = world
            .resource_mut::<Assets<GridGlyphMaterial>>()
            .add(unclipped);
        world.spawn((
            ChildOf(glyph),
            GlyphDrawing::default(),
            MeshMaterial2d(material.clone()),
        ));
        let applied: Result = world
            .run_system_once(update_glyph_clips)
            .expect("the system parameters exist");
        applied?;
        let clip = world
            .resource::<Assets<GridGlyphMaterial>>()
            .get(&material)
            .map(|material| material.clip);
        assert_eq!(clip, Some(GridMaterialClip::NONE));
        Ok(())
    }

    #[test]
    fn a_glyph_gets_a_quad_child_that_draws_its_spot() -> Result {
        let mut world = World::new();
        let (loaded, atlas) = roomy_test_font_with_atlas(&[Some('a'), Some('b'), Some('?')], '?');
        let font = GridFont::named("glyph-test");
        let mut fonts = GlyphFonts::default();
        fonts.insert_loaded_for_test(font.clone(), loaded);
        world.insert_resource(fonts);
        let mut atlases = FontAtlases::default();
        atlases.insert(font.clone(), atlas);
        world.insert_resource(atlases);
        world.init_resource::<Assets<GridGlyphMaterial>>();
        world.init_resource::<Assets<Mesh>>();
        let layer = world
            .spawn((TerminalGrid::new(4, 4, Cell::default()), font.clone()))
            .id();
        let glyph = world
            .spawn((GridGlyph::new('b', Color::WHITE), ChildOf(layer)))
            .id();
        let applied: Result = world
            .run_system_once(sync_glyph_drawings)
            .expect("the system parameters exist");
        applied?;

        let mut drawings = world.query_filtered::<(&ChildOf, &Transform), With<GlyphDrawing>>();
        let (parent, transform) = drawings.single(&world)?;
        assert_eq!(parent.parent(), glyph);
        assert_eq!(transform.scale, Vec3::new(8.0, 16.0, 1.0));
        let expected_spot = world.resource_scope(|world, mut atlases: Mut<FontAtlases>| {
            let fonts = world.resource::<GlyphFonts>();
            atlases
                .get_mut(&font)
                .zip(fonts.get(&font))
                .map(|(atlas, loaded)| spot_for_glyph(atlas, loaded, 'b'))
        });
        let mut materials = world.query::<&MeshMaterial2d<GridGlyphMaterial>>();
        let handle = materials.single(&world)?.0.clone();
        let spot = world
            .resource::<Assets<GridGlyphMaterial>>()
            .get(&handle)
            .map(|material| material.glyph.spot);
        assert!(spot.is_some());
        assert_eq!(spot, expected_spot);

        // A second run with nothing changed adds no second drawing.
        let applied: Result = world
            .run_system_once(sync_glyph_drawings)
            .expect("the system parameters exist");
        applied?;
        let mut drawing_count = world.query_filtered::<(), With<GlyphDrawing>>();
        assert_eq!(drawing_count.iter(&world).count(), 1);
        Ok(())
    }

    #[test]
    fn a_glyph_material_follows_an_atlas_that_grows_while_the_fonts_stay_the_same() {
        use crate::terminal::{atlas::AtlasLimits, font::test_font_with_atlas};

        let slots = [
            Some('a'),
            Some('b'),
            Some('c'),
            Some('d'),
            Some('e'),
            Some('?'),
        ];
        let limits = AtlasLimits {
            maximum_dimension: 8,
            maximum_layers: 2,
        };
        let (loaded, atlas) = test_font_with_atlas(UVec2::new(2, 2), &slots, '?', limits, None);
        let font = GridFont::named("glyph-growth-test");
        let mut app = App::new();
        let mut fonts = GlyphFonts::default();
        fonts.insert_loaded_for_test(font.clone(), loaded);
        let mut atlases = FontAtlases::default();
        atlases.insert(font.clone(), atlas);
        app.insert_resource(fonts)
            .insert_resource(atlases)
            .init_resource::<Assets<GridGlyphMaterial>>()
            .init_resource::<Assets<Mesh>>()
            .add_systems(Update, sync_glyph_drawings);
        let layer = app
            .world_mut()
            .spawn((TerminalGrid::new(4, 4, Cell::default()), font.clone()))
            .id();
        app.world_mut()
            .spawn((GridGlyph::new('a', Color::WHITE), ChildOf(layer)));
        app.update();
        app.update();

        // Grow the atlas and send the resize, as the real resize system would, but leave the
        // materials alone. Only `FontAtlases` changes; `GlyphFonts` and the glyph do not.
        app.world_mut()
            .resource_scope(|world, mut atlases: Mut<FontAtlases>| {
                let fonts = world.resource::<GlyphFonts>();
                if let (Some(atlas), Some(loaded)) = (atlases.get_mut(&font), fonts.get(&font)) {
                    for character in ['b', 'c', 'd', 'e'] {
                        atlas.spot_for_character(loaded, character);
                    }
                    assert!(atlas.take_resize().is_some(), "the atlas should have grown");
                }
            });
        app.update();

        let atlases = app.world().resource::<FontAtlases>();
        let atlas = atlases.get(&font).expect("the atlas exists");
        let wanted = GridMaterialSettings::new(atlas.layout(), atlas.glyph_capacity());
        let mut handles = app
            .world_mut()
            .query::<&MeshMaterial2d<GridGlyphMaterial>>();
        let handle = handles
            .single(app.world())
            .expect("one glyph drawing")
            .0
            .clone();
        let settings = app
            .world()
            .resource::<Assets<GridGlyphMaterial>>()
            .get(&handle)
            .map(|material| material.settings);
        assert_eq!(settings, Some(wanted));
    }

    #[test]
    fn touching_the_atlases_without_growing_one_leaves_up_to_date_glyphs_alone() {
        use crate::terminal::{atlas::AtlasLimits, font::test_font_with_atlas};

        let slots = [
            Some('a'),
            Some('b'),
            Some('c'),
            Some('d'),
            Some('e'),
            Some('?'),
        ];
        let limits = AtlasLimits {
            maximum_dimension: 8,
            maximum_layers: 2,
        };
        let (loaded, atlas) = test_font_with_atlas(UVec2::new(2, 2), &slots, '?', limits, None);
        let font = GridFont::named("glyph-idle-test");
        let mut app = App::new();
        let mut fonts = GlyphFonts::default();
        fonts.insert_loaded_for_test(font.clone(), loaded);
        let mut atlases = FontAtlases::default();
        atlases.insert(font.clone(), atlas);
        app.insert_resource(fonts)
            .insert_resource(atlases)
            .init_resource::<Assets<GridGlyphMaterial>>()
            .init_resource::<Assets<Mesh>>()
            .add_systems(Update, sync_glyph_drawings);
        let layer = app
            .world_mut()
            .spawn((TerminalGrid::new(4, 4, Cell::default()), font.clone()))
            .id();
        app.world_mut()
            .spawn((GridGlyph::new('a', Color::WHITE), ChildOf(layer)));
        app.update();
        app.update();

        // Plant a spot no real glyph has. If the glyph looked again, it would be overwritten.
        let mut handles = app
            .world_mut()
            .query::<&MeshMaterial2d<GridGlyphMaterial>>();
        let handle = handles
            .single(app.world())
            .expect("one glyph drawing")
            .0
            .clone();
        if let Some(mut material) = app
            .world_mut()
            .resource_mut::<Assets<GridGlyphMaterial>>()
            .get_mut(&handle)
        {
            material.glyph.spot = u32::MAX;
        }

        // Add a glyph within the capacity: the atlases are touched, but nothing grows.
        app.world_mut()
            .resource_scope(|world, mut atlases: Mut<FontAtlases>| {
                let fonts = world.resource::<GlyphFonts>();
                if let (Some(atlas), Some(loaded)) = (atlases.get_mut(&font), fonts.get(&font)) {
                    atlas.spot_for_character(loaded, 'b');
                }
            });
        app.update();

        let spot = app
            .world()
            .resource::<Assets<GridGlyphMaterial>>()
            .get(&handle)
            .map(|material| material.glyph.spot);
        assert_eq!(spot, Some(u32::MAX));
    }

    #[test]
    fn a_wide_character_uses_the_same_spot_as_a_narrow_one_when_the_font_has_no_halves() {
        let (loaded, mut atlas) = roomy_test_font_with_atlas(&[Some('a'), Some('?')], '?');
        let narrow = spot_for_glyph(&mut atlas, &loaded, 'a');
        assert_eq!(narrow, atlas.spot_for_character(&loaded, 'a'));
        let wide = spot_for_glyph(&mut atlas, &loaded, '中');
        assert_eq!(wide, atlas.spot_for_character(&loaded, '中'));
    }

    #[test]
    fn the_three_components_round_trip_through_reflection() {
        let glyph = GridGlyph::new('@', Color::srgb(0.5, 0.25, 1.0));
        let cell = GridCell::at(IVec2::new(3, -2)).with_pixel_offset(Vec2::new(1.5, -2.0));
        let mut slide = GridSlide::to(IVec2::new(4, 2), 0.2, EaseFunction::QuadraticOut);
        slide.start = Some(Vec2::new(1.0, 2.0));
        slide.elapsed_seconds = 0.1;

        let dynamic_glyph = glyph
            .to_dynamic()
            .expect("a glyph converts to a dynamic value");
        let dynamic_cell = cell
            .to_dynamic()
            .expect("a cell converts to a dynamic value");
        let dynamic_slide = slide
            .to_dynamic()
            .expect("a slide converts to a dynamic value");
        assert_eq!(GridGlyph::from_reflect(&*dynamic_glyph), Some(glyph));
        assert_eq!(GridCell::from_reflect(&*dynamic_cell), Some(cell));
        assert_eq!(GridSlide::from_reflect(&*dynamic_slide), Some(slide));
    }

    #[test]
    fn a_speed_slide_round_trips_through_reflection() {
        let slide = GridSlide::at_speed(IVec2::new(4, 2), 20.0).then_despawn();
        let dynamic_slide = slide
            .to_dynamic()
            .expect("a slide converts to a dynamic value");
        let loaded = GridSlide::from_reflect(&*dynamic_slide).expect("the slide loads");
        assert_eq!(loaded, slide);
        assert_eq!(loaded.cells_per_second(), Some(20.0));
        assert!(loaded.despawns_when_finished());
    }

    #[derive(Component)]
    struct Payload(u32);

    #[derive(Resource, Default)]
    struct SeenPayload(Option<u32>);

    fn spawn_speed_glyph(app: &mut App, from: IVec2, slide: GridSlide) -> Entity {
        app.world_mut()
            .spawn((
                Payload(7),
                GridGlyph::new('*', Color::WHITE),
                GridCell::at(from),
                slide,
            ))
            .id()
    }

    #[test]
    fn a_speed_slide_takes_the_distance_over_the_speed() {
        let mut app = slide_app();
        let glyph = spawn_speed_glyph(
            &mut app,
            IVec2::new(1, 1),
            GridSlide::at_speed(IVec2::new(4, 5), 10.0),
        );
        assert_eq!(
            app.world()
                .get::<GridSlide>(glyph)
                .map(GridSlide::duration_seconds),
            Some(0.0)
        );
        tick(&mut app, 0.0);
        // A 3 by 4 step is 5 cells long, so at 10 cells per second it takes half a second.
        let slide = app.world().get::<GridSlide>(glyph).copied();
        assert_eq!(slide.map(|slide| slide.duration_seconds()), Some(0.5));
        assert_eq!(
            slide.map(|slide| slide.easing()),
            Some(EaseFunction::Linear)
        );
        tick(&mut app, 0.4);
        assert_eq!(finished_count(&app), 0);
        tick(&mut app, 0.2);
        assert_eq!(finished_count(&app), 1);
        assert_eq!(
            app.world().get::<GridCell>(glyph).map(GridCell::cell),
            Some(IVec2::new(4, 5))
        );
        // Without `then_despawn` the glyph stays.
        assert!(app.world().get_entity(glyph).is_ok());
    }

    #[test]
    fn a_speed_slide_is_not_drawn_at_its_target_before_it_starts() {
        let slide = GridSlide::at_speed(IVec2::new(9, 9), 5.0);
        assert!(slide.awaits_start());
        assert_near(slide.position(Vec2::new(1.0, 2.0)), Vec2::new(1.0, 2.0));
    }

    #[test]
    fn a_speed_that_is_not_positive_and_finite_jumps_at_once_and_still_triggers() {
        for speed in [0.0, -3.0, f32::NAN, f32::INFINITY] {
            let mut app = slide_app();
            let glyph = spawn_speed_glyph(
                &mut app,
                IVec2::ZERO,
                GridSlide::at_speed(IVec2::new(3, 1), speed),
            );
            tick(&mut app, 0.016);
            assert!(app.world().get::<GridSlide>(glyph).is_none(), "{speed}");
            assert_eq!(finished_count(&app), 1, "{speed}");
            assert_eq!(
                app.world().get::<GridCell>(glyph).map(GridCell::cell),
                Some(IVec2::new(3, 1)),
                "{speed}"
            );
        }
    }

    #[test]
    fn a_speed_slide_to_its_own_cell_ends_at_once() {
        let mut app = slide_app();
        spawn_speed_glyph(
            &mut app,
            IVec2::new(2, 2),
            GridSlide::at_speed(IVec2::new(2, 2), 10.0),
        );
        tick(&mut app, 0.016);
        assert_eq!(finished_count(&app), 1);
    }

    #[test]
    fn then_despawn_removes_the_glyph_only_after_the_observers_read_it() {
        let mut app = slide_app();
        app.init_resource::<SeenPayload>().add_observer(
            |finished: On<GridSlideFinished>,
             payloads: Query<&Payload>,
             mut seen: ResMut<SeenPayload>| {
                seen.0 = payloads.get(finished.entity).ok().map(|payload| payload.0);
            },
        );
        let glyph = spawn_speed_glyph(
            &mut app,
            IVec2::ZERO,
            GridSlide::to(IVec2::new(1, 0), 0.5, EaseFunction::Linear).then_despawn(),
        );
        tick(&mut app, 0.0);
        tick(&mut app, 0.4);
        assert!(app.world().get_entity(glyph).is_ok());
        assert_eq!(app.world().resource::<SeenPayload>().0, None);
        tick(&mut app, 0.2);
        app.world_mut().flush();
        assert_eq!(app.world().resource::<SeenPayload>().0, Some(7));
        assert_eq!(finished_count(&app), 1);
        assert!(app.world().get_entity(glyph).is_err());
    }

    #[test]
    fn then_despawn_keeps_a_glyph_that_an_observer_sends_on() {
        let mut app = slide_app();
        app.add_observer(|finished: On<GridSlideFinished>, mut commands: Commands| {
            commands.entity(finished.entity).insert(GridSlide::to(
                IVec2::new(9, 9),
                1.0,
                EaseFunction::Linear,
            ));
        });
        let glyph = spawn_speed_glyph(
            &mut app,
            IVec2::ZERO,
            GridSlide::at_speed(IVec2::new(1, 0), 10.0).then_despawn(),
        );
        tick(&mut app, 0.0);
        tick(&mut app, 0.2);
        app.world_mut().flush();
        assert_eq!(finished_count(&app), 1);
        assert!(app.world().get_entity(glyph).is_ok());
        assert!(app.world().get::<GridSlide>(glyph).is_some());
    }

    #[test]
    fn then_despawn_does_not_fail_when_an_observer_despawned_the_glyph() {
        let mut app = slide_app();
        app.add_observer(|finished: On<GridSlideFinished>, mut commands: Commands| {
            commands.entity(finished.entity).despawn();
        });
        let glyph = spawn_speed_glyph(
            &mut app,
            IVec2::ZERO,
            GridSlide::to(IVec2::new(1, 0), 0.1, EaseFunction::Linear).then_despawn(),
        );
        tick(&mut app, 0.0);
        tick(&mut app, 0.2);
        app.world_mut().flush();
        assert_eq!(finished_count(&app), 1);
        assert!(app.world().get_entity(glyph).is_err());
    }
}
