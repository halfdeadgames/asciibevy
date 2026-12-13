//! Wrapped text that lives on a grid layer and draws itself.
//!
//! A [`WrappedText`] component keeps the text, the wrap rules, and the paint next to the grid, so
//! the caller never holds a layout in a `Local`. A layout system and a draw system, both in
//! [`WrappedTextSystems`], redraw the layer only when something changed.

use std::ops::Range;

use bevy::{
    ecs::{entity::EntityHashSet, reflect::ReflectComponent},
    prelude::*,
    reflect::{ReflectDeserialize, ReflectSerialize},
};

use super::{
    CellEffectRegistry, CellEffects, CellPaint, CellRectangle, DrawTarget, GridDrawSystems,
    GridWriter, Hyphenators, Panel, PanelSystems, StyledText, StyledTextParser, TerminalGrid,
    TerminalSystems, TextPaint, TextStyles, WrapLayout, WrapRules, panel::content_area,
    text_layout::HyphenatorLookup,
};
use crate::save_support::SaveStateAppExt;

/// The text given to [`WrappedText::new`] and [`WrappedText::set_text`]: markup that the game's
/// [`TextStyles`] parse, or a [`StyledText`] that is used exactly as given.
///
/// You rarely name this type: pass a `&str` or `String` of markup, or a [`StyledText`].
#[derive(Reflect, Clone, Debug, PartialEq)]
pub struct TextSource(SourceKind);

#[derive(Reflect, Clone, Debug, PartialEq)]
enum SourceKind {
    Markup(String),
    Styled(StyledText),
}

impl From<&str> for TextSource {
    /// Markup that is parsed with the game's [`TextStyles`] and effect tags.
    fn from(markup: &str) -> Self {
        Self(SourceKind::Markup(markup.to_owned()))
    }
}

impl From<&String> for TextSource {
    /// Markup that is parsed with the game's [`TextStyles`] and effect tags.
    fn from(markup: &String) -> Self {
        Self(SourceKind::Markup(markup.clone()))
    }
}

impl From<String> for TextSource {
    /// Markup that is parsed with the game's [`TextStyles`] and effect tags.
    fn from(markup: String) -> Self {
        Self(SourceKind::Markup(markup))
    }
}

impl From<StyledText> for TextSource {
    /// Text that is already parsed (or made with [`StyledText::plain`]); it is used as given.
    fn from(text: StyledText) -> Self {
        Self(SourceKind::Styled(text))
    }
}

impl From<&str> for StyledText {
    /// Parses `markup` exactly like [`StyledText::new`]. Use [`StyledText::plain`] to show text
    /// with brackets as written.
    fn from(markup: &str) -> Self {
        Self::new(markup)
    }
}

impl From<String> for StyledText {
    /// Parses `markup` exactly like [`StyledText::new`]. Use [`StyledText::plain`] to show text
    /// with brackets as written.
    fn from(markup: String) -> Self {
        Self::new(&markup)
    }
}

/// Ordering labels for the systems that lay out and draw [`WrappedText`]. Both run in `Update`;
/// order your own systems `.before(WrappedTextSystems::Layout)` to have a change drawn this frame.
/// A text whose layer was resized later in the frame (a panel sized in `PostUpdate`) is wrapped,
/// paged, revealed, and drawn again in `PostUpdate`, after [`PanelSystems::Sizing`] and before
/// [`TerminalSystems::SyncGrids`], so the resize shows in the same frame.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub enum WrappedTextSystems {
    /// Wraps the text again when the text, the rules, or the layer width changed.
    Layout,
    /// Redraws the layer when anything that shows changed.
    Draw,
}

/// Text that wraps to its grid layer and draws itself. It owns the whole layer: every redraw
/// clears the layer first, so drawing that other code does on the same layer is wiped. Put other
/// drawing on other layers of the stack.
///
/// On a layer whose [`Panel`] has a frame (see [`Panel::with_frame`]), the text wraps and pages in
/// the cells inside the frame, and the frame is drawn on the edge cells after each redraw.
/// [`visible_line_count`](Self::visible_line_count) then counts the rows inside the frame.
///
/// It redraws when its text, rules, paint, first line, or visible-character count changes, or
/// when the layer changes size, and not every frame. By default the rules are
/// [`WrapRules::fill`], which wrap at the layer's width and follow it when it resizes; pass
/// [`WrapRules::width`] to [`with_rules`](Self::with_rules) for an exact width.
///
/// A text given as a string is markup, parsed in the layout pass with the [`TextStyles`] resource,
/// so the styles your game added (a `[heading]` tag, say) work, and so do `[effect=...]` tags. It is
/// parsed again when [`TextStyles`] changes. A tag that is not understood stays in the text as
/// written, as for [`TextStyles::parse`]. A [`StyledText`] you pass is used exactly as given and
/// never parsed again. Until the first layout pass, [`text`](Self::text) of a markup string is
/// empty.
///
/// The layout and the layer size are filled in by the layout pass of [`WrappedTextSystems::Layout`]:
/// right after spawning, [`layout`](Self::layout) has no lines and
/// [`visible_line_count`](Self::visible_line_count) is 0 until that system next runs, and an edit
/// made after `Update` shows next frame. The systems change only internal flags, without
/// marking the component changed, so your own `Changed<WrappedText>` filter sees only your edits.
///
/// ```no_run
/// use asciibevy::prelude::*;
/// use bevy::prelude::*;
///
/// #[derive(Component)]
/// struct Journal;
///
/// fn spawn(mut commands: Commands) {
///     // Markup strings are parsed; the closing tag `[/]` closes the latest open tag.
///     commands.spawn((Journal, WrappedText::new("[yellow]Title[/]\nOnce upon a time...")));
///     // Text that must show brackets as written goes through `StyledText::plain`.
///     let name = "[Bob]";
///     commands.spawn((Journal, WrappedText::new(StyledText::plain(name))));
/// }
///
/// fn edit(mut journal: Query<&mut WrappedText, With<Journal>>) -> Result {
///     journal.single_mut()?.set_text("A new story"); // redraws itself
///     Ok(())
/// }
/// # fn main() {}
/// ```
///
/// Savestates keep the text (markup as the string, which is parsed again with the game's
/// [`TextStyles`] after a load; a [`StyledText`] as it is), the rules, the paint, the first line,
/// the visible-character count, and the bottom anchor. The layout is wrapped and drawn again after
/// a load. Rules with a hyphenator are saved by the hyphenator's name; see [`Hyphenators`]. A
/// `WrappedText` on an entity without a [`TerminalGrid`] draws nothing and logs one warning.
#[derive(Component, Reflect, Clone, Debug)]
#[reflect(Component)]
pub struct WrappedText {
    text: StyledText,
    /// The markup `text` is parsed from, `None` when a `StyledText` was given.
    markup: Option<String>,
    /// Starts true after a load, so saved markup is parsed again with the game's styles.
    #[reflect(ignore)]
    #[reflect(default = "starts_true")]
    needs_parse: bool,
    /// Whether `text` holds a parse of `markup` (not the empty placeholder).
    #[reflect(ignore)]
    markup_parsed: bool,
    /// Lines from `push_line` that wait to be joined with `text` in the parse pass, because one
    /// side is a `StyledText`.
    pending_lines: Vec<TextSource>,
    rules: WrapRules,
    paint: TextPaint,
    first_line: usize,
    visible_characters: Option<usize>,
    /// Counts the text replacements, so the typewriter can tell a new text from an edit of
    /// something else.
    #[reflect(ignore)]
    text_revision: u64,
    #[reflect(ignore)]
    layout: WrapLayout,
    /// The layer size (columns, rows) of the last layout pass, `ZERO` before the first.
    #[reflect(ignore)]
    layer_size: UVec2,
    #[reflect(ignore)]
    #[reflect(default = "starts_true")]
    needs_layout: bool,
    #[reflect(ignore)]
    #[reflect(default = "starts_true")]
    needs_draw: bool,
    /// Whether the last wrapped line sits on the content's bottom row (a message log), ignoring
    /// `first_line`. Lines that do not fit are hidden off the top.
    anchored_to_bottom: bool,
}

impl Default for WrappedText {
    /// Empty text with the defaults of [`new`](Self::new).
    fn default() -> Self {
        Self::new("")
    }
}

impl WrappedText {
    /// Text to wrap: a [`StyledText`] (tags, highlights, and pauses stay, used as given), or a
    /// string of markup that is parsed with the game's [`TextStyles`] and effect tags in the layout
    /// pass. For text that shows brackets as written, pass [`StyledText::plain`]. Starts with fill
    /// rules, white text that keeps the layer's background, the first line at the top, and
    /// everything visible.
    ///
    /// A markup string is parsed in [`WrappedTextSystems::Layout`], so [`text`](Self::text) is empty
    /// until that has run; [`is_parsed`](Self::is_parsed) tells when.
    pub fn new(text: impl Into<TextSource>) -> Self {
        let (text, markup) = match text.into().0 {
            SourceKind::Markup(markup) => (StyledText::default(), Some(markup)),
            SourceKind::Styled(text) => (text, None),
        };
        Self {
            needs_parse: markup.is_some(),
            markup_parsed: false,
            pending_lines: Vec::new(),
            text,
            markup,
            rules: WrapRules::fill(),
            paint: TextPaint::solid(Color::WHITE),
            first_line: 0,
            visible_characters: None,
            text_revision: 0,
            layout: WrapLayout::default(),
            layer_size: UVec2::ZERO,
            needs_layout: true,
            needs_draw: true,
            anchored_to_bottom: false,
        }
    }

    /// Draws the last wrapped line on the bottom content row, with blank rows above short text and
    /// the oldest lines hidden off the top of long text. The anchor is applied in the draw pass, so
    /// it never lags a text change, unlike [`scroll_to_end`](Self::scroll_to_end). While anchored,
    /// the first line set by [`set_first_line`](Self::set_first_line) is not used.
    ///
    /// ```ignore
    /// // A chat box that reads from the bottom up, like a message log.
    /// commands.spawn((WrappedText::new(chat).with_anchored_to_bottom(true), grid));
    /// ```
    pub fn set_anchored_to_bottom(&mut self, anchored: bool) {
        if self.anchored_to_bottom != anchored {
            self.anchored_to_bottom = anchored;
            self.needs_draw = true;
        }
    }

    /// This text drawn from the bottom content row up, as
    /// [`set_anchored_to_bottom`](Self::set_anchored_to_bottom) describes.
    #[must_use]
    pub fn with_anchored_to_bottom(mut self, anchored: bool) -> Self {
        self.set_anchored_to_bottom(anchored);
        self
    }

    /// Whether the last wrapped line is drawn on the bottom content row.
    #[must_use]
    pub fn anchored_to_bottom(&self) -> bool {
        self.anchored_to_bottom
    }

    /// This text with `rules` instead of the fill rules.
    #[must_use]
    pub fn with_rules(mut self, rules: WrapRules) -> Self {
        self.set_rules(rules);
        self
    }

    /// This text with `paint`: a [`CellPaint`], a [`Color`], or a [`TextPaint`]. The highlights of
    /// a [`StyledText`] are added on top.
    #[must_use]
    pub fn with_paint(mut self, paint: impl Into<TextPaint>) -> Self {
        self.set_paint(paint);
        self
    }

    /// This text with `first_line` as the wrapped line drawn at the layer's top row.
    #[must_use]
    pub fn with_first_line(mut self, first_line: usize) -> Self {
        self.set_first_line(first_line);
        self
    }

    /// This text showing only the first `visible_characters` characters. Pass a count, as in
    /// `with_visible_characters(0)` to start hidden, or `None` to show all.
    #[must_use]
    pub fn with_visible_characters(mut self, visible_characters: impl Into<Option<usize>>) -> Self {
        self.set_visible_characters(visible_characters);
        self
    }

    /// The text, with its highlights and pauses.
    ///
    /// For a markup string this is the previous text (empty for a new component) until
    /// [`WrappedTextSystems::Layout`] has run and parsed the markup. Check
    /// [`is_parsed`](Self::is_parsed) before relying on it; it is `true` once `text()` shows the
    /// current text.
    pub const fn text(&self) -> &StyledText {
        &self.text
    }

    /// The markup string that was given to [`new`](Self::new) or [`set_text`](Self::set_text), or
    /// `None` when the text came from a [`StyledText`].
    pub fn markup(&self) -> Option<&str> {
        self.markup.as_deref()
    }

    /// Whether [`text`](Self::text) is the current text: always `true` for a [`StyledText`] source,
    /// and for a markup string `false` from `new` or `set_text` until the next run of
    /// [`WrappedTextSystems::Layout`] has parsed it.
    pub const fn is_parsed(&self) -> bool {
        self.pending_lines.is_empty()
            && (self.markup.is_none() || (self.markup_parsed && !self.needs_parse))
    }

    /// Replaces the text (see [`new`](Self::new) for what is accepted). It wraps and draws again.
    /// For a markup string, [`text`](Self::text) keeps showing the previous text until
    /// [`WrappedTextSystems::Layout`] runs; [`is_parsed`](Self::is_parsed) is `false` until then.
    ///
    /// A [`TypewriterRun`](super::TypewriterRun) on the same entity types the new text from the
    /// start, unless the new plain text continues the old one: it starts with the old text, or
    /// with the old text minus its first whole lines (the kept part must then end at a line
    /// break in the new text: `"Yes\nNo"` to `"No\nOrc!"` continues, `"No, never!"` restarts).
    /// Then a run in progress keeps going, and a
    /// finished run keeps the old characters shown, types only the new ones, and finishes again.
    /// Call [`TypewriterRun::restart`](super::TypewriterRun::restart) to type it again. A text
    /// that is unchanged neither retypes nor finishes again.
    pub fn set_text(&mut self, text: impl Into<TextSource>) {
        self.pending_lines.clear();
        match text.into().0 {
            SourceKind::Markup(markup) => {
                self.markup = Some(markup);
                self.needs_parse = true;
                self.markup_parsed = false;
            }
            SourceKind::Styled(text) => {
                self.text = text;
                self.markup = None;
                self.needs_parse = false;
            }
        }
        self.text_revision = self.text_revision.wrapping_add(1);
        self.needs_layout = true;
        self.needs_draw = true;
    }

    /// Adds `line` (markup or a [`StyledText`], see [`new`](Self::new)) as a new line at the end of
    /// the text, with no blank line first when the text is empty. It wraps and draws again, like
    /// [`set_text`](Self::set_text), and keeps the styling of the old text and of the line.
    ///
    /// Markup pushed onto markup is joined as markup, so it is parsed with the game's
    /// [`TextStyles`] and keeps following them. When either side is a [`StyledText`], both are
    /// parsed in the next [`WrappedTextSystems::Layout`] pass and joined (see
    /// [`StyledText::push_line`]); the text is then a `StyledText` and no longer has markup.
    ///
    /// A string is markup, so a `[` in it starts a tag. Text you did not write (a player's name,
    /// a file name) goes through [`push_plain_line`](Self::push_plain_line) or
    /// [`StyledText::escape`] first. Pushing an empty line onto text that is not empty adds a blank
    /// line.
    ///
    /// A [`TypewriterRun`](super::TypewriterRun) on the same entity does not retype the old text:
    /// a run in progress continues, and a finished run keeps the old text shown, types only the
    /// new line, and finishes again. A push that leaves the plain text unchanged neither retypes
    /// nor finishes again.
    ///
    /// The change shows at the next [`WrappedTextSystems::Layout`] pass, not at once. Until then
    /// [`text`](Self::text) is the old text and [`is_parsed`](Self::is_parsed) is `false`. After a
    /// push that involves a [`StyledText`], [`markup`](Self::markup) is `None` once that pass has
    /// run, and the pushed markup is parsed with the styles of that moment.
    ///
    /// ```ignore
    /// panel.push_line(format!("x {}", capture.glyph));
    /// ```
    pub fn push_line(&mut self, line: impl Into<TextSource>) {
        let line = line.into();
        if self.pending_lines.is_empty()
            && let (Some(existing), SourceKind::Markup(added)) = (&self.markup, &line.0)
        {
            let combined = if existing.is_empty() {
                added.clone()
            } else {
                format!("{existing}\n{added}")
            };
            self.set_text(combined);
            return;
        }
        self.pending_lines.push(line);
        self.text_revision = self.text_revision.wrapping_add(1);
        self.needs_parse = true;
        self.needs_layout = true;
        self.needs_draw = true;
    }

    /// Adds `line` as a new line exactly as typed: its brackets show as they are, not as tags. It
    /// joins like [`push_line`](Self::push_line) (same timing, blank-line rule, and markup
    /// behavior), because it pushes [`StyledText::escape`] of the line.
    ///
    /// ```ignore
    /// log.push_plain_line(&player_name); // "[Bob]" shows as "[Bob]"
    /// ```
    pub fn push_plain_line(&mut self, line: &str) {
        self.push_line(StyledText::escape(line));
    }

    /// How many times the text was replaced. A [`TypewriterRun`](super::TypewriterRun) looks at
    /// the new text when it changes, and restarts unless the text only grew.
    pub(super) const fn text_revision(&self) -> u64 {
        self.text_revision
    }

    /// The wrapped line drawn on the content's top row, for a content `content_height` rows
    /// tall. Negative when the text is anchored to the bottom and shorter than the content, so
    /// blank rows stay above it. The draw pass and the typewriter share this.
    pub(super) fn first_drawn_line(&self, content_height: u32) -> i64 {
        if self.anchored_to_bottom {
            let line_count = i64::try_from(self.layout.line_count()).unwrap_or(i64::MAX);
            line_count - i64::from(content_height)
        } else {
            i64::try_from(self.first_line).unwrap_or(i64::MAX)
        }
    }

    /// [`first_drawn_line`](Self::first_drawn_line) for the content size of the last layout
    /// pass.
    pub(super) fn first_drawn_line_in_layout(&self) -> i64 {
        self.first_drawn_line(self.layer_size.y)
    }

    /// The wrap rules.
    pub const fn rules(&self) -> &WrapRules {
        &self.rules
    }

    /// Replaces the wrap rules. Fill rules take the layer width; exact rules keep their own.
    pub fn set_rules(&mut self, rules: WrapRules) {
        self.rules = rules;
        self.needs_layout = true;
        self.needs_draw = true;
    }

    /// Replaces the paint (see [`with_paint`](Self::with_paint)).
    pub fn set_paint(&mut self, paint: impl Into<TextPaint>) {
        self.paint = paint.into();
        self.needs_draw = true;
    }

    /// The current wrapped lines. Empty until the first layout pass (after spawning, the next run
    /// of [`WrappedTextSystems::Layout`]); an edit made after that is wrapped on the next pass.
    pub const fn layout(&self) -> &WrapLayout {
        &self.layout
    }

    /// The wrapped line drawn at the layer's top row, counting from 0.
    pub const fn first_line(&self) -> usize {
        self.first_line
    }

    /// Replaces the first drawn line, for scrolling and paging. Past the last line the layer
    /// stays empty.
    pub fn set_first_line(&mut self, first_line: usize) {
        if self.first_line != first_line {
            self.first_line = first_line;
            self.needs_draw = true;
        }
    }

    /// Moves the first drawn line by `lines` (positive scrolls down the text, negative up), held
    /// to 0 and [`max_first_line`](Self::max_first_line). Like `max_first_line`, it uses the
    /// layout of the last layout pass, so right after spawning or a text change it holds the line
    /// at 0 until that pass has run. Scrolling while a [`TypewriterRun`](super::TypewriterRun)
    /// is still typing a page is not supported, because the reveal counts from the page start.
    ///
    /// ```ignore
    /// if keys.just_pressed(KeyCode::ArrowDown) {
    ///     journal.scroll_by(1);
    /// }
    /// ```
    pub fn scroll_by(&mut self, lines: isize) {
        let target = self.first_line.saturating_add_signed(lines);
        self.set_first_line(target.min(self.max_first_line()));
    }

    /// Scrolls to the last page: [`first_line`](Self::first_line) becomes
    /// [`max_first_line`](Self::max_first_line), so the last line sits on the bottom row.
    pub fn scroll_to_end(&mut self) {
        self.set_first_line(self.max_first_line());
    }

    /// How many characters are shown, or `None` for all of them.
    pub const fn visible_characters(&self) -> Option<usize> {
        self.visible_characters
    }

    /// Replaces the number of shown characters: `None` draws everything, a count draws the
    /// first `count` characters of the plain text, like a typewriter reveal. Both
    /// `set_visible_characters(0)` and `set_visible_characters(None)` work.
    ///
    /// A [`TypewriterRun`](super::TypewriterRun) on the same entity sets this every frame, so
    /// leave it to the run there.
    pub fn set_visible_characters(&mut self, visible_characters: impl Into<Option<usize>>) {
        let visible_characters = visible_characters.into();
        if self.visible_characters != visible_characters {
            self.visible_characters = visible_characters;
            self.needs_draw = true;
        }
    }

    /// How many wrapped lines fit in the layer: its height in rows, or two fewer inside the frame
    /// of a framed [`Panel`]. It is 0 until the first layout pass (after spawning, the next run of
    /// [`WrappedTextSystems::Layout`]).
    pub const fn visible_line_count(&self) -> usize {
        self.layer_size.y as usize
    }

    /// The largest [`first_line`](Self::first_line) that still fills the page: the line count
    /// minus the visible line count, 0 when everything fits. Like [`layout`](Self::layout), it
    /// is current after the layout pass.
    pub fn max_first_line(&self) -> usize {
        self.layout
            .line_count()
            .saturating_sub(self.visible_line_count())
    }
}

/// Parses the text and the pushed lines that wait for it, and joins them into one `StyledText`
/// that keeps the styling of every part. The text has no markup afterwards.
fn join_pending_lines(wrapped: &mut WrappedText, parser: &mut StyledTextParser) {
    let mut joined = match wrapped.markup.take() {
        Some(markup) => parser.parse(&markup),
        None => std::mem::take(&mut wrapped.text),
    };
    for line in std::mem::take(&mut wrapped.pending_lines) {
        match line.0 {
            SourceKind::Markup(markup) => joined.push_line(&parser.parse(&markup)),
            SourceKind::Styled(styled) => joined.push_line(&styled),
        }
    }
    wrapped.text = joined;
    wrapped.markup_parsed = false;
    wrapped.needs_parse = false;
    wrapped.needs_layout = true;
    wrapped.needs_draw = true;
}

/// Parses the markup of every text built from a string, with the game's styles and effect tags:
/// new or replaced markup, and all markup again when [`TextStyles`] changed.
fn parse_wrapped_text_markup(mut parser: StyledTextParser, mut texts: Query<&mut WrappedText>) {
    let styles_changed = parser.styles_changed();
    for mut wrapped in &mut texts {
        // Parsing is internal bookkeeping, so it must not count as a change of the component.
        let wrapped = wrapped.bypass_change_detection();
        if !wrapped.pending_lines.is_empty() {
            join_pending_lines(wrapped, &mut parser);
            continue;
        }
        // A `StyledText` was given, which is used as it is.
        let Some(markup) = wrapped.markup.as_deref() else {
            continue;
        };
        if !(wrapped.needs_parse || styles_changed) {
            continue;
        }
        let parsed = parser.parse(markup);
        // A reparse that changes what shows (a tag that became understood) is a new text for a
        // typewriter and for paging.
        if wrapped.markup_parsed && parsed.plain_text() != wrapped.text.plain_text() {
            wrapped.text_revision = wrapped.text_revision.wrapping_add(1);
        }
        wrapped.text = parsed;
        wrapped.markup_parsed = true;
        wrapped.needs_parse = false;
        wrapped.needs_layout = true;
        wrapped.needs_draw = true;
    }
}

/// What the layout pass reads and writes on a text layer: the text, its grid, and the panel whose
/// frame the text fits inside.
type WrappedTextLayoutData = (
    &'static mut WrappedText,
    &'static TerminalGrid,
    Option<Ref<'static, Panel>>,
);

/// Wraps again when the text, the rules, or the content width changed, and notes the content size:
/// the layer's size, or the size inside the frame of its [`Panel`].
fn lay_out_wrapped_text(mut texts: Query<WrappedTextLayoutData>) {
    for (mut wrapped, grid, panel) in &mut texts {
        // The flags are internal bookkeeping, so they must not count as a change of the component.
        let wrapped = wrapped.bypass_change_detection();
        // A restyled or removed frame moves no cell of the content, but the frame must be redrawn.
        if panel.as_ref().is_some_and(DetectChanges::is_changed) {
            wrapped.needs_draw = true;
        }
        lay_out_one_text(wrapped, grid, panel.as_deref());
    }
}

/// Wraps one text again when its text, rules, or content width changed, and notes the content
/// size.
fn lay_out_one_text(wrapped: &mut WrappedText, grid: &TerminalGrid, panel: Option<&Panel>) {
    let area = CellRectangle::new(0, 0, grid.width(), grid.height());
    let size = content_area(panel, area).size();
    if size.x == 0 {
        // A framed layer so narrow that nothing is left inside still draws its frame: note the
        // empty content size and skip only the wrap, which runs when the width returns.
        if grid.width() > 0 && size != wrapped.layer_size {
            wrapped.layer_size = size;
            wrapped.needs_draw = true;
        }
        if grid.width() == 0 {
            // Forget the width, so the return to the old width looks like a change and draws. The
            // height stays, so paging and the reveal keep their page size while collapsed.
            wrapped.layer_size.x = 0;
        }
        // A panel layer is 0 cells wide until its first sizing pass; laying out at the minimum
        // width of 1 would run a pointless hyphenation pass. Wait, keeping the pending flags.
        return;
    }
    if size == wrapped.layer_size && !wrapped.needs_layout {
        return;
    }
    if wrapped.needs_layout || size.x != wrapped.layer_size.x {
        let WrappedText {
            layout,
            text,
            rules,
            ..
        } = &mut *wrapped;
        // Fill rules wrap at the content width; the grid still decides how wide characters count.
        let rules = rules.clone().resolved_in(size.x);
        layout.lay_out(
            text.plain_text(),
            &rules.with_wide_characters(grid.wide_characters()),
        );
        wrapped.needs_layout = false;
    }
    wrapped.layer_size = size;
    wrapped.needs_draw = true;
}

/// The texts that [`relay_out_resized_wrapped_text`] laid out again in this frame's `PostUpdate`,
/// for the paging and typewriter passes that follow it.
#[derive(Resource, Default)]
pub(super) struct RelaidOutTexts(pub(super) Vec<Entity>);

/// Orders the second pass of `PostUpdate`, which shows a resize of this frame at once: after the
/// panels were sized, before the grids are copied to the screen.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum RelayoutPass {
    /// Wraps again the texts whose layer size changed.
    Layout,
    /// Applies the paging of those texts.
    Paging,
    /// Sets the visible characters of the typewriters of those texts.
    Reveal,
    /// Redraws the texts that changed.
    Draw,
}

/// Wraps again every text whose content size differs from the size it was wrapped for, which
/// happens when a panel was sized after the `Update` pass, and lists them in [`RelaidOutTexts`].
fn relay_out_resized_wrapped_text(
    mut relaid_out: ResMut<RelaidOutTexts>,
    mut texts: Query<(Entity, &mut WrappedText, &TerminalGrid, Option<&Panel>)>,
) {
    relaid_out.0.clear();
    for (entity, mut wrapped, grid, panel) in &mut texts {
        let area = CellRectangle::new(0, 0, grid.width(), grid.height());
        let size = content_area(panel, area).size();
        // A text with no content width can never be laid out, so it would be listed every frame.
        if size == wrapped.layer_size || size.x == 0 {
            continue;
        }
        lay_out_one_text(wrapped.bypass_change_detection(), grid, panel);
        relaid_out.0.push(entity);
    }
}

/// What the draw system reads and writes on a text layer: the text, its grid writer, and its panel.
type WrappedTextDrawData = (&'static mut WrappedText, GridWriter, Option<&'static Panel>);

/// Clears the layer and draws the visible lines when anything that shows changed. The panel's
/// frame is drawn over them afterwards by the frame system of the panels.
fn draw_wrapped_text(mut texts: Query<WrappedTextDrawData>) {
    for (mut wrapped, mut writer, panel) in &mut texts {
        let wrapped = wrapped.bypass_change_detection();
        if !wrapped.needs_draw {
            continue;
        }
        wrapped.needs_draw = false;
        let clear = CellPaint::new(Color::WHITE, Color::NONE);
        let area = writer.area();
        writer.fill_rectangle(area, ' ', clear);
        let content = content_area(panel, area);
        // Lines above the content's top row fall off the grid or onto the frame's cells, which
        // the frame drawing blanks again.
        let first_line = wrapped.first_drawn_line(content.height);
        let top = content.top() - i32::try_from(first_line).unwrap_or(i32::MAX);
        let position = IVec2::new(content.left(), top);
        let paint = wrapped.text.paint(wrapped.paint.clone());
        match wrapped.visible_characters {
            None => writer.write_wrapped_text(position, &wrapped.layout, paint),
            Some(count) => {
                writer.write_revealed_wrapped_text(position, &wrapped.layout, paint, count);
            }
        }
    }
}

/// Logs one warning per entity that has a [`WrappedText`] but no grid to draw on.
fn warn_about_missing_grids(
    orphans: Query<Entity, (With<WrappedText>, Without<TerminalGrid>)>,
    mut warned: Local<EntityHashSet>,
) {
    warned.retain(|&entity| orphans.contains(entity));
    for entity in &orphans {
        if warned.insert(entity) {
            warn!("Entity {entity} has a WrappedText but no TerminalGrid, so nothing is drawn");
        }
    }
}

/// Puts back the hyphenators of rules that came from a savestate, which keeps only their names.
/// A name that no registry knows gives no hyphenation and one warning.
fn restore_wrapped_text_hyphenators(
    hyphenators: Res<Hyphenators>,
    mut texts: Query<(Entity, &mut WrappedText)>,
) {
    for (entity, mut wrapped) in &mut texts {
        let wrapped = wrapped.bypass_change_detection();
        let lookup = wrapped.rules.restore_hyphenator(&hyphenators);
        match lookup {
            HyphenatorLookup::NotNeeded => continue,
            HyphenatorLookup::Found => {}
            HyphenatorLookup::Unknown(name) => {
                warn!(
                    "The WrappedText {entity} was saved with the hyphenator \"{name}\", which is not in Hyphenators, so it hyphenates nothing"
                );
            }
            HyphenatorLookup::Unnamed => {
                warn!(
                    "The WrappedText {entity} was saved with a hyphenator that had no name, so it hyphenates nothing; add it to Hyphenators with a name so it survives savestates"
                );
            }
        }
        wrapped.needs_layout = true;
        wrapped.needs_draw = true;
    }
}

/// The value of a flag that is true on a fresh or loaded text, for the fields savestates skip.
const fn starts_true() -> bool {
    true
}

/// Registers the layout and draw systems of [`WrappedText`], and saves it.
pub(super) fn add_wrapped_text_systems(app: &mut App) {
    // Highlights keep their characters in a range, which has no reflected form of its own.
    app.register_type::<Range<usize>>()
        .register_type_data::<Range<usize>, ReflectSerialize>()
        .register_type_data::<Range<usize>, ReflectDeserialize>()
        .register_saved_component::<WrappedText>();
    // The parse pass reads the same resources as `StyledTextParser`; the plugin adds them too.
    app.init_resource::<TextStyles>()
        .init_resource::<CellEffectRegistry>()
        .init_resource::<CellEffects>()
        .init_resource::<Hyphenators>()
        .init_resource::<RelaidOutTexts>()
        .configure_sets(
            Update,
            (WrappedTextSystems::Layout, WrappedTextSystems::Draw).chain(),
        )
        .configure_sets(
            PostUpdate,
            (
                RelayoutPass::Layout,
                RelayoutPass::Paging,
                RelayoutPass::Reveal,
                RelayoutPass::Draw,
            )
                .chain()
                .after(PanelSystems::Sizing)
                .before(TerminalSystems::SyncGrids),
        )
        .configure_sets(PostUpdate, RelayoutPass::Draw.in_set(GridDrawSystems))
        .add_systems(
            PostUpdate,
            (
                relay_out_resized_wrapped_text.in_set(RelayoutPass::Layout),
                draw_wrapped_text.in_set(RelayoutPass::Draw),
            ),
        )
        .add_systems(
            Update,
            (
                (
                    restore_wrapped_text_hyphenators,
                    parse_wrapped_text_markup,
                    lay_out_wrapped_text,
                )
                    .chain()
                    .in_set(WrappedTextSystems::Layout),
                draw_wrapped_text.in_set(WrappedTextSystems::Draw),
                warn_about_missing_grids,
            ),
        );
}

/// Saves `value` to text and loads it back through the type registry of `app`, as a savestate does.
#[cfg(test)]
pub(super) fn reflect_round_trip<T: FromReflect + Reflect>(app: &App, value: &T) -> T {
    use bevy::reflect::serde::{TypedReflectDeserializer, TypedReflectSerializer};
    use serde::de::DeserializeSeed;

    let registry = app.world().resource::<AppTypeRegistry>().read();
    let text = ron::ser::to_string(&TypedReflectSerializer::new(value, &registry))
        .expect("the value serializes");
    let registration = registry
        .get(std::any::TypeId::of::<T>())
        .expect("the type is registered");
    let mut deserializer = ron::de::Deserializer::from_str(&text).expect("the text parses");
    let reflected = TypedReflectDeserializer::new(registration, &registry)
        .deserialize(&mut deserializer)
        .expect("the value deserializes");
    T::from_reflect(&*reflected).expect("the value rebuilds")
}

#[cfg(test)]
mod tests {
    use bevy::ecs::system::RunSystemOnce;

    use super::*;
    use crate::terminal::{Cell, GridCanvas, LineStyle};
    #[derive(Component)]
    struct Journal;

    fn app_with_layer(columns: u32, rows: u32, text: WrappedText) -> (App, Entity) {
        let mut app = App::new();
        add_wrapped_text_systems(&mut app);
        let canvas = GridCanvas::new(columns, rows, Cell::default());
        let layer = app
            .world_mut()
            .spawn((Journal, TerminalGrid::from(canvas), text))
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

    fn wrapped(app: &App, layer: Entity) -> &WrappedText {
        app.world()
            .get::<WrappedText>(layer)
            .expect("the layer has wrapped text")
    }

    #[test]
    fn pushed_lines_are_appended_without_a_leading_blank_line() {
        let (mut app, layer) = app_with_layer(8, 4, WrappedText::default());
        let mut text = app
            .world_mut()
            .get_mut::<WrappedText>(layer)
            .expect("the layer has wrapped text");
        text.push_line("x P");
        text.push_line(String::from("x N"));
        assert_eq!(text.markup(), Some("x P\nx N"));
        app.update();
        assert_eq!(row_text(&app, layer, 0, 3), "x P");
        assert_eq!(row_text(&app, layer, 1, 3), "x N");
        assert_eq!(wrapped(&app, layer).layout().line_count(), 2);
    }

    #[test]
    fn a_pushed_markup_line_is_styled_and_a_styled_source_keeps_its_highlights() {
        let source = StyledText::new("[red]ab[/red]");
        let (mut app, layer) = app_with_layer(8, 4, WrappedText::new(source));
        let mut text = app
            .world_mut()
            .get_mut::<WrappedText>(layer)
            .expect("the layer has wrapped text");
        text.push_line("[blue]cd[/blue]");
        assert!(!text.is_parsed());
        app.update();
        let text = wrapped(&app, layer);
        assert!(text.is_parsed());
        assert_eq!(text.markup(), None);
        assert_eq!(text.text().plain_text(), "ab\ncd");
        let highlights = text.text().highlights();
        assert_eq!(highlights.len(), 2);
        assert_eq!(highlights[0].characters(), &(0..2));
        assert_eq!(highlights[1].characters(), &(3..5));
        assert!(highlights[0].foreground().is_some());
        assert!(highlights[1].foreground().is_some());
        assert_ne!(highlights[0].foreground(), highlights[1].foreground());
        assert_eq!(row_text(&app, layer, 1, 2), "cd");
    }

    #[test]
    fn a_plain_line_shows_its_brackets_as_typed() {
        let (mut app, layer) = app_with_layer(12, 4, WrappedText::new("[red]hp[/red]"));
        let mut text = app
            .world_mut()
            .get_mut::<WrappedText>(layer)
            .expect("the layer has wrapped text");
        text.push_plain_line("[Bob] hits");
        app.update();
        let text = wrapped(&app, layer).text();
        assert_eq!(text.plain_text(), "hp\n[Bob] hits");
        assert_eq!(text.highlights().len(), 1);
        assert_eq!(row_text(&app, layer, 1, 10), "[Bob] hits");
    }

    #[test]
    fn a_plain_line_joins_a_styled_source_and_keeps_its_highlight() {
        let (mut app, layer) =
            app_with_layer(12, 4, WrappedText::new(StyledText::new("[red]hp[/red]")));
        let mut text = app
            .world_mut()
            .get_mut::<WrappedText>(layer)
            .expect("the layer has wrapped text");
        text.push_plain_line("[a]");
        app.update();
        let text = wrapped(&app, layer).text();
        assert_eq!(text.plain_text(), "hp\n[a]");
        assert_eq!(text.highlights().len(), 1);
    }

    #[test]
    fn an_empty_pushed_line_adds_a_blank_line() {
        let mut text = WrappedText::new("a");
        text.push_line("");
        assert_eq!(text.markup(), Some("a\n"));
    }

    #[test]
    fn pushing_a_styled_line_onto_markup_keeps_both_highlights_and_pauses() {
        let (mut app, layer) = app_with_layer(8, 4, WrappedText::new("[red]ab[/red]x[wait=0.5]y"));
        let mut text = app
            .world_mut()
            .get_mut::<WrappedText>(layer)
            .expect("the layer has wrapped text");
        text.push_line(StyledText::new("[wait=1]z[blue]w[/blue]"));
        app.update();
        let text = wrapped(&app, layer).text();
        assert_eq!(text.plain_text(), "abxy\nzw");
        assert_eq!(text.highlights().len(), 2);
        assert_eq!(text.highlights()[1].characters(), &(6..7));
        assert_eq!(text.pauses(), [(3, 0.5), (5, 1.0)]);
    }

    #[test]
    fn fill_rules_in_a_plain_layout_keep_each_paragraph_on_one_line() {
        let mut layout = WrapLayout::default();
        layout.lay_out("one two three four\nfive", &WrapRules::fill());
        assert_eq!(layout.line_count(), 2);
        assert!(WrapRules::fill().is_fill());
        assert!(!WrapRules::width(4).is_fill());
    }

    #[test]
    fn the_text_wraps_at_the_layer_width_and_draws() {
        let (mut app, layer) = app_with_layer(7, 4, WrappedText::new("aaa bbb ccc"));
        app.update();
        assert_eq!(wrapped(&app, layer).layout().line_count(), 2);
        assert_eq!(row_text(&app, layer, 0, 7), "aaa bbb");
        assert_eq!(row_text(&app, layer, 1, 3), "ccc");
        assert_eq!(wrapped(&app, layer).visible_line_count(), 4);
    }

    #[test]
    fn changing_the_text_wraps_and_draws_again() {
        let (mut app, layer) = app_with_layer(7, 4, WrappedText::new("aaa bbb ccc"));
        app.update();
        let mut texts = app.world_mut().query::<&mut WrappedText>();
        for mut text in texts.iter_mut(app.world_mut()) {
            text.set_text("xx yy");
        }
        app.update();
        assert_eq!(row_text(&app, layer, 0, 7), "xx yy  ");
        assert_eq!(row_text(&app, layer, 1, 3), "   ");
    }

    #[test]
    fn text_is_drawn_again_after_the_grid_goes_to_zero_width_and_back() {
        let (mut app, layer) = app_with_layer(10, 2, WrappedText::new("hello"));
        app.update();
        assert_eq!(row_text(&app, layer, 0, 5), "hello");
        let resized = |columns: u32| {
            move |mut writers: Query<GridWriter>| {
                for mut writer in &mut writers {
                    writer.resize(columns, 2, Cell::default());
                }
            }
        };
        app.world_mut()
            .run_system_once(resized(0))
            .expect("the resize system runs");
        app.update();
        app.world_mut()
            .run_system_once(resized(10))
            .expect("the resize system runs");
        app.update();
        app.update();
        assert_eq!(row_text(&app, layer, 0, 5), "hello");
    }

    #[test]
    fn resizing_the_layer_wraps_again() {
        let (mut app, layer) = app_with_layer(11, 4, WrappedText::new("aaa bbb ccc"));
        app.update();
        assert_eq!(wrapped(&app, layer).layout().line_count(), 1);
        let resized = |mut writers: Query<GridWriter>| {
            for mut writer in &mut writers {
                writer.resize(5, 4, Cell::default());
            }
        };
        app.world_mut()
            .run_system_once(resized)
            .expect("the resize system runs");
        app.update();
        assert_eq!(wrapped(&app, layer).layout().line_count(), 3);
        assert_eq!(row_text(&app, layer, 2, 3), "ccc");
    }

    #[test]
    fn a_layer_resized_in_post_update_wraps_and_draws_in_the_same_frame() {
        let (mut app, layer) = app_with_layer(11, 4, WrappedText::new("aaa bbb ccc"));
        app.update();
        assert_eq!(wrapped(&app, layer).layout().line_count(), 1);
        app.add_systems(
            PostUpdate,
            (|mut writers: Query<GridWriter>| {
                for mut writer in &mut writers {
                    if writer.width() != 5 {
                        writer.resize(5, 4, Cell::default());
                    }
                }
            })
            .in_set(PanelSystems::Sizing),
        );
        app.update();
        assert_eq!(wrapped(&app, layer).layout().line_count(), 3);
        assert_eq!(row_text(&app, layer, 0, 5), "aaa  ");
        assert_eq!(row_text(&app, layer, 2, 3), "ccc");
    }

    #[test]
    fn a_text_whose_layer_did_not_change_size_is_not_listed_as_relaid_out() {
        let (mut app, _layer) = app_with_layer(11, 4, WrappedText::new("aaa bbb ccc"));
        app.update();
        app.update();
        assert!(app.world().resource::<RelaidOutTexts>().0.is_empty());
    }

    #[test]
    fn the_first_drawn_line_counts_from_the_bottom_when_anchored() {
        let (mut app, layer) = app_with_layer(3, 2, WrappedText::new("aaa bbb ccc ddd"));
        app.update();
        assert_eq!(wrapped(&app, layer).first_drawn_line_in_layout(), 0);
        let mut text = app
            .world_mut()
            .get_mut::<WrappedText>(layer)
            .expect("the layer has wrapped text");
        text.set_anchored_to_bottom(true);
        assert_eq!(text.first_drawn_line(2), 2);
        assert_eq!(text.first_drawn_line(6), -2);
    }

    #[test]
    fn the_first_line_scrolls_the_text_up() {
        let text = WrappedText::new("aaa bbb ccc").with_first_line(1);
        let (mut app, layer) = app_with_layer(3, 2, text);
        app.update();
        assert_eq!(wrapped(&app, layer).first_line(), 1);
        assert_eq!(row_text(&app, layer, 0, 3), "bbb");
        assert_eq!(row_text(&app, layer, 1, 3), "ccc");
    }

    #[test]
    fn visible_characters_reveal_the_start_of_the_text() {
        let text = WrappedText::new("abcdef").with_visible_characters(Some(2));
        let (mut app, layer) = app_with_layer(8, 2, text);
        app.update();
        assert_eq!(row_text(&app, layer, 0, 6), "ab    ");
        let mut texts = app.world_mut().query::<&mut WrappedText>();
        for mut text in texts.iter_mut(app.world_mut()) {
            text.set_visible_characters(None);
        }
        app.update();
        assert_eq!(row_text(&app, layer, 0, 6), "abcdef");
    }

    #[test]
    fn exact_rules_keep_their_own_width() {
        let text = WrappedText::new("aaa bbb").with_rules(WrapRules::width(3));
        let (mut app, layer) = app_with_layer(20, 3, text);
        app.update();
        assert_eq!(wrapped(&app, layer).layout().line_count(), 2);
    }

    #[test]
    fn strings_are_parsed_as_markup_and_plain_shows_brackets_as_written() {
        assert_eq!(StyledText::from("[red]x[/red]").plain_text(), "x");
        assert_eq!(
            StyledText::from(String::from("[red]x[/]")).plain_text(),
            "x"
        );
        assert_eq!(StyledText::plain("[red]x").plain_text(), "[red]x");
    }

    fn add_heading_style(app: &mut App) {
        app.world_mut()
            .resource_mut::<TextStyles>()
            .add("heading", CellPaint::new(Color::BLACK, Color::WHITE));
    }

    #[test]
    fn markup_strings_use_the_styles_the_game_added() {
        let (mut app, layer) = app_with_layer(20, 2, WrappedText::new("[heading]Hi[/] there"));
        add_heading_style(&mut app);
        app.update();
        let text = wrapped(&app, layer).text();
        assert_eq!(text.plain_text(), "Hi there");
        assert!(text.problems().is_empty());
        assert_eq!(text.highlights().len(), 1);
        assert_eq!(row_text(&app, layer, 0, 8), "Hi there");
    }

    #[test]
    fn an_unknown_tag_stays_in_the_text_as_a_problem() {
        let (mut app, layer) = app_with_layer(20, 2, WrappedText::new("[nope]Hi[/]"));
        app.update();
        let text = wrapped(&app, layer).text();
        assert!(text.plain_text().starts_with("[nope]Hi"));
        assert_eq!(text.problems().len(), 2);
    }

    #[test]
    fn a_styled_text_is_used_exactly_as_given() {
        let given = StyledText::new("[heading]Hi");
        let (mut app, layer) = app_with_layer(20, 2, WrappedText::new(given.clone()));
        add_heading_style(&mut app);
        app.update();
        app.world_mut()
            .resource_mut::<TextStyles>()
            .add("other", CellPaint::new(Color::BLACK, Color::WHITE));
        app.update();
        assert_eq!(wrapped(&app, layer).text(), &given);
        assert_eq!(wrapped(&app, layer).text().plain_text(), "[heading]Hi");
    }

    #[test]
    fn markup_is_parsed_again_when_the_styles_change() {
        let (mut app, layer) = app_with_layer(20, 2, WrappedText::new("[heading]Hi"));
        app.update();
        assert_eq!(wrapped(&app, layer).text().plain_text(), "[heading]Hi");
        let revision = wrapped(&app, layer).text_revision();
        add_heading_style(&mut app);
        app.update();
        assert_eq!(wrapped(&app, layer).text().plain_text(), "Hi");
        assert_eq!(row_text(&app, layer, 0, 2), "Hi");
        assert_eq!(wrapped(&app, layer).text_revision(), revision + 1);
        app.update();
        assert_eq!(wrapped(&app, layer).text_revision(), revision + 1);
    }

    #[test]
    fn markup_strings_understand_effect_tags() {
        let markup = "[effect=rainbow length=8 target=background]Hi[/effect]";
        let (mut app, layer) = app_with_layer(20, 2, WrappedText::new(markup));
        app.update();
        let text = wrapped(&app, layer).text();
        assert_eq!(text.plain_text(), "Hi");
        assert!(text.problems().is_empty());
    }

    #[test]
    fn replacing_the_text_with_markup_parses_it_in_the_next_layout_pass() {
        let (mut app, layer) = app_with_layer(20, 2, WrappedText::new("a"));
        add_heading_style(&mut app);
        app.update();
        let mut text = app
            .world_mut()
            .get_mut::<WrappedText>(layer)
            .expect("the layer has wrapped text");
        text.set_text("[heading]b[/]");
        assert_eq!(text.text_revision(), 1);
        app.update();
        assert_eq!(wrapped(&app, layer).text().plain_text(), "b");
        assert_eq!(row_text(&app, layer, 0, 1), "b");
        assert_eq!(wrapped(&app, layer).text_revision(), 1);
    }

    #[test]
    fn markup_and_is_parsed_follow_the_source_and_the_layout_pass() {
        let (mut app, layer) = app_with_layer(20, 2, WrappedText::new("a [red]b[/]"));
        assert_eq!(wrapped(&app, layer).markup(), Some("a [red]b[/]"));
        assert!(!wrapped(&app, layer).is_parsed());
        app.update();
        assert!(wrapped(&app, layer).is_parsed());
        let mut text = app
            .world_mut()
            .get_mut::<WrappedText>(layer)
            .expect("the layer has wrapped text");
        text.set_text("c");
        assert!(!text.is_parsed());
        assert_eq!(text.markup(), Some("c"));
        text.set_text(StyledText::plain("d"));
        assert!(text.is_parsed());
        assert_eq!(text.markup(), None);
    }

    #[test]
    fn a_zero_width_layer_is_not_laid_out_until_it_has_width() {
        let (mut app, layer) = app_with_layer(0, 3, WrappedText::new("aaa bbb"));
        app.update();
        assert_eq!(wrapped(&app, layer).layout().line_count(), 0);
        assert!(wrapped(&app, layer).needs_layout);
        let resized = |mut writers: Query<GridWriter>| {
            for mut writer in &mut writers {
                writer.resize(3, 3, Cell::default());
            }
        };
        app.world_mut()
            .run_system_once(resized)
            .expect("the resize system runs");
        app.update();
        assert_eq!(wrapped(&app, layer).layout().line_count(), 2);
    }

    #[test]
    fn lay_out_for_fill_rules_use_the_width_of_the_source() {
        let canvas = GridCanvas::new(7, 2, Cell::default());
        let mut layout = WrapLayout::default();
        layout.lay_out_for(&canvas, "aaa bbb ccc", &WrapRules::fill());
        assert_eq!(layout.line_count(), 2);
        layout.lay_out_for(&canvas, "aaa bbb ccc", &WrapRules::width(3));
        assert_eq!(layout.line_count(), 3);
    }

    #[test]
    fn the_default_is_empty_text_with_the_new_defaults() {
        let text = WrappedText::default();
        assert_eq!(text.text().plain_text(), "");
        assert!(text.rules().is_fill());
        assert_eq!(text.first_line(), 0);
        assert_eq!(text.visible_characters(), None);
    }

    #[test]
    fn visible_characters_accept_a_count_or_none() {
        let mut text = WrappedText::new("abc").with_visible_characters(0);
        assert_eq!(text.visible_characters(), Some(0));
        text.set_visible_characters(2);
        assert_eq!(text.visible_characters(), Some(2));
        text.set_visible_characters(None);
        assert_eq!(text.visible_characters(), None);
    }

    #[test]
    fn scrolling_by_lines_stays_between_the_first_line_and_the_largest() {
        let (mut app, layer) = app_with_layer(3, 2, WrappedText::new("aaa bbb ccc ddd"));
        app.update();
        let mut text = app
            .world_mut()
            .get_mut::<WrappedText>(layer)
            .expect("the layer has wrapped text");
        text.scroll_by(1);
        assert_eq!(text.first_line(), 1);
        text.scroll_by(10);
        assert_eq!(text.first_line(), 2);
        text.scroll_by(-10);
        assert_eq!(text.first_line(), 0);
        text.scroll_to_end();
        assert_eq!(text.first_line(), 2);
    }

    #[test]
    fn the_layout_lists_its_lines_in_order() {
        let (mut app, layer) = app_with_layer(3, 2, WrappedText::new("aaa bbb"));
        app.update();
        let starts: Vec<usize> = wrapped(&app, layer)
            .layout()
            .lines()
            .map(|line| line.start)
            .collect();
        assert_eq!(starts, [0, 4]);
    }

    #[test]
    fn replacing_the_text_counts_a_new_revision() {
        let mut text = WrappedText::new("a");
        assert_eq!(text.text_revision(), 0);
        text.set_text("b");
        assert_eq!(text.text_revision(), 1);
        text.set_first_line(1);
        assert_eq!(text.text_revision(), 1);
    }

    fn app_with_panel_layer(
        columns: u32,
        rows: u32,
        panel: Panel,
        text: WrappedText,
    ) -> (App, Entity) {
        let mut app = App::new();
        add_wrapped_text_systems(&mut app);
        // The frame is drawn by the panels' frame system, not by the text.
        crate::terminal::panel::add_panel_frame_system(&mut app);
        let canvas = GridCanvas::new(columns, rows, Cell::default());
        let layer = app
            .world_mut()
            .spawn((Journal, TerminalGrid::from(canvas), panel, text))
            .id();
        (app, layer)
    }

    fn glyph_at(app: &App, layer: Entity, x: i32, y: i32) -> Option<char> {
        app.world()
            .get::<TerminalGrid>(layer)
            .and_then(|grid| grid.get(IVec2::new(x, y)))
            .map(|cell| cell.glyph())
    }

    fn resize_layer(app: &mut App, columns: u32, rows: u32) {
        let resized = move |mut writers: Query<GridWriter>| {
            for mut writer in &mut writers {
                writer.resize(columns, rows, Cell::default());
            }
        };
        app.world_mut()
            .run_system_once(resized)
            .expect("the resize system runs");
    }

    fn framed(columns: u32, rows: u32) -> Panel {
        let area = CellRectangle::new(0, 0, columns, rows);
        Panel::new(area).with_frame(LineStyle::Double)
    }

    #[test]
    fn a_framed_panel_draws_its_frame_and_starts_the_text_inside_it() {
        let text = WrappedText::new("aaa bbb ccc ddd");
        let (mut app, layer) = app_with_panel_layer(10, 5, framed(10, 5), text);
        app.update();
        assert_eq!(glyph_at(&app, layer, 0, 0), Some('╔'));
        assert_eq!(glyph_at(&app, layer, 9, 0), Some('╗'));
        assert_eq!(glyph_at(&app, layer, 0, 4), Some('╚'));
        assert_eq!(glyph_at(&app, layer, 9, 4), Some('╝'));
        assert_eq!(glyph_at(&app, layer, 5, 0), Some('═'));
        assert_eq!(glyph_at(&app, layer, 0, 2), Some('║'));
        // The text wraps at the inner width of 8 and starts at cell 1, 1.
        assert_eq!(row_text(&app, layer, 1, 10), "║aaa bbb ║");
        assert_eq!(row_text(&app, layer, 2, 10), "║ccc ddd ║");
        assert_eq!(wrapped(&app, layer).visible_line_count(), 3);
        assert_eq!(wrapped(&app, layer).layout().line_count(), 2);
    }

    /// The relayout pass redraws the text, which clears the whole layer, so the frame system must
    /// run after it (`.after(RelayoutPass::Draw)` in `add_panel_frame_system`). Without that
    /// ordering the two systems are unordered, and when the frame system runs first the clear
    /// wipes the frame for this frame, so the corner and edge asserts below fail.
    #[test]
    fn a_framed_panel_resized_in_post_update_keeps_its_frame_and_wraps_in_the_same_frame() {
        let text = WrappedText::new("aaa bbb ccc ddd");
        let (mut app, layer) = app_with_panel_layer(10, 5, framed(10, 5), text);
        app.update();
        app.add_systems(
            PostUpdate,
            (|mut writers: Query<GridWriter>| {
                for mut writer in &mut writers {
                    if writer.width() != 6 {
                        writer.resize(6, 4, Cell::default());
                    }
                }
            })
            .in_set(crate::terminal::PanelSystems::Sizing),
        );
        app.update();
        assert_eq!(glyph_at(&app, layer, 0, 0), Some('╔'));
        assert_eq!(glyph_at(&app, layer, 5, 0), Some('╗'));
        assert_eq!(glyph_at(&app, layer, 0, 3), Some('╚'));
        assert_eq!(glyph_at(&app, layer, 5, 3), Some('╝'));
        assert_eq!(glyph_at(&app, layer, 2, 0), Some('═'));
        assert_eq!(glyph_at(&app, layer, 0, 1), Some('║'));
        assert_eq!(row_text(&app, layer, 1, 6), "║aaa ║");
        assert_eq!(wrapped(&app, layer).visible_line_count(), 2);
    }

    #[test]
    fn resizing_a_framed_panel_draws_the_frame_again_at_the_new_edge() {
        let text = WrappedText::new("aaa bbb ccc ddd");
        let (mut app, layer) = app_with_panel_layer(10, 5, framed(10, 5), text);
        app.update();
        resize_layer(&mut app, 6, 4);
        app.update();
        assert_eq!(glyph_at(&app, layer, 5, 3), Some('╝'));
        assert_eq!(glyph_at(&app, layer, 5, 0), Some('╗'));
        // Inner width 4 now: "aaa", "bbb", and a page of 2 rows.
        assert_eq!(row_text(&app, layer, 1, 6), "║aaa ║");
        assert_eq!(wrapped(&app, layer).visible_line_count(), 2);
    }

    #[test]
    fn a_frame_paint_colors_the_frame_cells() {
        let gold = Color::from(bevy::color::palettes::css::GOLD);
        let panel = framed(6, 4).with_frame_paint(CellPaint::foreground(gold));
        let (mut app, layer) = app_with_panel_layer(6, 4, panel, WrappedText::new("ab"));
        app.update();
        let grid = app
            .world()
            .get::<TerminalGrid>(layer)
            .expect("the layer has a grid");
        for position in [IVec2::new(0, 0), IVec2::new(3, 0), IVec2::new(5, 2)] {
            let cell = grid.get(position).expect("the cell exists");
            assert_eq!(cell.foreground(), gold, "{position}");
        }
        // The text inside keeps its own color.
        let text_cell = grid.get(IVec2::new(1, 1)).expect("the cell exists");
        assert_eq!(text_cell.foreground(), Color::WHITE);
    }

    #[test]
    fn a_framed_layer_with_no_room_inside_still_draws_its_frame() {
        let (mut app, layer) = app_with_panel_layer(2, 3, framed(2, 3), WrappedText::new("ab"));
        app.update();
        assert_eq!(glyph_at(&app, layer, 0, 0), Some('╔'));
        assert_eq!(glyph_at(&app, layer, 1, 2), Some('╝'));
        // Shrinking a roomy layer to two columns draws the frame at the new edge too.
        let (mut app, layer) = app_with_panel_layer(6, 3, framed(6, 3), WrappedText::new("ab"));
        app.update();
        resize_layer(&mut app, 2, 3);
        app.update();
        assert_eq!(glyph_at(&app, layer, 1, 0), Some('╗'));
        assert_eq!(glyph_at(&app, layer, 1, 2), Some('╝'));
    }

    #[test]
    fn a_framed_two_by_two_layer_draws_its_four_corners() {
        // New text starts with `needs_draw` set, so the first pass draws even though the content
        // size equals the stored zero size.
        let (mut app, layer) = app_with_panel_layer(2, 2, framed(2, 2), WrappedText::new("ab"));
        app.update();
        assert_eq!(glyph_at(&app, layer, 0, 0), Some('╔'));
        assert_eq!(glyph_at(&app, layer, 1, 0), Some('╗'));
        assert_eq!(glyph_at(&app, layer, 0, 1), Some('╚'));
        assert_eq!(glyph_at(&app, layer, 1, 1), Some('╝'));
    }

    #[test]
    fn a_panel_without_a_frame_draws_text_from_the_corner_as_before() {
        let panel = Panel::new(CellRectangle::new(0, 0, 7, 4));
        let (mut app, layer) = app_with_panel_layer(7, 4, panel, WrappedText::new("aaa bbb ccc"));
        app.update();
        assert_eq!(row_text(&app, layer, 0, 7), "aaa bbb");
        assert_eq!(row_text(&app, layer, 1, 3), "ccc");
        assert_eq!(wrapped(&app, layer).visible_line_count(), 4);
    }

    #[test]
    fn changing_the_frame_style_redraws_the_frame() {
        let text = WrappedText::new("ab");
        let (mut app, layer) = app_with_panel_layer(6, 4, framed(6, 4), text);
        app.update();
        let mut panel = app
            .world_mut()
            .get_mut::<Panel>(layer)
            .expect("the layer has a panel");
        panel.set_frame(Some(LineStyle::Single));
        app.update();
        assert_eq!(glyph_at(&app, layer, 0, 0), Some('┌'));
        let mut panel = app
            .world_mut()
            .get_mut::<Panel>(layer)
            .expect("the layer has a panel");
        panel.set_frame(None);
        app.update();
        assert_eq!(row_text(&app, layer, 0, 2), "ab");
    }

    #[test]
    fn text_scrolled_past_the_frame_never_leaves_glyphs_on_it() {
        let text = WrappedText::new("aaa bbb ccc ddd").with_first_line(1);
        let (mut app, layer) = app_with_panel_layer(5, 4, framed(5, 4), text);
        app.update();
        // Inner width 3, so four lines; the first drawn line is "bbb" on row 1.
        assert_eq!(row_text(&app, layer, 0, 5), "╔═══╗");
        assert_eq!(row_text(&app, layer, 1, 5), "║bbb║");
        assert_eq!(row_text(&app, layer, 2, 5), "║ccc║");
        assert_eq!(row_text(&app, layer, 3, 5), "╚═══╝");
    }

    #[test]
    fn the_largest_first_line_still_fills_the_page() {
        let (mut app, layer) = app_with_layer(3, 2, WrappedText::new("aaa bbb ccc ddd"));
        assert_eq!(wrapped(&app, layer).max_first_line(), 0);
        app.update();
        // Four lines, two rows.
        assert_eq!(wrapped(&app, layer).max_first_line(), 2);
    }

    #[test]
    fn aligned_text_centers_and_right_aligns_inside_a_framed_panel() {
        use crate::terminal::TextAlignment;

        let centered =
            WrappedText::new("ab").with_rules(WrapRules::fill().aligned(TextAlignment::Center));
        let (mut app, layer) = app_with_panel_layer(10, 3, framed(10, 3), centered);
        app.update();
        // The inner width is 8, so six spare cells give three blank cells left of the text.
        assert_eq!(row_text(&app, layer, 1, 10), "║   ab   ║");
        let right =
            WrappedText::new("ab").with_rules(WrapRules::fill().aligned(TextAlignment::Right));
        let (mut app, layer) = app_with_panel_layer(10, 3, framed(10, 3), right);
        app.update();
        assert_eq!(row_text(&app, layer, 1, 10), "║      ab║");
    }

    fn saving_app() -> App {
        let mut app = App::new();
        add_wrapped_text_systems(&mut app);
        app
    }

    fn spawn_layer(app: &mut App, columns: u32, rows: u32, text: WrappedText) -> Entity {
        let canvas = GridCanvas::new(columns, rows, Cell::default());
        app.world_mut()
            .spawn((TerminalGrid::from(canvas), text))
            .id()
    }

    fn simple_hyphenator() -> crate::terminal::Hyphenator {
        crate::terminal::Hyphenator::from_tex_patterns("\\patterns{a1b}")
            .expect("the patterns are valid")
    }

    #[test]
    fn markup_text_comes_back_parsed_again_with_its_settings() {
        let mut app = saving_app();
        let saved = WrappedText::new("[red]hi[/] there")
            .with_rules(WrapRules::width(5))
            .with_paint(Color::BLACK)
            .with_first_line(1)
            .with_visible_characters(3)
            .with_anchored_to_bottom(true);
        let loaded = reflect_round_trip(&app, &saved);
        assert_eq!(loaded.markup(), Some("[red]hi[/] there"));
        assert_eq!(loaded.rules(), saved.rules());
        assert_eq!(loaded.first_line(), 1);
        assert_eq!(loaded.visible_characters(), Some(3));
        assert!(loaded.anchored_to_bottom());
        assert!(!loaded.is_parsed());
        let layer = spawn_layer(&mut app, 8, 4, loaded);
        app.update();
        let text = wrapped(&app, layer);
        assert!(text.is_parsed());
        assert_eq!(text.text().plain_text(), "hi there");
        assert_eq!(text.text().highlights().len(), 1);
        assert_eq!(text.layout().line_count(), 2);
    }

    #[test]
    fn a_styled_source_comes_back_as_it_was() {
        let app = saving_app();
        let styled = StyledText::new("[red]ab[/red][wait=0.5]c [blue]d[/]");
        let saved = WrappedText::new(styled.clone());
        let loaded = reflect_round_trip(&app, &saved);
        assert_eq!(loaded.markup(), None);
        assert_eq!(loaded.text(), &styled);
        assert!(loaded.is_parsed());
    }

    #[test]
    fn a_gradient_paint_and_a_pushed_line_survive_a_round_trip() {
        let app = saving_app();
        let gradient = crate::terminal::OklabGradient::evenly_spaced([Color::BLACK, Color::WHITE]);
        let mut saved = WrappedText::new(StyledText::plain("a")).with_paint(TextPaint::gradient(
            gradient,
            crate::terminal::GradientSpan::EachLine,
        ));
        saved.push_line("[red]b[/]");
        let loaded = reflect_round_trip(&app, &saved);
        assert_eq!(loaded.paint, saved.paint);
        assert_eq!(loaded.pending_lines, saved.pending_lines);
    }

    #[test]
    fn a_named_hyphenator_is_found_again_after_a_load() {
        let mut app = saving_app();
        let named = app
            .world_mut()
            .resource_mut::<crate::terminal::Hyphenators>()
            .add("test", simple_hyphenator());
        let rules = WrapRules::hyphenated().with_hyphenator(named);
        let saved = WrappedText::new("abababab").with_rules(rules.clone());
        let loaded = reflect_round_trip(&app, &saved);
        assert!(loaded.rules.hyphenator().is_none());
        let layer = spawn_layer(&mut app, 5, 4, loaded);
        app.update();
        assert_eq!(wrapped(&app, layer).rules(), &rules);
        assert!(wrapped(&app, layer).layout().line_count() > 1);
    }

    #[test]
    fn rules_with_a_hyphenator_look_it_up_once_by_name() {
        let mut registry = crate::terminal::Hyphenators::default();
        let named = registry.add("test", simple_hyphenator());
        let app = saving_app();
        let saved =
            WrappedText::new("a").with_rules(WrapRules::hyphenated().with_hyphenator(named));
        let mut rules = reflect_round_trip(&app, &saved).rules().clone();
        assert_eq!(rules.restore_hyphenator(&registry), HyphenatorLookup::Found);
        assert_eq!(
            rules.restore_hyphenator(&registry),
            HyphenatorLookup::NotNeeded
        );
        assert!(
            rules
                .hyphenator()
                .is_some_and(|found| found.name() == Some("test"))
        );
    }

    #[test]
    fn an_unknown_hyphenator_name_hyphenates_nothing_and_is_reported_once() {
        let mut other_registry = crate::terminal::Hyphenators::default();
        let ghost = other_registry.add("ghost", simple_hyphenator());
        let app = saving_app();
        let saved =
            WrappedText::new("a").with_rules(WrapRules::hyphenated().with_hyphenator(ghost));
        let mut rules = reflect_round_trip(&app, &saved).rules().clone();
        let registry = crate::terminal::Hyphenators::default();
        assert_eq!(
            rules.restore_hyphenator(&registry),
            HyphenatorLookup::Unknown("ghost".to_owned())
        );
        assert_eq!(
            rules.restore_hyphenator(&registry),
            HyphenatorLookup::NotNeeded
        );
        let english = crate::terminal::Hyphenator::english_us();
        assert!(rules.hyphenator().is_some_and(|found| *found != english));
    }

    #[test]
    fn a_hyphenator_without_a_name_is_reported_and_hyphenates_nothing() {
        let app = saving_app();
        let rules = WrapRules::hyphenated().with_hyphenator(simple_hyphenator());
        let saved = WrappedText::new("a").with_rules(rules);
        let mut rules = reflect_round_trip(&app, &saved).rules().clone();
        let registry = crate::terminal::Hyphenators::default();
        assert_eq!(
            rules.restore_hyphenator(&registry),
            HyphenatorLookup::Unnamed
        );
        let english = crate::terminal::Hyphenator::english_us();
        assert!(
            rules
                .hyphenator()
                .is_some_and(|found| found.name().is_none() && *found != english)
        );
        assert_eq!(
            rules.restore_hyphenator(&registry),
            HyphenatorLookup::NotNeeded
        );
    }

    #[test]
    fn the_built_in_english_hyphenator_is_named_and_registered() {
        let registry = crate::terminal::Hyphenators::default();
        let english = crate::terminal::Hyphenator::english_us();
        assert_eq!(english.name(), Some("en-US"));
        assert_eq!(registry.get("en-US"), Some(english));
        assert_eq!(registry.get("missing"), None);
    }
}
