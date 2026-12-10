//! The selection and scroll position of a list that is longer than its window.

use asciibevy::CellRectangle;
use bevy::{ecs::reflect::ReflectComponent, prelude::*};

use crate::save_support::SaveStateAppExt;

/// Which rows of a long list show in a window, and which row is selected.
///
/// It is only numbers: it holds no items and handles no input. Call its methods from your own key
/// and mouse code, and draw the rows it names. It is a component, saved with savestates, and its
/// default is an empty list with an empty window (0 rows and 0 visible rows), so a component of
/// yours can `#[require(ListView)]` it and then call [`set_row_count`](Self::set_row_count) and
/// [`set_visible_rows`](Self::set_visible_rows) each frame, which cost nothing when the numbers
/// did not change.
///
/// Rows count from 0 at the top of the list. The window shows `visible_rows` rows of the list
/// starting at [`first_visible`](Self::first_visible). Moving the selection scrolls the window just
/// far enough to keep the selected row inside it; [`scroll_by`](Self::scroll_by) moves the window
/// alone, as a mouse wheel does, and may leave the selection outside it.
///
/// ```ignore
/// let mut list = ListView::new(files.len(), 20); // row count, visible rows
/// list.select_next(); // scrolls when needed
/// list.scroll_by(-3); // mouse wheel
/// for (row, index) in list.visible() {
///     grid.write_text(IVec2::new(1, row as i32), &files[index], style);
/// }
/// let highlighted = list.selected();
/// ```
#[derive(Component, Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(Component, Default)]
pub struct ListView {
    row_count: usize,
    visible_rows: usize,
    first_visible: usize,
    // Stays 0 for an empty list, which `selected` reports as `None`.
    selected: usize,
}

impl ListView {
    /// A view of a list of `row_count` rows through a window of `visible_rows` rows, with the
    /// first row selected and the window at the top.
    #[must_use]
    pub const fn new(row_count: usize, visible_rows: usize) -> Self {
        Self {
            row_count,
            visible_rows,
            first_visible: 0,
            selected: 0,
        }
    }

    /// How many rows the list has.
    #[must_use]
    pub const fn row_count(&self) -> usize {
        self.row_count
    }

    /// How many rows the window shows at most.
    #[must_use]
    pub const fn visible_rows(&self) -> usize {
        self.visible_rows
    }

    /// The index of the list row at the top of the window. Always 0 for an empty list.
    #[must_use]
    pub const fn first_visible(&self) -> usize {
        self.first_visible
    }

    /// The selected row, or `None` when the list is empty.
    #[must_use]
    pub const fn selected(&self) -> Option<usize> {
        if self.row_count == 0 {
            None
        } else {
            Some(self.selected)
        }
    }

    /// Tells the view the list now has `row_count` rows. The selection moves to the last row when
    /// the list shrank below it, and the window moves to keep the selection inside it, so a list
    /// that grows keeps its place.
    ///
    /// Setting the count it already has changes nothing, so it is safe to call every frame: a
    /// window that the mouse wheel scrolled away from the selection stays where it is.
    pub fn set_row_count(&mut self, row_count: usize) {
        if row_count == self.row_count {
            return;
        }
        self.row_count = row_count;
        self.selected = self.selected.min(row_count.saturating_sub(1));
        self.keep_selected_visible();
    }

    /// Changes how many rows the window shows, for a window that was resized. The window moves
    /// to keep the selection inside it. Setting the number it already has changes nothing.
    pub fn set_visible_rows(&mut self, visible_rows: usize) {
        if visible_rows == self.visible_rows {
            return;
        }
        self.visible_rows = visible_rows;
        self.keep_selected_visible();
    }

    /// Selects row `index`, or the last row when `index` is past the end, and scrolls the window
    /// to show it. An empty list stays unselected.
    pub fn select(&mut self, index: usize) {
        if let Some(last) = self.row_count.checked_sub(1) {
            self.selected = index.min(last);
            self.keep_selected_visible();
        }
    }

    /// Selects the next row. On the last row nothing changes.
    pub fn select_next(&mut self) {
        self.select(self.selected.saturating_add(1));
    }

    /// Selects the row before the selected one. On the first row nothing changes.
    pub fn select_previous(&mut self) {
        self.select(self.selected.saturating_sub(1));
    }

    /// Selects the next row, or the first row after the last one: a menu that wraps around.
    pub fn select_next_wrapping(&mut self) {
        if self.row_count > 0 {
            self.select((self.selected + 1) % self.row_count);
        }
    }

    /// Selects the row before the selected one, or the last row before the first one.
    pub fn select_previous_wrapping(&mut self) {
        if self.row_count > 0 {
            self.select((self.selected + self.row_count - 1) % self.row_count);
        }
    }

    /// Selects the first row and scrolls to the top.
    pub fn select_first(&mut self) {
        self.select(0);
    }

    /// Selects the last row and scrolls to the bottom.
    pub fn select_last(&mut self) {
        self.select(usize::MAX);
    }

    /// Moves the selection down by one window of rows, stopping at the last row.
    pub fn page_down(&mut self) {
        self.select(self.selected.saturating_add(self.page_size()));
    }

    /// Moves the selection up by one window of rows, stopping at the first row.
    pub fn page_up(&mut self) {
        self.select(self.selected.saturating_sub(self.page_size()));
    }

    /// Moves the window by `rows` (positive scrolls down, negative up) without moving the
    /// selection, stopping at the top and the bottom of the list. The selection can end up outside
    /// the window; the next move of the selection scrolls back to it.
    pub fn scroll_by(&mut self, rows: isize) {
        self.first_visible = self
            .first_visible
            .saturating_add_signed(rows)
            .min(self.maximum_first_visible());
    }

    /// Puts list row `row` at the top of the window, or as far down as the list allows. Like
    /// [`scroll_by`](Self::scroll_by) it leaves the selection alone.
    pub fn set_first_visible(&mut self, row: usize) {
        self.first_visible = row.min(self.maximum_first_visible());
    }

    /// The rows the window shows now, top to bottom, as pairs of the screen row (0 at the top of
    /// the window) and the list index. A list shorter than the window gives fewer pairs than
    /// `visible_rows`; a window of 0 rows gives none.
    pub fn visible(&self) -> impl Iterator<Item = (usize, usize)> + use<> {
        let shown = self
            .visible_rows
            .min(self.row_count.saturating_sub(self.first_visible));
        let first = self.first_visible;
        (0..shown).map(move |row| (row, first + row))
    }

    /// The screen row that list row `index` is drawn on, or `None` when it is outside the window
    /// (or past the end of the list).
    #[must_use]
    pub fn row_of(&self, index: usize) -> Option<usize> {
        let row = index.checked_sub(self.first_visible)?;
        (row < self.visible_rows && index < self.row_count).then_some(row)
    }

    /// The list row drawn on screen row `screen_row` of the window (0 at the top), or `None` when
    /// the window has no such row or the list ends before it. The inverse of
    /// [`row_of`](Self::row_of): use it to turn a click into a selection.
    #[must_use]
    pub fn row_at(&self, screen_row: usize) -> Option<usize> {
        let index = self.first_visible.checked_add(screen_row)?;
        (screen_row < self.visible_rows && index < self.row_count).then_some(index)
    }

    /// The list index under a clicked `cell`, when the list is drawn in `area` (in the same cells
    /// as `cell`, one row of the list per row of the rectangle, the top row first). `None` when the
    /// cell lies outside the rectangle, or when the row has no item because the list ends before
    /// it. It joins the rectangle test with [`row_at`](Self::row_at), so a click handler needs one
    /// call.
    ///
    /// For a list inside a frame, pass the frame's inner rectangle.
    ///
    /// ```ignore
    /// fn on_click(on: On<CellClicked>, mut lists: Query<(&TerminalGrid, &mut ListView)>) {
    ///     if let Ok((grid, mut list)) = lists.get_mut(on.layer)
    ///         && let Some(index) = list.row_at_cell(grid.area().inset(1), on.cell)
    ///     {
    ///         list.select(index);
    ///     }
    /// }
    /// ```
    #[must_use]
    pub fn row_at_cell(&self, area: CellRectangle, cell: IVec2) -> Option<usize> {
        area.row_of(cell).and_then(|row| self.row_at(row))
    }

    fn page_size(&self) -> usize {
        self.visible_rows.max(1)
    }

    /// The top row of the window when the list is scrolled all the way down.
    fn maximum_first_visible(&self) -> usize {
        self.row_count.saturating_sub(self.page_size())
    }

    fn keep_selected_visible(&mut self) {
        let window = self.page_size();
        if self.selected < self.first_visible {
            self.first_visible = self.selected;
        } else if self.selected >= self.first_visible + window {
            self.first_visible = self.selected + 1 - window;
        }
        self.first_visible = self.first_visible.min(self.maximum_first_visible());
    }
}

/// Saves [`ListView`] with savestates.
pub(super) fn add_list_view_support(app: &mut App) {
    app.register_saved_component::<ListView>();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_finds_the_item_under_the_cell_inside_the_rectangle() {
        let list = ListView::new(10, 4);
        let area = CellRectangle::new(2, 3, 5, 4);
        assert_eq!(list.row_at_cell(area, IVec2::new(2, 3)), Some(0));
        assert_eq!(list.row_at_cell(area, IVec2::new(6, 6)), Some(3));
        // Outside: left, right, above, and below.
        assert_eq!(list.row_at_cell(area, IVec2::new(1, 4)), None);
        assert_eq!(list.row_at_cell(area, IVec2::new(7, 4)), None);
        assert_eq!(list.row_at_cell(area, IVec2::new(3, 2)), None);
        assert_eq!(list.row_at_cell(area, IVec2::new(3, 7)), None);
    }

    #[test]
    fn a_click_past_the_last_item_or_in_a_scrolled_list_maps_to_the_right_item() {
        let short = ListView::new(2, 4);
        let area = CellRectangle::new(0, 0, 5, 4);
        assert_eq!(short.row_at_cell(area, IVec2::new(1, 1)), Some(1));
        assert_eq!(short.row_at_cell(area, IVec2::new(1, 2)), None);
        let mut scrolled = ListView::new(10, 4);
        scrolled.scroll_by(5);
        assert_eq!(scrolled.row_at_cell(area, IVec2::new(0, 0)), Some(5));
        assert_eq!(scrolled.row_at_cell(area, IVec2::new(0, 3)), Some(8));
    }

    #[test]
    fn the_default_view_is_an_empty_list_with_an_empty_window() {
        let mut list = ListView::default();
        assert_eq!(list, ListView::new(0, 0));
        assert_eq!(list.selected(), None);
        list.set_row_count(5);
        list.set_visible_rows(2);
        assert_eq!(list.selected(), Some(0));
        assert_eq!(list.visible().count(), 2);
    }

    fn visible_pairs(list: &ListView) -> Vec<(usize, usize)> {
        list.visible().collect()
    }

    #[test]
    fn an_empty_list_has_no_selection_and_no_rows() {
        let mut list = ListView::new(0, 5);
        assert_eq!(list.selected(), None);
        assert!(visible_pairs(&list).is_empty());
        list.select_next();
        list.select_previous_wrapping();
        list.select_last();
        list.page_down();
        list.scroll_by(4);
        assert_eq!(list.selected(), None);
        assert_eq!(list.first_visible(), 0);
        assert_eq!(list.row_of(0), None);
    }

    #[test]
    fn a_list_shorter_than_the_window_shows_all_its_rows_and_never_scrolls() {
        let mut list = ListView::new(3, 10);
        assert_eq!(visible_pairs(&list), [(0, 0), (1, 1), (2, 2)]);
        list.select_last();
        list.scroll_by(5);
        assert_eq!(list.first_visible(), 0);
        assert_eq!(list.selected(), Some(2));
        assert_eq!(list.row_of(2), Some(2));
        assert_eq!(list.row_of(3), None);
    }

    #[test]
    fn moving_the_selection_past_the_window_scrolls_one_row_at_a_time() {
        let mut list = ListView::new(10, 3);
        list.select_next();
        list.select_next();
        assert_eq!(list.first_visible(), 0);
        list.select_next();
        assert_eq!(list.selected(), Some(3));
        assert_eq!(list.first_visible(), 1);
        assert_eq!(visible_pairs(&list), [(0, 1), (1, 2), (2, 3)]);
        assert_eq!(list.row_of(3), Some(2));
        list.select_previous();
        list.select_previous();
        list.select_previous();
        assert_eq!(list.selected(), Some(0));
        assert_eq!(list.first_visible(), 0);
    }

    #[test]
    fn the_selection_stops_at_the_ends_unless_it_wraps() {
        let mut list = ListView::new(3, 3);
        list.select_previous();
        assert_eq!(list.selected(), Some(0));
        list.select_last();
        list.select_next();
        assert_eq!(list.selected(), Some(2));
        list.select_next_wrapping();
        assert_eq!(list.selected(), Some(0));
        list.select_previous_wrapping();
        assert_eq!(list.selected(), Some(2));
    }

    #[test]
    fn selecting_past_the_end_selects_the_last_row() {
        let mut list = ListView::new(10, 4);
        list.select(99);
        assert_eq!(list.selected(), Some(9));
        assert_eq!(list.first_visible(), 6);
        list.select_first();
        assert_eq!(list.first_visible(), 0);
    }

    #[test]
    fn pages_move_by_a_window_and_stop_at_the_ends() {
        let mut list = ListView::new(10, 4);
        list.page_down();
        assert_eq!(list.selected(), Some(4));
        list.page_down();
        list.page_down();
        assert_eq!(list.selected(), Some(9));
        assert_eq!(list.first_visible(), 6);
        list.page_up();
        assert_eq!(list.selected(), Some(5));
        list.page_up();
        list.page_up();
        assert_eq!(list.selected(), Some(0));
    }

    #[test]
    fn scrolling_moves_the_window_but_not_the_selection_and_clamps() {
        let mut list = ListView::new(10, 4);
        list.scroll_by(3);
        assert_eq!(list.first_visible(), 3);
        assert_eq!(list.selected(), Some(0));
        assert_eq!(list.row_of(0), None);
        list.scroll_by(100);
        assert_eq!(list.first_visible(), 6);
        list.scroll_by(-100);
        assert_eq!(list.first_visible(), 0);
        list.scroll_by(isize::MIN);
        list.scroll_by(isize::MAX);
        assert_eq!(list.first_visible(), 6);
    }

    #[test]
    fn moving_the_selection_after_a_scroll_brings_the_window_back() {
        let mut list = ListView::new(10, 4);
        list.scroll_by(6);
        list.select_next();
        assert_eq!(list.selected(), Some(1));
        assert_eq!(list.first_visible(), 1);
    }

    #[test]
    fn shrinking_the_list_keeps_the_selection_and_window_valid() {
        let mut list = ListView::new(20, 5);
        list.select(18);
        assert_eq!(list.first_visible(), 14);
        list.set_row_count(8);
        assert_eq!(list.selected(), Some(7));
        assert_eq!(list.first_visible(), 3);
        list.set_row_count(3);
        assert_eq!(list.selected(), Some(2));
        assert_eq!(list.first_visible(), 0);
        list.set_row_count(0);
        assert_eq!(list.selected(), None);
        assert_eq!(list.first_visible(), 0);
        list.set_row_count(6);
        assert_eq!(list.selected(), Some(0));
    }

    #[test]
    fn growing_the_list_keeps_the_place() {
        let mut list = ListView::new(6, 4);
        list.select(5);
        list.set_row_count(30);
        assert_eq!(list.selected(), Some(5));
        assert_eq!(list.first_visible(), 2);
    }

    #[test]
    fn a_window_of_zero_rows_shows_nothing_but_still_selects() {
        let mut list = ListView::new(5, 0);
        assert!(visible_pairs(&list).is_empty());
        list.select_next();
        list.select_next();
        assert_eq!(list.selected(), Some(2));
        assert_eq!(list.first_visible(), 2);
        assert_eq!(list.row_of(2), None);
        list.page_down();
        assert_eq!(list.selected(), Some(3));
    }

    #[test]
    fn setting_an_unchanged_count_or_window_keeps_a_scrolled_view() {
        let mut list = ListView::new(10, 4);
        list.scroll_by(5);
        list.set_row_count(10);
        list.set_visible_rows(4);
        assert_eq!(list.first_visible(), 5);
        list.set_row_count(11);
        assert_eq!(list.first_visible(), 0);
    }

    #[test]
    fn row_at_is_the_inverse_of_row_of() {
        let mut list = ListView::new(6, 4);
        list.scroll_by(3);
        assert_eq!(list.row_at(0), Some(2));
        assert_eq!(list.row_at(3), Some(5));
        assert_eq!(list.row_at(4), None);
        for index in 0..6 {
            if let Some(row) = list.row_of(index) {
                assert_eq!(list.row_at(row), Some(index));
            }
        }
        let short = ListView::new(2, 5);
        assert_eq!(short.row_at(1), Some(1));
        assert_eq!(short.row_at(2), None);
        assert_eq!(ListView::new(0, 3).row_at(0), None);
        assert_eq!(ListView::new(5, 0).row_at(0), None);
        assert_eq!(list.row_at(usize::MAX), None);
    }

    #[test]
    fn set_first_visible_clamps_and_keeps_the_selection() {
        let mut list = ListView::new(10, 4);
        list.set_first_visible(3);
        assert_eq!(list.first_visible(), 3);
        assert_eq!(list.selected(), Some(0));
        list.set_first_visible(99);
        assert_eq!(list.first_visible(), 6);
        list.set_first_visible(0);
        assert_eq!(list.first_visible(), 0);
        let mut short = ListView::new(2, 5);
        short.set_first_visible(1);
        assert_eq!(short.first_visible(), 0);
    }

    #[test]
    fn resizing_the_window_keeps_the_selection_visible() {
        let mut list = ListView::new(10, 8);
        list.select(7);
        list.set_visible_rows(3);
        assert_eq!(list.first_visible(), 5);
        assert_eq!(list.row_of(7), Some(2));
        list.set_visible_rows(20);
        assert_eq!(list.first_visible(), 0);
    }
}
