//! Small pieces that the labeled widgets (checkbox and text field) share: the label part they keep
//! beside their control, the size they last drew for, and the savestate marker of their parts.

use asciibevy::prelude::*;
use bevy::prelude::*;

use crate::{focus::WidgetDisabled, label::GridLabel, parts::Parts};

/// The size of the grid a built-in drawing system last drew for. A panel layer's grid is sized in
/// `PostUpdate` once its font has loaded, so a widget must draw again when the size changes, not
/// only when the widget does. Not saved: after a load the widget simply draws once more.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DrawnSize(pub(crate) UVec2);

/// The first part of `parts` for which `is_wanted` is true.
pub(crate) fn find_part(
    parts: Option<&Parts>,
    mut is_wanted: impl FnMut(Entity) -> bool,
) -> Option<Entity> {
    parts?.iter().find(|part| is_wanted(*part))
}

/// Brings the label part up to date: its text and its rectangle. It writes only what differs, so
/// the label and its panel are not marked as changed every frame.
pub(crate) fn update_label_part(
    mut label: Mut<GridLabel>,
    mut panel: Mut<Panel>,
    text: &str,
    rectangle: CellRectangle,
) {
    if label.text() != text {
        label.set_text(text);
    }
    if panel.rectangle() != rectangle {
        panel.set_rectangle(rectangle);
    }
}

/// Makes the label part carry [`WidgetDisabled`] exactly when its widget does, so a disabled
/// widget's label is drawn grayed out too.
pub(crate) fn follow_disabled(
    mut commands: Commands,
    part: Entity,
    part_disabled: bool,
    widget_disabled: bool,
) {
    if part_disabled == widget_disabled {
        return;
    }
    if widget_disabled {
        commands.entity(part).try_insert(WidgetDisabled);
    } else {
        commands.entity(part).try_remove::<WidgetDisabled>();
    }
}

/// Hides the part exactly when its widget is hidden. A part is a sibling layer of its widget, so
/// it would otherwise stay on screen when only the widget is hidden.
pub(crate) fn follow_visibility(mut visibility: Mut<Visibility>, widget_hidden: bool) {
    visibility.set_if_neq(if widget_hidden {
        Visibility::Hidden
    } else {
        Visibility::Inherited
    });
}

/// Whether a widget's own `Visibility` is `Hidden`.
pub(crate) fn is_hidden(visibility: Option<&Visibility>) -> bool {
    matches!(visibility, Some(Visibility::Hidden))
}

/// Gives the parts of a saved widget the `Saved` marker as well, so a savestate keeps them and the
/// links between them and the widget (`PartOf` and `Parts`), and a load brings them back without
/// building new ones. A saved stack does the same for its layers at the end of each frame; this
/// covers a widget that is saved by itself.
#[cfg(feature = "save_state")]
type UnsavedPartFilter = (With<TerminalGrid>, Without<Saved>);

#[cfg(feature = "save_state")]
fn save_parts_of_saved_widgets(
    parts: Query<(Entity, &crate::parts::PartOf), UnsavedPartFilter>,
    saved: Query<(), With<Saved>>,
    mut commands: Commands,
) {
    for (part, part_of) in &parts {
        if saved.contains(part_of.compound()) {
            commands.entity(part).try_insert(Saved);
        }
    }
}

/// Stops the support function from being added twice by two widgets.
#[cfg(feature = "save_state")]
#[derive(Resource)]
struct PartSavingAdded;

/// Registers the system that marks parts of saved widgets as saved. Safe to call once for every
/// labeled widget.
#[cfg(feature = "save_state")]
pub(crate) fn add_part_saving_support(app: &mut App) {
    if !app.world().contains_resource::<PartSavingAdded>() {
        app.insert_resource(PartSavingAdded)
            .add_systems(PostUpdate, save_parts_of_saved_widgets);
    }
}

/// Nothing: without the `save_state` feature nothing is saved.
#[cfg(not(feature = "save_state"))]
pub(crate) fn add_part_saving_support(_app: &mut App) {}
