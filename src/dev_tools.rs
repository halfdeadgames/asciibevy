use bevy::dev_tools::fps_overlay::{FPS_OVERLAY_ZINDEX, FpsOverlayConfig, FpsOverlayPlugin};
use bevy::input::common_conditions::input_just_pressed;
use bevy::prelude::*;

const FPS_OVERLAY_TOGGLE_KEY: KeyCode = KeyCode::F10;
const UI_DEBUG_OUTLINES_TOGGLE_KEY: KeyCode = KeyCode::F9;
const FPS_OVERLAY_SCREEN_MARGIN: Val = Val::Px(8.0);

/// Shows an on-screen FPS counter with a frame-time graph in the top right
/// corner (F10 hides or shows it) and outlines around every UI node (F9, off
/// at start). Asset hot reload comes from the `file_watcher` feature, not
/// this plugin.
///
/// Built only with `--features dev_tools`.
pub struct DevToolsPlugin;

impl Plugin for DevToolsPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(FpsOverlayPlugin::default()).add_systems(
            Update,
            (
                move_fps_overlay_to_top_right,
                toggle_fps_overlay.run_if(input_just_pressed(FPS_OVERLAY_TOGGLE_KEY)),
                toggle_ui_debug_outlines.run_if(input_just_pressed(UI_DEBUG_OUTLINES_TOGGLE_KEY)),
            ),
        );
    }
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

fn toggle_fps_overlay(mut fps_overlay_configuration: ResMut<FpsOverlayConfig>) {
    fps_overlay_configuration.enabled = !fps_overlay_configuration.enabled;
}

fn toggle_ui_debug_outlines(mut ui_debug_options: ResMut<GlobalUiDebugOptions>) {
    ui_debug_options.toggle();
}
