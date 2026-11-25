mod performance_diagnostics;
#[cfg(feature = "inspector")]
mod world_inspector;

use bevy::prelude::*;
use performance_diagnostics::PerformanceDiagnosticsPlugin;

fn main() {
    let mut app = App::new();
    app.add_plugins((DefaultPlugins, PerformanceDiagnosticsPlugin))
        .add_systems(Startup, spawn_camera);

    #[cfg(feature = "inspector")]
    app.add_plugins(world_inspector::InGameWorldInspectorPlugin);

    app.run();
}

fn spawn_camera(mut commands: Commands) {
    commands.spawn(Camera2d);
}
