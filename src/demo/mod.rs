//! The demo: a menu of categories and scenes, with one screen on display at a time.
//!
//! The menu tree and navigation live in [`menu`]; each scene is a module under [`scenes`]. A screen
//! spawns its entities in `OnEnter` and every entity it spawns carries [`DemoScreenContent`], so
//! `OnExit` can remove them all. A savestate load restores the entities and the screen state
//! directly, without running either schedule.

mod menu;
mod scenes;

use std::fmt;

use bevy::{ecs::reflect::ReflectComponent, prelude::*};
use bevy_save_state::{SaveStateAppExt, Saved};
use menu::{DemoScene, DemoScreen, MenuPlugin};

use crate::terminal::{Cell, GridCanvas, GridFont, TerminalGrid};

/// Top-left corner of a scene's own grids: just below the scene header.
pub const SCENE_TOP_LEFT: Vec3 = Vec3::new(-632.0, 336.0, 0.0);
/// Line color shared by the box and line scenes.
pub const BOX_FOREGROUND: Color = Color::srgb(0.6, 0.9, 1.0);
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
    /// The font a screen needs is not in `GlyphFonts`.
    FontNotLoaded(GridFont),
    /// A write landed outside its grid.
    CellOutsideGrid {
        /// Column of the write.
        x: u32,
        /// Row of the write.
        y: u32,
    },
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
            Self::FontNotLoaded(font) => write!(formatter, "font {} is not loaded", font.name()),
            Self::CellOutsideGrid { x, y } => {
                write!(formatter, "cell {x},{y} is outside the grid")
            }
            Self::NotOnMenuScreen => write!(formatter, "a menu system ran outside a menu"),
            Self::NotOnSceneScreen => write!(formatter, "a scene system ran outside a scene"),
            Self::TreeIncomplete => write!(formatter, "the demo tree is missing a screen"),
            Self::EntryMissing { index } => write!(formatter, "the menu has no entry {index}"),
            Self::HeaderTooNarrow => write!(formatter, "the escape hint does not fit the header"),
        }
    }
}

impl std::error::Error for DemoError {}

fn despawn_screen_content(mut commands: Commands, content: Query<Entity, With<DemoScreenContent>>) {
    for entity in &content {
        commands.entity(entity).despawn();
    }
}

/// Spawns a grid owned by the current screen, with its top-left corner at `top_left`.
pub fn spawn_grid<'a>(
    commands: &'a mut Commands,
    name: &'static str,
    canvas: GridCanvas,
    font: GridFont,
    top_left: Vec3,
) -> EntityCommands<'a> {
    commands.spawn((
        Name::new(name),
        TerminalGrid::from(canvas),
        font,
        Transform::from_translation(top_left),
        Visibility::default(),
        DemoScreenContent,
        Saved,
    ))
}

/// Writes `cell` at `x`, `y`, or reports that the cell is outside the grid.
pub fn put_cell(grid: &mut GridCanvas, x: u32, y: u32, cell: Cell) -> Result<(), DemoError> {
    if grid.set(x, y, cell) {
        Ok(())
    } else {
        Err(DemoError::CellOutsideGrid { x, y })
    }
}

/// Writes white text on black at `x`, `y`.
pub fn label(grid: &mut GridCanvas, x: u32, y: u32, text: &str) {
    grid.write_text(x, y, text, Color::WHITE, Color::BLACK);
}
