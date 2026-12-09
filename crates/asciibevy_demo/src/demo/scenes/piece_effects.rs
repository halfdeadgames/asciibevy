//! Piece effects: a small board of glyph pieces that pop, flash, fade, shake, bump, bounce, and
//! spin, as a puzzle or roguelike game would build it.
//!
//! Every piece is an entity with a `GridGlyph`, a `GridCell`, and a `ChildOf` the board layer. A
//! click on a piece, or Enter on the cursor's piece, inserts a `GridPop` and a `GridFade` that
//! despawns the piece when it ends, and each neighbor gets a `GridBump` toward the vanishing piece.
//! The arrow keys move the cursor and F shakes and flashes the piece under it. One piece bounces
//! forever and one spins forever. T toggles a `LayerEffect` on the scene's stack (a blue mix with
//! some fade), which the glyphs follow like the cells of the board do. A status line counts the
//! pieces left and the effects that ended (an observer of `GridEffectFinished` counts them).
//!
//! Mocks caller tasks P1 (a match puzzle: pieces pop and vanish), P2 (a capture flash), and R2 (a
//! hit shake and an attack bump).

use asciibevy::{prelude::*, save_state::SaveStateAppExt};
use bevy::{
    ecs::reflect::{ReflectComponent, ReflectResource},
    prelude::*,
};

use crate::demo::{DRAWING_FONT, DemoScene, DemoScreen, DemoScreenContent, SCENE_TOP_LEFT};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::PieceEffects);
const NAME: &str = "Piece effects";
/// The scene is 79 by 43 cells of 16 by 16 pixels.
const SCREEN_COLUMNS: u32 = 79;
const SCREEN_ROWS: u32 = 43;
const BOARD_COLUMNS: i32 = 6;
const BOARD_ROWS: i32 = 4;
/// The board's top-left cell in stack cells.
const BOARD_CORNER: IVec2 = IVec2::new(2, 4);
/// The piece that bounces forever, and the piece that spins forever.
const BOUNCE_CELL: IVec2 = IVec2::new(5, 1);
const SPIN_CELL: IVec2 = IVec2::new(5, 2);
const STATUS_POSITION: IVec2 = IVec2::new(2, 14);
const STATUS_WIDTH: u32 = 60;
const POP_SECONDS: f32 = 0.15;
const FADE_SECONDS: f32 = 0.3;
const BUMP_SECONDS: f32 = 0.12;
const FLASH_SECONDS: f32 = 0.3;
const SHAKE_PIXELS: f32 = 2.0;
const SHAKE_SECONDS: f32 = 0.3;
const BOUNCE_PIXELS: f32 = 3.0;
const BOUNCE_SECONDS: f32 = 0.6;
const SPIN_TURNS_PER_SECOND: f32 = 0.5;
const BOARD_COLOR: Color = Color::srgb(0.1, 0.12, 0.2);
const STATUS_PAINT: CellPaint = CellPaint::new(Color::WHITE, Color::BLACK);
const PIECE_STYLES: [(char, Color); 4] = [
    ('@', Color::srgb(1.0, 0.45, 0.4)),
    ('#', Color::srgb(0.45, 0.95, 0.5)),
    ('%', Color::srgb(0.5, 0.75, 1.0)),
    ('&', Color::srgb(1.0, 0.7, 0.35)),
];
/// The stack effect that T switches on: a blue mix and some fade, on the glyphs and the board.
const STACK_EFFECT: LayerEffect = LayerEffect::both(
    ColorEffect::NEUTRAL
        .with_mix(Color::srgb(0.2, 0.4, 1.0), 0.5)
        .with_alpha(0.7),
);
/// The four steps to a neighbor cell.
const NEIGHBOR_STEPS: [IVec2; 4] = [IVec2::NEG_X, IVec2::X, IVec2::NEG_Y, IVec2::Y];

/// One piece on the board.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct Piece;

/// Marks the stack that holds the board and the text.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct EffectsStack;

/// Marks the board layer that the pieces sit on.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct EffectsBoard;

/// Marks the text layer.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct EffectsText;

/// The scene's state. It is game state, so savestates keep it.
#[derive(Resource, Reflect, Debug, Clone, Default, PartialEq, Eq)]
#[reflect(Resource, Default)]
struct PieceEffectsDemo {
    /// The board cell that Enter and F act on.
    cursor: IVec2,
    /// Effects that ended since the scene opened.
    finished_effects: u32,
}

/// Registers the piece effects scene.
pub fn register(app: &mut App) {
    app.init_resource::<PieceEffectsDemo>()
        .register_saved_resource::<PieceEffectsDemo>()
        .register_saved_component::<Piece>()
        .register_saved_component::<EffectsStack>()
        .register_saved_component::<EffectsBoard>()
        .register_saved_component::<EffectsText>()
        .add_observer(count_finished_effect)
        .add_observer(on_board_click)
        .add_systems(OnEnter(SCREEN), spawn_piece_effects)
        .add_systems(
            Update,
            (
                move_cursor,
                vanish_at_cursor,
                shake_and_flash_at_cursor,
                toggle_stack_effect,
                write_status,
            )
                .chain()
                .run_if(in_state(SCREEN)),
        );
}

fn spawn_piece_effects(mut commands: Commands, fonts: Res<GlyphFonts>) -> Result {
    let mut text = TextOverlay::new(&fonts, &DRAWING_FONT, SCREEN_COLUMNS, SCREEN_ROWS)?;
    text.label(
        IVec2::new(2, 1),
        "GridPop, GridFade, GridBump, GridShake, GridFlash, GridBounce, and GridSpin",
    );
    text.label(
        IVec2::new(11, 4),
        "Click    pop, fade, and remove a piece; its neighbors bump",
    );
    text.label(IVec2::new(11, 5), "Arrows   move the cursor (shown below)");
    text.label(
        IVec2::new(11, 6),
        "Enter    pop, fade, and remove the cursor's piece",
    );
    text.label(
        IVec2::new(11, 7),
        "F        shake and flash the cursor's piece",
    );
    text.label(
        IVec2::new(11, 8),
        "T        toggle a stack color effect (pieces follow it)",
    );
    text.label(
        IVec2::new(11, 9),
        "The right column: one piece bounces, one spins",
    );
    commands.insert_resource(PieceEffectsDemo::default());
    let mut stack = commands.spawn((
        Name::new(format!("{NAME} stack")),
        GridStack,
        EffectsStack,
        LayerEffect::NEUTRAL,
        StackCellFont::new(DRAWING_FONT),
        Transform::from_translation(SCENE_TOP_LEFT),
        DemoScreenContent,
        Saved,
    ));
    let board = stack.push_layer((
        Name::new(format!("{NAME} board")),
        EffectsBoard,
        TerminalGrid::from(build_board()),
        DRAWING_FONT,
        LayerBounds::cells(
            BOARD_CORNER.x,
            BOARD_CORNER.y,
            BOARD_COLUMNS.cast_unsigned(),
            BOARD_ROWS.cast_unsigned(),
        ),
    ));
    stack.push_layer((
        Name::new(format!("{NAME} text")),
        EffectsText,
        text.into_layer(),
    ));
    for y in 0..BOARD_ROWS {
        for x in 0..BOARD_COLUMNS {
            let cell = IVec2::new(x, y);
            let (character, color) = style_at(cell);
            let mut piece = commands.spawn((
                Piece,
                GridGlyph::new(character, color),
                GridCell::at(cell),
                ChildOf(board),
                Saved,
            ));
            if cell == BOUNCE_CELL {
                piece.insert(GridBounce::forever(BOUNCE_PIXELS, BOUNCE_SECONDS));
            } else if cell == SPIN_CELL {
                piece.insert(GridSpin::forever(SPIN_TURNS_PER_SECOND));
            }
        }
    }
    Ok(())
}

fn build_board() -> GridCanvas {
    GridCanvas::new(
        BOARD_COLUMNS.cast_unsigned(),
        BOARD_ROWS.cast_unsigned(),
        Cell::new(' ', Color::WHITE, BOARD_COLOR),
    )
}

/// The look of the piece at `cell`: a fixed pattern, so every run starts the same.
fn style_at(cell: IVec2) -> (char, Color) {
    let kind = (cell.x.unsigned_abs() * 3 + cell.y.unsigned_abs() * 5) as usize;
    PIECE_STYLES[kind % PIECE_STYLES.len()]
}

fn inside_board(cell: IVec2) -> bool {
    cell.cmpge(IVec2::ZERO).all() && cell.cmplt(IVec2::new(BOARD_COLUMNS, BOARD_ROWS)).all()
}

/// The piece at `cell`, if there is one.
fn piece_at(pieces: &Query<(Entity, &GridCell), With<Piece>>, cell: IVec2) -> Option<Entity> {
    pieces
        .iter()
        .find(|(_, piece_cell)| piece_cell.cell() == cell)
        .map(|(piece, _)| piece)
}

/// Pops the piece at `cell` and fades it out (the fade despawns it), and bumps each neighbor
/// toward it.
fn vanish_piece_at(
    cell: IVec2,
    pieces: &Query<(Entity, &GridCell), With<Piece>>,
    mut commands: Commands,
) {
    let Some(piece) = piece_at(pieces, cell) else {
        return;
    };
    commands.entity(piece).insert((
        GridPop::new(POP_SECONDS),
        GridFade::out(FADE_SECONDS).then_despawn(),
    ));
    for step in NEIGHBOR_STEPS {
        if let Some(neighbor) = piece_at(pieces, cell + step) {
            commands
                .entity(neighbor)
                .insert(GridBump::toward(-step, BUMP_SECONDS));
        }
    }
}

/// A click on the board picks the piece under the pointer and moves the cursor there.
fn on_board_click(
    click: On<CellClicked>,
    boards: Query<(), With<EffectsBoard>>,
    pieces: Query<(Entity, &GridCell), With<Piece>>,
    mut demo: ResMut<PieceEffectsDemo>,
    mut commands: Commands,
) {
    // Other scenes' grids send cell events to this observer too.
    if !boards.contains(click.layer) {
        return;
    }
    demo.cursor = click.cell;
    vanish_piece_at(click.cell, &pieces, commands.reborrow());
}

/// Counts every effect that ran to its end, for the status line.
fn count_finished_effect(_done: On<GridEffectFinished>, mut demo: ResMut<PieceEffectsDemo>) {
    demo.finished_effects += 1;
}

/// The arrow keys move the cursor one cell and keep it on the board.
fn move_cursor(keys: Res<ButtonInput<KeyCode>>, mut demo: ResMut<PieceEffectsDemo>) {
    let steps = [
        (KeyCode::ArrowLeft, IVec2::NEG_X),
        (KeyCode::ArrowRight, IVec2::X),
        (KeyCode::ArrowUp, IVec2::NEG_Y),
        (KeyCode::ArrowDown, IVec2::Y),
    ];
    for (key, direction) in steps {
        let moved = demo.cursor + direction;
        if keys.just_pressed(key) && inside_board(moved) {
            demo.cursor = moved;
        }
    }
}

fn vanish_at_cursor(
    keys: Res<ButtonInput<KeyCode>>,
    demo: Res<PieceEffectsDemo>,
    pieces: Query<(Entity, &GridCell), With<Piece>>,
    mut commands: Commands,
) {
    if keys.just_pressed(KeyCode::Enter) {
        vanish_piece_at(demo.cursor, &pieces, commands.reborrow());
    }
}

fn shake_and_flash_at_cursor(
    keys: Res<ButtonInput<KeyCode>>,
    demo: Res<PieceEffectsDemo>,
    pieces: Query<(Entity, &GridCell), With<Piece>>,
    mut commands: Commands,
) {
    if !keys.just_pressed(KeyCode::KeyF) {
        return;
    }
    if let Some(piece) = piece_at(&pieces, demo.cursor) {
        commands.entity(piece).insert((
            GridShake::new(SHAKE_PIXELS, SHAKE_SECONDS),
            GridFlash::new(Color::WHITE, FLASH_SECONDS),
        ));
    }
}

/// T switches the stack's color effect on and off.
fn toggle_stack_effect(
    keys: Res<ButtonInput<KeyCode>>,
    mut effect: Single<&mut LayerEffect, With<EffectsStack>>,
) {
    if keys.just_pressed(KeyCode::KeyT) {
        **effect = if **effect == LayerEffect::NEUTRAL {
            STACK_EFFECT
        } else {
            LayerEffect::NEUTRAL
        };
    }
}

/// The status line: how many pieces are left, where the cursor is, and how many effects ended.
fn status_text(pieces_left: usize, demo: &PieceEffectsDemo) -> String {
    format!(
        "Pieces left: {pieces_left}  cursor: {},{}  effects done: {}",
        demo.cursor.x, demo.cursor.y, demo.finished_effects
    )
}

fn write_status(
    demo: Res<PieceEffectsDemo>,
    pieces: Query<(), With<Piece>>,
    mut text: Single<GridWriter, With<EffectsText>>,
) {
    text.write_truncated_text(
        TextLine::new(
            IVec2::new(STATUS_POSITION.x * 2, STATUS_POSITION.y),
            STATUS_WIDTH,
        ),
        &format!(
            "{:<width$}",
            status_text(pieces.iter().count(), &demo),
            width = STATUS_WIDTH as usize
        ),
        STATUS_PAINT,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_cells_on_the_board_are_inside() {
        assert!(inside_board(IVec2::ZERO));
        assert!(inside_board(IVec2::new(BOARD_COLUMNS - 1, BOARD_ROWS - 1)));
        assert!(!inside_board(IVec2::NEG_X));
        assert!(!inside_board(IVec2::new(BOARD_COLUMNS, 0)));
        assert!(!inside_board(IVec2::new(0, BOARD_ROWS)));
    }

    #[test]
    fn the_status_line_counts_pieces_names_the_cursor_and_counts_effects() {
        let mut demo = PieceEffectsDemo::default();
        assert_eq!(
            status_text(24, &demo),
            "Pieces left: 24  cursor: 0,0  effects done: 0"
        );
        demo.cursor = IVec2::new(1, 1);
        demo.finished_effects = 6;
        assert_eq!(
            status_text(23, &demo),
            "Pieces left: 23  cursor: 1,1  effects done: 6"
        );
    }

    #[test]
    fn the_special_pieces_are_on_the_board() {
        assert!(inside_board(BOUNCE_CELL));
        assert!(inside_board(SPIN_CELL));
        assert_ne!(BOUNCE_CELL, SPIN_CELL);
    }

    #[test]
    fn the_scene_fits_the_screen() {
        const { assert!(BOARD_CORNER.x + BOARD_COLUMNS <= SCREEN_COLUMNS.cast_signed()) };
        const { assert!(BOARD_CORNER.y + BOARD_ROWS <= SCREEN_ROWS.cast_signed()) };
        // The status line's text columns are twice the drawing columns.
        const { assert!(STATUS_POSITION.x.cast_unsigned() * 2 + STATUS_WIDTH <= SCREEN_COLUMNS * 2) };
    }
}
