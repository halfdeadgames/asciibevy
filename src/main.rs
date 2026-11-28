mod demo;
#[cfg(feature = "dev_tools")]
mod dev_tools;
#[cfg(feature = "input_driver")]
mod drive_checks;
mod performance_diagnostics;
mod seeded_random;
mod terminal;
#[cfg(feature = "inspector")]
mod world_inspector;

use bevy::prelude::*;
use demo::DemoPlugin;
use performance_diagnostics::PerformanceDiagnosticsPlugin;
use seeded_random::SeededRandomPlugin;
use terminal::TerminalPlugin;

fn main() -> AppExit {
    let mut app = App::new();
    app.add_plugins((
        DefaultPlugins,
        PerformanceDiagnosticsPlugin,
        bevy_save_state::SaveStatePlugin,
        SeededRandomPlugin,
        TerminalPlugin,
        DemoPlugin,
    ))
    .add_systems(Startup, spawn_camera);

    #[cfg(feature = "dev_tools")]
    app.add_plugins(bevy_save_state::QuickSaveKeysPlugin::default());

    #[cfg(feature = "input_driver")]
    {
        use bevy_input_driver::InputDriverAppExt as _;

        app.set_driver_state_handlers(
            bevy_save_state::save_state_system,
            bevy_save_state::load_state_system,
        )
        .add_plugins(drive_checks::DriveChecksPlugin);
    }

    #[cfg(feature = "inspector")]
    app.add_plugins(world_inspector::InGameWorldInspectorPlugin);

    #[cfg(feature = "dev_tools")]
    app.add_plugins(dev_tools::DevToolsPlugin);

    #[cfg(feature = "input_driver")]
    app.add_plugins(bevy_input_driver::InputDriverPlugin::default());

    app.run()
}

fn spawn_camera(mut commands: Commands) {
    commands.spawn((Name::new("Main camera"), Camera2d, IsDefaultUiCamera));
}
