//! Hyphenation: one paragraph wrapped in word mode on the left and in hyphenate mode on the right,
//! in columns that Left and Right make narrower or wider.
//!
//! All words go on the text layer, which has twice as many columns as the art layer under it.

use std::fmt;

use bevy::prelude::*;
use bevy_save_state::{SaveStateAppExt, Saved};

use crate::{
    demo::{DRAWING_FONT, DemoScene, DemoScreen, DemoScreenContent, SCENE_TOP_LEFT},
    terminal::{
        BreakMode, Cell, CellPaint, CellRectangle, DrawTarget, GlyphFonts, GridCanvas, GridStack,
        GridWriter, TerminalGrid, TextLine, TextOverlay, WrapLayout, WrapRules,
    },
};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::Hyphenation);
const NAME: &str = "Hyphenation";
const TEXT_NAME: &str = "Hyphenation text";
const ART_COLUMNS: u32 = 40;
const ROWS: u32 = 24;
const ART_FILL: Cell = Cell::new(' ', Color::WHITE, Color::srgb(0.07, 0.07, 0.12));
const TEXT_PAINT: CellPaint = CellPaint::new(Color::WHITE, Color::BLACK);

const LEFT_START: i32 = 1;
const RIGHT_START: i32 = 41;
const LABEL_WIDTH: u32 = 38;
const STATUS_WIDTH: u32 = 70;
const LABEL_ROW: i32 = 1;
const TEXT_ROW: i32 = 3;
/// Rows from the first text row to the last row any width can fill.
const TEXT_ROWS: u32 = 16;
const STATUS_ROW: i32 = 20;
const HELP_ROW: i32 = 21;

const DEFAULT_WIDTH_CELLS: u32 = 16;
const MINIMUM_WIDTH_CELLS: u32 = 6;
const MAXIMUM_WIDTH_CELLS: u32 = 36;

const PARAGRAPH: &str = "Hyphenation table associate project hyphenation";
const HELP_TEXT: &str = "Left and Right make the columns narrower or wider.";

/// What went wrong while drawing the scene.
#[derive(Debug)]
enum HyphenationDemoError {
    GridMissing,
}

impl fmt::Display for HyphenationDemoError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::GridMissing => write!(formatter, "the hyphenation text grid is not spawned"),
        }
    }
}

impl std::error::Error for HyphenationDemoError {}

/// How wide the two columns are.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
#[reflect(Resource, Default)]
struct HyphenationState {
    width_cells: u32,
}

impl Default for HyphenationState {
    fn default() -> Self {
        Self {
            width_cells: DEFAULT_WIDTH_CELLS,
        }
    }
}

/// The two layouts of the scene, kept between frames so that laying out again reuses their memory.
#[derive(Default)]
struct SceneLayouts {
    plain: WrapLayout,
    hyphenated: WrapLayout,
}

/// Registers the hyphenation scene.
pub fn register(app: &mut App) {
    app.init_resource::<HyphenationState>()
        .register_saved_resource::<HyphenationState>()
        .add_systems(OnEnter(SCREEN), spawn_hyphenation)
        .add_systems(
            Update,
            (change_width, draw_text).chain().run_if(in_state(SCREEN)),
        );
}

fn spawn_hyphenation(
    mut commands: Commands,
    fonts: Res<GlyphFonts>,
    mut state: ResMut<HyphenationState>,
) -> Result {
    *state = HyphenationState::default();
    let text = TextOverlay::new(&fonts, &DRAWING_FONT, ART_COLUMNS, ROWS)?;
    let art = GridCanvas::new(ART_COLUMNS, ROWS, ART_FILL);
    commands.spawn((
        Name::new(format!("{NAME} stack")),
        GridStack,
        Transform::from_translation(SCENE_TOP_LEFT),
        DemoScreenContent,
        Saved,
        children![
            (Name::new(NAME), TerminalGrid::from(art), DRAWING_FONT),
            (Name::new(TEXT_NAME), text.into_layer()),
        ],
    ));
    Ok(())
}

fn change_width(keys: Res<ButtonInput<KeyCode>>, mut state: ResMut<HyphenationState>) {
    // A savestate may hold a width outside the range, so clamp before stepping.
    let width = state
        .width_cells
        .clamp(MINIMUM_WIDTH_CELLS, MAXIMUM_WIDTH_CELLS);
    if keys.just_pressed(KeyCode::ArrowLeft) {
        state.width_cells = (width - 1).max(MINIMUM_WIDTH_CELLS);
    } else if keys.just_pressed(KeyCode::ArrowRight) {
        state.width_cells = (width + 1).min(MAXIMUM_WIDTH_CELLS);
    }
}

fn draw_text(
    state: Res<HyphenationState>,
    mut layouts: Local<SceneLayouts>,
    mut grids: Query<(&Name, GridWriter)>,
) -> Result {
    let (_, mut writer) = grids
        .iter_mut()
        .find(|(name, _)| name.as_str() == TEXT_NAME)
        .ok_or(HyphenationDemoError::GridMissing)?;
    draw_scene(&mut writer, &mut layouts, state.width_cells);
    Ok(())
}

fn label(target: &mut impl DrawTarget, position: IVec2, width_cells: u32, text: &str) {
    target.write_truncated_text(TextLine::new(position, width_cells), text, TEXT_PAINT);
}

fn hyphenated_line_count(layout: &WrapLayout) -> usize {
    (0..layout.line_count())
        .filter_map(|line| layout.line(line))
        .filter(|line| line.hyphenated)
        .count()
}

fn draw_scene(target: &mut impl DrawTarget, layouts: &mut SceneLayouts, width_cells: u32) {
    let width = width_cells.clamp(MINIMUM_WIDTH_CELLS, MAXIMUM_WIDTH_CELLS);
    let plain_rules = WrapRules::width(width);
    let hyphenated_rules = WrapRules::width(width).with_break_mode(BreakMode::Hyphenate);
    layouts.plain.lay_out(PARAGRAPH, &plain_rules);
    layouts.hyphenated.lay_out(PARAGRAPH, &hyphenated_rules);

    let empty = CellPaint::new(Color::WHITE, Color::NONE);
    let grid_width = target.width();
    target.fill_rectangle(
        CellRectangle::new(0, TEXT_ROW, grid_width, TEXT_ROWS),
        ' ',
        empty,
    );
    let left_label = IVec2::new(LEFT_START, LABEL_ROW);
    let right_label = IVec2::new(RIGHT_START, LABEL_ROW);
    label(target, left_label, LABEL_WIDTH, "Without hyphenation");
    label(target, right_label, LABEL_WIDTH, "With hyphenation");
    target.write_wrapped_text(IVec2::new(LEFT_START, TEXT_ROW), &layouts.plain, TEXT_PAINT);
    target.write_wrapped_text(
        IVec2::new(RIGHT_START, TEXT_ROW),
        &layouts.hyphenated,
        TEXT_PAINT,
    );

    let status = format!(
        "Width {width} cells, hyphenated lines: {}",
        hyphenated_line_count(&layouts.hyphenated)
    );
    let status_position = IVec2::new(LEFT_START, STATUS_ROW);
    label(target, status_position, STATUS_WIDTH, &status);
    label(
        target,
        IVec2::new(LEFT_START, HELP_ROW),
        STATUS_WIDTH,
        HELP_TEXT,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawn(width_cells: u32) -> GridCanvas {
        let mut canvas = GridCanvas::new(80, ROWS, Cell::default());
        draw_scene(&mut canvas, &mut SceneLayouts::default(), width_cells);
        canvas
    }

    fn text_at(canvas: &GridCanvas, x: i32, y: i32, length: i32) -> String {
        (x..x + length)
            .map(|column| {
                canvas
                    .get(IVec2::new(column, y))
                    .map_or('?', |cell| cell.glyph)
            })
            .collect()
    }

    #[test]
    fn the_left_column_wraps_at_spaces_only() {
        let canvas = drawn(DEFAULT_WIDTH_CELLS);
        assert_eq!(text_at(&canvas, 1, 3, 11), "Hyphenation");
        assert_eq!(text_at(&canvas, 1, 4, 15), "table associate");
        assert_eq!(text_at(&canvas, 1, 5, 7), "project");
        assert_eq!(text_at(&canvas, 1, 6, 11), "hyphenation");
    }

    #[test]
    fn the_right_column_splits_words_and_draws_the_hyphens() {
        let canvas = drawn(DEFAULT_WIDTH_CELLS);
        assert_eq!(text_at(&canvas, 41, 3, 15), "Hyphenation ta-");
        assert_eq!(text_at(&canvas, 41, 4, 13), "ble associate");
        assert_eq!(text_at(&canvas, 41, 5, 15), "project hyphen-");
        assert_eq!(text_at(&canvas, 41, 6, 5), "ation");
    }

    #[test]
    fn the_status_counts_the_hyphenated_lines() {
        let canvas = drawn(DEFAULT_WIDTH_CELLS);
        assert_eq!(
            text_at(&canvas, 1, 20, 35),
            "Width 16 cells, hyphenated lines: 2"
        );
    }

    #[test]
    fn a_wider_column_leaves_no_old_text_behind() {
        let mut canvas = GridCanvas::new(80, ROWS, Cell::default());
        let mut layouts = SceneLayouts::default();
        draw_scene(&mut canvas, &mut layouts, MINIMUM_WIDTH_CELLS);
        draw_scene(&mut canvas, &mut layouts, MAXIMUM_WIDTH_CELLS);
        assert_eq!(
            text_at(&canvas, 1, 3, 35),
            "Hyphenation table associate project"
        );
        assert_eq!(text_at(&canvas, 1, 4, 11), "hyphenation");
        assert_eq!(text_at(&canvas, 1, 5, 11), "           ");
        assert_eq!(text_at(&canvas, 41, 5, 11), "           ");
    }

    #[test]
    fn the_width_is_held_to_its_range() {
        let canvas = drawn(0);
        assert_eq!(text_at(&canvas, 1, 20, 14), "Width 6 cells,");
    }
}
