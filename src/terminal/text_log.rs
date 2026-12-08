//! A roguelike message log: the last few messages in one component, newest at the bottom.

use std::collections::VecDeque;

use bevy::{ecs::reflect::ReflectComponent, prelude::*};
use bevy_save_state::SaveStateAppExt;

use super::{StyledText, StyledTextParser, WrappedText, WrappedTextSystems};

/// The last messages of a game, drawn newest at the bottom of its layer, with old rows scrolling
/// off the top.
///
/// Put it on a text layer (a grid, usually with a [`Panel`](super::Panel)). It requires a
/// [`WrappedText`], which it fills with one message per line, so messages wrap at the layer's
/// width, use the game's [`TextStyles`](super::TextStyles) markup, and sit on the bottom content
/// row (inside the frame of a framed panel). While the messages need fewer rows than fit, blank
/// rows stay above them; when long messages wrap to more rows than fit, the oldest rows are hidden.
/// Do not set the text of that `WrappedText` yourself: the log replaces it whenever the messages
/// change. The change shows in the layer drawn the same frame when your system runs
/// `.before(WrappedTextSystems::Layout)`, and in the next frame otherwise.
///
/// Each message is parsed on its own, so a tag left open in one message does not color the next.
///
/// The log owns its layer's drawing and always draws bottom-anchored. Do not combine it with
/// [`PagedText`](super::PagedText), `first_line` scrolling, or a typewriter reveal on the same
/// entity: the anchor ignores the first line, and the other two set the text or the first line
/// themselves.
///
/// The component keeps only markup strings, so it is saved by savestates, and the `WrappedText`
/// is rebuilt from it after a load.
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
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component)]
#[require(WrappedText)]
pub struct TextLog {
    messages: VecDeque<String>,
    capacity: usize,
}

impl TextLog {
    /// An empty log that keeps the last `capacity` messages. A capacity of 0 keeps nothing: every
    /// pushed message is dropped at once, so the log stays empty.
    #[must_use]
    pub const fn new(capacity: usize) -> Self {
        Self {
            messages: VecDeque::new(),
            capacity,
        }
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
        self.messages.push_back(markup.into());
        while self.messages.len() > self.capacity {
            self.messages.pop_front();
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

/// Sets the text of every log's `WrappedText` from its messages, and anchors it to the bottom.
/// A log that changed, was just added, or was just loaded (its `WrappedText` is new) is refreshed,
/// and so is every log when the game's `TextStyles` change. Each message is parsed on its own, so
/// a tag left open in one message never colors the next.
fn fill_wrapped_text_from_logs(
    mut parser: StyledTextParser,
    mut logs: Query<(Ref<TextLog>, &mut WrappedText)>,
) {
    let restyled = parser.styles_changed();
    for (log, mut wrapped) in &mut logs {
        if !(restyled || log.is_changed() || wrapped.is_added()) {
            continue;
        }
        let mut text = StyledText::default();
        for message in log.messages() {
            text.push_line(&parser.parse(message));
        }
        wrapped.set_anchored_to_bottom(true);
        wrapped.set_text(text);
    }
}

/// Registers the savestate data and the system of [`TextLog`].
pub(super) fn add_text_log_support(app: &mut App) {
    app.register_saved_component::<TextLog>()
        // Filled from the log, so a savestate never holds it.
        .register_rebuilt_component::<WrappedText>()
        .add_systems(
            Update,
            fill_wrapped_text_from_logs.before(WrappedTextSystems::Layout),
        );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::{
        Cell, CellRectangle, GridCanvas, LineStyle, Panel, TerminalGrid,
        wrapped_text::add_wrapped_text_systems,
    };

    fn app_with_log(columns: u32, rows: u32, log: TextLog) -> (App, Entity) {
        let mut app = App::new();
        add_wrapped_text_systems(&mut app);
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
        add_wrapped_text_systems(&mut app);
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
