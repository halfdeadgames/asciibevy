//! The one place that knows whether savestate support is compiled in.
//!
//! Every widget registers its types through [`SaveStateAppExt`]. With the `save_state` feature this
//! is `bevy_save_state`'s own trait (through the engine's re-export); without it, the same method
//! names do nothing, so the widgets need no feature gates of their own.

#[cfg(feature = "save_state")]
pub(crate) use asciibevy::save_state::SaveStateAppExt;

#[cfg(not(feature = "save_state"))]
use bevy::prelude::App;

/// The `RebuiltChild` marker for a drawing child that a widget system spawns, so a savestate load
/// drops it and the system builds it again. Nothing without the `save_state` feature.
#[cfg(feature = "save_state")]
pub(crate) fn rebuilt_child() -> impl bevy::ecs::bundle::Bundle {
    asciibevy::save_state::RebuiltChild
}

/// Nothing without the `save_state` feature.
#[cfg(not(feature = "save_state"))]
pub(crate) fn rebuilt_child() -> impl bevy::ecs::bundle::Bundle {}

/// Stand-in for `bevy_save_state::SaveStateAppExt` when the `save_state` feature is off: the
/// registrations are accepted and ignored.
#[cfg(not(feature = "save_state"))]
pub(crate) trait SaveStateAppExt {
    /// Would save component `ComponentType`; does nothing without the feature.
    fn register_saved_component<ComponentType>(&mut self) -> &mut Self;

    /// Would mark component `ComponentType` as rebuilt after a load; does nothing without the
    /// feature.
    fn register_rebuilt_component<ComponentType>(&mut self) -> &mut Self;

    /// Would save resource `ResourceType`; does nothing without the feature.
    fn register_saved_resource<ResourceType>(&mut self) -> &mut Self;
}

#[cfg(not(feature = "save_state"))]
impl SaveStateAppExt for App {
    fn register_saved_component<ComponentType>(&mut self) -> &mut Self {
        self
    }

    fn register_rebuilt_component<ComponentType>(&mut self) -> &mut Self {
        self
    }

    fn register_saved_resource<ResourceType>(&mut self) -> &mut Self {
        self
    }
}
