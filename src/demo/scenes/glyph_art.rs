//! Image art in half-block glyphs, and a font registered while the scene runs.
//!
//! One layer holds a `GlyphArt` of the journal map (80 by 44 pixels). Space cycles through clipping,
//! scaling, and fitting without stretching, A moves the image between the top-left corner and
//! the center, and Left and Right change the layer's width, so the art redraws itself.
//! On enter, a system registers a generated font through `GlyphFontRegistry`; the sample layer
//! that uses it appears by itself when the font is ready, and the status line shows its status and
//! how many `FontSettled` messages arrived.
//!
//! Mocks caller tasks S1 (a portrait that loads with its scene) and S2 (an art panel).

use asciibevy::{GlyphGenerator, GlyphPixels, prelude::*, save_state::SaveStateAppExt};
use bevy::{ecs::reflect::ReflectResource, prelude::*};

use crate::demo::{DemoScene, DemoScreen, DemoScreenContent, SCENE_TOP_LEFT, label};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::GlyphArt);
const NAME: &str = "Glyph art";
const LABELS_NAME: &str = "Glyph art labels";
const SAMPLE_NAME: &str = "Glyph art sample";
const MAP_PATH: &str = "art/journal-map.png";
const ART_FONT: GridFont = GridFont::SAIKSISTT_8X16;
const RUNTIME_FONT: GridFont = GridFont::named_static("glyph-art-runtime");
const CELL_SIZE: UVec2 = UVec2::new(8, 16);
/// One cell shows two pixels, so the 44 pixel tall map needs 22 rows.
const ART_ROWS: u32 = 22;
const START_COLUMNS: u32 = 40;
const MINIMUM_COLUMNS: u32 = 24;
const MAXIMUM_COLUMNS: u32 = 80;
const COLUMN_STEP: u32 = 8;
const CELL_HEIGHT: f32 = 16.0;
const LABEL_COLUMNS: u32 = 100;
const LABEL_ROWS: u32 = 5;
const SAMPLE_COLUMNS: u32 = 22;
const SAMPLE_OFFSET_X: f32 = 660.0;
const STATUS_FIT_ROW: i32 = 1;
const STATUS_FONT_ROW: i32 = 2;
const STATUS_WIDTH: u32 = 80;

/// The fits as the scene's own saved value.
#[derive(Reflect, Default, Clone, Copy, Debug, PartialEq, Eq)]
enum ArtFit {
    #[default]
    Clip,
    Scale,
    Fit,
}

impl ArtFit {
    const fn next(self) -> Self {
        match self {
            Self::Clip => Self::Scale,
            Self::Scale => Self::Fit,
            Self::Fit => Self::Clip,
        }
    }

    const fn name(self) -> &'static str {
        match self {
            Self::Clip => "Clip",
            Self::Scale => "Scale",
            Self::Fit => "Fit",
        }
    }

    const fn to_art_fit(self) -> GlyphArtFit {
        match self {
            Self::Clip => GlyphArtFit::Clip,
            Self::Scale => GlyphArtFit::Scale,
            Self::Fit => GlyphArtFit::Fit,
        }
    }
}

/// The anchor for a saved flag.
const fn anchor_for(centered: bool) -> GlyphArtAnchor {
    if centered {
        GlyphArtAnchor::Center
    } else {
        GlyphArtAnchor::TopLeft
    }
}

/// What the keys changed, and how many `FontSettled` messages the scene saw for its font.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
#[reflect(Resource, Default)]
struct GlyphArtDemo {
    fit: ArtFit,
    centered: bool,
    columns: u32,
    settled_messages: u32,
}

impl Default for GlyphArtDemo {
    fn default() -> Self {
        Self {
            fit: ArtFit::Clip,
            centered: false,
            columns: START_COLUMNS,
            settled_messages: 0,
        }
    }
}

/// Marks the layer that holds the `GlyphArt`.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct ArtLayer;

/// Marks the layer with the key hints and the status lines.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct ArtLabels;

/// Draws a solid box for `#` and declines every other character.
struct BoxGenerator;

impl GlyphGenerator for BoxGenerator {
    fn draw_glyph(&self, character: char, pixels: &mut GlyphPixels) -> bool {
        if character != '#' {
            return false;
        }
        let size = pixels.size();
        for y in 1..size.y.saturating_sub(1) {
            for x in 1..size.x.saturating_sub(1) {
                pixels.set_pixel(x, y, Color::WHITE);
            }
        }
        true
    }
}

/// Registers the glyph art scene.
pub fn register(app: &mut App) {
    app.register_type::<ArtFit>()
        .init_resource::<GlyphArtDemo>()
        .register_saved_resource::<GlyphArtDemo>()
        .register_saved_component::<ArtLayer>()
        .register_saved_component::<ArtLabels>()
        .add_observer(add_art_to_layer)
        .add_systems(
            OnEnter(SCREEN),
            (register_runtime_font, spawn_glyph_art).chain(),
        )
        .add_systems(
            Update,
            (count_settled_messages, change_art, write_status)
                .chain()
                .run_if(in_state(SCREEN)),
        );
}

/// Registers the generated font when the scene first opens. Later visits find it registered:
/// a font stays for the whole run.
fn register_runtime_font(mut registry: GlyphFontRegistry) -> Result {
    if matches!(
        registry.status(&RUNTIME_FONT),
        FontStatus::Unknown | FontStatus::Failed
    ) {
        registry.register_generated_font(RUNTIME_FONT, CELL_SIZE, BoxGenerator)?;
    }
    Ok(())
}

fn spawn_glyph_art(mut commands: Commands, mut state: ResMut<GlyphArtDemo>) {
    *state = GlyphArtDemo::default();
    let art_height = ART_ROWS as f32 * CELL_HEIGHT;
    let top = SCENE_TOP_LEFT;
    commands.spawn((
        Name::new(NAME),
        ArtLayer,
        TerminalGrid::from(GridCanvas::new(START_COLUMNS, ART_ROWS, Cell::default())),
        ART_FONT,
        Transform::from_translation(top),
        DemoScreenContent,
        Saved,
    ));
    let mut labels = GridCanvas::new(LABEL_COLUMNS, LABEL_ROWS, Cell::default());
    label(
        &mut labels,
        IVec2::ZERO,
        "Glyph art: an image in half-block glyphs",
    );
    label(
        &mut labels,
        IVec2::new(0, 3),
        "Space: clip, scale, or fit   A: anchor   Left and Right: layer width",
    );
    commands.spawn((
        Name::new(LABELS_NAME),
        ArtLabels,
        TerminalGrid::from(labels),
        ART_FONT,
        Transform::from_translation(top - Vec3::new(0.0, art_height + CELL_HEIGHT, 0.0)),
        DemoScreenContent,
        Saved,
    ));
    let mut sample = GridCanvas::new(SAMPLE_COLUMNS, 2, Cell::default());
    label(&mut sample, IVec2::ZERO, "Runtime font:");
    label(&mut sample, IVec2::new(0, 1), "# ## ### #### #####");
    commands.spawn((
        Name::new(SAMPLE_NAME),
        TerminalGrid::from(sample),
        RUNTIME_FONT,
        Transform::from_translation(top + Vec3::new(SAMPLE_OFFSET_X, 0.0, 0.0)),
        DemoScreenContent,
        Saved,
    ));
}

/// Gives a new or restored art layer its image, because `GlyphArt` holds a handle and is not
/// saved.
fn add_art_to_layer(on: On<Add<ArtLayer>>, mut commands: Commands, state: Res<GlyphArtDemo>) {
    commands.entity(on.entity).insert(
        GlyphArt::from_image(MAP_PATH)
            .with_fit(state.fit.to_art_fit())
            .with_anchor(anchor_for(state.centered)),
    );
}

fn count_settled_messages(
    mut settled: MessageReader<FontSettled>,
    mut state: ResMut<GlyphArtDemo>,
) {
    let count = settled
        .read()
        .filter(|message| message.font == RUNTIME_FONT)
        .count();
    if count > 0 {
        state.settled_messages += u32::try_from(count).unwrap_or(u32::MAX);
    }
}

/// Applies the keys to the demo state and to the art layer; the art redraws itself.
fn change_art(
    keys: Res<ButtonInput<KeyCode>>,
    mut state: ResMut<GlyphArtDemo>,
    mut layers: Query<(GridWriter, &mut GlyphArt), With<ArtLayer>>,
) -> Result {
    let (mut layer, mut art) = layers.single_mut()?;
    let mut next = state.clone();
    if keys.just_pressed(KeyCode::Space) {
        next.fit = next.fit.next();
    }
    if keys.just_pressed(KeyCode::KeyA) {
        next.centered = !next.centered;
    }
    if keys.just_pressed(KeyCode::ArrowLeft) {
        next.columns = next
            .columns
            .saturating_sub(COLUMN_STEP)
            .max(MINIMUM_COLUMNS);
    }
    if keys.just_pressed(KeyCode::ArrowRight) {
        next.columns = (next.columns + COLUMN_STEP).min(MAXIMUM_COLUMNS);
    }
    if layer.width() != next.columns {
        layer.resize(next.columns, ART_ROWS, Cell::default());
    }
    art.set_fit(next.fit.to_art_fit());
    art.set_anchor(anchor_for(next.centered));
    if next != *state {
        *state = next;
    }
    Ok(())
}

fn write_status(
    state: Res<GlyphArtDemo>,
    fonts: Res<GlyphFonts>,
    mut labels: Query<GridWriter, With<ArtLabels>>,
) -> Result {
    let mut layer = labels.single_mut()?;
    let font_status = match fonts.status(&RUNTIME_FONT) {
        FontStatus::Unknown => "Unknown",
        FontStatus::Pending => "Pending",
        FontStatus::Loaded => "Loaded",
        FontStatus::Failed => "Failed",
    };
    let lines = [
        (
            STATUS_FIT_ROW,
            format!(
                "{:<width$}",
                format!(
                    "Fit {}, art {} columns wide, anchor {}",
                    state.fit.name(),
                    state.columns,
                    if state.centered { "Center" } else { "TopLeft" }
                ),
                width = STATUS_WIDTH as usize
            ),
        ),
        (
            STATUS_FONT_ROW,
            format!(
                "Runtime font {font_status}, FontSettled messages {}",
                state.settled_messages
            ),
        ),
    ];
    for (row, text) in lines {
        layer.write_truncated_text(
            TextLine::new(IVec2::new(0, row), STATUS_WIDTH),
            &text,
            CellPaint::new(Color::WHITE, Color::BLACK),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Width in pixels of one 8x16 text cell.
    const CELL_WIDTH: f32 = 8.0;

    #[test]
    fn the_fits_cycle_through_all_three() {
        assert_eq!(ArtFit::Clip.next(), ArtFit::Scale);
        assert_eq!(ArtFit::Scale.next(), ArtFit::Fit);
        assert_eq!(ArtFit::Fit.next(), ArtFit::Clip);
        assert_eq!(ArtFit::Fit.to_art_fit(), GlyphArtFit::Fit);
        assert_eq!(anchor_for(true), GlyphArtAnchor::Center);
    }

    #[test]
    fn the_widest_art_and_the_sample_fit_the_window() {
        let widest = MAXIMUM_COLUMNS as f32 * CELL_WIDTH;
        assert!(widest <= SAMPLE_OFFSET_X);
        assert!(SAMPLE_OFFSET_X + SAMPLE_COLUMNS as f32 * CELL_WIDTH <= 1264.0);
    }

    #[test]
    fn the_box_generator_draws_only_the_hash() {
        let mut bytes = vec![0_u8; 8 * 16 * 4];
        let mut pixels = GlyphPixels::new(CELL_SIZE, &mut bytes);
        assert!(!BoxGenerator.draw_glyph('a', &mut pixels));
        assert!(BoxGenerator.draw_glyph('#', &mut pixels));
        assert!(bytes.iter().any(|byte| *byte != 0));
    }
}
