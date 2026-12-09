//! Popups: a box of text that sits over a terminal for a moment, such as a tooltip beside a hovered
//! cell or a result message with a drop shadow.
//!
//! A [`Popup`] is a layer of a stack that sizes itself to its text, places itself, draws itself,
//! and (with a lifetime) despawns itself. Its drop shadow is part of its own layer, so no shadow
//! layer has to be set up, and a shadow goes away with its popup while the shadows of other popups
//! stay.

use bevy::{
    camera::visibility::VisibilitySystems,
    ecs::{entity::EntityHashSet, reflect::ReflectComponent, system::SystemParam},
    prelude::*,
};
use bevy_save_state::SaveStateAppExt;

use super::{
    CellPaint, CellRectangle, DrawTarget, DropShadowSides, DropShadowStyle, GridCellSize,
    GridStack, GridWriter, LayerBounds, LineStyle, OverlayLayer, Panel, StyledText,
    StyledTextParser, TerminalGrid, WideCharacters, WrapLayout, WrapRules,
    cell_layout::{CellUnits, refresh_grid_cell_sizes},
    layer_bounds::sync_panel_bounds,
    panel::{follow_panel_rectangles, size_panel_layers},
    shadow::ring_rectangles,
    text_layout::text_cells,
};

/// The width a popup wraps at when the caller gives none, in columns of the popup's own font.
const DEFAULT_MAXIMUM_WIDTH: u32 = 40;

/// The color behind a popup's text.
const BACKGROUND: Color = Color::srgb(0.07, 0.07, 0.12);

/// A box of text that sits over a terminal: a tooltip, a result message, or a notice.
///
/// Spawn it as a layer of a [`Terminal`](super::Terminal) or any other [`GridStack`], with
/// `ChildOf(stack)`. It sizes its rectangle to its text, draws a filled box with the text on it,
/// and by default sits in the middle of the stack's area. The stack's area is the stack's own grid
/// (a terminal's base grid) or else its bottom layer's grid. Spawning it last puts it above the
/// layers already there.
///
/// The text is markup like [`WrappedText`](super::WrappedText), parsed with the game's
/// [`TextStyles`](super::TextStyles); text you did not write goes through
/// [`StyledText::escape`](super::StyledText::escape). It wraps at
/// [`with_maximum_width`](Self::with_maximum_width) columns of the popup's font, and the box is as
/// wide as its longest line. By default the box has no frame, no shadow, and no lifetime. It shows
/// text only: buttons and inputs belong to a widget library.
///
/// ```ignore
/// // A result message with a frame and a shadow that goes away after two seconds.
/// commands.spawn((
///     Popup::new("The fireball hits [red]2[/] goblins for 12 damage.")
///         .with_frame(LineStyle::Single)
///         .with_shadow(DropShadowStyle::new())
///         .with_lifetime_seconds(2.0),
///     Saved,
///     ChildOf(terminal),
/// ));
///
/// // A tooltip that follows the hovered cell: spawn it once, hidden, then update it every frame.
/// commands.spawn((
///     Popup::new("").hidden(),
///     GridFont::SAIKSISTT_8X16,
///     MonsterTooltip,
///     ChildOf(terminal),
/// ));
///
/// fn show_tooltip(
///     map: Single<(Entity, &HoveredCell), With<MapLayer>>,
///     mut tooltip: Single<&mut Popup, With<MonsterTooltip>>,
/// ) {
///     match map.1.cell() {
///         Some(cell) => tooltip.show_beside(map.0, cell, "Goblin"),
///         None => tooltip.hide(),
///     }
/// }
/// ```
///
/// # Font
///
/// The popup uses its own [`GridFont`](super::GridFont) when you add one, else the font of the
/// stack's [`StackCellFont`](super::StackCellFont). Its rectangle counts whole cells of the stack
/// (the stack's unit), so a popup in a finer font is rounded up to a whole stack cell on the right
/// and at the bottom, and the fill covers that rounding.
///
/// # What the library controls
///
/// The popup owns its [`Panel`] rectangle, its grid, and its `Visibility`: [`hide`](Self::hide)
/// hides it and showing it again makes it inherit its parent's visibility. It ignores the pointer
/// (it is an [`OverlayLayer`]). Its lifetime counts the game's virtual time, so it stops while the
/// game is paused.
///
/// A popup anchored with [`beside`](Self::beside) whose layer is despawned logs one warning and
/// stays where it was.
///
/// # Savestates
///
/// Put the `Saved` marker on a popup that a savestate should keep. The component, its anchor
/// (remapped on load), and its age are saved; the drawing is rebuilt. A popup without `Saved`
/// is not kept by a load at all, so its lifetime does not carry over.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component)]
#[require(Panel, OverlayLayer, PopupLayout, PopupAge)]
pub struct Popup {
    text: String,
    maximum_width: u32,
    frame: Option<LineStyle>,
    shadow: Option<DropShadowStyle>,
    lifetime_seconds: Option<f32>,
    #[entities]
    anchor_layer: Option<Entity>,
    anchor_cell: IVec2,
    hidden: bool,
}

impl Popup {
    /// A popup that shows `text`, markup like [`WrappedText`](super::WrappedText), centered in
    /// its stack's area. It wraps at 40 columns of its font, with no frame, no shadow, and no
    /// lifetime.
    ///
    /// ```ignore
    /// commands.spawn((Popup::new("Saved."), ChildOf(terminal)));
    /// ```
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            maximum_width: DEFAULT_MAXIMUM_WIDTH,
            frame: None,
            shadow: None,
            lifetime_seconds: None,
            anchor_layer: None,
            anchor_cell: IVec2::ZERO,
            hidden: false,
        }
    }

    /// This popup wrapping at `columns` columns of its own font, counting the frame when it has
    /// one. A width of 0 counts as 1, and a width wider than the stack's area is cut to the area.
    ///
    /// ```ignore
    /// Popup::new(long_text).with_maximum_width(30)
    /// ```
    #[must_use]
    pub const fn with_maximum_width(mut self, columns: u32) -> Self {
        self.maximum_width = columns;
        self
    }

    /// This popup with a frame of `style` around its text. The frame takes one cell on every side.
    ///
    /// ```ignore
    /// Popup::new("Hello").with_frame(LineStyle::Rounded)
    /// ```
    #[must_use]
    pub const fn with_frame(mut self, style: LineStyle) -> Self {
        self.frame = Some(style);
        self
    }

    /// This popup with a drop shadow of `style`: a ring around its box that is drawn on the
    /// popup's own layer. Thickness, sides, corners, glyph, and paint all apply, and the thickness
    /// counts cells of the popup's own font, the same unit as
    /// [`with_maximum_width`](Self::with_maximum_width). [`DropShadowStyle::new`] is the classic
    /// shadow: one cell on the right and below, see-through black. The popup grows by the
    /// shadow's width on every side that has shadow, and placement keeps that room inside the
    /// stack's area. The shadow belongs to the popup and goes when the popup goes; other popups'
    /// shadows stay. The popup's font must have the style's glyph (the default is a space).
    ///
    /// ```ignore
    /// Popup::new("Hello").with_shadow(DropShadowStyle::new())
    /// Popup::new("Hello").with_shadow(
    ///     DropShadowStyle::new().with_sides(DropShadowSides::LEFT | DropShadowSides::TOP),
    /// )
    /// ```
    #[must_use]
    pub const fn with_shadow(mut self, style: DropShadowStyle) -> Self {
        self.shadow = Some(style);
        self
    }

    /// This popup despawning itself `seconds` of game time after it was spawned. A time that is
    /// negative or not finite counts as 0: the popup goes on the first frame, like
    /// [`CellEffectZone::with_lifetime_seconds`](super::CellEffectZone::with_lifetime_seconds).
    /// The lifetime counts [`Time`] of the `Update` schedule, which is virtual time, so a paused
    /// game keeps the popup. Showing a hidden popup again does not restart it.
    ///
    /// ```ignore
    /// Popup::new("Game saved.").with_lifetime_seconds(2.0)
    /// ```
    #[must_use]
    pub const fn with_lifetime_seconds(mut self, seconds: f32) -> Self {
        self.lifetime_seconds = Some(seconds);
        self
    }

    /// This popup placed next to `cell` of `layer`, with `cell` counted in the cells of that layer
    /// as they are shown on screen (x right, y down from the layer's top-left cell). On a map that
    /// scrolls, pass the screen cell (what [`HoveredCell`](super::HoveredCell) reports), not the
    /// world cell. By default the popup's top-left corner is at the bottom-right corner of
    /// the cell, so it sits to the right of and below it; where that would leave the stack's area,
    /// it flips to the left of or above the cell, and finally stays inside the area. The caller
    /// does no cell math, even when the layer and the popup use different fonts. The layer's own
    /// panel position counts; a layer that scrolls its cells ([`LayerOffset`](super::LayerOffset)
    /// or a map view) is not followed.
    ///
    /// ```ignore
    /// Popup::new("Goblin").beside(map_layer, IVec2::new(12, 5))
    /// ```
    #[must_use]
    pub const fn beside(mut self, layer: Entity, cell: IVec2) -> Self {
        self.anchor_layer = Some(layer);
        self.anchor_cell = cell;
        self
    }

    /// This popup starting hidden: it is kept but not drawn, and no frame of it shows, until
    /// [`show_beside`](Self::show_beside) shows it.
    ///
    /// ```ignore
    /// commands.spawn((Popup::new("").hidden(), MonsterTooltip, ChildOf(terminal)));
    /// ```
    #[must_use]
    pub const fn hidden(mut self) -> Self {
        self.hidden = true;
        self
    }

    /// Moves the popup beside `cell` of `layer` (see [`beside`](Self::beside), including the
    /// screen cell rule), sets its text, and shows it. A tooltip may call it every frame: values
    /// that are already the same are not written, and the text is not parsed or drawn again. Bevy's
    /// change flag on the component is still set by calling through `&mut`, so a
    /// `Changed<Popup>` filter of your own fires every frame.
    ///
    /// ```ignore
    /// tooltip.show_beside(map_layer, hovered_cell, "Goblin");
    /// ```
    pub fn show_beside(&mut self, layer: Entity, cell: IVec2, text: impl Into<String>) {
        if self.anchor_layer != Some(layer) {
            self.anchor_layer = Some(layer);
        }
        if self.anchor_cell != cell {
            self.anchor_cell = cell;
        }
        self.set_text(text);
        if self.hidden {
            self.hidden = false;
        }
    }

    /// Hides the popup but keeps it, so [`show_beside`](Self::show_beside) can show it again. A
    /// popup that is already hidden is not written, but Bevy's change flag is still set by calling
    /// through `&mut`.
    ///
    /// ```ignore
    /// tooltip.hide();
    /// ```
    pub fn hide(&mut self) {
        if !self.hidden {
            self.hidden = true;
        }
    }

    /// Replaces the text (markup). The same text is not written, and is not parsed or drawn again,
    /// but Bevy's change flag is still set by calling through `&mut`.
    ///
    /// ```ignore
    /// popup.set_text("[green]Done[/]");
    /// ```
    pub fn set_text(&mut self, text: impl Into<String>) {
        let text = text.into();
        if self.text != text {
            self.text = text;
        }
    }

    /// The text, as the markup it was given.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Whether the popup is hidden.
    #[must_use]
    pub const fn is_hidden(&self) -> bool {
        self.hidden
    }
}

/// How long a popup has lived, in game seconds, so a savestate resumes its lifetime.
#[derive(Component, Reflect, Clone, Copy, Debug, Default, PartialEq)]
#[reflect(Component, Default)]
struct PopupAge {
    elapsed_seconds: f32,
}

/// What a popup's text was last wrapped for.
#[derive(Clone, Debug, PartialEq, Eq)]
struct LayoutKey {
    text: String,
    wrap_width: u32,
}

/// Where everything of a popup lies on its own grid, in cells of its font.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct PopupGeometry {
    /// The box with its frame, without the shadow.
    content_size: UVec2,
    /// The corner of the box on the popup's grid: the shadow's width on the left and at the top.
    content_origin: IVec2,
    /// The shadow's width on the right and at the bottom.
    shadow_after: UVec2,
    shadow: Option<DropShadowStyle>,
    frame: Option<LineStyle>,
}

/// What a popup derives from its data: the parsed and wrapped text, the geometry, and what was
/// drawn. Savestates rebuild it.
#[derive(Component, Debug, Default)]
struct PopupLayout {
    key: Option<LayoutKey>,
    styled: StyledText,
    layout: WrapLayout,
    geometry: PopupGeometry,
    needs_draw: bool,
    drawn_grid_size: Option<UVec2>,
}

/// The size of the area a stack offers, found from its own grid or else its bottom layer's.
#[derive(SystemParam)]
struct StackAreas<'w, 's> {
    grids: Query<'w, 's, (&'static TerminalGrid, &'static GridCellSize), Without<Popup>>,
    stacks: Query<'w, 's, &'static Children, With<GridStack>>,
}

impl StackAreas<'_, '_> {
    fn is_stack(&self, entity: Entity) -> bool {
        self.stacks.contains(entity)
    }

    /// The area's size in pixels, or `None` while no grid with a loaded font is there.
    fn pixels(&self, stack: Entity) -> Option<UVec2> {
        let grid_entity = if self.grids.contains(stack) {
            stack
        } else {
            self.stacks
                .get(stack)
                .ok()?
                .iter()
                .find(|&child| self.grids.contains(child))?
        };
        let (grid, cell_size) = self.grids.get(grid_entity).ok()?;
        let cell_size = cell_size.get()?;
        Some(UVec2::new(
            grid.width() * cell_size.x,
            grid.height() * cell_size.y,
        ))
    }
}

/// The wrap width of the text in columns: the maximum width less the frame, cut to the area.
fn wrap_width_for(maximum_width: u32, has_frame: bool, area_columns: Option<u32>) -> u32 {
    let mut columns = maximum_width.max(1);
    if let Some(area_columns) = area_columns {
        columns = columns.min(area_columns.max(1));
    }
    let frame_columns = if has_frame { 2 } else { 0 };
    columns.saturating_sub(frame_columns).max(1)
}

/// The size of a laid-out text in cells: its widest line and its line count.
fn measure(layout: &WrapLayout) -> UVec2 {
    let wide_characters = layout.wide_characters();
    let text = layout.text();
    let width = layout
        .lines()
        .map(|line| {
            // The layout made these offsets from this text, so they are always valid.
            let content = text.get(line.start..line.end).unwrap_or_default();
            let cells = text_cells(content, wide_characters) + usize::from(line.hyphenated);
            let indent = u32::try_from(line.start_column).unwrap_or(0);
            u32::try_from(cells)
                .unwrap_or(u32::MAX)
                .saturating_add(indent)
        })
        .max()
        .unwrap_or(0);
    let height = u32::try_from(layout.line_count()).unwrap_or(u32::MAX);
    UVec2::new(width, height)
}

/// Wraps `text` at `wrap_width`, then wraps it again at the width of its longest line. The lines
/// stay the same, but the layout then ends where the widest line ends, so drawing it fills no cell
/// beyond the box (a layout fills the rest of each line's width).
fn lay_out_tightly(
    layout: &mut WrapLayout,
    text: &str,
    wrap_width: u32,
    wide_characters: WideCharacters,
) {
    let rules = WrapRules::width(wrap_width).with_wide_characters(wide_characters);
    layout.lay_out(text, &rules);
    let widest = measure(layout).x;
    if widest > 0 && widest < wrap_width {
        let tight = WrapRules::width(widest).with_wide_characters(wide_characters);
        layout.lay_out(text, &tight);
    }
}

/// How far a shadow of `style` reaches before the box (left, top) and after it (right, bottom), in
/// cells. A side that has no shadow reaches 0, and so does a thickness of 0.
fn shadow_extents(style: DropShadowStyle) -> (UVec2, UVec2) {
    let reach = |side| {
        if style.sides().contains(side) {
            style.thickness()
        } else {
            0
        }
    };
    (
        UVec2::new(reach(DropShadowSides::LEFT), reach(DropShadowSides::TOP)),
        UVec2::new(
            reach(DropShadowSides::RIGHT),
            reach(DropShadowSides::BOTTOM),
        ),
    )
}

/// The parts of a popup's drawing from the size of its text.
fn popup_geometry(
    text_size: UVec2,
    frame: Option<LineStyle>,
    shadow: Option<DropShadowStyle>,
) -> PopupGeometry {
    let frame_cells = if frame.is_some() {
        UVec2::splat(2)
    } else {
        UVec2::ZERO
    };
    let (shadow_before, shadow_after) = shadow.map_or((UVec2::ZERO, UVec2::ZERO), shadow_extents);
    PopupGeometry {
        content_size: text_size + frame_cells,
        content_origin: shadow_before.as_ivec2(),
        shadow_after,
        shadow,
        frame,
    }
}

/// How many whole stack cells the box and its shadow cover, rounded up.
fn covered_stack_cells(geometry: &PopupGeometry, unit: UVec2, cell_size: UVec2) -> UVec2 {
    let unit = unit.max(UVec2::ONE);
    let cells = geometry.content_size + geometry.content_origin.as_uvec2() + geometry.shadow_after;
    (cells * cell_size + unit - UVec2::ONE) / unit
}

/// Rounds `numerator / denominator` up; the denominator is above 0.
fn ceil_division(numerator: IVec2, denominator: IVec2) -> IVec2 {
    -(-numerator).div_euclid(denominator)
}

/// Where a popup of `size` stack cells goes beside the cell whose top-left corner is at
/// `cell_corner` pixels, and that is `cell_size` pixels big: right of and below it, flipped left
/// or up where that leaves the `area` (in stack cells), and held inside the area at the end.
fn place_beside(
    cell_corner: IVec2,
    cell_size: UVec2,
    size: UVec2,
    area: Option<UVec2>,
    unit: UVec2,
) -> IVec2 {
    let unit = unit.as_ivec2().max(IVec2::ONE);
    let size = size.as_ivec2();
    let after = ceil_division(cell_corner + cell_size.as_ivec2(), unit);
    let Some(area) = area else {
        return after;
    };
    let before = cell_corner.div_euclid(unit) - size;
    let area = area.as_ivec2();
    let flipped = IVec2::new(
        if after.x + size.x <= area.x {
            after.x
        } else {
            before.x
        },
        if after.y + size.y <= area.y {
            after.y
        } else {
            before.y
        },
    );
    flipped.clamp(IVec2::ZERO, (area - size).max(IVec2::ZERO))
}

/// The middle of the area for a popup of `size` stack cells, held at the top-left when it is
/// bigger than the area.
fn centered(size: UVec2, area: Option<UVec2>) -> IVec2 {
    area.map_or(IVec2::ZERO, |area| {
        ((area.as_ivec2() - size.as_ivec2()) / 2).max(IVec2::ZERO)
    })
}

/// Draws the popup on its own grid: a clear layer, the shadow ring around the box (with the
/// drawing of [`DropShadowStyle`]), the filled box with its text, and the frame.
fn paint_popup(
    target: &mut impl DrawTarget,
    geometry: &PopupGeometry,
    styled: &StyledText,
    layout: &WrapLayout,
) {
    let area = target.area();
    target.fill_rectangle(area, ' ', CellPaint::new(Color::WHITE, Color::NONE));
    let content =
        CellRectangle::from_position_and_size(geometry.content_origin, geometry.content_size);
    if let Some(style) = geometry.shadow {
        for part in ring_rectangles(content, style) {
            target.fill_rectangle(part, style.glyph(), style.paint());
        }
    }
    let body = CellPaint::new(Color::WHITE, BACKGROUND);
    target.fill_rectangle(content, ' ', body);
    let frame_inset = i32::from(geometry.frame.is_some());
    let text_corner = content.position() + IVec2::splat(frame_inset);
    target.write_wrapped_text(text_corner, layout, styled.paint(body));
    if let Some(style) = geometry.frame {
        target.draw_box(content, style, CellPaint::foreground(Color::WHITE));
    }
}

/// What the planning system reads and writes on a popup.
type PopupPlanData = (
    Entity,
    &'static Popup,
    &'static mut PopupLayout,
    &'static mut Panel,
    &'static GridCellSize,
    &'static TerminalGrid,
    Option<&'static ChildOf>,
);

/// Parses and wraps the popup's text again when the text, the wrap width, or the styles changed.
fn refresh_text_layout(
    layout: &mut PopupLayout,
    parser: &mut StyledTextParser,
    popup: &Popup,
    wrap_width: u32,
    grid: &TerminalGrid,
    restyled: bool,
) {
    let same_key = layout
        .key
        .as_ref()
        .is_some_and(|key| key.text == popup.text && key.wrap_width == wrap_width);
    if same_key && !restyled {
        return;
    }
    layout.styled = parser.parse(&popup.text);
    let PopupLayout {
        styled,
        layout: wrapped,
        ..
    } = layout;
    lay_out_tightly(
        wrapped,
        styled.plain_text(),
        wrap_width,
        grid.wide_characters(),
    );
    layout.key = Some(LayoutKey {
        text: popup.text.clone(),
        wrap_width,
    });
    layout.needs_draw = true;
}

/// The layers a popup can be placed beside: their cell size and their rectangle (a Panel's, or
/// else their bounds). Popups are left out, so a popup is never anchored to another popup.
type AnchorLayers<'world, 'state> = Query<
    'world,
    'state,
    (
        &'static GridCellSize,
        Option<&'static Panel>,
        Option<&'static LayerBounds>,
    ),
    (With<TerminalGrid>, Without<Popup>),
>;

/// Sizes every popup's rectangle to its text and shadow, and places it: beside its anchor cell, or
/// else in the middle of the stack's area. Only a rectangle that differs is written.
///
/// A popup whose font or stack's cell size is not known yet is left alone until it is, which is
/// normal while fonts load.
fn plan_popups(
    mut popups: Query<PopupPlanData>,
    mut parser: StyledTextParser,
    units: CellUnits,
    areas: StackAreas,
    anchors: AnchorLayers,
    mut missing_anchor_warned: Local<EntityHashSet>,
    mut outside_stack_warned: Local<EntityHashSet>,
) {
    let restyled = parser.styles_changed();
    missing_anchor_warned.retain(|&popup| popups.contains(popup));
    outside_stack_warned.retain(|&popup| popups.contains(popup));
    for (entity, popup, mut layout, mut panel, cell_size, grid, parent) in &mut popups {
        let Some(stack) = parent
            .map(ChildOf::parent)
            .filter(|&parent| areas.is_stack(parent))
        else {
            if outside_stack_warned.insert(entity) {
                warn!("Popup {entity} is not a child of a GridStack, so it is not placed");
            }
            continue;
        };
        outside_stack_warned.remove(&entity);
        let (Some(cell_size), Some(unit)) = (cell_size.get(), units.stack_unit(stack)) else {
            continue;
        };
        let area_pixels = areas.pixels(stack);
        let area_columns = area_pixels.map(|pixels| pixels.x / cell_size.x.max(1));
        let wrap_width = wrap_width_for(popup.maximum_width, popup.frame.is_some(), area_columns);
        refresh_text_layout(&mut layout, &mut parser, popup, wrap_width, grid, restyled);
        let geometry = popup_geometry(measure(&layout.layout), popup.frame, popup.shadow);
        if layout.geometry != geometry {
            layout.geometry = geometry;
            layout.needs_draw = true;
        }
        let size = covered_stack_cells(&geometry, unit, cell_size);
        let area = area_pixels.map(|pixels| pixels / unit.max(UVec2::ONE));
        let origin = match popup.anchor_layer {
            None => centered(size, area),
            Some(anchor) => match anchors.get(anchor) {
                Ok((anchor_cell_size, anchor_panel, bounds)) => {
                    missing_anchor_warned.remove(&entity);
                    let Some(anchor_cell_size) = anchor_cell_size.get() else {
                        continue;
                    };
                    // A panel's own rectangle is current this frame; its bounds follow it later.
                    let layer_rectangle = anchor_panel
                        .map(Panel::rectangle)
                        .or_else(|| bounds.map(LayerBounds::rectangle));
                    let layer_corner = layer_rectangle.map_or(IVec2::ZERO, |rectangle| {
                        rectangle.position() * unit.as_ivec2()
                    });
                    let cell_corner =
                        layer_corner + popup.anchor_cell * anchor_cell_size.as_ivec2();
                    place_beside(cell_corner, anchor_cell_size, size, area, unit)
                }
                Err(_) => {
                    if missing_anchor_warned.insert(entity) {
                        warn!(
                            "Popup {entity} is placed beside layer {anchor}, which no longer \
                             exists, so it stays where it was"
                        );
                    }
                    continue;
                }
            },
        };
        let rectangle = CellRectangle::from_position_and_size(origin, size);
        if panel.rectangle() != rectangle {
            panel.set_rectangle(rectangle);
        }
    }
}

/// Draws each popup on its grid when something that shows changed, or when the grid was resized
/// (which clears it).
fn draw_popups(mut popups: Query<(&mut PopupLayout, GridWriter)>) {
    for (mut layout, mut writer) in &mut popups {
        // A popup that has not been planned yet has nothing to draw.
        if layout.key.is_none() {
            continue;
        }
        let grid_size = UVec2::new(writer.width(), writer.height());
        if !layout.needs_draw && layout.drawn_grid_size == Some(grid_size) {
            continue;
        }
        layout.needs_draw = false;
        layout.drawn_grid_size = Some(grid_size);
        paint_popup(
            &mut writer,
            &layout.geometry,
            &layout.styled,
            &layout.layout,
        );
    }
}

/// Hides the popups that are hidden and shows the others, when a popup changed.
fn apply_popup_visibility(mut popups: Query<(&Popup, &mut Visibility), Changed<Popup>>) {
    for (popup, mut visibility) in &mut popups {
        let wanted = if popup.hidden {
            Visibility::Hidden
        } else {
            Visibility::Inherited
        };
        if *visibility != wanted {
            *visibility = wanted;
        }
    }
}

/// Counts the age of every popup that has a lifetime in game time, and despawns the ones that
/// reached it.
fn expire_popups(
    time: Res<Time>,
    mut popups: Query<(Entity, &Popup, &mut PopupAge)>,
    mut commands: Commands,
) {
    let delta_seconds = if time.delta_secs().is_finite() {
        time.delta_secs().max(0.0)
    } else {
        0.0
    };
    for (entity, popup, mut age) in &mut popups {
        let Some(lifetime_seconds) = popup.lifetime_seconds else {
            continue;
        };
        age.elapsed_seconds += delta_seconds;
        let usable_lifetime = if lifetime_seconds.is_finite() {
            lifetime_seconds.max(0.0)
        } else {
            0.0
        };
        if age.elapsed_seconds >= usable_lifetime {
            commands.entity(entity).despawn();
        }
    }
}

/// Saves [`Popup`] and its age, and registers the systems that size, place, draw, and expire
/// popups. The planning runs before the panel systems of the same frame, so the new rectangle is
/// applied at once; the drawing runs after them.
pub(super) fn add_popup_support(app: &mut App) {
    app.register_saved_component::<Popup>()
        .register_saved_component::<PopupAge>()
        .register_rebuilt_component::<PopupLayout>()
        .add_systems(Update, expire_popups)
        .add_systems(
            PostUpdate,
            (
                apply_popup_visibility.before(VisibilitySystems::VisibilityPropagate),
                plan_popups
                    .after(refresh_grid_cell_sizes)
                    .after(sync_panel_bounds)
                    .before(follow_panel_rectangles)
                    .before(size_panel_layers),
                draw_popups.after(plan_popups).after(size_panel_layers),
            ),
        );
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use bevy::time::{TimePlugin, TimeUpdateStrategy};
    use bevy_save_state::{Saved, load_from_string, save_to_string};

    use super::*;
    use crate::terminal::{
        Cell, CellEffectRegistry, CellEffects, GlyphFonts, GridCanvas, GridFont, StackCellFont,
        Terminal, TextStyles, cell_layout::add_cell_layout_systems, panel::add_panel_systems,
        stack::add_stack_systems,
    };

    const WIDE: GridFont = GridFont::SAIKSISTT_16X16;
    const HALF: GridFont = GridFont::SAIKSISTT_8X16;
    const UNIT: UVec2 = UVec2::new(16, 16);
    /// The background of the default shadow style.
    const SHADOW_BACKGROUND: Color = Color::srgba(0.0, 0.0, 0.0, 0.5);

    #[test]
    fn a_popup_wraps_at_its_maximum_width_less_the_frame_and_inside_the_area() {
        assert_eq!(wrap_width_for(40, false, None), 40);
        assert_eq!(wrap_width_for(40, true, None), 38);
        assert_eq!(wrap_width_for(40, false, Some(30)), 30);
        assert_eq!(wrap_width_for(40, true, Some(30)), 28);
        assert_eq!(wrap_width_for(0, false, Some(30)), 1);
        assert_eq!(wrap_width_for(2, true, None), 1);
        assert_eq!(wrap_width_for(10, false, Some(0)), 1);
    }

    #[test]
    fn a_laid_out_text_measures_its_widest_line_and_its_line_count() {
        let mut layout = WrapLayout::default();
        layout.lay_out("aaa bbb ccc", &WrapRules::width(7));
        assert_eq!(measure(&layout), UVec2::new(7, 2));
        layout.lay_out("aaa bbb ccc", &WrapRules::width(3));
        assert_eq!(measure(&layout), UVec2::new(3, 3));
        layout.lay_out("ab\nabcd", &WrapRules::width(20));
        assert_eq!(measure(&layout), UVec2::new(4, 2));
        layout.lay_out("", &WrapRules::width(20));
        assert_eq!(measure(&layout), UVec2::ZERO);
    }

    #[test]
    fn a_shadow_reaches_only_the_sides_it_has_by_its_thickness() {
        let default = DropShadowStyle::new();
        assert_eq!(shadow_extents(default), (UVec2::ZERO, UVec2::ONE));
        let thick = default.with_thickness(2).with_sides(DropShadowSides::ALL);
        assert_eq!(shadow_extents(thick), (UVec2::splat(2), UVec2::splat(2)));
        let top_left = default.with_sides(DropShadowSides::LEFT | DropShadowSides::TOP);
        assert_eq!(shadow_extents(top_left), (UVec2::ONE, UVec2::ZERO));
        assert_eq!(
            shadow_extents(default.with_thickness(0)),
            (UVec2::ZERO, UVec2::ZERO)
        );
    }

    #[test]
    fn the_covered_cells_include_the_shadow_and_round_up_to_stack_cells() {
        let half = UVec2::new(8, 16);
        let plain = popup_geometry(UVec2::new(5, 1), None, None);
        assert_eq!(covered_stack_cells(&plain, UNIT, half), UVec2::new(3, 1));
        let framed = popup_geometry(
            UVec2::new(5, 1),
            Some(LineStyle::Single),
            Some(DropShadowStyle::new()),
        );
        assert_eq!(framed.content_size, UVec2::new(7, 3));
        assert_eq!(framed.content_origin, IVec2::ZERO);
        // 7 + 1 columns of 8 pixels and 3 + 1 rows of 16 pixels.
        assert_eq!(covered_stack_cells(&framed, UNIT, half), UVec2::new(4, 4));
        let up_left = popup_geometry(
            UVec2::new(4, 2),
            None,
            Some(DropShadowStyle::new().with_sides(DropShadowSides::LEFT | DropShadowSides::TOP)),
        );
        assert_eq!(up_left.content_origin, IVec2::ONE);
        assert_eq!(covered_stack_cells(&up_left, UNIT, UNIT), UVec2::new(5, 3));
    }

    #[test]
    fn beside_a_cell_goes_right_and_below_and_flips_at_every_edge() {
        let area = Some(UVec2::new(20, 10));
        let size = UVec2::new(3, 2);
        // The cell at 4, 3 of a layer of 16 pixel cells that starts at the stack's corner.
        let corner = IVec2::new(64, 48);
        assert_eq!(
            place_beside(corner, UNIT, size, area, UNIT),
            IVec2::new(5, 4)
        );
        // Not enough room on the right: left of the cell.
        let corner = IVec2::new(18 * 16, 48);
        assert_eq!(
            place_beside(corner, UNIT, size, area, UNIT),
            IVec2::new(15, 4)
        );
        // Not enough room below: above the cell.
        let corner = IVec2::new(64, 9 * 16);
        assert_eq!(
            place_beside(corner, UNIT, size, area, UNIT),
            IVec2::new(5, 7)
        );
        // Both at once: left of and above.
        let corner = IVec2::new(19 * 16, 9 * 16);
        assert_eq!(
            place_beside(corner, UNIT, size, area, UNIT),
            IVec2::new(16, 7)
        );
        // Left edge and top edge: the flip would leave the area, so it is held inside.
        let narrow = Some(UVec2::new(4, 3));
        let corner = IVec2::new(16, 16);
        assert_eq!(place_beside(corner, UNIT, size, narrow, UNIT), IVec2::ZERO);
        let tall = Some(UVec2::new(4, 5));
        let corner = IVec2::new(48, 64);
        assert_eq!(
            place_beside(corner, UNIT, size, tall, UNIT),
            IVec2::new(0, 2)
        );
        // Without an area nothing flips.
        let corner = IVec2::new(18 * 16, 9 * 16);
        assert_eq!(
            place_beside(corner, UNIT, size, None, UNIT),
            IVec2::new(19, 10)
        );
    }

    #[test]
    fn beside_a_cell_of_a_finer_font_rounds_away_from_the_cell() {
        // The cell 5, 1 of an 8 by 16 layer: its corner is at 40, 16 and it ends at 48, 32.
        let size = UVec2::new(2, 1);
        let area = Some(UVec2::new(20, 10));
        let after = place_beside(IVec2::new(40, 16), UVec2::new(8, 16), size, area, UNIT);
        assert_eq!(after, IVec2::new(3, 2));
        let on_a_boundary = place_beside(IVec2::new(24, 16), UVec2::new(8, 16), size, area, UNIT);
        // The cell ends at pixel 32, exactly the start of stack cell 2.
        assert_eq!(on_a_boundary, IVec2::new(2, 2));
        let half_cell = place_beside(IVec2::new(32, 16), UVec2::new(8, 16), size, area, UNIT);
        // The cell ends at pixel 40, inside stack cell 2, so the popup starts at cell 3.
        assert_eq!(half_cell, IVec2::new(3, 2));
    }

    #[test]
    fn a_popup_in_the_middle_is_centered_and_held_at_the_corner_when_too_big() {
        let area = Some(UVec2::new(20, 10));
        assert_eq!(centered(UVec2::new(4, 2), area), IVec2::new(8, 4));
        assert_eq!(centered(UVec2::new(3, 1), area), IVec2::new(8, 4));
        assert_eq!(centered(UVec2::new(30, 20), area), IVec2::ZERO);
        assert_eq!(centered(UVec2::new(4, 2), None), IVec2::ZERO);
    }

    fn row_text(canvas: &GridCanvas, row: i32, length: i32) -> String {
        (0..length)
            .map(|column| {
                canvas
                    .get(IVec2::new(column, row))
                    .map_or('?', |cell| cell.glyph())
            })
            .collect()
    }

    fn background_at(canvas: &GridCanvas, x: i32, y: i32) -> Option<Color> {
        canvas.get(IVec2::new(x, y)).map(Cell::background)
    }

    fn laid_out(text: &str, width: u32) -> (StyledText, WrapLayout) {
        let styled = StyledText::plain(text);
        let mut layout = WrapLayout::default();
        lay_out_tightly(
            &mut layout,
            styled.plain_text(),
            width,
            WideCharacters::OneCell,
        );
        (styled, layout)
    }

    #[test]
    fn a_plain_popup_fills_its_box_and_leaves_the_rest_clear() {
        let (styled, layout) = laid_out("hi", 5);
        let geometry = popup_geometry(measure(&layout), None, None);
        let mut canvas = GridCanvas::new(6, 3, Cell::default());
        paint_popup(&mut canvas, &geometry, &styled, &layout);
        assert_eq!(row_text(&canvas, 0, 3), "hi ");
        assert_eq!(background_at(&canvas, 0, 0), Some(BACKGROUND));
        assert_eq!(background_at(&canvas, 1, 0), Some(BACKGROUND));
        assert_eq!(background_at(&canvas, 2, 0), Some(Color::NONE));
        assert_eq!(background_at(&canvas, 0, 1), Some(Color::NONE));
    }

    #[test]
    fn a_framed_popup_draws_its_frame_around_the_text() {
        let (styled, layout) = laid_out("hi", 5);
        let geometry = popup_geometry(measure(&layout), Some(LineStyle::Single), None);
        let mut canvas = GridCanvas::new(6, 4, Cell::default());
        paint_popup(&mut canvas, &geometry, &styled, &layout);
        assert_eq!(row_text(&canvas, 0, 4), "┌──┐");
        assert_eq!(row_text(&canvas, 1, 4), "│hi│");
        assert_eq!(row_text(&canvas, 2, 4), "└──┘");
        assert_eq!(background_at(&canvas, 1, 1), Some(BACKGROUND));
    }

    #[test]
    fn a_default_shadow_falls_right_and_below_like_a_copy_of_the_box() {
        let (styled, layout) = laid_out("hi", 5);
        let geometry = popup_geometry(measure(&layout), None, Some(DropShadowStyle::new()));
        let mut canvas = GridCanvas::new(6, 4, Cell::default());
        paint_popup(&mut canvas, &geometry, &styled, &layout);
        // The box covers columns 0 and 1 of row 0. The notched ring is column 2 (rows 1 only
        // for a one-row box) and row 1 (columns 1 and 2): the corner at 2, 1 included.
        assert_eq!(background_at(&canvas, 1, 0), Some(BACKGROUND));
        assert_eq!(background_at(&canvas, 1, 1), Some(SHADOW_BACKGROUND));
        assert_eq!(background_at(&canvas, 2, 1), Some(SHADOW_BACKGROUND));
        assert_eq!(background_at(&canvas, 2, 0), Some(Color::NONE));
        assert_eq!(background_at(&canvas, 0, 1), Some(Color::NONE));
        assert_eq!(row_text(&canvas, 0, 2), "hi");
    }

    #[test]
    fn a_shadow_on_the_top_and_left_moves_the_box_down_and_right_on_its_grid() {
        let (styled, layout) = laid_out("hi", 5);
        let style = DropShadowStyle::new().with_sides(DropShadowSides::LEFT | DropShadowSides::TOP);
        let geometry = popup_geometry(measure(&layout), None, Some(style));
        let mut canvas = GridCanvas::new(6, 4, Cell::default());
        paint_popup(&mut canvas, &geometry, &styled, &layout);
        // A one-row box is too short for a side wall, so the top wall and the corner remain.
        assert_eq!(background_at(&canvas, 1, 0), Some(SHADOW_BACKGROUND));
        assert_eq!(background_at(&canvas, 0, 0), Some(SHADOW_BACKGROUND));
        assert_eq!(background_at(&canvas, 0, 1), Some(Color::NONE));
        assert_eq!(row_text(&canvas, 1, 3), " hi");
        assert_eq!(background_at(&canvas, 1, 1), Some(BACKGROUND));
        assert_eq!(background_at(&canvas, 2, 2), Some(Color::NONE));
    }

    #[test]
    fn the_shadow_paint_glyph_and_thickness_apply() {
        let (styled, layout) = laid_out("hi", 5);
        let red = Color::srgb(1.0, 0.0, 0.0);
        let style = DropShadowStyle::new()
            .with_thickness(2)
            .with_glyph('\u{2591}')
            .with_paint(CellPaint::new(Color::WHITE, red));
        let geometry = popup_geometry(measure(&layout), None, Some(style));
        let mut canvas = GridCanvas::new(8, 5, Cell::default());
        paint_popup(&mut canvas, &geometry, &styled, &layout);
        // A one-row box is too short for the walls of a notched ring, so only the 2 by 2 corner
        // square at columns 2 and 3, rows 1 and 2 is drawn.
        assert_eq!(background_at(&canvas, 3, 2), Some(red));
        assert_eq!(background_at(&canvas, 2, 1), Some(red));
        assert_eq!(
            canvas.get(IVec2::new(2, 2)).map(Cell::glyph),
            Some('\u{2591}')
        );
        assert_eq!(background_at(&canvas, 4, 2), Some(Color::NONE));
    }

    fn popup_app() -> App {
        let mut app = App::new();
        app.init_resource::<GlyphFonts>()
            .init_resource::<Time>()
            .init_resource::<TextStyles>()
            .init_resource::<CellEffectRegistry>()
            .init_resource::<CellEffects>();
        add_stack_systems(&mut app);
        add_cell_layout_systems(&mut app);
        add_panel_systems(&mut app);
        add_popup_support(&mut app);
        let mut fonts = app.world_mut().resource_mut::<GlyphFonts>();
        fonts.insert_for_test(WIDE, UVec2::new(16, 16));
        fonts.insert_for_test(HALF, UVec2::new(8, 16));
        app
    }

    fn spawn_terminal(app: &mut App) -> Entity {
        app.world_mut()
            .spawn(Terminal::new(UVec2::new(20, 10), WIDE))
            .id()
    }

    fn spawn_map(app: &mut App, terminal: Entity) -> Entity {
        app.world_mut()
            .spawn((
                Panel::new(CellRectangle::new(2, 1, 10, 8)),
                ChildOf(terminal),
            ))
            .id()
    }

    fn settle(app: &mut App) {
        for _ in 0..4 {
            app.update();
        }
    }

    fn rectangle_of(app: &App, popup: Entity) -> Option<CellRectangle> {
        app.world().get::<Panel>(popup).map(Panel::rectangle)
    }

    fn grid_row(app: &App, popup: Entity, row: i32, length: i32) -> String {
        let grid = app
            .world()
            .get::<TerminalGrid>(popup)
            .expect("the popup has a grid");
        (0..length)
            .map(|column| {
                grid.get(IVec2::new(column, row))
                    .map_or('?', |cell| cell.glyph())
            })
            .collect()
    }

    #[test]
    fn a_popup_sizes_to_its_text_and_sits_in_the_middle_of_its_terminal() {
        let mut app = popup_app();
        let terminal = spawn_terminal(&mut app);
        let popup = app
            .world_mut()
            .spawn((Popup::new("hello"), HALF, ChildOf(terminal)))
            .id();
        settle(&mut app);
        // Five columns of 8 pixels are 40 pixels: 3 stack cells wide, 1 high.
        assert_eq!(
            rectangle_of(&app, popup),
            Some(CellRectangle::new(8, 4, 3, 1))
        );
        let grid = app.world().get::<TerminalGrid>(popup).expect("a grid");
        assert_eq!((grid.width(), grid.height()), (6, 1));
        assert_eq!(grid_row(&app, popup, 0, 5), "hello");
    }

    #[test]
    fn a_popup_without_a_font_takes_the_stack_font() {
        let mut app = popup_app();
        let terminal = spawn_terminal(&mut app);
        let popup = app
            .world_mut()
            .spawn((Popup::new("hello"), ChildOf(terminal)))
            .id();
        settle(&mut app);
        assert_eq!(app.world().get::<GridFont>(popup), Some(&WIDE));
        assert_eq!(
            rectangle_of(&app, popup),
            Some(CellRectangle::new(7, 4, 5, 1))
        );
    }

    #[test]
    fn a_popup_wraps_at_its_maximum_width() {
        let mut app = popup_app();
        let terminal = spawn_terminal(&mut app);
        let popup = app
            .world_mut()
            .spawn((
                Popup::new("aaaa bbbb cccc").with_maximum_width(8),
                HALF,
                ChildOf(terminal),
            ))
            .id();
        settle(&mut app);
        // Three lines of 4 columns: 32 pixels is 2 stack cells.
        let rectangle = rectangle_of(&app, popup).expect("a rectangle");
        assert_eq!(rectangle.size(), UVec2::new(2, 3));
        assert_eq!(grid_row(&app, popup, 0, 4), "aaaa");
        assert_eq!(grid_row(&app, popup, 2, 4), "cccc");
    }

    #[test]
    fn a_framed_popup_with_a_shadow_grows_by_both() {
        let mut app = popup_app();
        let terminal = spawn_terminal(&mut app);
        let popup = app
            .world_mut()
            .spawn((
                Popup::new("hi")
                    .with_frame(LineStyle::Single)
                    .with_shadow(DropShadowStyle::new()),
                ChildOf(terminal),
            ))
            .id();
        settle(&mut app);
        // 4 by 3 cells of the box and one more of shadow on the right and at the bottom.
        let rectangle = rectangle_of(&app, popup).expect("a rectangle");
        assert_eq!(rectangle.size(), UVec2::new(5, 4));
        assert_eq!(grid_row(&app, popup, 0, 4), "┌──┐");
        let grid = app.world().get::<TerminalGrid>(popup).expect("a grid");
        assert_eq!(
            grid.get(IVec2::new(4, 3)).map(Cell::background),
            Some(SHADOW_BACKGROUND)
        );
        assert_eq!(
            grid.get(IVec2::new(0, 3)).map(Cell::background),
            Some(Color::NONE)
        );
    }

    #[test]
    fn a_popup_beside_a_cell_is_placed_next_to_it_and_flips_at_the_edge() {
        let mut app = popup_app();
        let terminal = spawn_terminal(&mut app);
        let map = spawn_map(&mut app, terminal);
        let popup = app
            .world_mut()
            .spawn((
                Popup::new("hello").beside(map, IVec2::new(3, 2)),
                HALF,
                ChildOf(terminal),
            ))
            .id();
        settle(&mut app);
        // The map starts at stack cell 2, 1: its cell 3, 2 is at stack cell 5, 3 and ends at
        // 6, 4, where the popup of 3 by 1 starts.
        assert_eq!(
            rectangle_of(&app, popup),
            Some(CellRectangle::new(6, 4, 3, 1))
        );
        // The last map column that the area allows: cell 15 is stack cell 17, ending at 18, and
        // 18 + 3 is more than the 20 columns, so the popup goes left of the cell: 17 - 3.
        app.world_mut()
            .get_mut::<Popup>(popup)
            .expect("the popup")
            .show_beside(map, IVec2::new(15, 2), "hello");
        settle(&mut app);
        assert_eq!(
            rectangle_of(&app, popup),
            Some(CellRectangle::new(14, 4, 3, 1))
        );
    }

    #[test]
    fn a_popup_follows_an_anchor_panel_that_moves_in_the_same_frame() {
        let mut app = popup_app();
        let terminal = spawn_terminal(&mut app);
        let map = spawn_map(&mut app, terminal);
        let popup = app
            .world_mut()
            .spawn((
                Popup::new("hello").beside(map, IVec2::new(3, 2)),
                HALF,
                ChildOf(terminal),
            ))
            .id();
        settle(&mut app);
        assert_eq!(
            rectangle_of(&app, popup),
            Some(CellRectangle::new(6, 4, 3, 1))
        );
        app.world_mut()
            .get_mut::<Panel>(map)
            .expect("the map panel")
            .set_rectangle(CellRectangle::new(4, 1, 10, 8));
        app.update();
        // Two more stack cells to the right, in the very next frame.
        assert_eq!(
            rectangle_of(&app, popup),
            Some(CellRectangle::new(8, 4, 3, 1))
        );
    }

    #[test]
    fn the_flip_counts_the_room_of_the_shadow() {
        let mut app = popup_app();
        let terminal = spawn_terminal(&mut app);
        let map = spawn_map(&mut app, terminal);
        let popup = app
            .world_mut()
            .spawn((
                Popup::new("hello")
                    .with_shadow(DropShadowStyle::new())
                    .beside(map, IVec2::new(14, 2)),
                HALF,
                ChildOf(terminal),
            ))
            .id();
        settle(&mut app);
        // The box is 3 stack cells wide and the shadow adds one 8 pixel column and one row, so
        // the popup covers 3 by 2 cells. Cell 14 ends at stack cell 17: 17 + 3 fits the 20 columns.
        assert_eq!(
            rectangle_of(&app, popup),
            Some(CellRectangle::new(17, 4, 3, 2))
        );
        app.world_mut()
            .get_mut::<Popup>(popup)
            .expect("the popup")
            .show_beside(map, IVec2::new(15, 6), "hello");
        settle(&mut app);
        // Cell 15 ends at 18, which does not fit; cell row 6 ends at 8, and 8 + 2 fits the 10 rows.
        assert_eq!(
            rectangle_of(&app, popup),
            Some(CellRectangle::new(14, 8, 3, 2))
        );
        app.world_mut()
            .get_mut::<Popup>(popup)
            .expect("the popup")
            .show_beside(map, IVec2::new(15, 7), "hello");
        settle(&mut app);
        // Row 7 ends at 9: 9 + 2 is more than 10 rows, so the popup goes above the cell.
        assert_eq!(
            rectangle_of(&app, popup),
            Some(CellRectangle::new(14, 6, 3, 2))
        );
    }

    #[test]
    fn a_hidden_popup_is_hidden_from_the_first_frame() {
        let mut app = popup_app();
        let terminal = spawn_terminal(&mut app);
        let popup = app
            .world_mut()
            .spawn((Popup::new("tip").hidden(), HALF, ChildOf(terminal)))
            .id();
        app.update();
        assert_eq!(
            app.world().get::<Visibility>(popup),
            Some(&Visibility::Hidden)
        );
        assert!(
            app.world()
                .get::<Popup>(popup)
                .is_some_and(Popup::is_hidden)
        );
    }

    #[test]
    fn hide_and_show_beside_toggle_the_visibility_and_keep_the_popup() {
        let mut app = popup_app();
        let terminal = spawn_terminal(&mut app);
        let map = spawn_map(&mut app, terminal);
        let popup = app
            .world_mut()
            .spawn((Popup::new(""), HALF, ChildOf(terminal)))
            .id();
        app.world_mut()
            .get_mut::<Popup>(popup)
            .expect("the popup")
            .hide();
        settle(&mut app);
        assert_eq!(
            app.world().get::<Visibility>(popup),
            Some(&Visibility::Hidden)
        );
        app.world_mut()
            .get_mut::<Popup>(popup)
            .expect("the popup")
            .show_beside(map, IVec2::new(1, 1), "Goblin");
        settle(&mut app);
        assert_eq!(
            app.world().get::<Visibility>(popup),
            Some(&Visibility::Inherited)
        );
        assert_eq!(grid_row(&app, popup, 0, 6), "Goblin");
        app.world_mut()
            .get_mut::<Popup>(popup)
            .expect("the popup")
            .hide();
        settle(&mut app);
        assert_eq!(
            app.world().get::<Visibility>(popup),
            Some(&Visibility::Hidden)
        );
        let kept = app.world().get::<Popup>(popup).expect("kept");
        assert!(kept.is_hidden());
        assert_eq!(kept.text(), "Goblin");
    }

    #[test]
    fn showing_the_same_thing_again_changes_no_value_and_draws_nothing() {
        let mut popup = Popup::new("Goblin");
        popup.show_beside(Entity::PLACEHOLDER, IVec2::new(2, 3), "Goblin");
        let before = popup.clone();
        popup.show_beside(Entity::PLACEHOLDER, IVec2::new(2, 3), "Goblin");
        assert_eq!(popup, before);
        popup.hide();
        let hidden = popup.clone();
        popup.hide();
        assert_eq!(popup, hidden);

        let mut app = popup_app();
        let terminal = spawn_terminal(&mut app);
        let map = spawn_map(&mut app, terminal);
        let entity = app
            .world_mut()
            .spawn((
                Popup::new("Goblin").beside(map, IVec2::new(1, 1)),
                HALF,
                ChildOf(terminal),
            ))
            .id();
        settle(&mut app);
        // A marker where the text draws nothing: a redraw would clear it.
        let marker = Cell::new('#', Color::WHITE, Color::NONE);
        if let Some(mut grid) = app.world_mut().get_mut::<TerminalGrid>(entity) {
            grid.set(IVec2::new(0, 0), marker);
        }
        app.world_mut()
            .get_mut::<Popup>(entity)
            .expect("the popup")
            .show_beside(map, IVec2::new(1, 1), "Goblin");
        settle(&mut app);
        assert_eq!(grid_row(&app, entity, 0, 1), "#");
        app.world_mut()
            .get_mut::<Popup>(entity)
            .expect("the popup")
            .show_beside(map, IVec2::new(1, 1), "Orc");
        settle(&mut app);
        assert_eq!(grid_row(&app, entity, 0, 3), "Orc");
    }

    fn tick(app: &mut App, seconds: f32) {
        app.world_mut()
            .resource_mut::<Time>()
            .advance_by(Duration::from_secs_f32(seconds));
        app.update();
    }

    #[test]
    fn a_popup_with_a_lifetime_despawns_when_it_ends() {
        let mut app = popup_app();
        let terminal = spawn_terminal(&mut app);
        let popup = app
            .world_mut()
            .spawn((
                Popup::new("bye").with_lifetime_seconds(1.0),
                ChildOf(terminal),
            ))
            .id();
        tick(&mut app, 0.6);
        assert!(app.world().get_entity(popup).is_ok());
        tick(&mut app, 0.6);
        assert!(app.world().get_entity(popup).is_err());
    }

    #[test]
    fn a_negative_or_non_finite_lifetime_ends_on_the_first_frame() {
        for seconds in [-1.0, f32::NAN, f32::INFINITY, 0.0] {
            let mut app = popup_app();
            let terminal = spawn_terminal(&mut app);
            let popup = app
                .world_mut()
                .spawn((
                    Popup::new("bye").with_lifetime_seconds(seconds),
                    ChildOf(terminal),
                ))
                .id();
            tick(&mut app, 0.016);
            assert!(app.world().get_entity(popup).is_err(), "{seconds}");
        }
    }

    #[test]
    fn a_popup_without_a_lifetime_stays() {
        let mut app = popup_app();
        let terminal = spawn_terminal(&mut app);
        let popup = app
            .world_mut()
            .spawn((Popup::new("here"), ChildOf(terminal)))
            .id();
        tick(&mut app, 100.0);
        assert!(app.world().get_entity(popup).is_ok());
    }

    #[test]
    fn the_lifetime_counts_virtual_time_so_pausing_the_game_stops_it() {
        let mut app = App::new();
        app.add_plugins(TimePlugin)
            .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
                200,
            )))
            .add_systems(Update, expire_popups);
        let popup = app
            .world_mut()
            .spawn(Popup::new("bye").with_lifetime_seconds(0.5))
            .id();
        app.update();
        app.update();
        let age_of = |app: &App| {
            app.world()
                .get::<PopupAge>(popup)
                .map(|age| age.elapsed_seconds)
        };
        let before_pause = age_of(&app);
        assert!(before_pause.is_some());
        app.world_mut().resource_mut::<Time<Virtual>>().pause();
        for _ in 0..5 {
            app.update();
        }
        assert_eq!(age_of(&app), before_pause);
        app.world_mut().resource_mut::<Time<Virtual>>().unpause();
        for _ in 0..10 {
            app.update();
        }
        assert!(app.world().get_entity(popup).is_err());
    }

    #[test]
    fn a_shadow_goes_with_its_popup_and_the_other_shadows_stay() {
        let mut app = popup_app();
        let terminal = spawn_terminal(&mut app);
        let spawn_shadowed = |app: &mut App, text: &str| {
            app.world_mut()
                .spawn((
                    Popup::new(text).with_shadow(DropShadowStyle::new()),
                    ChildOf(terminal),
                ))
                .id()
        };
        let first = spawn_shadowed(&mut app, "one");
        let second = spawn_shadowed(&mut app, "two");
        settle(&mut app);
        let shadow_cell = |app: &App, popup| {
            app.world()
                .get::<TerminalGrid>(popup)
                .and_then(|grid| grid.get(IVec2::new(1, 1)).map(Cell::background))
        };
        assert_eq!(shadow_cell(&app, first), Some(SHADOW_BACKGROUND));
        assert_eq!(shadow_cell(&app, second), Some(SHADOW_BACKGROUND));
        app.world_mut().entity_mut(first).despawn();
        settle(&mut app);
        assert!(app.world().get_entity(first).is_err());
        assert_eq!(shadow_cell(&app, second), Some(SHADOW_BACKGROUND));
        assert_eq!(grid_row(&app, second, 0, 3), "two");
    }

    #[test]
    fn a_popup_outside_a_stack_is_left_alone() {
        let mut app = popup_app();
        let popup = app.world_mut().spawn((Popup::new("lost"), HALF)).id();
        settle(&mut app);
        assert_eq!(
            rectangle_of(&app, popup),
            Some(CellRectangle::new(0, 0, 0, 0))
        );
    }

    #[test]
    fn a_popup_beside_a_despawned_layer_stays_where_it_was() {
        let mut app = popup_app();
        let terminal = spawn_terminal(&mut app);
        let map = spawn_map(&mut app, terminal);
        let popup = app
            .world_mut()
            .spawn((
                Popup::new("hello").beside(map, IVec2::new(3, 2)),
                HALF,
                ChildOf(terminal),
            ))
            .id();
        settle(&mut app);
        let placed = rectangle_of(&app, popup);
        app.world_mut().entity_mut(map).despawn();
        settle(&mut app);
        assert_eq!(rectangle_of(&app, popup), placed);
    }

    #[test]
    fn a_popup_saves_its_anchor_and_remaps_it_on_load() {
        let mut app = App::new();
        app.add_plugins(bevy_save_state::SaveStatePlugin)
            .register_saved_component::<Panel>()
            .register_saved_component::<Popup>()
            .register_saved_component::<PopupAge>();
        let world = app.world_mut();
        let map = world
            .spawn((Saved, Panel::new(CellRectangle::new(0, 0, 4, 4))))
            .id();
        world.spawn((
            Saved,
            Popup::new("Goblin")
                .with_frame(LineStyle::Double)
                .with_shadow(DropShadowStyle::new().with_thickness(2))
                .with_lifetime_seconds(2.0)
                .beside(map, IVec2::new(1, 2)),
        ));
        let text = save_to_string(world).expect("the world saves");
        load_from_string(world, &text).expect("the save loads");
        let mut popups = world.query::<&Popup>();
        let popup = popups.single(world).expect("one popup");
        assert_eq!(popup.text(), "Goblin");
        assert_eq!(popup.lifetime_seconds, Some(2.0));
        assert_eq!(popup.anchor_cell, IVec2::new(1, 2));
        let anchor = popup.anchor_layer.expect("the anchor is saved");
        assert_ne!(anchor, map, "the anchor was not remapped");
        assert!(world.get::<Panel>(anchor).is_some());
    }

    #[test]
    fn a_stack_without_a_grid_uses_its_bottom_layer_as_the_area() {
        let mut app = popup_app();
        let stack = app
            .world_mut()
            .spawn((GridStack, StackCellFont::new(WIDE)))
            .id();
        let base = app
            .world_mut()
            .spawn((
                TerminalGrid::from(GridCanvas::new(12, 6, Cell::default())),
                WIDE,
                ChildOf(stack),
            ))
            .id();
        let popup = app
            .world_mut()
            .spawn((Popup::new("hello"), HALF, ChildOf(stack)))
            .id();
        settle(&mut app);
        assert!(app.world().get_entity(base).is_ok());
        // The bottom layer is 12 by 6 stack cells, so a popup of 3 by 1 sits at 4, 2.
        assert_eq!(
            rectangle_of(&app, popup),
            Some(CellRectangle::new(4, 2, 3, 1))
        );
    }
}
