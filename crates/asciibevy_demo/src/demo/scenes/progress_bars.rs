//! Progress bars as a caller would use them: bars in all four fill directions at a fixed value, a
//! loading bar driven by a timer, a roguelike health bar, a level meter like the one in a voice
//! tuner, and two bars that glide to a new value with different motions (an eased move and a
//! spring) when Space sends them to the other end.
//!
//! Mocks caller task U2 (a tool writer's screen of status widgets: the Bevy Mumble voice tuner's
//! level meters and a loading bar, set from a system every frame) and the roguelike writer's
//! health bar in a stats panel (an example caller, no numbered task).
//!
//! Where this differs from the dream code, and why:
//! - The timer is a saved tick counter in a demo resource, advanced in `FixedUpdate`, instead of
//!   a real loader or microphone, so a savestate and a replayed seed show the same bars.
//! - The four direction bars hold a fixed value with an instant motion, so a drive script can
//!   read their cells without waiting for a glide.
//! - `FitToWindow` scales and centers the terminal, because the demo app owns the camera.

use asciibevy::save_state::SaveStateAppExt;
use asciibevy_ui::prelude::*;
use bevy::prelude::*;

use crate::demo::{DemoScene, DemoScreen, DemoScreenContent};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::ProgressBars);
const NAME: &str = "Progress bars";
const TEXT_FONT: GridFont = GridFont::SAIKSISTT_8X16;
const TERMINAL_CELLS: UVec2 = UVec2::new(80, 24);
const INSTRUCTIONS: CellRectangle = CellRectangle::new(2, 2, 76, 1);
const INSTRUCTIONS_TEXT: &str = "Space: send the two glide bars to the other end   Escape: back";
const LABEL_LEFT: i32 = 2;
const LABEL_WIDTH: u32 = 15;
const BAR_LEFT: i32 = 18;
const BAR_WIDTH: u32 = 20;
const TALL_BAR_HEIGHT: u32 = 10;
const LEFT_TO_RIGHT_ROW: i32 = 4;
const RIGHT_TO_LEFT_ROW: i32 = 6;
const LOADING_ROW: i32 = 8;
const HEALTH_ROW: i32 = 10;
const EASED_ROW: i32 = 12;
const SPRING_ROW: i32 = 14;
const STATUS: CellRectangle = CellRectangle::new(2, 18, 76, 1);
/// 0.525 of 20 cells is 84 eighths: ten whole blocks and a half block, so every direction ends
/// in a glyph of the basic plane that a drive script can read.
const STILL_WIDE_PROGRESS: f32 = 0.525;
/// 0.55 of 10 cells is 44 eighths: five whole blocks and a half block.
const STILL_TALL_PROGRESS: f32 = 0.55;
const UP_BAR: CellRectangle = CellRectangle::new(46, 4, 3, TALL_BAR_HEIGHT);
const DOWN_BAR: CellRectangle = CellRectangle::new(52, 4, 3, TALL_BAR_HEIGHT);
const METER_BAR: CellRectangle = CellRectangle::new(60, 4, 2, TALL_BAR_HEIGHT);
/// Ticks of `FixedUpdate` the loading bar takes to fill.
const LOADING_TICKS: u32 = 320;
/// Ticks the loading bar rests when full before it starts again.
const LOADING_REST_TICKS: u32 = 64;
const GLIDE_LOW: f32 = 0.1;
const GLIDE_HIGH: f32 = 0.9;

/// The demo's clock and switch, saved with the scene: the tick count that drives the timer bars
/// and which end the glide bars were sent to.
#[derive(Resource, Reflect, Default, Debug)]
#[reflect(Resource, Default)]
struct ProgressDemoState {
    ticks: u32,
    glide_high: bool,
}

/// Marks the loading bar, which follows the tick count.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct LoadingBar;

/// Marks the level meter, which follows a wave of the tick count.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct LevelMeter;

/// Marks the two bars that glide when Space is pressed.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct GlideBar;

/// Marks the status line.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct StatusLine;

/// Registers the progress bars scene.
pub fn register(app: &mut App) {
    app.init_resource::<ProgressDemoState>()
        .register_saved_resource::<ProgressDemoState>()
        .register_saved_component::<LoadingBar>()
        .register_saved_component::<LevelMeter>()
        .register_saved_component::<GlideBar>()
        .register_saved_component::<StatusLine>()
        .add_systems(OnEnter(SCREEN), (reset_state, spawn_widgets))
        .add_systems(
            FixedUpdate,
            (tick_state, drive_timer_bars)
                .chain()
                .run_if(in_state(SCREEN)),
        )
        .add_systems(
            Update,
            send_glide_bars
                .before(ProgressBarSystems)
                .run_if(in_state(SCREEN)),
        );
}

/// The progress of the loading bar after `ticks` ticks: it fills, rests, and starts again.
fn loading_progress(ticks: u32) -> f32 {
    (ticks % (LOADING_TICKS + LOADING_REST_TICKS)) as f32 / LOADING_TICKS as f32
}

/// A made-up microphone level after `ticks` ticks, from 0 to 1.
fn level_at(ticks: u32) -> f32 {
    let wave = (ticks as f32 * 0.11).sin().abs();
    wave * wave
}

/// A label on its own layer.
fn label(text: &'static str, area: CellRectangle) -> impl Bundle {
    (GridLabel::new(text), Panel::new(area), Saved)
}

/// A named bar on its own layer.
fn bar_layer(name: &'static str, bar: GridProgressBar, area: CellRectangle) -> impl Bundle {
    (Name::new(name), bar, Panel::new(area), Saved)
}

/// The area of a one-row label at `row`.
const fn label_area(row: i32) -> CellRectangle {
    CellRectangle::new(LABEL_LEFT, row, LABEL_WIDTH, 1)
}

/// The area of a one-row bar at `row`.
const fn wide_bar_area(row: i32) -> CellRectangle {
    CellRectangle::new(BAR_LEFT, row, BAR_WIDTH, 1)
}

fn still_skin() -> ProgressBarSkin {
    ProgressBarSkin::default().with_motion(WidgetMotion::Instant)
}

/// The health bar's own skin: green on a dark red track.
fn health_skin() -> ProgressBarSkin {
    let green = Color::srgb(0.25, 0.85, 0.3);
    let dark_red = Color::srgb(0.35, 0.07, 0.07);
    ProgressBarSkin::default()
        .with_paint(WidgetLook::Normal, CellPaint::new(green, dark_red))
        .with_track_paint(WidgetLook::Normal, CellPaint::new(green, dark_red))
}

/// The level meter's own skin: visible from the first eighth, with a quick glide.
fn meter_skin() -> ProgressBarSkin {
    ProgressBarSkin::default()
        .with_visible_minimum(true)
        .with_motion(WidgetMotion::eased(0.08, EaseFunction::QuadraticOut))
        .with_paint(
            WidgetLook::Normal,
            CellPaint::new(Color::srgb(0.95, 0.8, 0.2), Color::BLACK),
        )
}

fn reset_state(mut state: ResMut<ProgressDemoState>) {
    *state = ProgressDemoState::default();
}

fn spawn_widgets(mut commands: Commands) {
    commands.spawn((
        Name::new(NAME),
        Terminal::new(TERMINAL_CELLS, TEXT_FONT),
        FitToWindow::new(TERMINAL_CELLS),
        DemoScreenContent,
        Saved,
        children![
            (GridLabel::new(INSTRUCTIONS_TEXT), Panel::new(INSTRUCTIONS)),
            label("Left to right", label_area(LEFT_TO_RIGHT_ROW)),
            (
                still_skin(),
                bar_layer(
                    "Left to right bar",
                    GridProgressBar::horizontal(STILL_WIDE_PROGRESS),
                    wide_bar_area(LEFT_TO_RIGHT_ROW),
                ),
            ),
            label("Right to left", label_area(RIGHT_TO_LEFT_ROW)),
            (
                still_skin(),
                bar_layer(
                    "Right to left bar",
                    GridProgressBar::horizontal(STILL_WIDE_PROGRESS)
                        .with_direction(ProgressDirection::RightToLeft),
                    wide_bar_area(RIGHT_TO_LEFT_ROW),
                ),
            ),
            label("Loading", label_area(LOADING_ROW)),
            (
                LoadingBar,
                bar_layer(
                    "Loading bar",
                    GridProgressBar::horizontal(0.0),
                    wide_bar_area(LOADING_ROW),
                ),
            ),
            label("Health", label_area(HEALTH_ROW)),
            (
                health_skin(),
                bar_layer(
                    "Health bar",
                    GridProgressBar::horizontal(0.65),
                    wide_bar_area(HEALTH_ROW),
                ),
            ),
            label("Eased glide", label_area(EASED_ROW)),
            (
                GlideBar,
                ProgressBarSkin::default()
                    .with_motion(WidgetMotion::eased(0.6, EaseFunction::CubicInOut)),
                bar_layer(
                    "Eased bar",
                    GridProgressBar::horizontal(GLIDE_LOW),
                    wide_bar_area(EASED_ROW),
                ),
            ),
            label("Spring glide", label_area(SPRING_ROW)),
            (
                GlideBar,
                ProgressBarSkin::default().with_motion(WidgetMotion::spring(2.5, 0.35)),
                bar_layer(
                    "Spring bar",
                    GridProgressBar::horizontal(GLIDE_LOW),
                    wide_bar_area(SPRING_ROW),
                ),
            ),
            label("Up", CellRectangle::new(46, 3, 6, 1)),
            (
                still_skin(),
                bar_layer(
                    "Up bar",
                    GridProgressBar::vertical(STILL_TALL_PROGRESS),
                    UP_BAR,
                ),
            ),
            label("Down", CellRectangle::new(52, 3, 6, 1)),
            (
                still_skin(),
                bar_layer(
                    "Down bar",
                    GridProgressBar::vertical(STILL_TALL_PROGRESS)
                        .with_direction(ProgressDirection::TopToBottom),
                    DOWN_BAR,
                ),
            ),
            label("Level", CellRectangle::new(60, 3, 8, 1)),
            (
                LevelMeter,
                meter_skin(),
                bar_layer("Level meter", GridProgressBar::vertical(0.0), METER_BAR),
            ),
            (
                Name::new("Status line"),
                StatusLine,
                GridLabel::new(status_text(false)),
                Panel::new(STATUS),
                Saved,
            ),
        ],
    ));
}

fn status_text(glide_high: bool) -> String {
    let target = if glide_high { GLIDE_HIGH } else { GLIDE_LOW };
    format!("The glide bars are going to {}%", (target * 100.0).round())
}

fn tick_state(mut state: ResMut<ProgressDemoState>) {
    state.ticks = state.ticks.wrapping_add(1);
}

/// Sets the timer bars every tick. `set_if_changed` marks a bar changed only when its value did.
fn drive_timer_bars(
    state: Res<ProgressDemoState>,
    mut loading: Query<&mut GridProgressBar, (With<LoadingBar>, Without<LevelMeter>)>,
    mut meters: Query<&mut GridProgressBar, (With<LevelMeter>, Without<LoadingBar>)>,
) {
    for mut bar in &mut loading {
        bar.set_if_changed(|bar| bar.set_progress(loading_progress(state.ticks)));
    }
    for mut bar in &mut meters {
        bar.set_if_changed(|bar| bar.set_progress(level_at(state.ticks)));
    }
}

/// Space sends the two glide bars to the other end and says where they are going.
fn send_glide_bars(
    keys: Res<ButtonInput<KeyCode>>,
    mut state: ResMut<ProgressDemoState>,
    mut bars: Query<&mut GridProgressBar, With<GlideBar>>,
    mut status: Query<&mut GridLabel, With<StatusLine>>,
) {
    if !keys.just_pressed(KeyCode::Space) {
        return;
    }
    state.glide_high = !state.glide_high;
    let target = if state.glide_high {
        GLIDE_HIGH
    } else {
        GLIDE_LOW
    };
    for mut bar in &mut bars {
        bar.set_progress(target);
    }
    for mut label in &mut status {
        label.set_text(status_text(state.glide_high));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_widgets_fit_in_the_terminal() {
        let areas = [
            INSTRUCTIONS,
            STATUS,
            UP_BAR,
            DOWN_BAR,
            METER_BAR,
            wide_bar_area(LEFT_TO_RIGHT_ROW),
            wide_bar_area(RIGHT_TO_LEFT_ROW),
            wide_bar_area(LOADING_ROW),
            wide_bar_area(HEALTH_ROW),
            wide_bar_area(EASED_ROW),
            wide_bar_area(SPRING_ROW),
            label_area(SPRING_ROW),
            CellRectangle::new(60, 3, 8, 1),
        ];
        for area in areas {
            assert!(area.bottom() < TERMINAL_CELLS.y.cast_signed());
            assert!(area.right() < TERMINAL_CELLS.x.cast_signed());
        }
    }

    #[test]
    fn the_loading_bar_fills_rests_and_starts_again() {
        assert!(loading_progress(0).abs() < f32::EPSILON);
        assert!((loading_progress(LOADING_TICKS) - 1.0).abs() < f32::EPSILON);
        assert!(loading_progress(LOADING_TICKS + LOADING_REST_TICKS - 1) > 1.0);
        assert!(loading_progress(LOADING_TICKS + LOADING_REST_TICKS).abs() < f32::EPSILON);
    }

    #[test]
    fn the_level_stays_between_zero_and_one() {
        for ticks in 0..2000 {
            let level = level_at(ticks);
            assert!((0.0..=1.0).contains(&level), "{ticks}: {level}");
        }
    }

    #[test]
    fn the_still_bars_end_in_half_blocks() {
        let wide = GridProgressBar::horizontal(STILL_WIDE_PROGRESS);
        assert_eq!(wide.filled_eighths(BAR_WIDTH, false), 84);
        let tall = GridProgressBar::vertical(STILL_TALL_PROGRESS);
        assert_eq!(tall.filled_eighths(TALL_BAR_HEIGHT, false), 44);
    }
}
