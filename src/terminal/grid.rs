//! The grid data: cells of glyph, foreground color, background color, style, and effect.
//!
//! A grid is built with [`GridCanvas`] and edited through [`GridWriter`]. [`TerminalGrid`] itself
//! only reads, so every edit goes through code that also records which cells changed.
//!
//! Every write goes through one rule for wide characters (CJK and emoji that take two columns): the
//! grid stores a lead cell and a continuation cell, and never leaves half a pair behind.

use std::{
    ops::Range,
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};

use bevy::{
    ecs::{query::QueryData, reflect::ReflectComponent},
    prelude::*,
};
use unicode_width::UnicodeWidthChar;

use super::{
    cell_layout::GridCellSize,
    cell_pointer::HoveredCell,
    cell_style::{CellEffectId, CellStyle, CellWidth, WideCharacters},
    draw::CellRectangle,
    paint::CellPaint,
    text_paint::{PlacedCharacter, TextPaint},
};

/// One character position of a terminal grid.
///
/// Build a cell with [`Cell::new`] and change one part at a time with the `with_*` methods; read
/// parts with the getters of the same names. The fields are private so the grid can keep wide
/// characters consistent.
///
/// ```ignore
/// let cell = Cell::new('@', Color::WHITE, Color::BLACK).with_style(CellStyle::UNDERLINE);
/// assert_eq!(cell.glyph(), '@');
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Reflect)]
pub struct Cell {
    glyph: char,
    foreground: Color,
    background: Color,
    tint: GlyphTint,
    // The three fields below have defaults so savestates written before they existed still load.
    #[reflect(default)]
    style: CellStyle,
    #[reflect(default)]
    width: CellWidth,
    #[reflect(default)]
    effect: Option<CellEffectId>,
}

/// How a cell colors its glyph.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
#[non_exhaustive]
pub enum GlyphTint {
    /// The glyph is multiplied by the cell's foreground color. This is the usual mode.
    #[default]
    Foreground,
    /// The glyph keeps its own colors from the sheet. The foreground color only scales the
    /// glyph's alpha, so it can fade the glyph.
    OwnColors,
}

impl Cell {
    /// A space with no background, so the layers below show through. Use it to clear or fill a
    /// layer drawn over another one, such as a highlight layer. Its foreground is white, so a
    /// glyph that is written into the cell later shows white unless that write sets a color.
    ///
    /// ```ignore
    /// highlights.clear(Cell::TRANSPARENT);
    /// ```
    pub const TRANSPARENT: Self = Self::new(' ', Color::WHITE, Color::NONE);

    /// A white space on black: the cell every new grid starts with, the same as
    /// [`Cell::default`]. Use it to clear a layer to its starting look.
    ///
    /// ```ignore
    /// panel.clear(Cell::BLANK);
    /// ```
    pub const BLANK: Self = Self::new(' ', Color::WHITE, Color::BLACK);

    /// Creates a cell from its three parts, tinted by its foreground color, with no style and no
    /// effect.
    pub const fn new(glyph: char, foreground: Color, background: Color) -> Self {
        Self {
            glyph,
            foreground,
            background,
            tint: GlyphTint::Foreground,
            style: CellStyle::NONE,
            width: CellWidth::Single,
            effect: None,
        }
    }

    /// Character to draw. Characters missing from the font draw as `?`.
    pub const fn glyph(&self) -> char {
        self.glyph
    }

    /// Color the glyph is tinted with.
    pub const fn foreground(&self) -> Color {
        self.foreground
    }

    /// Color of the full-cell background behind the glyph.
    pub const fn background(&self) -> Color {
        self.background
    }

    /// Whether the glyph takes the foreground color or keeps the colors its sheet drew.
    pub const fn tint(&self) -> GlyphTint {
        self.tint
    }

    /// The text decorations of the cell.
    pub const fn style(&self) -> CellStyle {
        self.style
    }

    /// How much of a wide character this cell holds. Only the grid sets this: a cell you built is
    /// always [`CellWidth::Single`], and only cells read from a grid report wide halves.
    pub const fn width(&self) -> CellWidth {
        self.width
    }

    /// The per-cell effect on this cell, if any.
    pub const fn effect(&self) -> Option<CellEffectId> {
        self.effect
    }

    /// The same cell with other text decorations.
    #[must_use]
    pub const fn with_style(self, style: CellStyle) -> Self {
        Self { style, ..self }
    }

    /// The same cell with the decorations of `style` added to the ones it has.
    #[must_use]
    pub const fn with_style_added(self, style: CellStyle) -> Self {
        Self {
            style: self.style.union(style),
            ..self
        }
    }

    /// The same cell with the decorations of `style` taken away; its other decorations stay.
    #[must_use]
    pub const fn with_style_removed(self, style: CellStyle) -> Self {
        Self {
            style: self.style.without(style),
            ..self
        }
    }

    /// The same cell running the per-cell effect `effect`.
    #[must_use]
    pub const fn with_effect(self, effect: CellEffectId) -> Self {
        Self {
            effect: Some(effect),
            ..self
        }
    }

    /// The same cell with no per-cell effect.
    #[must_use]
    pub const fn without_effect(self) -> Self {
        Self {
            effect: None,
            ..self
        }
    }

    /// The same cell holding another share of a wide character. Only the grid calls this, so
    /// callers cannot forge a width.
    #[must_use]
    pub(super) const fn with_width(self, width: CellWidth) -> Self {
        Self { width, ..self }
    }

    /// The same cell with another way of coloring its glyph.
    ///
    /// ```ignore
    /// let faded = Cell::new('A', Color::srgba(1.0, 1.0, 1.0, 0.5), Color::BLACK)
    ///     .with_tint(GlyphTint::OwnColors);
    /// ```
    #[must_use]
    pub const fn with_tint(self, tint: GlyphTint) -> Self {
        Self { tint, ..self }
    }

    /// The same cell with another glyph. The colors and the tint stay.
    #[must_use]
    pub const fn with_glyph(self, glyph: char) -> Self {
        Self { glyph, ..self }
    }

    /// The same cell with another foreground (glyph) color.
    #[must_use]
    pub const fn with_foreground(self, foreground: Color) -> Self {
        Self { foreground, ..self }
    }

    /// The same cell with another background color.
    #[must_use]
    pub const fn with_background(self, background: Color) -> Self {
        Self { background, ..self }
    }

    /// The same cell with the foreground and background colors swapped.
    #[must_use]
    pub const fn inverted(self) -> Self {
        Self {
            foreground: self.background,
            background: self.foreground,
            ..self
        }
    }

    /// The same cell after `paint` changed it. The parts the paint does not name stay.
    #[must_use]
    pub fn painted(self, paint: CellPaint) -> Self {
        paint.apply(self, None)
    }
}

/// The most cells one grid may hold: 16,777,216, which is 4096 columns by 4096 rows. It is a
/// `u64` so that comparing it with `width * height` of two `u32` sides never overflows.
///
/// A grid also may not be wider or taller than this many cells on one side, even when the other
/// side is 0 and it would hold no cells at all.
///
/// [`GridCanvas::try_new`] and the `try_resize` calls refuse a bigger grid with
/// [`GridError::TooLarge`]. [`GridCanvas::new`] and the plain `resize` calls shrink the size to fit
/// (each side to at most this many, then the height to what still fits next to the width) and log
/// a warning.
pub const MAXIMUM_GRID_CELLS: u64 = 16_777_216;

/// Whether a grid of `width` by `height` cells is within [`MAXIMUM_GRID_CELLS`], on each side and
/// in total.
///
/// # Errors
/// Returns [`GridError::TooLarge`] when it is not.
pub(super) fn check_grid_size(width: u32, height: u32) -> Result<(), GridError> {
    if u64::from(width) > MAXIMUM_GRID_CELLS
        || u64::from(height) > MAXIMUM_GRID_CELLS
        || u64::from(width) * u64::from(height) > MAXIMUM_GRID_CELLS
    {
        Err(GridError::TooLarge {
            size: UVec2::new(width, height),
        })
    } else {
        Ok(())
    }
}

/// The size itself when it is within [`MAXIMUM_GRID_CELLS`], else the width cut to the maximum and
/// then the height cut to what still fits. Never logs; the callers that repeat warn once.
pub(super) fn clamp_grid_size(size: UVec2) -> UVec2 {
    if check_grid_size(size.x, size.y).is_ok() {
        return size;
    }
    let maximum_side = u32::try_from(MAXIMUM_GRID_CELLS).unwrap_or(u32::MAX);
    let width = size.x.min(maximum_side);
    let fitting_height =
        u32::try_from(MAXIMUM_GRID_CELLS / u64::from(width.max(1))).unwrap_or(u32::MAX);
    UVec2::new(width, size.y.min(fitting_height))
}

/// Whether a system that repeats should warn now that it found `entity`'s size too large or fitting
/// (`fits`). It warns once per overflow: the entity leaves `warned` when its size fits again, so a
/// later overflow warns again.
pub(super) fn should_warn_too_large(
    warned: &mut bevy::ecs::entity::EntityHashSet,
    entity: Entity,
    fits: bool,
) -> bool {
    if fits {
        warned.remove(&entity);
        false
    } else {
        warned.insert(entity)
    }
}

/// [`clamp_grid_size`] that logs a warning when it had to change the size.
pub(super) fn clamp_grid_size_with_warning(size: UVec2) -> UVec2 {
    let clamped = clamp_grid_size(size);
    if clamped != size {
        warn!(
            "A grid of {} by {} cells is too large (at most {MAXIMUM_GRID_CELLS} cells), so it is \
             {} by {} cells",
            size.x, size.y, clamped.x, clamped.y
        );
    }
    clamped
}

/// Why a checked write to a grid did not happen, or why a grid could not be made that big.
///
/// [`set_checked`](GridCanvas::set_checked) reports `OutsideGrid`, and the `try_` size calls report
/// `TooLarge`. Every other drawing call skips positions off the grid without a word, because
/// clipping is a drawing feature. See the "Errors" section of the crate docs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum GridError {
    /// The position lies outside the grid, so nothing was written.
    ///
    /// A grid loaded from a broken savestate can hold fewer cells than its width and height say.
    /// A write to one of the missing cells is reported with this variant too, even though the
    /// position looks inside the size; the drawing code warns about such grids.
    OutsideGrid {
        /// The position that was asked for (x counts left to right, y top to bottom, from 0).
        position: IVec2,
        /// The size of the grid in cells: width in x and height in y.
        size: UVec2,
    },
    /// The asked-for size holds more than [`MAXIMUM_GRID_CELLS`] cells, or one side alone is
    /// longer than that (a 0 by 4,000,000,000 grid holds no cells but is refused too), so no grid
    /// was built or resized. Only the `try_` constructors and resizers report this; `GridCanvas::new` and the
    /// plain `resize` calls shrink the size to fit and log a warning instead.
    TooLarge {
        /// The size that was asked for: width in x and height in y.
        size: UVec2,
    },
}

impl std::fmt::Display for GridError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooLarge { size } => write!(
                formatter,
                "a grid of {} by {} cells is too large: at most {MAXIMUM_GRID_CELLS} cells are \
                 allowed",
                size.x, size.y
            ),
            Self::OutsideGrid { position, size } => write!(
                formatter,
                "cell {},{} is outside the grid, which is {} by {} cells",
                position.x, position.y, size.x, size.y
            ),
        }
    }
}

impl std::error::Error for GridError {}

impl GridError {
    /// The error for a write at `position` to a grid of `width` by `height` cells.
    pub(super) fn outside(position: IVec2, width: u32, height: u32) -> Self {
        Self::OutsideGrid {
            position,
            size: UVec2::new(width, height),
        }
    }
}

impl Default for Cell {
    fn default() -> Self {
        Self::BLANK
    }
}

/// A rectangle of [`Cell`]s stored row by row, with row 0 at the top.
///
/// Read cells here; build a grid with [`GridCanvas`] and edit a spawned one with [`GridWriter`].
/// To replace a spawned grid as a whole, either insert the new one with
/// `commands.entity(e).insert(..)` or assign it with `*grid = new_grid` through
/// `&mut TerminalGrid`. Both redraw it in full, even in the same frame as a [`GridWriter`] edit,
/// because every grid carries a private serial number that the drawing code compares.
///
/// The cell count always equals `width * height` for a grid built from a [`GridCanvas`]. Loading a
/// savestate bypasses that, so the drawing code checks [`TerminalGrid::is_consistent`].
///
/// A grid requires a `Transform` and a `Visibility`, so spawning one with a
/// [`GridFont`](super::GridFont) is enough to show it. Its `Transform` is the grid's top-left
/// corner in world pixels, with y pointing up; add your own `Transform` to put the grid somewhere.
#[derive(Component, Debug, Reflect)]
#[reflect(Component)]
#[require(DirtyCells, GridCellSize, HoveredCell, Transform, Visibility)]
pub struct TerminalGrid {
    width: u32,
    height: u32,
    cells: Vec<Cell>,
    /// Defaults so savestates from before the switch existed load as `OneCell`.
    #[reflect(default)]
    wide_characters: WideCharacters,
    /// Not saved: a loaded grid gets a fresh serial from `GridSerial::default`.
    #[reflect(ignore)]
    serial: GridSerial,
    /// Not saved: a loaded grid starts with an empty, unbuilt list and builds it from its cells on
    /// first use.
    #[reflect(ignore)]
    effect_cells: EffectCellList,
    /// The sum of every shift this grid was resized with, so a layer that mirrors the grid can
    /// tell how far the cells moved. Not saved: a loaded or cloned-by-reflection grid starts at 0.
    #[reflect(ignore)]
    accumulated_shift: IVec2,
}

/// The row-major indices, ascending, of the cells that carry a per-cell effect, so running the
/// effects each frame never scans the whole grid.
///
/// It is built from the cells the first time it is read and then kept in step by every write
/// ([`TerminalGrid::apply_edit`]). A grid whose cells were replaced as a whole (a resize, a
/// savestate load, or `*grid = other`) holds a fresh list that is not built yet, so it can never
/// describe cells that are gone. A clone copies the list along with the cells.
#[derive(Clone, Debug, Default)]
struct EffectCellList(OnceLock<Vec<usize>>);

impl EffectCellList {
    /// The indices, built from `cells` on the first call.
    fn indices(&self, cells: &[Cell]) -> &[usize] {
        self.0.get_or_init(|| {
            cells
                .iter()
                .enumerate()
                .filter(|(_, cell)| cell.effect().is_some())
                .map(|(index, _)| index)
                .collect()
        })
    }

    /// Keeps a built list in step with one cell that did (`had_effect`) or did not carry an effect
    /// and now does (`has_effect`) or does not. A list that is not built yet needs no update,
    /// because it will be built from the cells.
    fn record(&mut self, index: usize, had_effect: bool, has_effect: bool) {
        if had_effect == has_effect {
            return;
        }
        let Some(list) = self.0.get_mut() else {
            return;
        };
        match list.binary_search(&index) {
            Ok(position) if !has_effect => {
                list.remove(position);
            }
            Err(position) if has_effect => list.insert(position, index),
            _ => {}
        }
    }
}

/// Tells grids apart for the drawing code: every grid that is built or cloned gets a number no
/// other grid has had. Equality of grids does not use it. Cloning mints a new number (it is not
/// `Copy`), so reflect-based cloning cannot carry a serial over to a different grid.
#[derive(Debug, PartialEq, Eq)]
struct GridSerial(u64);

impl Clone for GridSerial {
    fn clone(&self) -> Self {
        Self::next()
    }
}

impl GridSerial {
    fn next() -> Self {
        static NEXT_SERIAL: AtomicU64 = AtomicU64::new(1);
        Self(NEXT_SERIAL.fetch_add(1, Ordering::Relaxed))
    }
}

impl Default for GridSerial {
    fn default() -> Self {
        Self::next()
    }
}

impl Clone for TerminalGrid {
    /// The clone is a different grid to the drawing code, so it gets its own serial.
    fn clone(&self) -> Self {
        Self {
            width: self.width,
            height: self.height,
            cells: self.cells.clone(),
            wide_characters: self.wide_characters,
            serial: GridSerial::next(),
            effect_cells: self.effect_cells.clone(),
            accumulated_shift: self.accumulated_shift,
        }
    }
}

/// What an edit of one cell would do, decided without changing anything.
#[derive(Clone, Copy, Debug, PartialEq)]
#[expect(
    clippy::large_enum_variant,
    reason = "lives on the stack for one write and is never stored; boxing would allocate per cell write"
)]
pub(super) enum CellEdit {
    OutsideGrid,
    Unchanged,
    /// At least one cell differs; holds every cell the edit changes.
    Changed(PlannedEdit),
}

/// The most cells one edit can change: a wide lead and its continuation, plus the other half of
/// each wide pair they land on.
const MAXIMUM_EDIT_WRITES: usize = 4;

/// The cells one edit changes, with their row-major indices, in a fixed array so planning an edit
/// allocates nothing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct PlannedEdit {
    writes: [(usize, Cell); MAXIMUM_EDIT_WRITES],
    count: usize,
}

impl PlannedEdit {
    fn empty(filler: Cell) -> Self {
        Self {
            writes: [(0, filler); MAXIMUM_EDIT_WRITES],
            count: 0,
        }
    }

    /// Adds a write. The array is sized for the largest edit, so a full one cannot happen.
    fn push(&mut self, index: usize, cell: Cell) {
        if let Some(slot) = self.writes.get_mut(self.count) {
            *slot = (index, cell);
            self.count += 1;
        }
    }

    fn writes(&self) -> &[(usize, Cell)] {
        self.writes.get(..self.count).unwrap_or_default()
    }

    /// Drops every write that would store what `cells` already hold, keeping the order.
    fn retain_changed(&mut self, cells: &[Cell]) {
        let mut kept = 0;
        for read in 0..self.count {
            let (index, cell) = self.writes[read];
            if cells.get(index) != Some(&cell) {
                self.writes[kept] = (index, cell);
                kept += 1;
            }
        }
        self.count = kept;
    }

    fn writes_index(&self, index: usize) -> bool {
        self.writes().iter().any(|(written, _)| *written == index)
    }

    /// The row-major index of every cell this edit changes.
    pub(super) fn indices(&self) -> impl Iterator<Item = usize> + '_ {
        self.writes().iter().map(|(index, _)| *index)
    }
}

/// Whether `glyph` takes two cells in a terminal. Zero-width and unknown characters count as one.
fn is_wide(glyph: char) -> bool {
    glyph.width() == Some(2)
}

/// `cell` with its glyph blanked and its width reset, for the half of a wide pair that lost its
/// other half. Colors, style, and effect stay.
fn cleared_half(cell: Cell) -> Cell {
    cell.with_glyph(' ').with_width(CellWidth::Single)
}

/// Blanks every half of a wide pair whose other half is missing in `cells`, a grid `width` cells
/// across. A resize can cut a pair in two, and so can a savestate that was edited by hand.
fn clear_split_wide_pairs(cells: &mut [Cell], width: usize) {
    if width == 0 {
        return;
    }
    for row in cells.chunks_mut(width) {
        for column in 0..row.len() {
            let before = column
                .checked_sub(1)
                .and_then(|previous| row.get(previous))
                .map(Cell::width);
            let after = row.get(column + 1).map(Cell::width);
            let Some(cell) = row.get_mut(column) else {
                continue;
            };
            let split = match cell.width() {
                CellWidth::WideLead => after != Some(CellWidth::WideContinuation),
                CellWidth::WideContinuation => before != Some(CellWidth::WideLead),
                CellWidth::Single => false,
            };
            if split {
                *cell = cleared_half(*cell);
            }
        }
    }
}

impl TerminalGrid {
    /// A grid of `width` by `height` cells, shrunk with a warning when it would hold more than
    /// [`MAXIMUM_GRID_CELLS`].
    pub(super) fn new(width: u32, height: u32, fill: Cell) -> Self {
        let UVec2 {
            x: width,
            y: height,
        } = clamp_grid_size_with_warning(UVec2::new(width, height));
        let cell_count = width as usize * height as usize;
        Self {
            width,
            height,
            cells: vec![fill.with_width(CellWidth::Single); cell_count],
            wide_characters: WideCharacters::OneCell,
            serial: GridSerial::next(),
            effect_cells: EffectCellList::default(),
            accumulated_shift: IVec2::ZERO,
        }
    }

    /// The sum of every shift this grid was resized with (wrapping), for a layer that follows it.
    pub(super) const fn accumulated_shift(&self) -> IVec2 {
        self.accumulated_shift
    }

    /// The row-major indices, ascending, of the cells that carry a per-cell effect. Kept in step
    /// with every write, so reading it costs nothing per frame.
    pub(super) fn effect_cell_indices(&self) -> &[usize] {
        self.effect_cells.indices(&self.cells)
    }

    /// Whether characters that Unicode lists as two columns wide take two cells on this grid. It
    /// is set when the grid is built, with [`GridCanvas::with_wide_characters`].
    pub fn wide_characters(&self) -> WideCharacters {
        self.wide_characters
    }

    /// The number the drawing code uses to tell this grid from a replaced one.
    pub(super) fn serial(&self) -> u64 {
        self.serial.0
    }

    /// Width in cells.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Height in cells.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// The whole grid as a rectangle: its top-left corner is at 0, 0 and its size is the grid's
    /// width and height. It means the same as `DrawTarget::area`, for code that only reads the
    /// grid (an observer that gets the clicked layer's cell, say).
    pub fn area(&self) -> CellRectangle {
        CellRectangle::new(0, 0, self.width, self.height)
    }

    /// All cells, row by row from the top. Index is `y * width + x`.
    pub fn cells(&self) -> &[Cell] {
        &self.cells
    }

    /// Whether the cell count matches the size, which drawing requires.
    pub fn is_consistent(&self) -> bool {
        self.cells.len() == self.width as usize * self.height as usize
    }

    /// The cell at `position` (x counts left to right, y top to bottom, both from 0), or `None`
    /// outside the grid, including at negative positions.
    pub fn get(&self, position: IVec2) -> Option<&Cell> {
        self.index_of(position)
            .and_then(|index| self.cells.get(index))
    }

    /// Replaces the cell at `position`, following the wide character rule of
    /// [`classify_edit`](Self::classify_edit). Returns `false` and changes nothing outside the
    /// grid.
    pub(super) fn set(&mut self, position: IVec2, cell: Cell) -> bool {
        match self.classify_edit(position, &cell) {
            CellEdit::OutsideGrid => false,
            CellEdit::Unchanged => true,
            CellEdit::Changed(edit) => {
                self.apply_edit(&edit);
                true
            }
        }
    }

    /// Stores every cell of `edit`. Callers record `edit.indices()` as changed.
    pub(super) fn apply_edit(&mut self, edit: &PlannedEdit) {
        for &(index, cell) in edit.writes() {
            if let Some(slot) = self.cells.get_mut(index) {
                let had_effect = slot.effect().is_some();
                *slot = cell;
                self.effect_cells
                    .record(index, had_effect, cell.effect().is_some());
            }
        }
    }

    /// Looks up what setting `cell` at `position` would do, so callers can skip no-op writes.
    ///
    /// On a [`WideCharacters::OneCell`] grid every write stores one single cell, whatever its glyph.
    ///
    /// On a [`WideCharacters::TwoCells`] grid the wide character rule lives here:
    /// - A glyph that is two columns wide stores a lead at `position` and a continuation to its
    ///   right: a space with the same colors, style, and effect. In the last column there is no
    ///   room, so the glyph is stored as a single cell.
    /// - Any other write stores a single cell, whatever width the passed cell carries, because only
    ///   the grid decides widths.
    /// - Writing over one half of an existing wide pair blanks the other half, keeping its colors.
    pub(super) fn classify_edit(&self, position: IVec2, cell: &Cell) -> CellEdit {
        let Some(index) = self.index_of(position) else {
            return CellEdit::OutsideGrid;
        };
        let Some(&current) = self.cells.get(index) else {
            return CellEdit::OutsideGrid;
        };
        if self.wide_characters == WideCharacters::OneCell {
            let single = cell.with_width(CellWidth::Single);
            if current == single {
                return CellEdit::Unchanged;
            }
            let mut planned = PlannedEdit::empty(single);
            planned.push(index, single);
            return CellEdit::Changed(planned);
        }
        let mut planned = PlannedEdit::empty(*cell);
        self.plan_wide_edit(&mut planned, index, current, cell);
        planned.retain_changed(&self.cells);
        if planned.count == 0 {
            CellEdit::Unchanged
        } else {
            CellEdit::Changed(planned)
        }
    }

    /// The index of the lead of the wide pair that the cell at `index` (holding `current`) belongs
    /// to, or `None` when the grid has no wide pairs or that cell is not half of one.
    fn wide_lead_index(&self, index: usize, current: Cell) -> Option<usize> {
        if self.wide_characters != WideCharacters::TwoCells {
            return None;
        }
        let column = index % self.width as usize;
        match current.width() {
            CellWidth::WideLead
                if column + 1 < self.width as usize
                    && self
                        .cells
                        .get(index + 1)
                        .is_some_and(|next| next.width() == CellWidth::WideContinuation) =>
            {
                Some(index)
            }
            CellWidth::WideContinuation
                if column > 0
                    && self
                        .cells
                        .get(index - 1)
                        .is_some_and(|before| before.width() == CellWidth::WideLead) =>
            {
                Some(index - 1)
            }
            _ => None,
        }
    }

    /// Looks up what changing the cell at `position` with `change` would do, without changing
    /// anything.
    ///
    /// On either half of a wide pair, `change` receives the lead cell (the whole character) and its
    /// result applies to both halves: the lead takes the result, and the continuation takes the
    /// result's colors, style, and effect. If the result's glyph is not two columns wide, the pair
    /// breaks exactly as a write of that glyph at the lead would (see
    /// [`classify_edit`](Self::classify_edit)). Anywhere else this is a write of `change`'s result.
    pub(super) fn classify_update(
        &self,
        position: IVec2,
        change: impl FnOnce(Cell) -> Cell,
    ) -> CellEdit {
        let Some(index) = self.index_of(position) else {
            return CellEdit::OutsideGrid;
        };
        let Some(&current) = self.cells.get(index) else {
            return CellEdit::OutsideGrid;
        };
        let Some(lead_index) = self.wide_lead_index(index, current) else {
            return self.classify_edit(position, &change(current));
        };
        let Some(&lead) = self.cells.get(lead_index) else {
            return CellEdit::OutsideGrid;
        };
        let result = change(lead).with_width(CellWidth::Single);
        if !is_wide(result.glyph()) {
            let lead_position = if lead_index < index {
                position - IVec2::X
            } else {
                position
            };
            return self.classify_edit(lead_position, &result);
        }
        let mut planned = PlannedEdit::empty(result);
        planned.push(lead_index, result.with_width(CellWidth::WideLead));
        planned.push(
            lead_index + 1,
            result
                .with_glyph(' ')
                .with_width(CellWidth::WideContinuation),
        );
        planned.retain_changed(&self.cells);
        if planned.count == 0 {
            CellEdit::Unchanged
        } else {
            CellEdit::Changed(planned)
        }
    }

    /// Changes the cell at `position` with `change`, following the wide pair rule of
    /// [`classify_update`](Self::classify_update). Returns `false` and changes nothing outside the
    /// grid.
    pub(super) fn update(&mut self, position: IVec2, change: impl FnOnce(Cell) -> Cell) -> bool {
        match self.classify_update(position, change) {
            CellEdit::OutsideGrid => false,
            CellEdit::Unchanged => true,
            CellEdit::Changed(edit) => {
                self.apply_edit(&edit);
                true
            }
        }
    }

    /// Plans the writes of one edit on a grid whose wide glyphs take two cells.
    ///
    /// A cell's width can only come from the grid, so a width on the passed `cell` shows that it
    /// was read from this grid and is being written back, usually after a recolor or a move:
    /// - A continuation (a space) written over a stored continuation changes that cell only.
    /// - A lead with the same glyph written over a stored lead keeps the pair, and the
    ///   continuation takes the new lead's colors, style, and effect.
    /// - Any other passed width is ignored and the full rule applies.
    fn plan_wide_edit(&self, planned: &mut PlannedEdit, index: usize, current: Cell, cell: &Cell) {
        let row_length = self.width as usize;
        let column = index % row_length;
        let lead_before = column > 0
            && index
                .checked_sub(1)
                .and_then(|before| self.cells.get(before))
                .is_some_and(|neighbor| neighbor.width() == CellWidth::WideLead);
        let continuation_after = column + 1 < row_length
            && self
                .cells
                .get(index + 1)
                .is_some_and(|neighbor| neighbor.width() == CellWidth::WideContinuation);
        let keeps_pair = match cell.width() {
            CellWidth::WideContinuation => {
                cell.glyph() == ' ' && current.width() == CellWidth::WideContinuation && lead_before
            }
            CellWidth::WideLead => {
                current.width() == CellWidth::WideLead
                    && current.glyph() == cell.glyph()
                    && continuation_after
            }
            CellWidth::Single => false,
        };
        if keeps_pair {
            planned.push(index, *cell);
            if cell.width() == CellWidth::WideLead {
                // The continuation shows the lead's colors, style, and effect, so it follows.
                planned.push(
                    index + 1,
                    cell.with_glyph(' ').with_width(CellWidth::WideContinuation),
                );
            }
            return;
        }
        let cell = &cell.with_width(CellWidth::Single);
        let has_room = index % row_length + 1 < row_length && index + 1 < self.cells.len();
        if is_wide(cell.glyph()) && has_room {
            planned.push(index, cell.with_width(CellWidth::WideLead));
            planned.push(
                index + 1,
                cell.with_glyph(' ').with_width(CellWidth::WideContinuation),
            );
        } else {
            planned.push(index, cell.with_width(CellWidth::Single));
        }
        let main_writes = planned.count;
        for written in 0..main_writes {
            let Some(&(target, _)) = planned.writes.get(written) else {
                continue;
            };
            let Some(current) = self.cells.get(target) else {
                continue;
            };
            let target_column = target % row_length;
            let partner = match current.width() {
                CellWidth::WideLead if target_column + 1 < row_length => {
                    Some((target + 1, CellWidth::WideContinuation))
                }
                CellWidth::WideContinuation if target_column > 0 => {
                    Some((target - 1, CellWidth::WideLead))
                }
                _ => None,
            };
            let Some((partner_index, partner_width)) = partner else {
                continue;
            };
            if planned.writes_index(partner_index) {
                continue;
            }
            if let Some(&partner_cell) = self.cells.get(partner_index)
                && partner_cell.width() == partner_width
            {
                planned.push(partner_index, cleared_half(partner_cell));
            }
        }
    }

    /// Writes `text` starting at `position` in `paint`, showing only the part that is inside the
    /// grid.
    ///
    /// Returns how many cells were written.
    pub(super) fn write_text(
        &mut self,
        position: IVec2,
        text: &str,
        paint: impl Into<TextPaint>,
    ) -> usize {
        let size = UVec2::new(self.width, self.height);
        let wide_characters = self.wide_characters;
        write_text_with(
            size,
            position,
            text,
            wide_characters,
            &paint.into(),
            |cell_position, repaint| {
                let existing = self.get(cell_position).copied();
                existing.is_some_and(|existing| self.set(cell_position, repaint(existing)))
            },
        )
    }

    /// Changes the size to `width` by `height`, moving the old cell at `x`, `y` to
    /// `x + shift.x`, `y + shift.y`. Old cells that land outside the new size are dropped, and
    /// every new cell nothing moved onto gets `fill`. A wide pair that the new size or the shift
    /// cuts in two leaves a blank single cell where its other half was. A size over
    /// [`MAXIMUM_GRID_CELLS`] is shrunk with a warning.
    pub(super) fn resize_shifted(&mut self, width: u32, height: u32, shift: IVec2, fill: Cell) {
        let UVec2 {
            x: width,
            y: height,
        } = clamp_grid_size_with_warning(UVec2::new(width, height));
        let fill = fill.with_width(CellWidth::Single);
        let mut cells = vec![fill; width as usize * height as usize];
        let columns = overlap_range(self.width, width, shift.x);
        let rows = overlap_range(self.height, height, shift.y);
        for row in rows {
            for column in columns.clone() {
                let new_column = shifted(column, shift.x);
                let new_row = shifted(row, shift.y);
                let old_index = self.index_of_unsigned(column, row);
                let new_index = new_row as usize * width as usize + new_column as usize;
                if let (Some(&moved), Some(slot)) = (
                    old_index.and_then(|index| self.cells.get(index)),
                    cells.get_mut(new_index),
                ) {
                    *slot = moved;
                }
            }
        }
        if self.wide_characters == WideCharacters::TwoCells {
            clear_split_wide_pairs(&mut cells, width as usize);
        }
        self.width = width;
        self.height = height;
        self.cells = cells;
        self.effect_cells = EffectCellList::default();
        self.accumulated_shift = self.accumulated_shift.wrapping_add(shift);
    }

    /// Breaks the length invariant the way a savestate load could.
    #[cfg(test)]
    pub(super) fn truncate_cells_for_test(&mut self) {
        self.cells.pop();
        self.effect_cells = EffectCellList::default();
    }

    /// The row-major index of `position`, or `None` when it is negative or outside the grid.
    fn index_of(&self, position: IVec2) -> Option<usize> {
        let x = u32::try_from(position.x).ok()?;
        let y = u32::try_from(position.y).ok()?;
        self.index_of_unsigned(x, y)
    }

    fn index_of_unsigned(&self, x: u32, y: u32) -> Option<usize> {
        if x >= self.width || y >= self.height {
            return None;
        }
        Some(y as usize * self.width as usize + x as usize)
    }
}

/// The old coordinates along one axis that stay inside a new length of `new_length` after moving
/// by `shift`. Computed in `i64`, so no shift overflows.
fn overlap_range(old_length: u32, new_length: u32, shift: i32) -> Range<u32> {
    let shift = i64::from(shift);
    let first = (-shift).clamp(0, i64::from(old_length));
    let end = i64::from(old_length)
        .min(i64::from(new_length) - shift)
        .max(first);
    clamp_to_u32(first)..clamp_to_u32(end)
}

fn clamp_to_u32(value: i64) -> u32 {
    value.clamp(0, i64::from(u32::MAX)) as u32
}

/// `coordinate` moved by `shift`. Only called for coordinates that [`overlap_range`] returned,
/// which land inside the new size.
fn shifted(coordinate: u32, shift: i32) -> u32 {
    clamp_to_u32(i64::from(coordinate) + i64::from(shift))
}

/// The one text-writing loop, shared by every type that edits cells.
///
/// Characters left of the grid are skipped, writing stops at the right edge, and a row outside the
/// grid writes nothing. Column math runs in `i64`, so no start position overflows. A gradient
/// spreads over the whole text, clipped characters included, so clipping does not shift colors.
///
/// With `wide_characters` set to [`WideCharacters::TwoCells`], a character that is two columns wide
/// advances the column by 2, so the next character does not land on its continuation cell. The
/// grid's edit stores the pair itself, so only the lead cell is passed to `edit_cell`. A wide
/// character that starts left of the grid is skipped whole, and one in the last column is stored
/// as a single cell, counting 1 written cell.
///
/// `edit_cell` receives a position and a function that turns the cell there into the cell to
/// write, and returns whether the cell was written. The result counts the cells written, a wide
/// pair as 2.
fn write_text_with(
    size: UVec2,
    position: IVec2,
    text: &str,
    wide_characters: WideCharacters,
    paint: &TextPaint,
    mut edit_cell: impl FnMut(IVec2, &dyn Fn(Cell) -> Cell) -> bool,
) -> usize {
    let row_inside = u32::try_from(position.y).is_ok_and(|row| row < size.y);
    if !row_inside {
        return 0;
    }
    let total = text.chars().count();
    let mut written = 0;
    let mut next_column = i64::from(position.x);
    for (index, glyph) in text.chars().enumerate() {
        let column = next_column;
        let glyph_cells = wide_characters.character_cells(glyph);
        next_column = next_column.saturating_add(i64::try_from(glyph_cells).unwrap_or(1));
        if column < 0 {
            continue;
        }
        if column >= i64::from(size.x) {
            break;
        }
        let Ok(column_position) = i32::try_from(column) else {
            break;
        };
        let placed =
            PlacedCharacter::in_single_line(glyph, column, i64::from(position.y), index, total);
        // The width of the old cell must not leak into the write, or a wide glyph written over the
        // same wide glyph would keep its old continuation cell and its colors.
        let repaint = |existing: Cell| {
            paint
                .painted_cell(&placed, total, existing)
                .with_width(CellWidth::Single)
        };
        if !edit_cell(IVec2::new(column_position, position.y), &repaint) {
            break;
        }
        let room = usize::try_from(i64::from(size.x) - column).unwrap_or(1);
        written += glyph_cells.min(room);
    }
    written
}

/// A grid under construction, before it is spawned.
///
/// Draw into it, then turn it into a [`TerminalGrid`] with `TerminalGrid::from(canvas)` (or
/// `.into()`). It is a plain value, not a component, and tracks no changes because a freshly
/// spawned grid is drawn in full.
#[derive(Clone, Debug)]
pub struct GridCanvas {
    grid: TerminalGrid,
}

impl GridCanvas {
    /// Creates a canvas of `width` by `height` cells, all set to `fill`.
    ///
    /// A size of more than [`MAXIMUM_GRID_CELLS`] cells is shrunk to fit (the width first, then
    /// the height) and a warning is logged. Use [`try_new`](Self::try_new) to get an error instead.
    pub fn new(width: u32, height: u32, fill: Cell) -> Self {
        Self {
            grid: TerminalGrid::new(width, height, fill),
        }
    }

    /// Like [`new`](Self::new), but refuses a size of more than [`MAXIMUM_GRID_CELLS`] cells.
    ///
    /// ```ignore
    /// let canvas = GridCanvas::try_new(columns_from_file, rows_from_file, Cell::default())?;
    /// ```
    ///
    /// # Errors
    /// Returns [`GridError::TooLarge`] with the asked-for size when it holds too many cells.
    pub fn try_new(width: u32, height: u32, fill: Cell) -> Result<Self, GridError> {
        check_grid_size(width, height)?;
        Ok(Self::new(width, height, fill))
    }

    /// The same canvas with another [`WideCharacters`] mode, which its grid keeps for life. Call it
    /// right after [`new`](Self::new), before drawing.
    ///
    /// ```ignore
    /// let canvas = GridCanvas::new(40, 10, Cell::default())
    ///     .with_wide_characters(WideCharacters::TwoCells);
    /// ```
    ///
    /// Switching back to `OneCell` turns every wide half already drawn into a single cell.
    #[must_use]
    pub fn with_wide_characters(mut self, wide_characters: WideCharacters) -> Self {
        self.grid.wide_characters = wide_characters;
        if wide_characters == WideCharacters::OneCell {
            for cell in &mut self.grid.cells {
                *cell = cell.with_width(CellWidth::Single);
            }
        }
        self
    }

    /// Width in cells.
    pub fn width(&self) -> u32 {
        self.grid.width()
    }

    /// Height in cells.
    pub fn height(&self) -> u32 {
        self.grid.height()
    }

    /// The cell at `position` (x counts left to right, y top to bottom, both from 0), or `None`
    /// outside the canvas, including at negative positions.
    pub fn get(&self, position: IVec2) -> Option<&Cell> {
        self.grid.get(position)
    }

    /// Replaces the cell at `position`. Returns `false` and changes nothing outside the canvas.
    ///
    /// On a canvas with [`WideCharacters::TwoCells`], a two-column glyph also overwrites the cell
    /// to its right, and in the last column it is stored as one cell. Writing either half of a
    /// wide pair clears the other half. Writing back a lead read from the grid, with the same glyph
    /// and new colors, style, or effect, keeps the pair and gives the continuation those too.
    pub fn set(&mut self, position: IVec2, cell: Cell) -> bool {
        self.grid.set(position, cell)
    }

    /// Changes the cell at `position` with `change`, which gets the current cell and returns the
    /// new one. Returns `false` and changes nothing outside the canvas.
    ///
    /// ```ignore
    /// canvas.update(position, |cell| cell.with_foreground(RED));
    /// ```
    ///
    /// On a canvas with [`WideCharacters::TwoCells`], either half of a wide pair gives `change` the
    /// lead cell (the whole character), and the result applies to both halves: the continuation
    /// takes its colors, style, and effect. A result with a narrow glyph breaks the pair, as
    /// [`set`](Self::set) of that glyph at the lead would: the other half is blanked and keeps its
    /// own colors, style, and effect.
    pub fn update(&mut self, position: IVec2, change: impl FnOnce(Cell) -> Cell) -> bool {
        self.grid.update(position, change)
    }

    /// Like [`update`](Self::update), but reports a position outside the canvas as an error.
    ///
    /// # Errors
    /// Returns [`GridError::OutsideGrid`] with the canvas size when `position` is off the canvas.
    pub fn update_checked(
        &mut self,
        position: IVec2,
        change: impl FnOnce(Cell) -> Cell,
    ) -> Result<(), GridError> {
        if self.update(position, change) {
            Ok(())
        } else {
            Err(GridError::outside(position, self.width(), self.height()))
        }
    }

    /// Like [`set`](Self::set), but reports a position outside the canvas as an error. The wide
    /// character rule of `set` applies here too.
    ///
    /// # Errors
    /// Returns [`GridError::OutsideGrid`] with the canvas size when `position` is off the canvas.
    pub fn set_checked(&mut self, position: IVec2, cell: Cell) -> Result<(), GridError> {
        if self.set(position, cell) {
            Ok(())
        } else {
            Err(GridError::outside(position, self.width(), self.height()))
        }
    }

    /// Writes `text` starting at `position` in `paint`, showing only the part that is inside the
    /// canvas: text that starts left of the canvas loses its first characters, and it is clipped
    /// at the right edge. A row outside the canvas writes nothing. Nothing is cleared: cells
    /// that the text does not cover keep their content. Use
    /// [`write_truncated_text`](super::DrawTarget::write_truncated_text) to clear a window.
    ///
    /// `paint` is a [`CellPaint`] for plain colors (one without a background keeps each cell's
    /// background), or a [`TextPaint`] for gradients and highlights.
    ///
    /// Returns how many cells were written.
    pub fn write_text(
        &mut self,
        position: IVec2,
        text: &str,
        paint: impl Into<TextPaint>,
    ) -> usize {
        self.grid.write_text(position, text, paint)
    }

    /// Changes the size to `width` by `height`, keeping the top-left corner. Cells outside the new
    /// size are dropped and new cells get `fill`. Any size up to [`MAXIMUM_GRID_CELLS`] cells is
    /// accepted, including 0; a bigger one is shrunk to fit (the width first, then the height) with
    /// a warning. Every cell is redrawn. Use [`try_resize`](Self::try_resize) to get an error
    /// instead.
    pub fn resize(&mut self, width: u32, height: u32, fill: Cell) {
        self.grid.resize_shifted(width, height, IVec2::ZERO, fill);
    }

    /// Like [`resize`](Self::resize), but the old cell at `x`, `y` moves to `x + shift.x`,
    /// `y + shift.y` in the new size: a positive `x` moves contents right, a positive `y` down.
    /// Moved cells outside the new size are dropped, and new cells get `fill`. Growing by 2
    /// columns at the left uses `shift` `IVec2::new(2, 0)`. Every cell is redrawn. A size over
    /// [`MAXIMUM_GRID_CELLS`] is shrunk with a warning, as for `resize`.
    pub fn resize_shifted(&mut self, width: u32, height: u32, shift: IVec2, fill: Cell) {
        self.grid.resize_shifted(width, height, shift, fill);
    }

    /// Like [`resize`](Self::resize), but refuses a size of more than [`MAXIMUM_GRID_CELLS`] cells
    /// and leaves the canvas as it was.
    ///
    /// # Errors
    /// Returns [`GridError::TooLarge`] with the asked-for size when it holds too many cells.
    pub fn try_resize(&mut self, width: u32, height: u32, fill: Cell) -> Result<(), GridError> {
        check_grid_size(width, height)?;
        self.resize(width, height, fill);
        Ok(())
    }

    /// Like [`resize_shifted`](Self::resize_shifted), but refuses a size of more than
    /// [`MAXIMUM_GRID_CELLS`] cells and leaves the canvas as it was.
    ///
    /// # Errors
    /// Returns [`GridError::TooLarge`] with the asked-for size when it holds too many cells.
    pub fn try_resize_shifted(
        &mut self,
        width: u32,
        height: u32,
        shift: IVec2,
        fill: Cell,
    ) -> Result<(), GridError> {
        check_grid_size(width, height)?;
        self.resize_shifted(width, height, shift, fill);
        Ok(())
    }

    /// Whether wide characters take two cells on this canvas, as set with
    /// [`with_wide_characters`](Self::with_wide_characters). The text writers use it to count
    /// columns.
    pub fn wide_characters(&self) -> WideCharacters {
        self.grid.wide_characters()
    }
}

impl From<GridCanvas> for TerminalGrid {
    fn from(canvas: GridCanvas) -> Self {
        canvas.grid
    }
}

/// Which cells need redrawing, as seen by the drawing code.
#[derive(Clone, Debug, Default, PartialEq, Eq, Reflect)]
pub(super) enum PendingCells {
    /// Redraw every cell.
    #[default]
    All,
    /// Row-major indices of changed cells. May hold duplicates.
    Indices(Vec<usize>),
}

/// The cells of a [`TerminalGrid`] that changed since the drawing code last looked.
///
/// Every grid gets one automatically. Only the library changes it, through [`GridWriter`]. It is
/// crate-private because callers never need it: they write cells and the library tracks the
/// changes. It is not saved: a loaded grid starts with all cells pending and redraws fully.
///
/// The second field is the serial of the grid the drawing last showed; 0 means none yet. When it
/// differs from the grid's serial, the grid was replaced and everything is redrawn.
#[derive(Component, Clone, Debug, Default, PartialEq, Eq, Reflect)]
#[reflect(Component, Default)]
pub(crate) struct DirtyCells(PendingCells, u64);

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the read methods are only used by tests")
)]
impl DirtyCells {
    /// Whether the next drawing pass rewrites every cell.
    pub fn redraws_everything(&self) -> bool {
        self.0 == PendingCells::All
    }

    /// The row-major indices waiting to be redrawn, or `None` when everything is.
    pub fn changed_indices(&self) -> Option<&[usize]> {
        match &self.0 {
            PendingCells::All => None,
            PendingCells::Indices(indices) => Some(indices),
        }
    }

    #[cfg(test)]
    pub(super) fn pending(&self) -> &PendingCells {
        &self.0
    }

    /// Hands the drawing code the pending cells and starts a fresh empty list.
    pub(super) fn take(&mut self) -> PendingCells {
        std::mem::replace(&mut self.0, PendingCells::Indices(Vec::new()))
    }

    /// Forgets all pending changes, because the layers were just rebuilt from the full grid.
    #[cfg(test)]
    pub(super) fn mark_clean(&mut self) {
        self.0 = PendingCells::Indices(Vec::new());
    }

    /// Like `mark_clean`, and remembers that the drawing shows the grid with `grid_serial`.
    pub(super) fn mark_clean_for(&mut self, grid_serial: u64) {
        self.0 = PendingCells::Indices(Vec::new());
        self.1 = grid_serial;
    }

    /// The serial of the grid the drawing last showed.
    pub(super) fn drawn_grid_serial(&self) -> u64 {
        self.1
    }

    /// Records which grid the drawing now shows.
    pub(super) fn set_drawn_grid_serial(&mut self, grid_serial: u64) {
        self.1 = grid_serial;
    }

    /// Marks every cell as changed, for edits such as a resize that move or replace them all.
    pub(super) fn mark_all(&mut self) {
        self.0 = PendingCells::All;
    }

    /// Notes that the cell at `index` changed. Past half of `cell_count`, a full redraw is
    /// cheaper than tracking.
    pub(super) fn record(&mut self, index: usize, cell_count: usize) {
        let redraw_all_above = cell_count / 2;
        if let PendingCells::Indices(indices) = &mut self.0 {
            indices.push(index);
            if indices.len() > redraw_all_above {
                self.0 = PendingCells::All;
            }
        }
    }
}

/// Query data for editing a spawned grid: use `Query<GridWriter, With<MyGrid>>`.
///
/// Edits change the [`TerminalGrid`] and record the changed cells in the grid's list of cells to
/// redraw. A write of an identical cell touches neither, so nothing is flagged as changed.
#[derive(QueryData)]
#[query_data(mutable)]
pub struct GridWriter {
    grid: &'static mut TerminalGrid,
    dirty_cells: &'static mut DirtyCells,
}

impl GridWriterItem<'_, '_> {
    /// Width in cells.
    pub fn width(&self) -> u32 {
        self.grid.width()
    }

    /// Height in cells.
    pub fn height(&self) -> u32 {
        self.grid.height()
    }

    /// The cell at `position` (x counts left to right, y top to bottom, both from 0), or `None`
    /// outside the grid, including at negative positions.
    pub fn get(&self, position: IVec2) -> Option<&Cell> {
        self.grid.get(position)
    }

    /// Replaces the cell at `position`. Returns `false` and changes nothing outside the grid.
    ///
    /// On a grid with [`WideCharacters::TwoCells`], a two-column glyph also overwrites the cell
    /// to its right, and in the last column it is stored as one cell. Writing either half of a
    /// wide pair clears the other half.
    pub fn set(&mut self, position: IVec2, cell: Cell) -> bool {
        match self.grid.classify_edit(position, &cell) {
            CellEdit::OutsideGrid => false,
            CellEdit::Unchanged => true,
            CellEdit::Changed(edit) => {
                let cell_count = self.grid.cells().len();
                self.grid.apply_edit(&edit);
                for index in edit.indices() {
                    self.dirty_cells.record(index, cell_count);
                }
                true
            }
        }
    }

    /// Changes the cell at `position` with `change`, which gets the current cell and returns the
    /// new one, and records the changed cells for redrawing. Returns `false` and changes nothing
    /// outside the grid.
    ///
    /// ```ignore
    /// fn tint(mut grids: Query<GridWriter>) {
    ///     for mut grid in &mut grids {
    ///         grid.update(IVec2::new(3, 1), |cell| cell.with_foreground(RED));
    ///     }
    /// }
    /// ```
    ///
    /// On a grid with [`WideCharacters::TwoCells`], either half of a wide pair gives `change` the
    /// lead cell (the whole character), and the result applies to both halves: the continuation
    /// takes its colors, style, and effect. A result with a narrow glyph breaks the pair, as
    /// [`set`](Self::set) of that glyph at the lead would: the other half is blanked and keeps its
    /// own colors, style, and effect.
    pub fn update(&mut self, position: IVec2, change: impl FnOnce(Cell) -> Cell) -> bool {
        match self.grid.classify_update(position, change) {
            CellEdit::OutsideGrid => false,
            CellEdit::Unchanged => true,
            CellEdit::Changed(edit) => {
                let cell_count = self.grid.cells().len();
                self.grid.apply_edit(&edit);
                for index in edit.indices() {
                    self.dirty_cells.record(index, cell_count);
                }
                true
            }
        }
    }

    /// Like [`update`](Self::update), but reports a position outside the grid as an error.
    ///
    /// # Errors
    /// Returns [`GridError::OutsideGrid`] with the grid size when `position` is off the grid.
    pub fn update_checked(
        &mut self,
        position: IVec2,
        change: impl FnOnce(Cell) -> Cell,
    ) -> Result<(), GridError> {
        if self.update(position, change) {
            Ok(())
        } else {
            Err(GridError::outside(position, self.width(), self.height()))
        }
    }

    /// Like [`set`](Self::set), but reports a position outside the grid as an error. The wide
    /// character rule of `set` applies here too.
    ///
    /// # Errors
    /// Returns [`GridError::OutsideGrid`] with the grid size when `position` is off the grid.
    pub fn set_checked(&mut self, position: IVec2, cell: Cell) -> Result<(), GridError> {
        if self.set(position, cell) {
            Ok(())
        } else {
            Err(GridError::outside(position, self.width(), self.height()))
        }
    }

    /// Writes `text` starting at `position` in `paint`, showing only the part that is inside the
    /// grid: text that starts left of the grid loses its first characters, and it is clipped at
    /// the right edge. A row outside the grid writes nothing. Nothing is cleared: cells that the
    /// text does not cover keep their content. Use
    /// [`write_truncated_text`](super::DrawTarget::write_truncated_text) to clear a window.
    ///
    /// `paint` is a [`CellPaint`] for plain colors (one without a background keeps each cell's
    /// background), or a [`TextPaint`] for gradients and highlights.
    ///
    /// Returns how many cells were written.
    pub fn write_text(
        &mut self,
        position: IVec2,
        text: &str,
        paint: impl Into<TextPaint>,
    ) -> usize {
        let size = UVec2::new(self.grid.width(), self.grid.height());
        let wide_characters = self.grid.wide_characters();
        write_text_with(
            size,
            position,
            text,
            wide_characters,
            &paint.into(),
            |cell_position, repaint| {
                let existing = self.get(cell_position).copied();
                existing.is_some_and(|existing| self.set(cell_position, repaint(existing)))
            },
        )
    }

    /// Changes the size to `width` by `height`, keeping the top-left corner. Cells outside the new
    /// size are dropped and new cells get `fill`. Any size up to [`MAXIMUM_GRID_CELLS`] cells is
    /// accepted, including 0; a bigger one is shrunk to fit (the width first, then the height) with
    /// a warning. Every cell is redrawn. Use [`try_resize`](Self::try_resize) to get an error
    /// instead.
    pub fn resize(&mut self, width: u32, height: u32, fill: Cell) {
        self.resize_shifted(width, height, IVec2::ZERO, fill);
    }

    /// Like [`resize`](Self::resize), but the old cell at `x`, `y` moves to `x + shift.x`,
    /// `y + shift.y` in the new size: a positive `x` moves contents right, a positive `y` down.
    /// Moved cells outside the new size are dropped, and new cells get `fill`. Growing by 2
    /// columns at the left uses `shift` `IVec2::new(2, 0)`. Every cell is redrawn. A size over
    /// [`MAXIMUM_GRID_CELLS`] is shrunk with a warning, as for `resize`.
    pub fn resize_shifted(&mut self, width: u32, height: u32, shift: IVec2, fill: Cell) {
        self.grid.resize_shifted(width, height, shift, fill);
        self.dirty_cells.mark_all();
    }

    /// Like [`resize`](Self::resize), but refuses a size of more than [`MAXIMUM_GRID_CELLS`] cells
    /// and leaves the grid as it was.
    ///
    /// # Errors
    /// Returns [`GridError::TooLarge`] with the asked-for size when it holds too many cells.
    pub fn try_resize(&mut self, width: u32, height: u32, fill: Cell) -> Result<(), GridError> {
        check_grid_size(width, height)?;
        self.resize(width, height, fill);
        Ok(())
    }

    /// Like [`resize_shifted`](Self::resize_shifted), but refuses a size of more than
    /// [`MAXIMUM_GRID_CELLS`] cells and leaves the grid as it was.
    ///
    /// # Errors
    /// Returns [`GridError::TooLarge`] with the asked-for size when it holds too many cells.
    pub fn try_resize_shifted(
        &mut self,
        width: u32,
        height: u32,
        shift: IVec2,
        fill: Cell,
    ) -> Result<(), GridError> {
        check_grid_size(width, height)?;
        self.resize_shifted(width, height, shift, fill);
        Ok(())
    }

    /// Whether wide characters take two cells on this grid. The text writers use it to count
    /// columns.
    pub fn wide_characters(&self) -> WideCharacters {
        self.grid.wide_characters()
    }
}

#[cfg(test)]
mod tests {
    use bevy::ecs::system::RunSystemOnce;

    use super::*;
    use crate::terminal::draw::DrawTarget;

    #[test]
    fn the_transparent_cell_is_a_space_with_no_background() {
        assert_eq!(Cell::TRANSPARENT.glyph(), ' ');
        assert_eq!(Cell::TRANSPARENT.background(), Color::NONE);
        assert_eq!(Cell::TRANSPARENT, Cell::new(' ', Color::WHITE, Color::NONE));
    }

    fn marked_cell(glyph: char) -> Cell {
        Cell::new(glyph, Color::WHITE, Color::BLACK)
    }

    #[test]
    fn the_area_of_a_grid_is_its_whole_size_from_the_corner() {
        let grid = TerminalGrid::new(7, 3, Cell::default());
        assert_eq!(grid.area(), CellRectangle::new(0, 0, 7, 3));
        let empty = TerminalGrid::new(0, 0, Cell::default());
        assert_eq!(empty.area(), CellRectangle::new(0, 0, 0, 0));
    }

    fn spawn_clean_grid(world: &mut World, width: u32, height: u32) -> Entity {
        let grid = TerminalGrid::from(GridCanvas::new(width, height, Cell::default()));
        let entity = world.spawn(grid).id();
        let mut dirty_cells = world
            .get_mut::<DirtyCells>(entity)
            .expect("the require adds DirtyCells");
        dirty_cells.mark_clean();
        entity
    }

    #[test]
    fn cloning_a_serial_or_a_grid_mints_a_new_serial() {
        let original = GridSerial::next();
        let copy = original.clone();
        assert_ne!(original, copy);
        let grid = TerminalGrid::new(2, 2, Cell::default());
        let grid_copy = grid.clone();
        assert_ne!(grid.serial(), grid_copy.serial());
    }

    fn pending_of(world: &World, entity: Entity) -> PendingCells {
        world
            .get::<DirtyCells>(entity)
            .expect("grid has DirtyCells")
            .pending()
            .clone()
    }

    const FILL_GLYPH: char = '.';

    fn fill_cell() -> Cell {
        marked_cell(FILL_GLYPH)
    }

    fn white_on_black() -> CellPaint {
        CellPaint::new(Color::WHITE, Color::BLACK)
    }

    /// A 3 by 2 canvas holding `abc` over `def`.
    fn letter_canvas() -> GridCanvas {
        let mut canvas = GridCanvas::new(3, 2, Cell::default());
        canvas.write_text(IVec2::ZERO, "abc", white_on_black());
        canvas.write_text(IVec2::new(0, 1), "def", white_on_black());
        canvas
    }

    fn rows_of(canvas: &GridCanvas) -> Vec<String> {
        (0..canvas.height().cast_signed())
            .map(|y| {
                (0..canvas.width().cast_signed())
                    .map(|x| canvas.get(IVec2::new(x, y)).map_or('?', |cell| cell.glyph))
                    .collect()
            })
            .collect()
    }

    #[test]
    fn growing_keeps_the_top_left_and_fills_the_rest() {
        let mut canvas = letter_canvas();
        canvas.resize(4, 3, fill_cell());
        assert_eq!(rows_of(&canvas), ["abc.", "def.", "...."]);
        assert!(TerminalGrid::from(canvas).is_consistent());
    }

    #[test]
    fn shrinking_drops_the_outer_cells() {
        let mut canvas = letter_canvas();
        canvas.resize(2, 1, fill_cell());
        assert_eq!(rows_of(&canvas), ["ab"]);
    }

    #[test]
    fn resizing_to_zero_leaves_an_empty_consistent_grid() {
        for (width, height) in [(0, 0), (0, 3), (3, 0)] {
            let mut canvas = letter_canvas();
            canvas.resize(width, height, fill_cell());
            assert_eq!((canvas.width(), canvas.height()), (width, height));
            assert!(TerminalGrid::from(canvas).is_consistent());
        }
        let mut canvas = GridCanvas::new(0, 0, Cell::default());
        canvas.resize(2, 1, fill_cell());
        assert_eq!(rows_of(&canvas), [".."]);
    }

    #[test]
    fn shifting_moves_cells_right_and_down() {
        let mut canvas = letter_canvas();
        canvas.resize_shifted(4, 3, IVec2::new(1, 1), fill_cell());
        assert_eq!(rows_of(&canvas), ["....", ".abc", ".def"]);
    }

    #[test]
    fn negative_shift_moves_cells_left_and_up_and_drops_the_overhang() {
        let mut canvas = letter_canvas();
        canvas.resize_shifted(3, 2, IVec2::new(-1, -1), fill_cell());
        assert_eq!(rows_of(&canvas), ["ef.", "..."]);
    }

    #[test]
    fn shifting_beyond_the_grid_drops_everything() {
        for shift in [
            IVec2::new(3, 0),
            IVec2::new(0, -2),
            IVec2::new(1000, 1000),
            IVec2::MIN,
            IVec2::MAX,
        ] {
            let mut canvas = letter_canvas();
            canvas.resize_shifted(3, 2, shift, fill_cell());
            assert_eq!(rows_of(&canvas), ["...", "..."], "{shift}");
        }
    }

    #[test]
    fn a_size_over_the_maximum_is_clamped_width_first_without_allocating() {
        assert_eq!(MAXIMUM_GRID_CELLS, 4096 * 4096);
        let maximum = UVec2::new(4096, 4096);
        assert_eq!(clamp_grid_size(maximum), maximum);
        let wide = UVec2::new(16_777_216, 1);
        assert_eq!(clamp_grid_size(UVec2::new(u32::MAX, 2)), wide);
        assert_eq!(clamp_grid_size(UVec2::new(u32::MAX, u32::MAX)), wide);
        assert_eq!(
            clamp_grid_size(UVec2::new(8192, 8192)),
            UVec2::new(8192, 2048)
        );
        assert_eq!(
            clamp_grid_size(UVec2::new(5, u32::MAX)),
            UVec2::new(5, 3_355_443)
        );
        // A side over the maximum is cut even when the other side is 0, so no cells are held.
        assert_eq!(
            clamp_grid_size(UVec2::new(0, u32::MAX)),
            UVec2::new(0, 16_777_216)
        );
        assert_eq!(
            clamp_grid_size(UVec2::new(u32::MAX, 0)),
            UVec2::new(16_777_216, 0)
        );
        assert!(check_grid_size(0, u32::MAX).is_err());
        assert!(GridCanvas::try_new(0, u32::MAX, fill_cell()).is_err());
        let mut canvas = GridCanvas::new(0, u32::MAX, fill_cell());
        assert_eq!((canvas.width(), canvas.height()), (0, 16_777_216));
        assert!(canvas.try_resize(u32::MAX, 0, fill_cell()).is_err());
        canvas.resize(u32::MAX, 0, fill_cell());
        assert_eq!((canvas.width(), canvas.height()), (16_777_216, 0));

        let mut warned = bevy::ecs::entity::EntityHashSet::default();
        let entity = Entity::PLACEHOLDER;
        assert!(should_warn_too_large(&mut warned, entity, false));
        assert!(!should_warn_too_large(&mut warned, entity, false));
        assert!(!should_warn_too_large(&mut warned, entity, true));
        assert!(should_warn_too_large(&mut warned, entity, false));
        for size in [UVec2::new(u32::MAX, 2), UVec2::new(4097, 4096)] {
            let clamped = clamp_grid_size(size);
            assert!(u64::from(clamped.x) * u64::from(clamped.y) <= MAXIMUM_GRID_CELLS);
        }
    }

    #[test]
    fn try_new_and_try_resize_refuse_a_size_over_the_maximum() {
        let too_large = GridError::TooLarge {
            size: UVec2::new(u32::MAX, 2),
        };
        assert!(matches!(
            GridCanvas::try_new(u32::MAX, 2, fill_cell()),
            Err(error) if error == too_large
        ));
        assert!(GridCanvas::try_new(4097, 4096, fill_cell()).is_err());
        let ok = GridCanvas::try_new(3, 2, fill_cell()).expect("a small grid is fine");
        assert_eq!((ok.width(), ok.height()), (3, 2));

        let mut canvas = letter_canvas();
        assert_eq!(canvas.try_resize(u32::MAX, 2, fill_cell()), Err(too_large));
        assert_eq!(
            canvas.try_resize_shifted(u32::MAX, 2, IVec2::ONE, fill_cell()),
            Err(too_large)
        );
        assert_eq!(
            rows_of(&canvas),
            ["abc", "def"],
            "a refusal changes nothing"
        );
        assert_eq!(canvas.try_resize(4, 3, fill_cell()), Ok(()));
        assert_eq!(rows_of(&canvas), ["abc.", "def.", "...."]);
        assert_eq!(
            canvas.try_resize_shifted(4, 4, IVec2::new(0, 1), fill_cell()),
            Ok(())
        );
        assert_eq!(rows_of(&canvas), ["....", "abc.", "def.", "...."]);
    }

    #[test]
    fn the_too_large_error_names_the_size_and_the_maximum() {
        let message = GridError::TooLarge {
            size: UVec2::new(5000, 5000),
        }
        .to_string();
        assert!(message.contains("5000 by 5000"), "{message}");
        assert!(message.contains("16777216"), "{message}");
    }

    #[test]
    fn writer_try_resize_refuses_a_size_over_the_maximum_and_leaves_the_grid() {
        let mut world = World::new();
        let entity = spawn_clean_grid(&mut world, 3, 2);
        world
            .run_system_once(|mut writers: Query<GridWriter>| {
                for mut writer in &mut writers {
                    assert!(writer.try_resize(u32::MAX, 2, fill_cell()).is_err());
                    assert!(
                        writer
                            .try_resize_shifted(u32::MAX, 2, IVec2::ZERO, fill_cell())
                            .is_err()
                    );
                    assert_eq!((writer.width(), writer.height()), (3, 2));
                    assert_eq!(writer.try_resize(2, 2, fill_cell()), Ok(()));
                }
            })
            .expect("system runs");
        assert_eq!(pending_of(&world, entity), PendingCells::All);
        let grid = world.get::<TerminalGrid>(entity).expect("grid exists");
        assert_eq!((grid.width(), grid.height()), (2, 2));
    }

    #[test]
    fn writer_resize_marks_every_cell_dirty() {
        let mut world = World::new();
        let entity = spawn_clean_grid(&mut world, 3, 2);
        world
            .run_system_once(|mut writers: Query<GridWriter>| {
                for mut writer in &mut writers {
                    writer.resize(2, 2, fill_cell());
                }
            })
            .expect("system runs");
        assert_eq!(pending_of(&world, entity), PendingCells::All);
        let grid = world.get::<TerminalGrid>(entity).expect("grid exists");
        assert_eq!((grid.width(), grid.height()), (2, 2));
        assert!(grid.is_consistent());
    }

    #[test]
    fn writer_shifted_resize_marks_every_cell_dirty() {
        let mut world = World::new();
        let entity = spawn_clean_grid(&mut world, 3, 2);
        world
            .run_system_once(|mut writers: Query<GridWriter>| {
                for mut writer in &mut writers {
                    writer.resize_shifted(3, 2, IVec2::new(1, 0), fill_cell());
                }
            })
            .expect("system runs");
        assert_eq!(pending_of(&world, entity), PendingCells::All);
        let grid = world.get::<TerminalGrid>(entity).expect("grid exists");
        assert_eq!(
            grid.get(IVec2::ZERO).map(|cell| cell.glyph),
            Some(FILL_GLYPH)
        );
    }

    #[test]
    fn index_is_row_major_from_the_top() {
        let mut grid = TerminalGrid::new(3, 2, Cell::default());
        assert!(grid.set(IVec2::new(2, 1), marked_cell('x')));
        assert_eq!(grid.cells()[5].glyph, 'x');
        assert_eq!(grid.get(IVec2::new(2, 1)).map(|cell| cell.glyph), Some('x'));
        assert!(grid.set(IVec2::ZERO, marked_cell('t')));
        assert_eq!(grid.cells()[0].glyph, 't');
    }

    #[test]
    fn out_of_bounds_is_rejected() {
        let mut grid = TerminalGrid::new(3, 2, Cell::default());
        let outside = [
            IVec2::new(3, 0),
            IVec2::new(0, 2),
            IVec2::new(-1, 0),
            IVec2::new(0, -1),
            IVec2::new(-1, -1),
            IVec2::MIN,
            IVec2::MAX,
            IVec2::new(i32::MIN, 0),
            IVec2::new(0, i32::MAX),
        ];
        for position in outside {
            assert!(!grid.set(position, marked_cell('x')), "{position}");
            assert!(grid.get(position).is_none(), "{position}");
        }
        assert!(grid.cells().iter().all(|cell| cell.glyph == ' '));
    }

    #[test]
    fn constructor_keeps_length_invariant() {
        for (width, height) in [(0, 0), (1, 1), (80, 25), (5, 0)] {
            let grid = TerminalGrid::new(width, height, Cell::default());
            assert_eq!(grid.cells().len(), width as usize * height as usize);
            assert!(grid.is_consistent());
        }
    }

    #[test]
    fn write_text_clips_at_right_edge() {
        let mut grid = TerminalGrid::new(4, 2, Cell::default());
        let written = grid.write_text(IVec2::new(2, 0), "abcd", white_on_black());
        assert_eq!(written, 2);
        assert_eq!(grid.get(IVec2::new(2, 0)).map(|cell| cell.glyph), Some('a'));
        assert_eq!(grid.get(IVec2::new(3, 0)).map(|cell| cell.glyph), Some('b'));
        assert_eq!(grid.get(IVec2::new(0, 1)).map(|cell| cell.glyph), Some(' '));
    }

    #[test]
    fn write_text_below_the_grid_writes_nothing() {
        let mut grid = TerminalGrid::new(4, 2, Cell::default());
        let written = grid.write_text(IVec2::new(0, 2), "abc", white_on_black());
        assert_eq!(written, 0);
        let written = grid.write_text(IVec2::new(0, -1), "abc", white_on_black());
        assert_eq!(written, 0);
    }

    #[test]
    fn write_text_starting_left_of_the_grid_shows_the_tail() {
        let mut grid = TerminalGrid::new(4, 2, Cell::default());
        let written = grid.write_text(IVec2::new(-2, 1), "abcdef", white_on_black());
        assert_eq!(written, 4);
        let row: String = grid.cells()[4..].iter().map(|cell| cell.glyph).collect();
        assert_eq!(row, "cdef");
        let written = grid.write_text(IVec2::new(-3, 0), "abcd", white_on_black());
        assert_eq!(written, 1);
        assert_eq!(grid.cells()[0].glyph, 'd');
    }

    #[test]
    fn write_text_far_outside_the_grid_writes_nothing() {
        let mut grid = TerminalGrid::new(4, 2, Cell::default());
        for position in [
            IVec2::new(i32::MIN, 0),
            IVec2::new(i32::MAX, 0),
            IVec2::new(0, i32::MIN),
            IVec2::new(0, i32::MAX),
            IVec2::MIN,
            IVec2::MAX,
        ] {
            let written = grid.write_text(position, "abc", white_on_black());
            assert_eq!(written, 0, "{position}");
        }
        assert!(grid.cells().iter().all(|cell| cell.glyph == ' '));
    }

    #[test]
    fn write_text_keeps_the_colors_a_paint_does_not_set() {
        let red = Color::srgb(1.0, 0.0, 0.0);
        let blue = Color::srgb(0.0, 0.0, 1.0);
        let owned = Cell::new('.', Color::WHITE, blue).with_tint(GlyphTint::OwnColors);
        let mut grid = TerminalGrid::new(4, 1, owned);
        grid.write_text(IVec2::new(1, 0), "ab", CellPaint::foreground(red));
        let written = grid.get(IVec2::new(1, 0)).copied();
        assert_eq!(written, Some(Cell::new('a', red, blue)));
        assert_eq!(grid.get(IVec2::new(0, 0)).copied(), Some(owned));
    }

    #[test]
    fn write_text_takes_a_cell_paint_a_text_paint_or_a_reference_to_one() {
        let red = Color::srgb(1.0, 0.0, 0.0);
        let mut grid = TerminalGrid::new(6, 1, Cell::default());
        let text_paint = TextPaint::solid(red);
        grid.write_text(IVec2::ZERO, "a", CellPaint::foreground(red));
        grid.write_text(IVec2::new(1, 0), "b", &text_paint);
        grid.write_text(IVec2::new(2, 0), "c", text_paint);
        let foregrounds: Vec<Color> = (0..3)
            .map(|x| {
                grid.get(IVec2::new(x, 0))
                    .map_or(Color::NONE, |cell| cell.foreground)
            })
            .collect();
        assert_eq!(foregrounds, [red, red, red]);
    }

    #[test]
    fn write_text_with_a_foreground_less_paint_keeps_each_foreground() {
        let blue = Color::srgb(0.0, 0.0, 1.0);
        let mut grid = TerminalGrid::new(3, 1, Cell::new('.', Color::WHITE, Color::BLACK));
        grid.write_text(IVec2::ZERO, "ab", CellPaint::background(blue));
        let kept = grid.get(IVec2::ZERO).copied();
        assert_eq!(kept, Some(Cell::new('a', Color::WHITE, blue)));
    }

    #[test]
    fn write_text_inverts_last() {
        let (red, blue) = (Color::srgb(1.0, 0.0, 0.0), Color::srgb(0.0, 0.0, 1.0));
        let mut grid = TerminalGrid::new(2, 1, Cell::default());
        grid.write_text(IVec2::ZERO, "a", CellPaint::new(red, blue).inverted());
        assert_eq!(
            grid.get(IVec2::ZERO).copied(),
            Some(Cell::new('a', blue, red))
        );
    }

    #[test]
    fn canvas_builds_the_same_cells_as_the_equivalent_writes() {
        let mut canvas = GridCanvas::new(4, 2, Cell::default());
        assert!(canvas.set(IVec2::new(0, 1), marked_cell('z')));
        assert!(!canvas.set(IVec2::new(4, 0), marked_cell('q')));
        assert_eq!(
            canvas.write_text(IVec2::new(2, 0), "abcd", white_on_black()),
            2
        );
        let mut expected = TerminalGrid::new(4, 2, Cell::default());
        expected.set(IVec2::new(0, 1), marked_cell('z'));
        expected.write_text(IVec2::new(2, 0), "abcd", white_on_black());
        assert_eq!((canvas.width(), canvas.height()), (4, 2));
        assert_eq!(
            canvas.get(IVec2::new(2, 0)).map(|cell| cell.glyph),
            Some('a')
        );
        let built = TerminalGrid::from(canvas);
        assert_eq!(built.cells(), expected.cells());
        assert!(built.is_consistent());
    }

    #[test]
    fn dirty_cells_start_as_all_then_empty_after_take() {
        let mut dirty_cells = DirtyCells::default();
        assert!(dirty_cells.redraws_everything());
        assert_eq!(dirty_cells.take(), PendingCells::All);
        assert_eq!(dirty_cells.take(), PendingCells::Indices(Vec::new()));
        assert_eq!(dirty_cells.changed_indices(), Some(&[][..]));
    }

    #[test]
    fn recording_a_cell_keeps_its_index() {
        let mut dirty_cells = DirtyCells::default();
        dirty_cells.mark_clean();
        dirty_cells.record(5, 6);
        assert_eq!(dirty_cells.changed_indices(), Some(&[5][..]));
    }

    #[test]
    fn many_recorded_cells_switch_to_all() {
        let mut dirty_cells = DirtyCells::default();
        dirty_cells.mark_clean();
        dirty_cells.record(0, 4);
        dirty_cells.record(1, 4);
        assert_eq!(dirty_cells.pending(), &PendingCells::Indices(vec![0, 1]));
        dirty_cells.record(0, 4);
        assert!(dirty_cells.redraws_everything());
    }

    #[test]
    fn spawning_a_grid_adds_dirty_cells_set_to_all() {
        let mut world = World::new();
        let grid = TerminalGrid::from(GridCanvas::new(3, 2, Cell::default()));
        let entity = world.spawn(grid).id();
        let dirty_cells = world.get::<DirtyCells>(entity).expect("require applied");
        assert!(dirty_cells.redraws_everything());
    }

    #[test]
    fn writer_records_exactly_the_changed_index() {
        let mut world = World::new();
        let entity = spawn_clean_grid(&mut world, 3, 2);
        world
            .run_system_once(|mut writers: Query<GridWriter>| {
                for mut writer in &mut writers {
                    assert!(writer.set(IVec2::new(2, 1), marked_cell('x')));
                }
            })
            .expect("system runs");
        assert_eq!(pending_of(&world, entity), PendingCells::Indices(vec![5]));
        let grid = world.get::<TerminalGrid>(entity).expect("grid exists");
        assert_eq!(grid.get(IVec2::new(2, 1)).map(|cell| cell.glyph), Some('x'));
    }

    fn positions_off_a_three_by_two_grid() -> [IVec2; 8] {
        [
            IVec2::new(3, 0),
            IVec2::new(0, 2),
            IVec2::new(-1, 0),
            IVec2::new(0, -1),
            IVec2::new(i32::MIN, 0),
            IVec2::new(0, i32::MIN),
            IVec2::MIN,
            IVec2::MAX,
        ]
    }

    #[test]
    fn canvas_set_checked_writes_inside_and_reports_outside() {
        let mut canvas = GridCanvas::new(3, 2, Cell::default());
        assert_eq!(
            canvas.set_checked(IVec2::new(2, 1), marked_cell('x')),
            Ok(())
        );
        assert_eq!(
            canvas.get(IVec2::new(2, 1)).map(|cell| cell.glyph),
            Some('x')
        );
        for position in positions_off_a_three_by_two_grid() {
            assert_eq!(
                canvas.set_checked(position, marked_cell('q')),
                Err(GridError::OutsideGrid {
                    position,
                    size: UVec2::new(3, 2)
                }),
                "{position}"
            );
        }
        let written = TerminalGrid::from(canvas);
        assert_eq!(
            written
                .cells()
                .iter()
                .filter(|cell| cell.glyph != ' ')
                .count(),
            1
        );
    }

    #[test]
    fn writer_set_checked_writes_inside_and_reports_outside() {
        let mut world = World::new();
        let entity = spawn_clean_grid(&mut world, 3, 2);
        world
            .run_system_once(|mut writers: Query<GridWriter>| {
                for mut writer in &mut writers {
                    assert_eq!(
                        writer.set_checked(IVec2::new(2, 1), marked_cell('x')),
                        Ok(())
                    );
                    for position in positions_off_a_three_by_two_grid() {
                        assert_eq!(
                            writer.set_checked(position, marked_cell('q')),
                            Err(GridError::OutsideGrid {
                                position,
                                size: UVec2::new(3, 2)
                            }),
                            "{position}"
                        );
                    }
                }
            })
            .expect("system runs");
        assert_eq!(pending_of(&world, entity), PendingCells::Indices(vec![5]));
    }

    #[test]
    fn grid_error_names_the_position_and_the_size() {
        let error = GridError::outside(IVec2::new(-1, 4), 3, 2);
        assert_eq!(
            error.to_string(),
            "cell -1,4 is outside the grid, which is 3 by 2 cells"
        );
    }

    #[test]
    fn writer_records_nothing_for_the_same_value_or_outside_the_grid() {
        let mut world = World::new();
        let entity = spawn_clean_grid(&mut world, 3, 2);
        world
            .run_system_once(|mut writers: Query<GridWriter>| {
                for mut writer in &mut writers {
                    assert!(writer.set(IVec2::new(1, 1), Cell::default()));
                    assert!(!writer.set(IVec2::new(3, 0), marked_cell('x')));
                    assert!(!writer.set(IVec2::new(-1, 0), marked_cell('x')));
                    assert_eq!(
                        writer.write_text(IVec2::new(0, 2), "abc", white_on_black()),
                        0
                    );
                }
            })
            .expect("system runs");
        assert_eq!(
            pending_of(&world, entity),
            PendingCells::Indices(Vec::new())
        );
    }

    #[test]
    fn writer_text_records_each_changed_cell_once() {
        let mut world = World::new();
        let entity = spawn_clean_grid(&mut world, 6, 2);
        world
            .run_system_once(|mut writers: Query<GridWriter>| {
                for mut writer in &mut writers {
                    assert_eq!(
                        writer.write_text(IVec2::new(4, 0), "abc", white_on_black()),
                        2
                    );
                    assert_eq!(writer.width(), 6);
                    assert_eq!(writer.height(), 2);
                    assert_eq!(
                        writer.get(IVec2::new(4, 0)).map(|cell| cell.glyph),
                        Some('a')
                    );
                }
            })
            .expect("system runs");
        assert_eq!(
            pending_of(&world, entity),
            PendingCells::Indices(vec![4, 5])
        );
    }

    const WIDE: char = '漢';
    const RED: Color = Color::srgb(1.0, 0.0, 0.0);
    const BLUE: Color = Color::srgb(0.0, 0.0, 1.0);

    fn wide_cell() -> Cell {
        Cell::new(WIDE, RED, BLUE).with_style(CellStyle::UNDERLINE)
    }

    fn one_row_grid(width: u32) -> TerminalGrid {
        let canvas = GridCanvas::new(width, 1, fill_cell());
        canvas.with_wide_characters(WideCharacters::TwoCells).into()
    }

    fn spawn_clean_wide_grid(world: &mut World, width: u32) -> Entity {
        let entity = spawn_clean_grid(world, width, 1);
        world
            .get_mut::<TerminalGrid>(entity)
            .expect("the grid exists")
            .wide_characters = WideCharacters::TwoCells;
        entity
    }

    fn cell_in(grid: &TerminalGrid, x: i32) -> Cell {
        *grid.get(IVec2::new(x, 0)).expect("the cell is on the grid")
    }

    fn sorted_pending(world: &World, entity: Entity) -> Vec<usize> {
        match pending_of(world, entity) {
            PendingCells::Indices(mut indices) => {
                indices.sort_unstable();
                indices
            }
            PendingCells::All => panic!("expected a list of changed cells"),
        }
    }

    #[test]
    fn a_cell_is_copy_and_stays_small() {
        fn assert_copy<T: Copy>() {}
        assert_copy::<Cell>();
        assert!(size_of::<Cell>() <= 52, "{} bytes", size_of::<Cell>());
    }

    #[test]
    fn a_wide_glyph_writes_a_lead_and_a_continuation() {
        let mut grid = one_row_grid(4);
        assert!(grid.set(IVec2::new(1, 0), wide_cell()));
        let lead = cell_in(&grid, 1);
        assert_eq!((lead.glyph(), lead.width()), (WIDE, CellWidth::WideLead));
        let continuation = cell_in(&grid, 2);
        assert_eq!(continuation.glyph(), ' ');
        assert_eq!(continuation.width(), CellWidth::WideContinuation);
        assert_eq!(continuation.foreground(), RED);
        assert_eq!(continuation.background(), BLUE);
        assert_eq!(continuation.style(), CellStyle::UNDERLINE);
        assert_eq!(cell_in(&grid, 3), fill_cell());
    }

    #[test]
    fn a_wide_glyph_in_the_last_column_stays_single() {
        let mut grid = one_row_grid(4);
        assert!(grid.set(IVec2::new(3, 0), wide_cell()));
        assert_eq!(cell_in(&grid, 3).width(), CellWidth::Single);
        assert_eq!(cell_in(&grid, 3).glyph(), WIDE);
        assert_eq!(cell_in(&grid, 2), fill_cell());
    }

    #[test]
    fn overwriting_the_lead_blanks_the_continuation_and_keeps_its_colors() {
        let mut grid = one_row_grid(4);
        grid.set(IVec2::new(1, 0), wide_cell());
        grid.set(IVec2::new(1, 0), marked_cell('a'));
        assert_eq!(cell_in(&grid, 1).glyph(), 'a');
        let other_half = cell_in(&grid, 2);
        assert_eq!(
            (other_half.glyph(), other_half.width()),
            (' ', CellWidth::Single)
        );
        assert_eq!(other_half.foreground(), RED);
        assert_eq!(other_half.background(), BLUE);
    }

    #[test]
    fn overwriting_the_continuation_blanks_the_lead_and_keeps_its_colors() {
        let mut grid = one_row_grid(4);
        grid.set(IVec2::new(1, 0), wide_cell());
        grid.set(IVec2::new(2, 0), marked_cell('b'));
        let other_half = cell_in(&grid, 1);
        assert_eq!(
            (other_half.glyph(), other_half.width()),
            (' ', CellWidth::Single)
        );
        assert_eq!(other_half.foreground(), RED);
        assert_eq!(cell_in(&grid, 2).glyph(), 'b');
    }

    #[test]
    fn a_wide_pair_written_half_over_another_pair_leaves_no_orphan() {
        let mut grid = one_row_grid(6);
        grid.set(IVec2::new(0, 0), wide_cell());
        grid.set(IVec2::new(2, 0), wide_cell());
        grid.set(IVec2::new(1, 0), wide_cell());
        let widths: Vec<CellWidth> = (0..4).map(|x| cell_in(&grid, x).width()).collect();
        assert_eq!(
            widths,
            [
                CellWidth::Single,
                CellWidth::WideLead,
                CellWidth::WideContinuation,
                CellWidth::Single
            ]
        );
        assert_eq!(cell_in(&grid, 0).glyph(), ' ');
        assert_eq!(cell_in(&grid, 3).glyph(), ' ');
    }

    #[test]
    fn a_width_the_caller_supplies_is_ignored() {
        let mut grid = one_row_grid(4);
        let forged_single = marked_cell('a').with_width(CellWidth::WideLead);
        grid.set(IVec2::new(0, 0), forged_single);
        assert_eq!(cell_in(&grid, 0).width(), CellWidth::Single);
        assert_eq!(cell_in(&grid, 1), fill_cell());
        let forged_wide = wide_cell().with_width(CellWidth::WideContinuation);
        grid.set(IVec2::new(1, 0), forged_wide);
        assert_eq!(cell_in(&grid, 1).width(), CellWidth::WideLead);
    }

    #[test]
    fn writing_the_same_wide_glyph_again_changes_nothing() {
        let mut grid = one_row_grid(4);
        grid.set(IVec2::new(1, 0), wide_cell());
        assert_eq!(
            grid.classify_edit(IVec2::new(1, 0), &wide_cell()),
            CellEdit::Unchanged
        );
    }

    #[test]
    fn the_writer_records_the_lead_and_the_continuation() {
        let mut world = World::new();
        let entity = spawn_clean_wide_grid(&mut world, 8);
        world
            .run_system_once(|mut writers: Query<GridWriter>| {
                for mut writer in &mut writers {
                    assert!(writer.set(IVec2::new(2, 0), wide_cell()));
                }
            })
            .expect("system runs");
        assert_eq!(sorted_pending(&world, entity), [2, 3]);
    }

    #[test]
    fn the_writer_records_the_blanked_other_half() {
        let mut world = World::new();
        let entity = spawn_clean_wide_grid(&mut world, 8);
        world
            .get_mut::<TerminalGrid>(entity)
            .expect("the grid exists")
            .set(IVec2::new(2, 0), wide_cell());
        world
            .get_mut::<DirtyCells>(entity)
            .expect("the require adds DirtyCells")
            .mark_clean();
        world
            .run_system_once(|mut writers: Query<GridWriter>| {
                for mut writer in &mut writers {
                    assert!(writer.set(IVec2::new(3, 0), marked_cell('a')));
                }
            })
            .expect("system runs");
        assert_eq!(sorted_pending(&world, entity), [2, 3]);
    }

    #[test]
    fn the_writer_records_all_four_cells_of_a_wide_glyph_between_two_pairs() {
        let mut world = World::new();
        let entity = spawn_clean_wide_grid(&mut world, 8);
        {
            let mut grid = world
                .get_mut::<TerminalGrid>(entity)
                .expect("the grid exists");
            grid.set(IVec2::new(0, 0), wide_cell());
            grid.set(IVec2::new(2, 0), wide_cell());
        }
        world
            .get_mut::<DirtyCells>(entity)
            .expect("the require adds DirtyCells")
            .mark_clean();
        world
            .run_system_once(|mut writers: Query<GridWriter>| {
                for mut writer in &mut writers {
                    assert!(writer.set(IVec2::new(1, 0), wide_cell()));
                }
            })
            .expect("system runs");
        assert_eq!(sorted_pending(&world, entity), [0, 1, 2, 3]);
        let grid = world.get::<TerminalGrid>(entity).expect("the grid exists");
        assert_eq!(cell_in(grid, 0).width(), CellWidth::Single);
        assert_eq!(cell_in(grid, 3).width(), CellWidth::Single);
    }

    #[test]
    fn a_resize_that_cuts_a_pair_blanks_the_leftover_half() {
        let mut grid = one_row_grid(4);
        grid.set(IVec2::new(1, 0), wide_cell());
        grid.resize_shifted(2, 1, IVec2::ZERO, fill_cell());
        let leftover = cell_in(&grid, 1);
        assert_eq!(
            (leftover.glyph(), leftover.width()),
            (' ', CellWidth::Single)
        );
        assert_eq!(leftover.foreground(), RED);
    }

    #[test]
    fn a_shift_that_drops_a_lead_blanks_its_continuation() {
        let mut grid = one_row_grid(4);
        grid.set(IVec2::new(1, 0), wide_cell());
        grid.resize_shifted(4, 1, IVec2::new(-2, 0), fill_cell());
        let leftover = cell_in(&grid, 0);
        assert_eq!(
            (leftover.glyph(), leftover.width()),
            (' ', CellWidth::Single)
        );
    }

    #[test]
    fn a_resize_that_keeps_a_pair_whole_leaves_it_alone() {
        let mut grid = one_row_grid(4);
        grid.set(IVec2::new(1, 0), wide_cell());
        grid.resize_shifted(6, 1, IVec2::new(1, 0), fill_cell());
        assert_eq!(cell_in(&grid, 2).width(), CellWidth::WideLead);
        assert_eq!(cell_in(&grid, 3).width(), CellWidth::WideContinuation);
    }

    fn wide_canvas(width: u32) -> GridCanvas {
        GridCanvas::new(width, 1, fill_cell()).with_wide_characters(WideCharacters::TwoCells)
    }

    fn canvas_cell(canvas: &GridCanvas, x: i32) -> Cell {
        *canvas
            .get(IVec2::new(x, 0))
            .expect("the cell is on the canvas")
    }

    fn assert_pair_at(canvas: &GridCanvas, x: i32) {
        let lead = canvas_cell(canvas, x);
        let continuation = canvas_cell(canvas, x + 1);
        assert_eq!((lead.glyph(), lead.width()), (WIDE, CellWidth::WideLead));
        assert_eq!(continuation.width(), CellWidth::WideContinuation);
        assert_eq!(continuation.glyph(), ' ');
    }

    #[test]
    fn a_one_cell_grid_stores_a_wide_glyph_as_one_cell_and_leaves_its_neighbor() {
        let mut canvas = GridCanvas::new(4, 1, fill_cell());
        assert_eq!(
            TerminalGrid::from(canvas.clone()).wide_characters(),
            WideCharacters::OneCell
        );
        canvas.set(IVec2::new(2, 0), marked_cell('z'));
        canvas.set(IVec2::new(1, 0), wide_cell());
        assert_eq!(canvas_cell(&canvas, 1).width(), CellWidth::Single);
        assert_eq!(canvas_cell(&canvas, 1).glyph(), WIDE);
        assert_eq!(canvas_cell(&canvas, 2), marked_cell('z'));
        canvas.set(IVec2::new(2, 0), marked_cell('y'));
        assert_eq!(canvas_cell(&canvas, 1).glyph(), WIDE);
    }

    #[test]
    fn a_one_cell_grid_ignores_a_width_the_caller_supplies() {
        let mut canvas = GridCanvas::new(4, 1, fill_cell());
        canvas.set(
            IVec2::new(1, 0),
            marked_cell('a').with_width(CellWidth::WideContinuation),
        );
        assert_eq!(canvas_cell(&canvas, 1).width(), CellWidth::Single);
    }

    fn glyph_and_width(canvas: &GridCanvas, x: i32) -> (char, CellWidth) {
        let cell = canvas_cell(canvas, x);
        (cell.glyph(), cell.width())
    }

    #[test]
    fn writing_wide_text_on_a_two_cell_grid_advances_two_columns_per_character() {
        let mut canvas = wide_canvas(6);
        assert_eq!(canvas.write_text(IVec2::ZERO, "中文", white_on_black()), 4);
        assert_eq!(glyph_and_width(&canvas, 0), ('中', CellWidth::WideLead));
        assert_eq!(
            glyph_and_width(&canvas, 1),
            (' ', CellWidth::WideContinuation)
        );
        assert_eq!(glyph_and_width(&canvas, 2), ('文', CellWidth::WideLead));
        assert_eq!(
            glyph_and_width(&canvas, 3),
            (' ', CellWidth::WideContinuation)
        );
        assert_eq!(canvas_cell(&canvas, 4), fill_cell());
    }

    #[test]
    fn writing_mixed_text_on_a_two_cell_grid_packs_narrow_and_wide_characters() {
        let mut canvas = wide_canvas(6);
        assert_eq!(canvas.write_text(IVec2::ZERO, "a中b", white_on_black()), 4);
        assert_eq!(glyph_and_width(&canvas, 0), ('a', CellWidth::Single));
        assert_eq!(glyph_and_width(&canvas, 1), ('中', CellWidth::WideLead));
        assert_eq!(
            glyph_and_width(&canvas, 2),
            (' ', CellWidth::WideContinuation)
        );
        assert_eq!(glyph_and_width(&canvas, 3), ('b', CellWidth::Single));
    }

    #[test]
    fn writing_wide_text_on_a_one_cell_grid_uses_one_cell_per_character() {
        let mut canvas = GridCanvas::new(6, 1, fill_cell());
        assert_eq!(canvas.write_text(IVec2::ZERO, "a中b", white_on_black()), 3);
        assert_eq!(glyph_and_width(&canvas, 1), ('中', CellWidth::Single));
        assert_eq!(glyph_and_width(&canvas, 2), ('b', CellWidth::Single));
    }

    #[test]
    fn a_wide_character_in_the_last_column_is_one_cell_and_ends_the_write() {
        let mut canvas = wide_canvas(3);
        assert_eq!(
            canvas.write_text(IVec2::ZERO, "ab中文", white_on_black()),
            3
        );
        assert_eq!(glyph_and_width(&canvas, 2), ('中', CellWidth::Single));
    }

    #[test]
    fn a_wide_character_that_starts_left_of_the_grid_is_skipped_whole() {
        let mut canvas = wide_canvas(4);
        canvas.write_text(IVec2::new(-1, 0), "中文", white_on_black());
        assert_eq!(canvas_cell(&canvas, 0), fill_cell());
        assert_eq!(glyph_and_width(&canvas, 1), ('文', CellWidth::WideLead));
    }

    #[test]
    fn writing_the_same_wide_text_again_in_new_colors_recolors_both_halves() {
        let mut canvas = wide_canvas(4);
        canvas.write_text(IVec2::ZERO, "中", CellPaint::new(RED, BLUE));
        canvas.write_text(IVec2::ZERO, "中", CellPaint::new(BLUE, RED));
        assert_pair_at_glyph(&canvas, 0, '中');
        assert_eq!(canvas_cell(&canvas, 1).foreground(), BLUE);
        assert_eq!(canvas_cell(&canvas, 1).background(), RED);
    }

    fn assert_pair_at_glyph(canvas: &GridCanvas, x: i32, glyph: char) {
        assert_eq!(glyph_and_width(canvas, x), (glyph, CellWidth::WideLead));
        assert_eq!(
            glyph_and_width(canvas, x + 1),
            (' ', CellWidth::WideContinuation)
        );
    }

    #[test]
    fn setting_a_read_lead_with_new_colors_recolors_the_continuation() {
        let mut canvas = wide_canvas(4);
        let green = Color::srgb(0.0, 1.0, 0.0);
        canvas.set(IVec2::ZERO, Cell::new('中', RED, BLUE));
        let lead = canvas_cell(&canvas, 0);
        assert_eq!(lead.width(), CellWidth::WideLead);
        canvas.set(
            IVec2::ZERO,
            lead.with_foreground(green).with_background(RED),
        );
        assert_pair_at_glyph(&canvas, 0, '中');
        assert_eq!(canvas_cell(&canvas, 1).foreground(), green);
        assert_eq!(canvas_cell(&canvas, 1).background(), RED);
    }

    #[test]
    fn dimming_from_the_continuation_column_dims_that_half_once() {
        use super::super::draw::{CellRectangle, DrawTarget};

        let mut canvas = wide_canvas(4);
        canvas.set(IVec2::new(1, 0), wide_cell());
        canvas.set(IVec2::new(3, 0), Cell::new('a', RED, BLUE));
        canvas.dim_rectangle(CellRectangle::new(2, 0, 2, 1), 0.5);
        assert_pair_at(&canvas, 1);
        let single = canvas_cell(&canvas, 3);
        assert_eq!(canvas_cell(&canvas, 2).foreground(), single.foreground());
        assert_eq!(canvas_cell(&canvas, 2).background(), single.background());
        assert_ne!(canvas_cell(&canvas, 1).foreground(), single.foreground());
    }

    #[test]
    fn dimming_a_wide_pair_dims_each_half_once_and_keeps_the_pair() {
        use super::super::draw::{CellRectangle, DrawTarget};

        let mut canvas = wide_canvas(8);
        canvas.set(IVec2::new(1, 0), wide_cell());
        canvas.set(IVec2::new(5, 0), Cell::new('a', RED, BLUE));
        canvas.dim_rectangle(CellRectangle::new(0, 0, 8, 1), 0.5);
        assert_pair_at(&canvas, 1);
        let single = canvas_cell(&canvas, 5);
        let lead = canvas_cell(&canvas, 1);
        let continuation = canvas_cell(&canvas, 2);
        assert_ne!(single.background(), BLUE);
        assert_eq!(lead.foreground(), single.foreground());
        assert_eq!(lead.background(), single.background());
        assert_eq!(continuation.foreground(), single.foreground());
        assert_eq!(continuation.background(), single.background());
    }

    #[test]
    fn scrolling_left_or_right_moves_a_wide_pair_whole() {
        use super::super::draw::{CellRectangle, DrawTarget};

        let mut canvas = wide_canvas(8);
        canvas.set(IVec2::new(3, 0), wide_cell());
        canvas.scroll(IVec2::new(-1, 0), fill_cell());
        assert_pair_at(&canvas, 2);
        canvas.scroll(IVec2::new(2, 0), fill_cell());
        assert_pair_at(&canvas, 4);
        canvas.scroll_rectangle(
            CellRectangle::new(0, 0, 8, 1),
            IVec2::new(-3, 0),
            fill_cell(),
        );
        assert_pair_at(&canvas, 1);
        canvas.scroll_rectangle(
            CellRectangle::new(0, 0, 8, 1),
            IVec2::new(1, 0),
            fill_cell(),
        );
        assert_pair_at(&canvas, 2);
        assert_eq!(canvas_cell(&canvas, 0), fill_cell());
        assert_eq!(canvas_cell(&canvas, 4), fill_cell());
    }

    #[test]
    fn recoloring_both_halves_of_a_wide_pair_keeps_the_pair() {
        let mut canvas = wide_canvas(6);
        canvas.set(IVec2::new(1, 0), wide_cell());
        let green = Color::srgb(0.0, 1.0, 0.0);
        for x in 1..=2 {
            let recolored = canvas_cell(&canvas, x).painted(CellPaint::foreground(green));
            assert!(canvas.set(IVec2::new(x, 0), recolored));
        }
        assert_pair_at(&canvas, 1);
        assert_eq!(canvas_cell(&canvas, 1).foreground(), green);
        assert_eq!(canvas_cell(&canvas, 2).foreground(), green);
        assert_eq!(canvas_cell(&canvas, 2).background(), BLUE);
    }

    #[test]
    fn text_written_over_a_continuation_replaces_the_pair() {
        let mut canvas = wide_canvas(6);
        canvas.set(IVec2::new(1, 0), wide_cell());
        canvas.write_text(IVec2::new(2, 0), "a", white_on_black());
        assert_eq!(canvas_cell(&canvas, 2).glyph(), 'a');
        assert_eq!(canvas_cell(&canvas, 2).width(), CellWidth::Single);
        assert_eq!(canvas_cell(&canvas, 1).glyph(), ' ');
        assert_eq!(canvas_cell(&canvas, 1).width(), CellWidth::Single);
    }

    #[test]
    fn erasing_from_the_continuation_column_blanks_the_lead_too() {
        use super::super::draw::{CellRectangle, DrawTarget};

        let mut canvas = wide_canvas(6);
        canvas.set(IVec2::new(1, 0), wide_cell());
        canvas.fill_rectangle(CellRectangle::new(2, 0, 3, 1), ' ', white_on_black());
        assert_eq!(canvas_cell(&canvas, 1).glyph(), ' ');
        for x in 0..6 {
            assert_eq!(
                canvas_cell(&canvas, x).width(),
                CellWidth::Single,
                "column {x}"
            );
        }
    }

    #[test]
    fn the_grid_switch_survives_cloning_and_defaults_to_one_cell() {
        let grid = TerminalGrid::from(wide_canvas(3));
        assert_eq!(grid.clone().wide_characters(), WideCharacters::TwoCells);
        assert_eq!(WideCharacters::default(), WideCharacters::OneCell);
    }

    #[test]
    fn a_cell_saved_before_style_width_and_effect_existed_loads_with_defaults() {
        use bevy::reflect::{
            FromReflect, TypeRegistry,
            serde::{TypedReflectDeserializer, TypedReflectSerializer},
        };
        use serde::de::DeserializeSeed;

        let mut registry = TypeRegistry::default();
        registry.register::<Cell>();
        let original = Cell::new('q', RED, BLUE).with_tint(GlyphTint::OwnColors);
        let full = ron::ser::to_string(&TypedReflectSerializer::new(&original, &registry))
            .expect("the cell serializes");
        let (old_shape, _) = full
            .split_once(",style:")
            .expect("the new fields come after tint");
        let old_text = format!("{old_shape})");
        let registration = registry
            .get(std::any::TypeId::of::<Cell>())
            .expect("the cell is registered");
        let mut deserializer = ron::de::Deserializer::from_str(&old_text).expect("the text is RON");
        let partial = TypedReflectDeserializer::new(registration, &registry)
            .deserialize(&mut deserializer)
            .expect("the old shape deserializes");
        let loaded = Cell::from_reflect(partial.as_ref()).expect("missing fields take defaults");
        assert_eq!(loaded, original);
    }

    fn effect_id() -> CellEffectId {
        CellEffectId::from_index(2).expect("index 2 fits")
    }

    fn effect_cell(glyph: char) -> Cell {
        marked_cell(glyph).with_effect(effect_id())
    }

    /// A 4 by 2 canvas whose effect cell list is already built, so later writes must keep it right.
    fn canvas_with_built_effect_list() -> GridCanvas {
        let canvas = GridCanvas::new(4, 2, Cell::default());
        assert!(canvas.grid.effect_cell_indices().is_empty());
        canvas
    }

    #[test]
    fn the_effect_cell_list_follows_writes_and_overwrites() {
        let mut canvas = canvas_with_built_effect_list();
        canvas.set(IVec2::new(3, 1), effect_cell('a'));
        canvas.set(IVec2::new(1, 0), effect_cell('b'));
        assert_eq!(canvas.grid.effect_cell_indices(), [1, 7]);
        canvas.set(IVec2::new(1, 0), effect_cell('c'));
        assert_eq!(canvas.grid.effect_cell_indices(), [1, 7], "no duplicates");
        canvas.set(IVec2::new(1, 0), marked_cell('d'));
        assert_eq!(canvas.grid.effect_cell_indices(), [7]);
        canvas.write_text(IVec2::new(3, 1), "x", CellPaint::default().without_effect());
        assert!(canvas.grid.effect_cell_indices().is_empty());
        canvas.write_text(
            IVec2::new(0, 0),
            "yz",
            CellPaint::default().with_effect(effect_id()),
        );
        assert_eq!(canvas.grid.effect_cell_indices(), [0, 1]);
    }

    #[test]
    fn a_writer_keeps_the_effect_cell_list_current() {
        let mut world = World::new();
        let entity = spawn_clean_grid(&mut world, 3, 2);
        let grid = world.get::<TerminalGrid>(entity).expect("grid exists");
        assert!(grid.effect_cell_indices().is_empty());
        world
            .run_system_once(|mut writers: Query<GridWriter>| {
                for mut writer in &mut writers {
                    writer.set(IVec2::new(2, 1), effect_cell('x'));
                    writer.set(IVec2::new(0, 0), effect_cell('y'));
                }
            })
            .expect("system runs");
        let grid = world.get::<TerminalGrid>(entity).expect("grid exists");
        assert_eq!(grid.effect_cell_indices(), [0, 5]);
    }

    #[test]
    fn filling_and_scrolling_keep_the_effect_cell_list_right() {
        use crate::terminal::{CellRectangle, DrawTarget};

        let mut canvas = canvas_with_built_effect_list();
        canvas.fill_rectangle(
            CellRectangle::new(0, 0, 2, 1),
            'f',
            CellPaint::default().with_effect(effect_id()),
        );
        assert_eq!(canvas.grid.effect_cell_indices(), [0, 1]);
        canvas.set(IVec2::new(3, 1), effect_cell('e'));
        // Everything moves one column right: the two filled cells follow, and the cell in the last
        // column falls off the grid.
        canvas.scroll(IVec2::new(1, 0), Cell::default());
        assert_eq!(canvas.grid.effect_cell_indices(), [1, 2]);
    }

    #[test]
    fn resizing_rebuilds_the_effect_cell_list_for_the_new_cells() {
        let mut canvas = canvas_with_built_effect_list();
        canvas.set(IVec2::new(3, 1), effect_cell('a'));
        canvas.resize_shifted(5, 2, IVec2::new(1, 0), Cell::default());
        assert_eq!(canvas.grid.effect_cell_indices(), [9]);
        canvas.resize(2, 2, Cell::default());
        assert!(canvas.grid.effect_cell_indices().is_empty());
    }

    #[test]
    fn a_clone_a_loaded_grid_and_a_replacement_each_have_their_own_right_list() {
        use bevy::reflect::FromReflect;

        let mut canvas = canvas_with_built_effect_list();
        canvas.set(IVec2::new(2, 1), effect_cell('a'));
        let mut grid = TerminalGrid::from(canvas);
        assert_eq!(grid.effect_cell_indices(), [6]);
        assert_eq!(grid.clone().effect_cell_indices(), [6]);
        // A savestate load builds the grid from reflected fields; the list is not one of them.
        let loaded = TerminalGrid::from_reflect(&grid).expect("the grid rebuilds from reflection");
        assert_eq!(loaded.effect_cell_indices(), [6]);
        grid = TerminalGrid::from(GridCanvas::new(4, 2, Cell::default()));
        assert!(grid.effect_cell_indices().is_empty());
        let filled = TerminalGrid::new(2, 1, effect_cell('f'));
        assert_eq!(filled.effect_cell_indices(), [0, 1]);
    }

    #[test]
    fn update_changes_one_part_of_a_single_cell_and_reports_the_position() {
        let mut canvas = GridCanvas::new(3, 1, Cell::default());
        canvas.set(IVec2::new(1, 0), wide_cell().with_glyph('a'));
        assert!(canvas.update(IVec2::new(1, 0), |cell| cell.with_foreground(BLUE)));
        let updated = canvas_cell(&canvas, 1);
        assert_eq!(updated.glyph(), 'a');
        assert_eq!(updated.foreground(), BLUE);
        assert_eq!(updated.background(), BLUE);
        assert_eq!(updated.style(), CellStyle::UNDERLINE);
        assert!(!canvas.update(IVec2::new(3, 0), |cell| cell));
        assert!(!canvas.update(IVec2::new(-1, 0), |cell| cell));
    }

    #[test]
    fn update_on_a_lead_changes_both_halves() {
        let mut canvas = wide_canvas(6);
        canvas.set(IVec2::new(1, 0), wide_cell());
        assert!(canvas.update(IVec2::new(1, 0), |cell| {
            cell.with_foreground(Color::WHITE).with_effect(effect_id())
        }));
        assert_pair_at(&canvas, 1);
        for x in [1, 2] {
            assert_eq!(canvas_cell(&canvas, x).foreground(), Color::WHITE);
            assert_eq!(canvas_cell(&canvas, x).effect(), Some(effect_id()));
            assert_eq!(canvas_cell(&canvas, x).style(), CellStyle::UNDERLINE);
        }
        assert_eq!(canvas.grid.effect_cell_indices(), [1, 2]);
    }

    #[test]
    fn update_on_a_continuation_shows_the_closure_the_lead_and_changes_both_halves() {
        let mut canvas = wide_canvas(6);
        canvas.set(IVec2::new(1, 0), wide_cell());
        let mut seen = None;
        assert!(canvas.update(IVec2::new(2, 0), |cell| {
            seen = Some((cell.glyph(), cell.width()));
            cell.with_background(RED)
        }));
        assert_eq!(seen, Some((WIDE, CellWidth::WideLead)));
        assert_pair_at(&canvas, 1);
        assert_eq!(canvas_cell(&canvas, 1).background(), RED);
        assert_eq!(canvas_cell(&canvas, 2).background(), RED);
    }

    #[test]
    fn update_that_narrows_the_glyph_breaks_the_pair_like_a_set_at_the_lead() {
        let mut updated = wide_canvas(6);
        updated.set(IVec2::new(1, 0), wide_cell());
        let mut written = updated.clone();
        updated.update(IVec2::new(2, 0), |cell| cell.with_glyph('a'));
        written.set(IVec2::new(1, 0), wide_cell().with_glyph('a'));
        assert_eq!(updated.grid.cells(), written.grid.cells());
        assert_eq!(canvas_cell(&updated, 1).width(), CellWidth::Single);
        assert_eq!(canvas_cell(&updated, 2).width(), CellWidth::Single);
        assert_eq!(canvas_cell(&updated, 2).glyph(), ' ');
    }

    #[test]
    fn update_that_swaps_in_another_wide_glyph_keeps_one_whole_pair() {
        let mut canvas = wide_canvas(6);
        canvas.set(IVec2::new(1, 0), wide_cell());
        canvas.update(IVec2::new(1, 0), |cell| cell.with_glyph('字'));
        assert_eq!(canvas_cell(&canvas, 1).glyph(), '字');
        assert_eq!(canvas_cell(&canvas, 1).width(), CellWidth::WideLead);
        assert_eq!(canvas_cell(&canvas, 2).width(), CellWidth::WideContinuation);
    }

    #[test]
    fn set_effect_adds_and_removes_an_effect_and_keeps_the_cell_list_right() {
        use crate::terminal::DrawTarget;

        let mut canvas = canvas_with_built_effect_list();
        assert!(canvas.set_effect(IVec2::new(3, 1), Some(effect_id())));
        assert!(canvas.set_effect(IVec2::new(1, 0), Some(effect_id())));
        assert_eq!(canvas.grid.effect_cell_indices(), [1, 7]);
        assert!(canvas.set_effect(IVec2::new(1, 0), None));
        assert_eq!(canvas.grid.effect_cell_indices(), [7]);
        assert!(!canvas.set_effect(IVec2::new(4, 0), Some(effect_id())));
        assert_eq!(canvas.grid.effect_cell_indices(), [7]);
    }

    #[test]
    fn fill_effect_covers_the_part_of_a_shape_inside_the_grid() {
        use crate::terminal::{CenteredShape, DrawTarget};

        let mut canvas = canvas_with_built_effect_list();
        canvas.set(IVec2::new(0, 0), marked_cell('q'));
        let circle = CenteredShape::circle(IVec2::ZERO, 1.0);
        canvas.fill_effect(circle, Some(effect_id()));
        assert_eq!(canvas.grid.effect_cell_indices(), [0, 1, 4, 5]);
        assert_eq!(canvas_cell(&canvas, 0).glyph(), 'q');
        canvas.fill_effect(circle, None);
        assert!(canvas.grid.effect_cell_indices().is_empty());
    }

    #[test]
    fn update_checked_reports_a_position_outside_the_canvas() {
        use crate::terminal::DrawTarget;

        let mut canvas = GridCanvas::new(3, 2, Cell::default());
        assert_eq!(
            canvas.update_checked(IVec2::new(2, 1), |cell| cell.with_foreground(RED)),
            Ok(())
        );
        let outside = || GridError::OutsideGrid {
            position: IVec2::new(3, 0),
            size: UVec2::new(3, 2),
        };
        assert_eq!(
            canvas.update_checked(IVec2::new(3, 0), |cell| cell),
            Err(outside())
        );
        assert_eq!(
            DrawTarget::update_checked(&mut canvas, IVec2::new(3, 0), |cell| cell),
            Err(outside())
        );
    }

    #[test]
    fn a_writer_update_on_half_a_pair_marks_both_halves_for_redraw() {
        let mut world = World::new();
        let entity = world.spawn(TerminalGrid::from(wide_canvas(12))).id();
        world
            .run_system_once(|mut writers: Query<GridWriter>| {
                for mut writer in &mut writers {
                    writer.set(IVec2::new(1, 0), wide_cell());
                }
            })
            .expect("system runs");
        world
            .get_mut::<DirtyCells>(entity)
            .expect("the require adds DirtyCells")
            .mark_clean();
        world
            .run_system_once(|mut writers: Query<GridWriter>| {
                for mut writer in &mut writers {
                    assert!(writer.update(IVec2::new(2, 0), |cell| cell.with_background(RED)));
                    assert!(writer.set_effect(IVec2::new(1, 0), Some(effect_id())));
                }
            })
            .expect("system runs");
        let dirty = world.get::<DirtyCells>(entity).expect("DirtyCells exists");
        assert_eq!(dirty.changed_indices(), Some([1, 2, 1, 2].as_slice()));
        let grid = world.get::<TerminalGrid>(entity).expect("grid exists");
        assert_eq!(grid.effect_cell_indices(), [1, 2]);
    }
}
