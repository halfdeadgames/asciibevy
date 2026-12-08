//! A typewriter reveal that runs by itself on a [`WrappedText`].

use bevy::prelude::*;

use super::{
    PagedText, PagedTextSystems, TextPaintError, TypewriterReveal, WrappedText, WrappedTextSystems,
};

/// Ordering label for the system that advances every [`TypewriterRun`]. It runs in `Update`, after
/// [`PagedTextSystems`] and before [`WrappedTextSystems::Draw`], so it sees this frame's layout and
/// page. Order a system that calls [`TypewriterRun::skip`] or
/// [`restart`](TypewriterRun::restart) `.before(TypewriterSystems)` to show the result this frame.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct TypewriterSystems;

/// Triggered on the entity of a [`TypewriterRun`] each time it has revealed everything it
/// shows: the whole text, or the current page when a [`PagedText`] is beside it. It fires once per
/// completed reveal, so again after a restart, a new text, a page turn, or a seek back that is
/// then played out. With a [`PagedText`] that means once per page. Skipping ahead with
/// [`TypewriterRun::skip`] also completes the reveal. A reveal that is done stays done when the
/// text wraps again, so a resize does not fire it a second time.
///
/// See [`TypewriterRun`] for an example that observes it.
#[derive(EntityEvent, Debug, Clone, Copy, PartialEq, Eq)]
pub struct TypewriterFinished {
    /// The entity that holds the finished [`TypewriterRun`].
    #[event_target]
    pub entity: Entity,
    /// The page that finished, counting from 0 (`page + 1` for display). Always 0 without a
    /// [`PagedText`].
    pub page: usize,
    /// Whether the finished page is the last one. Always true without a [`PagedText`].
    pub last_page: bool,
}

/// Types a [`WrappedText`] out, character by character, on its own: no clock to own, no count to
/// compare. The component requires `WrappedText`, and sets its visible characters every frame, so
/// do not set them yourself on the same entity.
///
/// - The reveal follows game time (`Res<Time>` in `Update`, which is virtual time), so it pauses
///   with the game and follows the input driver's time controls.
/// - Pauses written as `[wait=SECONDS]` tags in the text are added automatically, and again if
///   the text changes. For a pause after some characters, build the reveal with
///   [`TypewriterReveal::with_pause_after`], for example `.with_pause_after(" ", 0.1)` for a
///   pause at each space.
/// - With a [`PagedText`] on the same entity, it reveals the current page and starts again from
///   that page's first character when the page turns. Scrolling with
///   [`WrappedText::scroll_by`] while a page is still typing is not supported, because the reveal
///   counts from the page start.
/// - Without a [`PagedText`] it reveals the whole text, including lines below the layer that
///   are not drawn yet. Add a [`PagedText`] to reveal what the layer shows.
/// - Replacing the text with [`WrappedText::set_text`] starts it again. Wrapping again after a
///   resize does not, and a reveal that is done stays done.
/// - [`TypewriterFinished`] is triggered on the entity once per completed reveal, and
///   [`is_done`](Self::is_done) answers the same for polling.
///
/// A journal read page by page, and a dialogue that can be skipped:
///
/// ```no_run
/// use asciibevy::prelude::*;
/// use bevy::prelude::*;
///
/// #[derive(Component)]
/// struct Journal;
///
/// #[derive(Component)]
/// struct Prompt;
///
/// fn spawn(mut commands: Commands) -> Result {
///     let reveal = TypewriterReveal::new(30.0)?.with_pause_after(",.", 0.3)?;
///     commands
///         .spawn((
///             Journal,
///             WrappedText::new("A long story... [wait=1]The end."),
///             PagedText::default(), // a page is the layer's height in lines
///             TypewriterRun::new(reveal),
///         ))
///         .observe(
///             |finished: On<TypewriterFinished>,
///              mut prompts: Query<&mut Visibility, With<Prompt>>| {
///                 // `finished.page` counts from 0; `finished.last_page` ends the story.
///                 for mut prompt in &mut prompts {
///                     *prompt = Visibility::Visible;
///                 }
///             },
///         );
///     Ok(())
/// }
///
/// fn keys_for_journal(
///     keys: Res<ButtonInput<KeyCode>>,
///     mut journals: Query<(&mut PagedText, &mut TypewriterRun), With<Journal>>,
/// ) -> Result {
///     let (mut paging, mut run) = journals.single_mut()?;
///     if keys.just_pressed(KeyCode::PageDown) {
///         paging.next_page();
///     }
///     if keys.just_pressed(KeyCode::PageUp) {
///         paging.previous_page();
///     }
///     if keys.just_pressed(KeyCode::Space) {
///         run.skip();
///     }
///     Ok(())
/// }
/// # fn main() {}
/// ```
///
/// This component is not saved by savestates, like [`WrappedText`] (saving them is planned).
#[derive(Component, Clone, Debug)]
#[require(WrappedText)]
pub struct TypewriterRun {
    reveal: TypewriterReveal,
    /// The reveal plus the pauses of the text's tags, rebuilt when the text is replaced.
    timed: TypewriterReveal,
    elapsed: f32,
    skipped: bool,
    done: bool,
    /// The (text revision, page) that `elapsed` counts from, `None` before the first frame.
    started_for: Option<(u64, usize)>,
}

impl TypewriterRun {
    /// A run that starts at time 0 with `reveal`, the speed and pauses to use.
    pub fn new(reveal: TypewriterReveal) -> Self {
        Self {
            timed: reveal.clone(),
            reveal,
            elapsed: 0.0,
            skipped: false,
            done: false,
            started_for: None,
        }
    }

    /// A run that starts at time 0 and types `characters_per_second` characters each second,
    /// with no pauses besides the `[wait=SECONDS]` tags of the text. It is
    /// `TypewriterRun::new(TypewriterReveal::new(characters_per_second)?)`.
    ///
    /// ```no_run
    /// use asciibevy::prelude::*;
    /// use bevy::prelude::*;
    ///
    /// fn spawn(mut commands: Commands) -> Result {
    ///     commands.spawn((
    ///         WrappedText::new("The lantern is [wait=0.5]gone."),
    ///         TypewriterRun::per_second(30.0)?,
    ///     ));
    ///     Ok(())
    /// }
    /// # fn main() {}
    /// ```
    ///
    /// # Errors
    /// Returns [`TextPaintError::InvalidSpeed`] when the speed is zero, negative, NaN, or
    /// infinite.
    pub fn per_second(characters_per_second: f32) -> Result<Self, TextPaintError> {
        Ok(Self::new(TypewriterReveal::new(characters_per_second)?))
    }

    /// The speed and pauses of this run, without the pauses of the text's tags.
    pub const fn reveal(&self) -> &TypewriterReveal {
        &self.reveal
    }

    /// Replaces the speed and pauses, and starts again.
    pub fn set_reveal(&mut self, reveal: TypewriterReveal) {
        self.reveal = reveal;
        // Rebuilds the pauses of the text's tags on the next frame.
        self.started_for = None;
        self.restart();
    }

    /// Seconds of game time since the reveal of the current page (the text, without a
    /// [`PagedText`]) began. It stops growing when the reveal is done.
    pub const fn elapsed(&self) -> f32 {
        self.elapsed
    }

    /// Jumps to `seconds` since the start of the current page (the text, without a
    /// [`PagedText`]), forward or backward, as the reveal is a pure function of time. A negative
    /// or NaN time becomes 0. It also cancels a [`skip`](Self::skip), and a jump backward makes
    /// the reveal not done, so it finishes (and triggers [`TypewriterFinished`]) again.
    pub const fn set_elapsed(&mut self, seconds: f32) {
        let seconds = if seconds > 0.0 { seconds } else { 0.0 };
        if seconds < self.elapsed {
            self.done = false;
        }
        self.elapsed = seconds;
        self.skipped = false;
    }

    /// Shows all of the current page (or of the text, without a [`PagedText`]) at the next
    /// update, which triggers [`TypewriterFinished`] if it was not done.
    pub const fn skip(&mut self) {
        self.skipped = true;
    }

    /// Starts the current page or text again from its first character.
    pub const fn restart(&mut self) {
        self.elapsed = 0.0;
        self.skipped = false;
        self.done = false;
    }

    /// Whether everything that the run shows was revealed, as of the last update. It is false
    /// before the first update, and right after [`skip`](Self::skip), until the next update.
    pub const fn is_done(&self) -> bool {
        self.done
    }
}

/// Advances every run, and sets the visible characters of its text.
fn reveal_text(
    time: Res<Time>,
    mut commands: Commands,
    mut runs: Query<(
        Entity,
        &mut TypewriterRun,
        &mut WrappedText,
        Option<&PagedText>,
    )>,
) {
    for (entity, mut run, mut wrapped, paged) in &mut runs {
        // Run state is internal bookkeeping, so it must not count as a change of the component.
        let run = run.bypass_change_detection();
        let wrapped = wrapped.bypass_change_detection();
        let key = (wrapped.text_revision(), paged.map_or(0, PagedText::page));
        let previous = run.started_for.replace(key);
        if previous.is_none_or(|(revision, _)| revision != key.0) {
            run.timed = wrapped.text().typewriter(run.reveal.clone());
        }
        match previous {
            Some(previous) if previous != key => run.restart(),
            _ if !run.done => run.elapsed += time.delta_secs(),
            _ => {}
        }

        let total = wrapped.text().plain_text().chars().count();
        let (first, end) = match paged.and_then(PagedText::line_range) {
            Some(lines) => (
                wrapped
                    .layout()
                    .first_character_of_line(lines.start)
                    .unwrap_or(total),
                wrapped
                    .layout()
                    .first_character_of_line(lines.end)
                    .unwrap_or(total),
            ),
            None => (0, total),
        };
        let length = end.saturating_sub(first);
        let shown = if run.skipped {
            length
        } else {
            run.timed
                .characters_shown_between(wrapped.text().plain_text(), first, end, run.elapsed)
        };
        // A reveal that was done stays done when wrapping again makes the page longer.
        let done = (run.done && previous == Some(key)) || shown >= length;
        // Everything shown draws as plain text, which also keeps an ellipsis or a hyphen.
        wrapped.set_visible_characters((!done).then_some(first + shown));
        if done && !run.done {
            commands.trigger(TypewriterFinished {
                entity,
                page: key.1,
                last_page: paged.is_none_or(PagedText::is_last_page),
            });
        }
        run.done = done;
    }
}

/// Registers the system of [`TypewriterRun`].
pub(super) fn add_typewriter_systems(app: &mut App) {
    app.add_systems(
        Update,
        reveal_text
            .in_set(TypewriterSystems)
            .after(WrappedTextSystems::Layout)
            .after(PagedTextSystems)
            .before(WrappedTextSystems::Draw),
    );
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use bevy::ecs::system::RunSystemOnce;

    use super::*;
    use crate::terminal::paged_text::add_paged_text_systems;
    use crate::terminal::wrapped_text::add_wrapped_text_systems;
    use crate::terminal::{Cell, GridCanvas, TerminalGrid};

    #[derive(Resource, Default)]
    struct FinishedCount(usize);

    /// The (page, last page) of each event, in order.
    #[derive(Resource, Default)]
    struct FinishedPages(Vec<(usize, bool)>);

    fn app_with_run(
        columns: u32,
        rows: u32,
        text: &str,
        paged: bool,
        speed: f32,
    ) -> Result<(App, Entity)> {
        let mut app = App::new();
        app.init_resource::<Time>()
            .init_resource::<FinishedCount>()
            .init_resource::<FinishedPages>()
            .add_observer(
                |finished: On<TypewriterFinished>,
                 mut count: ResMut<FinishedCount>,
                 mut pages: ResMut<FinishedPages>| {
                    count.0 += 1;
                    pages.0.push((finished.page, finished.last_page));
                },
            );
        add_wrapped_text_systems(&mut app);
        add_paged_text_systems(&mut app);
        add_typewriter_systems(&mut app);
        let canvas = GridCanvas::new(columns, rows, Cell::default());
        let layer = app
            .world_mut()
            .spawn((
                TerminalGrid::from(canvas),
                WrappedText::new(text),
                TypewriterRun::new(TypewriterReveal::new(speed)?),
            ))
            .id();
        if paged {
            app.world_mut().entity_mut(layer).insert(PagedText::new());
        }
        Ok((app, layer))
    }

    /// One frame in which `seconds` of game time pass.
    fn tick(app: &mut App, seconds: f32) {
        app.world_mut()
            .resource_mut::<Time>()
            .advance_by(Duration::from_secs_f32(seconds));
        app.update();
    }

    fn visible(app: &App, layer: Entity) -> Option<usize> {
        app.world()
            .get::<WrappedText>(layer)
            .expect("the layer has wrapped text")
            .visible_characters()
    }

    fn run(app: &App, layer: Entity) -> &TypewriterRun {
        app.world()
            .get::<TypewriterRun>(layer)
            .expect("the layer has a run")
    }

    fn finished(app: &App) -> usize {
        app.world().resource::<FinishedCount>().0
    }

    fn edit_run(app: &mut App, layer: Entity, action: impl FnOnce(&mut TypewriterRun)) {
        let mut run = app
            .world_mut()
            .get_mut::<TypewriterRun>(layer)
            .expect("the layer has a run");
        action(&mut run);
    }

    // Five lines of three characters on two rows: pages start at characters 0, 8, and 16.
    const FIVE_LINES: &str = "aaa bbb ccc ddd eee";

    #[test]
    fn per_second_accepts_a_good_rate_and_rejects_the_others() {
        assert!(TypewriterRun::per_second(30.0).is_ok());
        for rate in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert!(
                matches!(
                    TypewriterRun::per_second(rate),
                    Err(TextPaintError::InvalidSpeed { .. })
                ),
                "{rate}"
            );
        }
    }

    #[test]
    fn the_text_types_out_with_game_time() -> Result {
        let (mut app, layer) = app_with_run(20, 2, "abcd efgh", false, 10.0)?;
        tick(&mut app, 0.0);
        assert_eq!(visible(&app, layer), Some(0));
        tick(&mut app, 0.25);
        assert_eq!(visible(&app, layer), Some(2));
        assert!(!run(&app, layer).is_done());
        Ok(())
    }

    #[test]
    fn a_frame_with_no_game_time_reveals_nothing_more() -> Result {
        let (mut app, layer) = app_with_run(20, 2, "abcd efgh", false, 10.0)?;
        tick(&mut app, 0.25);
        tick(&mut app, 0.0);
        assert_eq!(visible(&app, layer), Some(2));
        Ok(())
    }

    #[test]
    fn finishing_triggers_the_event_once() -> Result {
        let (mut app, layer) = app_with_run(20, 2, "abcd efgh", false, 10.0)?;
        tick(&mut app, 0.25);
        assert_eq!(finished(&app), 0);
        tick(&mut app, 5.0);
        assert_eq!(finished(&app), 1);
        tick(&mut app, 5.0);
        tick(&mut app, 5.0);
        assert_eq!(finished(&app), 1);
        assert!(run(&app, layer).is_done());
        assert_eq!(visible(&app, layer), None);
        Ok(())
    }

    #[test]
    fn skipping_shows_everything_and_finishes() -> Result {
        let (mut app, layer) = app_with_run(20, 2, "abcd efgh", false, 1.0)?;
        tick(&mut app, 0.5);
        edit_run(&mut app, layer, TypewriterRun::skip);
        tick(&mut app, 0.0);
        assert_eq!(visible(&app, layer), None);
        assert!(run(&app, layer).is_done());
        assert_eq!(finished(&app), 1);
        Ok(())
    }

    #[test]
    fn restarting_types_the_text_again_and_finishes_again() -> Result {
        let (mut app, layer) = app_with_run(20, 2, "abcd", false, 10.0)?;
        tick(&mut app, 5.0);
        edit_run(&mut app, layer, TypewriterRun::restart);
        tick(&mut app, 0.0);
        assert_eq!(visible(&app, layer), Some(0));
        assert!(!run(&app, layer).is_done());
        tick(&mut app, 5.0);
        assert_eq!(finished(&app), 2);
        Ok(())
    }

    #[test]
    fn seeking_moves_the_reveal_both_ways() -> Result {
        let (mut app, layer) = app_with_run(20, 2, "abcd efgh", false, 10.0)?;
        edit_run(&mut app, layer, |run| run.set_elapsed(0.55));
        tick(&mut app, 0.0);
        assert_eq!(visible(&app, layer), Some(5));
        edit_run(&mut app, layer, |run| run.set_elapsed(0.15));
        tick(&mut app, 0.0);
        assert_eq!(visible(&app, layer), Some(1));
        assert!((run(&app, layer).elapsed() - 0.15).abs() < 1e-6);
        edit_run(&mut app, layer, |run| run.set_elapsed(-3.0));
        assert!(run(&app, layer).elapsed().abs() < f32::EPSILON);
        Ok(())
    }

    #[test]
    fn a_new_text_starts_the_reveal_again() -> Result {
        let (mut app, layer) = app_with_run(20, 2, "abcd", false, 10.0)?;
        tick(&mut app, 5.0);
        app.world_mut()
            .get_mut::<WrappedText>(layer)
            .expect("the layer has wrapped text")
            .set_text("wxyz");
        tick(&mut app, 0.0);
        assert_eq!(visible(&app, layer), Some(0));
        tick(&mut app, 5.0);
        assert_eq!(finished(&app), 2);
        Ok(())
    }

    #[test]
    fn wait_tags_in_the_text_pause_the_reveal() -> Result {
        let (mut app, layer) = app_with_run(20, 2, "ab[wait=2]cd", false, 10.0)?;
        tick(&mut app, 0.5);
        assert_eq!(visible(&app, layer), Some(2));
        tick(&mut app, 1.85);
        assert_eq!(visible(&app, layer), Some(3));
        Ok(())
    }

    #[test]
    fn each_page_types_out_from_its_first_character() -> Result {
        let (mut app, layer) = app_with_run(3, 2, FIVE_LINES, true, 1.0)?;
        tick(&mut app, 2.5);
        assert_eq!(visible(&app, layer), Some(2));
        app.world_mut()
            .get_mut::<PagedText>(layer)
            .expect("the layer has paging")
            .next_page();
        tick(&mut app, 1.0);
        assert_eq!(visible(&app, layer), Some(8));
        tick(&mut app, 2.0);
        assert_eq!(visible(&app, layer), Some(10));
        assert_eq!(finished(&app), 0);
        tick(&mut app, 20.0);
        assert_eq!(finished(&app), 1);
        Ok(())
    }

    #[test]
    fn the_event_names_the_page_and_whether_it_is_the_last() -> Result {
        let (mut app, _layer) = app_with_run(20, 2, "abcd", false, 10.0)?;
        tick(&mut app, 5.0);
        assert_eq!(app.world().resource::<FinishedPages>().0, [(0, true)]);

        let (mut app, layer) = app_with_run(3, 2, FIVE_LINES, true, 1.0)?;
        tick(&mut app, 20.0);
        app.world_mut()
            .get_mut::<PagedText>(layer)
            .expect("the layer has paging")
            .to_last_page();
        tick(&mut app, 0.0);
        tick(&mut app, 20.0);
        assert_eq!(
            app.world().resource::<FinishedPages>().0,
            [(0, false), (2, true)]
        );
        Ok(())
    }

    #[test]
    fn a_finished_reveal_stays_finished_when_wrapping_again_makes_the_page_longer() -> Result {
        let (mut app, layer) = app_with_run(3, 2, FIVE_LINES, true, 1.0)?;
        tick(&mut app, 20.0);
        assert_eq!(finished(&app), 1);
        let taller = |mut writers: Query<crate::terminal::GridWriter>| {
            for mut writer in &mut writers {
                writer.resize(3, 4, Cell::default());
            }
        };
        app.world_mut()
            .run_system_once(taller)
            .expect("the resize system runs");
        tick(&mut app, 0.0);
        tick(&mut app, 0.1);
        assert_eq!(visible(&app, layer), None);
        assert!(run(&app, layer).is_done());
        assert_eq!(finished(&app), 1);
        Ok(())
    }

    #[test]
    fn seeking_back_after_the_end_finishes_again() -> Result {
        let (mut app, layer) = app_with_run(20, 2, "abcd", false, 10.0)?;
        tick(&mut app, 5.0);
        edit_run(&mut app, layer, |run| run.set_elapsed(0.15));
        tick(&mut app, 0.0);
        assert!(!run(&app, layer).is_done());
        tick(&mut app, 5.0);
        assert_eq!(finished(&app), 2);
        Ok(())
    }

    #[test]
    fn the_last_page_ends_at_the_end_of_the_text() -> Result {
        let (mut app, layer) = app_with_run(3, 2, FIVE_LINES, true, 1.0)?;
        tick(&mut app, 0.0);
        app.world_mut()
            .get_mut::<PagedText>(layer)
            .expect("the layer has paging")
            .set_page(2);
        tick(&mut app, 0.0);
        tick(&mut app, 2.5);
        assert_eq!(visible(&app, layer), Some(18));
        tick(&mut app, 1.0);
        assert!(run(&app, layer).is_done());
        Ok(())
    }
}
