//! Break-it run 2 probes: drop-down visibility, Escape, savestate, and the CustomDrawn hand-back.

use asciibevy_ui::prelude::*;
use bevy::{
    input::{
        ButtonState,
        keyboard::{Key, KeyboardInput},
    },
    prelude::*,
};

fn drop_down_app() -> (App, Entity, Entity) {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, HeadlessTerminalPlugin, AsciibevyUiPlugin));
    let terminal = app
        .world_mut()
        .spawn(Terminal::new(UVec2::new(40, 12), GridFont::SAIKSISTT_8X16))
        .id();
    let widget = app
        .world_mut()
        .spawn((
            GridDropDown::new("Language", ["English", "Mumble", "Elvish"], 0),
            Panel::new(CellRectangle::new(2, 3, 30, 1)),
            ChildOf(terminal),
        ))
        .id();
    for _ in 0..6 {
        app.update();
    }
    (app, terminal, widget)
}

fn press_key(app: &mut App, key_code: KeyCode, logical_key: Key) {
    app.world_mut().write_message(KeyboardInput {
        key_code,
        logical_key,
        state: ButtonState::Pressed,
        text: None,
        repeat: false,
        window: Entity::PLACEHOLDER,
    });
    app.update();
}

fn face_of(app: &App, widget: Entity) -> Entity {
    let parts = app.world().get::<Parts>(widget).expect("parts");
    parts
        .iter()
        .find(|part| app.world().get::<GridButton>(*part).is_some())
        .expect("face")
}

#[test]
fn hiding_a_drop_down_hides_its_label_and_face_parts() {
    let (mut app, _terminal, widget) = drop_down_app();
    app.world_mut()
        .entity_mut(widget)
        .insert(Visibility::Hidden);
    app.update();
    app.update();
    let parts: Vec<Entity> = app
        .world()
        .get::<Parts>(widget)
        .expect("parts")
        .iter()
        .collect();
    let visible_parts = parts
        .iter()
        .filter(|part| app.world().get::<Visibility>(**part) != Some(&Visibility::Hidden))
        .count();
    assert_eq!(visible_parts, 0, "parts of a hidden drop-down stay visible");
}

#[test]
fn a_click_on_the_face_of_a_hidden_drop_down_does_not_open_it() {
    let (mut app, _terminal, widget) = drop_down_app();
    app.world_mut()
        .entity_mut(widget)
        .insert(Visibility::Hidden);
    app.update();
    let face = face_of(&app, widget);
    app.world_mut().trigger(CellClicked {
        layer: face,
        cell: IVec2::ZERO,
        pointer: bevy::picking::pointer::PointerId::Mouse,
        button: bevy::picking::pointer::PointerButton::Primary,
    });
    app.update();
    let open = app
        .world()
        .get::<GridDropDown>(widget)
        .is_some_and(GridDropDown::is_open);
    assert!(
        !open,
        "a hidden drop-down was opened by a click on its face"
    );
}

#[test]
fn escape_closes_a_list_that_code_opened_without_focus() {
    let (mut app, _terminal, widget) = drop_down_app();
    assert_eq!(app.world().resource::<Focus>().current(), None);
    app.world_mut()
        .get_mut::<GridDropDown>(widget)
        .expect("drop-down")
        .set_open(true);
    for _ in 0..3 {
        app.update();
    }
    let wants = app.world().get::<WantsEscape>(widget).is_some();
    assert!(wants, "the open drop-down holds the Escape gate");
    press_key(&mut app, KeyCode::Escape, Key::Escape);
    press_key(&mut app, KeyCode::Escape, Key::Escape);
    let open = app
        .world()
        .get::<GridDropDown>(widget)
        .is_some_and(GridDropDown::is_open);
    assert!(
        !open,
        "Escape is swallowed by the gate but the unfocused list stays open"
    );
}

fn scribble(mut grids: Query<GridWriter, With<GridProgressBar>>) {
    for mut grid in &mut grids {
        grid.fill_rectangle(
            CellRectangle::new(0, 0, 8, 1),
            'X',
            CellPaint::foreground(Color::WHITE),
        );
    }
}

fn glyph_row(app: &App, bar: Entity) -> String {
    let grid = app.world().get::<TerminalGrid>(bar).expect("grid");
    (0..8)
        .filter_map(|column| grid.get(IVec2::new(column, 0)))
        .map(Cell::glyph)
        .collect()
}

#[test]
fn removing_custom_drawn_from_a_progress_bar_redraws_it() {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, HeadlessTerminalPlugin, AsciibevyUiPlugin));
    let terminal = app
        .world_mut()
        .spawn(Terminal::new(UVec2::new(30, 6), GridFont::SAIKSISTT_8X16))
        .id();
    let bar = app
        .world_mut()
        .spawn((
            GridProgressBar::horizontal(0.5),
            ProgressBarSkin::default().with_motion(WidgetMotion::Instant),
            Panel::new(CellRectangle::new(1, 1, 8, 1)),
            ChildOf(terminal),
        ))
        .id();
    for _ in 0..6 {
        app.update();
    }
    assert_eq!(glyph_row(&app, bar), "████    ");
    app.world_mut().entity_mut(bar).insert(CustomDrawn);
    app.update();
    app.world_mut().run_system_cached(scribble).expect("runs");
    app.update();
    app.world_mut().entity_mut(bar).remove::<CustomDrawn>();
    for _ in 0..4 {
        app.update();
    }
    assert_eq!(
        glyph_row(&app, bar),
        "████    ",
        "the caller's cells stay after CustomDrawn is removed"
    );
}

#[test]
fn despawning_an_open_drop_down_during_a_bar_press_does_not_panic() {
    let (mut app, terminal, widget) = drop_down_app();
    app.world_mut().resource_mut::<Focus>().set(widget);
    app.world_mut()
        .get_mut::<GridDropDown>(widget)
        .expect("drop-down")
        .set_options((0..30).map(|number| format!("Option {number}")));
    app.update();
    app.world_mut()
        .get_mut::<GridDropDown>(widget)
        .expect("drop-down")
        .set_open(true);
    for _ in 0..4 {
        app.update();
    }
    let bar = app
        .world()
        .get::<Parts>(widget)
        .expect("parts")
        .iter()
        .find(|part| app.world().get::<GridScrollbar>(*part).is_some())
        .expect("bar");
    app.world_mut().trigger(CellPressed {
        layer: bar,
        cell: IVec2::new(0, 2),
        pointer: bevy::picking::pointer::PointerId::Mouse,
        button: bevy::picking::pointer::PointerButton::Primary,
    });
    app.world_mut().despawn(widget);
    for _ in 0..3 {
        app.update();
    }
    app.world_mut().despawn(terminal);
    app.update();
    assert!(app.world().get_entity(bar).is_err());
}

fn app_with_terminal() -> (App, Entity) {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, HeadlessTerminalPlugin, AsciibevyUiPlugin));
    let terminal = app
        .world_mut()
        .spawn(Terminal::new(UVec2::new(40, 12), GridFont::SAIKSISTT_8X16))
        .id();
    (app, terminal)
}

fn part_count(app: &App, widget: Entity) -> usize {
    app.world()
        .get::<Parts>(widget)
        .map_or(0, |parts| parts.len())
}

/// Spawns `widget` with a panel and no parent, checks it has no parts, adds its parent a frame
/// later, and returns how many parts it then has.
fn parts_after_a_late_parent(widget_components: impl Bundle) -> usize {
    let (mut app, terminal) = app_with_terminal();
    let widget = app
        .world_mut()
        .spawn((
            widget_components,
            Panel::new(CellRectangle::new(2, 3, 30, 1)),
        ))
        .id();
    for _ in 0..3 {
        app.update();
    }
    assert_eq!(part_count(&app, widget), 0, "parts without a parent");
    app.world_mut().entity_mut(widget).insert(ChildOf(terminal));
    for _ in 0..3 {
        app.update();
    }
    part_count(&app, widget)
}

#[test]
fn a_checkbox_gets_its_label_when_its_parent_comes_a_frame_later() {
    assert_eq!(
        parts_after_a_late_parent(GridCheckbox::new("Sound", false)),
        1
    );
}

#[test]
fn a_text_field_gets_its_parts_when_its_parent_comes_a_frame_later() {
    assert_eq!(
        parts_after_a_late_parent(GridTextField::new("Name", "Ad")),
        2
    );
}

#[test]
fn a_drop_down_gets_its_parts_when_its_parent_comes_a_frame_later() {
    let options = ["English", "Mumble"];
    assert_eq!(
        parts_after_a_late_parent(GridDropDown::new("Language", options, 0)),
        2
    );
}

fn scribble_checkboxes(mut grids: Query<GridWriter, With<GridCheckbox>>) {
    for mut grid in &mut grids {
        grid.fill_rectangle(
            CellRectangle::new(0, 0, 30, 1),
            'X',
            CellPaint::foreground(Color::WHITE),
        );
    }
}

fn checkbox_row(app: &App, checkbox: Entity) -> String {
    let grid = app.world().get::<TerminalGrid>(checkbox).expect("grid");
    (0..8)
        .filter_map(|column| grid.get(IVec2::new(column, 0)))
        .map(Cell::glyph)
        .collect()
}

#[test]
fn removing_custom_drawn_from_a_checkbox_redraws_it() {
    let (mut app, terminal) = app_with_terminal();
    let checkbox = app
        .world_mut()
        .spawn((
            GridCheckbox::new("Sound", true),
            Panel::new(CellRectangle::new(1, 1, 30, 1)),
            ChildOf(terminal),
        ))
        .id();
    for _ in 0..6 {
        app.update();
    }
    let drawn = checkbox_row(&app, checkbox);
    assert!(drawn.contains('['), "the library drew the mark: {drawn}");
    app.world_mut().entity_mut(checkbox).insert(CustomDrawn);
    app.update();
    app.world_mut()
        .run_system_cached(scribble_checkboxes)
        .expect("runs");
    app.update();
    app.world_mut().entity_mut(checkbox).remove::<CustomDrawn>();
    for _ in 0..4 {
        app.update();
    }
    assert_eq!(checkbox_row(&app, checkbox), drawn);
}

fn scribble_lists(mut grids: Query<(&Name, GridWriter)>) {
    for (name, mut grid) in &mut grids {
        if name.as_str() == "Drop-down list" {
            grid.fill_rectangle(
                CellRectangle::new(1, 1, 3, 1),
                'X',
                CellPaint::foreground(Color::WHITE),
            );
        }
    }
}

fn list_row(app: &mut App) -> String {
    let mut lists = app.world_mut().query::<(&Name, &TerminalGrid)>();
    let (_, grid) = lists
        .iter(app.world())
        .find(|(name, _)| name.as_str() == "Drop-down list")
        .expect("list");
    (1..4)
        .filter_map(|column| grid.get(IVec2::new(column, 1)))
        .map(Cell::glyph)
        .collect()
}

#[test]
fn removing_custom_drawn_from_a_drop_down_redraws_its_open_list() {
    let (mut app, _terminal, widget) = drop_down_app();
    app.world_mut()
        .get_mut::<GridDropDown>(widget)
        .expect("drop-down")
        .set_open(true);
    for _ in 0..4 {
        app.update();
    }
    let drawn = list_row(&mut app);
    assert!(!drawn.contains('X'), "the library drew the row: {drawn}");
    app.world_mut().entity_mut(widget).insert(CustomDrawn);
    app.update();
    app.world_mut()
        .run_system_cached(scribble_lists)
        .expect("runs");
    app.update();
    assert!(list_row(&mut app).contains('X'), "the scribble landed");
    app.world_mut().entity_mut(widget).remove::<CustomDrawn>();
    for _ in 0..4 {
        app.update();
    }
    assert_eq!(list_row(&mut app), drawn);
}

fn handle_character(app: &mut App, slider: Entity) -> char {
    let mut handles = app.world_mut().query::<(&ChildOf, &GridGlyph)>();
    handles
        .iter(app.world())
        .find(|(parent, _)| parent.parent() == slider)
        .map(|(_, glyph)| glyph.character())
        .expect("handle")
}

#[test]
fn removing_custom_drawn_from_a_slider_replaces_the_callers_handle_glyph() {
    let (mut app, terminal) = app_with_terminal();
    let slider = app
        .world_mut()
        .spawn((
            GridSlider::new("Pitch", 0.0..=200.0, 120.0),
            Panel::new(CellRectangle::new(1, 1, 30, 1)),
            ChildOf(terminal),
        ))
        .id();
    for _ in 0..6 {
        app.update();
    }
    let library_glyph = handle_character(&mut app, slider);
    app.world_mut().entity_mut(slider).insert(CustomDrawn);
    app.update();
    let mut handles = app.world_mut().query::<(&ChildOf, &mut GridGlyph)>();
    for (parent, mut glyph) in handles.iter_mut(app.world_mut()) {
        if parent.parent() == slider {
            glyph.set_character('Z');
        }
    }
    app.update();
    assert_eq!(handle_character(&mut app, slider), 'Z');
    app.world_mut().entity_mut(slider).remove::<CustomDrawn>();
    for _ in 0..3 {
        app.update();
    }
    assert_eq!(handle_character(&mut app, slider), library_glyph);
}

#[derive(Component)]
struct Dummy;

#[test]
fn removing_the_widget_component_drops_the_escape_claim() {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .sync_wants_escape::<Dummy>(|_| true);
    let widget = app.world_mut().spawn(Dummy).id();
    app.update();
    assert!(app.world().get::<WantsEscape>(widget).is_some());
    app.world_mut().entity_mut(widget).remove::<Dummy>();
    assert!(app.world().get::<WantsEscape>(widget).is_none());
}

#[cfg(feature = "save_state")]
mod savestate {
    use asciibevy::save_state::{SaveStatePlugin, Saved, load_from_string, save_to_string};

    use super::*;

    fn counts(app: &mut App) -> (usize, usize, usize) {
        let parts = app.world_mut().query::<&PartOf>().iter(app.world()).count();
        let bars = app
            .world_mut()
            .query::<&GridScrollbar>()
            .iter(app.world())
            .count();
        let wants = app
            .world_mut()
            .query::<&WantsEscape>()
            .iter(app.world())
            .count();
        (parts, bars, wants)
    }

    #[test]
    fn a_save_and_load_with_an_open_long_list_keeps_one_list_and_one_bar() {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            SaveStatePlugin,
            HeadlessTerminalPlugin,
            AsciibevyUiPlugin,
        ));
        let stack = app
            .world_mut()
            .spawn((
                Terminal::new(UVec2::new(40, 12), GridFont::SAIKSISTT_8X16),
                Saved,
            ))
            .id();
        let widget = app
            .world_mut()
            .spawn((
                GridDropDown::new("V", (0..30).map(|n| format!("Option {n}")), 0),
                Panel::new(CellRectangle::new(2, 3, 30, 1)),
                ChildOf(stack),
                Saved,
            ))
            .id();
        for _ in 0..6 {
            app.update();
        }
        app.world_mut().resource_mut::<Focus>().set(widget);
        app.update();
        press_key(&mut app, KeyCode::Enter, Key::Enter);
        for _ in 0..4 {
            app.update();
        }
        let before = counts(&mut app);
        let text = save_to_string(app.world_mut()).expect("saves");
        load_from_string(app.world_mut(), &text).expect("loads");
        for _ in 0..6 {
            app.update();
        }
        let after = counts(&mut app);
        assert_eq!(before, after, "before {before:?} after {after:?}");
        let focus = app.world().resource::<Focus>().current();
        let open = focus
            .and_then(|entity| app.world().get::<GridDropDown>(entity))
            .is_some_and(GridDropDown::is_open);
        assert!(open, "the loaded drop-down is focused and open");
    }
}
