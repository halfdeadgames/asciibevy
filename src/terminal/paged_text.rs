//! Paging for [`WrappedText`]: the text is shown one layer-height of lines at a time.

use std::ops::Range;

use bevy::{ecs::reflect::ReflectComponent, prelude::*};

use super::{WrappedText, WrappedTextSystems, wrapped_text::RelayoutPass};
use crate::save_support::SaveStateAppExt;

/// Ordering label for the system that applies [`PagedText`]. It runs in `Update`, after
/// [`WrappedTextSystems::Layout`] and before [`WrappedTextSystems::Draw`]. Order a system that turns
/// pages `.before(PagedTextSystems)` to show the new page this frame.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct PagedTextSystems;

/// Shows a [`WrappedText`] one page at a time. A page is as many wrapped lines as the layer has
/// rows (two fewer on a layer whose [`Panel`](super::Panel) has a frame, since the text stays
/// inside it), so a layer of 10 rows shows lines 0 to 9, then lines 10 to 19, and so on. The
/// component only holds the page number: the text stays in the `WrappedText` beside it, which this
/// component requires.
///
/// Spawn `(WrappedText::new(story), PagedText::default())` on a grid layer, and call
/// [`next_page`](Self::next_page) and [`previous_page`](Self::previous_page) from your key
/// systems. A full example with a typewriter is on [`TypewriterRun`](super::TypewriterRun).
///
/// Pages are counted from 0: [`page`](Self::page) is 0-based, so show `page() + 1` to a reader.
///
/// The page size, the page count, and the first line of the page come from the layout pass, so
/// [`page_count`](Self::page_count) is 0 right after spawning, until
/// [`WrappedTextSystems::Layout`] has run once. A page you ask for before that is held until
/// then, and a page past the last one becomes the last one.
///
/// When the layer's height or width changes, the page that contains the old page's first line
/// becomes the current page, so the first line you were reading stays on screen. The component
/// sets the first line of the `WrappedText` when the page, the page size, the line count, or the
/// text changes, and not every frame, so a [`scroll_by`](WrappedText::scroll_by) nudge stays until
/// the next page turn, re-wrap, or new text.
///
/// Add a [`TypewriterRun`](super::TypewriterRun) to type each page out when it is turned to.
/// Scrolling with `scroll_by` while a page is still typing is not supported, because the reveal
/// counts from the page start.
///
/// Savestates keep the current page. The page size and count come from the layout pass again
/// after a load, and the page is shown at the same place as before.
#[derive(Component, Reflect, Clone, Debug, Default)]
#[reflect(Component)]
#[require(WrappedText)]
pub struct PagedText {
    page: usize,
    #[reflect(ignore)]
    lines_per_page: usize,
    #[reflect(ignore)]
    page_count: usize,
    /// The (page, page size, line count, text revision) last written to the text's first line,
    /// `None` to write again.
    #[reflect(ignore)]
    applied: Option<(usize, usize, usize, u64)>,
}

impl PagedText {
    /// Paging that starts on the first page.
    pub const fn new() -> Self {
        Self {
            page: 0,
            lines_per_page: 0,
            page_count: 0,
            applied: None,
        }
    }

    /// Paging that starts on `page` (counting from 0, held to the last page once the text is laid
    /// out).
    #[must_use]
    pub const fn with_page(mut self, page: usize) -> Self {
        self.page = page;
        self
    }

    /// The current page. It is 0-based: the first page is 0, so use `page() + 1` for display.
    pub const fn page(&self) -> usize {
        self.page
    }

    /// How many pages the text has: at least 1 once laid out, and 0 until the first layout pass.
    /// It follows the layer's height and the wrapped line count.
    pub const fn page_count(&self) -> usize {
        self.page_count
    }

    /// How many wrapped lines one page holds: the layer's height in rows. 0 before the first
    /// layout pass.
    pub const fn lines_per_page(&self) -> usize {
        self.lines_per_page
    }

    /// Whether the current page is the last one. False before the first layout pass.
    pub const fn is_last_page(&self) -> bool {
        self.page_count != 0 && self.page + 1 >= self.page_count
    }

    /// Turns to `page` (counting from 0), held to the last page. Before the first layout pass the
    /// request is kept and held to the last page then. Asking for the current page puts a page
    /// that was nudged by scrolling back on its first line.
    pub fn set_page(&mut self, page: usize) {
        self.page = match self.page_count {
            0 => page,
            count => page.min(count - 1),
        };
        self.applied = None;
    }

    /// Turns to the first page.
    pub fn to_first_page(&mut self) {
        self.set_page(0);
    }

    /// Turns to the last page. Before the first layout pass the request is kept, and the page
    /// becomes the last one once the text is laid out.
    pub fn to_last_page(&mut self) {
        self.set_page(usize::MAX);
    }

    /// Turns to the next page, staying on the last page when there is none.
    pub fn next_page(&mut self) {
        self.set_page(self.page.saturating_add(1));
    }

    /// Turns to the previous page, staying on the first page when there is none.
    pub fn previous_page(&mut self) {
        self.set_page(self.page.saturating_sub(1));
    }

    /// The wrapped lines of the current page, `None` before the first layout pass.
    pub(super) fn line_range(&self) -> Option<Range<usize>> {
        (self.lines_per_page != 0).then(|| {
            let first = self.page.saturating_mul(self.lines_per_page);
            first..first.saturating_add(self.lines_per_page)
        })
    }
}

/// Keeps every [`PagedText`] in step with its layout and sets the text's first line.
fn apply_paging(mut pages: Query<(&mut PagedText, &mut WrappedText)>) {
    for (mut paged, mut wrapped) in &mut pages {
        // The page size is the layer height, which is 0 until the layout pass has seen the layer,
        // and stays 0 for a layer with no rows. There is nothing to page in either case.
        let lines_per_page = wrapped.visible_line_count();
        if lines_per_page == 0 {
            continue;
        }
        let line_count = wrapped.layout().line_count();
        // The page state is internal bookkeeping, so it must not count as a change either.
        let paged = paged.bypass_change_detection();
        if paged.lines_per_page != 0 && paged.lines_per_page != lines_per_page {
            // The page that holds the first line of the old page.
            paged.page = paged.page.saturating_mul(paged.lines_per_page) / lines_per_page;
        }
        paged.lines_per_page = lines_per_page;
        paged.page_count = line_count.div_ceil(lines_per_page).max(1);
        paged.page = paged.page.min(paged.page_count - 1);
        let state = (
            paged.page,
            lines_per_page,
            line_count,
            wrapped.text_revision(),
        );
        if paged.applied != Some(state) {
            paged.applied = Some(state);
            wrapped
                .bypass_change_detection()
                .set_first_line(paged.page * lines_per_page);
        }
    }
}

/// Registers the paging system of [`PagedText`], and saves it.
pub(super) fn add_paged_text_systems(app: &mut App) {
    app.register_saved_component::<PagedText>()
        .add_systems(
            Update,
            apply_paging
                .in_set(PagedTextSystems)
                .after(WrappedTextSystems::Layout)
                .before(WrappedTextSystems::Draw),
        )
        // Pages again a text that was wrapped again after a panel was sized in `PostUpdate`.
        .add_systems(PostUpdate, apply_paging.in_set(RelayoutPass::Paging));
}

#[cfg(test)]
mod tests {
    use bevy::ecs::system::RunSystemOnce;

    use super::*;
    use crate::terminal::wrapped_text::{add_wrapped_text_systems, reflect_round_trip};
    use crate::terminal::{Cell, GridCanvas, TerminalGrid};

    fn app_with_page(columns: u32, rows: u32, text: &str) -> (App, Entity) {
        let mut app = App::new();
        add_wrapped_text_systems(&mut app);
        add_paged_text_systems(&mut app);
        let canvas = GridCanvas::new(columns, rows, Cell::default());
        let layer = app
            .world_mut()
            .spawn((
                TerminalGrid::from(canvas),
                WrappedText::new(text),
                PagedText::default(),
            ))
            .id();
        (app, layer)
    }

    fn paged(app: &App, layer: Entity) -> &PagedText {
        app.world()
            .get::<PagedText>(layer)
            .expect("the layer has paging")
    }

    fn first_line(app: &App, layer: Entity) -> usize {
        app.world()
            .get::<WrappedText>(layer)
            .expect("the layer has wrapped text")
            .first_line()
    }

    fn turn(app: &mut App, layer: Entity, action: impl FnOnce(&mut PagedText)) {
        let mut paged = app
            .world_mut()
            .get_mut::<PagedText>(layer)
            .expect("the layer has paging");
        action(&mut paged);
    }

    // Five lines of three characters on a layer of two rows: pages of lines 0-1, 2-3, and 4.
    const FIVE_LINES: &str = "aaa bbb ccc ddd eee";

    #[test]
    fn the_page_count_is_known_after_the_first_layout() {
        let (mut app, layer) = app_with_page(3, 2, FIVE_LINES);
        assert_eq!(paged(&app, layer).page_count(), 0);
        app.update();
        assert_eq!(paged(&app, layer).page_count(), 3);
        assert_eq!(paged(&app, layer).lines_per_page(), 2);
        assert!(!paged(&app, layer).is_last_page());
    }

    #[test]
    fn the_current_page_comes_back_after_a_save_and_load() {
        let (mut app, layer) = app_with_page(3, 2, FIVE_LINES);
        app.update();
        turn(&mut app, layer, |paged| paged.set_page(2));
        app.update();
        let saved_paging = reflect_round_trip(&app, paged(&app, layer));
        let saved_text = reflect_round_trip(
            &app,
            app.world()
                .get::<WrappedText>(layer)
                .expect("the layer has wrapped text"),
        );
        assert_eq!(saved_paging.page(), 2);
        assert_eq!(saved_paging.page_count(), 0);

        let (mut loaded_app, loaded_layer) = app_with_page(3, 2, "unrelated text");
        loaded_app
            .world_mut()
            .entity_mut(loaded_layer)
            .insert((saved_text, saved_paging));
        loaded_app.update();
        assert_eq!(paged(&loaded_app, loaded_layer).page(), 2);
        assert_eq!(first_line(&loaded_app, loaded_layer), 4);
    }

    #[test]
    fn turning_pages_moves_the_first_line_by_a_page() {
        let (mut app, layer) = app_with_page(3, 2, FIVE_LINES);
        app.update();
        turn(&mut app, layer, PagedText::next_page);
        app.update();
        assert_eq!(first_line(&app, layer), 2);
        turn(&mut app, layer, PagedText::next_page);
        app.update();
        assert_eq!(first_line(&app, layer), 4);
        assert!(paged(&app, layer).is_last_page());
        turn(&mut app, layer, PagedText::next_page);
        app.update();
        assert_eq!(paged(&app, layer).page(), 2);
        turn(&mut app, layer, PagedText::previous_page);
        app.update();
        assert_eq!(first_line(&app, layer), 2);
    }

    #[test]
    fn a_page_past_the_end_is_held_to_the_last_page() {
        let (mut app, layer) = app_with_page(3, 2, FIVE_LINES);
        turn(&mut app, layer, |paged| paged.set_page(40));
        app.update();
        assert_eq!(paged(&app, layer).page(), 2);
        assert_eq!(first_line(&app, layer), 4);
        turn(&mut app, layer, |paged| paged.set_page(40));
        assert_eq!(paged(&app, layer).page(), 2);
    }

    #[test]
    fn the_previous_page_of_the_first_page_stays() {
        let (mut app, layer) = app_with_page(3, 2, FIVE_LINES);
        app.update();
        turn(&mut app, layer, PagedText::previous_page);
        assert_eq!(paged(&app, layer).page(), 0);
    }

    #[test]
    fn a_taller_layer_keeps_the_first_line_of_the_page_in_view() {
        let (mut app, layer) = app_with_page(3, 2, FIVE_LINES);
        app.update();
        turn(&mut app, layer, PagedText::next_page);
        turn(&mut app, layer, PagedText::next_page);
        app.update();
        // The page starts at line 4. With 4 rows per page, line 4 is on page 1 (lines 4 to 7).
        let resized = |mut writers: Query<crate::terminal::GridWriter>| {
            for mut writer in &mut writers {
                writer.resize(3, 4, Cell::default());
            }
        };
        app.world_mut()
            .run_system_once(resized)
            .expect("the resize system runs");
        app.update();
        assert_eq!(paged(&app, layer).lines_per_page(), 4);
        assert_eq!(paged(&app, layer).page(), 1);
        assert_eq!(first_line(&app, layer), 4);
        assert_eq!(paged(&app, layer).page_count(), 2);
    }

    #[test]
    fn a_scroll_nudge_stays_until_the_next_turn() {
        let (mut app, layer) = app_with_page(3, 2, FIVE_LINES);
        app.update();
        app.world_mut()
            .get_mut::<WrappedText>(layer)
            .expect("the layer has wrapped text")
            .scroll_by(1);
        app.update();
        assert_eq!(first_line(&app, layer), 1);
        turn(&mut app, layer, |paged| paged.set_page(0));
        app.update();
        assert_eq!(first_line(&app, layer), 0);
    }

    #[test]
    fn the_first_and_last_page_are_one_call_away() {
        let (mut app, layer) = app_with_page(3, 2, FIVE_LINES);
        // Asked for before the first layout, the last page lands once the text is laid out.
        turn(&mut app, layer, PagedText::to_last_page);
        app.update();
        assert_eq!(paged(&app, layer).page(), 2);
        assert_eq!(first_line(&app, layer), 4);
        turn(&mut app, layer, PagedText::to_first_page);
        app.update();
        assert_eq!(paged(&app, layer).page(), 0);
        assert_eq!(first_line(&app, layer), 0);
        turn(&mut app, layer, PagedText::to_last_page);
        assert_eq!(paged(&app, layer).page(), 2);
    }

    #[test]
    fn a_new_text_resets_a_scroll_nudge() {
        let (mut app, layer) = app_with_page(3, 2, FIVE_LINES);
        app.update();
        let mut text = app
            .world_mut()
            .get_mut::<WrappedText>(layer)
            .expect("the layer has wrapped text");
        text.scroll_by(1);
        // The same number of lines, so only the new text can bring the first line back.
        text.set_text("aaa bbb ccc ddd fff");
        app.update();
        assert_eq!(first_line(&app, layer), 0);
    }

    #[test]
    fn the_builder_starts_on_a_page() {
        let (mut app, layer) = app_with_page(3, 2, FIVE_LINES);
        turn(&mut app, layer, |paged| {
            *paged = PagedText::new().with_page(1);
        });
        app.update();
        assert_eq!(first_line(&app, layer), 2);
    }
}
