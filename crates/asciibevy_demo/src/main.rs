mod demo;
#[cfg(feature = "dev_tools")]
mod dev_tools;
#[cfg(feature = "input_driver")]
mod drive_checks;
mod performance_diagnostics;
mod seeded_random;
#[cfg(feature = "inspector")]
mod world_inspector;

use asciibevy::save_state::SaveStatePlugin;
use asciibevy_ui::{AsciibevyUiPlugin, prelude::*};
use bevy::prelude::*;
use demo::DemoPlugin;
use performance_diagnostics::PerformanceDiagnosticsPlugin;
use seeded_random::SeededRandomPlugin;

fn main() -> AppExit {
    let mut app = App::new();
    app.add_plugins((
        DefaultPlugins,
        PerformanceDiagnosticsPlugin,
        SaveStatePlugin,
        SeededRandomPlugin,
        TerminalPlugin,
        AsciibevyUiPlugin,
        DemoPlugin,
    ))
    .add_systems(Startup, spawn_camera);

    #[cfg(feature = "dev_tools")]
    app.add_plugins(asciibevy::save_state::QuickSaveKeysPlugin::default());

    #[cfg(feature = "input_driver")]
    {
        use bevy_input_driver::DriverAppExt as _;

        app.add_save_hooks(
            asciibevy::save_state::save_state_system,
            asciibevy::save_state::load_state_system,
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
    commands.spawn((
        Name::new("Main camera"),
        Camera2d,
        IsDefaultUiCamera,
        ParallaxCamera,
    ));
}
