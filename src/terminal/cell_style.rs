//! The small data slots of a [`Cell`](super::Cell) beyond glyph and colors: text decoration
//! flags, how much of a wide character the cell holds, and the name of a per-cell effect.

use std::{
    num::NonZeroU16,
    ops::{BitOr, BitOrAssign},
};

use bevy::prelude::*;
use unicode_width::UnicodeWidthChar;

/// Text decoration flags drawn over a cell's glyph in its foreground color.
///
/// Combine flags with `|`, test them with [`contains`](Self::contains):
///
/// ```ignore
/// let style = CellStyle::UNDERLINE | CellStyle::STRIKETHROUGH;
/// let cell = Cell::new('A', Color::WHITE, Color::BLACK).with_style(style);
/// ```
///
/// Bits 2 to 7 are reserved for later decorations, so code must not rely on them being zero.
/// Compare with [`contains`](Self::contains), not `==`, which would also compare the spare bits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Reflect)]
pub struct CellStyle(u8);

impl CellStyle {
    /// No decoration. This is the default.
    pub const NONE: Self = Self(0);
    /// A line under the glyph (bit 0).
    pub const UNDERLINE: Self = Self(1);
    /// A line through the middle of the glyph (bit 1).
    pub const STRIKETHROUGH: Self = Self(2);

    /// Whether every flag of `other` is also set here. `NONE` is contained in every style.
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// The flags of both styles together.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// This style with the flags of `other` removed.
    #[must_use]
    pub const fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    /// Whether no flag is set.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// The flags as bits, for packing into GPU data. Bits 2 to 7 are reserved.
    #[must_use]
    pub const fn bits(self) -> u8 {
        self.0
    }
}

impl BitOr for CellStyle {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        self.union(other)
    }
}

impl BitOrAssign for CellStyle {
    fn bitor_assign(&mut self, other: Self) {
        *self = self.union(other);
    }
}

/// How much of a wide (two-cell) character a cell holds. Only the grid sets this: writing a wide
/// glyph makes the grid store a lead cell and a continuation cell next to each other.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Reflect)]
#[non_exhaustive]
pub enum CellWidth {
    /// An ordinary one-cell character.
    #[default]
    Single,
    /// The left cell of a wide character. It holds the glyph.
    WideLead,
    /// The right cell of a wide character. It is a space that carries the lead's colors, so
    /// the wide glyph's second half shows on the lead's background.
    WideContinuation,
}

/// Whether characters that Unicode lists as two columns wide take two cells on this grid.
///
/// Whether a wide character fits one cell depends on the font: a square font draws a Chinese
/// character in one cell, while an 8 by 16 font needs two. So each grid chooses, and the default is
/// one cell, which leaves every glyph in its own cell. Set it with
/// [`GridCanvas::with_wide_characters`](super::GridCanvas::with_wide_characters).
///
/// The grid's setting decides how text is drawn, whatever a [`WrapRules`](super::WrapRules) says.
/// Code that maps carets or clicks should build its layout with
/// [`WrapLayout::lay_out_for`](super::WrapLayout::lay_out_for), so the layout matches the grid.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Reflect)]
#[non_exhaustive]
pub enum WideCharacters {
    /// Every character takes one cell, wide or not. This is the default.
    #[default]
    OneCell,
    /// A character that Unicode lists as two columns wide takes two cells: the grid stores a lead
    /// and a continuation, and keeps the pair whole.
    TwoCells,
}

impl WideCharacters {
    /// How many cells `character` takes on a grid with this setting: 2 for a character that
    /// Unicode lists as two columns wide on a [`TwoCells`](Self::TwoCells) grid, otherwise 1.
    /// Zero-width and unknown characters count as one, the same rule the grid uses when it stores
    /// a wide pair.
    ///
    /// ```
    /// # use asciibevy::WideCharacters;
    /// assert_eq!(WideCharacters::TwoCells.character_cells('中'), 2);
    /// assert_eq!(WideCharacters::OneCell.character_cells('中'), 1);
    /// ```
    #[must_use]
    pub fn character_cells(self, character: char) -> usize {
        match self {
            Self::TwoCells if character.width() == Some(2) => 2,
            _ => 1,
        }
    }

    /// How many cells `text` takes on a grid with this setting. Use it to size a window or panel
    /// to its title, for example `grid.wide_characters().text_cells(" Inventory ")`.
    ///
    /// ```
    /// # use asciibevy::WideCharacters;
    /// assert_eq!(WideCharacters::TwoCells.text_cells("a中b"), 4);
    /// assert_eq!(WideCharacters::OneCell.text_cells("a中b"), 3);
    /// ```
    #[must_use]
    pub fn text_cells(self, text: &str) -> usize {
        match self {
            Self::TwoCells => text
                .chars()
                .map(|character| self.character_cells(character))
                .sum(),
            _ => text.chars().count(),
        }
    }
}

/// Names one registered per-cell effect. Ids come from
/// [`CellEffects::add`](super::CellEffects::add), and a cell carries one with
/// [`Cell::with_effect`](super::Cell::with_effect).
///
/// The id is never zero inside, so `Option<CellEffectId>` is as small as the id itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Reflect)]
pub struct CellEffectId(NonZeroU16);

impl CellEffectId {
    /// The id of the last slot, which the effect store never fills: an effect that is looked up
    /// by it is not found, so it draws nothing.
    pub(crate) const INERT: Self = Self(NonZeroU16::MAX);

    /// The id for the effect at `index` (counting from 0), or `None` for `u16::MAX`, which has no
    /// room left after the shift by one.
    pub(crate) const fn from_index(index: u16) -> Option<Self> {
        match NonZeroU16::new(index.wrapping_add(1)) {
            Some(shifted) => Some(Self(shifted)),
            None => None,
        }
    }

    /// The index this id was made from.
    pub(crate) const fn index(self) -> usize {
        self.0.get() as usize - 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contains_checks_every_flag_of_the_other_style() {
        let both = CellStyle::UNDERLINE | CellStyle::STRIKETHROUGH;
        assert!(both.contains(CellStyle::UNDERLINE));
        assert!(both.contains(both));
        assert!(!CellStyle::UNDERLINE.contains(both));
        assert!(CellStyle::NONE.contains(CellStyle::NONE));
        assert!(both.contains(CellStyle::NONE));
    }

    #[test]
    fn union_and_bit_or_add_flags() {
        let both = CellStyle::UNDERLINE.union(CellStyle::STRIKETHROUGH);
        assert_eq!(both, CellStyle::UNDERLINE | CellStyle::STRIKETHROUGH);
        assert_eq!(both.bits(), 0b11);
        let mut growing = CellStyle::NONE;
        growing |= CellStyle::STRIKETHROUGH;
        assert_eq!(growing, CellStyle::STRIKETHROUGH);
    }

    #[test]
    fn without_removes_only_the_named_flags() {
        let both = CellStyle::UNDERLINE | CellStyle::STRIKETHROUGH;
        assert_eq!(both.without(CellStyle::UNDERLINE), CellStyle::STRIKETHROUGH);
        assert!(both.without(both).is_empty());
        assert!(!both.is_empty());
        assert!(CellStyle::default().is_empty());
    }

    #[test]
    fn effect_ids_round_trip_their_index_and_stay_small() {
        let id = CellEffectId::from_index(0).expect("index 0 fits");
        assert_eq!(id.index(), 0);
        let last = CellEffectId::from_index(u16::MAX - 1).expect("the last index fits");
        assert_eq!(last.index(), usize::from(u16::MAX - 1));
        assert!(CellEffectId::from_index(u16::MAX).is_none());
        assert_eq!(size_of::<Option<CellEffectId>>(), 2);
    }

    #[test]
    fn wide_characters_take_two_cells_only_on_a_two_cell_grid() {
        assert_eq!(WideCharacters::TwoCells.character_cells('中'), 2);
        assert_eq!(WideCharacters::TwoCells.character_cells('a'), 1);
        assert_eq!(WideCharacters::OneCell.character_cells('中'), 1);
        assert_eq!(WideCharacters::TwoCells.text_cells("a中b"), 4);
        assert_eq!(WideCharacters::OneCell.text_cells("a中b"), 3);
        assert_eq!(WideCharacters::TwoCells.text_cells(""), 0);
    }

    #[test]
    fn the_inert_id_is_the_last_index_that_fits() {
        assert_eq!(CellEffectId::INERT.index(), usize::from(u16::MAX - 1));
        assert_eq!(
            CellEffectId::from_index(u16::MAX - 1),
            Some(CellEffectId::INERT)
        );
    }
}
