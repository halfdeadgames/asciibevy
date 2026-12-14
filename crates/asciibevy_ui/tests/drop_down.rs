//! The drop-down as a caller outside the crate uses it: spawn it, drive it with keys and clicks,
//! and listen for `ValueChanged<usize>`. Public API only.

use asciibevy_ui::prelude::*;
use bevy::{
    input::{
        ButtonState,
        common_conditions::input_just_pressed,
        keyboard::{Key, KeyboardInput},
        mouse::MouseScrollUnit,
    },
    picking::pointer::{PointerButton, PointerId},
    prelude::*,
};

#[derive(Resource, Default)]
struct Changes(Vec<(Entity, usize)>);

#[derive(Resource, Default)]
struct EscapeRuns(u32);

fn count_escape(mut runs: ResMut<EscapeRuns>) {
    runs.0 += 1;
}

/// A headless app with a terminal and one drop-down of three options, focused, and settled.
fn drop_down_app() -> (App, Entity, Entity) {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, HeadlessTerminalPlugin, AsciibevyUiPlugin))
        .init_resource::<Changes>()
        .init_resource::<EscapeRuns>()
        .add_observer(
            |changed: On<ValueChanged<usize>>, mut log: ResMut<Changes>| {
                log.0.push((changed.widget, changed.value));
            },
        );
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
    app.world_mut().resource_mut::<Focus>().set(widget);
    app.update();
    (app, terminal, widget)
}

fn press(app: &mut App, key_code: KeyCode, logical_key: Key) {
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(key_code);
    app.world_mut().write_message(KeyboardInput {
        key_code,
        logical_key,
        state: ButtonState::Pressed,
        text: None,
        repeat: false,
        window: Entity::PLACEHOLDER,
    });
    app.update();
    let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
    keys.release(key_code);
    keys.clear();
}

fn drop_down(app: &App, widget: Entity) -> Option<&GridDropDown> {
    app.world().get::<GridDropDown>(widget)
}

fn is_open(app: &App, widget: Entity) -> bool {
    drop_down(app, widget).is_some_and(GridDropDown::is_open)
}

fn selected(app: &App, widget: Entity) -> Option<usize> {
    drop_down(app, widget).map(GridDropDown::selected)
}

fn part_count(app: &App, widget: Entity) -> usize {
    app.world()
        .get::<Parts>(widget)
        .map_or(0, |parts| parts.len())
}

fn changes(app: &App) -> Vec<(Entity, usize)> {
    app.world().resource::<Changes>().0.clone()
}

#[test]
fn up_and_down_change_the_choice_of_a_closed_drop_down_and_stop_at_the_ends() {
    let (mut app, _terminal, widget) = drop_down_app();
    press(&mut app, KeyCode::ArrowUp, Key::ArrowUp);
    assert_eq!(selected(&app, widget), Some(0));
    assert!(changes(&app).is_empty());
    press(&mut app, KeyCode::ArrowDown, Key::ArrowDown);
    press(&mut app, KeyCode::ArrowDown, Key::ArrowDown);
    press(&mut app, KeyCode::ArrowDown, Key::ArrowDown);
    assert_eq!(selected(&app, widget), Some(2));
    assert_eq!(changes(&app), [(widget, 1), (widget, 2)]);
}

#[test]
fn enter_opens_a_list_part_and_enter_again_picks_the_highlighted_option() {
    let (mut app, _terminal, widget) = drop_down_app();
    // The label and the face are the only parts while the list is closed.
    assert_eq!(part_count(&app, widget), 2);
    press(&mut app, KeyCode::Enter, Key::Enter);
    assert!(is_open(&app, widget));
    app.update();
    assert_eq!(part_count(&app, widget), 3);
    press(&mut app, KeyCode::ArrowDown, Key::ArrowDown);
    press(&mut app, KeyCode::Enter, Key::Enter);
    app.update();
    assert!(!is_open(&app, widget));
    assert_eq!(selected(&app, widget), Some(1));
    assert_eq!(changes(&app), [(widget, 1)]);
    assert_eq!(part_count(&app, widget), 2);
}

/// The first part of the drop-down that has component `C`.
fn part_with<C: Component>(app: &App, widget: Entity) -> Option<Entity> {
    app.world()
        .get::<Parts>(widget)?
        .iter()
        .find(|part| app.world().get::<C>(*part).is_some())
}

/// The open list: the part that is neither the label, the face, nor the scrollbar.
fn list_part(app: &App, widget: Entity) -> Option<Entity> {
    app.world().get::<Parts>(widget)?.iter().find(|part| {
        app.world().get::<GridLabel>(*part).is_none()
            && app.world().get::<GridButton>(*part).is_none()
            && app.world().get::<GridScrollbar>(*part).is_none()
    })
}

fn click_cell(app: &mut App, layer: Entity, cell: IVec2) {
    app.world_mut().trigger(CellClicked {
        layer,
        cell,
        pointer: PointerId::Mouse,
        button: PointerButton::Primary,
    });
    app.update();
}

fn press_cell(app: &mut App, layer: Entity, cell: IVec2) {
    app.world_mut().trigger(CellPressed {
        layer,
        cell,
        pointer: PointerId::Mouse,
        button: PointerButton::Primary,
    });
    app.update();
}

#[derive(Resource, Default)]
struct PressHops(Vec<Entity>);

#[test]
fn a_click_on_the_face_part_toggles_the_list_and_the_drop_down_stops_the_press() {
    let (mut app, _terminal, widget) = drop_down_app();
    app.init_resource::<PressHops>().add_observer(
        |pressed: On<ButtonPressed>, mut hops: ResMut<PressHops>| {
            hops.0.push(pressed.widget);
        },
    );
    let Some(face) = part_with::<GridButton>(&app, widget) else {
        panic!("the drop-down has a face part");
    };
    click_cell(&mut app, face, IVec2::ZERO);
    assert!(is_open(&app, widget));
    // A global observer runs at the face and at the drop-down, where the event is stopped.
    assert_eq!(app.world().resource::<PressHops>().0, [face, widget]);
    click_cell(&mut app, face, IVec2::ZERO);
    assert!(!is_open(&app, widget));
}

#[test]
fn the_face_shows_the_chosen_text_and_follows_the_choice() {
    let (mut app, _terminal, widget) = drop_down_app();
    let text = |app: &App| {
        part_with::<GridButton>(app, widget)
            .and_then(|face| app.world().get::<GridButton>(face))
            .map(|button| button.label().to_string())
            .unwrap_or_default()
    };
    assert!(text(&app).contains("English"));
    press(&mut app, KeyCode::ArrowDown, Key::ArrowDown);
    app.update();
    assert!(text(&app).contains("Mumble"));
}

#[test]
fn the_face_is_not_focusable_and_a_press_on_it_focuses_the_drop_down() {
    let (mut app, _terminal, widget) = drop_down_app();
    let Some(face) = part_with::<GridButton>(&app, widget) else {
        panic!("the drop-down has a face part");
    };
    assert!(app.world().get::<Focusable>(face).is_none());
    app.world_mut().resource_mut::<Focus>().clear();
    app.update();
    press_cell(&mut app, face, IVec2::ZERO);
    assert_eq!(app.world().resource::<Focus>().current(), Some(widget));
}

#[test]
fn a_click_on_a_list_row_keeps_the_focus_on_the_drop_down_and_picks_the_row() {
    let (mut app, _terminal, widget) = drop_down_app();
    press(&mut app, KeyCode::Enter, Key::Enter);
    for _ in 0..3 {
        app.update();
    }
    let Some(list) = list_part(&app, widget) else {
        panic!("the open drop-down has a list part");
    };
    press_cell(&mut app, list, IVec2::new(1, 2));
    assert!(is_open(&app, widget));
    assert_eq!(app.world().resource::<Focus>().current(), Some(widget));
    click_cell(&mut app, list, IVec2::new(1, 2));
    assert!(!is_open(&app, widget));
    assert_eq!(selected(&app, widget), Some(1));
    assert_eq!(changes(&app), [(widget, 1)]);
    assert_eq!(app.world().resource::<Focus>().current(), Some(widget));
}

#[test]
fn tab_with_the_list_open_moves_to_the_next_widget_and_closes_the_list() {
    let (mut app, terminal, widget) = drop_down_app();
    let next = app
        .world_mut()
        .spawn((
            GridDropDown::new("Voice", ["Alto", "Bass"], 0),
            Panel::new(CellRectangle::new(2, 6, 30, 1)),
            ChildOf(terminal),
        ))
        .id();
    app.update();
    press(&mut app, KeyCode::Enter, Key::Enter);
    app.update();
    assert!(is_open(&app, widget));
    press(&mut app, KeyCode::Tab, Key::Tab);
    app.update();
    assert_eq!(app.world().resource::<Focus>().current(), Some(next));
    assert!(!is_open(&app, widget));
}

#[test]
fn picking_the_chosen_option_again_closes_the_list_and_sends_nothing() {
    let (mut app, _terminal, widget) = drop_down_app();
    press(&mut app, KeyCode::Space, Key::Space);
    app.update();
    press(&mut app, KeyCode::Enter, Key::Enter);
    assert!(!is_open(&app, widget));
    assert!(changes(&app).is_empty());
}

#[test]
fn escape_losing_the_focus_and_a_click_outside_close_the_list_with_no_change() {
    let (mut app, terminal, widget) = drop_down_app();
    press(&mut app, KeyCode::Enter, Key::Enter);
    app.update();
    press(&mut app, KeyCode::ArrowDown, Key::ArrowDown);
    press(&mut app, KeyCode::Escape, Key::Escape);
    assert!(!is_open(&app, widget));

    press(&mut app, KeyCode::Enter, Key::Enter);
    app.update();
    app.world_mut().resource_mut::<Focus>().clear();
    app.update();
    app.update();
    assert!(!is_open(&app, widget));

    app.world_mut().resource_mut::<Focus>().set(widget);
    app.update();
    press(&mut app, KeyCode::Enter, Key::Enter);
    app.update();
    assert!(is_open(&app, widget));
    app.world_mut().trigger(CellPressed {
        layer: terminal,
        cell: IVec2::ZERO,
        pointer: PointerId::Mouse,
        button: PointerButton::Primary,
    });
    app.update();
    assert!(!is_open(&app, widget));
    assert_eq!(selected(&app, widget), Some(0));
    assert!(changes(&app).is_empty());
}

#[test]
fn a_click_on_the_drop_down_opens_and_closes_its_list() {
    let (mut app, _terminal, widget) = drop_down_app();
    let click = || CellClicked {
        layer: widget,
        cell: IVec2::new(20, 0),
        pointer: PointerId::Mouse,
        button: PointerButton::Primary,
    };
    app.world_mut().trigger(click());
    app.update();
    assert!(is_open(&app, widget));
    app.world_mut().trigger(click());
    app.update();
    assert!(!is_open(&app, widget));
}

/// One Escape press closes the list and must not also run a system gated for "nobody wants
/// Escape", whether that system runs before or after the drop-down's.
fn the_press_that_closes_the_list_is_not_seen_by_a_gated_system(gated_runs_first: bool) {
    let (mut app, _terminal, widget) = drop_down_app();
    let gated =
        count_escape.run_if(input_just_pressed(KeyCode::Escape).and_then(no_widget_wants_escape));
    if gated_runs_first {
        app.add_systems(Update, gated.before(DropDownSystems));
    } else {
        app.add_systems(Update, gated.after(DropDownSystems));
    }
    press(&mut app, KeyCode::Enter, Key::Enter);
    // The marker is put on in the next frame, before the keys are read.
    app.update();
    press(&mut app, KeyCode::Escape, Key::Escape);
    assert!(!is_open(&app, widget));
    assert_eq!(app.world().resource::<EscapeRuns>().0, 0);
    app.update();
    assert_eq!(app.world().resource::<EscapeRuns>().0, 0);
    // With the list closed, Escape belongs to the caller again.
    press(&mut app, KeyCode::Escape, Key::Escape);
    assert_eq!(app.world().resource::<EscapeRuns>().0, 1);
}

#[test]
fn a_gated_system_ordered_before_the_drop_down_does_not_see_the_closing_escape() {
    the_press_that_closes_the_list_is_not_seen_by_a_gated_system(true);
}

#[test]
fn a_gated_system_ordered_after_the_drop_down_does_not_see_the_closing_escape() {
    the_press_that_closes_the_list_is_not_seen_by_a_gated_system(false);
}

#[test]
fn an_open_then_escape_in_one_frame_is_not_seen_by_a_gated_system_that_runs_after() {
    let (mut app, _terminal, widget) = drop_down_app();
    let gated =
        count_escape.run_if(input_just_pressed(KeyCode::Escape).and_then(no_widget_wants_escape));
    app.add_systems(Update, gated.after(DropDownSystems));
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(KeyCode::Escape);
    for (key_code, logical_key) in [(KeyCode::Enter, Key::Enter), (KeyCode::Escape, Key::Escape)] {
        app.world_mut().write_message(KeyboardInput {
            key_code,
            logical_key,
            state: ButtonState::Pressed,
            text: None,
            repeat: false,
            window: Entity::PLACEHOLDER,
        });
    }
    app.update();
    assert!(!is_open(&app, widget));
    assert_eq!(app.world().resource::<EscapeRuns>().0, 0);
}

fn a_list_opened_by_code_and_closed_by_escape_in_one_frame_holds_the_gate(gated_runs_first: bool) {
    let (mut app, _terminal, widget) = drop_down_app();
    let gated =
        count_escape.run_if(input_just_pressed(KeyCode::Escape).and_then(no_widget_wants_escape));
    if gated_runs_first {
        app.add_systems(Update, gated.before(DropDownSystems));
    } else {
        app.add_systems(Update, gated.after(DropDownSystems));
    }
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(KeyCode::Escape);
    app.world_mut().write_message(KeyboardInput {
        key_code: KeyCode::Escape,
        logical_key: Key::Escape,
        state: ButtonState::Pressed,
        text: None,
        repeat: false,
        window: Entity::PLACEHOLDER,
    });
    if let Some(mut component) = app.world_mut().get_mut::<GridDropDown>(widget) {
        component.set_open(true);
    }
    app.update();
    assert!(!is_open(&app, widget));
    assert_eq!(app.world().resource::<EscapeRuns>().0, 0);
}

#[test]
fn a_gated_system_before_the_drop_down_misses_an_escape_that_closes_a_list_opened_this_frame() {
    a_list_opened_by_code_and_closed_by_escape_in_one_frame_holds_the_gate(true);
}

#[test]
fn a_gated_system_after_the_drop_down_misses_an_escape_that_closes_a_list_opened_this_frame() {
    a_list_opened_by_code_and_closed_by_escape_in_one_frame_holds_the_gate(false);
}

#[test]
fn a_disabled_drop_down_closes_its_list() {
    let (mut app, _terminal, widget) = drop_down_app();
    press(&mut app, KeyCode::Enter, Key::Enter);
    app.update();
    assert!(is_open(&app, widget));
    app.world_mut().entity_mut(widget).insert(WidgetDisabled);
    app.update();
    app.update();
    assert!(!is_open(&app, widget));
}

#[derive(Resource, Default)]
struct SeenChanged(Vec<bool>);

fn record_drop_down_changed(drop_downs: Query<Ref<GridDropDown>>, mut seen: ResMut<SeenChanged>) {
    for drop_down in &drop_downs {
        seen.0.push(drop_down.is_changed());
    }
}

fn select_index(In(index): In<usize>, mut drop_downs: Query<&mut GridDropDown>) {
    for mut drop_down in &mut drop_downs {
        drop_down.set_if_changed(|drop_down| drop_down.select(index));
    }
}

#[test]
fn set_if_changed_with_the_same_index_leaves_the_drop_down_unchanged_and_a_new_one_marks_it() {
    let mut world = World::new();
    world.init_resource::<SeenChanged>();
    world.spawn(GridDropDown::new("Language", ["a", "b", "c"], 1));
    let record = world.register_system(record_drop_down_changed);
    let select = world.register_system(select_index);
    // The spawn counts as a change; look at it once so later checks start clean.
    world.run_system(record).expect("the system runs");
    world.run_system_with(select, 1).expect("the system runs");
    world.run_system(record).expect("the system runs");
    world.run_system_with(select, 2).expect("the system runs");
    world.run_system(record).expect("the system runs");
    assert_eq!(world.resource::<SeenChanged>().0, [true, false, true]);
}

#[test]
fn setters_report_whether_they_changed_something() {
    let mut drop_down = GridDropDown::new("Language", ["a", "b"], 0);
    assert!(!drop_down.select(0));
    assert!(drop_down.select(1));
    assert!(drop_down.open());
    assert!(!drop_down.open());
    assert!(drop_down.close());
    assert!(!drop_down.set_options(["a", "b"]));
    assert!(drop_down.set_label("Voice"));
    assert!(!drop_down.set_label("Voice"));
}

#[test]
fn setters_from_code_send_nothing_and_keep_the_choice_in_range() {
    let (mut app, _terminal, widget) = drop_down_app();
    if let Some(mut drop_down) = app.world_mut().get_mut::<GridDropDown>(widget) {
        drop_down.select(2);
        drop_down.set_options(["One", "Two"]);
    }
    app.update();
    assert_eq!(selected(&app, widget), Some(1));
    assert_eq!(
        drop_down(&app, widget).and_then(GridDropDown::selected_text),
        Some("Two")
    );
    assert!(changes(&app).is_empty());
}

#[test]
fn the_label_is_a_part_that_shows_the_text_of_the_drop_down() {
    let (app, _terminal, widget) = drop_down_app();
    let parts = app.world().get::<Parts>(widget);
    let texts: Vec<&str> = parts
        .into_iter()
        .flat_map(|parts| parts.iter())
        .filter_map(|part| app.world().get::<GridLabel>(part).map(GridLabel::text))
        .collect();
    assert_eq!(texts, ["Language"]);
}

#[test]
fn the_skin_and_the_builders_work_from_outside_the_crate() {
    let skin = DropDownSkin::default()
        .with_arrows('v', '^')
        .with_frame(LineStyle::Rounded)
        .with_selection_mark('>')
        .with_scroll_marks('-', '+')
        .with_list_scrollbar(false)
        .with_label_width(10)
        .with_padding(2)
        .with_highlight_paint(CellPaint::new(Color::BLACK, Color::WHITE))
        .with_paint(
            WidgetLook::Focused,
            CellPaint::new(Color::WHITE, Color::BLACK),
        );
    assert_eq!(skin.closed_arrow(), 'v');
    assert_eq!(skin.open_arrow(), '^');
    assert_eq!(skin.frame(), LineStyle::Rounded);
    assert!(!skin.list_scrollbar());
    assert_eq!(skin.label_width(), Some(10));
    assert_eq!(skin.padding(), 2);
    assert!(skin.highlight_paint().is_some());
    assert!(skin.paints().own_paint(WidgetLook::Focused).is_some());

    let widget = GridDropDown::new("Quality", ["Low", "High"], 1)
        .with_label_width(8)
        .with_maximum_visible_rows(5)
        .with_open_direction(OpenDirection::Up);
    assert_eq!(widget.label_width(), Some(8));
    assert_eq!(widget.maximum_visible_rows(), 5);
    assert_eq!(widget.open_direction(), OpenDirection::Up);
    assert_eq!(widget.selected_text(), Some("High"));
}

/// An app with a drop-down of 20 options that shows 5, focused and open, with its list part.
fn long_list_app() -> (App, Entity) {
    let (app, widget, _) = long_list_app_with(DropDownSkin::default());
    let Some(list) = list_part(&app, widget) else {
        panic!("the open drop-down has a list part");
    };
    (app, list)
}

/// The same app with `skin` on the drop-down; also returns the drop-down and its list.
fn long_list_app_with(skin: DropDownSkin) -> (App, Entity, Entity) {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, HeadlessTerminalPlugin, AsciibevyUiPlugin));
    let terminal = app
        .world_mut()
        .spawn(Terminal::new(UVec2::new(40, 12), GridFont::SAIKSISTT_8X16))
        .id();
    let widget = app
        .world_mut()
        .spawn((
            GridDropDown::new(
                "Voice",
                (0..20).map(|number| format!("Option {number:02}")),
                0,
            )
            .with_maximum_visible_rows(5),
            skin,
            Panel::new(CellRectangle::new(2, 3, 30, 1)),
            ChildOf(terminal),
        ))
        .id();
    for _ in 0..6 {
        app.update();
    }
    app.world_mut().resource_mut::<Focus>().set(widget);
    app.update();
    press(&mut app, KeyCode::Enter, Key::Enter);
    for _ in 0..3 {
        app.update();
    }
    let Some(list) = list_part(&app, widget) else {
        panic!("the open drop-down has a list part");
    };
    (app, widget, list)
}

/// The cells of one grid row of the list, as text.
fn list_row(app: &App, list: Entity, row: i32) -> String {
    let grid = app.world().get::<TerminalGrid>(list);
    (0..15)
        .filter_map(|column| grid.and_then(|grid| grid.get(IVec2::new(column, row))))
        .map(Cell::glyph)
        .collect()
}

/// The five rows inside the list's frame.
fn window(app: &App, list: Entity) -> Vec<String> {
    (1..=5).map(|row| list_row(app, list, row)).collect()
}

/// The text of the highlighted row (the one with the selection mark), if the window shows it.
fn highlighted(app: &App, list: Entity) -> Option<String> {
    window(app, list)
        .into_iter()
        .find(|row| row.contains('\u{25ba}'))
}

fn scroll_list(app: &mut App, list: Entity, y: f32) {
    app.world_mut().trigger(CellScrolled {
        layer: list,
        cell: IVec2::new(2, 2),
        pointer: PointerId::Mouse,
        unit: MouseScrollUnit::Line,
        x: 0.0,
        y,
    });
    app.update();
}

const UP_MARK: char = '\u{25b2}';
const DOWN_MARK: char = '\u{25bc}';

#[test]
fn the_scroll_marks_show_only_when_rows_are_hidden_above_or_below() {
    let (mut app, widget, list) =
        long_list_app_with(DropDownSkin::default().with_list_scrollbar(false));
    // With the marks back, there is no scrollbar part.
    assert!(part_with::<GridScrollbar>(&app, widget).is_none());
    let rows = window(&app, list);
    assert!(rows[0].contains("Option 00"), "{rows:?}");
    assert!(!rows[0].contains(UP_MARK));
    assert!(rows[4].contains(DOWN_MARK));
    press(&mut app, KeyCode::End, Key::End);
    let rows = window(&app, list);
    assert!(rows[0].contains(UP_MARK));
    assert!(!rows[4].contains(DOWN_MARK));
}

fn bar_of(app: &App, widget: Entity) -> Entity {
    let Some(bar) = part_with::<GridScrollbar>(app, widget) else {
        panic!("the open list has a scrollbar part");
    };
    bar
}

fn bar_position(app: &App, bar: Entity) -> Option<usize> {
    app.world()
        .get::<GridScrollbar>(bar)
        .map(GridScrollbar::position)
}

#[test]
fn a_list_with_hidden_rows_has_a_scrollbar_instead_of_marks() {
    let (app, widget, list) = long_list_app_with(DropDownSkin::default());
    let bar = bar_of(&app, widget);
    let state = app.world().get::<GridScrollbar>(bar);
    assert_eq!(state.map(GridScrollbar::total), Some(20));
    assert_eq!(state.map(GridScrollbar::visible), Some(5));
    assert!(app.world().get::<Focusable>(bar).is_none());
    let rows = window(&app, list);
    assert!(!rows[4].contains(DOWN_MARK), "{rows:?}");
}

#[test]
fn the_bar_uses_the_glyphs_of_the_drop_down_skin() {
    let (app, widget, _list) = long_list_app_with(DropDownSkin::default());
    let bar = bar_of(&app, widget);
    let skin = app.world().get::<ScrollbarSkin>(bar);
    assert_eq!(skin.map(ScrollbarSkin::track), Some('\u{2502}'));
    assert_eq!(skin.map(ScrollbarSkin::thumb), Some('\u{2503}'));
    let (custom_app, custom_widget, _custom_list) =
        long_list_app_with(DropDownSkin::default().with_list_scrollbar_glyphs('.', '#'));
    let custom_bar = bar_of(&custom_app, custom_widget);
    let custom_skin = custom_app.world().get::<ScrollbarSkin>(custom_bar);
    assert_eq!(custom_skin.map(ScrollbarSkin::track), Some('.'));
    assert_eq!(custom_skin.map(ScrollbarSkin::thumb), Some('#'));
}

#[test]
fn a_list_with_no_hidden_rows_has_no_scrollbar() {
    let (mut app, _terminal, widget) = drop_down_app();
    press(&mut app, KeyCode::Enter, Key::Enter);
    for _ in 0..3 {
        app.update();
    }
    assert!(is_open(&app, widget));
    assert!(part_with::<GridScrollbar>(&app, widget).is_none());
    assert_eq!(part_count(&app, widget), 3);
}

#[test]
fn keys_and_the_wheel_on_the_list_move_the_bar() {
    let (mut app, widget, list) = long_list_app_with(DropDownSkin::default());
    let bar = bar_of(&app, widget);
    press(&mut app, KeyCode::End, Key::End);
    assert_eq!(bar_position(&app, bar), Some(15));
    press(&mut app, KeyCode::Home, Key::Home);
    assert_eq!(bar_position(&app, bar), Some(0));
    scroll_list(&mut app, list, -2.0);
    assert_eq!(bar_position(&app, bar), Some(6));
}

#[test]
fn a_change_from_the_bar_scrolls_the_list_and_keeps_the_highlight_and_the_choice() {
    let (mut app, widget, list) = long_list_app_with(DropDownSkin::default());
    let bar = bar_of(&app, widget);
    app.init_resource::<Changes>().add_observer(
        |changed: On<ValueChanged<usize>>, mut log: ResMut<Changes>| {
            log.0.push((changed.widget, changed.value));
        },
    );
    app.world_mut().trigger(ValueChanged {
        widget: bar,
        value: 7usize,
    });
    app.update();
    let rows = window(&app, list);
    assert!(rows[0].contains("Option 07"), "{rows:?}");
    assert!(highlighted(&app, list).is_none());
    assert_eq!(selected(&app, widget), Some(0));
    assert!(is_open(&app, widget));
    // The drop-down's own hop never sees a choice that was not made.
    assert_eq!(changes(&app), [(bar, 7)]);
}

#[test]
fn a_press_on_the_bar_focuses_the_drop_down_and_keeps_the_list_open() {
    let (mut app, widget, _list) = long_list_app_with(DropDownSkin::default());
    let bar = bar_of(&app, widget);
    press_cell(&mut app, bar, IVec2::new(0, 1));
    assert!(is_open(&app, widget));
    assert_eq!(app.world().resource::<Focus>().current(), Some(widget));
}

#[test]
fn closing_and_opening_again_leaves_one_bar_and_closing_removes_it() {
    let (mut app, widget, _list) = long_list_app_with(DropDownSkin::default());
    assert_eq!(part_count(&app, widget), 4);
    press(&mut app, KeyCode::Escape, Key::Escape);
    app.update();
    app.update();
    assert_eq!(part_count(&app, widget), 2);
    press(&mut app, KeyCode::Enter, Key::Enter);
    for _ in 0..3 {
        app.update();
    }
    assert_eq!(part_count(&app, widget), 4);
}

#[test]
fn down_past_the_last_visible_row_scrolls_the_window() {
    let (mut app, list) = long_list_app();
    for _ in 0..5 {
        press(&mut app, KeyCode::ArrowDown, Key::ArrowDown);
    }
    let rows = window(&app, list);
    assert!(rows[0].contains("Option 01"), "{rows:?}");
    assert!(rows[4].contains("Option 05"), "{rows:?}");
    assert!(highlighted(&app, list).is_some_and(|row| row.contains("Option 05")));
}

#[test]
fn page_down_and_page_up_move_the_highlight_by_a_page() {
    let (mut app, list) = long_list_app();
    press(&mut app, KeyCode::PageDown, Key::PageDown);
    assert!(highlighted(&app, list).is_some_and(|row| row.contains("Option 05")));
    press(&mut app, KeyCode::PageDown, Key::PageDown);
    assert!(highlighted(&app, list).is_some_and(|row| row.contains("Option 10")));
    press(&mut app, KeyCode::PageUp, Key::PageUp);
    assert!(highlighted(&app, list).is_some_and(|row| row.contains("Option 05")));
    press(&mut app, KeyCode::PageUp, Key::PageUp);
    assert!(highlighted(&app, list).is_some_and(|row| row.contains("Option 00")));
}

#[test]
fn home_and_end_jump_to_the_ends_and_scroll() {
    let (mut app, list) = long_list_app();
    press(&mut app, KeyCode::End, Key::End);
    let rows = window(&app, list);
    assert!(rows[0].contains("Option 15"), "{rows:?}");
    assert!(rows[4].contains("Option 19"), "{rows:?}");
    assert!(highlighted(&app, list).is_some_and(|row| row.contains("Option 19")));
    press(&mut app, KeyCode::Home, Key::Home);
    let rows = window(&app, list);
    assert!(rows[0].contains("Option 00"), "{rows:?}");
    assert!(highlighted(&app, list).is_some_and(|row| row.contains("Option 00")));
}

#[test]
fn after_a_wheel_scroll_the_highlight_is_on_the_row_under_the_pointer() {
    let (mut app, list) = long_list_app();
    // The pointer rests on grid row 2, the second option row of the window.
    scroll_list(&mut app, list, -2.0);
    let rows = window(&app, list);
    assert!(rows[0].contains("Option 06"), "{rows:?}");
    assert!(
        highlighted(&app, list).is_some_and(|row| row.contains("Option 07")),
        "{rows:?}"
    );
}

#[test]
fn the_mouse_wheel_scrolls_the_list_by_the_wheel_rows_and_stops_at_the_ends() {
    let (mut app, list) = long_list_app();
    // Positive is a wheel turned away from the user: up. One notch is 3 rows.
    scroll_list(&mut app, list, 1.0);
    assert!(window(&app, list)[0].contains("Option 00"));
    scroll_list(&mut app, list, -1.0);
    assert!(window(&app, list)[0].contains("Option 03"));
    scroll_list(&mut app, list, 1.0);
    assert!(window(&app, list)[0].contains("Option 00"));
    for _ in 0..30 {
        scroll_list(&mut app, list, -1.0);
    }
    let rows = window(&app, list);
    assert!(rows[0].contains("Option 15"), "{rows:?}");
    assert!(rows[4].contains("Option 19"), "{rows:?}");
}
