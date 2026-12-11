//! How a widget looks, as one value that widgets read when they draw.

use bevy::{ecs::reflect::ReflectComponent, prelude::*};

/// The five looks of a widget. The library computes it for every [`Focusable`](crate::Focusable)
/// from the pointer, the focus, and [`WidgetDisabled`](crate::WidgetDisabled), and your widget
/// only reads it when it draws.
///
/// When several things are true at once, the first of these wins: [`Disabled`](Self::Disabled),
/// then [`Pressed`](Self::Pressed), then [`Hovered`](Self::Hovered), then
/// [`Focused`](Self::Focused), then [`Normal`](Self::Normal).
///
/// ```ignore
/// fn draw_my_widget(mut widgets: Query<(&WidgetLook, GridWriter), Changed<WidgetLook>>) {
///     for (look, mut grid) in &mut widgets {
///         let background = match look {
///             WidgetLook::Disabled => Color::srgb(0.08, 0.08, 0.1),
///             WidgetLook::Pressed => Color::srgb(0.8, 0.8, 0.9),
///             _ => Color::srgb(0.1, 0.1, 0.16),
///         };
///         // Fill the grid with `background` and write the widget's text.
///     }
/// }
/// ```
// Until the system that computes looks exists, every widget stays `Normal`.
#[derive(Component, Reflect, Default, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[reflect(Component, Default)]
pub enum WidgetLook {
    /// Nothing special is going on.
    #[default]
    Normal,
    /// The pointer is over the widget.
    Hovered,
    /// A pointer button is down on the widget.
    Pressed,
    /// The widget has the keys.
    Focused,
    /// The widget carries [`WidgetDisabled`](crate::WidgetDisabled).
    Disabled,
}
