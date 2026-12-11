//! A typewriter reveal that runs by itself on a [`WrappedText`].

use bevy::prelude::*;

use super::{
    PagedText, PagedTextSystems, TextPaintError, TypewriterReveal, WrappedText, WrappedTextSystems,
    wrapped_text::{RelaidOutTexts, RelayoutPass},
};

/// Ordering label for the system that advances every [`TypewriterRun`]. It runs in `Update`, after
/// [`PagedTextSystems`] and before [`WrappedTextSystems::Draw`], so it sees this frame's layout and
/// page. Order a system that calls [`TypewriterRun::skip`] or
/// [`restart`](TypewriterRun::restart) `.before(TypewriterSystems)` to show the result this frame.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct TypewriterSystems;

/// Triggered on the entity of a [`TypewriterRun`] each time it has revealed everything it
/// shows: the whole text, or the current page when a [`PagedText`] is beside it. It fires once per
/// completed reveal, so again after a restart, a replaced text, a text that grew (it types the
/// new characters and finishes again), a page turn, or a seek back that is then played out. With
/// a [`PagedText`] that means once per page. Skipping ahead with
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
/// - Replacing the text with [`WrappedText::set_text`] starts it again, unless the new text
///   continues the old one: it starts with the old text, or with the old text minus its first
///   whole lines (a log that dropped its oldest line), where the kept part must end at a line
///   break in the new text: `"Yes\nNo"` to `"No\nOrc!"` continues, `"No, never!"` restarts. Then
///   a run in progress keeps going, and a
///   finished run keeps the old characters shown, types only the new ones, and triggers
///   [`TypewriterFinished`] once more. So [`push_line`](WrappedText::push_line) on a log types
///   only the new line. Call [`restart`](Self::restart) to type such a text from the start.
///   Wrapping again after a resize does not restart it, and a reveal that is done stays done.
/// - With a [`PagedText`] the run restarts when the page starts at another character, so a
///   resize that only moves page borders around the same first character keeps the reveal.
/// - On text anchored to the bottom (see [`WrappedText::set_anchored_to_bottom`]) the reveal
///   counts from the first line that is drawn.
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
    /// The text revision seen last, `None` before the first frame (or to rebuild `timed`).
    seen_revision: Option<u64>,
    /// The plain text of `seen_revision`, to tell a text that only grew from a new one.
    typed_text: String,
    /// The first character of the page that `elapsed` counts from, `None` without a page.
    page_start: Option<usize>,
    /// How many characters of the text were shown at the end of the last frame (all of them when
    /// done), to keep them shown when the text continues.
    shown_through: usize,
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
            seen_revision: None,
            typed_text: String::new(),
            page_start: None,
            shown_through: 0,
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
        self.seen_revision = None;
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
            // The old characters no longer show, so a growing text must not keep them shown.
            self.shown_through = 0;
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
        self.shown_through = 0;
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
    let delta_seconds = time.delta_secs();
    for (entity, run, wrapped, paged) in &mut runs {
        advance_run(
            commands.reborrow(),
            delta_seconds,
            entity,
            run,
            wrapped,
            paged,
        );
    }
}

/// Sets the visible characters again of the runs whose text was wrapped again in `PostUpdate`
/// because its panel was sized after `Update`. No game time passes, so the reveal stays where it
/// was, and the characters match the new layout and page this frame.
fn reveal_relaid_out_text(
    mut commands: Commands,
    relaid_out: Res<RelaidOutTexts>,
    mut runs: Query<(
        Entity,
        &mut TypewriterRun,
        &mut WrappedText,
        Option<&PagedText>,
    )>,
) {
    let mut relaid_out_runs = runs.iter_many_mut(&relaid_out.0);
    while let Some(fetched) = relaid_out_runs.fetch_next() {
        let Ok((entity, run, wrapped, paged)) = fetched else {
            continue;
        };
        advance_run(commands.reborrow(), 0.0, entity, run, wrapped, paged);
    }
}

/// Moves one run on by `delta_seconds` and sets the visible characters of its text. The run
/// restarts when the text was replaced by something that does not continue the old text (see
/// `continuation_offset`), or when its page starts at another character, and not when the text
/// only grew or was wrapped again. A text that continues keeps the shown characters shown: the
/// elapsed time is set to the moment they were typed, and a done run wakes to type the rest.
fn advance_run(
    mut commands: Commands,
    delta_seconds: f32,
    entity: Entity,
    mut run: Mut<TypewriterRun>,
    mut wrapped: Mut<WrappedText>,
    paged: Option<&PagedText>,
) {
    // Run state is internal bookkeeping, so it must not count as a change of the component.
    let run = run.bypass_change_detection();
    let wrapped = wrapped.bypass_change_detection();
    let revision = wrapped.text_revision();
    let mut restart = false;
    // The characters that stay shown when the text continues: those shown before, less the
    // leading characters the new text dropped.
    let mut continuation: Option<Continuation> = None;
    if run.seen_revision != Some(revision) {
        let plain = wrapped.text().plain_text();
        if run.seen_revision.is_some() {
            match continuation_offset(&run.typed_text, plain) {
                Some(dropped) => {
                    let old_total = run.typed_text.chars().count();
                    let in_progress = !run.done && !run.skipped;
                    // A skip that the last frame did not apply yet shows all of the old text.
                    let shown_before = if run.skipped {
                        old_total
                    } else {
                        run.shown_through
                    };
                    // The time spent on the character after the last shown one, under the old
                    // timing, so a log that drops lines keeps its progress inside a character.
                    let carry_seconds = if in_progress && dropped > 0 {
                        let appeared = elapsed_for_shown(
                            &run.timed,
                            &run.typed_text,
                            (0, old_total),
                            shown_before,
                            run.elapsed,
                        );
                        (run.elapsed - appeared).max(0.0)
                    } else {
                        0.0
                    };
                    continuation = Some(Continuation {
                        kept: shown_before.saturating_sub(dropped),
                        dropped,
                        carry_seconds,
                        in_progress,
                    });
                }
                None => restart = true,
            }
        }
        run.timed = wrapped.text().typewriter(run.reveal.clone());
        run.seen_revision = Some(revision);
        run.typed_text.clear();
        run.typed_text.push_str(plain);
    }

    let total = wrapped.text().plain_text().chars().count();
    let page_lines = paged.and_then(PagedText::line_range);
    let (first, end) = match &page_lines {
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
        None => {
            // Anchored text counts from the first line that is drawn, not from the text's start.
            let first_line = usize::try_from(wrapped.first_drawn_line_in_layout()).unwrap_or(0);
            let first = if wrapped.anchored_to_bottom() {
                wrapped
                    .layout()
                    .first_character_of_line(first_line)
                    .unwrap_or(total)
            } else {
                0
            };
            (first, total)
        }
    };
    // Only a page turn that moves the start restarts; anchored text moves its start as it grows.
    let page_start = page_lines.is_some().then_some(first);
    let moved = run
        .page_start
        .zip(page_start)
        .is_some_and(|(previous, current)| previous != current);
    run.page_start = page_start;
    if restart || moved {
        run.restart();
    } else {
        if let Some(continued) = continuation
            && continued.kept < end
        {
            // New characters follow: keep the shown ones shown, and type only the rest.
            let needed = continued.kept.saturating_sub(first);
            let time_to_kept = || {
                elapsed_for_shown(
                    &run.timed,
                    wrapped.text().plain_text(),
                    (first, end),
                    needed,
                    run.elapsed,
                )
            };
            if !continued.in_progress {
                run.elapsed = time_to_kept();
                run.skipped = false;
                run.done = false;
            } else if continued.dropped > 0 {
                // Dropped lines move the characters, so find where the shown ones now end.
                run.elapsed = time_to_kept() + continued.carry_seconds;
            }
        }
        if !run.done {
            run.elapsed += delta_seconds;
        }
    }

    let length = end.saturating_sub(first);
    let shown = if run.skipped {
        length
    } else {
        run.timed
            .characters_shown_between(wrapped.text().plain_text(), first, end, run.elapsed)
    };
    // A reveal that was done stays done when wrapping again makes the page longer.
    let done = run.done || shown >= length;
    // Everything shown draws as plain text, which also keeps an ellipsis or a hyphen.
    wrapped.set_visible_characters((!done).then_some(first + shown));
    if done && !run.done {
        commands.trigger(TypewriterFinished {
            entity,
            page: paged.map_or(0, PagedText::page),
            last_page: paged.is_none_or(PagedText::is_last_page),
        });
    }
    run.shown_through = if done { end } else { first + shown };
    run.done = done;
}

/// How many leading characters of `old` the text `new` has dropped, when `new` continues `old`:
/// 0 when `new` starts with all of `old`, else the characters of the first n whole lines of
/// `old` (n of 1 or more, the first n that matches) when `new` starts with what remains and the
/// kept text ends at a line break in `new` (nothing follows it, or a newline does). So a log that
/// dropped its oldest line continues, and a new line that merely starts like the old last line
/// does not. `None` when `new` is not a continuation.
fn continuation_offset(old: &str, new: &str) -> Option<usize> {
    if !old.is_empty() && new.starts_with(old) {
        return Some(0);
    }
    old.match_indices('\n').find_map(|(newline, _)| {
        let rest = &old[newline + 1..];
        let ends_at_line_break = new
            .strip_prefix(rest)
            .is_some_and(|after| after.is_empty() || after.starts_with('\n'));
        (!rest.is_empty() && ends_at_line_break).then(|| old[..=newline].chars().count())
    })
}

/// What a text that continues the old one keeps of the old reveal.
#[derive(Clone, Copy)]
struct Continuation {
    /// The characters that stay shown, counted in the new text.
    kept: usize,
    /// The leading characters the new text dropped.
    dropped: usize,
    /// Seconds spent inside the next character, kept when lines were dropped.
    carry_seconds: f32,
    /// Whether the run was still typing, not done and not skipped.
    in_progress: bool,
}

/// The smallest time at which `reveal` has shown `needed` characters of the characters `range.0`
/// to `range.1` of `text`. The search starts from `start` (at least 0.1 s) and doubles it until
/// the characters are shown, so it does not depend on the run's own `elapsed`.
fn elapsed_for_shown(
    reveal: &TypewriterReveal,
    text: &str,
    range: (usize, usize),
    needed: usize,
    start: f32,
) -> f32 {
    let shown_at = |seconds: f32| reveal.characters_shown_between(text, range.0, range.1, seconds);
    if needed == 0 {
        return 0.0;
    }
    let mut upper = start.max(0.1);
    for _ in 0..40 {
        if shown_at(upper) >= needed {
            break;
        }
        upper *= 2.0;
    }
    let (mut low, mut high) = (0.0_f32, upper);
    for _ in 0..40 {
        let middle = f32::midpoint(low, high);
        if shown_at(middle) >= needed {
            high = middle;
        } else {
            low = middle;
        }
    }
    high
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
    )
    .add_systems(
        PostUpdate,
        reveal_relaid_out_text.in_set(RelayoutPass::Reveal),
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

    fn resize_taller(app: &mut App) {
        let taller = |mut writers: Query<crate::terminal::GridWriter>| {
            for mut writer in &mut writers {
                writer.resize(3, 4, Cell::default());
            }
        };
        app.world_mut()
            .run_system_once(taller)
            .expect("the resize system runs");
    }

    #[test]
    fn a_resize_on_a_later_page_does_not_fire_finished_again() -> Result {
        let (mut app, layer) = app_with_run(3, 2, FIVE_LINES, true, 1.0)?;
        tick(&mut app, 0.0);
        tick(&mut app, 20.0);
        app.world_mut()
            .get_mut::<PagedText>(layer)
            .expect("the layer has paging")
            .to_last_page();
        tick(&mut app, 0.0);
        tick(&mut app, 20.0);
        assert_eq!(finished(&app), 2);
        // The last page starts at line 4 before and after, so at the same character.
        resize_taller(&mut app);
        tick(&mut app, 0.0);
        tick(&mut app, 5.0);
        assert_eq!(finished(&app), 2);
        assert!(run(&app, layer).is_done());
        Ok(())
    }

    #[test]
    fn a_page_that_starts_at_another_character_after_a_resize_restarts() -> Result {
        let (mut app, layer) = app_with_run(3, 2, FIVE_LINES, true, 1.0)?;
        tick(&mut app, 0.0);
        app.world_mut()
            .get_mut::<PagedText>(layer)
            .expect("the layer has paging")
            .set_page(1);
        tick(&mut app, 0.0);
        tick(&mut app, 20.0);
        assert_eq!(finished(&app), 1);
        // Page 1 of two lines starts at line 2; with four rows the page holding it starts at 0.
        resize_taller(&mut app);
        tick(&mut app, 0.0);
        assert!(!run(&app, layer).is_done());
        Ok(())
    }

    #[test]
    fn a_pushed_line_does_not_retype_the_old_text() -> Result {
        let (mut app, layer) = app_with_run(20, 5, "abc", false, 10.0)?;
        tick(&mut app, 5.0);
        assert!(run(&app, layer).is_done());
        app.world_mut()
            .get_mut::<WrappedText>(layer)
            .expect("the layer has wrapped text")
            .push_plain_line("def");
        tick(&mut app, 0.0);
        // The old text stays fully shown, and the new line has not started typing.
        assert_eq!(visible(&app, layer), Some(3));
        assert!(!run(&app, layer).is_done());
        assert_eq!(finished(&app), 1);
        tick(&mut app, 0.1);
        assert!(matches!(visible(&app, layer), Some(3..=5)));
        tick(&mut app, 5.0);
        assert_eq!(visible(&app, layer), None);
        assert_eq!(finished(&app), 2);
        Ok(())
    }

    #[test]
    fn a_log_that_drops_its_oldest_line_keeps_the_old_lines_and_types_the_new_one() -> Result {
        let (mut app, layer) = app_with_run(20, 5, "one\ntwo\nthree", false, 10.0)?;
        tick(&mut app, 10.0);
        assert_eq!(finished(&app), 1);
        app.world_mut()
            .get_mut::<WrappedText>(layer)
            .expect("the layer has wrapped text")
            .set_text("two\nthree\nfour");
        tick(&mut app, 0.0);
        // "two\nthree" is 9 characters and stays shown.
        assert_eq!(visible(&app, layer), Some(9));
        assert_eq!(finished(&app), 1);
        tick(&mut app, 10.0);
        assert_eq!(visible(&app, layer), None);
        assert_eq!(finished(&app), 2);
        Ok(())
    }

    #[test]
    fn growing_after_a_skip_keeps_the_old_characters_shown() -> Result {
        let (mut app, layer) = app_with_run(20, 5, "abcdef", false, 1.0)?;
        tick(&mut app, 0.5);
        edit_run(&mut app, layer, TypewriterRun::skip);
        tick(&mut app, 0.0);
        assert!(run(&app, layer).is_done());
        app.world_mut()
            .get_mut::<WrappedText>(layer)
            .expect("the layer has wrapped text")
            .set_text("abcdefgh");
        tick(&mut app, 0.0);
        assert_eq!(visible(&app, layer), Some(6));
        tick(&mut app, 0.5);
        assert_eq!(visible(&app, layer), Some(6));
        tick(&mut app, 1.0);
        assert_eq!(visible(&app, layer), Some(7));
        Ok(())
    }

    #[test]
    fn appending_every_frame_does_not_stall_the_typing() -> Result {
        let (mut app, layer) = app_with_run(40, 5, "a", false, 2.0)?;
        let mut text = String::from("a");
        for _ in 0..10 {
            text.push('b');
            app.world_mut()
                .get_mut::<WrappedText>(layer)
                .expect("the layer has wrapped text")
                .set_text(text.clone());
            tick(&mut app, 0.2);
        }
        // Two seconds at two characters a second: four characters, though the text grew each frame.
        assert!(matches!(visible(&app, layer), Some(4..=5)));
        Ok(())
    }

    #[test]
    fn a_restart_followed_by_growth_before_the_update_still_retypes() -> Result {
        let (mut app, layer) = app_with_run(20, 5, "abc", false, 10.0)?;
        tick(&mut app, 5.0);
        assert!(run(&app, layer).is_done());
        edit_run(&mut app, layer, TypewriterRun::restart);
        app.world_mut()
            .get_mut::<WrappedText>(layer)
            .expect("the layer has wrapped text")
            .push_plain_line("def");
        tick(&mut app, 0.0);
        assert_eq!(visible(&app, layer), Some(0));
        Ok(())
    }

    #[test]
    fn a_text_that_is_not_a_line_trimmed_continuation_restarts() -> Result {
        let (mut app, layer) = app_with_run(20, 5, "one\ntwo", false, 10.0)?;
        tick(&mut app, 10.0);
        app.world_mut()
            .get_mut::<WrappedText>(layer)
            .expect("the layer has wrapped text")
            .set_text("twelve\nxxx");
        tick(&mut app, 0.0);
        assert_eq!(visible(&app, layer), Some(0));
        assert_eq!(finished(&app), 1);
        Ok(())
    }

    #[test]
    fn continuation_offsets_try_the_whole_text_then_each_line_boundary() {
        assert_eq!(continuation_offset("ab", "abc"), Some(0));
        assert_eq!(continuation_offset("a\nb\nc", "b\nc\nd"), Some(2));
        assert_eq!(continuation_offset("a\nb\nc", "c\nd"), Some(4));
        assert_eq!(continuation_offset("a\nb", "x\nb"), None);
        assert_eq!(continuation_offset("", "abc"), None);
    }

    #[test]
    fn a_line_trimmed_continuation_must_end_at_a_line_break() {
        assert_eq!(continuation_offset("Yes\nNo", "No\nOrc!"), Some(4));
        assert_eq!(continuation_offset("Yes\nNo", "No"), Some(4));
        assert_eq!(continuation_offset("Yes\nNo", "No, never!"), None);
        // The whole-prefix rule is unchanged: any text that starts with the old text continues.
        assert_eq!(continuation_offset("Yes", "Yes, indeed"), Some(0));
    }

    #[test]
    fn a_next_line_that_starts_like_the_old_tail_restarts_the_reveal() -> Result {
        let (mut app, layer) = app_with_run(20, 5, "Yes\nNo", false, 10.0)?;
        tick(&mut app, 10.0);
        assert!(run(&app, layer).is_done());
        app.world_mut()
            .get_mut::<WrappedText>(layer)
            .expect("the layer has wrapped text")
            .set_text("No, never!");
        tick(&mut app, 0.0);
        assert_eq!(visible(&app, layer), Some(0));
        Ok(())
    }

    #[test]
    fn a_text_that_grew_keeps_typing_and_a_restart_types_it_again() -> Result {
        let (mut app, layer) = app_with_run(20, 2, "abcdef", false, 10.0)?;
        tick(&mut app, 0.25);
        assert_eq!(visible(&app, layer), Some(2));
        app.world_mut()
            .get_mut::<WrappedText>(layer)
            .expect("the layer has wrapped text")
            .set_text("abcdef ghijkl");
        tick(&mut app, 0.0);
        assert_eq!(visible(&app, layer), Some(2));
        edit_run(&mut app, layer, TypewriterRun::restart);
        tick(&mut app, 0.0);
        assert_eq!(visible(&app, layer), Some(0));
        Ok(())
    }

    #[test]
    fn anchored_text_reveals_from_its_first_drawn_line() -> Result {
        let (mut app, layer) = app_with_run(3, 2, FIVE_LINES, false, 1.0)?;
        app.world_mut()
            .get_mut::<WrappedText>(layer)
            .expect("the layer has wrapped text")
            .set_anchored_to_bottom(true);
        tick(&mut app, 0.0);
        // Five lines on two rows: the first drawn line is the fourth, starting at character 12.
        tick(&mut app, 2.5);
        assert_eq!(visible(&app, layer), Some(14));
        tick(&mut app, 20.0);
        assert!(run(&app, layer).is_done());
        Ok(())
    }

    #[test]
    fn a_panel_resize_in_post_update_keeps_paging_and_the_reveal_consistent() -> Result {
        use crate::terminal::PanelSystems;

        let (mut app, layer) = app_with_run(3, 2, FIVE_LINES, true, 1.0)?;
        tick(&mut app, 0.0);
        tick(&mut app, 20.0);
        assert_eq!(finished(&app), 1);
        app.add_systems(
            PostUpdate,
            (|mut writers: Query<crate::terminal::GridWriter>| {
                for mut writer in &mut writers {
                    if writer.height() != 4 {
                        writer.resize(3, 4, Cell::default());
                    }
                }
            })
            .in_set(PanelSystems::Sizing),
        );
        tick(&mut app, 0.0);
        let paging = app
            .world()
            .get::<PagedText>(layer)
            .expect("the layer has paging");
        assert_eq!(paging.lines_per_page(), 4);
        assert_eq!(paging.page_count(), 2);
        assert!(run(&app, layer).is_done());
        assert_eq!(visible(&app, layer), None);
        assert_eq!(finished(&app), 1);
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
