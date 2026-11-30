//! Draws tens of thousands of distinct generated glyphs, so the font atlas grows layer by layer
//! and finally fills up. Space and Enter bring in new characters; the overlay reports the atlas.

mod generators;

use std::fmt;

use bevy::{input::common_conditions::input_just_pressed, prelude::*};
use bevy_save_state::{SaveStateAppExt, Saved};
use generators::{CodePointBoxGenerator, FIRST_GENERATED_CODE_POINT, NoiseGenerator};

use crate::{
    demo::{
        DRAWING_FONT, DemoError, DemoScene, DemoScreen, DemoScreenContent, SCENE_TOP_LEFT, put_cell,
    },
    terminal::{
        Cell, CellPaint, DrawTarget, FontAtlases, FontLookupError, GlyphFonts, GlyphSheetAppExt,
        GridCanvas, GridFont, GridStack, GridWriter, TerminalGrid, TextLine, TextOverlay,
    },
};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::AtlasStress);
const COLUMNS: u32 = 79;
const ROWS: u32 = 43;
const OVERLAY_ROWS: u32 = 5;
const ART_ROWS: u32 = ROWS - OVERLAY_ROWS;
const BATCH_SIZE: usize = (COLUMNS * ART_ROWS) as usize;
const LAST_CODE_POINT: u32 = 0x10_FFFF;
const FIRST_SURROGATE: u32 = 0xD800;
const LAST_SURROGATE: u32 = 0xDFFF;
const ART_NAME: &str = "Atlas stress";
const TEXT_NAME: &str = "Atlas stress text";
const CELL_SIZE: UVec2 = UVec2::splat(16);
const NOISE_FONT: GridFont = GridFont::named_static("atlas-noise-16x16");
const CODE_POINTS_FONT: GridFont = GridFont::named_static("atlas-code-points-16x16");
const HELP_LINE: &str = "Tab look  Space next  hold Enter fast";
/// Where the limits text starts on the "Atlas full" row; drive scripts read it at this column.
const LIMITS_COLUMN: usize = 18;

/// Which generated font the art grid shows.
#[derive(Reflect, Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum AtlasLook {
    /// Random-looking pixel patterns.
    #[default]
    Noise,
    /// Boxes holding each character's code point in hex.
    CodePoints,
}

impl AtlasLook {
    fn font(self) -> GridFont {
        match self {
            Self::Noise => NOISE_FONT,
            Self::CodePoints => CODE_POINTS_FONT,
        }
    }

    const fn other(self) -> Self {
        match self {
            Self::Noise => Self::CodePoints,
            Self::CodePoints => Self::Noise,
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::Noise => "noise",
            Self::CodePoints => "code points",
        }
    }
}

/// Where the scene's walk through Unicode stands.
#[derive(Resource, Reflect, Clone, Debug, PartialEq, Eq)]
#[reflect(Resource, Default)]
pub struct AtlasStressState {
    next_code_point: u32,
    shown_first: u32,
    shown_last: u32,
    look: AtlasLook,
}

impl Default for AtlasStressState {
    fn default() -> Self {
        Self {
            next_code_point: FIRST_GENERATED_CODE_POINT,
            shown_first: FIRST_GENERATED_CODE_POINT,
            shown_last: FIRST_GENERATED_CODE_POINT,
            look: AtlasLook::default(),
        }
    }
}

impl AtlasStressState {
    const fn end_reached(&self) -> bool {
        self.next_code_point > LAST_CODE_POINT
    }

    /// The next screenful of characters, moving the walk past them. Empty at the end of Unicode.
    fn advance(&mut self) -> Vec<char> {
        let batch = take_batch(self.next_code_point, BATCH_SIZE);
        self.next_code_point = batch.next;
        if let (Some(first), Some(last)) = (batch.characters.first(), batch.characters.last()) {
            self.shown_first = u32::from(*first);
            self.shown_last = u32::from(*last);
        }
        batch.characters
    }
}

struct Batch {
    characters: Vec<char>,
    next: u32,
}

/// The character at `code_point`, or the first one after the surrogates when it is a surrogate,
/// and the code point that follows it. `None` past the end of Unicode.
fn character_at_or_after(code_point: u32) -> Option<(char, u32)> {
    let start = if (FIRST_SURROGATE..=LAST_SURROGATE).contains(&code_point) {
        LAST_SURROGATE + 1
    } else {
        code_point
    };
    char::from_u32(start).map(|character| (character, start + 1))
}

fn take_batch(start: u32, count: usize) -> Batch {
    let mut characters = Vec::with_capacity(count);
    let mut next = start;
    while characters.len() < count {
        let Some((character, after)) = character_at_or_after(next) else {
            break;
        };
        characters.push(character);
        next = after;
    }
    Batch { characters, next }
}

#[derive(Debug)]
enum AtlasStressError {
    GridMissing(&'static str),
}

impl fmt::Display for AtlasStressError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::GridMissing(name) => write!(formatter, "the grid {name} is not spawned"),
        }
    }
}

impl std::error::Error for AtlasStressError {}

/// Registers the atlas stress scene and its two generated fonts.
pub fn register(app: &mut App) {
    app.register_generated_font(NOISE_FONT, CELL_SIZE, NoiseGenerator)
        .register_generated_font(CODE_POINTS_FONT, CELL_SIZE, CodePointBoxGenerator)
        .register_type::<AtlasLook>()
        .init_resource::<AtlasStressState>()
        .register_saved_resource::<AtlasStressState>()
        .init_resource::<FastFillArmed>()
        .add_systems(OnEnter(SCREEN), spawn_atlas_stress)
        .add_systems(
            Update,
            (
                arm_fast_fill,
                switch_look.run_if(input_just_pressed(KeyCode::Tab)),
                fill_next_batch.run_if(fill_requested),
                update_overlay,
            )
                .chain()
                .run_if(in_state(SCREEN)),
        );
}

/// Whether holding Enter fills batches. The Enter press that opened the scene from the menu is
/// still held for its first frames, so fast fill waits until Enter has been released once.
#[derive(Resource, Default)]
struct FastFillArmed(bool);

fn arm_fast_fill(keys: Res<ButtonInput<KeyCode>>, mut armed: ResMut<FastFillArmed>) {
    if !armed.0 && !keys.pressed(KeyCode::Enter) {
        armed.0 = true;
    }
}

fn fill_requested(keys: Res<ButtonInput<KeyCode>>, armed: Res<FastFillArmed>) -> bool {
    keys.just_pressed(KeyCode::Space) || (armed.0 && keys.pressed(KeyCode::Enter))
}

fn spawn_atlas_stress(
    mut commands: Commands,
    fonts: Res<GlyphFonts>,
    mut state: ResMut<AtlasStressState>,
    mut armed: ResMut<FastFillArmed>,
) -> Result {
    *state = AtlasStressState::default();
    armed.0 = false;
    let text = TextOverlay::new(&fonts, &DRAWING_FONT, COLUMNS, OVERLAY_ROWS)?;
    let art = build_art(&state.advance())?;
    commands.spawn((
        Name::new(format!("{ART_NAME} stack")),
        GridStack,
        Transform::from_translation(SCENE_TOP_LEFT),
        DemoScreenContent,
        Saved,
        children![
            (
                Name::new(ART_NAME),
                TerminalGrid::from(art),
                state.look.font()
            ),
            (Name::new(TEXT_NAME), text.into_layer()),
        ],
    ));
    Ok(())
}

fn build_art(characters: &[char]) -> Result<GridCanvas, DemoError> {
    let mut canvas = GridCanvas::new(COLUMNS, ROWS, Cell::default());
    for (position, cell) in art_cells(characters) {
        put_cell(&mut canvas, position, cell)?;
    }
    Ok(canvas)
}

/// One cell per art position, row by row; positions past the characters are blank.
fn art_cells(characters: &[char]) -> impl Iterator<Item = (IVec2, Cell)> + '_ {
    let columns = COLUMNS.cast_signed();
    (0..columns * ART_ROWS.cast_signed()).map(move |index| {
        let character = usize::try_from(index)
            .ok()
            .and_then(|slot| characters.get(slot))
            .copied()
            .unwrap_or(' ');
        let cell = Cell::new(character, Color::WHITE, Color::BLACK);
        let position = IVec2::new(
            index % columns,
            OVERLAY_ROWS.cast_signed() + index / columns,
        );
        (position, cell)
    })
}

fn switch_look(
    mut state: ResMut<AtlasStressState>,
    grids: Query<(Entity, &Name)>,
    mut commands: Commands,
) -> Result {
    let entity = grids
        .iter()
        .find_map(|(entity, name)| (name.as_str() == ART_NAME).then_some(entity))
        .ok_or(AtlasStressError::GridMissing(ART_NAME))?;
    state.look = state.look.other();
    // Inserting (not mutating in place) is what makes the layers rebuild for the new font.
    commands.entity(entity).insert(state.look.font());
    Ok(())
}

fn fill_next_batch(
    mut state: ResMut<AtlasStressState>,
    mut grids: Query<(&Name, GridWriter)>,
) -> Result {
    if state.end_reached() {
        return Ok(());
    }
    let (_, mut writer) = grids
        .iter_mut()
        .find(|(name, _)| name.as_str() == ART_NAME)
        .ok_or(AtlasStressError::GridMissing(ART_NAME))?;
    for (position, cell) in art_cells(&state.advance()) {
        writer.set_checked(position, cell)?;
    }
    Ok(())
}

fn update_overlay(
    state: Res<AtlasStressState>,
    fonts: Res<GlyphFonts>,
    atlases: Res<FontAtlases>,
    mut grids: Query<(&Name, GridWriter)>,
) -> Result {
    let font = state.look.font();
    fonts.loaded(&font)?;
    let atlas = atlases
        .get(&font)
        .ok_or_else(|| FontLookupError::NotLoaded(font.clone()))?;
    let lines = overlay_lines(
        &state,
        &AtlasStats {
            glyph_count: atlas.glyph_count(),
            glyph_capacity: atlas.glyph_capacity(),
            layer_count: atlas.layer_count(),
            byte_size: atlas.byte_size(),
            is_full: atlas.is_full(),
            glyph_limit: atlas.glyph_limit(),
            maximum_layer_dimension: atlas.maximum_layer_dimension(),
        },
    );
    let (_, mut writer) = grids
        .iter_mut()
        .find(|(name, _)| name.as_str() == TEXT_NAME)
        .ok_or(AtlasStressError::GridMissing(TEXT_NAME))?;
    let width = writer.width();
    for (row, line) in (0..).zip(lines) {
        writer.write_truncated_text(
            TextLine::new(IVec2::new(0, row), width),
            &line,
            CellPaint::new(Color::WHITE, Color::BLACK),
        );
    }
    Ok(())
}

struct AtlasStats {
    glyph_count: u32,
    glyph_capacity: u32,
    layer_count: u32,
    byte_size: u64,
    is_full: bool,
    glyph_limit: Option<u32>,
    maximum_layer_dimension: u32,
}

fn overlay_lines(state: &AtlasStressState, stats: &AtlasStats) -> [String; 5] {
    let end_note = if state.end_reached() {
        "  end of Unicode"
    } else {
        ""
    };
    [
        format!("Look: {}", state.look.label()),
        format!(
            "Characters U+{:04X} to U+{:04X}{end_note}",
            state.shown_first, state.shown_last
        ),
        format!(
            "Atlas: {} of {} glyphs, {} layers, {} bytes",
            stats.glyph_count, stats.glyph_capacity, stats.layer_count, stats.byte_size
        ),
        format!(
            "{:<LIMITS_COLUMN$}{}",
            format!("Atlas full: {}", if stats.is_full { "yes" } else { "no" }),
            limits_text(stats)
        ),
        HELP_LINE.to_string(),
    ]
}

/// The limits set by the test environment variables, so a drive script run without them fails
/// on this text instead of on growth results that only look like an atlas bug.
fn limits_text(stats: &AtlasStats) -> String {
    let glyph_limit = stats
        .glyph_limit
        .map_or_else(|| "none".to_string(), |limit| limit.to_string());
    format!(
        "Glyph limit: {glyph_limit}, layers up to {} pixels",
        stats.maximum_layer_dimension
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stats_with_limits(glyph_limit: Option<u32>, maximum_layer_dimension: u32) -> AtlasStats {
        AtlasStats {
            glyph_count: 1,
            glyph_capacity: 4096,
            layer_count: 1,
            byte_size: 0,
            is_full: false,
            glyph_limit,
            maximum_layer_dimension,
        }
    }

    #[test]
    fn limits_start_at_the_limits_column_whether_full_or_not() {
        let state = AtlasStressState::default();
        for is_full in [false, true] {
            let stats = AtlasStats {
                is_full,
                ..stats_with_limits(Some(5000), 2048)
            };
            let full_row = &overlay_lines(&state, &stats)[3];
            assert_eq!(
                &full_row[LIMITS_COLUMN..],
                "Glyph limit: 5000, layers up to 2048 pixels"
            );
        }
    }

    #[test]
    fn limits_say_none_without_a_glyph_limit() {
        assert_eq!(
            limits_text(&stats_with_limits(None, 32768)),
            "Glyph limit: none, layers up to 32768 pixels"
        );
    }

    #[test]
    fn walk_skips_the_surrogates() {
        let batch = take_batch(0xD7FF, 3);
        assert_eq!(batch.characters, ['\u{D7FF}', '\u{E000}', '\u{E001}']);
        assert_eq!(batch.next, 0xE002);
    }

    #[test]
    fn walk_starting_inside_the_surrogates_jumps_past_them() {
        let batch = take_batch(0xD900, 1);
        assert_eq!(batch.characters, ['\u{E000}']);
    }

    #[test]
    fn walk_stops_at_the_end_of_unicode() {
        let batch = take_batch(0x10_FFFE, 5);
        assert_eq!(batch.characters, ['\u{10FFFE}', '\u{10FFFF}']);
        assert_eq!(batch.next, LAST_CODE_POINT + 1);
        let after = take_batch(batch.next, 5);
        assert!(after.characters.is_empty());
        assert_eq!(after.next, LAST_CODE_POINT + 1);
    }

    #[test]
    fn state_advances_by_a_full_screen_and_stops_at_the_end() {
        let mut state = AtlasStressState::default();
        assert_eq!(state.advance().len(), BATCH_SIZE);
        assert_eq!(state.shown_first, FIRST_GENERATED_CODE_POINT);
        assert_eq!(
            state.next_code_point,
            FIRST_GENERATED_CODE_POINT + COLUMNS * ART_ROWS
        );
        state.next_code_point = LAST_CODE_POINT + 1;
        let shown = (state.shown_first, state.shown_last);
        assert!(state.advance().is_empty());
        assert!(state.end_reached());
        assert_eq!((state.shown_first, state.shown_last), shown);
    }

    #[test]
    fn art_cells_cover_the_art_rows_and_pad_with_blanks() {
        let cells: Vec<_> = art_cells(&['a']).collect();
        assert_eq!(cells.len(), BATCH_SIZE);
        assert_eq!(cells[0].0, IVec2::new(0, OVERLAY_ROWS.cast_signed()));
        assert_eq!(cells[0].1.glyph, 'a');
        let last = cells.last().map(|(position, _)| *position);
        let expected = IVec2::new((COLUMNS - 1).cast_signed(), (ROWS - 1).cast_signed());
        assert_eq!(last, Some(expected));
    }
}
