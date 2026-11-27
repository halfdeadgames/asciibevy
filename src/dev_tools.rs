use bevy::dev_tools::fps_overlay::{FPS_OVERLAY_ZINDEX, FpsOverlayConfig, FpsOverlayPlugin};
use bevy::input::common_conditions::input_just_pressed;
use bevy::prelude::*;
use bevy::render::settings::{WgpuSettingsPriority, settings_priority_from_env};

const FPS_OVERLAY_TOGGLE_KEY: KeyCode = KeyCode::F10;
const UI_DEBUG_OUTLINES_TOGGLE_KEY: KeyCode = KeyCode::F9;
const FPS_OVERLAY_SCREEN_MARGIN: Val = Val::Px(8.0);

/// Adds an on-screen FPS counter with a frame-time graph in the top right
/// corner (hidden at start; F10 shows or hides it) and outlines around every UI node (F9, off
/// at start). Asset hot reload comes from the `file_watcher` feature, not
/// this plugin. With `WGPU_SETTINGS_PRIO=webgl2` set, the FPS overlay is
/// left out, since its graph cannot run under WebGL2 limits.
///
/// Built only with `--features dev_tools`.
pub struct DevToolsPlugin;

impl Plugin for DevToolsPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            Update,
            toggle_ui_debug_outlines.run_if(input_just_pressed(UI_DEBUG_OUTLINES_TOGGLE_KEY)),
        );
        if webgl2_limits_requested() {
            info!(
                "FPS overlay left out: its frame-time graph needs storage buffers, which WebGL2 lacks"
            );
            return;
        }
        app.add_plugins(FpsOverlayPlugin {
            config: hidden_fps_overlay_configuration(),
        })
        .add_systems(
            Update,
            (
                move_fps_overlay_to_top_right,
                toggle_fps_overlay.run_if(input_just_pressed(FPS_OVERLAY_TOGGLE_KEY)),
            ),
        );
    }
}

// `WGPU_SETTINGS_PRIO=webgl2` makes Bevy request WebGL2-level GPU limits, for testing
// phone and browser limits on a desktop. Bevy's frame-time graph always creates its
// storage-buffer material on desktop, even when hidden, so the overlay must not be added.
fn webgl2_limits_requested() -> bool {
    matches!(
        settings_priority_from_env(),
        Some(WgpuSettingsPriority::WebGL2)
    )
}

// Bevy always spawns the overlay in the top left, where the world inspector
// panel also opens. Its root node has no marker component, so it is found by
// the z-index that Bevy reserves for it.
fn move_fps_overlay_to_top_right(
    mut new_top_layer_nodes: Query<(&mut Node, &GlobalZIndex), Added<GlobalZIndex>>,
) {
    for (mut node, global_z_index) in &mut new_top_layer_nodes {
        if global_z_index.0 == FPS_OVERLAY_ZINDEX {
            node.right = FPS_OVERLAY_SCREEN_MARGIN;
            node.top = FPS_OVERLAY_SCREEN_MARGIN;
            node.align_items = AlignItems::FlexEnd;
        }
    }
}

// Hidden at start so screenshots stay free of the changing FPS number; F10 shows it when
// checking performance. Bevy's `enabled` hides only the text, so the graph is switched with it.
fn hidden_fps_overlay_configuration() -> FpsOverlayConfig {
    let mut configuration = FpsOverlayConfig {
        enabled: false,
        ..default()
    };
    configuration.frame_time_graph_config.enabled = false;
    configuration
}

fn toggle_fps_overlay(mut fps_overlay_configuration: ResMut<FpsOverlayConfig>) {
    let shown = !fps_overlay_configuration.enabled;
    fps_overlay_configuration.enabled = shown;
    fps_overlay_configuration.frame_time_graph_config.enabled = shown;
}

fn toggle_ui_debug_outlines(mut ui_debug_options: ResMut<GlobalUiDebugOptions>) {
    ui_debug_options.toggle();
}
