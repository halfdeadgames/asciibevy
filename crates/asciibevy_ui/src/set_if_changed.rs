//! Setting a widget from a system every frame without marking it changed when nothing changed.

use bevy::{ecs::component::Mutable, prelude::*};

/// Calls a widget's setter through `Mut<T>` and marks the component changed only when the setter
/// says it changed something.
///
/// A system that reaches a component through `Mut<T>` (a `Query<&mut T>` item) marks it changed as
/// soon as it takes a `&mut` borrow, even if the setter then writes nothing. Systems that run on
/// `Changed<T>` and the widget's own redraw then run every frame. The widget setters return `true`
/// only when they changed something, and many of them clamp or round their input (so comparing
/// the input with the stored value first is not enough: `set_progress(1.2)` stores 1.0). This
/// trait runs the setter without change detection, then marks the component changed only if the
/// setter returned `true`.
///
/// ```ignore
/// fn follow_the_level(meter: Res<Meter>, mut bars: Query<&mut GridProgressBar>) {
///     for mut bar in &mut bars {
///         bar.set_if_changed(|bar| bar.set_progress(meter.level));
///     }
/// }
/// ```
pub trait SetIfChanged<T> {
    /// Runs `set` without marking the component changed, then marks it changed only if `set`
    /// returned `true`. Returns what `set` returned.
    fn set_if_changed(&mut self, set: impl FnOnce(&mut T) -> bool) -> bool;
}

impl<T: Component<Mutability = Mutable>> SetIfChanged<T> for Mut<'_, T> {
    fn set_if_changed(&mut self, set: impl FnOnce(&mut T) -> bool) -> bool {
        let changed = set(self.bypass_change_detection());
        if changed {
            self.set_changed();
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::progress_bar::GridProgressBar;

    #[derive(Resource, Default)]
    struct Seen(Vec<bool>);

    fn record_changed(bars: Query<Ref<GridProgressBar>>, mut seen: ResMut<Seen>) {
        for bar in &bars {
            seen.0.push(bar.is_changed());
        }
    }

    fn set_to_level(In(level): In<f32>, mut bars: Query<&mut GridProgressBar>) {
        for mut bar in &mut bars {
            bar.set_if_changed(|bar| bar.set_progress(level));
        }
    }

    #[test]
    fn a_checkbox_setter_marks_the_component_only_when_the_state_changes() {
        use crate::checkbox::GridCheckbox;

        fn set_checked(In(checked): In<bool>, mut boxes: Query<&mut GridCheckbox>) {
            for mut checkbox in &mut boxes {
                checkbox.set_if_changed(|checkbox| checkbox.set_checked(checked));
            }
        }

        fn record(boxes: Query<Ref<GridCheckbox>>, mut seen: ResMut<Seen>) {
            for checkbox in &boxes {
                seen.0.push(checkbox.is_changed());
            }
        }

        let mut world = World::new();
        world.init_resource::<Seen>();
        world.spawn(GridCheckbox::new("A", false));
        let record = world.register_system(record);
        let set = world.register_system(set_checked);
        world.run_system(record).expect("the system runs");
        world.run_system_with(set, false).expect("the system runs");
        world.run_system(record).expect("the system runs");
        world.run_system_with(set, true).expect("the system runs");
        world.run_system(record).expect("the system runs");
        assert_eq!(world.resource::<Seen>().0, [true, false, true]);
    }

    #[test]
    fn an_unchanged_value_leaves_the_component_unchanged_and_a_new_one_marks_it() {
        let mut world = World::new();
        world.init_resource::<Seen>();
        let bar = world.spawn(GridProgressBar::horizontal(0.5)).id();
        let record = world.register_system(record_changed);
        let set = world.register_system(set_to_level);
        // The spawn counts as a change; look at it once so later checks start clean.
        world.run_system(record).expect("the system runs");
        world.run_system_with(set, 0.5).expect("the system runs");
        world.run_system(record).expect("the system runs");
        // Clamped input that stores the same value is unchanged too.
        world.run_system_with(set, 0.5).expect("the system runs");
        assert_eq!(world.resource::<Seen>().0, [true, false]);
        world.run_system_with(set, 1.2).expect("the system runs");
        world.run_system(record).expect("the system runs");
        assert_eq!(world.resource::<Seen>().0, [true, false, true]);
        let stored = world
            .get::<GridProgressBar>(bar)
            .map(GridProgressBar::progress);
        assert!(stored.is_some_and(|progress| (progress - 1.0).abs() < f32::EPSILON));
    }
}
