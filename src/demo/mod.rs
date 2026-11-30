//! The demo: a menu of categories and scenes, with one screen on display at a time.
//!
//! The menu tree and navigation live in [`menu`]; each scene is a module under [`scenes`]. A screen
//! spawns its entities in `OnEnter` and every entity it spawns carries [`DemoScreenContent`], so
//! `OnExit` can remove them all. A savestate load restores the entities and the screen state
//! directly, without running either schedule.

mod menu;
mod scenes;

use std::{borrow::Cow, fmt};

use bevy::{ecs::reflect::ReflectComponent, prelude::*};
use bevy_save_state::{SaveStateAppExt, Saved};
use menu::{DemoScene, DemoScreen, MenuPlugin};

use crate::terminal::{
    Cell, CellPaint, CellRectangle, DrawTarget, FontLookupError, GlyphFonts, GridCanvas, GridError,
    GridFont, GridStack, GridStackCommands, TerminalGrid, TextLine,
};

/// Top-left corner of a scene's own grids: just below the scene header.
pub const SCENE_TOP_LEFT: Vec3 = Vec3::new(-632.0, 336.0, 0.0);
/// The font converted scenes draw their art in; their words go on a half-width text grid.
pub const DRAWING_FONT: GridFont = GridFont::SAIKSISTT_16X16;
/// Line color shared by the box and line scenes.
pub const BOX_FOREGROUND: Color = Color::srgb(0.6, 0.9, 1.0);
/// The box and line scenes' paint: [`BOX_FOREGROUND`] lines on a black background.
pub const BOX_PAINT: CellPaint = CellPaint::new(BOX_FOREGROUND, Color::BLACK);
/// Filled part of the eighth-block bars.
pub const BAR_FILLED: Color = Color::srgb(0.9, 0.7, 0.2);
/// Empty part of the eighth-block bars.
pub const BAR_EMPTY: Color = Color::srgb(0.15, 0.15, 0.25);

/// Marks every entity a demo screen spawns, so leaving the screen can despawn them all.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
pub struct DemoScreenContent;

/// Spawns the demo menu and scenes and handles their keys.
pub struct DemoPlugin;

impl Plugin for DemoPlugin {
    fn build(&self, app: &mut App) {
        app.register_saved_component::<DemoScreenContent>()
            .add_plugins((MenuPlugin, scenes::ScenesPlugin));
        for screen in DemoScreen::all() {
            app.add_systems(OnExit(screen), despawn_screen_content);
        }
    }
}

/// What can go wrong while building or running a demo screen.
#[derive(Debug)]
pub enum DemoError {
    /// A checked write landed outside its grid.
    Grid(GridError),
    /// A menu system ran while a scene was showing.
    NotOnMenuScreen,
    /// A scene system ran while a menu was showing.
    NotOnSceneScreen,
    /// A screen is missing from the menu tree.
    TreeIncomplete,
    /// The selected entry index is past the end of its menu.
    EntryMissing {
        /// The index that has no entry.
        index: usize,
    },
    /// The scene header's escape hint does not fit its row.
    HeaderTooNarrow,
}

impl fmt::Display for DemoError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Grid(error) => write!(formatter, "a grid write failed: {error}"),
            Self::NotOnMenuScreen => write!(formatter, "a menu system ran outside a menu"),
            Self::NotOnSceneScreen => write!(formatter, "a scene system ran outside a scene"),
            Self::TreeIncomplete => write!(formatter, "the demo tree is missing a screen"),
            Self::EntryMissing { index } => write!(formatter, "the menu has no entry {index}"),
            Self::HeaderTooNarrow => write!(formatter, "the escape hint does not fit the header"),
        }
    }
}

impl std::error::Error for DemoError {}

impl From<GridError> for DemoError {
    fn from(error: GridError) -> Self {
        Self::Grid(error)
    }
}

fn despawn_screen_content(mut commands: Commands, content: Query<Entity, With<DemoScreenContent>>) {
    for entity in &content {
        commands.entity(entity).despawn();
    }
}

/// The font a scene writes its words in, and how many of its columns span one drawing column.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OverlayFont {
    font: GridFont,
    column_scale: u32,
}

impl OverlayFont {
    /// The font of the text grid.
    pub const fn font(&self) -> &GridFont {
        &self.font
    }

    /// Text columns per drawing column: 2 for a half-width font, 1 for the fallback.
    pub const fn column_scale(&self) -> u32 {
        self.column_scale
    }

    /// Finds the text font for `drawing_font`: a loaded font of the same cell height and half the
    /// cell width, or `drawing_font` itself when there is none.
    ///
    /// # Errors
    /// Returns [`FontLookupError`] when `drawing_font` is not loaded.
    pub fn resolve(fonts: &GlyphFonts, drawing_font: &GridFont) -> Result<Self, FontLookupError> {
        let drawing_size = fonts.cell_size(drawing_font)?;
        let candidates = fonts
            .iter()
            .map(|(font, loaded)| (font, loaded.cell_size()));
        Ok(match pick_half_width_font(drawing_size, candidates) {
            Some(font) => Self {
                font: font.clone(),
                column_scale: HALF_WIDTH_COLUMN_SCALE,
            },
            None => {
                warn!(
                    "no half-width text font for {}; labels use the drawing font and may be cut off",
                    drawing_font.name()
                );
                Self {
                    font: drawing_font.clone(),
                    column_scale: 1,
                }
            }
        })
    }
}

/// Text columns per drawing column when the text font is half as wide as the drawing font.
const HALF_WIDTH_COLUMN_SCALE: u32 = 2;

/// The font among `candidates` with the drawing font's cell height and exactly half its width.
/// A Saiksistt font wins over other matches, so fonts a scene registers (such as TrueType ones)
/// never take over the text overlay of other scenes. Other ties resolve to the lowest name, so
/// the choice does not depend on map order.
fn pick_half_width_font<'a>(
    drawing_size: UVec2,
    candidates: impl IntoIterator<Item = (&'a GridFont, UVec2)>,
) -> Option<&'a GridFont> {
    candidates
        .into_iter()
        .filter(|(_, size)| {
            size.y == drawing_size.y && size.x * HALF_WIDTH_COLUMN_SCALE == drawing_size.x
        })
        .map(|(font, _)| font)
        .min_by_key(|font| (!GridFont::SAIKSISTT_ALL.contains(font), font.name()))
}

/// The see-through text canvas laid over a scene's drawing grid.
#[derive(Debug)]
pub struct TextLayer {
    canvas: GridCanvas,
    font: GridFont,
    column_scale: u32,
}

impl TextLayer {
    /// A canvas covering `drawing_columns` by `rows` cells of the drawing grid. Empty cells have no
    /// background, so the art shows through.
    pub fn new(overlay_font: &OverlayFont, drawing_columns: u32, rows: u32) -> Self {
        let empty = Cell::new(' ', Color::WHITE, Color::NONE);
        Self {
            canvas: GridCanvas::new(drawing_columns * overlay_font.column_scale(), rows, empty),
            font: overlay_font.font().clone(),
            column_scale: overlay_font.column_scale(),
        }
    }

    /// Writes white text on black starting at the text column that lies over the drawing cell
    /// `position`.
    pub fn label(&mut self, position: IVec2, text: &str) {
        self.write(position, text, CellPaint::new(Color::WHITE, Color::BLACK));
    }

    /// Writes text in `paint` starting at the text column over the drawing cell `position`. A
    /// background of `Color::NONE` lets the art behind the text show.
    pub fn write(&mut self, position: IVec2, text: &str, paint: CellPaint) {
        let text_position = IVec2::new(
            position.x.saturating_mul(self.column_scale.cast_signed()),
            position.y,
        );
        self.canvas.write_text(text_position, text, paint);
    }

    /// Writes `text` in `paint` into a window of `width_cells` text columns that starts at the text
    /// column over the drawing cell `position`. The rest of the window is cleared with spaces in
    /// the same paint, so a readout always covers the one before it.
    pub fn write_line(&mut self, position: IVec2, width_cells: u32, text: &str, paint: CellPaint) {
        let text_position = IVec2::new(
            position.x.saturating_mul(self.column_scale.cast_signed()),
            position.y,
        );
        self.canvas
            .write_truncated_text(TextLine::new(text_position, width_cells), text, paint);
    }

    /// Darkens the text cells over `drawing_rectangle` (in drawing-grid cells) by `amount`, so
    /// words dim together with the art behind them.
    pub fn dim_rectangle(&mut self, drawing_rectangle: CellRectangle, amount: f32) {
        let text_rectangle = CellRectangle::new(
            drawing_rectangle
                .x
                .saturating_mul(self.column_scale.cast_signed()),
            drawing_rectangle.y,
            drawing_rectangle.width.saturating_mul(self.column_scale),
            drawing_rectangle.height,
        );
        self.canvas.dim_rectangle(text_rectangle, amount);
    }
}

/// Spawns a two-layer stack named "`name` stack": the scene's drawing grid named `name` at the
/// bottom and its text grid named "`name` text" on top.
pub fn spawn_grid_pair(
    mut commands: Commands,
    name: &'static str,
    drawing_font: GridFont,
    drawing: GridCanvas,
    text: TextLayer,
) {
    let mut stack = commands.spawn((
        Name::new(format!("{name} stack")),
        GridStack,
        Transform::from_translation(SCENE_TOP_LEFT),
        DemoScreenContent,
        Saved,
    ));
    stack.push_layer(stack_layer(name, drawing, drawing_font));
    stack.push_layer(stack_layer(format!("{name} text"), text.canvas, text.font));
}

/// The parts of one stack layer. Layers leave out [`DemoScreenContent`]: they are despawned
/// together with their stack.
pub fn stack_layer(
    name: impl Into<Cow<'static, str>>,
    canvas: GridCanvas,
    font: GridFont,
) -> impl Bundle {
    (
        Name::new(name.into()),
        TerminalGrid::from(canvas),
        font,
        Saved,
    )
}

/// Spawns a grid owned by the current screen, with its top-left corner at `top_left`.
pub fn spawn_grid<'a>(
    commands: &'a mut Commands,
    name: impl Into<Cow<'static, str>>,
    canvas: GridCanvas,
    font: GridFont,
    top_left: Vec3,
) -> EntityCommands<'a> {
    commands.spawn((
        Name::new(name.into()),
        TerminalGrid::from(canvas),
        font,
        Transform::from_translation(top_left),
        Visibility::default(),
        DemoScreenContent,
        Saved,
    ))
}

/// Writes `cell` at `position`, or reports that the cell is outside the grid.
pub fn put_cell(grid: &mut GridCanvas, position: IVec2, cell: Cell) -> Result<(), DemoError> {
    Ok(grid.set_checked(position, cell)?)
}

/// Writes white text on black at `position`.
pub fn label(grid: &mut GridCanvas, position: IVec2, text: &str) {
    grid.write_text(position, text, CellPaint::new(Color::WHITE, Color::BLACK));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sizes() -> Vec<(GridFont, UVec2)> {
        vec![
            (GridFont::SAIKSISTT_8X8, UVec2::new(8, 8)),
            (GridFont::SAIKSISTT_8X16, UVec2::new(8, 16)),
            (GridFont::SAIKSISTT_16X16, UVec2::new(16, 16)),
            (GridFont::SAIKSISTT_16X32, UVec2::new(16, 32)),
        ]
    }

    fn pick(drawing_size: UVec2, candidates: &[(GridFont, UVec2)]) -> Option<&GridFont> {
        pick_half_width_font(
            drawing_size,
            candidates.iter().map(|(font, size)| (font, *size)),
        )
    }

    #[test]
    fn half_width_font_has_the_same_height_and_half_the_width() {
        let candidates = sizes();
        assert_eq!(
            pick(UVec2::new(16, 16), &candidates),
            Some(&GridFont::SAIKSISTT_8X16)
        );
        assert_eq!(
            pick(UVec2::new(16, 32), &candidates),
            None,
            "no 8x32 font exists"
        );
    }

    #[test]
    fn saiksistt_wins_over_other_matches_with_a_lower_name() {
        let mut candidates = sizes();
        candidates.push((GridFont::named("Fira Mono hard"), UVec2::new(8, 16)));
        candidates.reverse();
        assert_eq!(
            pick(UVec2::new(16, 16), &candidates),
            Some(&GridFont::SAIKSISTT_8X16)
        );
    }

    #[test]
    fn several_other_matches_resolve_to_the_lowest_name() {
        let candidates = vec![
            (GridFont::named("bbb"), UVec2::new(8, 16)),
            (GridFont::named("aaa"), UVec2::new(8, 16)),
        ];
        assert_eq!(
            pick(UVec2::new(16, 16), &candidates).map(GridFont::name),
            Some("aaa")
        );
    }

    #[test]
    fn labels_land_over_the_scaled_column() {
        let overlay_font = OverlayFont {
            font: GridFont::SAIKSISTT_8X16,
            column_scale: 2,
        };
        let mut layer = TextLayer::new(&overlay_font, 10, 3);
        assert_eq!(layer.canvas.width(), 20);
        layer.label(IVec2::new(3, 1), "Hi");
        let glyph_at = |x, y| layer.canvas.get(IVec2::new(x, y)).map(|cell| cell.glyph);
        assert_eq!(glyph_at(6, 1), Some('H'));
        assert_eq!(glyph_at(7, 1), Some('i'));
    }

    #[test]
    fn dimming_covers_the_scaled_columns_only() {
        let overlay_font = OverlayFont {
            font: GridFont::SAIKSISTT_8X16,
            column_scale: 2,
        };
        let mut layer = TextLayer::new(&overlay_font, 4, 1);
        layer.write(
            IVec2::ZERO,
            "abcdefgh",
            CellPaint::new(Color::WHITE, Color::NONE),
        );
        layer.dim_rectangle(CellRectangle::new(1, 0, 2, 1), 0.5);
        let foreground_at = |column| {
            layer
                .canvas
                .get(IVec2::new(column, 0))
                .map(|cell| cell.foreground)
        };
        assert_eq!(foreground_at(1), Some(Color::WHITE));
        assert_ne!(foreground_at(2), Some(Color::WHITE));
        assert_ne!(foreground_at(5), Some(Color::WHITE));
        assert_eq!(foreground_at(6), Some(Color::WHITE));
        let background = layer
            .canvas
            .get(IVec2::new(3, 0))
            .map(|cell| cell.background.alpha());
        assert_eq!(background, Some(0.0));
    }

    #[test]
    fn dimming_a_huge_rectangle_does_not_overflow() {
        let overlay_font = OverlayFont {
            font: GridFont::SAIKSISTT_8X16,
            column_scale: 2,
        };
        let mut layer = TextLayer::new(&overlay_font, 4, 1);
        layer.write(
            IVec2::ZERO,
            "abcdefgh",
            CellPaint::new(Color::WHITE, Color::NONE),
        );
        layer.dim_rectangle(CellRectangle::new(-5, 0, 3_000_000_000, 1), 0.5);
        let foreground_at = |column| {
            layer
                .canvas
                .get(IVec2::new(column, 0))
                .map(|cell| cell.foreground)
        };
        assert_ne!(foreground_at(0), Some(Color::WHITE));
        assert_ne!(foreground_at(7), Some(Color::WHITE));
    }

    #[test]
    fn empty_text_cells_are_see_through() {
        let overlay_font = OverlayFont {
            font: GridFont::SAIKSISTT_16X16,
            column_scale: 1,
        };
        let layer = TextLayer::new(&overlay_font, 4, 2);
        assert_eq!(layer.canvas.width(), 4);
        let background = layer.canvas.get(IVec2::ZERO).map(|cell| cell.background);
        assert_eq!(background, Some(Color::NONE));
    }
}
