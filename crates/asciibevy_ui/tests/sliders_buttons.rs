//! Sliders and buttons as a caller outside the crate builds them: constructors, builders, skins,
//! and the events. Public API only.

use asciibevy_ui::prelude::*;
use bevy::prelude::*;

#[test]
fn a_slider_is_built_with_builders_and_read_with_getters() {
    let mut slider = GridSlider::new("Pitch", 0.0..=200.0, 120.0)
        .with_step(1.0)
        .with_snap_points([100.0, 0.0])
        .with_label_width(8)
        .with_readout_decimals(1);
    assert_eq!(slider.snap_points(), [0.0, 100.0]);
    assert_eq!(slider.label_width(), Some(8));
    assert_eq!(slider.readout(), "120.0");
    slider.set_value(300.0);
    assert!((slider.value() - 200.0).abs() < f32::EPSILON);
    assert!(!slider.is_dragging());
}

#[test]
fn skins_are_built_with_builders() {
    let slider_skin = SliderSkin::default()
        .with_handle('♦')
        .with_snap_pull(1.5)
        .with_handle_paint(WidgetLook::Focused, CellPaint::foreground(Color::WHITE));
    assert_eq!(slider_skin.handle(), '♦');
    assert!(
        slider_skin
            .handle_paints()
            .own_paint(WidgetLook::Focused)
            .is_some()
    );
    let button_skin = ButtonSkin::default()
        .with_corners('╔', '╗', '╚', '╝')
        .with_edges('═', '║')
        .with_brackets('<', '>');
    assert_eq!(button_skin.top_left(), '╔');
    assert_eq!(button_skin.bracket_right(), '>');
}

#[test]
fn a_button_press_bubbles_along_part_of_and_a_compound_can_stop_it() {
    let mut app = App::new();
    app.init_resource::<Heard>();
    let compound = app.world_mut().spawn_empty().id();
    let part = app.world_mut().spawn(PartOf(compound)).id();
    app.add_observer(|pressed: On<ButtonPressed>, mut heard: ResMut<Heard>| {
        if pressed.is_original() {
            heard.0.push(pressed.widget);
        }
    });
    app.world_mut().entity_mut(compound).observe(
        |mut pressed: On<ButtonPressed>, mut heard: ResMut<Heard>| {
            heard.1 += 1;
            pressed.propagate(false);
        },
    );
    app.world_mut().trigger(ButtonPressed { widget: part });
    app.update();
    assert_eq!(app.world().resource::<Heard>().0, [part]);
    assert_eq!(app.world().resource::<Heard>().1, 1);
}

#[derive(Resource, Default)]
struct Heard(Vec<Entity>, u32);

#[test]
fn buttons_are_built_with_getters() {
    let mut button = GridButton::new("Reset");
    button.set_label("Again");
    assert_eq!(button.label(), "Again");
}
