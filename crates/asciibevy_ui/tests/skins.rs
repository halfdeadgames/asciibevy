//! The skin pattern as a caller outside the crate uses it: builders, a custom skin type, the
//! `SkinQuery` helper, `labeled_row`, and compound parts. Public API only.

use asciibevy_ui::prelude::*;
use bevy::prelude::*;

/// A custom widget writer's own skin (caller task U5).
#[derive(Component, Clone, Debug, Default, PartialEq)]
struct MinimapSkin {
    wall: char,
}

impl MinimapSkin {
    fn with_wall(mut self, wall: char) -> Self {
        self.wall = wall;
        self
    }
}

#[derive(Component)]
struct Minimap;

#[derive(Resource, Default)]
struct DrawnWalls(Vec<(Entity, char)>);

fn draw_minimap(
    skins: SkinQuery<MinimapSkin>,
    minimaps: Query<Entity, With<Minimap>>,
    mut drawn: ResMut<DrawnWalls>,
) -> Result {
    for entity in &minimaps {
        if skins.is_changed(entity) {
            drawn.0.push((entity, skins.require(entity)?.wall));
        }
    }
    Ok(())
}

fn app() -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, HeadlessTerminalPlugin, AsciibevyUiPlugin))
        .init_resource::<DrawnWalls>()
        .insert_default_skin(MinimapSkin::default().with_wall('#'))
        .add_systems(Update, draw_minimap.after(WidgetLookSystems));
    app
}

#[test]
fn a_custom_skin_follows_the_component_then_the_resource() {
    let mut app = app();
    let plain = app.world_mut().spawn(Minimap).id();
    let own = app
        .world_mut()
        .spawn((Minimap, MinimapSkin::default().with_wall('@')))
        .id();
    app.update();
    let drawn = &app.world().resource::<DrawnWalls>().0;
    assert!(drawn.contains(&(plain, '#')));
    assert!(drawn.contains(&(own, '@')));
}

#[test]
fn the_library_skins_are_built_with_builders() {
    let skin = LabelSkin::default()
        .with_alignment(TextAlignment::Right)
        .with_label_width(8)
        .with_paint(
            WidgetLook::Focused,
            CellPaint::new(Color::WHITE, Color::BLACK),
        );
    assert_eq!(skin.alignment(), TextAlignment::Right);
    assert_eq!(skin.label_width(), Some(8));
    let theme = WidgetTheme::default();
    assert_eq!(
        skin.paints().resolve(WidgetLook::Normal, &theme),
        theme.normal
    );
    assert_ne!(
        skin.paints().resolve(WidgetLook::Focused, &theme),
        theme.focused
    );
}

#[test]
fn a_label_and_its_layout_helper_work_from_outside_the_crate() {
    let mut app = app();
    let label = app
        .world_mut()
        .spawn((
            GridLabel::new("Volume").with_alignment(TextAlignment::Center),
            CustomDrawn,
        ))
        .id();
    app.update();
    let text = app.world().get::<GridLabel>(label).map(GridLabel::text);
    assert_eq!(text, Some("Volume"));
    assert!(app.world().get::<WrappedText>(label).is_none());
    let row = labeled_row(CellRectangle::new(0, 0, 30, 1), skin_width());
    assert_eq!(row.label.width, 10);
    assert_eq!(row.control.width, 20);
}

fn skin_width() -> Option<u32> {
    LabelSkin::default().with_label_width(10).label_width()
}

/// The pattern task B copies for its `ButtonPressed`: an event that bubbles along `PartOf`.
#[derive(EntityEvent, Clone, Debug)]
#[entity_event(propagate = &'static PartOf, auto_propagate)]
struct ButtonPressed {
    #[event_target]
    widget: Entity,
}

#[derive(Resource, Default)]
struct Pressed(Vec<Entity>);

#[test]
fn a_button_event_with_the_same_pattern_bubbles_and_can_be_filtered_with_is_original() {
    let mut app = app();
    app.init_resource::<Pressed>();
    let compound = app.world_mut().spawn_empty().id();
    let part = app.world_mut().spawn(PartOf(compound)).id();
    app.add_observer(|pressed: On<ButtonPressed>, mut log: ResMut<Pressed>| {
        if pressed.is_original() {
            log.0.push(pressed.widget);
        }
    });
    let at_compound = app.world_mut().spawn(()).id();
    app.world_mut().entity_mut(compound).observe(
        move |_pressed: On<ButtonPressed>, mut commands: Commands| {
            commands.entity(at_compound).despawn();
        },
    );
    app.world_mut().trigger(ButtonPressed { widget: part });
    app.update();
    assert_eq!(app.world().resource::<Pressed>().0, [part]);
    assert!(app.world().get_entity(at_compound).is_err());
}

#[derive(Resource, Default)]
struct Draws(u32);

/// The drawing the docs show: in `CustomDrawSystems`, on `Changed<NeedsRedraw>`.
fn draw_custom_label(
    mut labels: Query<(&GridLabel, GridWriter), Changed<NeedsRedraw>>,
    mut draws: ResMut<Draws>,
) {
    for (label, mut grid) in &mut labels {
        let area = CellRectangle::new(0, 0, grid.width(), 1);
        grid.write_row(
            area,
            0,
            label.text(),
            CellPaint::new(Color::WHITE, Color::BLACK),
        );
        draws.0 += 1;
    }
}

/// An app with a terminal, one `CustomDrawn` label on a panel layer, and several frames run.
fn drawn_label_app() -> (App, Entity) {
    let mut app = app();
    app.init_resource::<Draws>()
        .add_systems(PostUpdate, draw_custom_label.in_set(CustomDrawSystems));
    let terminal = app
        .world_mut()
        .spawn(Terminal::new(UVec2::new(30, 5), GridFont::SAIKSISTT_8X16))
        .id();
    let label = app
        .world_mut()
        .spawn((
            GridLabel::new("Volume"),
            CustomDrawn,
            WidgetLook::Normal,
            Panel::new(CellRectangle::new(1, 1, 10, 1)),
            ChildOf(terminal),
        ))
        .id();
    for _ in 0..6 {
        app.update();
    }
    (app, label)
}

fn shown_text(app: &App, label: Entity) -> String {
    let grid = app.world().get::<TerminalGrid>(label);
    (0..6)
        .filter_map(|column| grid.and_then(|grid| grid.get(IVec2::new(column, 0))))
        .map(Cell::glyph)
        .collect()
}

fn draws(app: &App) -> u32 {
    app.world().resource::<Draws>().0
}

#[test]
fn a_custom_drawn_label_shows_its_characters_after_several_frames_a_panel_change_and_a_resize() {
    let (mut app, label) = drawn_label_app();
    assert_eq!(shown_text(&app, label), "Volume");
    let before_panel_change = draws(&app);
    app.world_mut()
        .entity_mut(label)
        .insert(Panel::new(CellRectangle::new(2, 2, 10, 1)));
    for _ in 0..2 {
        app.update();
    }
    assert!(draws(&app) > before_panel_change);
    let before_resize = draws(&app);
    app.world_mut()
        .entity_mut(label)
        .insert(Panel::new(CellRectangle::new(2, 2, 14, 2)));
    for _ in 0..2 {
        app.update();
    }
    assert!(draws(&app) > before_resize);
    assert_eq!(shown_text(&app, label), "Volume");
}

/// Draws one character at the top-left cell inside the panel's frame.
fn draw_in_the_content_area(mut labels: Query<(GridWriter, &Panel), Changed<NeedsRedraw>>) {
    for (mut grid, panel) in &mut labels {
        let content = panel.content_area(grid.area());
        grid.set(
            IVec2::new(content.x, content.y),
            Cell::new('X', Color::WHITE, Color::BLACK),
        );
    }
}

#[test]
fn custom_drawing_inside_a_framed_panel_survives_and_the_frame_stays() {
    let mut app = app();
    app.add_systems(
        PostUpdate,
        draw_in_the_content_area.in_set(CustomDrawSystems),
    );
    let terminal = app
        .world_mut()
        .spawn(Terminal::new(UVec2::new(30, 8), GridFont::SAIKSISTT_8X16))
        .id();
    let label = app
        .world_mut()
        .spawn((
            GridLabel::new("Volume"),
            CustomDrawn,
            Panel::new(CellRectangle::new(1, 1, 10, 3)).with_frame(LineStyle::Single),
            ChildOf(terminal),
        ))
        .id();
    let glyph_at = |app: &App, position: IVec2| {
        app.world()
            .get::<TerminalGrid>(label)
            .and_then(|grid| grid.get(position))
            .map(Cell::glyph)
    };
    let both_stay = |app: &App| {
        assert_eq!(glyph_at(app, IVec2::new(1, 1)), Some('X'));
        assert_eq!(glyph_at(app, IVec2::ZERO), Some('┌'));
    };
    for _ in 0..6 {
        app.update();
    }
    both_stay(&app);
    for rectangle in [
        CellRectangle::new(2, 2, 12, 3),
        CellRectangle::new(2, 2, 14, 4),
    ] {
        app.world_mut()
            .entity_mut(label)
            .insert(Panel::new(rectangle).with_frame(LineStyle::Single));
        for _ in 0..3 {
            app.update();
            both_stay(&app);
        }
    }
}

#[test]
fn a_still_label_is_not_redrawn_every_frame() {
    let (mut app, _label) = drawn_label_app();
    let settled = draws(&app);
    for _ in 0..3 {
        app.update();
    }
    assert_eq!(draws(&app), settled);
}

#[test]
fn no_redraw_is_requested_while_the_grid_is_unsized() {
    // No terminal: nothing sizes the panel layer, so its grid stays empty.
    let mut app = app();
    app.init_resource::<Draws>()
        .add_systems(PostUpdate, draw_custom_label.in_set(CustomDrawSystems));
    let label = app
        .world_mut()
        .spawn((
            GridLabel::new("Volume"),
            CustomDrawn,
            Panel::new(CellRectangle::new(1, 1, 10, 1)),
        ))
        .id();
    for _ in 0..4 {
        app.update();
    }
    assert!(app.world().get::<NeedsRedraw>(label).is_none());
    assert_eq!(draws(&app), 0);
}

#[test]
fn a_skin_change_and_a_look_change_each_request_a_redraw() {
    let (mut app, label) = drawn_label_app();
    let settled = draws(&app);
    app.world_mut().resource_mut::<DefaultSkin<LabelSkin>>().0 =
        LabelSkin::default().with_alignment(TextAlignment::Right);
    app.update();
    let after_skin = draws(&app);
    assert!(after_skin > settled);
    app.world_mut()
        .entity_mut(label)
        .insert(WidgetLook::Hovered);
    app.update();
    assert!(draws(&app) > after_skin);
}

#[test]
fn needs_redraw_goes_away_with_custom_drawn() {
    let (mut app, label) = drawn_label_app();
    assert!(app.world().get::<NeedsRedraw>(label).is_some());
    app.world_mut().entity_mut(label).remove::<CustomDrawn>();
    app.update();
    assert!(app.world().get::<NeedsRedraw>(label).is_none());
}

#[derive(Resource, Default)]
struct Heard(Vec<(Entity, Entity)>);

#[test]
fn a_compound_hears_which_part_changed() {
    let mut app = app();
    app.init_resource::<Heard>();
    let compound = app.world_mut().spawn_empty().id();
    let part = app.world_mut().spawn(PartOf(compound)).id();
    app.world_mut().entity_mut(compound).observe(
        |changed: On<ValueChanged<bool>>, mut heard: ResMut<Heard>| {
            heard
                .0
                .push((changed.widget, changed.original_event_target()));
        },
    );
    app.world_mut().trigger(ValueChanged {
        widget: part,
        value: true,
    });
    app.update();
    assert_eq!(app.world().resource::<Heard>().0, [(compound, part)]);
    assert!(app.world().get::<Parts>(compound).is_some());
}

#[cfg(feature = "save_state")]
mod savestate {
    use asciibevy::save_state::{SaveStatePlugin, Saved, load_from_string, save_to_string};

    use super::*;

    #[derive(Resource, Default)]
    struct Hops(Vec<Entity>);

    #[test]
    fn a_saved_compound_keeps_its_parts_events_and_linked_despawn_after_a_load() {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            SaveStatePlugin,
            HeadlessTerminalPlugin,
            AsciibevyUiPlugin,
        ))
        .init_resource::<Hops>()
        .add_observer(|changed: On<ValueChanged<bool>>, mut hops: ResMut<Hops>| {
            hops.0.push(changed.widget);
        });
        let compound = app.world_mut().spawn(Saved).id();
        app.world_mut().spawn((Saved, PartOf(compound)));
        app.world_mut().spawn((Saved, PartOf(compound)));
        app.update();
        let text = save_to_string(app.world_mut()).expect("the compound saves");
        load_from_string(app.world_mut(), &text).expect("the compound loads");
        app.update();

        let mut parts = app.world_mut().query::<(Entity, &PartOf)>();
        let loaded: Vec<(Entity, Entity)> = parts
            .iter(app.world())
            .map(|(part, part_of)| (part, part_of.compound()))
            .collect();
        assert_eq!(loaded.len(), 2);
        let loaded_compound = loaded[0].1;
        assert_eq!(loaded[1].1, loaded_compound);
        let listed: Vec<Entity> = app
            .world()
            .get::<Parts>(loaded_compound)
            .map(|parts| parts.to_vec())
            .unwrap_or_default();
        assert_eq!(listed.len(), 2);
        assert!(loaded.iter().all(|(part, _)| listed.contains(part)));

        let first_part = loaded[0].0;
        app.world_mut().trigger(ValueChanged {
            widget: first_part,
            value: true,
        });
        app.update();
        assert_eq!(
            app.world().resource::<Hops>().0,
            [first_part, loaded_compound]
        );

        app.world_mut().despawn(loaded_compound);
        assert!(app.world().get_entity(first_part).is_err());
        assert!(app.world().get_entity(loaded[1].0).is_err());
    }
}
