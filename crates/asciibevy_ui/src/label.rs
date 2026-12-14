//! A text label, and the skin that restyles every label.

use std::collections::HashSet;

use asciibevy::{WrappedTextSystems, prelude::*};
use bevy::{
    ecs::{entity_disabling::Disabled, query::Allow},
    prelude::*,
};

use crate::{
    focus::WidgetDisabled,
    looks::{WidgetLook, WidgetLookSystems, WidgetTheme},
    save_support::SaveStateAppExt,
    skin::{CustomDrawAppExt, CustomDrawn, DefaultSkin, DefaultSkinAppExt, LookPaints, SkinQuery},
};

/// A line or a few lines of text on its own layer. The text may use the markup of
/// [`WrappedText`], such as `[yellow]HP[/]`, and wraps inside the layer's panel.
///
/// Push it with a `Panel`. It is not focusable. It draws in the skin's normal paint, or the
/// disabled paint when it carries [`WidgetDisabled`]. Labeled widgets build one of these for
/// their label, so [`LabelSkin`] restyles all labels.
///
/// Settings win in this order: the label's own setting ([`with_alignment`](Self::with_alignment)),
/// then a [`LabelSkin`] component on the label, then the app-wide skin (the
/// [`DefaultSkin`] resource).
///
/// The label puts a [`WrappedText`] on its entity and fills it, so markup and alignment work. Do
/// not add, edit, or remove that `WrappedText` yourself: the label replaces it whenever anything
/// changes. Add [`CustomDrawn`] to draw the label yourself: the label then removes its
/// `WrappedText`, so nothing of the library clears or draws your layer. Remove `CustomDrawn` and
/// the library takes over again.
///
/// ```ignore
/// commands.entity(terminal).push_layer((
///     GridLabel::new("[yellow]Volume[/]").with_alignment(TextAlignment::Right),
///     Panel::new(CellRectangle::new(2, 4, 12, 1)),
/// ));
/// ```
#[derive(Component, Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(Component, Default)]
pub struct GridLabel {
    text: String,
    #[reflect(default)]
    alignment: Option<TextAlignment>,
}

impl GridLabel {
    /// A label with `text` (markup allowed), aligned as the skin says.
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            alignment: None,
        }
    }

    /// This label aligned `alignment` instead of the skin's alignment.
    #[must_use]
    pub const fn with_alignment(mut self, alignment: TextAlignment) -> Self {
        self.alignment = Some(alignment);
        self
    }

    /// The text, as given (markup not parsed).
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Replaces the text. Sends nothing. Returns whether the text changed. To sync it every frame
    /// without marking the label changed, use [`SetIfChanged`](crate::SetIfChanged):
    ///
    /// ```ignore
    /// label.set_if_changed(|label| label.set_text(format!("HP {hit_points}")));
    /// ```
    pub fn set_text(&mut self, text: impl Into<String>) -> bool {
        let text = text.into();
        if text == self.text {
            return false;
        }
        self.text = text;
        true
    }

    /// The alignment set on this label, or `None` when the skin decides.
    #[must_use]
    pub const fn alignment(&self) -> Option<TextAlignment> {
        self.alignment
    }

    /// Sets the alignment of this label; `None` leaves it to the skin. Returns whether it changed.
    pub fn set_alignment(&mut self, alignment: Option<TextAlignment>) -> bool {
        if alignment == self.alignment {
            return false;
        }
        self.alignment = alignment;
        true
    }
}

/// How labels look: alignment, label width, and a paint for each look. Make it app-wide with
/// `app.insert_default_skin(skin)` (see [`DefaultSkinAppExt`]), or put it on one widget to restyle
/// that widget's label only.
///
/// ```ignore
/// app.insert_default_skin(
///     LabelSkin::default()
///         .with_alignment(TextAlignment::Right)
///         .with_label_width(12)
///         .with_paint(WidgetLook::Normal, CellPaint::new(Color::WHITE, Color::BLACK)),
/// );
/// ```
#[derive(Component, Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(Component, Default)]
pub struct LabelSkin {
    alignment: TextAlignment,
    #[reflect(default)]
    label_width: Option<u32>,
    paints: LookPaints,
}

impl LabelSkin {
    /// This skin aligning lines `alignment`.
    #[must_use]
    pub const fn with_alignment(mut self, alignment: TextAlignment) -> Self {
        self.alignment = alignment;
        self
    }

    /// This skin giving the label part of a labeled widget `cells` columns, instead of half the
    /// row. See [`labeled_row`](crate::labeled_row).
    #[must_use]
    pub const fn with_label_width(mut self, cells: u32) -> Self {
        self.label_width = Some(cells);
        self
    }

    /// This skin painting `look` with `paint`. Other looks keep the [`WidgetTheme`].
    #[must_use]
    pub fn with_paint(mut self, look: WidgetLook, paint: CellPaint) -> Self {
        self.paints = self.paints.with(look, paint);
        self
    }

    /// How lines are aligned.
    #[must_use]
    pub const fn alignment(&self) -> TextAlignment {
        self.alignment
    }

    /// The label width in columns, or `None` for half the row.
    #[must_use]
    pub const fn label_width(&self) -> Option<u32> {
        self.label_width
    }

    /// The paints, with the theme as the fallback through
    /// [`LookPaints::resolve`](crate::LookPaints::resolve).
    #[must_use]
    pub const fn paints(&self) -> &LookPaints {
        &self.paints
    }
}

type LabelQuery<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        Ref<'static, GridLabel>,
        Option<Ref<'static, WidgetDisabled>>,
        Mut<'static, WrappedText>,
    ),
    Without<CustomDrawn>,
>;

/// A new label gets its `WrappedText`, unless the caller draws it or one is already there (after a
/// savestate load, or put there by the caller). `Allow<Disabled>` keeps disabled labels, which
/// savestates also hold, in the query.
fn give_text_to_new_label(
    added: On<Add<GridLabel>>,
    labels: Query<(Has<CustomDrawn>, Has<WrappedText>), Allow<Disabled>>,
    mut commands: Commands,
) {
    // The label can only be gone if another observer despawned it a moment ago.
    let Ok((custom_drawn, has_text)) = labels.get(added.entity) else {
        return;
    };
    if !custom_drawn && !has_text {
        commands
            .entity(added.entity)
            .try_insert(WrappedText::default());
    }
}

/// A label that becomes `CustomDrawn` loses its `WrappedText`, whose drawing would clear the
/// caller's layer. `CustomDrawn` on a widget that is not a label is none of the label's business.
fn take_text_from_custom_drawn_label(
    added: On<Add<CustomDrawn>>,
    labels: Query<(), (With<GridLabel>, Allow<Disabled>)>,
    mut commands: Commands,
) {
    if labels.contains(added.entity) {
        commands.entity(added.entity).try_remove::<WrappedText>();
    }
}

/// A label that stops being `CustomDrawn` gets a fresh `WrappedText`, which the next sync fills.
fn give_text_back_to_label(
    removed: On<Remove<CustomDrawn>>,
    labels: Query<(), (With<GridLabel>, Allow<Disabled>)>,
    mut commands: Commands,
) {
    if labels.contains(removed.entity) {
        commands
            .entity(removed.entity)
            .try_insert(WrappedText::default());
    }
}

/// Copies the label, the skin, and the disabled state into the `WrappedText`, when one of them
/// changed (or the `WrappedText` is new).
fn sync_labels(
    skins: SkinQuery<LabelSkin>,
    theme: Res<WidgetTheme>,
    mut labels: LabelQuery,
    mut enabled_again: RemovedComponents<WidgetDisabled>,
    mut skin_removed: RemovedComponents<LabelSkin>,
) {
    let enabled_again: HashSet<Entity> = enabled_again.read().collect();
    let skin_removed: HashSet<Entity> = skin_removed.read().collect();
    for (entity, label, disabled, mut wrapped) in &mut labels {
        let changed = label.is_changed()
            || wrapped.is_added()
            || skins.is_changed(entity)
            || theme.is_changed()
            || disabled.as_ref().is_some_and(DetectChanges::is_changed)
            || enabled_again.contains(&entity)
            || skin_removed.contains(&entity);
        if !changed {
            continue;
        }
        // One label without a skin must not stop the others from drawing.
        let Some(skin) = skins.get(entity) else {
            warn_once!(
                "A GridLabel has no LabelSkin and no DefaultSkin<LabelSkin> resource exists; \
                 insert one with `app.insert_default_skin(LabelSkin::default())`"
            );
            continue;
        };
        let look = if disabled.is_some() {
            WidgetLook::Disabled
        } else {
            WidgetLook::Normal
        };
        wrapped.set_text(label.text());
        wrapped.set_paint(skin.paints().resolve(look, &theme));
        wrapped.set_rules(WrapRules::fill().aligned(label.alignment().unwrap_or(skin.alignment())));
    }
}

pub(super) fn add_label_support(app: &mut App) {
    app.insert_default_skin(LabelSkin::default())
        .register_type::<GridLabel>()
        .register_type::<LabelSkin>()
        .register_type::<CustomDrawn>()
        .register_type::<DefaultSkin<LabelSkin>>()
        .register_saved_component::<GridLabel>()
        .register_saved_component::<LabelSkin>()
        .register_saved_component::<CustomDrawn>()
        .register_saved_resource::<DefaultSkin<LabelSkin>>()
        .mark_custom_redraw_on::<GridLabel, LabelSkin>()
        .add_observer(give_text_to_new_label)
        .add_observer(take_text_from_custom_drawn_label)
        .add_observer(give_text_back_to_label)
        .add_systems(
            Update,
            sync_labels
                .in_set(LabelSyncSystems)
                .after(WidgetLookSystems)
                .before(WrappedTextSystems::Layout),
        );
}

/// The system that copies every label into its `WrappedText`. A widget that restyles its label
/// part orders itself `.before(LabelSyncSystems)`, so the new style shows in the same frame.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct LabelSyncSystems;

#[cfg(test)]
mod tests {
    use asciibevy::prelude::HeadlessTerminalPlugin;

    use super::*;

    fn label_app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, HeadlessTerminalPlugin));
        // The looks systems run after the focus systems, which read the `Focus` resource.
        crate::focus::add_focus_support(&mut app);
        crate::looks::add_looks_support(&mut app);
        add_label_support(&mut app);
        app.update();
        app
    }

    fn alignment_of(app: &App, label: Entity) -> TextAlignment {
        app.world()
            .get::<WrappedText>(label)
            .map(|wrapped| wrapped.rules().alignment())
            .unwrap_or_default()
    }

    #[test]
    fn a_label_follows_the_default_skin_alignment() {
        let mut app = label_app();
        let label = app.world_mut().spawn(GridLabel::new("HP")).id();
        app.update();
        assert_eq!(alignment_of(&app, label), TextAlignment::Left);
        app.world_mut().resource_mut::<DefaultSkin<LabelSkin>>().0 =
            LabelSkin::default().with_alignment(TextAlignment::Right);
        app.update();
        assert_eq!(alignment_of(&app, label), TextAlignment::Right);
    }

    #[test]
    fn the_label_alignment_beats_the_skin_and_a_component_skin_beats_the_resource() {
        let mut app = label_app();
        let own_label = app
            .world_mut()
            .spawn(GridLabel::new("A").with_alignment(TextAlignment::Center))
            .id();
        let own_skin = app
            .world_mut()
            .spawn((
                GridLabel::new("B"),
                LabelSkin::default().with_alignment(TextAlignment::Right),
            ))
            .id();
        app.update();
        assert_eq!(alignment_of(&app, own_label), TextAlignment::Center);
        assert_eq!(alignment_of(&app, own_skin), TextAlignment::Right);
    }

    fn has_text(app: &App, label: Entity) -> bool {
        app.world().get::<WrappedText>(label).is_some()
    }

    #[test]
    fn a_custom_drawn_label_never_gets_a_wrapped_text_so_nothing_clears_its_layer() {
        let mut app = label_app();
        let label = app
            .world_mut()
            .spawn((
                GridLabel::new("A").with_alignment(TextAlignment::Right),
                CustomDrawn,
                Panel::new(CellRectangle::new(0, 0, 10, 1)),
            ))
            .id();
        for frame in 0..4 {
            if frame == 2 {
                app.world_mut()
                    .entity_mut(label)
                    .insert(Panel::new(CellRectangle::new(1, 1, 12, 1)));
            }
            app.update();
            assert!(!has_text(&app, label), "frame {frame}");
        }
        assert_eq!(
            app.world().get::<GridLabel>(label).map(GridLabel::text),
            Some("A")
        );
    }

    #[test]
    fn adding_and_removing_custom_drawn_takes_and_gives_back_the_text() {
        let mut app = label_app();
        let label = app
            .world_mut()
            .spawn(GridLabel::new("A").with_alignment(TextAlignment::Right))
            .id();
        app.update();
        assert!(has_text(&app, label));
        app.world_mut().entity_mut(label).insert(CustomDrawn);
        app.update();
        assert!(!has_text(&app, label));
        app.world_mut().entity_mut(label).remove::<CustomDrawn>();
        app.update();
        assert!(has_text(&app, label));
        assert_eq!(alignment_of(&app, label), TextAlignment::Right);
    }

    #[test]
    fn custom_drawn_on_something_that_is_not_a_label_keeps_its_wrapped_text() {
        let mut app = label_app();
        let other = app
            .world_mut()
            .spawn((WrappedText::default(), CustomDrawn))
            .id();
        app.update();
        assert!(has_text(&app, other));
    }

    #[test]
    fn removing_a_label_skin_component_redraws_with_the_default_skin() {
        let mut app = label_app();
        let label = app
            .world_mut()
            .spawn((
                GridLabel::new("A"),
                LabelSkin::default().with_alignment(TextAlignment::Right),
            ))
            .id();
        app.update();
        assert_eq!(alignment_of(&app, label), TextAlignment::Right);
        app.world_mut().entity_mut(label).remove::<LabelSkin>();
        app.update();
        assert_eq!(alignment_of(&app, label), TextAlignment::Left);
    }

    #[test]
    fn a_label_without_any_skin_does_not_stop_the_others() {
        let mut app = label_app();
        let own = app
            .world_mut()
            .spawn((
                GridLabel::new("A"),
                LabelSkin::default().with_alignment(TextAlignment::Right),
            ))
            .id();
        app.world_mut().remove_resource::<DefaultSkin<LabelSkin>>();
        let bare = app.world_mut().spawn(GridLabel::new("B")).id();
        app.update();
        assert_eq!(alignment_of(&app, own), TextAlignment::Right);
        assert!(has_text(&app, bare));
    }

    #[test]
    fn a_disabled_entity_label_still_gets_its_text_and_nothing_panics() {
        let mut app = label_app();
        let label = app.world_mut().spawn((GridLabel::new("A"), Disabled)).id();
        app.update();
        assert!(has_text(&app, label));
        app.world_mut().entity_mut(label).insert(CustomDrawn);
        app.update();
        assert!(!has_text(&app, label));
        app.world_mut().entity_mut(label).remove::<CustomDrawn>();
        app.update();
        assert!(has_text(&app, label));
    }

    #[test]
    fn a_label_spawned_with_a_wrapped_text_keeps_it() {
        let mut app = label_app();
        let label = app
            .world_mut()
            .spawn((WrappedText::default(), GridLabel::new("A")))
            .id();
        app.update();
        assert!(has_text(&app, label));
    }

    #[test]
    fn set_text_changes_the_getter() {
        let mut label = GridLabel::new("A");
        label.set_text("B");
        assert_eq!(label.text(), "B");
    }
}
