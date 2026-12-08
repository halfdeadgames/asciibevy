//! The caret and horizontal scroll of a one-line text field.

use bevy::prelude::*;

use super::{cell_style::WideCharacters, draw::HasWideCharacters, text_layout::character_cells};

/// Where the caret is in a one-line text field, and which part of the text the field shows.
///
/// It is only numbers: it holds no text and handles no input. Keep the text in your own component
/// or `String`, keep a `TextCaret` beside it, and pass the text to every method. Because it is
/// plain data, a savestate can hold it.
///
/// The index is a byte offset into the text that always sits on a character boundary, so
/// `text.insert(caret.index(), character)` works. Text that changed since the last call is
/// handled: an index past the end or inside a character is moved back to a boundary.
///
/// The field is `field_width_cells` cells wide. A wide (two-cell) character counts two cells when
/// the caret was built with [`WideCharacters::TwoCells`] (see
/// [`with_wide_characters`](Self::with_wide_characters)), the same setting as the grid that draws
/// the field, and is never cut at the edges of the field. [`view`](Self::view) scrolls the text
/// sideways just far enough to keep the caret inside the field.
///
/// Blinking is not part of the caret. Draw the caret cell and give it
/// [`CellEffect::blink`](super::CellEffect::blink).
///
/// ```ignore
/// let mut caret = TextCaret::new(field_width);
/// caret.move_right(&text);
/// caret.end(&text);
/// let (visible_text, caret_column) = caret.view(&text);
/// ```
#[derive(Reflect, Clone, Debug, PartialEq)]
pub struct TextCaret {
    field_width_cells: u32,
    wide_characters: WideCharacters,
    index: usize,
    // The first shown byte as of the last change; `view` moves it further when the caret needs.
    first_index: usize,
}

impl TextCaret {
    /// A caret at the start of the text, in a field `field_width_cells` cells wide, on a grid
    /// where every character takes one cell.
    #[must_use]
    pub const fn new(field_width_cells: u32) -> Self {
        Self {
            field_width_cells,
            wide_characters: WideCharacters::OneCell,
            index: 0,
            first_index: 0,
        }
    }

    /// A caret at the start of the text for a field drawn on `grid`, counting cells the way that
    /// grid does. `grid` is a [`TerminalGrid`](super::TerminalGrid), a
    /// [`GridCanvas`](super::GridCanvas), or a writer item: anything that is a
    /// [`HasWideCharacters`]. This is the usual way to build a caret, so the setting is never typed
    /// twice.
    ///
    /// ```ignore
    /// let caret = TextCaret::for_grid(&grid, 40);
    /// ```
    #[must_use]
    pub fn for_grid(grid: &impl HasWideCharacters, field_width_cells: u32) -> Self {
        Self::new(field_width_cells).with_wide_characters(grid.wide_characters())
    }

    /// The same caret counting cells the way a grid with `wide_characters` does. Prefer
    /// [`for_grid`](Self::for_grid), which reads the setting from the grid that draws the field.
    #[must_use]
    pub const fn with_wide_characters(self, wide_characters: WideCharacters) -> Self {
        Self {
            wide_characters,
            ..self
        }
    }

    /// The width of the field in cells.
    #[must_use]
    pub const fn field_width_cells(&self) -> u32 {
        self.field_width_cells
    }

    /// The caret position as a byte offset into the text, on a character boundary. The end of the
    /// text is `text.len()`.
    #[must_use]
    pub const fn index(&self) -> usize {
        self.index
    }

    /// Changes the width of the field and keeps the caret inside it.
    pub fn set_field_width_cells(&mut self, field_width_cells: u32, text: &str) {
        self.field_width_cells = field_width_cells;
        self.refresh(text);
    }

    /// Moves the caret one character left. At the start nothing changes.
    pub fn move_left(&mut self, text: &str) {
        let index = self.clamped_index(text);
        self.index = text[..index]
            .char_indices()
            .next_back()
            .map_or(0, |(offset, _)| offset);
        self.refresh(text);
    }

    /// Moves the caret one character right. At the end nothing changes.
    pub fn move_right(&mut self, text: &str) {
        let index = self.clamped_index(text);
        self.index = text[index..]
            .chars()
            .next()
            .map_or(index, |character| index + character.len_utf8());
        self.refresh(text);
    }

    /// Moves the caret to the start of the text.
    pub fn home(&mut self, text: &str) {
        self.index = 0;
        self.refresh(text);
    }

    /// Moves the caret to the end of the text.
    pub fn end(&mut self, text: &str) {
        self.index = text.len();
        self.refresh(text);
    }

    /// Puts the caret at byte `index`: the end of the text when `index` is past it, and the start
    /// of the character when `index` is inside one.
    pub fn set_index(&mut self, text: &str, index: usize) {
        self.index = index;
        self.refresh(text);
    }

    /// Puts the caret on the character that covers cell `column` of the field, counted from the
    /// field's left edge, so a click on a field cell places the caret there. The scroll of the
    /// field is added: column 0 is the first shown character, not the first of the text.
    ///
    /// Both cells of a wide character put the caret at its start (the caret sits on the character
    /// that was clicked, as picking reports the lead cell for either half). A column past the end
    /// of the text puts the caret at the end.
    ///
    /// ```ignore
    /// let column = (click.cell.x - field_position.x).cast_unsigned();
    /// caret.set_column(&text, column);
    /// ```
    pub fn set_column(&mut self, text: &str, column: u32) {
        let start = self.first_visible_index(text);
        let target = column as usize;
        let mut used = 0usize;
        let mut index = text.len();
        for (offset, character) in text[start..].char_indices() {
            let cells = character_cells(character, self.wide_characters);
            if target < used + cells {
                index = start + offset;
                break;
            }
            used += cells;
        }
        self.set_index(text, index);
    }

    /// The byte index of the first character the field shows: 0 when the text is not scrolled.
    /// It is the start of the slice [`view`](Self::view) returns.
    #[must_use]
    pub fn first_visible_index(&self, text: &str) -> usize {
        self.start_for(text, self.clamped_index(text))
    }

    /// The part of `text` the field shows, and the cell column of the caret inside the field (0 is
    /// the first cell). The caret column is always inside the field when the field is at least
    /// as wide as the character under the caret; at the end of the text the caret takes one cell.
    ///
    /// Only whole characters are shown: a wide character that does not fit at the right edge is
    /// left out, and so is every character after it.
    #[must_use]
    pub fn view<'text>(&self, text: &'text str) -> (&'text str, u32) {
        let index = self.clamped_index(text);
        let start = self.start_for(text, index);
        let column = self.cells(&text[start..index]);
        let width = self.field_width_cells as usize;
        let mut used = 0usize;
        let mut end = start;
        for character in text[start..].chars() {
            used += character_cells(character, self.wide_characters);
            if used > width {
                break;
            }
            end += character.len_utf8();
        }
        (&text[start..end], u32::try_from(column).unwrap_or(u32::MAX))
    }

    fn cells(&self, part: &str) -> usize {
        part.chars()
            .map(|character| character_cells(character, self.wide_characters))
            .sum()
    }

    fn refresh(&mut self, text: &str) {
        self.index = self.clamped_index(text);
        self.first_index = self.start_for(text, self.index);
    }

    fn clamped_index(&self, text: &str) -> usize {
        let mut index = self.index.min(text.len());
        while !text.is_char_boundary(index) {
            index -= 1;
        }
        index
    }

    /// The first shown byte: the remembered one, moved right until the caret fits in the field.
    /// At the end of the text the field is right-aligned from scratch, so a text that got
    /// shorter never leaves the field scrolled past its own end.
    fn start_for(&self, text: &str, index: usize) -> usize {
        let mut start = if index == text.len() {
            0
        } else {
            self.first_index.min(index)
        };
        while !text.is_char_boundary(start) {
            start -= 1;
        }
        // A caret on a character wider than the whole field still takes only the field.
        let caret_cells = text[index..]
            .chars()
            .next()
            .map_or(1, |character| {
                character_cells(character, self.wide_characters)
            })
            .min(self.field_width_cells as usize);
        let width = self.field_width_cells as usize;
        while start < index && self.cells(&text[start..index]) + caret_cells > width {
            start += text[start..].chars().next().map_or(1, char::len_utf8);
        }
        start
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wide(width: u32) -> TextCaret {
        TextCaret::new(width).with_wide_characters(WideCharacters::TwoCells)
    }

    #[test]
    fn for_grid_copies_the_wide_character_setting() {
        use crate::terminal::grid::{Cell, GridCanvas};

        let plain = GridCanvas::new(4, 1, Cell::default());
        let two_cells =
            GridCanvas::new(4, 1, Cell::default()).with_wide_characters(WideCharacters::TwoCells);
        assert_eq!(TextCaret::for_grid(&plain, 6), TextCaret::new(6));
        assert_eq!(TextCaret::for_grid(&two_cells, 6), wide(6));
    }

    #[test]
    fn the_first_visible_index_matches_the_view() {
        let text = "abcdefgh";
        let mut caret = TextCaret::new(5);
        assert_eq!(caret.first_visible_index(text), 0);
        caret.end(text);
        let (shown, _) = caret.view(text);
        assert_eq!(caret.first_visible_index(text), 4);
        assert_eq!(&text[4..], shown);
        let cjk = "中文字";
        let mut wide_caret = wide(5);
        wide_caret.end(cjk);
        assert_eq!(wide_caret.first_visible_index(cjk), 3);
    }

    #[test]
    fn a_column_puts_the_caret_on_the_character_that_covers_it() {
        let mut caret = TextCaret::new(10);
        caret.set_column("abc", 1);
        assert_eq!(caret.index(), 1);
        caret.set_column("abc", 2);
        assert_eq!(caret.index(), 2);
        caret.set_column("abc", 7);
        assert_eq!(caret.index(), 3);
        caret.set_column("", 4);
        assert_eq!(caret.index(), 0);
    }

    #[test]
    fn both_cells_of_a_wide_character_put_the_caret_at_its_start() {
        let text = "a中b";
        let mut caret = wide(10);
        caret.set_column(text, 1);
        assert_eq!(caret.index(), 1);
        caret.set_column(text, 2);
        assert_eq!(caret.index(), 1);
        caret.set_column(text, 3);
        assert_eq!(caret.index(), 4);
        caret.set_column(text, 4);
        assert_eq!(caret.index(), text.len());
    }

    #[test]
    fn a_column_counts_from_the_first_shown_character() {
        let text = "abcdefgh";
        let mut caret = TextCaret::new(5);
        caret.end(text);
        // The field shows "efgh"; its column 1 is the "f".
        caret.set_column(text, 1);
        assert_eq!(caret.index(), 5);
        assert_eq!(caret.view(text), ("efgh", 1));
        let cjk = "中文字";
        let mut wide_caret = wide(5);
        wide_caret.end(cjk);
        // The field shows "文字"; column 2 is the "字".
        wide_caret.set_column(cjk, 2);
        assert_eq!(wide_caret.index(), 6);
        wide_caret.set_column(cjk, 3);
        assert_eq!(wide_caret.index(), 6);
    }

    #[test]
    fn a_short_text_shows_whole_and_the_caret_column_follows_the_index() {
        let mut caret = TextCaret::new(10);
        assert_eq!(caret.view("abc"), ("abc", 0));
        caret.move_right("abc");
        caret.move_right("abc");
        assert_eq!(caret.index(), 2);
        assert_eq!(caret.view("abc"), ("abc", 2));
        caret.end("abc");
        assert_eq!(caret.view("abc"), ("abc", 3));
        caret.move_right("abc");
        assert_eq!(caret.index(), 3);
    }

    #[test]
    fn a_long_text_scrolls_to_keep_the_caret_in_the_field() {
        let text = "abcdefgh";
        let mut caret = TextCaret::new(5);
        assert_eq!(caret.view(text), ("abcde", 0));
        caret.end(text);
        assert_eq!(caret.view(text), ("efgh", 4));
        caret.home(text);
        assert_eq!(caret.view(text), ("abcde", 0));
        for _ in 0..5 {
            caret.move_right(text);
        }
        assert_eq!(caret.view(text), ("bcdef", 4));
        caret.move_left(text);
        assert_eq!(caret.view(text), ("bcdef", 3));
    }

    #[test]
    fn moving_left_past_the_first_shown_character_scrolls_back() {
        let text = "abcdefgh";
        let mut caret = TextCaret::new(5);
        caret.end(text);
        for _ in 0..4 {
            caret.move_left(text);
        }
        assert_eq!(caret.view(text), ("efgh", 0));
        caret.move_left(text);
        assert_eq!(caret.view(text), ("defgh", 0));
    }

    #[test]
    fn an_empty_text_has_the_caret_at_column_zero() {
        let mut caret = TextCaret::new(4);
        caret.move_left("");
        caret.move_right("");
        caret.end("");
        assert_eq!(caret.index(), 0);
        assert_eq!(caret.view(""), ("", 0));
    }

    #[test]
    fn wide_characters_take_two_cells_and_move_by_character() {
        let text = "a中b";
        let mut caret = wide(10);
        caret.move_right(text);
        assert_eq!(caret.index(), 1);
        assert_eq!(caret.view(text), (text, 1));
        caret.move_right(text);
        assert_eq!(caret.index(), 4);
        assert_eq!(caret.view(text), (text, 3));
        caret.move_left(text);
        caret.move_left(text);
        assert_eq!(caret.index(), 0);
    }

    #[test]
    fn a_one_cell_caret_counts_wide_characters_as_one_cell() {
        let mut caret = TextCaret::new(10);
        caret.end("中文");
        assert_eq!(caret.view("中文"), ("中文", 2));
    }

    #[test]
    fn a_wide_character_is_never_cut_at_the_edge_of_the_field() {
        let text = "中文字";
        let mut caret = wide(5);
        assert_eq!(caret.view(text), ("中文", 0));
        caret.end(text);
        assert_eq!(caret.view(text), ("文字", 4));
        let odd = "a中中";
        assert_eq!(wide(4).view(odd), ("a中", 0));
    }

    #[test]
    fn a_field_narrower_than_a_wide_character_shows_nothing_but_keeps_the_caret() {
        let text = "中";
        let mut caret = wide(1);
        assert_eq!(caret.view(text), ("", 0));
        caret.end(text);
        assert_eq!(caret.index(), 3);
        assert_eq!(caret.view(text), ("", 0));
        let empty_field = TextCaret::new(0);
        assert_eq!(empty_field.view("abc"), ("", 0));
    }

    #[test]
    fn an_index_inside_a_character_or_past_the_end_is_corrected() {
        let text = "a中b";
        let mut caret = wide(10);
        caret.set_index(text, 2);
        assert_eq!(caret.index(), 1);
        caret.set_index(text, 99);
        assert_eq!(caret.index(), text.len());
        caret.set_index("a", 99);
        assert_eq!(caret.index(), 1);
    }

    #[test]
    fn a_shorter_text_pulls_the_caret_and_the_view_back() {
        let mut caret = TextCaret::new(3);
        caret.end("abcdefgh");
        assert_eq!(caret.view("ab"), ("ab", 2));
        caret.move_left("ab");
        assert_eq!(caret.index(), 1);
    }

    #[test]
    fn a_narrower_field_scrolls_to_keep_the_caret() {
        let text = "abcdef";
        let mut caret = TextCaret::new(6);
        caret.end(text);
        assert_eq!(caret.view(text), ("bcdef", 5));
        caret.set_field_width_cells(3, text);
        assert_eq!(caret.view(text), ("ef", 2));
    }
}
