//! Grid layers drawn in a stack that the keys reorder, hide, add, and remove.
//!
//! Up and Down select a layer, W and S move it, H hides or shows it, A adds a layer above it, and X
//! removes it. A status grid beside the stack lists the layers, top first. It sits at a cell of the
//! stack with `PlacedAtCell`, so the scene does no pixel math. The stack has a `StackCellFont`, so
//! its cell unit stays the drawing font's whatever layer is at the bottom and the panel never
//! jumps when layers are reordered or removed.
//!
//! Mocks caller tasks T1 (two windows side by side) and P2 (a side panel beside a board).

use bevy::{
    ecs::reflect::ReflectComponent, input::common_conditions::input_just_pressed, prelude::*,
};
use bevy_save_state::{SaveStateAppExt, Saved};

use crate::{
    demo::{
        DRAWING_FONT, DemoError, DemoScene, DemoScreen, DemoScreenContent, SCENE_TOP_LEFT, put_cell,
    },
    terminal::{
        Cell, CellPaint, CellRectangle, DrawTarget, GlyphFonts, GridCanvas, GridStack,
        GridStackCommands, GridWriter, LayerPosition, LineStyle, PlacedAtCell, StackCellFont,
        TerminalGrid, TextLine, TextOverlay,
    },
};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::LayerStack);
const STACK_COLUMNS: u32 = 40;
const STACK_ROWS: u32 = 26;
/// Drawing columns of space between the stack and the status grid.
const STATUS_GAP_COLUMNS: u32 = 1;
/// The status grid's cell in the stack's cells: right of the stack, with a gap.
const STATUS_CELL: IVec2 = IVec2::new((STACK_COLUMNS + STATUS_GAP_COLUMNS).cast_signed(), 0);
const STATUS_COLUMNS: u32 = 40;
const STATUS_ROWS: u32 = 26;
const LAYER_NAME_PREFIX: &str = "Layer stack ";
const TOP_LAYER_INDEX: usize = 2;
const SELECTED_MARKER: &str = "> ";
const UNSELECTED_MARKER: &str = "  ";
const HIDDEN_SUFFIX: &str = " (hidden)";
const STATUS_HEADER: &str = "Layers, top first:";
const HELP_LINES: [&str; 5] = [
    "Up/Down: select",
    "W/S: move up/down",
    "H: hide or show",
    "A: add a layer above",
    "X: remove",
];
const STAR_COLOR: Color = Color::srgb(0.9, 0.9, 1.0);
const STARS: [(i32, i32, char); 14] = [
    (2, 1, '*'),
    (9, 3, '.'),
    (15, 0, '.'),
    (23, 2, '*'),
    (31, 1, '.'),
    (37, 4, '*'),
    (4, 8, '.'),
    (28, 7, '.'),
    (35, 10, '*'),
    (1, 14, '.'),
    (22, 12, '.'),
    (38, 17, '.'),
    (12, 21, '*'),
    (30, 23, '.'),
];
const BOX_BACKGROUND: Color = Color::srgb(0.6, 0.1, 0.15);
const BOX_BORDER: Color = Color::srgb(1.0, 0.9, 0.8);
const WORDS_ROW: i32 = 11;
const WORDS_COLUMN: i32 = 4;
const WORDS_TEXT: &str = "  The words layer crosses the box  ";
const WORDS_FOREGROUND: Color = Color::srgb(1.0, 1.0, 0.3);
const WORDS_BACKGROUND: Color = Color::srgba(0.0, 0.0, 0.0, 0.6);
const ADDED_PALETTE: [Color; 4] = [
    Color::srgb(0.2, 0.7, 0.3),
    Color::srgb(0.9, 0.6, 0.1),
    Color::srgb(0.6, 0.3, 0.8),
    Color::srgb(0.2, 0.6, 0.9),
];
const ADDED_BOX_X: i32 = 24;
const ADDED_BOX_Y: i32 = 2;
const ADDED_BOX_COLUMNS: u32 = 8;
const ADDED_BOX_ROWS: u32 = 5;
/// Diagonal offsets added boxes cycle through, so every box stays inside the stack area.
const ADDED_BOX_OFFSET_STEPS: u32 = 8;

/// What the keys of the layer stack scene have done.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
pub struct LayerStackDemoState {
    /// The selected layer, counted from the bottom layer at 0.
    pub selected_layer_index: usize,
    /// How many layers the A key has added, which names and colors the next one.
    pub added_layer_count: u32,
}

/// Marks the status grid beside the stack.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
pub struct LayerStackStatus;

/// Registers the layer stack scene.
pub fn register(app: &mut App) {
    app.register_saved_component::<LayerStackDemoState>()
        .register_saved_component::<LayerStackStatus>()
        .add_systems(OnEnter(SCREEN), spawn_layer_stack_demo)
        .add_systems(
            Update,
            (
                select_layer_above.run_if(input_just_pressed(KeyCode::ArrowUp)),
                select_layer_below.run_if(input_just_pressed(KeyCode::ArrowDown)),
                move_layer_up.run_if(input_just_pressed(KeyCode::KeyW)),
                move_layer_down.run_if(input_just_pressed(KeyCode::KeyS)),
                toggle_layer_visibility.run_if(input_just_pressed(KeyCode::KeyH)),
                add_layer_above.run_if(input_just_pressed(KeyCode::KeyA)),
                remove_selected_layer.run_if(input_just_pressed(KeyCode::KeyX)),
                refresh_status,
            )
                .chain()
                .run_if(in_state(SCREEN)),
        );
}

fn spawn_layer_stack_demo(mut commands: Commands, fonts: Res<GlyphFonts>) -> Result {
    let mut words = TextOverlay::new(&fonts, &DRAWING_FONT, STACK_COLUMNS, STACK_ROWS)?;
    words.write(
        IVec2::new(WORDS_COLUMN, WORDS_ROW),
        WORDS_TEXT,
        CellPaint::new(WORDS_FOREGROUND, WORDS_BACKGROUND),
    );
    let status_font = words.font().clone();
    let stack = commands
        .spawn((
            Name::new("Layer stack"),
            GridStack,
            StackCellFont::new(DRAWING_FONT),
            Transform::from_translation(SCENE_TOP_LEFT),
            DemoScreenContent,
            Saved,
            LayerStackDemoState {
                selected_layer_index: TOP_LAYER_INDEX,
                added_layer_count: 0,
            },
            children![
                (
                    Name::new("Layer stack sky"),
                    TerminalGrid::from(build_sky()?),
                    DRAWING_FONT,
                ),
                (
                    Name::new("Layer stack box"),
                    TerminalGrid::from(build_box()),
                    DRAWING_FONT,
                ),
                (Name::new("Layer stack words"), words.into_layer()),
            ],
        ))
        .id();
    let status_canvas = GridCanvas::new(
        STATUS_COLUMNS,
        STATUS_ROWS,
        Cell::new(' ', Color::WHITE, Color::BLACK),
    );
    commands.spawn((
        Name::new("Layer stack status"),
        TerminalGrid::from(status_canvas),
        status_font,
        Transform::from_translation(SCENE_TOP_LEFT),
        DemoScreenContent,
        Saved,
        LayerStackStatus,
        PlacedAtCell::new(stack, STATUS_CELL),
    ));
    Ok(())
}

/// The dark blue of sky row `y`, lighter toward the bottom.
fn sky_color(y: i32) -> Color {
    let progress = y as f32 / (STACK_ROWS - 1) as f32;
    Color::srgb(0.02, 0.04 + 0.10 * progress, 0.12 + 0.25 * progress)
}

fn build_sky() -> Result<GridCanvas, DemoError> {
    let mut canvas = GridCanvas::new(STACK_COLUMNS, STACK_ROWS, Cell::default());
    for y in 0..STACK_ROWS.cast_signed() {
        let row = CellRectangle::new(0, y, STACK_COLUMNS, 1);
        canvas.fill_rectangle(row, ' ', CellPaint::new(STAR_COLOR, sky_color(y)));
    }
    for (x, y, glyph) in STARS {
        put_cell(
            &mut canvas,
            IVec2::new(x, y),
            Cell::new(glyph, STAR_COLOR, sky_color(y)),
        )?;
    }
    Ok(canvas)
}

fn transparent_canvas() -> GridCanvas {
    GridCanvas::new(
        STACK_COLUMNS,
        STACK_ROWS,
        Cell::new(' ', Color::WHITE, Color::NONE),
    )
}

fn build_box() -> GridCanvas {
    let mut canvas = transparent_canvas();
    let rectangle = CellRectangle::new(6, 6, 14, 10);
    canvas.fill_rectangle(rectangle, ' ', CellPaint::new(Color::WHITE, BOX_BACKGROUND));
    canvas.draw_box(
        rectangle,
        LineStyle::Single,
        CellPaint::new(BOX_BORDER, BOX_BACKGROUND),
    );
    canvas.write_text(
        IVec2::new(11, 10),
        "Box",
        CellPaint::new(Color::WHITE, BOX_BACKGROUND),
    );
    canvas
}

/// A transparent layer with one filled box, whose color and diagonal offset come from `number`.
fn build_added_layer(number: u32) -> GridCanvas {
    let mut canvas = transparent_canvas();
    let offset = (number % ADDED_BOX_OFFSET_STEPS).cast_signed();
    let color = ADDED_PALETTE[number as usize % ADDED_PALETTE.len()];
    let rectangle = CellRectangle::new(
        ADDED_BOX_X.saturating_add(offset),
        ADDED_BOX_Y.saturating_add(offset),
        ADDED_BOX_COLUMNS,
        ADDED_BOX_ROWS,
    );
    canvas.fill_rectangle(rectangle, ' ', CellPaint::new(Color::WHITE, color));
    canvas
}

/// The stack's children that are grid layers, bottom first.
fn layer_entities(children: &Children, grids: &Query<(), With<TerminalGrid>>) -> Vec<Entity> {
    children
        .iter()
        .filter(|&child| grids.contains(child))
        .collect()
}

/// The saved selection kept inside the layers, because a savestate may hold an old index.
fn clamped_selection(state: &LayerStackDemoState, layer_count: usize) -> usize {
    state
        .selected_layer_index
        .min(layer_count.saturating_sub(1))
}

/// Writes through `DerefMut` only on a real change, so change detection stays quiet otherwise.
fn select_layer(mut state: Mut<LayerStackDemoState>, layer_index: usize) {
    if state.selected_layer_index != layer_index {
        state.selected_layer_index = layer_index;
    }
}

fn select_layer_above(
    mut stacks: Query<(&Children, &mut LayerStackDemoState), With<GridStack>>,
    grids: Query<(), With<TerminalGrid>>,
) -> Result {
    let (children, mut state) = stacks.single_mut()?;
    let layer_count = layer_entities(children, &grids).len();
    let selected = clamped_selection(&state, layer_count);
    let above = (selected + 1).min(layer_count.saturating_sub(1));
    select_layer(state.reborrow(), above);
    Ok(())
}

fn select_layer_below(
    mut stacks: Query<(&Children, &mut LayerStackDemoState), With<GridStack>>,
    grids: Query<(), With<TerminalGrid>>,
) -> Result {
    let (children, mut state) = stacks.single_mut()?;
    let layer_count = layer_entities(children, &grids).len();
    let selected = clamped_selection(&state, layer_count);
    select_layer(state.reborrow(), selected.saturating_sub(1));
    Ok(())
}

fn move_layer_up(
    mut commands: Commands,
    mut stacks: Query<(Entity, &Children, &mut LayerStackDemoState), With<GridStack>>,
    grids: Query<(), With<TerminalGrid>>,
) -> Result {
    let (stack, children, mut state) = stacks.single_mut()?;
    let layers = layer_entities(children, &grids);
    let selected = clamped_selection(&state, layers.len());
    if let (Some(&layer), Some(&neighbor)) = (layers.get(selected), layers.get(selected + 1)) {
        commands
            .entity(stack)
            .move_layer(layer, LayerPosition::Above(neighbor));
        select_layer(state.reborrow(), selected + 1);
    }
    Ok(())
}

fn move_layer_down(
    mut commands: Commands,
    mut stacks: Query<(Entity, &Children, &mut LayerStackDemoState), With<GridStack>>,
    grids: Query<(), With<TerminalGrid>>,
) -> Result {
    let (stack, children, mut state) = stacks.single_mut()?;
    let layers = layer_entities(children, &grids);
    let selected = clamped_selection(&state, layers.len());
    if let (Some(&layer), Some(&neighbor)) = (
        layers.get(selected),
        selected.checked_sub(1).and_then(|below| layers.get(below)),
    ) {
        commands
            .entity(stack)
            .move_layer(layer, LayerPosition::Below(neighbor));
        select_layer(state.reborrow(), selected - 1);
    }
    Ok(())
}

fn toggle_layer_visibility(
    stacks: Query<(&Children, &LayerStackDemoState), With<GridStack>>,
    grids: Query<(), With<TerminalGrid>>,
    mut visibilities: Query<&mut Visibility, With<TerminalGrid>>,
) -> Result {
    let (children, state) = stacks.single()?;
    let layers = layer_entities(children, &grids);
    let selected = clamped_selection(state, layers.len());
    let Some(&layer) = layers.get(selected) else {
        return Ok(());
    };
    let mut visibility = visibilities.get_mut(layer)?;
    *visibility = if *visibility == Visibility::Hidden {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    };
    Ok(())
}

fn add_layer_above(
    mut commands: Commands,
    mut stacks: Query<(Entity, &Children, &mut LayerStackDemoState), With<GridStack>>,
    grids: Query<(), With<TerminalGrid>>,
) -> Result {
    let (stack, children, mut state) = stacks.single_mut()?;
    let layers = layer_entities(children, &grids);
    let selected = clamped_selection(&state, layers.len());
    let below = layers
        .get(selected)
        .ok_or(DemoError::EntryMissing { index: selected })?;
    state.added_layer_count += 1;
    let number = state.added_layer_count;
    commands.entity(stack).insert_layer(
        LayerPosition::Above(*below),
        (
            Name::new(format!("{LAYER_NAME_PREFIX}added {number}")),
            TerminalGrid::from(build_added_layer(number)),
            DRAWING_FONT,
        ),
    );
    select_layer(state.reborrow(), selected + 1);
    Ok(())
}

fn remove_selected_layer(
    mut commands: Commands,
    mut stacks: Query<(Entity, &Children, &mut LayerStackDemoState), With<GridStack>>,
    grids: Query<(), With<TerminalGrid>>,
) -> Result {
    let (stack, children, mut state) = stacks.single_mut()?;
    let layers = layer_entities(children, &grids);
    let layer_count = layers.len();
    // A stack always keeps one layer.
    if layer_count <= 1 {
        return Ok(());
    }
    let selected = clamped_selection(&state, layer_count);
    let layer = layers
        .get(selected)
        .ok_or(DemoError::EntryMissing { index: selected })?;
    commands.entity(stack).remove_layer(*layer);
    select_layer(state.reborrow(), selected.min(layer_count - 2));
    Ok(())
}

/// One layer as the status grid lists it.
struct LayerEntry {
    display_name: String,
    is_hidden: bool,
}

/// The status rows: the header, the layers top first, a blank row, and the key help.
fn status_lines(layers_bottom_first: &[LayerEntry], selected_layer_index: usize) -> Vec<String> {
    let mut lines = vec![STATUS_HEADER.to_owned()];
    for (index, layer) in layers_bottom_first.iter().enumerate().rev() {
        let marker = if index == selected_layer_index {
            SELECTED_MARKER
        } else {
            UNSELECTED_MARKER
        };
        let hidden = if layer.is_hidden { HIDDEN_SUFFIX } else { "" };
        lines.push(format!("{marker}{}{hidden}", layer.display_name));
    }
    lines.push(String::new());
    lines.extend(HELP_LINES.map(str::to_owned));
    lines
}

/// A stack whose layer order or demo state changed since the status was last written.
type ChangedStackFilter = (
    With<GridStack>,
    Or<(Changed<Children>, Changed<LayerStackDemoState>)>,
);

fn refresh_status(
    changed_stacks: Query<(), ChangedStackFilter>,
    changed_layers: Query<(), (With<TerminalGrid>, Changed<Visibility>)>,
    stacks: Query<(&Children, &LayerStackDemoState), With<GridStack>>,
    grids: Query<(), With<TerminalGrid>>,
    layers: Query<(&Name, &Visibility), With<TerminalGrid>>,
    mut status: Query<GridWriter, With<LayerStackStatus>>,
) -> Result {
    if changed_stacks.is_empty() && changed_layers.is_empty() {
        return Ok(());
    }
    let (children, state) = stacks.single()?;
    let stack_layers = layer_entities(children, &grids);
    let mut entries = Vec::with_capacity(stack_layers.len());
    for layer in &stack_layers {
        let (name, visibility) = layers.get(*layer)?;
        entries.push(LayerEntry {
            display_name: name
                .strip_prefix(LAYER_NAME_PREFIX)
                .unwrap_or(name.as_str())
                .to_owned(),
            is_hidden: *visibility == Visibility::Hidden,
        });
    }
    let selected = clamped_selection(state, entries.len());
    let lines = status_lines(&entries, selected);
    let mut grid = status.single_mut()?;
    let status_area = CellRectangle::new(0, 0, STATUS_COLUMNS, STATUS_ROWS);
    for row in 0..STATUS_ROWS {
        let text = lines.get(row as usize).map_or("", String::as_str);
        grid.write_truncated_text(
            TextLine::in_row(status_area, row),
            text,
            CellPaint::new(Color::WHITE, Color::BLACK),
        );
    }
    Ok(())
}
