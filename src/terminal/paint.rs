//! [`CellPaint`]: which parts of a cell a drawing call changes.
//!
//! Boxes, lines, shapes, fills, and stamps take a [`CellPaint`] instead of two colors, so a
//! frame drawn over a tinted map can change only the foreground and keep the map's background.

use bevy::prelude::*;

use super::grid::{Cell, GlyphTint};

/// Says which parts of a cell a drawing call changes.
///
/// A color that is not set keeps the color already in the cell. A default paint changes no colors,
/// but calls that take a glyph (`fill_rectangle`, `draw_line`, `draw_shape`, `stamp_onto`) still
/// write that glyph and reset its tint.
///
/// ```rust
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
}

impl CellPaint {
    /// A paint that sets both the foreground (glyph) color and the background color.
    #[must_use]
    pub const fn new(foreground: Color, background: Color) -> Self {
        Self {
            foreground: Some(foreground),
            background: Some(background),
            inverted: false,
        }
    }

    /// A paint that sets only the foreground (glyph) color and keeps the cell's background.
    #[must_use]
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub const fn foreground(color: Color) -> Self {
        Self {
            foreground: Some(color),
            background: None,
            inverted: false,
        }
    }

    /// A paint that sets only the background color and keeps the cell's foreground.
    #[must_use]
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub const fn background(color: Color) -> Self {
        Self {
            foreground: None,
            background: Some(color),
            inverted: false,
        }
    }

    /// The same paint, but the foreground and background swap places as the last step of
    /// [`apply`](Self::apply).
    ///
    /// An inverted paint that leaves a color unset swaps against the cell's existing color, so
    /// redrawing it every frame toggles the look. Set both colors for a stable inverted look.
    #[must_use]
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub const fn inverted(self) -> Self {
        Self {
            inverted: true,
            ..self
        }
    }

    /// The same paint with its foreground (glyph) color set to `color`. The rest stays.
    #[must_use]
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub const fn with_foreground(self, color: Color) -> Self {
        Self {
            foreground: Some(color),
            ..self
        }
    }

    /// The same paint with its background color set to `color`. The rest stays.
    #[must_use]
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub const fn with_background(self, color: Color) -> Self {
        Self {
            background: Some(color),
            ..self
        }
    }

    /// The foreground color this paint sets, or `None` when it keeps the cell's.
    #[must_use]
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub const fn foreground_color(&self) -> Option<Color> {
        self.foreground
    }

    /// The background color this paint sets, or `None` when it keeps the cell's.
    #[must_use]
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub const fn background_color(&self) -> Option<Color> {
        self.background
    }

    /// Whether the paint swaps foreground and background as its last step.
    #[must_use]
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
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
            painted.glyph = glyph;
            painted.tint = GlyphTint::Foreground;
        }
        if let Some(foreground) = self.foreground {
            painted.foreground = foreground;
        }
        if let Some(background) = self.background {
            painted.background = background;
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
        assert_eq!(painted.foreground, BLUE);
        assert_eq!(painted.background, GREEN);
    }

    #[test]
    fn a_background_paint_keeps_the_foreground() {
        let painted = CellPaint::background(BLUE).apply(base(), None);
        assert_eq!(painted.foreground, RED);
        assert_eq!(painted.background, BLUE);
    }

    #[test]
    fn a_full_paint_replaces_both_colors() {
        let painted = CellPaint::new(BLUE, RED).apply(base(), None);
        assert_eq!((painted.foreground, painted.background), (BLUE, RED));
    }

    #[test]
    fn a_glyph_resets_the_tint() {
        let painted = CellPaint::default().apply(base(), Some('b'));
        assert_eq!(painted.glyph, 'b');
        assert_eq!(painted.tint, GlyphTint::Foreground);
    }

    #[test]
    fn no_glyph_keeps_the_glyph_and_the_tint() {
        let painted = CellPaint::foreground(BLUE).apply(base(), None);
        assert_eq!(painted.glyph, 'a');
        assert_eq!(painted.tint, GlyphTint::OwnColors);
    }

    #[test]
    fn inverting_swaps_after_the_colors_are_applied() {
        let painted = CellPaint::new(BLUE, RED).inverted().apply(base(), None);
        assert_eq!((painted.foreground, painted.background), (RED, BLUE));
    }

    #[test]
    fn a_foreground_only_inverted_paint_swaps_with_the_old_background() {
        let paint = CellPaint::foreground(BLUE).inverted();
        let painted = paint.apply(base(), None);
        assert_eq!((painted.foreground, painted.background), (GREEN, BLUE));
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
        assert_eq!(cell.with_glyph('z').glyph, 'z');
        assert_eq!(cell.with_foreground(BLUE).foreground, BLUE);
        assert_eq!(cell.with_background(BLUE).background, BLUE);
        let swapped = cell.inverted();
        assert_eq!((swapped.foreground, swapped.background), (GREEN, RED));
        assert_eq!(cell.painted(CellPaint::foreground(BLUE)).foreground, BLUE);
    }
}
