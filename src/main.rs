#[cfg(feature = "dev_tools")]
mod dev_tools;
mod performance_diagnostics;
mod seeded_random;
#[cfg(feature = "inspector")]
mod world_inspector;

use bevy::prelude::*;
use performance_diagnostics::PerformanceDiagnosticsPlugin;
use seeded_random::SeededRandomPlugin;

fn main() {
    let mut app = App::new();
    app.add_plugins((
        DefaultPlugins,
        PerformanceDiagnosticsPlugin,
        SeededRandomPlugin,
    ))
    .add_systems(Startup, spawn_camera);

    #[cfg(feature = "inspector")]
    app.add_plugins(world_inspector::InGameWorldInspectorPlugin);

    #[cfg(feature = "dev_tools")]
    app.add_plugins(dev_tools::DevToolsPlugin);

    #[cfg(feature = "input_driver")]
    app.add_plugins(bevy_input_driver::InputDriverPlugin::default());

    app.run();
}

fn spawn_camera(mut commands: Commands) {
    commands.spawn(Camera2d);
}
