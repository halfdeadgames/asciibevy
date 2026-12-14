//! Widgets for Asciibevy terminal grids: popups, message logs, list views, and text carets.
//!
//! This crate builds on the `asciibevy` engine crate and adds the pieces of a text interface that
//! sit on top of its grids:
//!
//! - [`Popup`] is a box of text over a terminal, such as a tooltip or a result message.
//! - [`TextLog`] is a roguelike message log, newest message at the bottom.
//! - [`ListView`] holds the selection and scroll position of a list longer than its window.
//! - [`TextCaret`] holds the caret and scroll position of a one-line text field.
//! - [`Focus`], [`Focusable`], [`WidgetDisabled`], [`FocusGained`], [`FocusLost`],
//!   [`FocusSystems`], [`WidgetLook`], [`WidgetLookSystems`], [`PointerHeld`], [`WidgetTheme`], and
//!   [`ValueChanged`] are
//!   the pieces for widgets that take the keys: who has focus, Tab order, how a widget looks, the
//!   colors for each look, and the event a widget sends when the user changes its value.
//! - [`GridLabel`] is a text label. [`SkinQuery`], [`DefaultSkin`], [`LookPaints`], and
//!   [`LabelSkin`] are the skin pattern (an app-wide skin plus a per-widget override), and
//!   [`CustomDrawn`] hands a widget's drawing to you. [`labeled_row`] splits a row into label
//!   and control, and [`PartOf`] links the parts of a compound widget to it.
//! - [`GridSlider`] is a labeled slider with a handle, a step, and magnetic snap points, and
//!   [`GridButton`] is a framed button that sends [`ButtonPressed`]. [`SliderSkin`] and
//!   [`ButtonSkin`] restyle them.
//! - [`GridDropDown`] is a labeled control that opens a list of options. [`WantsEscape`] and
//!   [`no_widget_wants_escape`] keep one Escape press from closing a list and also leaving the
//!   screen.
//! - [`GridScrollbar`] is a vertical or horizontal scrollbar whose thumb glides, and
//!   [`ScrollbarSkin`] restyles it. [`WidgetMotion`] says how widgets glide (instant, eased, or a
//!   spring), and [`MotionFollower`] follows a target with it for widgets of your own.
//! - [`GridProgressBar`] is a display-only bar that fills to the nearest eighth of a cell, in four
//!   directions, and glides to new values. [`ProgressBarSkin`] restyles it.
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

mod button;
mod checkbox;
mod drop_down;
mod escape;
mod focus;
mod label;
mod label_part;
mod list_view;
mod looks;
mod motion;
mod parts;
mod popup;
mod progress_bar;
mod row_layout;
mod save_support;
mod scrollbar;
mod set_if_changed;
mod skin;
mod slider;
mod text_caret;
mod text_field;
mod text_log;

use bevy::prelude::*;

pub use button::{ButtonPressed, ButtonSkin, ButtonSystems, GridButton};
pub use checkbox::{CheckboxLookArea, CheckboxSkin, CheckboxSystems, GridCheckbox};
pub use drop_down::{DropDownSkin, DropDownSystems, GridDropDown, OpenDirection};
pub use escape::{WantsEscape, WantsEscapeAppExt, no_widget_wants_escape};
pub use focus::{Focus, FocusGained, FocusLost, FocusSystems, Focusable, WidgetDisabled};
pub use label::{GridLabel, LabelSkin};
pub use list_view::ListView;
pub use looks::{PointerHeld, ValueChanged, WidgetLook, WidgetLookSystems, WidgetTheme};
pub use motion::{MotionFollower, WidgetMotion};
pub use parts::{PartOf, Parts, PropagatedEventExt};
pub use popup::Popup;
pub use progress_bar::{GridProgressBar, ProgressBarSkin, ProgressBarSystems, ProgressDirection};
pub use row_layout::{LabeledRow, labeled_row};
pub use scrollbar::{
    GridScrollbar, ScrollOrientation, ScrollbarSkin, ScrollbarSystems, TrackClick,
};
pub use set_if_changed::SetIfChanged;
pub use skin::{
    CustomDrawAppExt, CustomDrawSystems, CustomDrawn, DefaultSkin, DefaultSkinAppExt, LookPaints,
    NeedsRedraw, SkinMissing, SkinQuery,
};
pub use slider::{GridSlider, SliderSkin, SliderSystems};
pub use text_caret::TextCaret;
pub use text_field::{GridTextField, TextFieldSkin, TextFieldSystems};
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
        focus::add_focus_support(app);
        looks::add_looks_support(app);
        parts::add_parts_support(app);
        skin::add_custom_draw_support(app);
        label::add_label_support(app);
        slider::add_slider_support(app);
        scrollbar::add_scrollbar_support(app);
        progress_bar::add_progress_bar_support(app);
        button::add_button_support(app);
        checkbox::add_checkbox_support(app);
        text_field::add_text_field_support(app);
        list_view::add_list_view_support(app);
        escape::add_escape_support(app);
        drop_down::add_drop_down_support(app);
        text_log::add_text_log_support(app);
        popup::add_popup_support(app);
    }
}

/// The names of this crate and the whole `asciibevy` prelude, for one line in a caller's imports:
/// `use asciibevy_ui::prelude::*;`.
pub mod prelude {
    pub use asciibevy::prelude::*;

    pub use crate::{
        AsciibevyUiPlugin, ButtonPressed, ButtonSkin, ButtonSystems, CheckboxLookArea,
        CheckboxSkin, CheckboxSystems, CustomDrawAppExt, CustomDrawSystems, CustomDrawn,
        DefaultSkin, DefaultSkinAppExt, DropDownSkin, DropDownSystems, Focus, FocusGained,
        FocusLost, FocusSystems, Focusable, GridButton, GridCheckbox, GridDropDown, GridLabel,
        GridProgressBar, GridScrollbar, GridSlider, GridTextField, LabelSkin, LabeledRow, ListView,
        LookPaints, MotionFollower, NeedsRedraw, OpenDirection, PartOf, Parts, PointerHeld, Popup,
        ProgressBarSkin, ProgressBarSystems, ProgressDirection, PropagatedEventExt,
        ScrollOrientation, ScrollbarSkin, ScrollbarSystems, SetIfChanged, SkinMissing, SkinQuery,
        SliderSkin, SliderSystems, TextCaret, TextFieldSkin, TextFieldSystems, TextLog, TrackClick,
        ValueChanged, WantsEscape, WantsEscapeAppExt, WidgetDisabled, WidgetLook,
        WidgetLookSystems, WidgetMotion, WidgetTheme, labeled_row, no_widget_wants_escape,
    };
}
