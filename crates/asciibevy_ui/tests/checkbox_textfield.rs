//! The checkbox and the text field as a caller outside the crate uses them: builders, skins,
//! getters and setters, and the events. Public API only.

use asciibevy_ui::prelude::*;
use bevy::{
    input::{
        ButtonState,
        keyboard::{Key, KeyboardInput},
    },
    picking::pointer::{PointerButton, PointerId},
    prelude::*,
};

#[derive(Resource, Default)]
struct Log {
    flags: Vec<bool>,
    texts: Vec<String>,
}

fn app() -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, HeadlessTerminalPlugin, AsciibevyUiPlugin))
        .init_resource::<Log>()
        .add_observer(|changed: On<ValueChanged<bool>>, mut log: ResMut<Log>| {
            if changed.is_original() {
                log.flags.push(changed.value);
            }
        })
        .add_observer(|changed: On<ValueChanged<String>>, mut log: ResMut<Log>| {
            if changed.is_original() {
                log.texts.push(changed.value.clone());
            }
        });
    app.update();
    app
}

fn press(app: &mut App, key_code: KeyCode, logical_key: Key, text: Option<&str>) {
    app.world_mut().write_message(KeyboardInput {
        key_code,
        logical_key,
        state: ButtonState::Pressed,
        text: text.map(Into::into),
        repeat: false,
        window: Entity::PLACEHOLDER,
    });
    app.update();
}

#[test]
fn a_checkbox_toggles_by_key_and_click_and_set_checked_is_silent() {
    let mut app = app();
    let checkbox = app
        .world_mut()
        .spawn(GridCheckbox::new("Sound", false).with_label_width(8))
        .id();
    app.world_mut().resource_mut::<Focus>().set(checkbox);
    app.update();
    press(&mut app, KeyCode::Space, Key::Space, Some(" "));
    app.world_mut().trigger(CellClicked {
        layer: checkbox,
        cell: IVec2::ZERO,
        pointer: PointerId::Mouse,
        button: PointerButton::Primary,
    });
    app.update();
    assert_eq!(app.world().resource::<Log>().flags, [true, false]);
    if let Some(mut component) = app.world_mut().get_mut::<GridCheckbox>(checkbox) {
        component.set_checked(true);
        assert!(component.checked());
        assert_eq!(component.label(), "Sound");
        assert_eq!(component.label_width(), Some(8));
    }
    app.update();
    assert_eq!(app.world().resource::<Log>().flags.len(), 2);
}

#[test]
fn a_text_field_edits_and_sends_the_whole_text() {
    let mut app = app();
    let field = app.world_mut().spawn(GridTextField::new("Name", "Ad")).id();
    app.world_mut().resource_mut::<Focus>().set(field);
    app.update();
    press(
        &mut app,
        KeyCode::KeyA,
        Key::Character("a".into()),
        Some("a"),
    );
    press(&mut app, KeyCode::Backspace, Key::Backspace, None);
    assert_eq!(app.world().resource::<Log>().texts, ["Ada", "Ad"]);
    if let Some(mut component) = app.world_mut().get_mut::<GridTextField>(field) {
        component.set_text("Grace");
        assert_eq!(component.text(), "Grace");
        assert_eq!(component.caret_index(), 5);
    }
    app.update();
    assert_eq!(app.world().resource::<Log>().texts.len(), 2);
}

#[test]
fn the_skins_build_with_builders_and_override_the_default() {
    let checkbox_skin = CheckboxSkin::default()
        .with_checked_mark('X')
        .with_brackets('(', ')')
        .with_paint(
            WidgetLook::Focused,
            CellPaint::new(Color::WHITE, Color::BLACK),
        );
    assert_eq!(checkbox_skin.checked_mark(), 'X');
    assert_eq!(checkbox_skin.brackets(), ('(', ')'));
    let field_skin = TextFieldSkin::default()
        .with_caret_glyph('|')
        .with_blink(false);
    assert_eq!(field_skin.caret_glyph(), '|');
    assert!(!field_skin.blink());

    let mut app = app();
    app.world_mut()
        .spawn((GridCheckbox::new("A", false), checkbox_skin.clone()));
    app.world_mut()
        .spawn((GridTextField::new("B", ""), field_skin));
    app.insert_default_skin(CheckboxSkin::default().with_label_width(4));
    app.update();
    assert_eq!(
        app.world()
            .resource::<DefaultSkin<CheckboxSkin>>()
            .0
            .label_width(),
        Some(4)
    );
}

#[test]
fn label_widths_and_setters_work_from_outside_the_crate() {
    let mut checkbox = GridCheckbox::new("A", false);
    checkbox.set_label_width(Some(6));
    assert_eq!(checkbox.label_width(), Some(6));
    let mut field = GridTextField::new("B", "text").with_label_width(3);
    field.set_label_width(None);
    assert_eq!(field.label_width(), None);
    field.set_text("text");
    assert_eq!(field.caret_index(), 4);
}

#[cfg(feature = "save_state")]
mod savestate {
    use asciibevy::save_state::{SaveStatePlugin, Saved, load_from_string, save_to_string};

    use super::*;

    fn part_count(app: &mut App) -> usize {
        app.world_mut().query::<&PartOf>().iter(app.world()).count()
    }

    #[test]
    fn a_saved_checkbox_and_field_keep_their_parts_after_a_load_without_new_ones() {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            SaveStatePlugin,
            HeadlessTerminalPlugin,
            AsciibevyUiPlugin,
        ));
        let stack = app.world_mut().spawn((GridStack, Saved)).id();
        app.world_mut().spawn((
            GridCheckbox::new("Sound", true),
            Panel::new(CellRectangle::new(0, 0, 20, 1)),
            ChildOf(stack),
            Saved,
        ));
        app.world_mut().spawn((
            GridTextField::new("Name", "Ada"),
            Panel::new(CellRectangle::new(0, 2, 20, 1)),
            ChildOf(stack),
            Saved,
        ));
        for _ in 0..4 {
            app.update();
        }
        // One label for the checkbox, and a label and a caret layer for the field.
        assert_eq!(part_count(&mut app), 3);
        let text = save_to_string(app.world_mut()).expect("the widgets save");
        load_from_string(app.world_mut(), &text).expect("the widgets load");
        for _ in 0..4 {
            app.update();
        }
        assert_eq!(part_count(&mut app), 3);

        let mut checkboxes = app.world_mut().query::<(&GridCheckbox, &Parts)>();
        let loaded: Vec<(bool, usize)> = checkboxes
            .iter(app.world())
            .map(|(checkbox, parts)| (checkbox.checked(), parts.len()))
            .collect();
        assert_eq!(loaded, [(true, 1)]);
        let mut fields = app.world_mut().query::<(&GridTextField, &Parts)>();
        let loaded: Vec<(String, usize)> = fields
            .iter(app.world())
            .map(|(field, parts)| (field.text().to_owned(), parts.len()))
            .collect();
        assert_eq!(loaded, [("Ada".to_owned(), 2)]);
    }
}
