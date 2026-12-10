//! The one place that knows whether savestate support is compiled in.
//!
//! Every plugin registers its types through [`SaveStateAppExt`]. With the `save_state` feature this
//! is `bevy_save_state`'s own trait; without it, the same method names do nothing, so the plugins
//! need no feature gates of their own.

#[cfg(feature = "save_state")]
pub(crate) use bevy_save_state::SaveStateAppExt;

#[cfg(not(feature = "save_state"))]
use bevy::prelude::App;
use bevy::prelude::Bundle;

/// The `RebuiltChild` marker for a drawing child that a rebuild observer spawns; nothing without
/// the `save_state` feature, so a spawn tuple needs no feature gate.
#[cfg(feature = "save_state")]
pub(crate) fn rebuilt_child() -> impl Bundle {
    bevy_save_state::RebuiltChild
}

/// Nothing: without the `save_state` feature no load rebuilds drawing children.
#[cfg(not(feature = "save_state"))]
pub(crate) fn rebuilt_child() -> impl Bundle {}

/// Stand-in for `bevy_save_state::SaveStateAppExt` when the `save_state` feature is off: the
/// registrations are accepted and ignored.
#[cfg(not(feature = "save_state"))]
pub(crate) trait SaveStateAppExt {
    /// Would save component `ComponentType`; does nothing without the feature.
    fn register_saved_component<ComponentType>(&mut self) -> &mut Self;

    /// Would save resource `ResourceType`; does nothing without the feature.
    fn register_saved_resource<ResourceType>(&mut self) -> &mut Self;

    /// Would mark component `ComponentType` as rebuilt after a load; does nothing without the
    /// feature.
    fn register_rebuilt_component<ComponentType>(&mut self) -> &mut Self;
}

#[cfg(not(feature = "save_state"))]
impl SaveStateAppExt for App {
    fn register_saved_component<ComponentType>(&mut self) -> &mut Self {
        self
    }

    fn register_saved_resource<ResourceType>(&mut self) -> &mut Self {
        self
    }

    fn register_rebuilt_component<ComponentType>(&mut self) -> &mut Self {
        self
    }
}
