//! [`CellPaint`]: which parts of a cell a drawing call changes.
//!
//! Boxes, lines, shapes, fills, and stamps take a [`CellPaint`] instead of two colors, so a
//! frame drawn over a tinted map can change only the foreground and keep the map's background.

use bevy::prelude::*;

use super::{
    cell_style::{CellEffectId, CellStyle, CellWidth},
    grid::{Cell, GlyphTint},
};

/// Says which parts of a cell a drawing call changes.
///
/// A color, style, or effect that is not set keeps what is already in the cell: a paint changes
/// only what it names. A default paint changes nothing, but calls that take a glyph
/// (`fill_rectangle`, `draw_line`, `draw_shape`, `stamp_onto`) still write that glyph and reset
/// its tint.
///
/// ```ignore
/// // Walls keep whatever background the map has under them.
/// grid.draw_box(room, LineStyle::Single, CellPaint::foreground(WALL_GRAY));
/// // Floor sets both colors.
/// grid.fill_rectangle(room, '.', CellPaint::new(FLOOR_GRAY, FLOOR_BACKGROUND));
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Reflect)]
pub struct CellPaint {
    foreground: Option<Color>,
    background: Option<Color>,
    inverted: bool,
    /// `None` keeps the cell's style.
    style: Option<StyleChange>,
    /// `None` keeps the cell's effect.
    effect: Option<EffectChange>,
}

/// Every decoration a cell style can hold today. A set style removes all of these first.
const ALL_DECORATIONS: CellStyle = CellStyle::UNDERLINE.union(CellStyle::STRIKETHROUGH);

/// What a paint does to a cell's style when it names one. The last call on a paint wins.
#[derive(Clone, Copy, Debug, PartialEq, Reflect)]
enum StyleChange {
    Set(CellStyle),
    Add(CellStyle),
    Remove(CellStyle),
    /// Takes the first decorations off, then puts the second ones on. Only text highlights make
    /// this, when they add decorations to a paint that removes some.
    RemoveThenAdd(CellStyle, CellStyle),
}

/// What a paint does to a cell's per-cell effect when it names one.
#[derive(Clone, Copy, Debug, PartialEq, Reflect)]
enum EffectChange {
    Set(CellEffectId),
    Clear,
}

impl CellPaint {
    /// A paint that sets both the foreground (glyph) color and the background color.
    #[must_use]
    pub const fn new(foreground: Color, background: Color) -> Self {
        Self {
            foreground: Some(foreground),
            background: Some(background),
            ..Self::unset()
        }
    }

    /// A paint that sets only the foreground (glyph) color and keeps the cell's background.
    #[must_use]
    pub const fn foreground(color: Color) -> Self {
        Self {
            foreground: Some(color),
            ..Self::unset()
        }
    }

    /// A paint that sets only the background color and keeps the cell's foreground.
    #[must_use]
    pub const fn background(color: Color) -> Self {
        Self {
            background: Some(color),
            ..Self::unset()
        }
    }

    /// A paint that names nothing. `Default` is the same, but this one works in const code.
    pub(super) const fn unset() -> Self {
        Self {
            foreground: None,
            background: None,
            inverted: false,
            style: None,
            effect: None,
        }
    }

    /// The same paint, but the foreground and background swap places as the last step of
    /// [`apply`](Self::apply).
    ///
    /// An inverted paint that leaves a color unset swaps against the cell's existing color, so
    /// redrawing it every frame toggles the look. Set both colors for a stable inverted look.
    #[must_use]
    pub const fn inverted(self) -> Self {
        Self {
            inverted: true,
            ..self
        }
    }

    /// The same paint with its foreground (glyph) color set to `color`. The rest stays.
    #[must_use]
    pub const fn with_foreground(self, color: Color) -> Self {
        Self {
            foreground: Some(color),
            ..self
        }
    }

    /// The same paint with its background color set to `color`. The rest stays.
    #[must_use]
    pub const fn with_background(self, color: Color) -> Self {
        Self {
            background: Some(color),
            ..self
        }
    }

    /// The same paint that also sets the cell's text decorations to `style`. A paint without a
    /// style keeps each cell's own.
    #[must_use]
    pub const fn with_style(self, style: CellStyle) -> Self {
        Self {
            style: Some(StyleChange::Set(style)),
            ..self
        }
    }

    /// The same paint that adds the decorations of `style` to each cell's own and keeps the rest.
    /// The last style call on a paint wins.
    #[must_use]
    pub const fn with_style_added(self, style: CellStyle) -> Self {
        Self {
            style: Some(StyleChange::Add(style)),
            ..self
        }
    }

    /// The same paint that takes the decorations of `style` off each cell and keeps the rest.
    /// The last style call on a paint wins.
    #[must_use]
    pub const fn with_style_removed(self, style: CellStyle) -> Self {
        Self {
            style: Some(StyleChange::Remove(style)),
            ..self
        }
    }

    /// The same paint that also sets the cell's per-cell effect to `effect`. A paint that names no
    /// effect keeps each cell's own.
    #[must_use]
    pub const fn with_effect(self, effect: CellEffectId) -> Self {
        Self {
            effect: Some(EffectChange::Set(effect)),
            ..self
        }
    }

    /// The same paint that also removes the cell's per-cell effect.
    #[must_use]
    pub const fn without_effect(self) -> Self {
        Self {
            effect: Some(EffectChange::Clear),
            ..self
        }
    }

    /// Only this paint's style and effect changes: no colors, not inverted. Text paints keep this
    /// part of a cell paint and add their own colors per character.
    pub(super) const fn style_and_effect(self) -> Self {
        Self {
            style: self.style,
            effect: self.effect,
            ..Self::unset()
        }
    }

    /// The decorations this paint takes off and then puts on a cell, as `(removed, added)`, or
    /// `None` when it keeps the cell's style. A set style removes every decoration and then adds
    /// its own. A named style in styled text uses this to carry its decorations.
    pub(super) const fn style_edit(&self) -> Option<(CellStyle, CellStyle)> {
        match self.style {
            Some(StyleChange::Set(style)) => Some((ALL_DECORATIONS, style)),
            Some(StyleChange::Add(style)) => Some((CellStyle::NONE, style)),
            Some(StyleChange::Remove(style)) => Some((style, CellStyle::NONE)),
            Some(StyleChange::RemoveThenAdd(removed, added)) => Some((removed, added)),
            None => None,
        }
    }

    /// The same paint that, after its own style change, also takes the decorations of `removed`
    /// off each cell and then puts the decorations of `added` on. With both empty the paint is
    /// unchanged.
    pub(super) const fn with_style_edited_after(
        self,
        removed: CellStyle,
        added: CellStyle,
    ) -> Self {
        if removed.is_empty() && added.is_empty() {
            return self;
        }
        let change = match self.style {
            None => StyleChange::RemoveThenAdd(removed, added),
            Some(StyleChange::Set(own)) => StyleChange::Set(own.without(removed).union(added)),
            Some(StyleChange::Add(own)) => {
                StyleChange::RemoveThenAdd(removed, own.without(removed).union(added))
            }
            Some(StyleChange::Remove(own)) => StyleChange::RemoveThenAdd(own.union(removed), added),
            Some(StyleChange::RemoveThenAdd(own_removed, own_added)) => StyleChange::RemoveThenAdd(
                own_removed.union(removed),
                own_added.without(removed).union(added),
            ),
        };
        Self {
            style: Some(change),
            ..self
        }
    }

    /// The foreground color this paint sets, or `None` when it keeps the cell's.
    #[must_use]
    pub const fn foreground_color(&self) -> Option<Color> {
        self.foreground
    }

    /// The background color this paint sets, or `None` when it keeps the cell's.
    #[must_use]
    pub const fn background_color(&self) -> Option<Color> {
        self.background
    }

    /// Whether the paint swaps foreground and background as its last step.
    #[must_use]
    pub const fn is_inverted(&self) -> bool {
        self.inverted
    }

    /// Paints `existing` and returns the result.
    ///
    /// A color the paint does not set stays as it was. `Some(glyph)` writes that glyph and resets
    /// the tint to [`GlyphTint::Foreground`]; `None` keeps the glyph and its tint. An inverted
    /// paint swaps the resulting foreground and background last.
    #[must_use]
    pub fn apply(self, existing: Cell, glyph: Option<char>) -> Cell {
        let mut painted = existing;
        if let Some(glyph) = glyph {
            // A new glyph is a fresh write, not a recolor, so it drops any wide half it was read as.
            painted = painted
                .with_glyph(glyph)
                .with_tint(GlyphTint::Foreground)
                .with_width(CellWidth::Single);
        }
        if let Some(foreground) = self.foreground {
            painted = painted.with_foreground(foreground);
        }
        if let Some(background) = self.background {
            painted = painted.with_background(background);
        }
        match self.style {
            Some(StyleChange::Set(style)) => painted = painted.with_style(style),
            Some(StyleChange::Add(style)) => painted = painted.with_style_added(style),
            Some(StyleChange::Remove(style)) => painted = painted.with_style_removed(style),
            Some(StyleChange::RemoveThenAdd(removed, added)) => {
                painted = painted.with_style_removed(removed).with_style_added(added);
            }
            None => {}
        }
        match self.effect {
            Some(EffectChange::Set(effect)) => painted = painted.with_effect(effect),
            Some(EffectChange::Clear) => painted = painted.without_effect(),
            None => {}
        }
        if self.inverted {
            painted = painted.inverted();
        }
        painted
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: Color = Color::srgb(1.0, 0.0, 0.0);
    const GREEN: Color = Color::srgb(0.0, 1.0, 0.0);
    const BLUE: Color = Color::srgb(0.0, 0.0, 1.0);

    fn base() -> Cell {
        Cell::new('a', RED, GREEN).with_tint(GlyphTint::OwnColors)
    }

    #[test]
    fn the_default_paint_changes_nothing() {
        assert_eq!(CellPaint::default().apply(base(), None), base());
    }

    #[test]
    fn a_foreground_paint_keeps_the_background() {
        let painted = CellPaint::foreground(BLUE).apply(base(), None);
        assert_eq!(painted.foreground(), BLUE);
        assert_eq!(painted.background(), GREEN);
    }

    #[test]
    fn a_background_paint_keeps_the_foreground() {
        let painted = CellPaint::background(BLUE).apply(base(), None);
        assert_eq!(painted.foreground(), RED);
        assert_eq!(painted.background(), BLUE);
    }

    #[test]
    fn a_full_paint_replaces_both_colors() {
        let painted = CellPaint::new(BLUE, RED).apply(base(), None);
        assert_eq!((painted.foreground(), painted.background()), (BLUE, RED));
    }

    #[test]
    fn a_glyph_resets_the_tint() {
        let painted = CellPaint::default().apply(base(), Some('b'));
        assert_eq!(painted.glyph(), 'b');
        assert_eq!(painted.tint(), GlyphTint::Foreground);
    }

    #[test]
    fn no_glyph_keeps_the_glyph_and_the_tint() {
        let painted = CellPaint::foreground(BLUE).apply(base(), None);
        assert_eq!(painted.glyph(), 'a');
        assert_eq!(painted.tint(), GlyphTint::OwnColors);
    }

    #[test]
    fn inverting_swaps_after_the_colors_are_applied() {
        let painted = CellPaint::new(BLUE, RED).inverted().apply(base(), None);
        assert_eq!((painted.foreground(), painted.background()), (RED, BLUE));
    }

    #[test]
    fn a_foreground_only_inverted_paint_swaps_with_the_old_background() {
        let paint = CellPaint::foreground(BLUE).inverted();
        let painted = paint.apply(base(), None);
        assert_eq!((painted.foreground(), painted.background()), (GREEN, BLUE));
    }

    fn effect_id() -> CellEffectId {
        CellEffectId::from_index(3).expect("index 3 fits")
    }

    #[test]
    fn an_unset_style_and_effect_keep_the_cells() {
        let styled = base()
            .with_style(CellStyle::UNDERLINE)
            .with_effect(effect_id());
        let painted = CellPaint::foreground(BLUE).apply(styled, None);
        assert_eq!(painted.style(), CellStyle::UNDERLINE);
        assert_eq!(painted.effect(), Some(effect_id()));
    }

    #[test]
    fn with_style_replaces_the_cells_style() {
        let styled = base().with_style(CellStyle::UNDERLINE);
        let painted = CellPaint::default()
            .with_style(CellStyle::STRIKETHROUGH)
            .apply(styled, None);
        assert_eq!(painted.style(), CellStyle::STRIKETHROUGH);
        let cleared = CellPaint::default()
            .with_style(CellStyle::NONE)
            .apply(styled, None);
        assert!(cleared.style().is_empty());
    }

    #[test]
    fn with_effect_sets_and_without_effect_clears() {
        let painted = CellPaint::default()
            .with_effect(effect_id())
            .apply(base(), None);
        assert_eq!(painted.effect(), Some(effect_id()));
        let cleared = CellPaint::default().without_effect().apply(painted, None);
        assert_eq!(cleared.effect(), None);
    }

    #[test]
    fn style_added_and_removed_change_only_the_named_flags() {
        let underlined = base().with_style(CellStyle::UNDERLINE);
        let added = CellPaint::default()
            .with_style_added(CellStyle::STRIKETHROUGH)
            .apply(underlined, None);
        assert!(added.style().contains(CellStyle::UNDERLINE));
        assert!(added.style().contains(CellStyle::STRIKETHROUGH));
        let removed = CellPaint::default()
            .with_style_removed(CellStyle::UNDERLINE)
            .apply(added, None);
        assert_eq!(removed.style(), CellStyle::STRIKETHROUGH);
    }

    #[test]
    fn the_last_style_call_on_a_paint_wins() {
        let underlined = base().with_style(CellStyle::UNDERLINE);
        let set_last = CellPaint::default()
            .with_style_added(CellStyle::STRIKETHROUGH)
            .with_style(CellStyle::NONE)
            .apply(underlined, None);
        assert!(set_last.style().is_empty());
        let removed_last = CellPaint::default()
            .with_style(CellStyle::STRIKETHROUGH)
            .with_style_removed(CellStyle::UNDERLINE)
            .apply(underlined, None);
        assert!(removed_last.style().is_empty());
    }

    #[test]
    fn also_adding_a_style_keeps_the_paints_own_change() {
        let underlined = base().with_style(CellStyle::UNDERLINE);
        let kept =
            CellPaint::default().with_style_edited_after(CellStyle::NONE, CellStyle::STRIKETHROUGH);
        let painted = kept.apply(underlined, None);
        assert_eq!(painted.style().bits(), 0b11);
        let set = CellPaint::default()
            .with_style(CellStyle::UNDERLINE)
            .with_style_edited_after(CellStyle::NONE, CellStyle::STRIKETHROUGH)
            .apply(base(), None);
        assert_eq!(set.style().bits(), 0b11);
        let removed = CellPaint::default()
            .with_style_removed(CellStyle::UNDERLINE)
            .with_style_edited_after(CellStyle::NONE, CellStyle::STRIKETHROUGH)
            .apply(underlined, None);
        assert_eq!(removed.style(), CellStyle::STRIKETHROUGH);
        let taken = kept
            .with_style_edited_after(CellStyle::STRIKETHROUGH, CellStyle::NONE)
            .apply(underlined, None);
        assert_eq!(taken.style(), CellStyle::UNDERLINE);
        assert_eq!(
            kept.style_edit(),
            Some((CellStyle::NONE, CellStyle::STRIKETHROUGH))
        );
        assert_eq!(
            CellPaint::default()
                .with_style_removed(CellStyle::UNDERLINE)
                .style_edit(),
            Some((CellStyle::UNDERLINE, CellStyle::NONE))
        );
        assert_eq!(CellPaint::default().style_edit(), None);
    }

    #[test]
    fn the_cell_style_helpers_add_and_remove_flags() {
        let both = base().with_style_added(CellStyle::UNDERLINE | CellStyle::STRIKETHROUGH);
        assert_eq!(both.style().bits(), 0b11);
        let one = both.with_style_removed(CellStyle::UNDERLINE);
        assert_eq!(one.style(), CellStyle::STRIKETHROUGH);
    }

    #[test]
    fn with_foreground_sets_only_the_foreground() {
        let paint = CellPaint::background(GREEN)
            .inverted()
            .with_foreground(BLUE);
        assert_eq!(paint.foreground_color(), Some(BLUE));
        assert_eq!(paint.background_color(), Some(GREEN));
        assert!(paint.is_inverted());
        let replaced = CellPaint::foreground(RED).with_foreground(BLUE);
        assert_eq!(replaced.foreground_color(), Some(BLUE));
    }

    #[test]
    fn with_background_sets_only_the_background() {
        let paint = CellPaint::foreground(RED).inverted().with_background(BLUE);
        assert_eq!(paint.foreground_color(), Some(RED));
        assert_eq!(paint.background_color(), Some(BLUE));
        assert!(paint.is_inverted());
        let replaced = CellPaint::background(GREEN).with_background(BLUE);
        assert_eq!(replaced.background_color(), Some(BLUE));
    }

    #[test]
    fn the_getters_report_what_was_set() {
        let paint = CellPaint::foreground(BLUE).inverted();
        assert_eq!(paint.foreground_color(), Some(BLUE));
        assert_eq!(paint.background_color(), None);
        assert!(paint.is_inverted());
        assert!(!CellPaint::default().is_inverted());
    }

    #[test]
    fn the_cell_with_methods_change_one_part() {
        let cell = base();
        assert_eq!(cell.with_glyph('z').glyph(), 'z');
        assert_eq!(cell.with_foreground(BLUE).foreground(), BLUE);
        assert_eq!(cell.with_background(BLUE).background(), BLUE);
        let swapped = cell.inverted();
        assert_eq!((swapped.foreground(), swapped.background()), (GREEN, RED));
        assert_eq!(cell.painted(CellPaint::foreground(BLUE)).foreground(), BLUE);
    }
}
