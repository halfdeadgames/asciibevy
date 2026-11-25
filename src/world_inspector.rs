use bevy::input::common_conditions::input_toggle_active;
use bevy::prelude::*;
use bevy_inspector_egui::bevy_egui::EguiPlugin;
use bevy_inspector_egui::quick::WorldInspectorPlugin;

const INSPECTOR_TOGGLE_KEY: KeyCode = KeyCode::F12;

/// Shows an in-game panel for viewing and editing entities, components,
/// resources, and assets. Starts open; press F12 to hide or show it.
///
/// Built only with `--features inspector`.
pub struct InGameWorldInspectorPlugin;

impl Plugin for InGameWorldInspectorPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(EguiPlugin::default()).add_plugins(
            WorldInspectorPlugin::default().run_if(input_toggle_active(true, INSPECTOR_TOGGLE_KEY)),
        );
    }
}
