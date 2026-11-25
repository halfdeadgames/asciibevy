mod performance_diagnostics;

use bevy::prelude::*;
use performance_diagnostics::PerformanceDiagnosticsPlugin;

fn main() {
    App::new()
        .add_plugins((DefaultPlugins, PerformanceDiagnosticsPlugin))
        .add_systems(Startup, spawn_camera)
        .run();
}

fn spawn_camera(mut commands: Commands) {
    commands.spawn(Camera2d);
}
