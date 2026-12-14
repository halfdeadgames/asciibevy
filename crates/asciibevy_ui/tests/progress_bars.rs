//! Progress bars as a caller outside the crate builds them: constructors, builders, getters,
//! silent setters, skins, drawing in a terminal, and a bar the caller draws. Public API only.

use asciibevy_ui::prelude::*;
use bevy::prelude::*;

fn app() -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, HeadlessTerminalPlugin, AsciibevyUiPlugin));
    app
}

fn spawn_terminal(app: &mut App) -> Entity {
    app.world_mut()
        .spawn(Terminal::new(UVec2::new(30, 6), GridFont::SAIKSISTT_8X16))
        .id()
}

fn glyphs(app: &App, bar: Entity, columns: i32, rows: i32) -> Vec<String> {
    let grid = app.world().get::<TerminalGrid>(bar);
    (0..rows)
        .map(|row| {
            (0..columns)
                .filter_map(|column| grid.and_then(|grid| grid.get(IVec2::new(column, row))))
                .map(Cell::glyph)
                .collect()
        })
        .collect()
}

#[test]
fn a_bar_is_built_with_builders_driven_with_setters_and_read_with_getters() {
    let mut bar = GridProgressBar::horizontal(0.25);
    assert!((bar.progress() - 0.25).abs() < f32::EPSILON);
    assert_eq!(bar.direction(), ProgressDirection::LeftToRight);
    assert!(!bar.set_progress(0.25));
    assert!(bar.set_progress(7.0));
    assert!((bar.progress() - 1.0).abs() < f32::EPSILON);
    assert!(bar.set_progress(f32::NAN));
    assert!(bar.progress().abs() < f32::EPSILON);
    let meter = GridProgressBar::vertical(0.8);
    assert_eq!(meter.direction(), ProgressDirection::BottomToTop);
    let health = GridProgressBar::horizontal(1.0).with_direction(ProgressDirection::RightToLeft);
    assert_eq!(health.direction(), ProgressDirection::RightToLeft);
    assert_eq!(health.filled_eighths(10, false), 80);
    assert_eq!(ProgressDirection::LeftToRight.glyph(4), Some('\u{258C}'));
}

#[test]
fn skins_are_built_with_builders() {
    let skin = ProgressBarSkin::default()
        .with_empty_glyph('░')
        .with_padding(1)
        .with_visible_minimum(true)
        .with_motion(WidgetMotion::spring(3.0, 0.6))
        .with_paint(WidgetLook::Normal, CellPaint::foreground(Color::WHITE))
        .with_track_paint(WidgetLook::Normal, CellPaint::foreground(Color::BLACK));
    assert_eq!((skin.empty_glyph(), skin.padding()), ('░', 1));
    assert!(skin.visible_minimum());
    assert_eq!(skin.motion(), Some(WidgetMotion::spring(3.0, 0.6)));
    assert!(skin.paints().own_paint(WidgetLook::Normal).is_some());
    assert!(skin.track_paints().own_paint(WidgetLook::Normal).is_some());
}

#[test]
fn bars_draw_in_their_panels_and_follow_a_setter() {
    let mut app = app();
    let terminal = spawn_terminal(&mut app);
    let instant = ProgressBarSkin::default().with_motion(WidgetMotion::Instant);
    let loading = app
        .world_mut()
        .spawn((
            GridProgressBar::horizontal(0.5),
            instant.clone(),
            Panel::new(CellRectangle::new(1, 1, 8, 1)),
            ChildOf(terminal),
        ))
        .id();
    let meter = app
        .world_mut()
        .spawn((
            GridProgressBar::vertical(0.5),
            instant,
            Panel::new(CellRectangle::new(12, 0, 1, 4)),
            ChildOf(terminal),
        ))
        .id();
    for _ in 0..6 {
        app.update();
    }
    assert_eq!(glyphs(&app, loading, 8, 1), ["████    "]);
    assert_eq!(glyphs(&app, meter, 1, 4), ["\u{20}", "\u{20}", "█", "█"]);
    if let Some(mut bar) = app.world_mut().get_mut::<GridProgressBar>(loading) {
        bar.set_progress(1.0 / 16.0 * 3.0);
    }
    for _ in 0..3 {
        app.update();
    }
    // 3/16 of 8 cells is 12 eighths: one block and a half block.
    assert_eq!(glyphs(&app, loading, 8, 1), ["█\u{258C}      "]);
}

#[test]
fn a_custom_drawn_bar_keeps_its_state_and_the_library_leaves_its_cells_alone() {
    let mut app = app();
    let terminal = spawn_terminal(&mut app);
    let bar = app
        .world_mut()
        .spawn((
            GridProgressBar::horizontal(0.5),
            CustomDrawn,
            Panel::new(CellRectangle::new(1, 1, 8, 1)),
            ChildOf(terminal),
        ))
        .id();
    for _ in 0..6 {
        app.update();
    }
    assert_eq!(glyphs(&app, bar, 8, 1), ["        "]);
    let progress = app.world().get::<GridProgressBar>(bar);
    assert!(progress.is_some_and(|bar| (bar.shown_progress() - 0.5).abs() < f32::EPSILON));
}

#[test]
fn a_caller_can_drive_a_bar_every_frame_with_a_system() {
    fn follow_the_level(mut bars: Query<&mut GridProgressBar>) {
        for mut bar in &mut bars {
            bar.set_progress(0.75);
        }
    }

    let mut app = app();
    app.add_systems(Update, follow_the_level.before(ProgressBarSystems));
    let bar = app.world_mut().spawn(GridProgressBar::vertical(0.0)).id();
    app.update();
    app.update();
    let progress = app.world().get::<GridProgressBar>(bar);
    assert!(progress.is_some_and(|bar| (bar.progress() - 0.75).abs() < f32::EPSILON));
}
