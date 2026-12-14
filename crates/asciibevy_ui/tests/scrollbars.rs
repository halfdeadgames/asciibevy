//! Scrollbars and motion as a caller outside the crate builds them: constructors, builders,
//! getters, silent setters, skins, the theme's motion, and a follower for a widget of the caller's
//! own. Public API only.

use asciibevy_ui::prelude::*;
use bevy::prelude::*;

#[test]
fn a_scrollbar_is_built_with_builders_driven_with_setters_and_read_with_getters() {
    let mut bar = GridScrollbar::vertical(200, 12).with_position(40);
    assert_eq!(bar.position(), 40);
    assert_eq!((bar.total(), bar.visible()), (200, 12));
    assert_eq!(bar.orientation(), ScrollOrientation::Vertical);
    assert_eq!(bar.max_position(), 188);
    assert!(bar.set_lengths(100, 10));
    assert_eq!(bar.position(), 40);
    assert!(bar.set_position(500));
    assert_eq!(bar.position(), 90);
    assert!(!bar.set_position(90));
    assert!(!bar.is_dragging());
    assert_eq!(bar.thumb_cells(12, 1), 1);
    let wide = GridScrollbar::horizontal(140, 60);
    assert_eq!(wide.orientation(), ScrollOrientation::Horizontal);
}

#[test]
fn skins_are_built_with_builders() {
    let skin = ScrollbarSkin::default()
        .with_track('│')
        .with_thumb('▓')
        .with_arrows(true)
        .with_wheel_rows(1)
        .with_track_click(TrackClick::Jump)
        .with_motion(WidgetMotion::spring(3.0, 0.6))
        .with_thumb_paint(WidgetLook::Focused, CellPaint::foreground(Color::WHITE));
    assert_eq!((skin.track(), skin.thumb()), ('│', '▓'));
    assert!(skin.arrows());
    assert_eq!(skin.track_click(), TrackClick::Jump);
    assert_eq!(skin.motion(), Some(WidgetMotion::spring(3.0, 0.6)));
    assert!(skin.thumb_paints().own_paint(WidgetLook::Focused).is_some());
    let slider_skin = SliderSkin::default().with_motion(WidgetMotion::Instant);
    assert_eq!(slider_skin.motion(), Some(WidgetMotion::Instant));
}

#[test]
fn the_theme_carries_the_default_motion_and_a_caller_can_replace_it() {
    let theme = WidgetTheme::default();
    assert_eq!(theme.motion, WidgetMotion::default());
    assert_eq!(theme.motion_or(None), theme.motion);
    assert_eq!(
        theme.motion_or(Some(WidgetMotion::Instant)),
        WidgetMotion::Instant
    );
    let custom = WidgetTheme {
        motion: WidgetMotion::eased(0.3, EaseFunction::CubicInOut),
        ..default()
    };
    assert_ne!(custom.motion, theme.motion);
}

#[test]
fn a_widget_of_the_callers_own_drives_a_glide_with_the_follower() {
    let motion = WidgetMotion::eased(1.0, EaseFunction::Linear);
    let mut needle = MotionFollower::new(0.0);
    needle.aim(10.0, motion);
    assert!(needle.advance(0.5, motion));
    assert!((needle.value() - 5.0).abs() < 1e-4);
    assert!((needle.target() - 10.0).abs() < f32::EPSILON);
    assert!(!needle.advance(0.5, motion));
    assert!((needle.value() - 10.0).abs() < f32::EPSILON);
    needle.snap_to(3.0);
    assert!(!needle.is_moving());
    assert!(needle.velocity().abs() < f32::EPSILON);
}

#[test]
fn a_scrollbar_change_bubbles_along_part_of_to_a_compound() {
    #[derive(Resource, Default)]
    struct Heard(Vec<usize>);

    let mut app = App::new();
    app.init_resource::<Heard>();
    let compound = app.world_mut().spawn_empty().id();
    let part = app.world_mut().spawn(PartOf(compound)).id();
    app.world_mut().entity_mut(compound).observe(
        |changed: On<ValueChanged<usize>>, mut heard: ResMut<Heard>| {
            heard.0.push(changed.value);
        },
    );
    app.world_mut().trigger(ValueChanged {
        widget: part,
        value: 7usize,
    });
    app.update();
    assert_eq!(app.world().resource::<Heard>().0, [7]);
}
