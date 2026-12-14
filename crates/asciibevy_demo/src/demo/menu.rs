//! The demo menu: the menu tree, the screen state, the menu grid, the scene header, and the keyboard
//! and mouse input that moves between screens.

use std::num::TryFromIntError;

use asciibevy::{prelude::*, save_state::SaveStateAppExt};
use asciibevy_ui::no_widget_wants_escape;
use bevy::{
    ecs::{reflect::ReflectComponent, schedule::SystemCondition as _, system::SystemParam},
    input::common_conditions::input_just_pressed,
    prelude::*,
    window::CursorMoved,
};

use super::{DemoError, DemoScreenContent, label};

const MENU_FONT: GridFont = GridFont::SAIKSISTT_8X16;
// Centered in the 1280 pixel window: (1280 - 66 * 8) / 2 = 376 pixels from the left edge.
const MENU_TOP_LEFT: Vec3 = Vec3::new(-264.0, 340.0, 0.0);
const MENU_COLUMNS: u32 = 66;
/// Columns between the frame's left and right lines.
const ENTRY_WIDTH_CELLS: u32 = 64;
const ENTRY_WIDTH: usize = ENTRY_WIDTH_CELLS as usize;
const TEXT_COLUMN: i32 = 2;
const ENTRY_COLUMN: i32 = 1;
const TITLE_ROW: i32 = 1;
const TITLE_DIVIDER_ROW: i32 = 2;
const FIRST_ENTRY_ROW: i32 = 3;
/// Rows that are not entries: top line, title, divider, blank, help, and bottom line.
const NON_ENTRY_ROWS: u32 = 6;
const SUBMENU_SUFFIX: &str = " >";
const SELECTED_MARKER: &str = "> ";
const UNSELECTED_MARKER: &str = "  ";
const HELP_TEXT: &str = "Up and Down to move, Enter or click to open";
const HELP_TEXT_WITH_ESCAPE: &str =
    "Up and Down to move, Enter or click to open, Escape to go back";
const BREADCRUMB_SEPARATOR: &str = " > ";
const FRAME_COLOR: Color = Color::srgb(0.6, 0.9, 1.0);

/// The header draws above every scene layer (stacks start at z 0), so a scene never hides it
/// and equal depths never leave the order to the renderer's tie-break.
const HEADER_TOP_LEFT: Vec3 = Vec3::new(-640.0, 360.0, 0.5);
// 135 columns of 8 pixels end at x = 1080 from the window's left edge, where the FPS overlay begins.
const HEADER_COLUMNS: u32 = 135;
const HEADER_FOREGROUND: Color = Color::WHITE;
const HEADER_BACKGROUND: Color = Color::srgb(0.12, 0.12, 0.3);

/// A menu in the demo tree.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DemoMenu {
    /// The first menu, listing the categories.
    Top,
    /// Font demos.
    Fonts,
    /// Box and border demos.
    BoxesAndBorders,
    /// Drawing helper demos.
    Drawing,
    /// The standard and custom junction galleries.
    JunctionGallery,
    /// Pointer and input demos.
    Input,
    /// Text layout demos.
    Text,
    /// Demos of a grid as a window onto a larger map.
    Maps,
    /// Tween and timeline demos.
    Animation,
    /// Demos of how text wraps, hyphenates, is painted, tagged, and styled.
    TextLayout,
    /// Demos of whole screens built from text.
    TextScreens,
    /// Demos of the interface widgets: labels, skins, and the pieces for building new widgets.
    Widgets,
}

impl DemoMenu {
    const ALL: [Self; 12] = [
        Self::Top,
        Self::Fonts,
        Self::BoxesAndBorders,
        Self::Drawing,
        Self::JunctionGallery,
        Self::Input,
        Self::Text,
        Self::Maps,
        Self::Animation,
        Self::TextLayout,
        Self::TextScreens,
        Self::Widgets,
    ];
}

/// A scene in the demo tree.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DemoScene {
    /// The 80 by 25 font test card.
    TestCard,
    /// The box whose font Tab cycles.
    FontCycle,
    /// A custom glyph sheet with Saiksistt as the fallback.
    FallbackSheet,
    /// One box per line style.
    LineStyles,
    /// Lines crossing in every style pairing.
    Crossings,
    /// Boxes whose lines meet in different styles.
    MixedBorders,
    /// The junctions Unicode has glyphs for.
    StandardJunctions,
    /// The junctions only the fonts' private-use glyphs can draw.
    CustomJunctions,
    /// Filled and dimmed rectangles.
    FillAndDim,
    /// Eighth-block bars.
    EighthBlockBars,
    /// Line walking and distance measures.
    LinesAndDistances,
    /// Circles, diamonds, and squares.
    Shapes,
    /// Shapes cut off at the grid's edges, and ovals fitted in rectangles.
    OffEdgeAndOvals,
    /// Tens of thousands of generated glyphs that grow and fill the font atlas.
    AtlasStress,
    /// Grid layers drawn in a stack that the keys reorder, hide, add, and remove.
    LayerStack,
    /// A pattern that the keys scroll, clear, and resize with its stack.
    ResizeAndScroll,
    /// Perceptual color mixing, hue colors, gradients, and palette snapping.
    ColorGradients,
    /// Layer and cell under the pointer, from `GridPointer` and from picking events.
    PointerPicking,
    /// Picking through a second camera that covers the right half of the window.
    ViewportPicking,
    /// Wrapped, cut-off, and scrolling text, and a caret moving through wrapped lines.
    WordWrap,
    /// Glyph sheets with a color key, tinted or drawn in their own colors.
    ColorKeyedSheets,
    /// A large generated map seen through a grid that the arrow keys scroll smoothly.
    MapWindow,
    /// Saturation, tint, mix, invert, and alpha on a layer, its stack, and the screen.
    LayerColorEffects,
    /// The same paragraph wrapped with and without hyphenation, side by side.
    Hyphenation,
    /// Tweens, a staggered row, and nested timelines that a clock drives and the keys seek.
    TweenTimeline,
    /// Gradients, highlights, kept backgrounds, and a typewriter reveal on painted text.
    TextPaint,
    /// Animated wave, pulse, flash, rainbow, glyph cycle, and ripple effects over shapes of cells.
    CellEffects,
    /// Layers with an offset, parallax, zoom, and rotation that the keys change.
    LayerPlacement,
    /// A TrueType font drawn with smooth and with hard edges, with Saiksistt as the fallback.
    TrueTypeFont,
    /// A marker on a finite map that a camera frames, clamps at the edges, and zooms.
    CameraFraming,
    /// Curves, circles, and shapes drawn in dots and blocks smaller than a cell.
    SubCellDrawing,
    /// Layers clipped to named panels of a stack, with a panel that the arrow keys move.
    LayerPanels,
    /// Colored, highlighted, and paused text from tags in one string.
    TextTags,
    /// Popups with drop shadows on a finer layer, whose sides, corners, and one popup the keys change.
    DropShadows,
    /// Underlined menu hotkeys, an underlined typing preview, and struck-through list items.
    TextStyles,
    /// Wrapped Latin and CJK text and a text field with a caret, on a grid that gives wide
    /// characters two cells.
    WideCharacters,
    /// A journal page whose text wraps, hyphenates, and scrolls itself.
    WrappedTextPage,
    /// An image drawn in half-block glyphs, and a font registered while the scene runs.
    GlyphArt,
    /// A story journal in one stack: a panel of hyphenated, paged text with a game style, and a
    /// panel of glyph art.
    ScrollingJournal,
    /// Pieces on an 8 by 8 board that the keys slide and swap, and a glyph that a panel clips.
    SlidingPieces,
    /// A board that `FitToWindow` scales and centers, and a key that makes it fill the window.
    FitToWindow,
    /// Two titled lists in boxes that the keys and the wheel scroll, a blinking prompt, and a
    /// rename field with a caret.
    FileBrowser,
    /// Pieces that pop, flash, fade, and vanish when picked.
    PieceEffects,
    /// An 8 by 8 chess board whose pieces slide, capture, and fill a captured list.
    ChessBoard,
    /// A dialogue box whose framed text types itself out, then a blinking prompt and two choices.
    DialogueBox,
    /// A roguelike message log that keeps the last messages, newest at the bottom.
    MessageLog,
    /// A fireball that the player aims: a tinted radius, a tooltip, a flying glyph, a burst, and a
    /// result popup.
    SpellTargeting,
    /// A match-three puzzle on an 8 by 8 board that fits a phone screen: drag or tap to swap.
    MatchPuzzle,
    /// A roguelike screen: a map that follows the player, a stats panel, and a message log.
    MapAndHud,
    /// Labels in three alignments, a skin set for all labels, one label with its own skin, and
    /// one label that the scene draws itself.
    LabelsAndSkins,
    /// Sliders with steps, snap points, and a skin, and buttons that count presses.
    SlidersAndButtons,
    /// Three drop-downs: a short list, a long list that scrolls, and one at the bottom edge whose
    /// list opens upward.
    DropDowns,
    /// A settings screen: checkboxes, a name text field, and a disabled checkbox.
    SettingsScreen,
    /// A long log in a window with a vertical and a horizontal scrollbar whose thumbs glide.
    Scrollbars,
    /// Progress bars in four fill directions, a timer-driven loading bar, a health bar, a level
    /// meter, and two bars that glide with an eased move and a spring.
    ProgressBars,
}

impl DemoScene {
    const ALL: [Self; 55] = [
        Self::TestCard,
        Self::FontCycle,
        Self::FallbackSheet,
        Self::LineStyles,
        Self::Crossings,
        Self::MixedBorders,
        Self::StandardJunctions,
        Self::CustomJunctions,
        Self::FillAndDim,
        Self::EighthBlockBars,
        Self::LinesAndDistances,
        Self::Shapes,
        Self::OffEdgeAndOvals,
        Self::AtlasStress,
        Self::LayerStack,
        Self::ResizeAndScroll,
        Self::ColorGradients,
        Self::PointerPicking,
        Self::ViewportPicking,
        Self::WordWrap,
        Self::ColorKeyedSheets,
        Self::MapWindow,
        Self::LayerColorEffects,
        Self::Hyphenation,
        Self::TweenTimeline,
        Self::TextPaint,
        Self::CellEffects,
        Self::LayerPlacement,
        Self::TrueTypeFont,
        Self::CameraFraming,
        Self::SubCellDrawing,
        Self::LayerPanels,
        Self::TextTags,
        Self::DropShadows,
        Self::TextStyles,
        Self::WideCharacters,
        Self::WrappedTextPage,
        Self::GlyphArt,
        Self::ScrollingJournal,
        Self::SlidingPieces,
        Self::FitToWindow,
        Self::FileBrowser,
        Self::PieceEffects,
        Self::ChessBoard,
        Self::DialogueBox,
        Self::MessageLog,
        Self::SpellTargeting,
        Self::MatchPuzzle,
        Self::MapAndHud,
        Self::LabelsAndSkins,
        Self::SlidersAndButtons,
        Self::DropDowns,
        Self::SettingsScreen,
        Self::Scrollbars,
        Self::ProgressBars,
    ];
}

/// The one screen on display: a menu or a scene.
#[derive(States, Reflect, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DemoScreen {
    /// A menu listing entries.
    Menu(DemoMenu),
    /// One demo scene.
    Scene(DemoScene),
}

impl Default for DemoScreen {
    fn default() -> Self {
        Self::Menu(DemoMenu::Top)
    }
}

impl DemoScreen {
    /// Every screen, menus first.
    pub fn all() -> impl Iterator<Item = Self> {
        DemoMenu::ALL
            .into_iter()
            .map(Self::Menu)
            .chain(DemoScene::ALL.into_iter().map(Self::Scene))
    }
}

type DemoTarget = MenuTarget<DemoMenu, DemoScene>;

impl From<DemoScreen> for DemoTarget {
    fn from(screen: DemoScreen) -> Self {
        match screen {
            DemoScreen::Menu(menu) => Self::Menu(menu),
            DemoScreen::Scene(scene) => Self::Scene(scene),
        }
    }
}

impl From<DemoTarget> for DemoScreen {
    fn from(target: DemoTarget) -> Self {
        match target {
            MenuTarget::Menu(menu) => Self::Menu(menu),
            MenuTarget::Scene(scene) => Self::Scene(scene),
        }
    }
}

/// What an entry opens: a submenu or a scene.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuTarget<MenuId, SceneId> {
    /// A submenu.
    Menu(MenuId),
    /// A scene.
    Scene(SceneId),
}

/// One row of a menu.
#[derive(Debug)]
pub struct MenuEntry<MenuId, SceneId> {
    /// Text shown in the menu and in breadcrumbs.
    pub title: &'static str,
    /// What the entry opens.
    pub target: MenuTarget<MenuId, SceneId>,
}

/// A menu and its entries, in display order.
#[derive(Debug)]
pub struct MenuNode<MenuId: 'static, SceneId: 'static> {
    /// The menu this node describes.
    pub id: MenuId,
    /// Breadcrumb text of the menu.
    pub title: &'static str,
    /// Rows in display order.
    pub entries: &'static [MenuEntry<MenuId, SceneId>],
}

/// A tree of menus whose leaves are scenes. Each target is listed in exactly one menu, so every
/// target has one parent. The first node is the top menu.
#[derive(Debug)]
pub struct MenuTree<MenuId: 'static, SceneId: 'static> {
    /// All menus.
    pub menus: &'static [MenuNode<MenuId, SceneId>],
}

impl<MenuId: Copy + Eq + 'static, SceneId: Copy + Eq + 'static> MenuTree<MenuId, SceneId> {
    /// The node of `id`.
    pub fn menu(&self, id: MenuId) -> Option<&MenuNode<MenuId, SceneId>> {
        self.menus.iter().find(|node| node.id == id)
    }

    /// The menu that lists `target`, or `None` for the top menu.
    pub fn parent_of(&self, target: MenuTarget<MenuId, SceneId>) -> Option<MenuId> {
        self.menus
            .iter()
            .find(|node| node.entries.iter().any(|entry| entry.target == target))
            .map(|node| node.id)
    }

    /// Where Escape goes from `screen`: the menu that lists it, or `screen` itself on the top
    /// menu.
    pub fn escape_target(
        &self,
        screen: MenuTarget<MenuId, SceneId>,
    ) -> MenuTarget<MenuId, SceneId> {
        self.parent_of(screen).map_or(screen, MenuTarget::Menu)
    }

    /// The titles from the top menu down to `target`, or `None` if `target` is not in the tree.
    pub fn breadcrumb(&self, target: MenuTarget<MenuId, SceneId>) -> Option<Vec<&'static str>> {
        let mut titles = Vec::new();
        let mut current = target;
        // The bound stops a malformed tree whose parents loop.
        for _ in 0..=self.menus.len() {
            titles.push(self.title_of(current)?);
            let Some(parent) = self.parent_of(current) else {
                titles.reverse();
                return Some(titles);
            };
            current = MenuTarget::Menu(parent);
        }
        None
    }

    fn title_of(&self, target: MenuTarget<MenuId, SceneId>) -> Option<&'static str> {
        match target {
            MenuTarget::Menu(menu) => self.menu(menu).map(|node| node.title),
            MenuTarget::Scene(_) => self
                .menus
                .iter()
                .flat_map(|node| node.entries)
                .find(|entry| entry.target == target)
                .map(|entry| entry.title),
        }
    }
}

const fn submenu(title: &'static str, menu: DemoMenu) -> MenuEntry<DemoMenu, DemoScene> {
    MenuEntry {
        title,
        target: MenuTarget::Menu(menu),
    }
}

const fn scene(title: &'static str, scene: DemoScene) -> MenuEntry<DemoMenu, DemoScene> {
    MenuEntry {
        title,
        target: MenuTarget::Scene(scene),
    }
}

/// The demo's menu tree.
static DEMO_TREE: MenuTree<DemoMenu, DemoScene> = MenuTree {
    menus: &[
        MenuNode {
            id: DemoMenu::Top,
            title: "Demos",
            entries: &[
                submenu("Fonts", DemoMenu::Fonts),
                submenu("Boxes and borders", DemoMenu::BoxesAndBorders),
                submenu("Drawing", DemoMenu::Drawing),
                submenu("Input", DemoMenu::Input),
                submenu("Text", DemoMenu::Text),
                submenu("Maps", DemoMenu::Maps),
                submenu("Animation", DemoMenu::Animation),
                submenu("Widgets", DemoMenu::Widgets),
            ],
        },
        MenuNode {
            id: DemoMenu::Widgets,
            title: "Widgets",
            entries: &[
                scene("Labels and skins", DemoScene::LabelsAndSkins),
                scene("Sliders and buttons", DemoScene::SlidersAndButtons),
                scene("Drop-downs", DemoScene::DropDowns),
                scene("Settings screen", DemoScene::SettingsScreen),
                scene("Scrollbars", DemoScene::Scrollbars),
                scene("Progress bars", DemoScene::ProgressBars),
            ],
        },
        MenuNode {
            id: DemoMenu::Fonts,
            title: "Fonts",
            entries: &[
                scene("Test card", DemoScene::TestCard),
                scene("Font cycle", DemoScene::FontCycle),
                scene("Custom sheet with fallback", DemoScene::FallbackSheet),
                scene("Atlas stress", DemoScene::AtlasStress),
                scene("Color-keyed sheets", DemoScene::ColorKeyedSheets),
                scene("TrueType font", DemoScene::TrueTypeFont),
                scene("Glyph art", DemoScene::GlyphArt),
            ],
        },
        MenuNode {
            id: DemoMenu::BoxesAndBorders,
            title: "Boxes and borders",
            entries: &[
                scene("Line styles", DemoScene::LineStyles),
                scene("Crossings", DemoScene::Crossings),
                scene("Mixed borders", DemoScene::MixedBorders),
                submenu("Junction gallery", DemoMenu::JunctionGallery),
            ],
        },
        MenuNode {
            id: DemoMenu::JunctionGallery,
            title: "Junction gallery",
            entries: &[
                scene("Standard junctions", DemoScene::StandardJunctions),
                scene("Custom junctions", DemoScene::CustomJunctions),
            ],
        },
        MenuNode {
            id: DemoMenu::Drawing,
            title: "Drawing",
            entries: &[
                scene("Fill and dim", DemoScene::FillAndDim),
                scene("Eighth-block bars", DemoScene::EighthBlockBars),
                scene("Lines and distances", DemoScene::LinesAndDistances),
                scene("Shapes", DemoScene::Shapes),
                scene("Off-edge shapes and ovals", DemoScene::OffEdgeAndOvals),
                scene("Layer stack", DemoScene::LayerStack),
                scene("Resize and scroll", DemoScene::ResizeAndScroll),
                scene("Color mixing and gradients", DemoScene::ColorGradients),
                scene("Layer color effects", DemoScene::LayerColorEffects),
                scene("Sub-cell drawing", DemoScene::SubCellDrawing),
                scene("Drop shadows", DemoScene::DropShadows),
            ],
        },
        MenuNode {
            id: DemoMenu::Input,
            title: "Input",
            entries: &[
                scene("Pointer picking", DemoScene::PointerPicking),
                scene("Viewport picking", DemoScene::ViewportPicking),
            ],
        },
        MenuNode {
            id: DemoMenu::Text,
            title: "Text",
            entries: &[
                submenu("Text layout", DemoMenu::TextLayout),
                submenu("Text screens", DemoMenu::TextScreens),
            ],
        },
        MenuNode {
            id: DemoMenu::TextLayout,
            title: "Text layout",
            entries: &[
                scene("Word wrap", DemoScene::WordWrap),
                scene("Hyphenation", DemoScene::Hyphenation),
                scene("Text paint", DemoScene::TextPaint),
                scene("Text tags", DemoScene::TextTags),
                scene("Text styles", DemoScene::TextStyles),
                scene("Wide characters", DemoScene::WideCharacters),
            ],
        },
        MenuNode {
            id: DemoMenu::TextScreens,
            title: "Text screens",
            entries: &[
                scene("Wrapped text", DemoScene::WrappedTextPage),
                scene("Scrolling journal", DemoScene::ScrollingJournal),
                scene("File browser", DemoScene::FileBrowser),
                scene("Dialogue box", DemoScene::DialogueBox),
                scene("Message log", DemoScene::MessageLog),
            ],
        },
        MenuNode {
            id: DemoMenu::Maps,
            title: "Maps",
            entries: &[
                scene("Map window", DemoScene::MapWindow),
                scene("Layer placement and parallax", DemoScene::LayerPlacement),
                scene("Camera framing", DemoScene::CameraFraming),
                scene("Layer panels", DemoScene::LayerPanels),
                scene("Fit to window", DemoScene::FitToWindow),
                scene("Spell targeting", DemoScene::SpellTargeting),
                scene("Map and HUD", DemoScene::MapAndHud),
            ],
        },
        MenuNode {
            id: DemoMenu::Animation,
            title: "Animation",
            entries: &[
                scene("Tweens and timelines", DemoScene::TweenTimeline),
                scene("Cell effects", DemoScene::CellEffects),
                scene("Sliding pieces", DemoScene::SlidingPieces),
                scene("Piece effects", DemoScene::PieceEffects),
                scene("Chess board", DemoScene::ChessBoard),
                scene("Match puzzle", DemoScene::MatchPuzzle),
            ],
        },
    ],
};

/// A move of the selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SelectionStep {
    Up,
    Down,
}

/// The selection after `step`, stopping at the first and last of `entry_count` entries.
fn step_selection(current: usize, step: SelectionStep, entry_count: usize) -> usize {
    let last = entry_count.saturating_sub(1);
    match step {
        SelectionStep::Up => current.saturating_sub(1).min(last),
        SelectionStep::Down => (current + 1).min(last),
    }
}

/// The entry shown on grid row `row`, if one is.
fn entry_on_row(row: i32, entry_count: usize) -> Option<usize> {
    let index = usize::try_from(row.checked_sub(FIRST_ENTRY_ROW)?).ok()?;
    (index < entry_count).then_some(index)
}

/// The text of one entry row, padded to the frame's inner width so a selected row's background
/// fills it. A submenu ends with a ">" so it differs from a scene without color.
fn entry_row_text(title: &str, is_submenu: bool, is_selected: bool) -> String {
    let marker = if is_selected {
        SELECTED_MARKER
    } else {
        UNSELECTED_MARKER
    };
    let reserved = marker.len() + if is_submenu { SUBMENU_SUFFIX.len() } else { 0 };
    let mut text = format!("{marker}{title:<width$}", width = ENTRY_WIDTH - reserved);
    if is_submenu {
        text.push_str(SUBMENU_SUFFIX);
    }
    text
}

struct EntryRow {
    line: TextLine,
    text: String,
    paint: CellPaint,
}

/// Every row of `node` with the colors of a menu whose entry `selected` is highlighted: the
/// selected row swaps foreground and background.
fn entry_rows(
    node: &MenuNode<DemoMenu, DemoScene>,
    selected: usize,
) -> Result<Vec<EntryRow>, TryFromIntError> {
    let entry_area = CellRectangle::new(
        ENTRY_COLUMN,
        FIRST_ENTRY_ROW,
        ENTRY_WIDTH_CELLS,
        u32::try_from(node.entries.len())?,
    );
    Ok((0..)
        .zip(node.entries.iter().enumerate())
        .map(|(row, (index, entry))| {
            let is_selected = index == selected;
            let is_submenu = matches!(entry.target, MenuTarget::Menu(_));
            let paint = if is_selected {
                CellPaint::new(Color::BLACK, Color::WHITE)
            } else {
                CellPaint::new(Color::WHITE, Color::BLACK)
            };
            EntryRow {
                line: TextLine::in_row(entry_area, row),
                text: entry_row_text(entry.title, is_submenu, is_selected),
                paint,
            }
        })
        .collect())
}

/// Marks the menu grid.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
pub struct MenuGrid;

/// Marks the header grid that every scene screen shows.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
pub struct SceneHeader;

/// The selected entry index of each menu, so going back highlights the entry you came from.
#[derive(Resource, Reflect, Default, Debug)]
#[reflect(Resource, Default)]
pub struct MenuSelections {
    top: usize,
    fonts: usize,
    boxes_and_borders: usize,
    drawing: usize,
    junction_gallery: usize,
    input: usize,
    text: usize,
    maps: usize,
    animation: usize,
    text_layout: usize,
    text_screens: usize,
    #[reflect(default)]
    widgets: usize,
}

impl MenuSelections {
    /// Clamped to the menu's entries, because the stored index comes from savestates, which may
    /// predate a change to the menu tree.
    fn get(&self, menu: DemoMenu) -> usize {
        let stored = match menu {
            DemoMenu::Top => self.top,
            DemoMenu::Fonts => self.fonts,
            DemoMenu::BoxesAndBorders => self.boxes_and_borders,
            DemoMenu::Drawing => self.drawing,
            DemoMenu::JunctionGallery => self.junction_gallery,
            DemoMenu::Input => self.input,
            DemoMenu::Text => self.text,
            DemoMenu::Maps => self.maps,
            DemoMenu::Animation => self.animation,
            DemoMenu::TextLayout => self.text_layout,
            DemoMenu::TextScreens => self.text_screens,
            DemoMenu::Widgets => self.widgets,
        };
        let entry_count = DEMO_TREE.menu(menu).map_or(0, |node| node.entries.len());
        stored.min(entry_count.saturating_sub(1))
    }

    fn set(&mut self, menu: DemoMenu, index: usize) {
        let slot = match menu {
            DemoMenu::Top => &mut self.top,
            DemoMenu::Fonts => &mut self.fonts,
            DemoMenu::BoxesAndBorders => &mut self.boxes_and_borders,
            DemoMenu::Drawing => &mut self.drawing,
            DemoMenu::JunctionGallery => &mut self.junction_gallery,
            DemoMenu::Input => &mut self.input,
            DemoMenu::Text => &mut self.text,
            DemoMenu::Maps => &mut self.maps,
            DemoMenu::Animation => &mut self.animation,
            DemoMenu::TextLayout => &mut self.text_layout,
            DemoMenu::TextScreens => &mut self.text_screens,
            DemoMenu::Widgets => &mut self.widgets,
        };
        *slot = index;
    }
}

/// The last cursor position in logical window pixels. It is input, not game state, so it is not
/// saved. It comes from `CursorMoved` messages because the test input driver does not write
/// `Window::cursor_position`.
#[derive(Resource, Default, Debug)]
struct CursorPosition {
    position: Option<Vec2>,
    // Hover keys off this flag, not change detection: a `resource_changed` condition skipped
    // while a scene shows keeps a stale tick and would fire on return to the menu, overwriting
    // the remembered selection.
    moved_this_frame: bool,
    hovered_entry: Option<(DemoMenu, usize)>,
}

/// Spawns the menu and scene screens and moves between them.
pub struct MenuPlugin;

impl Plugin for MenuPlugin {
    fn build(&self, app: &mut App) {
        app.init_state::<DemoScreen>()
            .init_resource::<MenuSelections>()
            .init_resource::<CursorPosition>()
            .register_saved_state::<DemoScreen>()
            .register_saved_resource::<MenuSelections>()
            .register_saved_component::<MenuGrid>()
            .register_saved_component::<SceneHeader>();
        for menu in DemoMenu::ALL {
            app.add_systems(OnEnter(DemoScreen::Menu(menu)), spawn_menu);
        }
        for scene in DemoScene::ALL {
            app.add_systems(OnEnter(DemoScreen::Scene(scene)), spawn_scene_header);
        }
        app.add_systems(
            Update,
            (
                track_cursor_position,
                select_previous_entry
                    .run_if(in_menu.and_then(input_just_pressed(KeyCode::ArrowUp))),
                select_next_entry.run_if(in_menu.and_then(input_just_pressed(KeyCode::ArrowDown))),
                select_hovered_entry.run_if(in_menu.and_then(cursor_moved_this_frame)),
                open_selected_entry.run_if(
                    in_menu.and_then(
                        input_just_pressed(KeyCode::Enter)
                            .or_else(input_just_pressed(KeyCode::NumpadEnter)),
                    ),
                ),
                open_clicked_entry.run_if(in_menu.and_then(input_just_pressed(MouseButton::Left))),
                // After the openers, so its NextState wins when Escape lands in the same frame as
                // Enter or a click: going back is the safer outcome.
                // An open drop-down list takes the Escape press that closes it.
                go_back
                    .run_if(input_just_pressed(KeyCode::Escape).and_then(no_widget_wants_escape)),
                redraw_menu_rows.run_if(in_menu.and_then(resource_changed::<MenuSelections>)),
            )
                .chain(),
        );
    }
}

fn in_menu(state: Res<State<DemoScreen>>) -> bool {
    matches!(state.get(), DemoScreen::Menu(_))
}

fn current_menu(state: &State<DemoScreen>) -> Result<DemoMenu, DemoError> {
    match state.get() {
        DemoScreen::Menu(menu) => Ok(*menu),
        DemoScreen::Scene(_) => Err(DemoError::NotOnMenuScreen),
    }
}

fn current_node(menu: DemoMenu) -> Result<&'static MenuNode<DemoMenu, DemoScene>, DemoError> {
    DEMO_TREE.menu(menu).ok_or(DemoError::TreeIncomplete)
}

fn breadcrumb_text(target: DemoTarget) -> Result<String, DemoError> {
    let titles = DEMO_TREE
        .breadcrumb(target)
        .ok_or(DemoError::TreeIncomplete)?;
    Ok(titles.join(BREADCRUMB_SEPARATOR))
}

fn spawn_menu(
    mut commands: Commands,
    state: Res<State<DemoScreen>>,
    selections: Res<MenuSelections>,
) -> Result {
    let menu = current_menu(&state)?;
    let node = current_node(menu)?;
    let height = u32::try_from(node.entries.len())? + NON_ENTRY_ROWS;
    let mut canvas = GridCanvas::new(MENU_COLUMNS, height, Cell::default());
    let frame_paint = CellPaint::new(FRAME_COLOR, Color::BLACK);
    canvas.draw_box(
        CellRectangle::new(0, 0, MENU_COLUMNS, height),
        LineStyle::Heavy,
        frame_paint,
    );
    canvas.draw_horizontal_line(
        IVec2::new(0, TITLE_DIVIDER_ROW),
        MENU_COLUMNS,
        LineStyle::Double,
        frame_paint,
    );
    label(
        &mut canvas,
        IVec2::new(TEXT_COLUMN, TITLE_ROW),
        &breadcrumb_text(MenuTarget::Menu(menu))?,
    );
    for row in entry_rows(node, selections.get(menu))? {
        canvas.write_truncated_text(row.line, &row.text, row.paint);
    }
    let help = if DEMO_TREE.parent_of(MenuTarget::Menu(menu)).is_some() {
        HELP_TEXT_WITH_ESCAPE
    } else {
        HELP_TEXT
    };
    let help_row = i32::try_from(height)? - 2;
    label(&mut canvas, IVec2::new(TEXT_COLUMN, help_row), help);
    commands.spawn((
        Name::new("Demo menu"),
        TerminalGrid::from(canvas),
        MENU_FONT,
        Transform::from_translation(MENU_TOP_LEFT),
        MenuGrid,
        DemoScreenContent,
        Saved,
    ));
    Ok(())
}

fn spawn_scene_header(mut commands: Commands, state: Res<State<DemoScreen>>) -> Result {
    let DemoScreen::Scene(scene) = *state.get() else {
        return Err(DemoError::NotOnSceneScreen.into());
    };
    let target = MenuTarget::Scene(scene);
    let parent = DEMO_TREE
        .parent_of(target)
        .ok_or(DemoError::TreeIncomplete)?;
    let hint = format!("Escape: back to {}", current_node(parent)?.title);
    let hint_column = i32::try_from(HEADER_COLUMNS)? - i32::try_from(hint.chars().count())? - 1;
    if hint_column < 0 {
        return Err(DemoError::HeaderTooNarrow.into());
    }
    let mut canvas = GridCanvas::new(
        HEADER_COLUMNS,
        1,
        Cell::new(' ', HEADER_FOREGROUND, HEADER_BACKGROUND),
    );
    for (column, text) in [(1, breadcrumb_text(target)?), (hint_column, hint)] {
        let position = IVec2::new(column, 0);
        canvas.write_text(
            position,
            &text,
            CellPaint::new(HEADER_FOREGROUND, HEADER_BACKGROUND),
        );
    }
    commands.spawn((
        Name::new("Scene header"),
        SceneHeader,
        TerminalGrid::from(canvas),
        MENU_FONT,
        Transform::from_translation(HEADER_TOP_LEFT),
        DemoScreenContent,
        Saved,
    ));
    Ok(())
}

fn track_cursor_position(
    mut moves: MessageReader<CursorMoved>,
    mut cursor: ResMut<CursorPosition>,
) {
    let latest = moves.read().last().map(|moved| moved.position);
    cursor.moved_this_frame = latest.is_some();
    if latest.is_some() {
        cursor.position = latest;
    }
}

fn cursor_moved_this_frame(cursor: Res<CursorPosition>) -> bool {
    cursor.moved_this_frame
}

fn go_back(state: Res<State<DemoScreen>>, mut next_state: ResMut<NextState<DemoScreen>>) {
    let current = *state.get();
    let target = DemoScreen::from(DEMO_TREE.escape_target(current.into()));
    if target != current {
        next_state.set(target);
    }
}

fn move_selection(
    step: SelectionStep,
    state: &State<DemoScreen>,
    selections: &mut MenuSelections,
) -> Result {
    let menu = current_menu(state)?;
    let entry_count = current_node(menu)?.entries.len();
    let current = selections.get(menu);
    let next = step_selection(current, step, entry_count);
    if next != current {
        selections.set(menu, next);
    }
    Ok(())
}

fn select_previous_entry(
    state: Res<State<DemoScreen>>,
    mut selections: ResMut<MenuSelections>,
) -> Result {
    move_selection(SelectionStep::Up, &state, &mut selections)
}

fn select_next_entry(
    state: Res<State<DemoScreen>>,
    mut selections: ResMut<MenuSelections>,
) -> Result {
    move_selection(SelectionStep::Down, &state, &mut selections)
}

/// Finds the menu entry under a cursor position.
#[derive(SystemParam)]
struct EntryPointer<'w, 's> {
    pointer: GridPointer<'w, 's>,
    menu_grids: Query<'w, 's, Entity, With<MenuGrid>>,
}

impl EntryPointer<'_, '_> {
    /// The index of the entry of `menu` under `viewport_position`, or `None` when the cursor is
    /// over the frame, the title, or outside the grid. Also `None` in the first frames, before
    /// the camera, the menu grid, or its font is ready, so an early mouse event is ignored.
    fn entry_at(&self, menu: DemoMenu, viewport_position: Vec2) -> Result<Option<usize>> {
        let Ok(menu_grid) = self.menu_grids.single() else {
            return Ok(None);
        };
        let cell = self.pointer.cell_at(menu_grid, viewport_position);
        let entry_count = current_node(menu)?.entries.len();
        Ok(cell.and_then(|cell| entry_on_row(cell.y, entry_count)))
    }
}

fn select_hovered_entry(
    pointer: EntryPointer,
    mut cursor: ResMut<CursorPosition>,
    state: Res<State<DemoScreen>>,
    mut selections: ResMut<MenuSelections>,
) -> Result {
    // No cursor message has arrived yet, for example on the first frame.
    let Some(position) = cursor.position else {
        return Ok(());
    };
    let menu = current_menu(&state)?;
    let hovered = pointer.entry_at(menu, position)?.map(|index| (menu, index));
    // Only entering a different entry selects it, so a jittering mouse over one row does not undo
    // Up and Down presses.
    if hovered == cursor.hovered_entry {
        return Ok(());
    }
    cursor.hovered_entry = hovered;
    if let Some((_, index)) = hovered
        && index != selections.get(menu)
    {
        selections.set(menu, index);
    }
    Ok(())
}

fn open_entry(menu: DemoMenu, index: usize, next_state: &mut NextState<DemoScreen>) -> Result {
    let entry = current_node(menu)?
        .entries
        .get(index)
        .ok_or(DemoError::EntryMissing { index })?;
    next_state.set(entry.target.into());
    Ok(())
}

fn open_selected_entry(
    state: Res<State<DemoScreen>>,
    selections: Res<MenuSelections>,
    mut next_state: ResMut<NextState<DemoScreen>>,
) -> Result {
    let menu = current_menu(&state)?;
    open_entry(menu, selections.get(menu), &mut next_state)
}

fn open_clicked_entry(
    pointer: EntryPointer,
    cursor: Res<CursorPosition>,
    state: Res<State<DemoScreen>>,
    mut next_state: ResMut<NextState<DemoScreen>>,
) -> Result {
    // A click before any cursor message has no position to hit.
    let Some(position) = cursor.position else {
        return Ok(());
    };
    let menu = current_menu(&state)?;
    if let Some(index) = pointer.entry_at(menu, position)? {
        open_entry(menu, index, &mut next_state)?;
    }
    Ok(())
}

fn redraw_menu_rows(
    state: Res<State<DemoScreen>>,
    selections: Res<MenuSelections>,
    mut grids: Query<GridWriter, With<MenuGrid>>,
) -> Result {
    let menu = current_menu(&state)?;
    let mut grid = grids.single_mut()?;
    for row in entry_rows(current_node(menu)?, selections.get(menu))? {
        grid.write_truncated_text(row.line, &row.text, row.paint);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    static LAYERED_TREE: MenuTree<u8, char> = MenuTree {
        menus: &[
            MenuNode {
                id: 0,
                title: "Top",
                entries: &[
                    MenuEntry {
                        title: "Alpha",
                        target: MenuTarget::Scene('a'),
                    },
                    MenuEntry {
                        title: "Middle",
                        target: MenuTarget::Menu(1),
                    },
                ],
            },
            MenuNode {
                id: 1,
                title: "Middle",
                entries: &[MenuEntry {
                    title: "Inner",
                    target: MenuTarget::Menu(2),
                }],
            },
            MenuNode {
                id: 2,
                title: "Inner",
                entries: &[MenuEntry {
                    title: "Deep",
                    target: MenuTarget::Scene('d'),
                }],
            },
        ],
    };

    fn count_entries_targeting(target: DemoTarget) -> usize {
        DEMO_TREE
            .menus
            .iter()
            .flat_map(|node| node.entries)
            .filter(|entry| entry.target == target)
            .count()
    }

    #[test]
    fn every_demo_scene_is_listed_exactly_once() {
        for scene in DemoScene::ALL {
            assert_eq!(
                count_entries_targeting(MenuTarget::Scene(scene)),
                1,
                "{scene:?}"
            );
        }
    }

    #[test]
    fn every_demo_menu_except_the_top_is_listed_exactly_once() {
        for menu in DemoMenu::ALL {
            let expected = usize::from(menu != DemoMenu::Top);
            assert_eq!(
                count_entries_targeting(MenuTarget::Menu(menu)),
                expected,
                "{menu:?}"
            );
            assert!(DEMO_TREE.menu(menu).is_some(), "{menu:?} has no node");
        }
    }

    #[test]
    fn escape_walks_up_one_level_at_a_time() {
        let mut screen = MenuTarget::Scene('d');
        for expected in [
            MenuTarget::Menu(2),
            MenuTarget::Menu(1),
            MenuTarget::Menu(0),
        ] {
            screen = LAYERED_TREE.escape_target(screen);
            assert_eq!(screen, expected);
        }
        assert_eq!(LAYERED_TREE.escape_target(screen), MenuTarget::Menu(0));
    }

    #[test]
    fn breadcrumb_runs_from_the_top_menu_to_the_target() {
        assert_eq!(
            LAYERED_TREE.breadcrumb(MenuTarget::Scene('d')),
            Some(vec!["Top", "Middle", "Inner", "Deep"])
        );
        assert_eq!(
            LAYERED_TREE.breadcrumb(MenuTarget::Menu(0)),
            Some(vec!["Top"])
        );
        assert_eq!(LAYERED_TREE.breadcrumb(MenuTarget::Scene('z')), None);
    }

    #[test]
    fn selection_clamps_at_both_ends() {
        assert_eq!(step_selection(0, SelectionStep::Up, 3), 0);
        assert_eq!(step_selection(1, SelectionStep::Up, 3), 0);
        assert_eq!(step_selection(1, SelectionStep::Down, 3), 2);
        assert_eq!(step_selection(2, SelectionStep::Down, 3), 2);
        assert_eq!(step_selection(0, SelectionStep::Down, 0), 0);
    }

    #[test]
    fn entry_rows_have_the_same_width_and_mark_submenus() {
        let selected_scene = entry_row_text("Test card", false, true);
        let submenu_row = entry_row_text("Fonts", true, false);
        assert_eq!(selected_scene.chars().count(), ENTRY_WIDTH);
        assert_eq!(submenu_row.chars().count(), ENTRY_WIDTH);
        assert!(selected_scene.starts_with("> Test card"));
        assert!(submenu_row.starts_with("  Fonts"));
        assert!(submenu_row.ends_with(SUBMENU_SUFFIX));
    }

    #[test]
    fn only_rows_with_entries_map_to_entries() {
        assert_eq!(entry_on_row(FIRST_ENTRY_ROW - 1, 3), None);
        assert_eq!(entry_on_row(FIRST_ENTRY_ROW, 3), Some(0));
        assert_eq!(entry_on_row(FIRST_ENTRY_ROW + 2, 3), Some(2));
        assert_eq!(entry_on_row(FIRST_ENTRY_ROW + 3, 3), None);
    }
}
