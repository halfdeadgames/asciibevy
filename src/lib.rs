//! Terminal-style grids of glyphs, drawn with one mesh per grid.
//!
//! A caller writes three lines to get the common names, and names the rarer ones at the crate
//! root:
//!
//! ```ignore
//! use bevy::prelude::*;
//! use asciibevy::prelude::*;           // the common names
//! use asciibevy::{Tween, TweenClock};  // rarer names: flat at the crate root
//! ```
//!
//! `Tween`, `TweenClock`, and `Timeline` are left out of the prelude on purpose, because their
//! names clash with types of other Bevy crates. Other common root-only names are the rest of the
//! tweens (`TweenSequence`, `ColorTrack`), the shapes (`CenteredShape`, `shape_cells`), the colors and gradients (`OklabGradient`,
//! `ColorPalette`), the picking helpers (`layer_point_from_world`, `cell_at_layer_point`), and
//! the font and glyph sheet setup (`GlyphSheetSource`, `GlyphSheetLayout`, `TrueTypeSettings`).
//!
//! A first program is a plugin, a camera, one grid, and one written cell. Savestates are optional
//! (see "Savestates" below) and not needed to draw.
//!
//! ```ignore
//! use asciibevy::prelude::*;
//! use bevy::prelude::*;
//!
//! fn main() -> AppExit {
//!     App::new()
//!         .add_plugins((DefaultPlugins, TerminalPlugin))
//!         .add_systems(Startup, spawn_grid)
//!         .add_systems(Update, write_one_cell)
//!         .run()
//! }
//!
//! fn spawn_grid(mut commands: Commands) {
//!     commands.spawn(Camera2d);
//!     let canvas = GridCanvas::new(20, 5, Cell::default());
//!     commands.spawn((
//!         TerminalGrid::from(canvas),
//!         GridFont::SAIKSISTT_8X16,
//!         Transform::from_xyz(-80.0, 20.0, 0.0),
//!     ));
//! }
//!
//! fn write_one_cell(mut grids: Query<GridWriter>) {
//!     for mut grid in &mut grids {
//!         grid.set(IVec2::new(1, 1), Cell::new('@', Color::WHITE, Color::BLACK));
//!     }
//! }
//! ```
//!
//! Build a grid with [`GridCanvas`], then spawn an entity with `TerminalGrid::from(canvas)` and a
//! [`GridFont`]; the grid brings its own `Transform` and `Visibility`, so add a `Transform` only to
//! move its top-left corner, and the `Saved` marker (with the `save_state` feature) when savestates
//! should keep it. The plugin gives it one drawing child and keeps it in sync with the cells. The child
//! is a `Mesh2d` painted by a custom material: a cell data texture holds each cell's glyph spot
//! and colors, and a font atlas holds the glyphs, many to each array layer, so fonts fit GPUs with
//! only 256 texture layers and 2048-pixel textures (WebGL2, phones). An atlas starts with only
//! its font's fallback glyph and takes in each glyph the first time a grid draws it; new glyphs
//! reach the GPU as small partial writes. When the atlas grows, the GPU copies the old texture
//! into a bigger one, so growth uploads nothing.
//!
//! A spawned [`TerminalGrid`] is read-only. Edit it with a `Query<GridWriter>`, which records the
//! changed cells in the grid's own list of changed cells so only those cells are rewritten.
//!
//! # Savestates
//!
//! Savestates need the `save_state` feature, which is off by default: `asciibevy = { version = "..",
//! features = ["save_state"] }`. Without it the library registers nothing for savestates, and
//! `Saved` and the `save_state` module do not exist. With it, `TerminalPlugin` registers its types
//! for savestates whether or not `SaveStatePlugin` is added; the plugin only matters when you save
//! or load a state. Games that save add `SaveStatePlugin` from `asciibevy::save_state`, the
//! re-export of the `bevy_save_state` crate: `use asciibevy::save_state::SaveStatePlugin;`. Use
//! that re-export instead of a `bevy_save_state` dependency of your own, so the `Saved` marker is
//! the same type that Asciibevy registers.
//!
//! # Errors
//!
//! These rules decide how a bad value is handled:
//! - A bad input value is rejected with a `Result` when something is built, such as
//!   [`TypewriterReveal::new`].
//! - A position off the grid is skipped silently, because clipping is a drawing feature: text, boxes,
//!   and shapes may hang over any edge.
//! - A caller that needs to know whether a position was on the grid uses `set_checked` (on
//!   [`DrawTarget`], [`GridCanvas`], [`GridWriter`] items, and map view writers), which returns
//!   [`GridError::OutsideGrid`] for a position off the grid.
//! - A grid of more than [`MAXIMUM_GRID_CELLS`] cells is shrunk to fit with a warning by `new` and
//!   `resize`; `try_new` and `try_resize` return [`GridError::TooLarge`] instead. Fallible
//!   versions of a call are named with a `try_` prefix (`try_new`, `try_resize`).
//!
//! # Resizing, scrolling, and clearing
//!
//! [`GridCanvas`] and [`GridWriter`] items resize in place with `resize` (the top-left corner
//! stays, new cells get an explicit fill) and `resize_shifted` (old cells also move by an offset).
//! A writer resize marks every cell changed, and the drawing is rebuilt for the new size. A size
//! of 0 is allowed. [`DrawTarget`] adds `clear`, `scroll`, and `scroll_rectangle`; they edit
//! through `get` and `set`, so a writer keeps tracking changed cells. In every shift, a positive
//! `x` moves contents right and a positive `y` moves them down.
//! [`GridStackCommands::resize_layers_in_cells`] resizes all layers of a stack to cover a number of
//! stack cells, and [`GridStackCommands::resize_layers`] does the same for a pixel size, each layer
//! in whole cells of its own font.
//!
//! # Fonts
//!
//! A [`GridFont`] is a name. The four Saiksistt fonts (`GridFont::SAIKSISTT_ALL`) are built in.
//! To add a font, draw a PNG sheet and call
//! `app.register_glyph_sheet(GridFont::named_static("my-font"), GlyphSheetSource::LayoutFile(..))`
//! (see [`GlyphSheetAppExt`]) before the app runs. The RON layout file names the image, the cell
//! size, an optional margin and spacing, and the character order (see [`GlyphSheetLayout`]).
//!
//! Fonts with files load in the background through Bevy's asset server, so a registered font is
//! ready a few frames after startup. Grids that use it draw nothing until then and appear on their
//! own. [`GlyphFonts::status`] reports [`FontStatus::Pending`], [`FontStatus::Loaded`], or
//! [`FontStatus::Failed`] for a name, and [`GlyphFonts::all_settled`] is true once every font has
//! loaded or failed.
//!
//! Characters the sheet lacks are filled in from the Saiksistt font with the closest cell shape,
//! resized to the sheet's cell size, so a sheet can hold only the glyphs it wants to change. A
//! character that no font has draws the layout's fallback glyph.
//!
//! A font can also be drawn by code: implement [`GlyphGenerator`] and call
//! `app.register_generated_font(GridFont::named_static("my-font"), cell_size, generator)`. The
//! generator draws each glyph the first time a grid shows it; characters it declines come from
//! the closest Saiksistt font like a sheet's missing glyphs.
//!
//! A TrueType file is a glyph source too: `app.register_true_type_font(font, "fonts/x/x.ttf",
//! TrueTypeSettings::new(pixel_height))` (see [`TrueTypeSettings`]) draws its outlines at that
//! pixel height into cells sized from the font, on demand, with smooth or hard edges. Characters
//! the file lacks come from Saiksistt as for any generated font.
//!
//! Each font's atlas may use at most [`GlyphAtlasSettings::memory_budget_bytes_per_font`]
//! bytes of texture memory; insert that resource before the app runs to change it. When an atlas
//! is full (that budget or the GPU's texture limits), characters it has no room for draw the
//! fallback glyph, and the font logs one warning.
//!
//! # Layer stacks
//!
//! A [`GridStack`] is a parent entity whose children with a [`TerminalGrid`] are layers drawn on
//! top of each other. The order of those children is the draw order, first is the bottom, and
//! children without a grid are skipped. Every layer sits at the stack's top-left corner with its
//! own font and cell size, [`LAYER_DEPTH_STEP`] (1/1024) apart in z, so up to 1024 layers fit in
//! one z unit. Add and rearrange layers with [`GridStackCommands`] on the stack's
//! `EntityCommands`; layers are named by their entity, and a [`LayerPosition`] says where one goes
//! (`Index` counts grid layers only, 0 is the bottom). A bad layer or position gives a
//! [`StackError`] through Bevy's error handler. [`StackLayers`] reads a stack: `of(stack)` lists
//! its grid layers bottom first, and `above`, `below`, and `index_of` answer for one layer. To
//! hide or show a layer, set its `Visibility`.
//!
//! Spawn a stack with Bevy's `children![]`, each layer holding a [`TerminalGrid`] and a
//! [`GridFont`]. When the stack has `Saved`, its layers get `Saved` too, at the end of the frame
//! they are spawned in, so a savestate taken earlier in that frame misses them. A [`TextOverlay`]
//! builds the words layer for a drawing, in the drawing's cells.
//!
//! A [`Terminal`] is a stack with a grid of its own: `Terminal::new(size, font)` gives
//! the entity a base grid you draw on with `GridWriter`, and its [`Panel`] children are layers
//! drawn above it, counted in the terminal's cells.
//!
//! # Layer placement
//!
//! A [`LayerPlacement`] on a layer sets its offset (in whole cells, plus a pixel part for
//! sub-cell movement), zoom, rotation (around a pivot), and parallax against the camera with the
//! [`ParallaxCamera`] marker (the camera's world position, even under a moving rig) by writing
//! the layer's own `Transform`. Picking and the drive tools follow it. [`LayerOffset`] stays the sub-cell scroll of the drawn cells only.
//!
//! # Panels and clipping
//!
//! A [`LayerBounds`] on a stack layer puts the layer at a rectangle of stack cells and clips it
//! there: pixels outside are not drawn and cannot be picked. The clip stays fixed while a
//! [`LayerOffset`], a zoom, or a map scroll moves the content inside it, and a grid larger than
//! its bounds is never resized. A [`StackPanels`] on the stack names rectangles, and an
//! [`InPanel`] on a layer keeps its bounds equal to one of them, so several layers share one
//! window that `StackPanels::set` moves as one. A [`Panel`] does the same for one layer and also
//! sizes the layer's grid to the rectangle, so `push_layer((Panel::new(rectangle), ..))` needs no
//! hand-built grid. A [`PanelPlacement`] on a panel layer writes its rectangle for you, from the
//! stack (`PanelPlacement::in_stack().skip_top_rows(2).left_part(1, 2)`), from the inside of
//! another panel, or beside one (`right_of`), so a layout needs no system, and
//! `FitToWindow::around_panels()` sizes the stack from the panels.
//!
//! # Laying out in cells
//!
//! Callers give positions in cells and never look cell sizes up. Every [`TerminalGrid`] has a
//! [`GridCellSize`] that the library keeps current from its font. The "stack cells" rule says what
//! a cell is: a layer of a [`GridStack`] counts cells in the stack's unit, which is the cell size
//! of the font in the stack's [`StackCellFont`] or, without one, of the stack's bottom layer (its
//! first grid child, so reordering layers changes the unit in that case). A half-width text layer
//! on top moves with the layer below it; a grid outside a stack counts in its own cell size.
//! [`LayerPlacement::with_offset_in_cells`] uses that rule, [`PlacedAtCell`] puts a grid or stack
//! at a cell of another one, and [`GridStackCommands::resize_layers_in_cells`] sizes a stack in
//! cells (it grows right and down). Negative cells move left or up. Cell layout never touches z:
//! set z yourself for draw order. [`PlacedAtCell`] reads only the target's `Transform` x and y, so
//! a zoom, rotation, or parallax in the target's own `LayerPlacement` is ignored. Pixels are only
//! for sub-cell amounts, and their names say so.
//!
//! # Styled text tags
//!
//! A [`StyledText`] turns tags in a string into plain text, color ranges, and typewriter pauses:
//! `StyledText::new("[red]Goblin[/red] takes [yellow]12[/yellow] damage")`. Draw it with
//! [`DrawTarget::write_styled_wrapped_text`], or take its [`StyledText::paint`] and
//! [`StyledText::typewriter`] for the revealed writers. A [`TextStyles`] resource adds your own
//! style and color names: `styles.parse("The [highlight]lantern[/highlight]")`.
//!
//! | Tag | Meaning |
//! | --- | --- |
//! | `[color=VALUE]...[/color]` | glyph color |
//! | `[background=VALUE]...[/background]` | color behind the glyphs |
//! | `[gradient=VALUE VALUE ... target=PART]...[/gradient]` | colors fading over the span |
//! | `[underline]...[/underline]` | an underline under the glyphs |
//! | `[strikethrough]...[/strikethrough]` | a line through the glyphs |
//! | `[NAME]...[/NAME]` | a named style (colors and decorations), else a color name |
//! | `[wait=SECONDS]` | a typewriter pause at that spot |
//! | `[effect=NAME P=V ...]...[/effect]` | a per-cell effect; parse with [`StyledTextParser`] |
//! | `[/]` | closes the most recently opened tag |
//! | `[[` | a literal `[` |
//!
//! A gradient tag has two or more colors separated by spaces and an optional `target=foreground`,
//! `target=background`, or `target=both` (default foreground): `[gradient=gold red]Run![/gradient]`
//! fades the span's own characters from the first color to the last.
//!
//! A `VALUE` is a CSS color name or hex `#rgb`, `#rrggbb`, or `#rrggbbaa`; names ignore case,
//! spaces, underscores, and hyphens. A tag that is not understood stays in the text as written
//! and is listed in [`StyledText::problems`] as a [`MarkupProblem`]; parsing never panics.
//!
//! An effect tag holds the text of [`CellEffectRegistry::parse`], such as
//! `[effect=rainbow length=8 target=background]Sunblade[/effect]`. It registers the effect in the
//! [`CellEffects`] store, so it works only through the [`StyledTextParser`] system parameter
//! (`parser.parse(markup)`); [`TextStyles::parse`] leaves it as a bad tag.
//!
//! Game text that may hold a `[` (a player named "[Bob]") goes through [`StyledText::escape`], so
//! it shows exactly as written:
//! `StyledText::new(&format!("[red]{}[/red] hits you", StyledText::escape(&name)))`.
//!
//! # Perceptual colors
//!
//! `Color::mix` blends in the space of the color it is called on, so two `Srgba` colors blend
//! gamma-encoded channels. [`PerceptualMix::mix_perceptual`] blends in Oklab instead.
//! [`oklch_in_srgb_gamut`] builds a color from lightness, chroma, and hue and keeps it inside the
//! sRGB gamut.
//! [`OklabGradient`] blends between stops, [`ColorPalette`] holds hues or samples and snaps colors
//! with `nearest`, and [`DrawTarget::paint_gradient`] paints a gradient over cells. Cell colors
//! still reach the GPU as 8-bit sRGB, and [`DrawTarget::dim_rectangle`] still fades in linear RGB
//! on purpose.
//!
//! # Color effects
//!
//! A [`LayerEffect`] on a layer or on a [`GridStack`], and the [`ScreenEffect`] resource, change
//! the colors and opacity of everything drawn, in the shader and without touching cell data. Each
//! holds a [`ColorEffect`] for the glyphs and one for the backgrounds. See [`ColorEffect`] for the
//! order of the steps and [`LayerEffect`] for the order of the three levels.
//!
//! # Cell effects
//!
//! A [`CellEffectZone`] child of a layer animates the colors and glyphs of a [`ZoneShape`] of
//! cells (wave, pulse, flash, rainbow, glyph cycle, ripple) as they are packed for the GPU, so the
//! grid's own cells never change and removing the zone needs no cleanup. See [`CellEffect`] and
//! [`CellEffectRegistry`], which builds effects from text. Every effect that changes colors has a
//! `target` ([`CellColorPart`]): the glyph color, the background, or both. A [`CenteredShape`] or
//! [`FittedShape`] converts into a [`ZoneShape`], and a [`CellSet`] holds any [`CellShape`] of
//! your own.
//!
//! A single cell can run an effect with no zone: [`CellEffects::add`] stores an effect and returns
//! a [`CellEffectId`], and `Cell::with_effect(id)` (or `CellPaint::with_effect(id)`) puts it on
//! the cell. Text can carry one too, through an `[effect=...]` tag and [`StyledTextParser`].
//!
//! To change one part of a placed cell, use `update` (on [`GridCanvas`], [`GridWriter`] items, map
//! view writers, and [`DrawTarget`]): `writer.update(position, |cell| cell.with_foreground(RED))`.
//! [`DrawTarget::set_effect`] puts an effect on one cell or removes it with `None`, and
//! [`DrawTarget::fill_effect`] does the same for every cell of a shape. On a grid with
//! [`WideCharacters::TwoCells`], `update` on either half of a wide character changes both halves.
//!
//! # Pixel fit
//!
//! [`largest_whole_scale`] and [`first_fitting_font`] pick the largest whole-number scale, and the
//! first font of a ladder, that fit a window, so pixel fonts stay crisp. They only do arithmetic
//! on physical window pixels and read no window. [`FitToWindow`] on a [`GridStack`] applies it
//! live: it scales the stack to the largest whole scale that fits a minimum number of cells,
//! centers it in what a camera sees, follows resizes, can grow the layers to fill the leftover
//! room, and triggers [`GridFitted`] when the result changes.
//!
//! ```ignore
//! commands.entity(board).insert(FitToWindow::new(UVec2::new(8, 8)));
//! commands
//!     .entity(screen)
//!     .insert(FitToWindow::new(UVec2::new(80, 45)).filling(&[Cell::default()]));
//! ```
//!
//! # Camera framing
//!
//! [`MapFraming`] turns a target into a camera position for a finite map: it centers the target,
//! keeps the map edges out of view, aligns a map smaller than the view, and zooms about a point.
//! [`snap_to_pixels`] rounds a position to whole screen pixels. It is pure arithmetic in map pixels.
//!
//! # Sub-cell drawing
//!
//! A [`SubCellCanvas`] holds dots smaller than a cell (2 by 2 or 2 by 4 per cell) that you draw
//! lines and rectangles on, then stamp onto a grid as Braille, square-font dot, quadrant, or octant
//! characters. Every font gets those glyphs drawn at load for the characters it lacks, in the
//! shape set by the layout's `dot_shape` (`Round` or `Square`).
//!
//! # Glyphs that slide between cells
//!
//! A [`GridGlyph`] is a character with a color that is an entity of its own, a child of a layer.
//! Its [`GridCell`] says which cell of the layer it sits on, and a [`GridSlide`] eases it to
//! another cell in some seconds, then removes itself and triggers [`GridSlideFinished`]. Pieces of
//! a puzzle or board game move this way without rewriting cells. A glyph draws with its layer's
//! font, above the layer's cells and below the next layer, and a layer clipped by
//! [`LayerBounds`] or a [`Panel`] clips its glyphs. The library writes only the glyph's
//! `Transform::translation`; rotation, scale, and mirroring are yours. A glyph's color follows its
//! layer's, its stack's, and the screen's color effects, like the foreground of a cell.
//!
//! ```ignore
//! commands.spawn((GridGlyph::new('@', Color::WHITE), GridCell::at(IVec2::new(1, 2)), ChildOf(board)));
//! commands
//!     .entity(piece)
//!     .insert(GridSlide::to(IVec2::new(4, 2), 0.2, EaseFunction::QuadraticOut));
//! ```
//!
//! One insert on a glyph starts an effect: [`GridPop`] (grow and shrink), [`GridFlash`] (tint
//! toward a color and back), [`GridFade`] (fade to an alpha, which then stays), [`GridShake`],
//! [`GridBump`] (nudge toward a neighbor cell and back), [`GridBounce`], or [`GridSpin`]. A timed
//! effect removes itself when done and triggers a [`GridEffectFinished`] naming its
//! [`GridEffectKind`]; the `forever` ones run until you remove them. They draw on top of the
//! glyph's own `Transform`, and they are for glyphs; plain grid cells use [`CellEffect`].
//!
//! ```ignore
//! commands.entity(piece).insert(GridPop::new(0.15));
//! ```
//!
//! To find the glyph on a clicked cell, ask [`GlyphsOnCells`]: `glyphs.top_at(click.layer,
//! click.cell)` gives the topmost glyph, and `glyphs.at(layer, cell)` every glyph on the cell,
//! topmost first. It works like a `Query`: `GlyphsOnCells<(Entity, &ChessPiece)>` gives each
//! glyph's entity and its `ChessPiece`, and a glyph without that data is skipped. A sliding glyph
//! counts as sitting on its slide's target cell.
//!
//! # Pointers
//!
//! [`GridPointer`] turns a point in logical window pixels, such as the cursor or a touch, into the
//! cell under it on one layer, or the topmost layer of a stack that draws something there. The
//! plugin also reports layers to Bevy's picking, so `PointerOver`, `PointerMove`, and
//! `PointerClick` observers work on a layer entity; a [`LayerHit`] holds the hit rule's answer
//! and the cell under it. [`layer_point_from_world`] and [`cell_at_layer_point`] are the same
//! arithmetic as plain functions. Mouse and touch pointers both arrive through picking. A point
//! outside a layer's [`LayerBounds`] clip finds no cell on that layer, from every method.

mod save_support;
mod terminal;

#[cfg(feature = "save_state")]
pub use bevy_save_state as save_state;
pub use terminal::*;

/// The common names, for one line in a caller's imports: `use asciibevy::prelude::*;`.
///
/// It holds 109 names with the `save_state` feature (the `Saved` marker is one of them) and 108
/// without: what most programs need to set up the plugin, draw into grids (with the
/// query items `GridWriterItem` and `MapViewWriterItem` that the three drawing targets share), draw
/// drop shadows, lay out layers in clipped panels, write styled and painted text, scroll a map,
/// move glyphs between cells, pick cells, and run effects. Rarer items live at the crate root, flat, with
/// no submodule path: tweens, font and glyph sheet details, shapes, colors, hyphenation, true type
/// fonts, and the pixel fit and camera helpers. Write `use asciibevy::WholeScaleFit;` for those.
///
/// `Tween`, `TweenClock`, and `Timeline` are left out on purpose because their names clash with
/// types of other Bevy crates; import them from the crate root when you need them.
pub mod prelude {
    // Setup
    pub use crate::{
        FontSettled, FontStatus, GlyphFontRegistry, GlyphFonts, GlyphSheetAppExt, GridFont,
        HeadlessTerminalPlugin, TerminalPlugin, fonts_settled,
    };
    #[cfg(feature = "save_state")]
    pub use bevy_save_state::Saved;

    // Drawing
    pub use crate::{
        BarDirection, Cell, CellPaint, CellRectangle, CellStyle, DrawTarget, DropShadowLayer,
        DropShadowWriter, GridCanvas, GridError, GridWriter, GridWriterItem, LineStyle,
        MAXIMUM_GRID_CELLS, TerminalGrid, WideCharacters,
    };

    // Layout
    pub use crate::PanelPlacement;
    pub use crate::{FitToWindow, GridFitted};
    pub use crate::{
        GridCellSize, GridDrawSystems, GridStack, GridStackCommands, InPanel, LayerBounds,
        LayerOffset, LayerPlacement, LayerPosition, Panel, PanelSystems, ParallaxCamera,
        PlacedAtCell, StackCellFont, StackCellUnits, StackLayers, StackPanels, Terminal,
    };

    // Text
    pub use crate::TextAlignment;
    pub use crate::{
        GradientSpan, PagedText, StyledText, StyledTextParser, TextForeground, TextHighlight,
        TextLine, TextOverlay, TextPaint, TextStyles, TypewriterFinished, TypewriterReveal,
        TypewriterRun, WrapLayout, WrapRules, WrappedText,
    };

    // Art
    pub use crate::{GlyphArt, GlyphArtAnchor, GlyphArtFit};

    // Glyphs on cells
    pub use crate::GlyphsOnCells;
    pub use crate::{
        GridBounce, GridBump, GridCell, GridEffectFinished, GridEffectKind, GridFade, GridFlash,
        GridGlyph, GridPop, GridShake, GridSlide, GridSlideFinished, GridSpin,
    };

    pub use crate::DespawnWhenDone;

    // Map view
    pub use crate::{FollowTarget, MapPosition};
    pub use crate::{MapAlignment, MapFraming, MapView, MapViewWriter, MapViewWriterItem};

    // Picking
    pub use crate::HighlightLayer;
    pub use crate::{
        CellClicked, CellDragCancelled, CellDragEnd, CellPressed, CellReleased, CellScrolled,
        GridPointer, HoveredCell, LayerHit, OverlayLayer, PickEmptyCells,
    };

    // Effects
    pub use crate::{
        CellColorPart, CellEffect, CellEffectZone, CellEffectZoneWriter, CellEffects, ColorEffect,
        LayerEffect, ScreenEffect,
    };
}

/// Not public API: for this repository's drive checks; may change at any time.
#[doc(hidden)]
pub mod dev {
    #[cfg(feature = "input_driver")]
    pub use crate::terminal::dev_support::{
        CellEffectZoneData, RenderedAtlasState, RenderedAtlasStates, TextureSize, drawn_cells,
    };
    pub use crate::terminal::dev_support::{FontAtlas, FontAtlases};

    use bevy::{
        app::App,
        math::{UVec2, Vec2},
    };

    use crate::{GlyphFonts, GridFont, LayerOffset};

    /// Registers `font` with only a cell size, for tests that need a loaded font without loading
    /// files. Add `HeadlessTerminalPlugin` first. Not public API: only for this repository's
    /// tests.
    ///
    /// # Panics
    /// Panics when the app has no `GlyphFonts` resource.
    pub fn insert_test_font(app: &mut App, font: GridFont, cell_size: UVec2) {
        app.world_mut()
            .resource_mut::<GlyphFonts>()
            .insert_for_test(font, cell_size);
    }

    /// The offset that drawing and picking use for `offset`: zero when it is not finite.
    pub fn layer_offset_effective_pixels(offset: &LayerOffset) -> Vec2 {
        offset.effective_pixels()
    }
}
