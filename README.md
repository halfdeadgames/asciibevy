# asciibevy

A Bevy 0.20 library for terminal-style grids of glyphs, plus a demo app. The repository is a Cargo workspace with three crates:

- `asciibevy` (the repository root, code in `src/terminal/`): the display engine, with grids, layers, stacks, fonts, drawing, text layout, effects, and picking (`TerminalPlugin`).
- `asciibevy_ui` (`crates/asciibevy_ui/`): widgets built on the engine: `Popup`, `TextLog`, `ListView`, and `TextCaret` (`AsciibevyUiPlugin`).
- `asciibevy_demo` (`crates/asciibevy_demo/`): the demo menu app. `cargo dev` runs it.

A program that uses the widgets imports one prelude, which includes the engine's, and adds both plugins:

```rust
use asciibevy_ui::prelude::*;

App::new().add_plugins((DefaultPlugins, TerminalPlugin, AsciibevyUiPlugin));
```

A program that needs no widgets depends on `asciibevy` alone and writes `use asciibevy::prelude::*;`.

## Testing without a window

To unit test game logic or widgets, add `HeadlessTerminalPlugin` with `MinimalPlugins` instead of `TerminalPlugin`. It runs the layout and text work (stack placement, cell sizes, panels, and wrapped text) without a window, a GPU, or an asset server. Grids keep their cells but never draw, and cell effects run their clocks without changing how cells look. Mouse and touch input never reach the grids, but a test can trigger `Pointer` events itself. The four built-in fonts load in the first update, while fonts that come from files stay pending. Adding both plugins, or `TerminalPlugin` without `AssetPlugin`, panics with a message that says what to change.

```rust
let mut app = App::new();
app.add_plugins((MinimalPlugins, HeadlessTerminalPlugin));
app.world_mut().spawn(Terminal::new(UVec2::new(20, 5), GridFont::SAIKSISTT_8X16));
app.update();
```

## Demo menu

The game opens on a menu of demo categories, drawn with the grid itself. Use Up and Down to move, Enter or a click to open, and Escape to go back to the menu you came from. On the top menu, Escape does nothing. Each demo is a scene that has the whole window to itself.

To add a demo:

1. Add a variant to `DemoScene` in `crates/asciibevy_demo/src/demo/menu.rs`, and list it in `DemoScene::ALL`.
2. Add an entry for it to the menu tree (`DEMO_TREE`) in the same file. When a category grows past about 10 entries, split it into sub-categories by adding a `DemoMenu` variant and a submenu entry.
3. Write the scene in `crates/asciibevy_demo/src/demo/scenes/`, following an existing one. Give it a `register` function that spawns the scene's grids with `spawn_grid` on `OnEnter` and runs its own key systems only in that scene's state. Call it from `scenes/mod.rs` in the same folder. A scene that shows widgets imports `asciibevy_ui::prelude::*`.
4. Add a drive script in `tests/drive/` that opens the scene with key presses and checks its text. If the menu order changes, update the key presses in the existing scripts.

## Fonts

A grid's font is a `GridFont`, which is a name. Four Saiksistt fonts are built into the program, so they work without an assets folder: `GridFont::SAIKSISTT_8X8`, `SAIKSISTT_8X16`, `SAIKSISTT_16X16`, and `SAIKSISTT_16X32`.

### Adding your own glyph sheet

Draw a PNG sheet of white glyphs on a transparent background, so the grid can tint them. The file ending picks the image format. A `.png` file works as always. Another image type works if Bevy supports it and its feature is on. An unknown ending shows as `FontStatus::Failed`, with the error in `load_error`. Then register it under a name before the app runs:

```rust
app.register_glyph_sheet(
    GridFont::named_static("my-font"),
    GlyphSheetSource::LayoutFile("fonts/my-font/my-font.ron".into()),
);
```

The layout file is RON. Its paths are relative to the `assets` folder:

```ron
(
    image: "fonts/my-font/my-font.png",
    cell_size: (12, 12),
    margin: 2,          // optional: empty pixels around the whole sheet, default 0
    spacing: 1,         // optional: empty pixels between neighboring cells, default 0
    character_order: CodePage437,
    fallback_glyph: '?', // optional: drawn for characters no font has, default '?'
    color_key: Some((255, 0, 255)), // optional: background color made transparent, default None
    glyph_colors: White, // optional: White or AsDrawn, default AsDrawn
)
```

`character_order` is one of these:

- `CodePage437`: the sheet holds the 256 Code Page 437 glyphs in their usual order.
- `CharacterListFile("fonts/my-font/my-font.txt")`: a text file with one line per sheet row and one character per glyph. Write `\u{HEX}` for a code point (needed for the custom junctions below), `\\` for a backslash, and `\u{10FFFD}` for an empty slot.

The number of columns and rows comes from the image size, the cell size, the margin, and the spacing. The image width must equal `2 × margin + columns × cell width + (columns − 1) × spacing`, and the height follows the same rule with rows, or the sheet fails to load.

### Color-keyed sheets and glyphs with their own colors

A sheet does not need a transparent background. Set `color_key` to the red, green, and blue bytes of the background color, for example `(255, 0, 255)` for magenta. When the sheet loads, every pixel whose bytes match the key exactly becomes fully transparent. A pixel that is only close to the key stays as it is, and matching ignores a pixel's own alpha.

After the key is applied, `glyph_colors` sets what happens to the remaining pixels:

- `AsDrawn`: the pixels are used as drawn. This is the default.
- `White`: every pixel's red, green, and blue become 255 and its alpha stays. Use it for a sheet drawn in a single color, so the grid can tint it.

Both fields apply to the whole sheet. Glyphs that your sheet borrows from Saiksistt are never converted.

Each cell picks how its glyph is colored with its `tint`, a `GlyphTint`:

- `GlyphTint::Foreground`: the glyph is multiplied by the cell's foreground color. This is the default, and `Cell::new` uses it.
- `GlyphTint::OwnColors`: the glyph keeps the sheet's colors, and the foreground color only scales the glyph's alpha, so a half-transparent foreground fades it. Set it with `Cell::new(...).with_tint(GlyphTint::OwnColors)`.

For multicolored glyphs, use `glyph_colors: AsDrawn` with `OwnColors`. Saiksistt glyphs are white, so a borrowed glyph in an `OwnColors` cell draws white.

### Saiksistt as the fallback font

Your sheet only needs the glyphs you want to change. When it loads, every character that Saiksistt has and your sheet lacks is copied in from the Saiksistt font closest to your cell shape, resized to your cell size. A character that neither font has draws the layout's `fallback_glyph`.

### Fonts load in the background

Sheets, layout files, and TrueType files load through Bevy's asset server, so a registered font is ready a few frames after startup. Until then, grids that use it draw nothing. They appear on their own once the font is ready, and no warning is logged. `GlyphFonts::status(&font)` returns `FontStatus::Pending`, `Loaded`, `Failed`, or `Unknown`. A font is `Pending` from the moment you register it. `Unknown` means the name was never registered, so it will never load. A misspelled name is often the cause, and a grid that uses an `Unknown` font logs a warning.

A mistyped path doesn't crash the app. The font shows as `Failed` a few frames in, and `GlyphFonts::load_error(&font)` holds the error, for example `if let Some(error) = fonts.load_error(&font) { warn!("{error}") }`.

`GlyphFonts::all_settled()` is true once every registered font has either loaded or failed. Because it counts failures too, check `status` to confirm success. To wait for fonts, use the `fonts_settled` run condition:

```rust
app.add_systems(
    Update,
    spawn_title.run_if(fonts_settled).run_if(in_state(Screen::Title)),
);
```

A drive script waits with `{"command":"wait_until","check":"fonts_loaded"}`.

Cell backgrounds don't use a glyph from any sheet. The grid shader paints them itself, so a sheet's `█` can have gaps without showing through.

### Registering a font while the game runs

A system can register a font after startup with the `GlyphFontRegistry` parameter, for example a portrait sheet when a scene starts. The font is queued the same way `register_glyph_sheet` queues it, so it is `Pending` at once and loads in the background:

```rust
fn load_portrait(mut fonts: GlyphFontRegistry) -> Result {
    fonts.register_glyph_sheet(
        GridFont::named("mira"),
        GlyphSheetSource::LayoutFile("art/mira.ron".into()),
    )?;
    Ok(())
}
```

`register_generated_font` and `register_true_type_font` work the same way. Each returns a `GlyphFontRegistryError` if the name is already pending or loaded, built-in names included. A name registered with the `App` methods counts as pending from the moment of that call. A name whose font failed can be registered again, which retries it. `fonts.status(&font)` and `fonts.load_error(&font)` report progress and failures. Registering in `Startup` is safe, because `TerminalStartup` runs before it.

When a font stops loading, a `FontSettled { font, status }` message is sent once, with `Loaded` or `Failed`. It is written in `Update`, and Bevy keeps a message for two frames. A `MessageReader<FontSettled>` in a system that runs every `Update` frame sees it. A system gated by a state or run condition, or one in `FixedUpdate`, can miss it, so poll `GlyphFonts::status` there instead. Use `GlyphFonts::status` or `fonts_settled` to wait for all fonts.

## Image art

`GlyphArt` draws an image on its own grid layer, two pixels per cell: the upper half block (`▀`) takes the top pixel as its foreground color and the bottom pixel as its background color.

```rust
commands.spawn((art_layer, GlyphArt::from_image("art/map.png")));
```

A half-block pixel is one cell wide and half a cell tall, so its shape follows the layer's font: pixels are square in an 8 by 16 font and twice as wide as they are tall in an 8 by 8 font. Pick a fit for how you want that handled:

- `GlyphArtFit::Clip` (the default): one image pixel fills one half cell, and anything past the layer is cut off. Use it for pixel art already at the size you want.
- `GlyphArtFit::Scale`: nearest-neighbor scaling of the whole image to the layer's columns and rows. It stretches when the shapes differ, and it fills the layer, so the anchor has no effect.
- `GlyphArtFit::Fit`: nearest-neighbor scaling as large as fits without stretching, using the font's cell size for the shape of a pixel. Use it for portraits and maps that must not look squashed.

`with_anchor(GlyphArtAnchor::Center)` places a clipped or fitted image in the middle of the layer instead of the top-left corner.

```rust
commands.spawn((
    art_layer,
    GlyphArt::from_image("art/mira.png")
        .with_fit(GlyphArtFit::Fit)
        .with_anchor(GlyphArtAnchor::Center),
));
```

Pixels with an alpha below 128 (change it with `with_alpha_threshold`) are transparent, so layers below show through. The art redraws when the image loads or changes, when the layer resizes, and when its font finishes loading. With a font that lacks the half blocks, or one that failed to load, each cell is one solid color (the average of its two pixels) and one warning is logged. An image that fails to load, has no pixel data, or uses a format that cannot be read also logs one warning.

Use `GlyphArt::from_handle` for an image you already hold. It must keep its pixels in main memory (`RenderAssetUsages::MAIN_WORLD`). `with_image` and `with_handle` swap the source of existing art. `GlyphArt::handle()` is `None` for art made with a path until the first run of `GlyphArtSystems::Load` after spawning. Savestates keep four things of a `GlyphArt`: the asset path of the image, the fit, the anchor, and the alpha threshold. A load reloads the image from that path. Art made from a handle with no path (an image built in memory) comes back empty and logs one warning.

Savestates also save `WrappedText` and `PagedText`. They keep the text, the rules, the paint, the first line, and the current page. Markup is saved as its string and parsed again with your `TextStyles`.

Rules that use a custom hyphenator save only its name. Add the hyphenator under that name at every start with `Hyphenators::add`, and pass the value it returns to `with_hyphenator`. The built-in English patterns are named `"en-US"`. An unknown name hyphenates nothing and logs one warning. A custom hyphenator that was never added with a name is not saved, so after a load it also hyphenates nothing and logs one warning.

Text can be centered or right aligned: `WrapRules::fill().aligned(TextAlignment::Center)` aligns every line inside the text area, which is the width of the layer minus the line's indent, and counts a wide character as two cells. Centering rounds down. The alignment is saved with the rules, and rules made with `WrapRules::width` align inside that exact width.

```rust
commands.spawn((
    score_panel,
    WrappedText::new("Score: 0").with_rules(WrapRules::fill().aligned(TextAlignment::Center)),
));
```

A glyph that should disappear after its effects carries `DespawnWhenDone`. It is despawned once it has no timed effect and no slide left, so `commands.entity(piece).insert((GridPop::new(0.15), GridFade::out(0.15), DespawnWhenDone))` pops, fades, and removes the piece. An effect that runs forever keeps the glyph. The marker waits for the glyph's first effect or slide, so it can be added before them, and a marker that never gets one keeps its glyph. `then_despawn` on a fade or a slide does the same for that one effect.

To find the glyph on a clicked cell, add the system parameter `GlyphsOnCells`. `glyphs.top_at(click.layer, click.cell)` gives the topmost glyph on that cell of that layer, and `glyphs.at(layer, cell)` gives every glyph on it, topmost first. `GlyphsOnCells` works like a `Query`: name the data you want, as in `GlyphsOnCells<(Entity, &ChessPiece)>` for each glyph's entity and its `ChessPiece`, or `GlyphsOnCells<&Goblin>` for the goblins only. A glyph without that data is skipped, so a decoration glyph on top does not hide the piece below it. A glyph that is sliding counts as sitting on its slide's target cell. The answer is always current, even in an observer in the frame the glyph was spawned.

Glyphs are drawn in child order, so the topmost glyph is the last child of the layer, it is drawn on top, and `top_at` names the glyph you see. The first 1024 children of a layer, counting every child, get their own depth. The answers go by the glyph's cell, not its drawn position, and a glyph that plays a bump, shake, pop, or bounce is drawn raised above its neighbors for that moment. Removing or reparenting a glyph re-sorts the drawings of the later children. That costs little on a board and becomes noticeable with thousands of glyphs on one layer. `GlyphsOnCells` reads `GridCell`, so a system that moves glyphs with `Query<&mut GridCell>` cannot also take it. Look the glyph up first, then move it with commands.

## Map windows and panel frames

`FollowTarget` on a `MapView` layer scrolls the map to keep a target in the middle, with no per-frame call. `FollowTarget::new(entity)` follows an entity that has a `MapPosition(IVec2)` in map cells, and `FollowTarget::cell(cell)` follows a cell of your own, for a game that keeps its own position type. `smoothing_seconds(0.15)` makes the view cover about 95 percent of the distance in that time, whatever the frame rate. Without it the view snaps. At zoom 1 the view comes to rest on whole cells, with the target in column `width / 2` and row `height / 2` of the visible area, rounded down. `set_target` and `set_cell` switch between the two kinds of target, and the last call wins. The follow runs in `PostUpdate`, so a move made in `Update` shows in the same frame. Give the `MapView` a margin of at least 1 (the default), so the cells that a move uncovers are drawn before they scroll into sight. A target without a `MapPosition` logs one warning and the view stays.

```rust
commands.spawn((
    Panel::new(CellRectangle::new(0, 0, 60, 40)),
    MapView::default().with_margin(1),
    FollowTarget::new(player).smoothing_seconds(0.15),
    ChildOf(screen),
));
```

A `Panel` with a frame (`Panel::with_frame`) has its frame redrawn by the library after your writes, so `clear(Cell::BLANK)` and your own drawing never erase it. `Cell::BLANK` is the white space on black that every new grid starts with. A frame on a `MapView` layer is not supported, because the map would scroll it away; the panel gets one warning and no frame. `Panel::with_blank(cell)` sets the cell that the panel's new and grown cells start with, for example `Cell::TRANSPARENT` for an overlay. On a `MapView` layer the view's own blank (`MapView::with_blank`) is used instead, so set it there.

## Glyphs the drawing helpers rely on

To restyle the drawing helpers, give your sheet glyphs for these characters. Anything you leave out comes from Saiksistt.

- Box-drawing lines and junctions (Unicode box drawing block):
  `─━│┃┌┍┎┏┐┑┒┓└┕┖┗┘┙┚┛├┝┞┟┠┡┢┣┤┥┦┧┨┩┪┫┬┭┮┯┰┱┲┳┴┵┶┷┸┹┺┻┼┽┾┿╀╁╂╃╄╅╆╇╈╉╊╋═║╒╓╔╕╖╗╘╙╚╛╜╝╞╟╠╡╢╣╤╥╦╧╨╩╪╫╬╴╵╶╷╸╹╺╻╼╽╾╿`
- Rounded corners: `╭╮╯╰`
- Eighth blocks for bars: `▏▎▍▌▋▊▉` (horizontal) and `▁▂▃▄▅▆▇` (vertical)
- The fallback glyph, `?` unless the layout names another.

### Custom junction code points

Unicode has no glyphs for junctions that mix double lines with heavy lines, or single and double lines on the same axis (such as a single line ending on a double corner). The drawing helpers put these at code points in Supplementary Private Use Area-A, one per combination of arms. `draw_box_with_side_styles` uses them for the corners of boxes whose top and bottom edges differ in style from the sides:

```
code point = U+F0000 + up × 64 + down × 16 + left × 4 + right
```

Each arm (up, down, left, or right) is a weight digit: empty = 0, light = 1, double = 2, and heavy = 3. For example, a heavy line up, double down, and nothing left or right is `U+F0000 + 3×64 + 2×16 = U+F00E0`.

Only the 142 code points in this table are used. A test in `src/terminal/draw.rs` checks that this table matches the code.

| Code point | Up | Down | Left | Right |
|---|---|---|---|---|
| U+F0006 | empty | empty | light | double |
| U+F0009 | empty | empty | double | light |
| U+F000B | empty | empty | double | heavy |
| U+F000E | empty | empty | heavy | double |
| U+F0016 | empty | light | light | double |
| U+F0019 | empty | light | double | light |
| U+F001B | empty | light | double | heavy |
| U+F001E | empty | light | heavy | double |
| U+F0023 | empty | double | empty | heavy |
| U+F0026 | empty | double | light | double |
| U+F0027 | empty | double | light | heavy |
| U+F0029 | empty | double | double | light |
| U+F002B | empty | double | double | heavy |
| U+F002C | empty | double | heavy | empty |
| U+F002D | empty | double | heavy | light |
| U+F002E | empty | double | heavy | double |
| U+F002F | empty | double | heavy | heavy |
| U+F0032 | empty | heavy | empty | double |
| U+F0036 | empty | heavy | light | double |
| U+F0038 | empty | heavy | double | empty |
| U+F0039 | empty | heavy | double | light |
| U+F003A | empty | heavy | double | double |
| U+F003B | empty | heavy | double | heavy |
| U+F003E | empty | heavy | heavy | double |
| U+F0046 | light | empty | light | double |
| U+F0049 | light | empty | double | light |
| U+F004B | light | empty | double | heavy |
| U+F004E | light | empty | heavy | double |
| U+F0056 | light | light | light | double |
| U+F0059 | light | light | double | light |
| U+F005B | light | light | double | heavy |
| U+F005E | light | light | heavy | double |
| U+F0060 | light | double | empty | empty |
| U+F0061 | light | double | empty | light |
| U+F0062 | light | double | empty | double |
| U+F0063 | light | double | empty | heavy |
| U+F0064 | light | double | light | empty |
| U+F0065 | light | double | light | light |
| U+F0066 | light | double | light | double |
| U+F0067 | light | double | light | heavy |
| U+F0068 | light | double | double | empty |
| U+F0069 | light | double | double | light |
| U+F006A | light | double | double | double |
| U+F006B | light | double | double | heavy |
| U+F006C | light | double | heavy | empty |
| U+F006D | light | double | heavy | light |
| U+F006E | light | double | heavy | double |
| U+F006F | light | double | heavy | heavy |
| U+F0072 | light | heavy | empty | double |
| U+F0076 | light | heavy | light | double |
| U+F0078 | light | heavy | double | empty |
| U+F0079 | light | heavy | double | light |
| U+F007A | light | heavy | double | double |
| U+F007B | light | heavy | double | heavy |
| U+F007E | light | heavy | heavy | double |
| U+F0083 | double | empty | empty | heavy |
| U+F0086 | double | empty | light | double |
| U+F0087 | double | empty | light | heavy |
| U+F0089 | double | empty | double | light |
| U+F008B | double | empty | double | heavy |
| U+F008C | double | empty | heavy | empty |
| U+F008D | double | empty | heavy | light |
| U+F008E | double | empty | heavy | double |
| U+F008F | double | empty | heavy | heavy |
| U+F0090 | double | light | empty | empty |
| U+F0091 | double | light | empty | light |
| U+F0092 | double | light | empty | double |
| U+F0093 | double | light | empty | heavy |
| U+F0094 | double | light | light | empty |
| U+F0095 | double | light | light | light |
| U+F0096 | double | light | light | double |
| U+F0097 | double | light | light | heavy |
| U+F0098 | double | light | double | empty |
| U+F0099 | double | light | double | light |
| U+F009A | double | light | double | double |
| U+F009B | double | light | double | heavy |
| U+F009C | double | light | heavy | empty |
| U+F009D | double | light | heavy | light |
| U+F009E | double | light | heavy | double |
| U+F009F | double | light | heavy | heavy |
| U+F00A3 | double | double | empty | heavy |
| U+F00A6 | double | double | light | double |
| U+F00A7 | double | double | light | heavy |
| U+F00A9 | double | double | double | light |
| U+F00AB | double | double | double | heavy |
| U+F00AC | double | double | heavy | empty |
| U+F00AD | double | double | heavy | light |
| U+F00AE | double | double | heavy | double |
| U+F00AF | double | double | heavy | heavy |
| U+F00B0 | double | heavy | empty | empty |
| U+F00B1 | double | heavy | empty | light |
| U+F00B2 | double | heavy | empty | double |
| U+F00B3 | double | heavy | empty | heavy |
| U+F00B4 | double | heavy | light | empty |
| U+F00B5 | double | heavy | light | light |
| U+F00B6 | double | heavy | light | double |
| U+F00B7 | double | heavy | light | heavy |
| U+F00B8 | double | heavy | double | empty |
| U+F00B9 | double | heavy | double | light |
| U+F00BA | double | heavy | double | double |
| U+F00BB | double | heavy | double | heavy |
| U+F00BC | double | heavy | heavy | empty |
| U+F00BD | double | heavy | heavy | light |
| U+F00BE | double | heavy | heavy | double |
| U+F00BF | double | heavy | heavy | heavy |
| U+F00C2 | heavy | empty | empty | double |
| U+F00C6 | heavy | empty | light | double |
| U+F00C8 | heavy | empty | double | empty |
| U+F00C9 | heavy | empty | double | light |
| U+F00CA | heavy | empty | double | double |
| U+F00CB | heavy | empty | double | heavy |
| U+F00CE | heavy | empty | heavy | double |
| U+F00D2 | heavy | light | empty | double |
| U+F00D6 | heavy | light | light | double |
| U+F00D8 | heavy | light | double | empty |
| U+F00D9 | heavy | light | double | light |
| U+F00DA | heavy | light | double | double |
| U+F00DB | heavy | light | double | heavy |
| U+F00DE | heavy | light | heavy | double |
| U+F00E0 | heavy | double | empty | empty |
| U+F00E1 | heavy | double | empty | light |
| U+F00E2 | heavy | double | empty | double |
| U+F00E3 | heavy | double | empty | heavy |
| U+F00E4 | heavy | double | light | empty |
| U+F00E5 | heavy | double | light | light |
| U+F00E6 | heavy | double | light | double |
| U+F00E7 | heavy | double | light | heavy |
| U+F00E8 | heavy | double | double | empty |
| U+F00E9 | heavy | double | double | light |
| U+F00EA | heavy | double | double | double |
| U+F00EB | heavy | double | double | heavy |
| U+F00EC | heavy | double | heavy | empty |
| U+F00ED | heavy | double | heavy | light |
| U+F00EE | heavy | double | heavy | double |
| U+F00EF | heavy | double | heavy | heavy |
| U+F00F2 | heavy | heavy | empty | double |
| U+F00F6 | heavy | heavy | light | double |
| U+F00F8 | heavy | heavy | double | empty |
| U+F00F9 | heavy | heavy | double | light |
| U+F00FA | heavy | heavy | double | double |
| U+F00FB | heavy | heavy | double | heavy |
| U+F00FE | heavy | heavy | heavy | double |

### Generated dot and block glyphs

When a font loads, it gets generated glyphs for sub-cell drawing, drawn at its own cell size. A font's own glyph for one of these characters always wins, so a sheet can restyle any of them.

- Braille, `U+2800` to `U+28FF`: 2 by 4 dots in Unicode's Braille dot order.
- Square-font dots, `U+F1000` to `U+F100F` (Supplementary Private Use Area-A, kept clear of the junctions above): 2 by 2 dots. The code point is `U+F1000` plus the dot bits, read left to right and top to bottom: top left = 1, top right = 2, bottom left = 4, and bottom right = 8.
- Quadrant blocks: `▘▝▀▖▌▞▛▗▚▐▜▄▙▟█`.
- Octant blocks: the 2 by 4 block characters from Unicode 16 (`U+1CD00` to `U+1CDE5`), plus the older block characters that show the same shapes.

Dots are round unless the sheet's layout says otherwise. To draw square dots, add `dot_shape: Square,` to the layout file.
