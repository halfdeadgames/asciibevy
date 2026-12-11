//! Styled text tags: colored, paused text from one string.
//!
//! A markup string such as `"[gold]Mira[/gold]\nThe [wait=0.5]lantern"` is parsed into a
//! [`StyledText`]: the plain text without the tags, highlight ranges for the colors, typewriter
//! pauses, and a list of problems for tags that were not understood. A tag that is not understood
//! stays visible in the plain text exactly as written, so a typo shows on screen instead of
//! vanishing, and parsing never panics.
//!
//! `[underline]` and `[strikethrough]` tags add those decorations to the tagged cells, and a
//! `[gradient=red blue]` tag fades the colors of its span from the first color to the last.
//!
//! [`TextStyles`] holds the names a game defines: styles (a name for a [`CellPaint`], with its
//! colors and the decorations it adds) and custom colors. The 147 CSS color names and hex colors need no setup.
//!
//! An `[effect=...]` tag puts a per-cell effect on the tagged cells. It needs the effect store, so
//! it works only through the [`StyledTextParser`] system parameter; [`TextStyles::parse`] shows it
//! as a bad tag.

use std::{collections::HashMap, ops::Range, sync::Once};

use bevy::{color::palettes::css::GOLD, ecs::system::SystemParam, prelude::*};

use super::{
    cell_effects::{CellEffectRegistry, CellEffects},
    cell_style::{CellEffectId, CellStyle},
    color::{CellColorPart, OklabGradient},
    css_color_names::CSS_COLOR_NAMES,
    paint::CellPaint,
    text_paint::{TextHighlight, TextPaint, TypewriterReveal},
};

const COLOR_TAG: &str = "color";
const BACKGROUND_TAG: &str = "background";
const WAIT_TAG: &str = "wait";
const EFFECT_TAG: &str = "effect";
const GRADIENT_TAG: &str = "gradient";
const UNDERLINE_TAG: &str = "underline";
const STRIKETHROUGH_TAG: &str = "strikethrough";
const HIGHLIGHT_TAG: &str = "highlight";

/// How many effects that the store does not hold yet one [`StyledTextParser::parse`] may add. The
/// store never frees an effect, so this keeps one text from filling it.
const MAXIMUM_NEW_EFFECTS_PER_PARSE: usize = 16;

/// What was wrong with a tag that stayed in the text as written.
///
/// New kinds may be added in later versions, so a `match` on it needs a `_` arm.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum MarkupProblemKind {
    /// A `[name=value]` tag whose name is not `color`, `background`, `gradient`, `wait`, or (with a
    /// [`StyledTextParser`]) `effect`, or an empty `[]`.
    UnknownTag,
    /// An `[effect=...]` tag whose text the effect registry did not understand. The problem's
    /// [`detail`](MarkupProblem::detail) says why.
    BadEffect,
    /// A `[gradient=...]` tag with fewer than two colors, an unknown or repeated `target=`, or
    /// another `name=value` word. The problem's [`detail`](MarkupProblem::detail) says which. A
    /// color that is not understood reports [`UnknownColor`](Self::UnknownColor) or
    /// [`BadHex`](Self::BadHex) instead, with a detail that names the word.
    BadGradient,
    /// A shorthand tag `[name]` that is neither a named style nor a color name.
    UnknownName,
    /// The value of `color=` or `background=` is not a known color name.
    UnknownColor,
    /// The value of `color=` or `background=` starts with `#` but is not `#rgb`, `#rrggbb`, or
    /// `#rrggbbaa`.
    BadHex,
    /// The value of `wait=` is not a finite number of seconds that is zero or more.
    BadSeconds,
    /// An `[effect=...]` tag that would add a seventeenth new effect to the store in one
    /// [`StyledTextParser::parse`]. Effects the store already holds do not count. The tag stays in
    /// the text as written, and the problem's [`detail`](MarkupProblem::detail) names the limit.
    TooManyEffects,
    /// A closing tag with nothing open to close, or with a name no open tag has.
    UnmatchedClose,
    /// A `[` with no `]` after it before the next `[` or the end of the text.
    UnterminatedTag,
}

/// One tag that was not understood, and where it is.
///
/// The tag's text stays in the plain text as written.
#[derive(Reflect, Clone, Debug, PartialEq, Eq)]
pub struct MarkupProblem {
    kind: MarkupProblemKind,
    position: usize,
    tag: String,
    detail: Option<String>,
}

impl MarkupProblem {
    /// What was wrong.
    pub fn kind(&self) -> MarkupProblemKind {
        self.kind
    }

    /// A sentence that says more about the problem, or `None` when the kind says it all. Today
    /// only [`MarkupProblemKind::BadEffect`] and [`MarkupProblemKind::BadGradient`] have one: the
    /// reason the tag's text was refused.
    pub fn detail(&self) -> Option<&str> {
        self.detail.as_deref()
    }

    /// Where the tag starts in the markup, counted in characters (not bytes) from 0.
    pub fn position(&self) -> usize {
        self.position
    }

    /// The text of the tag as written, brackets included. For an unterminated tag this is just `[`.
    pub fn tag(&self) -> &str {
        &self.tag
    }
}

/// A text with color ranges and typewriter pauses, parsed from tags.
///
/// Build one with [`StyledText::new`] (built-in color names and hex colors only) or with
/// [`TextStyles::parse`] (also the names a game added). All indices count characters of
/// [`plain_text`](Self::plain_text), the unit [`TextHighlight`] uses.
///
/// # Styled text tags
///
/// | Tag | Meaning |
/// | --- | --- |
/// | `[color=VALUE]...[/color]` | glyph color |
/// | `[background=VALUE]...[/background]` | color behind the glyphs |
/// | `[gradient=VALUE VALUE ... target=PART]...[/gradient]` | colors fading over the span |
/// | `[underline]...[/underline]` | an underline under the glyphs |
/// | `[strikethrough]...[/strikethrough]` | a line through the glyphs |
/// | `[highlight]...[/highlight]` | black glyphs on a gold background |
/// | `[NAME]...[/NAME]` | a named style (its colors and decorations), else a color name |
/// | `[wait=SECONDS]` | a typewriter pause at that spot; no closing tag |
/// | `[effect=NAME P=V ...]...[/effect]` | a per-cell effect; only with a [`StyledTextParser`] |
/// | `[/]` | closes the most recently opened tag |
/// | `[[` | a literal `[` |
///
/// An effect tag holds the text that [`CellEffectRegistry::parse`] reads, for example
/// `[effect=rainbow length=8 target=background]Sunblade[/effect]`. The text may not hold a `]`.
/// Parsing it through [`TextStyles::parse`] (or [`StyledText::new`]) leaves the tag in the text as
/// a bad tag and logs one warning that names [`StyledTextParser`].
///
/// A gradient tag lists two or more colors separated by spaces (so a name with a space is written
/// with an underscore or hyphen: `alice_blue`), then optionally `target=foreground`,
/// `target=background`, or `target=both` (default foreground). The colors spread evenly over the
/// tag's own characters, blended in Oklab: the first character gets the first color and the last
/// one the last color, and a one-character span gets the first. Spaces and line breaks inside the
/// span count as characters. The stops are color names, custom colors, or hex, not style names. A
/// plain color tag inside it wins on the characters it covers. A tag gradient follows its own
/// span, while a [`TextPaint`] gradient follows the whole text or each line. The `target=` value
/// ignores case.
///
/// ```ignore
/// let line = StyledText::new("[gradient=red yellow target=background]Sunblade[/gradient]");
/// ```
///
/// The underline and strikethrough tags add their decoration to the cells' own style and to the
/// paint's, so `[underline]` inside `[strikethrough]` gives both. A style with such a name that a
/// [`TextStyles`] holds wins over the built-in tag, like a style beats a color name. Where tags
/// overlap, the inner one applies last: each removes its decorations, then adds its own. A named
/// style whose paint removes a decoration cancels it from the tags around it. A style named
/// `highlight` that a [`TextStyles`] holds also wins over the built-in `[highlight]` tag.
///
/// A `VALUE` is a color name or hex `#rgb`, `#rrggbb`, or `#rrggbbaa`. Names ignore case, spaces,
/// underscores, and hyphens, so `Alice Blue`, `alice_blue`, and `ALICEBLUE` are the same. A lone
/// `]` is literal. A tag still open at the end of the text runs to the end. Inner tags win where
/// tags overlap. A closing tag closes the latest open tag with that name, and every tag opened
/// after it.
///
/// ```ignore
/// let log_line = StyledText::new("[red]Goblin[/red] takes [yellow]12[/yellow] damage");
/// grid.write_styled_wrapped_text(
///     IVec2::new(1, 1),
///     &log_line,
///     WrapRules::width(58),
///     Color::WHITE,
/// );
/// ```
///
/// Game text that may hold a `[` (a player named "[Bob]") goes through
/// [`escape`](Self::escape) first, so it shows exactly as written:
///
/// ```ignore
/// let line = StyledText::new(&format!("[red]{}[/red] hits you", StyledText::escape(&name)));
/// ```
#[derive(Reflect, Clone, Debug, Default, PartialEq)]
pub struct StyledText {
    plain_text: String,
    highlights: Vec<TextHighlight>,
    pauses: Vec<(usize, f32)>,
    problems: Vec<MarkupProblem>,
}

impl StyledText {
    /// Parses `markup` with the built-in CSS color names and hex colors only. A name that only a
    /// [`TextStyles`] knows stays in the text with a problem; use [`TextStyles::parse`] for those.
    pub fn new(markup: &str) -> Self {
        TextStyles::default().parse(markup)
    }

    /// `text` exactly as written: no tags are read, so a `[` shows as itself. Use it for names and
    /// other game text; it is [`escape`](Self::escape) followed by [`new`](Self::new).
    pub fn plain(text: &str) -> Self {
        Self::new(&Self::escape(text))
    }

    /// `text` with every `[` doubled to `[[`, so that parsing the result gives back exactly
    /// `text` as plain text, whatever brackets it holds. Use it on names and other game text
    /// that you put inside a tagged line.
    pub fn escape(text: &str) -> String {
        text.replace('[', "[[")
    }

    /// Adds `line` after this text on a new line, keeping the highlights and pauses of both: the
    /// line's are moved to where its characters now are. No line break is added when this text is
    /// empty. An empty `line` pushed onto a text that is not empty adds a blank line. A problem of
    /// `line` keeps the position it had in its own markup.
    ///
    /// ```ignore
    /// let mut log = StyledText::new("[red]Goblin[/red] attacks");
    /// log.push_line(&StyledText::new("[yellow]12[/yellow] damage"));
    /// ```
    pub fn push_line(&mut self, line: &Self) {
        let offset = if self.plain_text.is_empty() {
            0
        } else {
            self.plain_text.push('\n');
            self.plain_text.chars().count()
        };
        self.plain_text.push_str(&line.plain_text);
        self.highlights.extend(
            line.highlights
                .iter()
                .map(|highlight| highlight.shifted(offset)),
        );
        self.pauses.extend(
            line.pauses
                .iter()
                .map(|(index, seconds)| (index + offset, *seconds)),
        );
        self.problems.extend(line.problems.iter().cloned());
    }

    /// The text without its tags. Tags that were not understood are still in it.
    pub fn plain_text(&self) -> &str {
        &self.plain_text
    }

    /// The color ranges, outer tags first, so that with
    /// [`TextPaint::with_highlight`] an inner tag wins where tags overlap.
    pub fn highlights(&self) -> &[TextHighlight] {
        &self.highlights
    }

    /// The typewriter pauses as `(character index, seconds)`, in text order. A pause happens once
    /// that many characters of the plain text are shown.
    pub fn pauses(&self) -> &[(usize, f32)] {
        &self.pauses
    }

    /// The tags that were not understood, in text order.
    pub fn problems(&self) -> &[MarkupProblem] {
        &self.problems
    }

    /// `base` plus this text's highlights, added after the highlights `base` already has.
    pub fn paint(&self, base: impl Into<TextPaint>) -> TextPaint {
        self.highlights
            .iter()
            .cloned()
            .fold(base.into(), TextPaint::with_highlight)
    }

    /// `reveal` plus this text's pauses.
    ///
    /// Ask the result for [`TypewriterReveal::visible_characters_at`] with
    /// [`plain_text`](Self::plain_text).
    pub fn typewriter(&self, mut reveal: TypewriterReveal) -> TypewriterReveal {
        // The parser only records pauses that are finite and zero or more.
        for (character_index, seconds) in &self.pauses {
            reveal.push_pause_at(*character_index, *seconds);
        }
        reveal
    }
}

/// The names a game defines for styled text tags: styles and custom colors.
///
/// Names ignore case, spaces, underscores, and hyphens. A style sets the glyph color and the
/// background of its [`CellPaint`] and edits the decorations like the paint does: it adds the
/// ones it adds, removes the ones it removes, and a set style removes every decoration and then
/// adds its own. Its inverted flag is ignored, because a [`TextHighlight`] cannot invert.
/// Registering a style or color with the name of a CSS color logs a warning: the style wins in the
/// shorthand `[name]`, and a custom color wins over the CSS color in every tag. A style named
/// `underline` or `strikethrough` also logs a warning, because it wins over the built-in tag.
///
/// ```ignore
/// fn setup_styles(mut styles: ResMut<TextStyles>) {
///     styles.add("highlight", CellPaint::new(Color::BLACK, Color::srgb(1.0, 0.85, 0.3)));
/// }
/// let line = styles.parse("[gold]Mira[/gold]\nThe [highlight]lantern[/highlight] is gone.");
/// ```
#[derive(Resource, Clone, Debug, Default)]
pub struct TextStyles {
    styles: HashMap<String, CellPaint>,
    colors: HashMap<String, Color>,
}

impl TextStyles {
    /// Adds the style `name`, or replaces it.
    pub fn add(&mut self, name: impl Into<String>, paint: CellPaint) -> &mut Self {
        let key = normalized_name(&name.into());
        warn_when_css_name(&key, "style");
        if matches!(key.as_str(), UNDERLINE_TAG | STRIKETHROUGH_TAG) {
            warn!("the style name \"{key}\" hides the built-in [{key}] tag; the style is used");
        }
        self.styles.insert(key, paint);
        self
    }

    /// Adds the custom color `name`, usable in `color=`, `background=`, and the shorthand tag, or
    /// replaces it.
    pub fn add_color(&mut self, name: impl Into<String>, color: Color) -> &mut Self {
        let key = normalized_name(&name.into());
        warn_when_css_name(&key, "color");
        self.colors.insert(key, color);
        self
    }

    /// Parses `markup` with the built-in names and hex colors plus the names added here.
    ///
    /// An `[effect=...]` tag is not understood here, because registering its effect needs the
    /// effect store: it stays in the text as a bad tag. Use a [`StyledTextParser`] for those.
    pub fn parse(&self, markup: &str) -> StyledText {
        self.parse_with(markup, None)
    }

    /// Parses `markup`, understanding effect tags when `effects` is given.
    fn parse_with(&self, markup: &str, effects: Option<EffectTags<'_>>) -> StyledText {
        let mut parser = Parser {
            styles: self,
            effects,
            plain_text: String::new(),
            plain_count: 0,
            highlights: Vec::new(),
            open: Vec::new(),
            pauses: Vec::new(),
            problems: Vec::new(),
        };
        parser.run(&markup.chars().collect::<Vec<char>>());
        parser.finish()
    }

    fn color_for_key(&self, key: &str) -> Option<Color> {
        self.colors.get(key).copied().or_else(|| css_color(key))
    }

    /// The gradient a `gradient=` value stands for: two or more color words and an optional
    /// `target=` word. On failure, the problem kind and a sentence that says why.
    fn resolve_gradient(
        &self,
        value: &str,
    ) -> Result<(OklabGradient, CellColorPart), (MarkupProblemKind, Option<String>)> {
        let bad = |reason: String| (MarkupProblemKind::BadGradient, Some(reason));
        let mut colors = Vec::new();
        let mut target = None;
        for word in value.split_whitespace() {
            let Some((name, raw)) = word.split_once('=') else {
                let color = self.resolve_color(word).map_err(|kind| {
                    let detail = format!(
                        "unknown color \"{word}\" in the gradient; write multi-word names \
                         with _ or -"
                    );
                    (kind, Some(detail))
                })?;
                colors.push(color);
                continue;
            };
            if normalized_name(name) != "target" {
                return Err(bad(format!("unknown gradient parameter \"{name}\"")));
            }
            if target.is_some() {
                return Err(bad("the gradient has more than one target".to_owned()));
            }
            let part = CellColorPart::from_target_name(raw).ok_or_else(|| {
                bad(format!(
                    "target must be foreground, background, or both, not \"{raw}\""
                ))
            })?;
            target = Some(part);
        }
        if colors.len() < 2 {
            return Err(bad("a gradient needs at least two colors".to_owned()));
        }
        Ok((
            OklabGradient::evenly_spaced(colors),
            target.unwrap_or(CellColorPart::Foreground),
        ))
    }

    /// The color a `color=` or `background=` value stands for.
    fn resolve_color(&self, value: &str) -> Result<Color, MarkupProblemKind> {
        let trimmed = value.trim();
        if let Some(digits) = trimmed.strip_prefix('#') {
            return parse_hex(digits).ok_or(MarkupProblemKind::BadHex);
        }
        self.color_for_key(&normalized_name(trimmed))
            .ok_or(MarkupProblemKind::UnknownColor)
    }
}

/// Parses styled text in a system, with the names of [`TextStyles`] and with effect tags.
///
/// It bundles the three resources an effect tag needs: the [`TextStyles`], the
/// [`CellEffectRegistry`] that reads the tag's text, and the [`CellEffects`] store that keeps the
/// effect. Each effect tag registers its effect in the store (an equal effect is stored once) and
/// puts the id on the tagged cells, through [`TextHighlight::with_effect`].
///
/// A [`WrappedText`](super::WrappedText) built from a string parses it the same way, with your
/// [`TextStyles`] and effect tags, so you only need this parameter for text that you draw yourself.
///
/// ```ignore
/// fn show_loot(mut text: StyledTextParser, mut grids: Query<GridWriter, With<LogGrid>>) {
///     let line = text.parse("You found the [effect=rainbow target=background]Sunblade[/effect]!");
///     // Write `line` with the styled text writers, like any StyledText.
/// }
/// ```
///
/// A tag the registry does not understand stays in the text as a [`MarkupProblemKind::BadEffect`]
/// problem. Parse the text once and keep the [`StyledText`], rather than every frame.
///
/// The store keeps every effect for the rest of the run, so one `parse` call adds at most 16 effects
/// that the store does not hold yet: further effect tags stay in the text as written, each with a
/// [`MarkupProblemKind::TooManyEffects`] problem. An effect that is already stored does not count.
///
/// Text that a player or another untrusted source wrote must not go through this parameter, or it
/// can spend the store's slots on effects. Parse it with [`TextStyles::parse`], which leaves
/// effect tags as text, or escape it with [`StyledText::escape`].
#[derive(SystemParam)]
pub struct StyledTextParser<'w> {
    styles: Res<'w, TextStyles>,
    registry: Res<'w, CellEffectRegistry>,
    effects: ResMut<'w, CellEffects>,
}

impl StyledTextParser<'_> {
    /// Parses `markup` like [`TextStyles::parse`], and also understands
    /// `[effect=NAME PARAMETER=VALUE ...]...[/effect]` tags.
    pub fn parse(&mut self, markup: &str) -> StyledText {
        let tags = EffectTags {
            registry: &self.registry,
            store: &mut self.effects,
            new_effects: 0,
        };
        self.styles.parse_with(markup, Some(tags))
    }

    /// Whether the [`TextStyles`] resource was added or changed since this system last ran, so
    /// texts parsed from markup must be parsed again.
    pub(super) fn styles_changed(&self) -> bool {
        self.styles.is_changed()
    }
}

/// What the parser needs to turn an effect tag into an id.
struct EffectTags<'a> {
    registry: &'a CellEffectRegistry,
    store: &'a mut CellEffects,
    /// How many effects this parse stored that the store did not hold before.
    new_effects: usize,
}

/// Logs that effect tags need a [`StyledTextParser`], once per run, so a loop over many texts does
/// not flood the log.
fn warn_that_effect_tags_need_the_parser() {
    static WARNED: Once = Once::new();
    WARNED.call_once(|| {
        warn!(
            "an [effect=...] tag was left as text: TextStyles::parse and StyledText::new cannot \
             register effects, so parse with the StyledTextParser system parameter instead"
        );
    });
}

fn warn_when_css_name(key: &str, what: &str) {
    if css_color(key).is_some() {
        warn!("the {what} name \"{key}\" is also a CSS color name; the {what} is used first");
    }
}

/// The lookup key of a name: lowercase, without spaces, underscores, and hyphens.
fn normalized_name(name: &str) -> String {
    name.chars()
        .filter(|character| !matches!(character, ' ' | '_' | '-'))
        .flat_map(char::to_lowercase)
        .collect()
}

fn css_color(key: &str) -> Option<Color> {
    CSS_COLOR_NAMES
        .binary_search_by_key(&key, |(name, _)| *name)
        .ok()
        .and_then(|index| CSS_COLOR_NAMES.get(index))
        .map(|(_, color)| Color::from(*color))
}

/// A color from the hex digits after `#`: 3, 6, or 8 of them.
fn parse_hex(digits: &str) -> Option<Color> {
    let nibbles: Vec<u8> = digits
        .chars()
        .map(|digit| {
            digit
                .to_digit(16)
                .and_then(|value| u8::try_from(value).ok())
        })
        .collect::<Option<_>>()?;
    let bytes: Vec<u8> = match nibbles.len() {
        3 => nibbles.iter().map(|nibble| nibble * 17).collect(),
        6 | 8 => nibbles
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| pair.iter().fold(0, |sum, nibble| sum * 16 + nibble))
            .collect(),
        _ => return None,
    };
    match bytes.as_slice() {
        [red, green, blue] => Some(Color::srgb_u8(*red, *green, *blue)),
        [red, green, blue, alpha] => Some(Color::srgba_u8(*red, *green, *blue, *alpha)),
        _ => None,
    }
}

fn parse_seconds(value: &str) -> Option<f32> {
    value
        .trim()
        .parse::<f32>()
        .ok()
        .filter(|seconds| seconds.is_finite() && *seconds >= 0.0)
}

/// What one tag changes in the cells it covers. A new kind of change is a new field here, so
/// `open_tag` keeps its signature.
#[derive(Clone, Default)]
struct HighlightChange {
    foreground: Option<Color>,
    background: Option<Color>,
    effect: Option<CellEffectId>,
    style: CellStyle,
    removed_style: CellStyle,
    gradient: Option<(OklabGradient, CellColorPart)>,
}

impl HighlightChange {
    fn gradient(gradient: OklabGradient, target: CellColorPart) -> Self {
        Self {
            gradient: Some((gradient, target)),
            ..Self::default()
        }
    }

    fn foreground(color: Color) -> Self {
        Self {
            foreground: Some(color),
            ..Self::default()
        }
    }

    fn background(color: Color) -> Self {
        Self {
            background: Some(color),
            ..Self::default()
        }
    }

    fn effect(effect: CellEffectId) -> Self {
        Self {
            effect: Some(effect),
            ..Self::default()
        }
    }

    fn style(style: CellStyle) -> Self {
        Self {
            style,
            ..Self::default()
        }
    }

    /// Whether the change does nothing, so its highlight is left out.
    fn is_empty(&self) -> bool {
        self.foreground.is_none()
            && self.background.is_none()
            && self.effect.is_none()
            && self.style.is_empty()
            && self.removed_style.is_empty()
            && self.gradient.is_none()
    }
}

struct PendingHighlight {
    start: usize,
    end: Option<usize>,
    change: HighlightChange,
}

struct OpenTag {
    key: String,
    highlight: usize,
}

struct Parser<'a> {
    styles: &'a TextStyles,
    /// `None` when the text is parsed without an effect store, which leaves effect tags as text.
    effects: Option<EffectTags<'a>>,
    plain_text: String,
    plain_count: usize,
    /// In the order the tags were opened, so an inner tag comes after the tag around it.
    highlights: Vec<PendingHighlight>,
    open: Vec<OpenTag>,
    pauses: Vec<(usize, f32)>,
    problems: Vec<MarkupProblem>,
}

impl Parser<'_> {
    fn run(&mut self, characters: &[char]) {
        let mut position = 0;
        while let Some(&character) = characters.get(position) {
            if character != '[' {
                self.push_character(character);
                position += 1;
            } else if characters.get(position + 1) == Some(&'[') {
                self.push_character('[');
                position += 2;
            } else {
                position = self.tag_at(characters, position);
            }
        }
    }

    /// Handles the tag that starts at `position` and returns the position after it.
    fn tag_at(&mut self, characters: &[char], position: usize) -> usize {
        let end = characters
            .iter()
            .enumerate()
            .skip(position + 1)
            .find(|(_, character)| matches!(**character, ']' | '['));
        let Some((end_position, ']')) = end.map(|(index, character)| (index, *character)) else {
            self.keep_literal("[", MarkupProblemKind::UnterminatedTag, position);
            return position + 1;
        };
        let content: String = characters
            .iter()
            .skip(position + 1)
            .take(end_position - position - 1)
            .collect();
        self.handle_tag(&content, position);
        end_position + 1
    }

    fn handle_tag(&mut self, content: &str, position: usize) {
        let tag_text = format!("[{content}]");
        if let Some(name) = content.strip_prefix('/') {
            self.close_tag(name, &tag_text, position);
        } else if let Some((name, value)) = content.split_once('=') {
            self.open_valued_tag(&normalized_name(name), value, &tag_text, position);
        } else {
            self.open_shorthand_tag(&normalized_name(content), &tag_text, position);
        }
    }

    fn open_valued_tag(&mut self, key: &str, value: &str, tag_text: &str, position: usize) {
        match key {
            COLOR_TAG | BACKGROUND_TAG => match self.styles.resolve_color(value) {
                Ok(color) if key == COLOR_TAG => {
                    self.open_tag(key, HighlightChange::foreground(color));
                }
                Ok(color) => self.open_tag(key, HighlightChange::background(color)),
                Err(kind) => self.keep_literal(tag_text, kind, position),
            },
            WAIT_TAG => match parse_seconds(value) {
                Some(seconds) => self.pauses.push((self.plain_count, seconds)),
                None => self.keep_literal(tag_text, MarkupProblemKind::BadSeconds, position),
            },
            EFFECT_TAG => self.open_effect_tag(value, tag_text, position),
            GRADIENT_TAG => match self.styles.resolve_gradient(value) {
                Ok((gradient, target)) => {
                    self.open_tag(key, HighlightChange::gradient(gradient, target));
                }
                Err((kind, detail)) => {
                    self.keep_literal_with_detail(tag_text, kind, position, detail);
                }
            },
            _ => self.keep_literal(tag_text, MarkupProblemKind::UnknownTag, position),
        }
    }

    /// Opens an effect tag: the text after `effect=` goes to the registry, and the effect it
    /// builds is stored. Without an effect store the tag stays as text.
    fn open_effect_tag(&mut self, value: &str, tag_text: &str, position: usize) {
        let Some(tags) = self.effects.as_mut() else {
            warn_that_effect_tags_need_the_parser();
            self.keep_literal(tag_text, MarkupProblemKind::UnknownTag, position);
            return;
        };
        match tags.registry.parse(value) {
            Ok(effect) => {
                // The store never frees an effect, so one text may add only a few new ones.
                if !tags.store.is_stored(&effect) {
                    if tags.new_effects >= MAXIMUM_NEW_EFFECTS_PER_PARSE {
                        self.keep_literal_with_detail(
                            tag_text,
                            MarkupProblemKind::TooManyEffects,
                            position,
                            Some(format!(
                                "a text may add at most {MAXIMUM_NEW_EFFECTS_PER_PARSE} new effects"
                            )),
                        );
                        return;
                    }
                    tags.new_effects += 1;
                }
                let id = tags.store.add(effect);
                self.open_tag(EFFECT_TAG, HighlightChange::effect(id));
            }
            Err(error) => self.keep_literal_with_detail(
                tag_text,
                MarkupProblemKind::BadEffect,
                position,
                Some(error.to_string()),
            ),
        }
    }

    fn open_shorthand_tag(&mut self, key: &str, tag_text: &str, position: usize) {
        if key.is_empty() {
            self.keep_literal(tag_text, MarkupProblemKind::UnknownTag, position);
        } else if let Some(paint) = self.styles.styles.get(key) {
            let (removed_style, style) = paint
                .style_edit()
                .unwrap_or((CellStyle::NONE, CellStyle::NONE));
            let change = HighlightChange {
                foreground: paint.foreground_color(),
                background: paint.background_color(),
                style,
                removed_style,
                ..HighlightChange::default()
            };
            self.open_tag(key, change);
        } else if key == UNDERLINE_TAG {
            self.open_tag(key, HighlightChange::style(CellStyle::UNDERLINE));
        } else if key == STRIKETHROUGH_TAG {
            self.open_tag(key, HighlightChange::style(CellStyle::STRIKETHROUGH));
        } else if key == HIGHLIGHT_TAG {
            let change = HighlightChange {
                foreground: Some(Color::BLACK),
                background: Some(Color::from(GOLD)),
                ..HighlightChange::default()
            };
            self.open_tag(key, change);
        } else if let Some(color) = self.styles.color_for_key(key) {
            self.open_tag(key, HighlightChange::foreground(color));
        } else {
            self.keep_literal(tag_text, MarkupProblemKind::UnknownName, position);
        }
    }

    fn open_tag(&mut self, key: &str, change: HighlightChange) {
        self.open.push(OpenTag {
            key: key.to_owned(),
            highlight: self.highlights.len(),
        });
        self.highlights.push(PendingHighlight {
            start: self.plain_count,
            end: None,
            change,
        });
    }

    fn close_tag(&mut self, name: &str, tag_text: &str, position: usize) {
        let key = normalized_name(name);
        let target = if key.is_empty() {
            self.open.len().checked_sub(1)
        } else {
            self.open.iter().rposition(|tag| tag.key == key)
        };
        let Some(index) = target else {
            self.keep_literal(tag_text, MarkupProblemKind::UnmatchedClose, position);
            return;
        };
        for tag in self.open.drain(index..) {
            // `highlight` was the length of `highlights` when the tag opened, and nothing removes.
            self.highlights[tag.highlight].end = Some(self.plain_count);
        }
    }

    fn push_character(&mut self, character: char) {
        self.plain_text.push(character);
        self.plain_count += 1;
    }

    fn keep_literal(&mut self, tag_text: &str, kind: MarkupProblemKind, position: usize) {
        self.keep_literal_with_detail(tag_text, kind, position, None);
    }

    fn keep_literal_with_detail(
        &mut self,
        tag_text: &str,
        kind: MarkupProblemKind,
        position: usize,
        detail: Option<String>,
    ) {
        for character in tag_text.chars() {
            self.push_character(character);
        }
        self.problems.push(MarkupProblem {
            kind,
            position,
            tag: tag_text.to_owned(),
            detail,
        });
    }

    fn finish(self) -> StyledText {
        let plain_count = self.plain_count;
        let highlights = self
            .highlights
            .into_iter()
            .filter_map(|pending| {
                let end = pending.end.unwrap_or(plain_count);
                let characters: Range<usize> = pending.start..end;
                let change = pending.change;
                if characters.is_empty() || change.is_empty() {
                    return None;
                }
                let mut highlight = TextHighlight::new(characters)
                    .with_style_removed(change.removed_style)
                    .with_style_added(change.style);
                if let Some(foreground) = change.foreground {
                    highlight = highlight.with_foreground(foreground);
                }
                if let Some(background) = change.background {
                    highlight = highlight.with_background(background);
                }
                if let Some(effect) = change.effect {
                    highlight = highlight.with_effect(effect);
                }
                if let Some((gradient, target)) = change.gradient {
                    highlight = highlight.with_gradient(gradient, target);
                }
                Some(highlight)
            })
            .collect();
        StyledText {
            plain_text: self.plain_text,
            highlights,
            pauses: self.pauses,
            problems: self.problems,
        }
    }
}

#[cfg(test)]
mod tests {
    use bevy::color::palettes::css;

    use super::*;
    use crate::terminal::{
        Cell, CellColorPart, CellEffect, DrawTarget, GridCanvas, TextPaintError, WrapRules,
    };

    fn css_color_of(color: Srgba) -> Color {
        Color::from(color)
    }

    /// The highlights as (characters, foreground, background).
    fn ranges(text: &StyledText) -> Vec<(Range<usize>, Option<Color>, Option<Color>)> {
        text.highlights()
            .iter()
            .map(|highlight| {
                (
                    highlight.characters().clone(),
                    highlight.foreground(),
                    highlight.background(),
                )
            })
            .collect()
    }

    fn kinds(text: &StyledText) -> Vec<MarkupProblemKind> {
        text.problems().iter().map(MarkupProblem::kind).collect()
    }

    #[test]
    fn escaped_text_round_trips_to_the_same_plain_text() {
        for original in ["[Bob]", "[[x", "a [red] b", "[", "plain", "é[wait=1]"] {
            let text = StyledText::new(&format!("[red]{}[/red]!", StyledText::escape(original)));
            assert_eq!(text.plain_text(), format!("{original}!"), "{original}");
            assert!(text.problems().is_empty(), "{original}");
            assert!(text.pauses().is_empty(), "{original}");
        }
    }

    #[test]
    fn text_without_tags_is_plain() {
        let text = StyledText::new("Hello, world");
        assert_eq!(text.plain_text(), "Hello, world");
        assert!(text.highlights().is_empty());
        assert!(text.pauses().is_empty());
        assert!(text.problems().is_empty());
    }

    #[test]
    fn a_color_tag_sets_the_foreground() {
        let text = StyledText::new("a[color=red]bc[/color]d");
        assert_eq!(text.plain_text(), "abcd");
        assert_eq!(ranges(&text), [(1..3, Some(css_color_of(css::RED)), None)]);
    }

    #[test]
    fn a_background_tag_sets_the_background() {
        let text = StyledText::new("[background=blue]ab[/background]");
        assert_eq!(ranges(&text), [(0..2, None, Some(css_color_of(css::BLUE)))]);
    }

    #[test]
    fn a_shorthand_color_name_sets_the_foreground() {
        let text = StyledText::new("[red]Goblin[/red] takes [yellow]12[/yellow] damage");
        assert_eq!(text.plain_text(), "Goblin takes 12 damage");
        assert_eq!(
            ranges(&text),
            [
                (0..6, Some(css_color_of(css::RED)), None),
                (13..15, Some(css_color_of(css::YELLOW)), None),
            ]
        );
        assert!(text.problems().is_empty());
    }

    #[test]
    fn a_named_style_sets_foreground_and_background() {
        let mut styles = TextStyles::default();
        let paint = CellPaint::new(Color::BLACK, Color::WHITE);
        styles.add("highlight", paint);
        let text = styles.parse("The [highlight]lantern[/highlight] is");
        assert_eq!(text.plain_text(), "The lantern is");
        assert_eq!(
            ranges(&text),
            [(4..11, Some(Color::BLACK), Some(Color::WHITE))]
        );
    }

    fn styles_of(text: &StyledText) -> Vec<(Range<usize>, CellStyle)> {
        text.highlights()
            .iter()
            .map(|highlight| (highlight.characters().clone(), highlight.style()))
            .collect()
    }

    fn style_at(canvas: &GridCanvas, x: i32) -> CellStyle {
        canvas
            .get(IVec2::new(x, 0))
            .map_or(CellStyle::NONE, |cell| cell.style())
    }

    #[test]
    fn the_underline_and_strikethrough_tags_add_their_decoration() {
        let text = StyledText::new("a[underline]b[/underline]c[strikethrough]d[/strikethrough]");
        assert_eq!(text.plain_text(), "abcd");
        assert!(text.problems().is_empty());
        assert_eq!(
            styles_of(&text),
            [
                (1..2, CellStyle::UNDERLINE),
                (3..4, CellStyle::STRIKETHROUGH)
            ]
        );
        let mut canvas = GridCanvas::new(4, 1, Cell::new(' ', Color::WHITE, Color::BLACK));
        canvas.write_text(IVec2::ZERO, text.plain_text(), text.paint(Color::WHITE));
        let drawn: Vec<CellStyle> = (0..4).map(|x| style_at(&canvas, x)).collect();
        assert_eq!(
            drawn,
            [
                CellStyle::NONE,
                CellStyle::UNDERLINE,
                CellStyle::NONE,
                CellStyle::STRIKETHROUGH
            ]
        );
    }

    #[test]
    fn a_style_only_highlight_is_kept_and_a_color_leaves_the_style_empty() {
        let text = StyledText::new("[underline]a[/underline][red]b[/red]");
        assert_eq!(text.highlights().len(), 2);
        assert_eq!(
            text.highlights()
                .first()
                .and_then(TextHighlight::foreground),
            None
        );
        assert_eq!(
            text.highlights().get(1).map(TextHighlight::style),
            Some(CellStyle::NONE)
        );
    }

    #[test]
    fn style_tags_nest_with_color_tags_and_with_each_other() {
        let text =
            StyledText::new("[red][underline]a[strikethrough]b[/strikethrough][/underline]c");
        assert!(text.problems().is_empty());
        let mut canvas = GridCanvas::new(3, 1, Cell::new(' ', Color::WHITE, Color::BLACK));
        canvas.write_text(IVec2::ZERO, text.plain_text(), text.paint(Color::WHITE));
        assert_eq!(style_at(&canvas, 0), CellStyle::UNDERLINE);
        assert_eq!(
            style_at(&canvas, 1),
            CellStyle::UNDERLINE | CellStyle::STRIKETHROUGH
        );
        assert_eq!(style_at(&canvas, 2), CellStyle::NONE);
        let red = css_color_of(css::RED);
        let colors: Vec<Color> = (0..3)
            .map(|x| {
                canvas
                    .get(IVec2::new(x, 0))
                    .map_or(Color::NONE, |cell| cell.foreground())
            })
            .collect();
        assert_eq!(colors, [red, red, red]);
    }

    #[test]
    fn a_style_tag_nests_with_an_effect_tag() {
        let mut world = world_with_effects();
        let text = parse_with_parser(
            &mut world,
            "[underline][effect=pulse period=2]ab[/effect][/underline]",
        );
        assert!(text.problems().is_empty());
        let mut canvas = GridCanvas::new(2, 1, Cell::new(' ', Color::WHITE, Color::BLACK));
        canvas.write_text(IVec2::ZERO, text.plain_text(), text.paint(Color::WHITE));
        for x in 0..2 {
            assert_eq!(style_at(&canvas, x), CellStyle::UNDERLINE);
            assert!(
                canvas
                    .get(IVec2::new(x, 0))
                    .is_some_and(|cell| cell.effect().is_some())
            );
        }
    }

    #[test]
    fn a_named_style_carries_its_decoration() {
        let mut styles = TextStyles::default();
        styles.add(
            "link",
            CellPaint::foreground(Color::BLACK).with_style(CellStyle::UNDERLINE),
        );
        styles.add(
            "more",
            CellPaint::default().with_style_added(CellStyle::STRIKETHROUGH),
        );
        styles.add(
            "less",
            CellPaint::default().with_style_removed(CellStyle::UNDERLINE),
        );
        let text = styles.parse("[link]a[/link][more]b[/more][less]c[/less]");
        assert!(text.problems().is_empty());
        assert_eq!(
            text.highlights().first().map(TextHighlight::style),
            Some(CellStyle::UNDERLINE)
        );
        assert_eq!(
            text.highlights().get(1).map(TextHighlight::style),
            Some(CellStyle::STRIKETHROUGH)
        );
        assert_eq!(
            text.highlights().first().map(TextHighlight::removed_style),
            Some(CellStyle::STRIKETHROUGH),
            "a set style removes every other decoration, and the one it sets only once"
        );
        let removing = text.highlights().get(2);
        assert_eq!(
            removing.map(TextHighlight::removed_style),
            Some(CellStyle::UNDERLINE)
        );
        assert_eq!(removing.map(TextHighlight::style), Some(CellStyle::NONE));
        assert_eq!(text.highlights().len(), 3);
    }

    #[test]
    fn an_inner_removing_style_cancels_the_outer_underline() {
        let mut styles = TextStyles::default();
        styles.add(
            "plain",
            CellPaint::default().with_style_removed(CellStyle::UNDERLINE),
        );
        let text = styles.parse("[underline]x [plain]y[/plain][/underline]");
        assert!(text.problems().is_empty());
        let mut canvas = GridCanvas::new(3, 1, Cell::new(' ', Color::WHITE, Color::BLACK));
        canvas.write_text(IVec2::ZERO, text.plain_text(), text.paint(Color::WHITE));
        assert_eq!(style_at(&canvas, 0), CellStyle::UNDERLINE);
        assert_eq!(style_at(&canvas, 1), CellStyle::UNDERLINE);
        assert_eq!(style_at(&canvas, 2), CellStyle::NONE);
    }

    fn gradient_canvas(markup: &str, width: u32) -> (StyledText, GridCanvas) {
        let text = StyledText::new(markup);
        let mut canvas = GridCanvas::new(width, 1, Cell::new(' ', Color::WHITE, Color::BLACK));
        canvas.write_text(IVec2::ZERO, text.plain_text(), text.paint(Color::WHITE));
        (text, canvas)
    }

    fn colors_of(canvas: &GridCanvas, width: i32) -> Vec<(Color, Color)> {
        (0..width)
            .map(|x| {
                canvas
                    .get(IVec2::new(x, 0))
                    .map_or((Color::NONE, Color::NONE), |cell| {
                        (cell.foreground(), cell.background())
                    })
            })
            .collect()
    }

    fn evenly(colors: &[Srgba]) -> OklabGradient {
        OklabGradient::evenly_spaced(colors.iter().copied().map(Color::from))
    }

    #[test]
    fn a_gradient_tag_with_two_stops_fades_the_foreground_over_its_own_characters() {
        let (text, canvas) = gradient_canvas("a[gradient=red blue]bcd[/gradient]e", 5);
        assert!(text.problems().is_empty());
        assert_eq!(text.plain_text(), "abcde");
        let gradient = evenly(&[css::RED, css::BLUE]);
        let colors = colors_of(&canvas, 5);
        let foregrounds: Vec<Color> = colors.iter().map(|pair| pair.0).collect();
        assert_eq!(
            foregrounds,
            [
                Color::WHITE,
                gradient.sample(0.0),
                gradient.sample(0.5),
                gradient.sample(1.0),
                Color::WHITE
            ]
        );
        assert!(colors.iter().all(|pair| pair.1 == Color::BLACK));
    }

    #[test]
    fn a_gradient_tag_with_three_stops_passes_through_the_middle_color() {
        let (_, canvas) = gradient_canvas("[gradient=red lime blue]abc[/gradient]", 3);
        let gradient = evenly(&[css::RED, css::LIME, css::BLUE]);
        let foregrounds: Vec<Color> = colors_of(&canvas, 3).iter().map(|pair| pair.0).collect();
        assert_eq!(
            foregrounds,
            [
                gradient.sample(0.0),
                gradient.sample(0.5),
                gradient.sample(1.0)
            ]
        );
    }

    #[test]
    fn each_gradient_target_changes_only_the_colors_it_names() {
        let gradient = evenly(&[css::RED, css::BLUE]);
        for (target, foreground_changes, background_changes) in [
            ("foreground", true, false),
            ("background", false, true),
            ("both", true, true),
        ] {
            let markup = format!("[gradient=red blue target={target}]ab[/gradient]");
            let (text, canvas) = gradient_canvas(&markup, 2);
            assert!(text.problems().is_empty(), "{target}");
            let last = colors_of(&canvas, 2)[1];
            assert_eq!(
                last.0 == gradient.sample(1.0),
                foreground_changes,
                "{target}"
            );
            assert_eq!(
                last.1 == gradient.sample(1.0),
                background_changes,
                "{target}"
            );
        }
        let (_, default_target) = gradient_canvas("[gradient=red blue]ab[/gradient]", 2);
        assert_eq!(colors_of(&default_target, 2)[1].1, Color::BLACK);
    }

    #[test]
    fn a_one_character_gradient_span_uses_the_first_stop() {
        let (_, canvas) = gradient_canvas("[gradient=red blue]a[/gradient]", 1);
        let gradient = evenly(&[css::RED, css::BLUE]);
        assert_eq!(colors_of(&canvas, 1)[0].0, gradient.sample(0.0));
    }

    #[test]
    fn an_inner_color_tag_wins_over_a_gradient_and_an_underline_nests_with_it() {
        let (text, canvas) = gradient_canvas(
            "[gradient=red blue][underline]a[color=lime]b[/color]c[/underline]",
            3,
        );
        assert!(text.problems().is_empty());
        let gradient = evenly(&[css::RED, css::BLUE]);
        let foregrounds: Vec<Color> = colors_of(&canvas, 3).iter().map(|pair| pair.0).collect();
        assert_eq!(
            foregrounds,
            [
                gradient.sample(0.0),
                css_color_of(css::LIME),
                gradient.sample(1.0)
            ]
        );
        assert_eq!(style_at(&canvas, 0), CellStyle::UNDERLINE);
        assert_eq!(style_at(&canvas, 2), CellStyle::UNDERLINE);
    }

    #[test]
    fn a_bad_gradient_tag_stays_visible_with_a_problem() {
        let cases = [
            ("[gradient=red]x[/gradient]", MarkupProblemKind::BadGradient),
            ("[gradient=]x[/gradient]", MarkupProblemKind::BadGradient),
            (
                "[gradient=red nosuchcolor]x[/gradient]",
                MarkupProblemKind::UnknownColor,
            ),
            ("[gradient=red #12]x[/gradient]", MarkupProblemKind::BadHex),
            (
                "[gradient=red blue target=sideways]x[/gradient]",
                MarkupProblemKind::BadGradient,
            ),
            (
                "[gradient=red blue speed=2]x[/gradient]",
                MarkupProblemKind::BadGradient,
            ),
            (
                "[gradient=red blue target=both target=both]x[/gradient]",
                MarkupProblemKind::BadGradient,
            ),
        ];
        for (markup, kind) in cases {
            let text = StyledText::new(markup);
            assert_eq!(kinds(&text).first(), Some(&kind), "{markup}");
            assert_eq!(text.plain_text(), markup, "{markup}");
            assert!(text.highlights().is_empty(), "{markup}");
        }
        let text = StyledText::new("[gradient=red]x");
        assert!(
            text.problems()
                .first()
                .and_then(MarkupProblem::detail)
                .is_some_and(|detail| detail.contains("two colors"))
        );
        for (markup, word) in [
            ("[gradient=red nosuchcolor]x", "nosuchcolor"),
            ("[gradient=red #12]x", "#12"),
        ] {
            let text = StyledText::new(markup);
            let detail = text.problems().first().and_then(MarkupProblem::detail);
            assert!(
                detail.is_some_and(|detail| detail.contains(word) && detail.contains("_ or -")),
                "{markup}"
            );
        }
    }

    #[test]
    fn target_values_ignore_case() {
        for (name, part) in [
            ("foreground", CellColorPart::Foreground),
            ("Foreground", CellColorPart::Foreground),
            ("BACKGROUND", CellColorPart::Background),
            ("Both", CellColorPart::ForegroundAndBackground),
        ] {
            assert_eq!(CellColorPart::from_target_name(name), Some(part), "{name}");
        }
        assert_eq!(CellColorPart::from_target_name("sideways"), None);
        let text = StyledText::new("[gradient=red blue target=BOTH]ab[/gradient]");
        assert!(text.problems().is_empty());
    }

    #[test]
    fn a_user_style_named_underline_wins_over_the_built_in_tag() {
        let mut styles = TextStyles::default();
        styles.add("Underline", CellPaint::foreground(Color::BLACK));
        let text = styles.parse("[underline]a[/underline]");
        assert_eq!(styles_of(&text), [(0..1, CellStyle::NONE)]);
        assert_eq!(
            text.highlights()
                .first()
                .and_then(TextHighlight::foreground),
            Some(Color::BLACK)
        );
    }

    #[test]
    fn the_built_in_highlight_tag_is_black_on_gold() {
        let text = StyledText::new("The [highlight]lantern[/highlight] is");
        assert!(text.problems().is_empty());
        assert_eq!(text.plain_text(), "The lantern is");
        let highlight = text.highlights().first().expect("one highlight");
        assert_eq!(highlight.characters(), &(4..11));
        assert_eq!(highlight.foreground(), Some(Color::BLACK));
        assert_eq!(highlight.background(), Some(Color::from(GOLD)));
    }

    #[test]
    fn a_user_style_named_highlight_wins_over_the_built_in_tag() {
        let mut styles = TextStyles::default();
        let paint = CellPaint::new(Color::WHITE, Color::srgb(0.0, 0.0, 1.0));
        styles.add("Highlight", paint);
        let text = styles.parse("[highlight]a[/highlight]");
        let highlight = text.highlights().first().expect("one highlight");
        assert_eq!(highlight.foreground(), Some(Color::WHITE));
        assert_eq!(highlight.background(), Some(Color::srgb(0.0, 0.0, 1.0)));
    }

    #[test]
    fn adding_or_removing_an_empty_style_does_nothing() {
        let plain = TextHighlight::new(0..1);
        let same = plain
            .clone()
            .with_style_added(CellStyle::NONE)
            .with_style_removed(CellStyle::NONE);
        assert_eq!(plain, same);
    }

    #[test]
    fn a_span_style_adds_to_the_paints_style_change_instead_of_replacing_it() {
        let text = StyledText::new("[underline]ab[/underline]cd");
        let base = TextPaint::solid(Color::WHITE).with_style(CellStyle::STRIKETHROUGH);
        let mut canvas = GridCanvas::new(4, 1, Cell::new(' ', Color::WHITE, Color::BLACK));
        canvas.write_text(IVec2::ZERO, text.plain_text(), text.paint(base));
        let both = CellStyle::UNDERLINE | CellStyle::STRIKETHROUGH;
        let drawn: Vec<CellStyle> = (0..4).map(|x| style_at(&canvas, x)).collect();
        assert_eq!(
            drawn,
            [
                both,
                both,
                CellStyle::STRIKETHROUGH,
                CellStyle::STRIKETHROUGH
            ]
        );
    }

    #[test]
    fn a_span_style_over_a_removing_paint_removes_first_and_then_adds() {
        let text = StyledText::new("[underline]a[/underline]b");
        let base = TextPaint::solid(Color::WHITE).with_style_removed(CellStyle::UNDERLINE);
        let underlined =
            Cell::new(' ', Color::WHITE, Color::BLACK).with_style(CellStyle::UNDERLINE);
        let mut canvas = GridCanvas::new(2, 1, underlined);
        canvas.write_text(IVec2::ZERO, text.plain_text(), text.paint(base));
        assert_eq!(style_at(&canvas, 0), CellStyle::UNDERLINE);
        assert_eq!(style_at(&canvas, 1), CellStyle::NONE);
    }

    #[test]
    fn unclosed_and_mismatched_style_tags_are_reported_like_other_tags() {
        let open = StyledText::new("ab[underline]cd");
        assert!(open.problems().is_empty());
        assert_eq!(styles_of(&open), [(2..4, CellStyle::UNDERLINE)]);
        let stray = StyledText::new("a[/underline]b");
        assert_eq!(stray.plain_text(), "a[/underline]b");
        assert_eq!(kinds(&stray), [MarkupProblemKind::UnmatchedClose]);
        let wrong = StyledText::new("[underline]a[/strikethrough]b");
        assert_eq!(kinds(&wrong), [MarkupProblemKind::UnmatchedClose]);
        let valued = StyledText::new("[underline=1]a[/underline]");
        assert_eq!(kinds(&valued).first(), Some(&MarkupProblemKind::UnknownTag));
        assert!(valued.highlights().is_empty());
    }

    #[test]
    fn a_style_beats_a_color_with_the_same_name() {
        let mut styles = TextStyles::default();
        styles.add("red", CellPaint::foreground(Color::BLACK));
        let text = styles.parse("[red]x[/red] [color=red]y[/color]");
        assert_eq!(
            ranges(&text),
            [
                (0..1, Some(Color::BLACK), None),
                (2..3, Some(css_color_of(css::RED)), None),
            ]
        );
    }

    #[test]
    fn a_custom_color_works_in_every_tag_and_new_leaves_it_literal() {
        let teal = Color::srgb(0.0, 0.5, 0.5);
        let mut styles = TextStyles::default();
        styles.add_color("Deep Teal", teal);
        let text =
            styles.parse("[deep-teal]a[/]\n[color=DEEP_TEAL]b[/color][background=deepteal]c");
        assert!(text.problems().is_empty());
        assert_eq!(
            ranges(&text),
            [
                (0..1, Some(teal), None),
                (2..3, Some(teal), None),
                (3..4, None, Some(teal)),
            ]
        );
        let plain = StyledText::new("[deepteal]a[/deepteal]");
        assert_eq!(plain.plain_text(), "[deepteal]a[/deepteal]");
        assert_eq!(
            kinds(&plain),
            [
                MarkupProblemKind::UnknownName,
                MarkupProblemKind::UnmatchedClose
            ]
        );
    }

    #[test]
    fn a_custom_color_beats_a_css_color_of_the_same_name() {
        let mut styles = TextStyles::default();
        styles.add_color("red", Color::BLACK);
        let text = styles.parse("[red]a[/red]");
        assert_eq!(ranges(&text), [(0..1, Some(Color::BLACK), None)]);
    }

    #[test]
    fn inner_tags_come_after_outer_tags_so_they_win() {
        let text = StyledText::new("[red]ab[blue]cd[/blue]ef[/red]");
        assert_eq!(text.plain_text(), "abcdef");
        assert_eq!(
            ranges(&text),
            [
                (0..6, Some(css_color_of(css::RED)), None),
                (2..4, Some(css_color_of(css::BLUE)), None),
            ]
        );
        let paint = text.paint(Color::WHITE);
        let mut canvas = GridCanvas::new(8, 1, Cell::new(' ', Color::WHITE, Color::BLACK));
        canvas.write_text(IVec2::ZERO, text.plain_text(), &paint);
        let foregrounds: Vec<Color> = (0..6)
            .map(|x| {
                canvas
                    .get(IVec2::new(x, 0))
                    .map_or(Color::NONE, |cell| cell.foreground())
            })
            .collect();
        let red = css_color_of(css::RED);
        let blue = css_color_of(css::BLUE);
        assert_eq!(foregrounds, [red, red, blue, blue, red, red]);
    }

    #[test]
    fn a_bare_close_tag_closes_the_most_recent_tag() {
        let text = StyledText::new("[red]a[blue]b[/]c[/]d");
        assert_eq!(
            ranges(&text),
            [
                (0..3, Some(css_color_of(css::RED)), None),
                (1..2, Some(css_color_of(css::BLUE)), None),
            ]
        );
        assert!(text.problems().is_empty());
    }

    #[test]
    fn a_named_close_tag_also_closes_the_tags_opened_after_it() {
        let text = StyledText::new("[red]a[blue]b[/red]c");
        assert_eq!(
            ranges(&text),
            [
                (0..2, Some(css_color_of(css::RED)), None),
                (1..2, Some(css_color_of(css::BLUE)), None),
            ]
        );
        assert!(text.problems().is_empty());
    }

    #[test]
    fn a_double_bracket_is_a_literal_bracket_and_a_lone_close_bracket_is_literal() {
        let text = StyledText::new("[[red] a]b [[[red]c");
        assert_eq!(text.plain_text(), "[red] a]b [c");
        assert_eq!(
            ranges(&text),
            [(11..12, Some(css_color_of(css::RED)), None)]
        );
        assert!(text.problems().is_empty());
    }

    #[test]
    fn tags_that_are_still_open_run_to_the_end_without_a_problem() {
        let text = StyledText::new("ab[red]cd");
        assert_eq!(ranges(&text), [(2..4, Some(css_color_of(css::RED)), None)]);
        assert!(text.problems().is_empty());
    }

    #[test]
    fn an_empty_range_adds_no_highlight() {
        let text = StyledText::new("a[red][/red]b");
        assert!(text.highlights().is_empty());
        assert_eq!(text.plain_text(), "ab");
    }

    #[test]
    fn every_bad_tag_stays_visible_with_a_problem() {
        let cases = [
            ("[colr=red]oops[/colr]", MarkupProblemKind::UnknownTag),
            ("[effect=wave]x", MarkupProblemKind::UnknownTag),
            ("[]", MarkupProblemKind::UnknownTag),
            ("[nosuchname]x", MarkupProblemKind::UnknownName),
            ("[color=nosuchcolor]x", MarkupProblemKind::UnknownColor),
            ("[color=#12]x", MarkupProblemKind::BadHex),
            ("[background=#gg0000]x", MarkupProblemKind::BadHex),
            ("[wait=abc]x", MarkupProblemKind::BadSeconds),
            ("[wait=-1]x", MarkupProblemKind::BadSeconds),
            ("[wait=inf]x", MarkupProblemKind::BadSeconds),
            ("[/red]x", MarkupProblemKind::UnmatchedClose),
            ("[/]x", MarkupProblemKind::UnmatchedClose),
            ("a [red", MarkupProblemKind::UnterminatedTag),
        ];
        for (markup, kind) in cases {
            let text = StyledText::new(markup);
            assert_eq!(kinds(&text).first(), Some(&kind), "{markup}");
            assert!(text.pauses().is_empty(), "{markup}");
        }
        let text = StyledText::new("[colr=red]oops[/colr]");
        assert_eq!(text.plain_text(), "[colr=red]oops[/colr]");
        assert_eq!(text.problems().len(), 2);
        assert_eq!(
            text.problems().first().map(MarkupProblem::tag),
            Some("[colr=red]")
        );
        assert_eq!(
            kinds(&text),
            [
                MarkupProblemKind::UnknownTag,
                MarkupProblemKind::UnmatchedClose
            ]
        );
    }

    fn world_with_effects() -> World {
        let mut world = World::new();
        world.init_resource::<TextStyles>();
        world.init_resource::<CellEffectRegistry>();
        world.init_resource::<CellEffects>();
        world
    }

    fn parse_with_parser(world: &mut World, markup: &str) -> StyledText {
        use bevy::ecs::system::RunSystemOnce;

        let markup = markup.to_owned();
        world
            .run_system_once(move |mut parser: StyledTextParser| parser.parse(&markup))
            .expect("the parser system runs")
    }

    fn effects_of(text: &StyledText) -> Vec<Option<CellEffectId>> {
        text.highlights()
            .iter()
            .map(TextHighlight::effect)
            .collect()
    }

    #[test]
    fn an_effect_tag_registers_its_effect_once_and_marks_exactly_the_tagged_cells() {
        let mut world = world_with_effects();
        let text = parse_with_parser(
            &mut world,
            "ab[effect=pulse period=2 target=foreground]cd[/effect]e\
             [effect=pulse period=2 target=foreground]f[/effect]",
        );
        assert!(text.problems().is_empty());
        assert_eq!(text.plain_text(), "abcdef");
        let ids = effects_of(&text);
        assert_eq!(ids.len(), 2);
        assert_eq!(ids[0], ids[1], "the equal effect is stored once");
        let first = ids[0].expect("the highlights carry an effect");
        let store = world.resource::<CellEffects>();
        assert_eq!(
            store.get(first),
            Some(&CellEffect::Pulse {
                period_seconds: 2.0,
                color: Color::WHITE,
                strength: 1.0,
                target: CellColorPart::Foreground,
            })
        );
        assert!(
            CellEffectId::from_index(1).is_some_and(|next| store.get(next).is_none()),
            "only one effect was stored"
        );
        let mut canvas = GridCanvas::new(8, 1, Cell::new(' ', Color::WHITE, Color::BLACK));
        canvas.write_text(IVec2::ZERO, text.plain_text(), text.paint(Color::WHITE));
        let marked: Vec<bool> = (0..6)
            .map(|x| {
                canvas
                    .get(IVec2::new(x, 0))
                    .is_some_and(|cell| cell.effect() == Some(first))
            })
            .collect();
        assert_eq!(marked, [false, false, true, true, false, true]);
    }

    #[test]
    fn different_effect_tags_get_different_ids() {
        let mut world = world_with_effects();
        let text = parse_with_parser(
            &mut world,
            "[effect=pulse period=2]a[/effect][effect=pulse period=3]b[/effect]",
        );
        let ids = effects_of(&text);
        assert_eq!(ids.len(), 2);
        assert_ne!(ids[0], ids[1]);
    }

    #[test]
    fn one_parse_adds_at_most_sixteen_new_effects_and_the_rest_stay_text() {
        let mut world = world_with_effects();
        let markup: String = (1..=40)
            .map(|length| format!("[effect=rainbow length={length}]x[/effect]"))
            .collect();
        let text = parse_with_parser(&mut world, &markup);
        let ids = effects_of(&text);
        assert_eq!(ids.len(), 16);
        let too_many = kinds(&text)
            .into_iter()
            .filter(|kind| *kind == MarkupProblemKind::TooManyEffects)
            .count();
        assert_eq!(too_many, 24);
        assert!(
            text.problems()
                .iter()
                .find(|problem| problem.kind() == MarkupProblemKind::TooManyEffects)
                .and_then(MarkupProblem::detail)
                .is_some_and(|detail| detail.contains("16"))
        );
        // A legitimate effect after that parse still gets a real id, not the inert one.
        let later = parse_with_parser(&mut world, "[effect=rainbow length=0.5]y[/effect]");
        let later_ids = effects_of(&later);
        assert_eq!(later_ids.len(), 1);
        assert!(later_ids[0].is_some_and(|id| world.resource::<CellEffects>().get(id).is_some()));
    }

    #[test]
    fn effects_the_store_already_holds_do_not_count_toward_the_limit() {
        let mut world = world_with_effects();
        let first: String = (1..=16)
            .map(|length| format!("[effect=rainbow length={length}]x[/effect]"))
            .collect();
        let _ = parse_with_parser(&mut world, &first);
        let again: String = (1..=20)
            .map(|length| format!("[effect=rainbow length={length}]x[/effect]"))
            .collect();
        let text = parse_with_parser(&mut world, &again);
        // Sixteen are stored already, so four are new and fit.
        assert_eq!(effects_of(&text).len(), 20);
        assert!(text.problems().is_empty());
    }

    #[test]
    fn the_target_in_an_effect_tag_picks_the_colors_and_each_effect_has_its_default() {
        let mut world = world_with_effects();
        let text = parse_with_parser(
            &mut world,
            "[effect=flash period=1]a[/effect]\
             [effect=flash period=1 target=both]b[/effect]\
             [effect=rainbow length=4 target=background]c[/effect]",
        );
        assert!(text.problems().is_empty());
        let store = world.resource::<CellEffects>();
        let effects: Vec<Option<&CellEffect>> = effects_of(&text)
            .into_iter()
            .map(|id| id.and_then(|id| store.get(id)))
            .collect();
        assert!(matches!(
            effects[0],
            Some(CellEffect::Flash {
                target: CellColorPart::Background,
                ..
            })
        ));
        assert!(matches!(
            effects[1],
            Some(CellEffect::Flash {
                target: CellColorPart::ForegroundAndBackground,
                ..
            })
        ));
        assert!(matches!(
            effects[2],
            Some(CellEffect::Rainbow {
                target: CellColorPart::Background,
                ..
            })
        ));
    }

    #[test]
    fn a_malformed_effect_tag_stays_as_text_with_a_problem_and_registers_nothing() {
        let mut world = world_with_effects();
        let text = parse_with_parser(&mut world, "a[effect=sparkle]b[/effect]c");
        assert_eq!(text.plain_text(), "a[effect=sparkle]b[/effect]c");
        assert!(text.highlights().is_empty());
        assert_eq!(
            kinds(&text),
            [
                MarkupProblemKind::BadEffect,
                MarkupProblemKind::UnmatchedClose
            ]
        );
        let problem = text.problems().first().expect("the bad tag is listed");
        assert_eq!(problem.tag(), "[effect=sparkle]");
        assert!(
            problem
                .detail()
                .is_some_and(|detail| detail.contains("sparkle"))
        );
        let store = world.resource::<CellEffects>();
        assert!(CellEffectId::from_index(0).is_some_and(|first| store.get(first).is_none()));
        let missing = parse_with_parser(&mut world, "[effect=wave speed=1]x[/effect]");
        assert_eq!(kinds(&missing).first(), Some(&MarkupProblemKind::BadEffect));
    }

    #[test]
    fn an_effect_tag_through_plain_parsing_is_a_bad_tag() {
        let markup = "[effect=wave speed=1 length=2]x[/effect]";
        for text in [StyledText::new(markup), TextStyles::default().parse(markup)] {
            assert_eq!(text.plain_text(), markup);
            assert!(text.highlights().is_empty());
            assert_eq!(
                kinds(&text),
                [
                    MarkupProblemKind::UnknownTag,
                    MarkupProblemKind::UnmatchedClose
                ]
            );
        }
    }

    #[test]
    fn an_unterminated_bracket_before_another_tag_leaves_the_next_tag_working() {
        let text = StyledText::new("[a [red]b[/red]");
        assert_eq!(text.plain_text(), "[a b");
        assert_eq!(kinds(&text), [MarkupProblemKind::UnterminatedTag]);
        assert_eq!(ranges(&text), [(3..4, Some(css_color_of(css::RED)), None)]);
    }

    #[test]
    fn names_ignore_case_spaces_underscores_and_hyphens() {
        for name in ["Alice Blue", "alice_blue", "ALICEBLUE", "alice-blue"] {
            let text = StyledText::new(&format!("[color={name}]x[/color][{name}]y"));
            assert!(text.problems().is_empty(), "{name}");
            let alice = css_color_of(css::ALICE_BLUE);
            assert_eq!(
                ranges(&text),
                [(0..1, Some(alice), None), (1..2, Some(alice), None)],
                "{name}"
            );
        }
        let text = StyledText::new("[COLOR=red]a[/Color]");
        assert_eq!(ranges(&text).len(), 1);
        assert!(text.problems().is_empty());
    }

    #[test]
    fn hex_colors_come_in_three_forms() {
        let text = StyledText::new(
            "[color=#f80]a[/color][color=#ff8000]b[/color][color=#ff800040]c[/color]",
        );
        assert!(text.problems().is_empty());
        let orange = Color::srgb_u8(255, 136, 0);
        let exact = Color::srgb_u8(255, 128, 0);
        let faint = Color::srgba_u8(255, 128, 0, 64);
        assert_eq!(
            ranges(&text),
            [
                (0..1, Some(orange), None),
                (1..2, Some(exact), None),
                (2..3, Some(faint), None),
            ]
        );
    }

    #[test]
    fn indices_count_characters_not_bytes() {
        let text = StyledText::new("é[red]é[/red]é[wait=1]x[é");
        assert_eq!(text.plain_text(), "éééx[é");
        assert_eq!(ranges(&text), [(1..2, Some(css_color_of(css::RED)), None)]);
        assert_eq!(text.pauses(), [(3, 1.0)]);
        let problem = text.problems().first();
        assert_eq!(problem.map(MarkupProblem::position), Some(23));
    }

    #[test]
    fn pauses_sit_at_the_character_index_where_they_were_written() {
        let text = StyledText::new("[wait=0.25]ab[wait=1]c[wait=2][wait=3]");
        assert_eq!(text.plain_text(), "abc");
        assert_eq!(text.pauses(), [(0, 0.25), (2, 1.0), (3, 2.0), (3, 3.0)]);
    }

    #[test]
    fn a_typewriter_made_from_the_text_pauses_at_the_wait_spot() -> Result<(), TextPaintError> {
        let text = StyledText::new("ab[wait=1]cd");
        let reveal = text.typewriter(TypewriterReveal::new(2.0)?);
        let plain = text.plain_text();
        assert_eq!(reveal.visible_characters_at(plain, 1.0), 2);
        assert_eq!(reveal.visible_characters_at(plain, 2.0), 2);
        assert_eq!(reveal.visible_characters_at(plain, 2.5), 3);
        assert_eq!(reveal.visible_characters_at(plain, 3.0), 4);
        Ok(())
    }

    #[test]
    fn the_paint_keeps_the_base_highlights_before_the_text_highlights() {
        let base = TextPaint::solid(Color::WHITE)
            .with_highlight(TextHighlight::new(0..1).with_foreground(Color::BLACK));
        let paint = StyledText::new("[red]ab").paint(base);
        assert_eq!(paint.highlights().len(), 2);
        assert_eq!(
            paint
                .highlights()
                .first()
                .and_then(TextHighlight::foreground),
            Some(Color::BLACK)
        );
    }

    #[test]
    fn the_styled_writer_draws_highlighted_wrapped_cells() {
        let mut styles = TextStyles::default();
        styles.add("mark", CellPaint::new(Color::BLACK, Color::WHITE));
        let text = styles.parse("[red]ab[/red] [mark]cd[/mark] ef");
        let mut canvas = GridCanvas::new(8, 3, Cell::new(' ', Color::WHITE, Color::BLACK));
        canvas.write_styled_wrapped_text(
            IVec2::new(1, 0),
            &text,
            WrapRules::width(5),
            Color::WHITE,
        );
        let cell = |x: i32, y: i32| canvas.get(IVec2::new(x, y)).copied().unwrap_or_default();
        assert_eq!(cell(1, 0).glyph(), 'a');
        assert_eq!(cell(1, 0).foreground(), css_color_of(css::RED));
        assert_eq!(cell(3, 0).foreground(), Color::WHITE);
        // "ab cd" fits in 5 cells, then "ef" wraps.
        assert_eq!(cell(4, 0).glyph(), 'c');
        assert_eq!(cell(4, 0).foreground(), Color::BLACK);
        assert_eq!(cell(4, 0).background(), Color::WHITE);
        assert_eq!(cell(1, 1).glyph(), 'e');
        assert_eq!(cell(1, 1).background(), Color::BLACK);
    }
}
