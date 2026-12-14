//! Who owns the Escape key: a marker for widgets that need it, and a run condition for the systems
//! that use it for something else, such as going back one screen.

use bevy::{ecs::reflect::ReflectComponent, prelude::*};

use crate::save_support::SaveStateAppExt;

/// Put on a widget while it needs the Escape key, such as an open drop-down list that Escape
/// closes. A system of yours that also reacts to Escape (go back, open the pause menu) runs only
/// while no widget wants it, so one press closes the list and does not also leave the screen.
///
/// Gate your own Escape system with [`no_widget_wants_escape`]:
///
/// ```ignore
/// use asciibevy_ui::prelude::*;
/// use bevy::{input::common_conditions::input_just_pressed, prelude::*};
///
/// app.add_systems(
///     Update,
///     go_back.run_if(input_just_pressed(KeyCode::Escape).and_then(no_widget_wants_escape)),
/// );
/// ```
///
/// This works whatever the order of your system and the widget's, in the frame of the press.
/// The library's widgets remove their marker one frame after they stopped needing the key (in
/// `PreUpdate`), so the press that closes a list is still seen as "wanted" by every system of that
/// frame.
///
/// The gate is global: while any widget carries the marker, every system gated this way is held
/// back, not only the ones for the same screen. Gate only systems that react to Escape, and use an
/// `input_just_pressed(KeyCode::Escape)` run condition, so the held-back systems miss only the
/// one press and a held key does not run them later.
///
/// # A custom widget (caller task U5)
///
/// Do not insert and remove the marker by hand: [`WantsEscapeAppExt::sync_wants_escape`] keeps it
/// on every entity of your widget type while a function you give says it is open, and removes it in
/// `PreUpdate` of the frame after the widget closed. Insert the marker yourself in the system that
/// opens the widget too, when systems that run later in that same frame must already see it.
///
/// ```ignore
/// use asciibevy_ui::prelude::*;
/// use bevy::{input::common_conditions::input_just_pressed, prelude::*};
///
/// #[derive(Component)]
/// struct PopupMenu { open: bool }
///
/// impl PopupMenu {
///     fn is_open(&self) -> bool { self.open }
/// }
///
/// app.sync_wants_escape::<PopupMenu>(PopupMenu::is_open)
///     .add_systems(Update, close_popup_menus.run_if(input_just_pressed(KeyCode::Escape)));
/// ```
///
/// Your widget handles Escape only while it is open, so a press with the marker absent never
/// reaches it. The marker is saved with savestates.
#[derive(Component, Reflect, Default, Clone, Copy, Debug, PartialEq, Eq)]
#[reflect(Component, Default)]
pub struct WantsEscape;

/// A run condition that is true while no entity carries [`WantsEscape`]. Add it to a system that
/// reacts to the Escape key, next to the key condition (see [`WantsEscape`] for the example).
#[must_use]
pub fn no_widget_wants_escape(wanting: Query<(), With<WantsEscape>>) -> bool {
    wanting.is_empty()
}

/// Keeps [`WantsEscape`] on the widgets of one type while they are open. See [`WantsEscape`] for
/// the whole pattern.
///
/// ```ignore
/// app.sync_wants_escape::<PopupMenu>(PopupMenu::is_open);
/// ```
pub trait WantsEscapeAppExt {
    /// Adds a `PreUpdate` system that puts [`WantsEscape`] on every entity with a `W` component for
    /// which `is_open` is true, and takes it off a frame after `is_open` turned false. The
    /// delayed removal is what keeps the press that closed the widget from also reaching a gated
    /// system, whatever the system order. Taking the `W` component off an entity (without
    /// despawning it) takes the marker off at once.
    fn sync_wants_escape<W: Component>(&mut self, is_open: fn(&W) -> bool) -> &mut Self;
}

impl WantsEscapeAppExt for App {
    fn sync_wants_escape<W: Component>(&mut self, is_open: fn(&W) -> bool) -> &mut Self {
        // A widget component taken off (not despawned) leaves nothing to ever clear the claim.
        self.add_observer(|removed: On<Remove<W>>, mut commands: Commands| {
            commands.entity(removed.entity).try_remove::<WantsEscape>();
        });
        self.add_systems(
            PreUpdate,
            move |widgets: Query<(Entity, &W, Has<WantsEscape>)>, mut commands: Commands| {
                for (entity, widget, wanting) in &widgets {
                    let open = is_open(widget);
                    if open && !wanting {
                        commands.entity(entity).try_insert(WantsEscape);
                    } else if !open && wanting {
                        commands.entity(entity).try_remove::<WantsEscape>();
                    }
                }
            },
        )
    }
}

pub(super) fn add_escape_support(app: &mut App) {
    app.register_type::<WantsEscape>()
        .register_saved_component::<WantsEscape>();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_condition_follows_the_marker() {
        let mut world = World::new();
        let wanting = world.run_system_cached(no_widget_wants_escape);
        assert!(wanting.is_ok_and(|free| free));
        let widget = world.spawn(WantsEscape).id();
        let wanting = world.run_system_cached(no_widget_wants_escape);
        assert!(wanting.is_ok_and(|free| !free));
        world.entity_mut(widget).remove::<WantsEscape>();
        let wanting = world.run_system_cached(no_widget_wants_escape);
        assert!(wanting.is_ok_and(|free| free));
    }
}
