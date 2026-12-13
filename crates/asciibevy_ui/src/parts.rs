//! Compound widgets: parts that belong to one widget, and how their events reach it.

use std::ops::Deref;

use bevy::{
    ecs::{
        event::{EventPattern, PropagateEntityTrigger},
        reflect::{ReflectComponent, ReflectFromWorld},
        traversal::Traversal,
    },
    prelude::*,
};

use crate::save_support::SaveStateAppExt;

/// Links a part to the compound widget it belongs to. A compound is built from several layers,
/// and layers are children of their terminal, so the parts are siblings of the compound, not its
/// children. This relationship is the link: the library's widget events travel from a part up
/// through `PartOf` to its compound ([`ValueChanged`](crate::ValueChanged); task B's button event
/// uses the same attribute).
///
/// Despawning the compound despawns its parts. Put it on a part when you spawn it:
///
/// ```ignore
/// // A custom compound for caller task U5: a labeled toggle made of two layers.
/// let compound = commands
///     .entity(terminal)
///     .push_layer((MyToggle::default(), Panel::new(row)))
///     .id();
/// commands.entity(terminal).push_layer((
///     GridLabel::new("Sound"),
///     PartOf(compound),
///     Panel::new(label_rectangle),
/// ));
/// // The compound hears its parts. `original_event_target()` tells which part it was.
/// commands.entity(compound).observe(|changed: On<ValueChanged<bool>>| {
///     let part = changed.original_event_target();
/// });
/// ```
///
/// Observers on a one-control compound (such as a drop-down) call `changed.propagate(false)` and
/// send their own event, so the outside sees one control. Containers let events through. Global
/// observers see an event at each hop, first at the part and then at the compound; one that acts
/// on every event starts with `if !changed.is_original() { return; }` (see
/// [`PropagatedEventExt`]).
///
/// Copy this pattern for another widget event, such as a button press. It is compiled in
/// `tests/skins.rs`:
///
/// ```ignore
/// #[derive(EntityEvent, Clone, Debug)]
/// #[entity_event(propagate = &'static PartOf, auto_propagate)]
/// pub struct ButtonPressed {
///     #[event_target]
///     pub widget: Entity,
/// }
/// ```
///
/// Bevy does not detect cycles of `PartOf` (a part of its own part): never build one. A part of
/// itself is removed by Bevy with a warning. Savestates keep `PartOf` and [`Parts`] together (the
/// entities are mapped on load; loading skips relationship hooks, so both are saved, like
/// `ChildOf` and `Children`). The compound and its parts must carry the `Saved` marker.
///
/// Parts of a compound widget never take the focus and are never in the tab order: a press on a
/// part focuses its compound (the nearest [`Focusable`](crate::Focusable) one along `PartOf`), in
/// the same frame, with no [`FocusLost`](crate::FocusLost) or [`FocusGained`](crate::FocusGained)
/// when the compound already had the focus. See [`Focus`](crate::Focus).
#[derive(Component, Reflect, Clone, PartialEq, Eq, Debug)]
#[reflect(Component, PartialEq, Debug, FromWorld, Clone)]
#[relationship(relationship_target = Parts)]
pub struct PartOf(#[entities] pub Entity);

impl PartOf {
    /// The compound this entity is a part of.
    #[must_use]
    pub const fn compound(&self) -> Entity {
        self.0
    }
}

// Reflection builds a value before it applies data, so the type needs a placeholder.
impl FromWorld for PartOf {
    fn from_world(_world: &mut World) -> Self {
        Self(Entity::PLACEHOLDER)
    }
}

/// The parts of a compound widget, kept by Bevy from the [`PartOf`] components that point at it.
/// Read it; do not change it. Despawning the compound despawns every part.
///
/// ```ignore
/// fn count_parts(compounds: Query<&Parts>) {
///     for parts in &compounds {
///         let first = parts.first();
///     }
/// }
/// ```
#[derive(Component, Reflect, Default, Debug, PartialEq, Eq)]
#[relationship_target(relationship = PartOf, linked_spawn)]
#[reflect(Component, FromWorld, Default)]
pub struct Parts(Vec<Entity>);

impl Deref for Parts {
    type Target = [Entity];

    fn deref(&self) -> &[Entity] {
        &self.0
    }
}

/// Tells an observer whether it runs at the entity an event was first triggered for. Every widget
/// event that propagates along [`PartOf`] ([`ValueChanged`](crate::ValueChanged), and the button
/// event of task B) works with it. It is in the prelude.
///
/// A global observer that acts on every event starts with this line, so a change of a part is
/// handled once, not again at each compound above it:
///
/// ```ignore
/// app.add_observer(|changed: On<ValueChanged<f32>>| {
///     if !changed.is_original() {
///         return;
///     }
///     // Act on `changed.value`.
/// });
/// ```
pub trait PropagatedEventExt {
    /// Whether the observer runs at the event's first target: `event_target()` is still the
    /// entity the event was triggered for, not a compound reached by propagation.
    fn is_original(&self) -> bool;
}

impl<'w, 't, const AUTO_PROPAGATE: bool, E, T> PropagatedEventExt for On<'w, 't, E>
where
    E: EventPattern<
        Event: EntityEvent<Trigger<'t> = PropagateEntityTrigger<AUTO_PROPAGATE, E::Event, T>>,
    >,
    T: Traversal<E::Event>,
{
    fn is_original(&self) -> bool {
        self.event().event_target() == self.original_event_target()
    }
}

pub(super) fn add_parts_support(app: &mut App) {
    app.register_type::<PartOf>()
        .register_type::<Parts>()
        .register_saved_component::<PartOf>()
        .register_saved_component::<Parts>();
}

#[cfg(test)]
mod tests {
    use bevy::ecs::entity::EntityHashMap;

    use super::*;
    use crate::looks::ValueChanged;

    #[derive(Resource, Default)]
    struct Originals(Vec<Entity>);

    #[test]
    fn loading_maps_the_compound_entity() {
        let mut world = World::new();
        let old = world.spawn_empty().id();
        let new = world.spawn_empty().id();
        let mut part_of = PartOf(old);
        let mut mapper = EntityHashMap::<Entity>::default();
        mapper.insert(old, new);
        <PartOf as Component>::map_entities(&mut part_of, &mut mapper);
        assert_eq!(part_of.compound(), new);
    }

    #[test]
    fn loading_maps_the_part_entities_of_a_compound() {
        let mut world = World::new();
        let old = world.spawn_empty().id();
        let new = world.spawn_empty().id();
        let mut parts = Parts(vec![old]);
        let mut mapper = EntityHashMap::<Entity>::default();
        mapper.insert(old, new);
        <Parts as Component>::map_entities(&mut parts, &mut mapper);
        assert_eq!(&*parts, &[new]);
    }

    #[test]
    fn bevy_rebuilds_the_parts_from_the_part_of_components() {
        let mut world = World::new();
        let compound = world.spawn_empty().id();
        let part = world.spawn(PartOf(compound)).id();
        let parts = world.get::<Parts>(compound).map(|parts| parts.to_vec());
        assert_eq!(parts, Some(vec![part]));
    }

    #[test]
    fn is_original_is_true_only_at_the_first_target() {
        let mut app = App::new();
        app.init_resource::<Originals>().add_observer(
            |changed: On<ValueChanged<bool>>, mut originals: ResMut<Originals>| {
                if changed.is_original() {
                    originals.0.push(changed.widget);
                }
            },
        );
        let compound = app.world_mut().spawn_empty().id();
        let part = app.world_mut().spawn(PartOf(compound)).id();
        app.world_mut().trigger(ValueChanged {
            widget: part,
            value: true,
        });
        let standalone = app.world_mut().spawn_empty().id();
        app.world_mut().trigger(ValueChanged {
            widget: standalone,
            value: true,
        });
        assert_eq!(app.world().resource::<Originals>().0, [part, standalone]);
    }
}
