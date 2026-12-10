//! Widgets for Asciibevy terminal grids: popups, message logs, list views, and text carets.
//!
//! This crate builds on the `asciibevy` engine crate and adds the pieces of a text interface that
//! sit on top of its grids:
//!
//! - [`Popup`] is a box of text over a terminal, such as a tooltip or a result message.
//! - [`TextLog`] is a roguelike message log, newest message at the bottom.
//! - [`ListView`] holds the selection and scroll position of a list longer than its window.
//! - [`TextCaret`] holds the caret and scroll position of a one-line text field.
//!
//! One import gives you these names and the whole `asciibevy` prelude, and `AsciibevyUiPlugin`
//! goes next to `TerminalPlugin`:
//!
//! ```ignore
//! use asciibevy_ui::prelude::*;
//! use bevy::prelude::*;
//!
//! fn main() -> AppExit {
//!     App::new()
//!         .add_plugins((DefaultPlugins, TerminalPlugin, AsciibevyUiPlugin))
//!         .add_systems(Startup, spawn_terminal)
//!         .run()
//! }
//!
//! fn spawn_terminal(mut commands: Commands) {
//!     commands.spawn(Camera2d);
//!     let terminal = commands
//!         .spawn(Terminal::new(UVec2::new(40, 12), GridFont::SAIKSISTT_16X16))
//!         .id();
//!     commands.spawn((Popup::new("Welcome, [yellow]traveler[/]."), ChildOf(terminal)));
//! }
//! ```
//!
//! The names are also available flat at the crate root, such as `asciibevy_ui::Popup`.

mod list_view;
mod popup;
mod save_support;
mod text_caret;
mod text_log;

use bevy::prelude::*;

pub use list_view::ListView;
pub use popup::Popup;
pub use text_caret::TextCaret;
pub use text_log::TextLog;

/// Registers what the widgets of this crate need: savestate data, and the systems that place,
/// draw, and expire popups and fill message logs. Add it next to `TerminalPlugin`.
///
/// ```ignore
/// app.add_plugins((DefaultPlugins, TerminalPlugin, AsciibevyUiPlugin));
/// ```
pub struct AsciibevyUiPlugin;

impl Plugin for AsciibevyUiPlugin {
    fn build(&self, app: &mut App) {
        list_view::add_list_view_support(app);
        text_log::add_text_log_support(app);
        popup::add_popup_support(app);
    }
}

/// The names of this crate and the whole `asciibevy` prelude, for one line in a caller's imports:
/// `use asciibevy_ui::prelude::*;`.
pub mod prelude {
    pub use asciibevy::prelude::*;

    pub use crate::{AsciibevyUiPlugin, ListView, Popup, TextCaret, TextLog};
}
