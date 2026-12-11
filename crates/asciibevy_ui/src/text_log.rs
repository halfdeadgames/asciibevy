//! A roguelike message log: the last few messages in one component, newest at the bottom.

use std::collections::VecDeque;

use asciibevy::{WrappedTextSystems, prelude::*};
use bevy::{ecs::reflect::ReflectComponent, prelude::*};

use crate::save_support::SaveStateAppExt;

/// The last messages of a game, drawn newest at the bottom of its layer, with old rows scrolling
/// off the top.
///
/// Put it on a text layer (a grid, usually with a [`Panel`]). It requires a
/// [`WrappedText`], which it fills with one message per line, so messages wrap at the layer's
/// width, use the game's [`TextStyles`] markup, and sit on the bottom content
/// row (inside the frame of a framed panel). While the messages need fewer rows than fit, blank
/// rows stay above them; when long messages wrap to more rows than fit, the oldest rows are hidden.
/// Do not set the text of that `WrappedText` yourself: the log replaces it whenever the messages
/// change. The change shows in the layer drawn the same frame when your system runs
/// `.before(WrappedTextSystems::Layout)`, and in the next frame otherwise.
///
/// Each message is parsed on its own, so a tag left open in one message does not color the next.
///
/// [`push_or_repeat`](Self::push_or_repeat) merges a message that equals the newest one into it,
/// and the drawn line then ends with a plain " (x2)", " (x3)", and so on. Every message keeps its
/// own count, so the suffix stays after newer messages arrive.
///
/// The log owns its layer's drawing and always draws bottom-anchored. Do not combine it with
/// [`PagedText`], `first_line` scrolling, or a typewriter reveal on the same
/// entity: the anchor ignores the first line, and the other two set the text or the first line
/// themselves.
///
/// The component keeps only markup strings, so it is saved by savestates. The `WrappedText` beside
/// it is saved too, and is filled from the log again right after a load.
///
/// ```ignore
/// commands.spawn((
///     Panel::new(log_area).with_frame(LineStyle::Single),
///     TextLog::new(5),
///     GridFont::SAIKSISTT_8X16,
///     ChildOf(terminal),
/// ));
///
/// fn on_hit(mut log: Single<&mut TextLog>) {
///     log.push("[red]Goblin[/] hits you for [yellow]3[/] damage.");
/// }
/// ```
#[derive(Component, Reflect, Clone, Debug)]
#[reflect(Component)]
#[require(WrappedText)]
pub struct TextLog {
    messages: VecDeque<String>,
    capacity: usize,
    /// For each message, oldest first, how many times it was pushed again in a row, not counting
    /// the first push. It is empty by default, so a savestate made before this field existed loads
    /// with no suffix; a missing entry counts as 0, and every mutator pads or cuts it to the
    /// length of `messages`.
    #[reflect(default)]
    extra_repeats: VecDeque<u32>,
}

/// Equal when the capacity, the messages, and the repeat counts are equal. Counts are compared as
/// read, so a log loaded from an old savestate (no stored counts) equals the same log with zeros.
impl PartialEq for TextLog {
    fn eq(&self, other: &Self) -> bool {
        self.capacity == other.capacity
            && self.messages == other.messages
            && (0..self.messages.len())
                .all(|index| self.repeats_at(index) == other.repeats_at(index))
    }
}

impl TextLog {
    /// An empty log that keeps the last `capacity` messages. A capacity of 0 keeps nothing: every
    /// pushed message is dropped at once, so the log stays empty.
    #[must_use]
    pub const fn new(capacity: usize) -> Self {
        Self {
            messages: VecDeque::new(),
            capacity,
            extra_repeats: VecDeque::new(),
        }
    }

    /// Pads or cuts the repeat counts to one per message, for a log loaded from an older savestate.
    fn align_repeats(&mut self) {
        self.extra_repeats.resize(self.messages.len(), 0);
    }

    /// How many times the message at `index` was pushed in a row, 1 for a missing count.
    fn repeats_at(&self, index: usize) -> u32 {
        self.extra_repeats
            .get(index)
            .copied()
            .unwrap_or(0)
            .saturating_add(1)
    }

    /// Adds `markup` as the newest message and drops the oldest messages beyond the capacity. The
    /// markup is parsed with the game's styles, like any [`WrappedText`] string; text that you did
    /// not write goes through [`push_plain`](Self::push_plain). A `\n` in the message makes more
    /// than one row, still counted as one message.
    ///
    /// Text that comes from players or other outside sources (names they typed, file names) must
    /// go through [`push_plain`](Self::push_plain), or a bracket in it is read as markup. To mix
    /// both, escape only the outside part:
    ///
    /// ```ignore
    /// log.push("[red]Goblin[/] hits you.");
    /// log.push(format!("[green]{}[/] joins you.", StyledText::escape(&player_name)));
    /// ```
    pub fn push(&mut self, markup: impl Into<String>) {
        self.align_repeats();
        self.messages.push_back(markup.into());
        self.extra_repeats.push_back(0);
        self.trim_to_capacity();
    }

    /// Like [`push`](Self::push), but when the newest message equals `markup` exactly, it counts
    /// one more repeat of that message instead of adding a new one. The drawn line then ends with
    /// a plain " (x2)", " (x3)", and so on; [`messages`](Self::messages) still gives the markup
    /// alone. Only the newest message is compared, so an older equal message does not merge. The
    /// comparison is of the exact markup: "[red]hit" and "hit" do not merge. [`push`](Self::push)
    /// and [`push_plain`](Self::push_plain) never merge; they add a message with a fresh count.
    ///
    /// Text from outside sources must be escaped, like for [`push`](Self::push):
    ///
    /// ```ignore
    /// log.push_or_repeat("[red]Goblin[/] hits you.");
    /// log.push_or_repeat("[red]Goblin[/] hits you."); // draws "Goblin hits you. (x2)"
    /// log.push_or_repeat(format!("[green]{}[/] waves.", StyledText::escape(&name)));
    /// ```
    pub fn push_or_repeat(&mut self, markup: impl Into<String>) {
        let markup = markup.into();
        self.align_repeats();
        if self.messages.back() == Some(&markup)
            && let Some(newest) = self.extra_repeats.back_mut()
        {
            *newest = newest.saturating_add(1);
        } else {
            self.push(markup);
        }
    }

    /// How many times the newest message was pushed in a row: 1 after a plain push, more after
    /// [`push_or_repeat`](Self::push_or_repeat) merged equal messages, and 0 when the log is empty.
    #[must_use]
    pub fn newest_repeats(&self) -> u32 {
        match self.messages.len().checked_sub(1) {
            Some(newest) => self.repeats_at(newest),
            None => 0,
        }
    }

    /// Sets how many messages the log keeps and drops the oldest messages beyond it, like
    /// [`push`](Self::push) does. Use it when the log panel is resized.
    ///
    /// ```ignore
    /// log.set_capacity(panel_rows); // after the panel grew or shrank
    /// ```
    pub fn set_capacity(&mut self, capacity: usize) {
        self.align_repeats();
        self.capacity = capacity;
        self.trim_to_capacity();
    }

    fn trim_to_capacity(&mut self) {
        while self.messages.len() > self.capacity {
            self.messages.pop_front();
            self.extra_repeats.pop_front();
        }
    }

    /// Adds `text` as the newest message exactly as typed: its brackets show as brackets, not as
    /// tags. Use it for names and other text that the player wrote.
    ///
    /// ```ignore
    /// log.push_plain(&player_name); // "[Bob]" shows as "[Bob]"
    /// ```
    pub fn push_plain(&mut self, text: impl AsRef<str>) {
        self.push(StyledText::escape(text.as_ref()));
    }

    /// Removes every message.
    pub fn clear(&mut self) {
        self.messages.clear();
        self.extra_repeats.clear();
    }

    /// The messages as markup, oldest first, so the last item is the one drawn at the bottom.
    pub fn messages(&self) -> impl Iterator<Item = &str> {
        self.messages.iter().map(String::as_str)
    }

    /// How many messages the log holds now, at most [`capacity`](Self::capacity).
    #[must_use]
    pub fn len(&self) -> usize {
        self.messages.len()
    }

    /// Whether the log holds no message.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.messages.is_empty()
    }

    /// How many messages the log keeps.
    #[must_use]
    pub const fn capacity(&self) -> usize {
        self.capacity
    }
}

/// The most tags a message can leave open that [`parse_with_repeats`] will close.
const MAXIMUM_OPEN_TAGS: usize = 32;

/// Parses `markup` followed by the plain text " (xN)" on the same line. `StyledText` cannot append
/// to a line, so the tags the message left open are closed in the markup first (each extra `[/]`
/// closes one, and the first one that is too many adds a problem), and the suffix is escaped.
fn parse_with_repeats(parser: &mut StyledTextParser, markup: &str, repeats: u32) -> StyledText {
    let problems = parser.parse(markup).problems().len();
    let mut closes = String::new();
    for _ in 0..MAXIMUM_OPEN_TAGS {
        let more = format!("{closes}[/]");
        if parser.parse(&format!("{markup}{more}")).problems().len() > problems {
            break;
        }
        closes = more;
    }
    let suffix = StyledText::escape(&format!(" (x{repeats})"));
    parser.parse(&format!("{markup}{closes}{suffix}"))
}

/// Sets the text of every log's `WrappedText` from its messages, and anchors it to the bottom.
/// A log that changed, was just added, or was just loaded (its `WrappedText` is new) is refreshed,
/// and so is every log when the game's `TextStyles` change. Each message is parsed on its own, so
/// a tag left open in one message never colors the next.
fn fill_wrapped_text_from_logs(
    styles: Res<TextStyles>,
    mut parser: StyledTextParser,
    mut logs: Query<(Ref<TextLog>, &mut WrappedText)>,
) {
    let restyled = styles.is_changed();
    for (log, mut wrapped) in &mut logs {
        if !(restyled || log.is_changed() || wrapped.is_added()) {
            continue;
        }
        let mut text = StyledText::default();
        for (index, message) in log.messages().enumerate() {
            let repeats = log.repeats_at(index);
            if repeats > 1 {
                text.push_line(&parse_with_repeats(&mut parser, message, repeats));
            } else {
                text.push_line(&parser.parse(message));
            }
        }
        wrapped.set_anchored_to_bottom(true);
        wrapped.set_text(text);
    }
}

/// Registers the savestate data and the system of [`TextLog`].
pub(super) fn add_text_log_support(app: &mut App) {
    app.register_saved_component::<TextLog>().add_systems(
        Update,
        fill_wrapped_text_from_logs.before(WrappedTextSystems::Layout),
    );
}

#[cfg(test)]
mod tests {
    use bevy::reflect::{FromReflect, structs::Struct};

    use super::*;

    fn app_with_log(columns: u32, rows: u32, log: TextLog) -> (App, Entity) {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, HeadlessTerminalPlugin));
        add_text_log_support(&mut app);
        let canvas = GridCanvas::new(columns, rows, Cell::default());
        let layer = app
            .world_mut()
            .spawn((TerminalGrid::from(canvas), log))
            .id();
        (app, layer)
    }

    fn row_text(app: &App, layer: Entity, row: i32, length: i32) -> String {
        let grid = app
            .world()
            .get::<TerminalGrid>(layer)
            .expect("the layer has a grid");
        (0..length)
            .map(|column| {
                grid.get(IVec2::new(column, row))
                    .map_or('?', |cell| cell.glyph())
            })
            .collect()
    }

    fn push_to(app: &mut App, layer: Entity, markup: &str) {
        app.world_mut()
            .get_mut::<TextLog>(layer)
            .expect("the layer has a log")
            .push(markup);
    }

    fn push_or_repeat_to(app: &mut App, layer: Entity, markup: &str) {
        app.world_mut()
            .get_mut::<TextLog>(layer)
            .expect("the layer has a log")
            .push_or_repeat(markup);
    }

    #[test]
    fn the_capacity_drops_the_oldest_message() {
        let mut log = TextLog::new(2);
        log.push("a");
        log.push(String::from("b"));
        log.push("c");
        assert_eq!(log.messages().collect::<Vec<_>>(), ["b", "c"]);
        assert_eq!(log.len(), 2);
        assert_eq!(log.capacity(), 2);
        log.clear();
        assert!(log.is_empty());
    }

    #[test]
    fn a_tag_left_open_in_one_message_does_not_color_the_next() {
        let mut log = TextLog::new(3);
        log.push("[red]hit");
        log.push("next");
        let (mut app, layer) = app_with_log(8, 3, log);
        app.update();
        let wrapped = app
            .world()
            .get::<WrappedText>(layer)
            .expect("the layer has wrapped text");
        assert_eq!(wrapped.text().plain_text(), "hit\nnext");
        assert!(wrapped.text().problems().is_empty());
        let highlights = wrapped.text().highlights();
        assert_eq!(highlights.len(), 1);
        assert_eq!(highlights[0].characters(), &(0..3));
    }

    #[test]
    fn a_capacity_of_zero_keeps_nothing() {
        let mut log = TextLog::new(0);
        log.push("a");
        assert!(log.is_empty());
    }

    #[test]
    fn equal_messages_in_a_row_count_their_repeats() {
        let mut log = TextLog::new(5);
        assert_eq!(log.newest_repeats(), 0);
        log.push_or_repeat("hit");
        assert_eq!(log.newest_repeats(), 1);
        log.push_or_repeat("hit");
        assert_eq!(log.newest_repeats(), 2);
        log.push_or_repeat("hit");
        assert_eq!(log.newest_repeats(), 3);
        assert_eq!(log.messages().collect::<Vec<_>>(), ["hit"]);
    }

    #[test]
    fn an_older_merged_message_keeps_its_count() {
        let mut log = TextLog::new(5);
        log.push_or_repeat("hit");
        log.push_or_repeat("hit");
        log.push_or_repeat("miss");
        assert_eq!(log.newest_repeats(), 1);
        assert_eq!(log.repeats_at(0), 2);
        log.set_capacity(2);
        log.push("last");
        assert_eq!(log.repeats_at(0), 1);
        assert_eq!(log.len(), 2);
    }

    #[test]
    fn an_older_merged_line_keeps_its_suffix_after_a_newer_message() {
        let (mut app, layer) = app_with_log(20, 3, TextLog::new(5));
        push_or_repeat_to(&mut app, layer, "hit");
        push_or_repeat_to(&mut app, layer, "hit");
        push_or_repeat_to(&mut app, layer, "miss");
        app.update();
        assert_eq!(row_text(&app, layer, 1, 8), "hit (x2)");
        assert_eq!(row_text(&app, layer, 2, 8), "miss    ");
    }

    #[test]
    fn a_different_message_starts_a_fresh_count() {
        let mut log = TextLog::new(5);
        log.push_or_repeat("hit");
        log.push_or_repeat("hit");
        log.push_or_repeat("miss");
        assert_eq!(log.newest_repeats(), 1);
        log.push_or_repeat("hit");
        assert_eq!(log.newest_repeats(), 1);
        assert_eq!(log.len(), 3);
    }

    #[test]
    fn push_and_clear_reset_the_count() {
        let mut log = TextLog::new(5);
        log.push_or_repeat("hit");
        log.push_or_repeat("hit");
        log.push("hit");
        assert_eq!(log.newest_repeats(), 1);
        assert_eq!(log.len(), 2);
        log.push_or_repeat("hit");
        log.clear();
        assert_eq!(log.newest_repeats(), 0);
        log.push_or_repeat("hit");
        assert_eq!(log.newest_repeats(), 1);
    }

    #[test]
    fn a_capacity_of_zero_keeps_no_repeat() {
        let mut log = TextLog::new(0);
        log.push_or_repeat("hit");
        log.push_or_repeat("hit");
        assert!(log.is_empty());
        assert_eq!(log.newest_repeats(), 0);
    }

    #[test]
    fn shrinking_the_capacity_drops_the_oldest_messages() {
        let mut log = TextLog::new(4);
        for message in ["a", "b", "c", "c"] {
            log.push_or_repeat(message);
        }
        log.set_capacity(2);
        assert_eq!(log.messages().collect::<Vec<_>>(), ["b", "c"]);
        assert_eq!(log.capacity(), 2);
        assert_eq!(log.newest_repeats(), 2);
        log.set_capacity(0);
        assert!(log.is_empty());
        assert_eq!(log.newest_repeats(), 0);
    }

    #[test]
    fn growing_the_capacity_keeps_every_message() {
        let mut log = TextLog::new(2);
        log.push("a");
        log.push("b");
        log.set_capacity(5);
        assert_eq!(log.messages().collect::<Vec<_>>(), ["a", "b"]);
        log.push("c");
        assert_eq!(log.len(), 3);
    }

    #[test]
    fn a_repeated_message_draws_its_count_after_the_text() {
        let mut log = TextLog::new(3);
        log.push_or_repeat("[red]Goblin[/] hits.");
        log.push_or_repeat("[red]Goblin[/] hits.");
        let (mut app, layer) = app_with_log(20, 2, log);
        app.update();
        assert_eq!(row_text(&app, layer, 1, 18), "Goblin hits. (x2) ");
        let wrapped = app
            .world()
            .get::<WrappedText>(layer)
            .expect("the layer has wrapped text");
        assert!(wrapped.text().problems().is_empty());
        let highlights = wrapped.text().highlights();
        assert_eq!(highlights.len(), 1);
        assert_eq!(highlights[0].characters(), &(0..6));
    }

    #[test]
    fn the_count_is_not_colored_by_a_tag_left_open() {
        let mut log = TextLog::new(3);
        log.push_or_repeat("[red]hit");
        log.push_or_repeat("[red]hit");
        let (mut app, layer) = app_with_log(20, 2, log);
        app.update();
        let wrapped = app
            .world()
            .get::<WrappedText>(layer)
            .expect("the layer has wrapped text");
        assert_eq!(wrapped.text().plain_text(), "hit (x2)");
        assert!(wrapped.text().problems().is_empty());
        let highlights = wrapped.text().highlights();
        assert_eq!(highlights.len(), 1);
        assert_eq!(highlights[0].characters(), &(0..3));
    }

    #[test]
    fn a_log_saved_before_repeats_existed_loads_without_a_suffix() {
        let mut original = TextLog::new(3);
        original.push("hit");
        let mut old_shape = original
            .to_dynamic_struct()
            .expect("a text log converts to a dynamic struct");
        old_shape
            .remove_by_name("extra_repeats")
            .expect("the repeat field exists before it is removed");
        let loaded = TextLog::from_reflect(&old_shape).expect("the new field takes its default");
        assert_eq!(loaded.newest_repeats(), 1);
        assert_eq!(
            loaded.messages().collect::<Vec<_>>(),
            original.messages().collect::<Vec<_>>()
        );
        assert_eq!(loaded, original);
    }

    #[test]
    fn a_plain_message_shows_its_brackets() {
        let mut log = TextLog::new(3);
        log.push_plain("[Bob] waves");
        assert_eq!(log.messages().next(), Some("[[Bob] waves"));
        let (mut app, layer) = app_with_log(12, 2, log);
        app.update();
        assert_eq!(row_text(&app, layer, 1, 11), "[Bob] waves");
    }

    #[test]
    fn few_messages_sit_on_the_bottom_row_with_blank_rows_above() {
        let (mut app, layer) = app_with_log(8, 4, TextLog::new(5));
        push_to(&mut app, layer, "one");
        push_to(&mut app, layer, "two");
        app.update();
        assert_eq!(row_text(&app, layer, 0, 3), "   ");
        assert_eq!(row_text(&app, layer, 1, 3), "   ");
        assert_eq!(row_text(&app, layer, 2, 3), "one");
        assert_eq!(row_text(&app, layer, 3, 3), "two");
    }

    #[test]
    fn a_new_message_shows_on_the_next_update_at_the_bottom() {
        let (mut app, layer) = app_with_log(8, 2, TextLog::new(5));
        app.update();
        for message in ["aa", "bb", "cc"] {
            push_to(&mut app, layer, message);
            app.update();
            assert_eq!(row_text(&app, layer, 1, 2), message);
        }
        assert_eq!(row_text(&app, layer, 0, 2), "bb");
    }

    #[test]
    fn wrapped_overflow_hides_the_oldest_rows() {
        let (mut app, layer) = app_with_log(3, 3, TextLog::new(5));
        push_to(&mut app, layer, "old");
        push_to(&mut app, layer, "aaa bbb ccc");
        app.update();
        assert_eq!(row_text(&app, layer, 0, 3), "aaa");
        assert_eq!(row_text(&app, layer, 1, 3), "bbb");
        assert_eq!(row_text(&app, layer, 2, 3), "ccc");
    }

    #[test]
    fn it_works_inside_a_frame() {
        let panel = Panel::new(CellRectangle::new(0, 0, 7, 4)).with_frame(LineStyle::Single);
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, HeadlessTerminalPlugin));
        add_text_log_support(&mut app);
        let canvas = GridCanvas::new(7, 4, Cell::default());
        let layer = app
            .world_mut()
            .spawn((TerminalGrid::from(canvas), panel, TextLog::new(5)))
            .id();
        push_to(&mut app, layer, "one");
        app.update();
        assert_eq!(row_text(&app, layer, 0, 7), "┌─────┐");
        assert_eq!(row_text(&app, layer, 1, 7), "│     │");
        // The bottom content row is row 2, just above the bottom frame line.
        assert_eq!(row_text(&app, layer, 2, 7), "│one  │");
        assert_eq!(row_text(&app, layer, 3, 7), "└─────┘");
    }

    #[test]
    fn a_full_log_that_drops_its_oldest_message_keeps_typing_the_new_one() {
        use std::time::Duration;

        use bevy::time::TimeUpdateStrategy;

        let mut log = TextLog::new(2);
        log.push("one");
        log.push("two");
        let (mut app, layer) = app_with_log(8, 4, log);
        app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
            100,
        )));
        app.world_mut()
            .entity_mut(layer)
            .insert(TypewriterRun::per_second(10.0).expect("the speed is valid"));
        for _ in 0..30 {
            app.update();
        }
        let run = |app: &App| {
            app.world()
                .get::<TypewriterRun>(layer)
                .expect("the layer has a run")
                .is_done()
        };
        assert!(run(&app));
        // "one" falls off the log, so the text "one\ntwo" becomes "two\nthree".
        push_to(&mut app, layer, "three");
        app.update();
        let shown = app
            .world()
            .get::<WrappedText>(layer)
            .expect("the layer has wrapped text")
            .visible_characters();
        // "two" stays shown, and only a character or two of the new message has typed.
        assert!(matches!(shown, Some(3..=5)), "{shown:?}");
        assert!(!run(&app));
        for _ in 0..30 {
            app.update();
        }
        assert!(run(&app));
    }

    #[test]
    fn inserting_the_log_again_rebuilds_the_wrapped_text() {
        let (mut app, layer) = app_with_log(8, 2, TextLog::new(5));
        push_to(&mut app, layer, "kept");
        app.update();
        let mut restored = TextLog::new(5);
        restored.push("back");
        app.world_mut().entity_mut(layer).insert(restored);
        app.update();
        assert_eq!(row_text(&app, layer, 1, 4), "back");
        assert_eq!(row_text(&app, layer, 0, 4), "    ");
    }
}
