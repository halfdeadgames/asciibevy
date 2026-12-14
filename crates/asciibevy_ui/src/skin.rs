//! The skin pattern: one skin type per widget, an app-wide default, a per-widget override, and the
//! pieces every skin shares.
//!
//! A skin is a plain component (`LabelSkin`, and the skins of the other widgets). Putting it on a
//! widget restyles that widget. The app-wide skin is a [`DefaultSkin`] resource wrapped around the
//! same type. A draw system reads both through [`SkinQuery`]: the component if the widget has one,
//! else the resource.
//!
//! Bevy 0.20 makes every `Resource` a `Component` too, so a skin cannot derive both: the derived
//! `Resource` would add a resource marker to every widget that carries the skin. The wrapper keeps
//! the two roles apart. Make a skin app-wide with `app.insert_default_skin(skin)`
//! ([`DefaultSkinAppExt`]); every skin of the library names this in its first doc lines.
//!
//! A custom widget follows the same pattern for its own skin:
//!
//! ```ignore
//! #[derive(Component, Clone, Default)]
//! pub struct MinimapSkin { pub wall: char, pub floor: char }
//!
//! app.insert_default_skin(MinimapSkin { wall: '#', floor: '.' })
//!     .add_systems(Update, draw_minimap.after(WidgetLookSystems));
//!
//! fn draw_minimap(
//!     skins: SkinQuery<MinimapSkin>,
//!     minimaps: Query<(Entity, Ref<Minimap>, Ref<WidgetLook>, GridWriter), Without<CustomDrawn>>,
//! ) -> Result {
//!     for (entity, minimap, look, mut grid) in &mut minimaps {
//!         if !(minimap.is_changed() || look.is_changed() || skins.is_changed(entity)) {
//!             continue;
//!         }
//!         let skin = skins.require(entity)?;
//!         // Draw with skin.wall and skin.floor.
//!     }
//!     Ok(())
//! }
//! ```

use std::{error::Error, fmt};

use asciibevy::{CellPaint, TerminalSystems, prelude::*};
use bevy::{ecs::system::SystemParam, prelude::*};

use crate::{
    looks::{WidgetLook, WidgetTheme},
    save_support::SaveStateAppExt,
};

/// The app-wide skin of type `S`. A widget without its own `S` component uses this one. Insert it
/// with [`insert_default_skin`](DefaultSkinAppExt::insert_default_skin); the library inserts one
/// for each of its own skins. Change it later through `ResMut<DefaultSkin<S>>`.
///
/// It derives `Reflect` when `S` does. The library registers its own as saved resources, so
/// savestates keep them. For your own skin, call
/// `app.register_type::<DefaultSkin<MinimapSkin>>()` and, with savestates, register it as a saved
/// resource too.
///
/// ```ignore
/// fn make_labels_wide(mut skin: ResMut<DefaultSkin<LabelSkin>>) {
///     skin.0 = LabelSkin::default().with_label_width(20);
/// }
/// ```
#[derive(Resource, Reflect, Clone, Debug, Default)]
#[reflect(Resource)]
pub struct DefaultSkin<S: Component>(pub S);

/// Makes a skin app-wide: `app.insert_default_skin(skin)`. Every skin of the library says so in
/// its first doc lines.
///
/// ```ignore
/// app.insert_default_skin(LabelSkin::default().with_alignment(TextAlignment::Right));
/// app.insert_default_skin(MinimapSkin { wall: '#', floor: '.' });
/// ```
pub trait DefaultSkinAppExt {
    /// Inserts `skin` as the [`DefaultSkin`] of its type, replacing an earlier one.
    fn insert_default_skin<S: Component>(&mut self, skin: S) -> &mut Self;
}

impl DefaultSkinAppExt for App {
    fn insert_default_skin<S: Component>(&mut self, skin: S) -> &mut Self {
        self.insert_resource(DefaultSkin(skin))
    }
}

/// The error of [`SkinQuery::require`]: the widget has no skin component and no [`DefaultSkin`]
/// resource of that type exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkinMissing {
    skin: &'static str,
}

impl SkinMissing {
    /// The type name of the missing skin.
    #[must_use]
    pub const fn skin(&self) -> &'static str {
        self.skin
    }
}

impl fmt::Display for SkinMissing {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "no skin component on the widget and no DefaultSkin resource for {}; \
             insert one with `app.insert_default_skin(..)`",
            self.skin
        )
    }
}

impl Error for SkinMissing {}

/// Reads the skin of a widget in a draw system: the widget's own `S` component if it has one, else
/// the [`DefaultSkin`] resource.
///
/// Draw only when something changed, and let [`is_changed`](Self::is_changed) cover both sources.
/// It does not notice that a widget lost its skin component; insert a new component or touch the
/// resource to redraw then.
///
/// ```ignore
/// fn draw_slider(skins: SkinQuery<SliderSkin>, sliders: Query<(Entity, Ref<GridSlider>)>) -> Result {
///     for (entity, slider) in &sliders {
///         if slider.is_changed() || skins.is_changed(entity) {
///             let skin = skins.require(entity)?;
///         }
///     }
///     Ok(())
/// }
/// ```
#[derive(SystemParam)]
pub struct SkinQuery<'w, 's, S: Component> {
    components: Query<'w, 's, Ref<'static, S>>,
    default: Option<Res<'w, DefaultSkin<S>>>,
}

impl<S: Component> SkinQuery<'_, '_, S> {
    /// The skin for `widget`: its own component, else the app-wide resource, else `None`.
    #[must_use]
    pub fn get(&self, widget: Entity) -> Option<&S> {
        if let Ok(component) = self.components.get(widget) {
            return Some(Ref::into_inner(component));
        }
        self.default.as_deref().map(|default| &default.0)
    }

    /// Like [`get`](Self::get), but a missing skin is an error that a system can return with `?`.
    ///
    /// # Errors
    ///
    /// [`SkinMissing`] when `widget` has no `S` component and no [`DefaultSkin<S>`] resource exists.
    pub fn require(&self, widget: Entity) -> Result<&S, SkinMissing> {
        self.get(widget).ok_or(SkinMissing {
            skin: std::any::type_name::<S>(),
        })
    }

    /// Whether the skin `widget` uses changed since this system last ran: its own component when
    /// it has one, else the resource.
    #[must_use]
    pub fn is_changed(&self, widget: Entity) -> bool {
        match self.components.get(widget) {
            Ok(component) => component.is_changed(),
            Err(_) => self
                .default
                .as_ref()
                .is_some_and(|default| default.is_changed()),
        }
    }
}

/// An optional paint for each [`WidgetLook`]. Every skin holds one. A look without a paint falls
/// back to the [`WidgetTheme`], so a skin only names the looks it changes.
///
/// ```ignore
/// let paints = LookPaints::default()
///     .with(WidgetLook::Focused, CellPaint::new(Color::WHITE, Color::srgb(0.5, 0.1, 0.1)));
/// let paint = paints.resolve(WidgetLook::Normal, &theme); // the theme's normal paint
/// ```
#[derive(Reflect, Clone, Copy, Debug, Default, PartialEq)]
#[reflect(Default)]
pub struct LookPaints {
    #[reflect(default)]
    normal: Option<CellPaint>,
    #[reflect(default)]
    hovered: Option<CellPaint>,
    #[reflect(default)]
    pressed: Option<CellPaint>,
    #[reflect(default)]
    focused: Option<CellPaint>,
    #[reflect(default)]
    disabled: Option<CellPaint>,
}

impl LookPaints {
    /// These paints with `paint` for `look`.
    #[must_use]
    pub fn with(mut self, look: WidgetLook, paint: CellPaint) -> Self {
        *self.slot(look) = Some(paint);
        self
    }

    /// The paint set for `look`, if any.
    #[must_use]
    pub fn own_paint(&self, look: WidgetLook) -> Option<CellPaint> {
        match look {
            WidgetLook::Normal => self.normal,
            WidgetLook::Hovered => self.hovered,
            WidgetLook::Pressed => self.pressed,
            WidgetLook::Focused => self.focused,
            WidgetLook::Disabled => self.disabled,
        }
    }

    /// The paint for `look`: the one set here, else the theme's.
    #[must_use]
    pub fn resolve(&self, look: WidgetLook, theme: &WidgetTheme) -> CellPaint {
        self.own_paint(look).unwrap_or_else(|| theme.paint(look))
    }

    fn slot(&mut self, look: WidgetLook) -> &mut Option<CellPaint> {
        match look {
            WidgetLook::Normal => &mut self.normal,
            WidgetLook::Hovered => &mut self.hovered,
            WidgetLook::Pressed => &mut self.pressed,
            WidgetLook::Focused => &mut self.focused,
            WidgetLook::Disabled => &mut self.disabled,
        }
    }
}

/// Marks a widget whose drawing belongs to the caller. The library's own drawing skips a widget
/// that has it, but the widget still handles keys, focus, pointer, and events, and its state stays
/// readable through its getters. Only the widget it is on is affected.
///
/// ```ignore
/// commands.entity(terminal).push_layer((
///     GridLabel::new("HP"), CustomDrawn, Panel::new(rectangle),
/// ));
/// // Then read `GridLabel::text()` and `WidgetLook` and draw it yourself.
/// ```
///
/// A widget that glides to a new value keeps two numbers: the value, and where it is drawn right
/// now. Draw the glide from the second one: [`GridScrollbar::thumb_start_pixels`] and
/// [`GridSlider::glided_fraction`](crate::GridSlider::glided_fraction). They change every frame of
/// a glide, which also marks a `CustomDrawn` widget for a redraw.
///
/// [`GridScrollbar::thumb_start_pixels`]: crate::GridScrollbar::thumb_start_pixels
///
/// # Drawing it only when needed
///
/// A panel layer's grid is sized in `PostUpdate`, and only once its font has loaded, so cells
/// written too early are lost. Do not work that out yourself: the library puts [`NeedsRedraw`] on
/// a `CustomDrawn` entity once its grid has cells and marks it changed whenever the widget has to
/// be drawn again. Draw in [`CustomDrawSystems`] and ask for `Changed<NeedsRedraw>`:
///
/// ```ignore
/// app.add_systems(PostUpdate, draw_my_label.in_set(CustomDrawSystems));
///
/// fn draw_my_label(mut labels: Query<(&GridLabel, GridWriter), Changed<NeedsRedraw>>) {
///     for (label, mut grid) in &mut labels {
///         // Write the cells of `label.text()` into `grid`.
///     }
/// }
/// ```
///
/// A label that is `CustomDrawn` has no `WrappedText`, so nothing of the library clears its layer.
/// For your own widget, call `app.mark_custom_redraw_on::<MyWidget, MySkin>()` (see
/// [`CustomDrawAppExt`]) so a change of the widget or its skin also marks it. Your drawing in
/// [`CustomDrawSystems`] lands over any engine text (wrapped text) on the layer, in every frame
/// order. A `Panel`'s frame stays the panel's: the engine restores it whenever the layer
/// changes, so draw inside `Panel::content_area`; for your own border, give the `Panel` no frame
/// and draw the border yourself.
#[derive(Component, Reflect, Default, Clone, Copy, Debug, PartialEq, Eq)]
#[reflect(Component, Default)]
pub struct CustomDrawn;

/// Present on a [`CustomDrawn`] entity from the moment its grid has cells, and marked changed
/// when it must be drawn again: the grid was sized or resized, the `WidgetLook` or the `Panel`
/// changed, or (through [`CustomDrawAppExt`]) the widget or its skin changed. It is never
/// marked while the grid has no cells. Removed with `CustomDrawn`. Savestates rebuild it, so a
/// load requests one redraw. Your own writes do not mark it, and a framed `Panel` keeps its frame,
/// so draw inside `Panel::content_area`.
///
/// ```ignore
/// fn draw_my_label(mut labels: Query<(&GridLabel, GridWriter), Changed<NeedsRedraw>>) { }
/// ```
#[derive(Component, Reflect, Default, Clone, Copy, Debug, PartialEq, Eq)]
#[reflect(Component, Default)]
pub struct NeedsRedraw {
    seen_size: UVec2,
}

/// The `PostUpdate` set for custom drawing. It runs after the panels are sized, after the engine's
/// own late drawing (`GridDrawSystems`: wrapped text and panel frames), and after the library has
/// marked [`NeedsRedraw`], and before the cells are copied to the screen, so what you write here
/// shows in the same frame and lands over engine text. A `Panel`'s frame stays the panel's (the
/// engine restores it whenever the layer changes): draw inside `Panel::content_area`, or give the
/// `Panel` no frame and draw your own border.
///
/// ```ignore
/// app.add_systems(PostUpdate, draw_my_label.in_set(CustomDrawSystems));
/// ```
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CustomDrawSystems;

/// The set of the library's marking systems, which run before [`CustomDrawSystems`].
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct MarkRedrawSystems;

/// Lets a widget mark its [`CustomDrawn`] layers when the widget or its skin changes.
///
/// ```ignore
/// app.mark_custom_redraw_on::<MyWidget, MySkin>();
/// app.mark_custom_redraw_on_widget::<MyWidgetWithoutSkin>();
/// ```
pub trait CustomDrawAppExt {
    /// Marks [`NeedsRedraw`] on a `CustomDrawn` entity when its `W` component, or its skin of
    /// type `S` (component or [`DefaultSkin`]), changed.
    fn mark_custom_redraw_on<W: Component, S: Component>(&mut self) -> &mut Self;

    /// Like [`mark_custom_redraw_on`](Self::mark_custom_redraw_on) for a widget with no skin.
    fn mark_custom_redraw_on_widget<W: Component>(&mut self) -> &mut Self;
}

impl CustomDrawAppExt for App {
    fn mark_custom_redraw_on<W: Component, S: Component>(&mut self) -> &mut Self {
        add_custom_draw_support(self);
        self.add_systems(
            PostUpdate,
            mark_for_widget_or_skin::<W, S>.in_set(MarkRedrawSystems),
        )
    }

    fn mark_custom_redraw_on_widget<W: Component>(&mut self) -> &mut Self {
        add_custom_draw_support(self);
        self.add_systems(PostUpdate, mark_for_widget::<W>.in_set(MarkRedrawSystems))
    }
}

fn mark_for_widget_or_skin<W: Component, S: Component>(
    skins: SkinQuery<S>,
    mut layers: Query<(Entity, Ref<W>, &mut NeedsRedraw)>,
) {
    for (entity, widget, mut needs) in &mut layers {
        if widget.is_changed() || skins.is_changed(entity) {
            needs.set_changed();
        }
    }
}

fn mark_for_widget<W: Component>(mut layers: Query<(Ref<W>, &mut NeedsRedraw)>) {
    for (widget, mut needs) in &mut layers {
        if widget.is_changed() {
            needs.set_changed();
        }
    }
}

type CustomDrawnLayer = (
    Entity,
    Option<&'static mut NeedsRedraw>,
    &'static TerminalGrid,
    Option<Ref<'static, WidgetLook>>,
    Option<Ref<'static, Panel>>,
);

/// Adds [`NeedsRedraw`] once a `CustomDrawn` grid has cells, and marks it when the grid's size, the
/// look, or the panel changed.
fn mark_custom_drawn_layers(
    mut layers: Query<CustomDrawnLayer, With<CustomDrawn>>,
    mut commands: Commands,
) {
    for (entity, needs, grid, look, panel) in &mut layers {
        let size = UVec2::new(grid.width(), grid.height());
        // The panel has not sized the layer yet; nothing written now would stay.
        if size.x == 0 || size.y == 0 {
            continue;
        }
        let Some(mut needs) = needs else {
            commands
                .entity(entity)
                .try_insert(NeedsRedraw { seen_size: size });
            continue;
        };
        let changed = needs.seen_size != size
            || look.is_some_and(|look| look.is_changed())
            || panel.is_some_and(|panel| panel.is_changed());
        if changed {
            needs.seen_size = size;
            needs.set_changed();
        }
    }
}

/// Put on a widget whose [`CustomDrawn`] was removed, so the library's drawing systems draw it
/// again: its caller may have left anything on the grid, and the drawn-state those systems keep
/// still matches the old look. Every built-in drawing system treats it as "changed". It stays for
/// two full frames (so a removal after the drawing still gets one draw) and then goes. Private
/// bookkeeping, never saved.
#[derive(Component, Default)]
pub(crate) struct RedrawRequested {
    /// Whether a whole frame has passed with the marker on.
    aged: bool,
}

fn request_redraw_on_release(removed: On<Remove<CustomDrawn>>, mut commands: Commands) {
    commands
        .entity(removed.entity)
        .try_remove::<NeedsRedraw>()
        .try_insert(RedrawRequested::default());
}

/// Takes the marker off after it has been on for a whole frame.
fn age_redraw_requests(
    mut requests: Query<(Entity, &mut RedrawRequested)>,
    mut commands: Commands,
) {
    for (entity, mut request) in &mut requests {
        if request.aged {
            commands.entity(entity).try_remove::<RedrawRequested>();
        } else {
            request.aged = true;
        }
    }
}

/// Shows that [`add_custom_draw_support`] already ran, so every widget's support (and a caller's
/// own widget through [`CustomDrawAppExt`]) can ask for it without adding it twice.
#[derive(Resource)]
struct CustomDrawSupportAdded;

/// Adds the shared custom-drawing pieces once: the redraw marking sets, the release observer that
/// redraws a widget when its [`CustomDrawn`] goes, and the aging of those redraw requests.
pub(super) fn add_custom_draw_support(app: &mut App) {
    if app.world().contains_resource::<CustomDrawSupportAdded>() {
        return;
    }
    app.insert_resource(CustomDrawSupportAdded);
    app.register_type::<NeedsRedraw>()
        .register_rebuilt_component::<NeedsRedraw>()
        .configure_sets(
            PostUpdate,
            (
                MarkRedrawSystems.after(PanelSystems::Sizing),
                CustomDrawSystems
                    .after(GridDrawSystems)
                    .after(MarkRedrawSystems)
                    .before(TerminalSystems::SyncGrids),
            ),
        )
        .add_systems(
            PostUpdate,
            mark_custom_drawn_layers.in_set(MarkRedrawSystems),
        )
        .add_systems(Last, age_redraw_requests)
        .add_observer(request_redraw_on_release);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Component, Clone, Debug, PartialEq, Default)]
    struct TestSkin(u32);

    #[derive(Resource, Default)]
    struct Seen(Vec<(Entity, Option<u32>, bool)>);

    fn record(
        skins: SkinQuery<TestSkin>,
        widgets: Query<Entity, With<Marker>>,
        mut seen: ResMut<Seen>,
    ) {
        for widget in &widgets {
            seen.0.push((
                widget,
                skins.get(widget).map(|skin| skin.0),
                skins.is_changed(widget),
            ));
        }
    }

    #[derive(Component)]
    struct Marker;

    fn app_with_default(value: Option<u32>) -> App {
        let mut app = App::new();
        app.init_resource::<Seen>().add_systems(Update, record);
        if let Some(value) = value {
            app.insert_resource(DefaultSkin(TestSkin(value)));
        }
        app
    }

    fn last_seen(app: &App, widget: Entity) -> (Option<u32>, bool) {
        app.world()
            .resource::<Seen>()
            .0
            .iter()
            .rev()
            .find(|entry| entry.0 == widget)
            .map(|entry| (entry.1, entry.2))
            .unwrap_or((None, false))
    }

    #[test]
    fn the_component_beats_the_resource() {
        let mut app = app_with_default(Some(1));
        let own = app.world_mut().spawn((Marker, TestSkin(2))).id();
        let plain = app.world_mut().spawn(Marker).id();
        app.update();
        assert_eq!(last_seen(&app, own).0, Some(2));
        assert_eq!(last_seen(&app, plain).0, Some(1));
    }

    #[test]
    fn no_component_and_no_resource_is_none() {
        let mut app = app_with_default(None);
        let plain = app.world_mut().spawn(Marker).id();
        app.update();
        assert_eq!(last_seen(&app, plain), (None, false));
    }

    #[test]
    fn a_change_to_either_source_is_seen_by_the_widget_that_uses_it() {
        let mut app = app_with_default(Some(1));
        let own = app.world_mut().spawn((Marker, TestSkin(2))).id();
        let plain = app.world_mut().spawn(Marker).id();
        app.update();
        app.update();
        assert!(!last_seen(&app, own).1);
        assert!(!last_seen(&app, plain).1);
        app.world_mut().resource_mut::<DefaultSkin<TestSkin>>().0 = TestSkin(5);
        app.update();
        assert!(last_seen(&app, plain).1);
        assert!(!last_seen(&app, own).1);
        app.world_mut().entity_mut(own).insert(TestSkin(7));
        app.update();
        assert!(last_seen(&app, own).1);
        assert!(!last_seen(&app, plain).1);
    }

    #[test]
    fn a_missing_skin_names_its_type() {
        let error = SkinMissing {
            skin: std::any::type_name::<TestSkin>(),
        };
        assert!(error.to_string().contains("TestSkin"));
    }

    #[test]
    fn look_paints_fall_back_to_the_theme() {
        let theme = WidgetTheme::default();
        let custom = CellPaint::new(Color::WHITE, Color::BLACK);
        let paints = LookPaints::default().with(WidgetLook::Focused, custom);
        assert_eq!(paints.resolve(WidgetLook::Focused, &theme), custom);
        assert_eq!(paints.resolve(WidgetLook::Normal, &theme), theme.normal);
        assert_eq!(paints.own_paint(WidgetLook::Normal), None);
    }
}
