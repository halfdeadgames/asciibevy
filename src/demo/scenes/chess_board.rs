//! Chess board: an 8 by 8 board of lettered pieces that slide, capture, and fill a list, as a
//! chess-like board game would build it.
//!
//! One `GridStack` holds three `Panel` layers: the board (with `PickEmptyCells`, so empty squares
//! can be clicked), a highlight layer over the same cells (an `OverlayLayer`, so clicks go through
//! to the board), and a captured-pieces panel with `WrappedText` in the 8 by 16 font. The stack has
//! a `FitToWindow`, so it is scaled and centered on any window. Every piece is a `GridGlyph` that
//! is a child of the board layer.
//!
//! Click one of your pieces (white moves first, then the sides take turns) to select it: its cell
//! and its legal moves are tinted green on the highlight layer. Click a tinted cell and the piece
//! slides there with a `GridSlide`. A piece that lands on an enemy piece captures it: the enemy is
//! despawned and the panel on the right gets a line such as `x P`. Clicking anywhere else clears
//! the selection. The moves are simple: no check, castling, en passant, or promotion.
//!
//! Mocks caller task P2 (a chess-like board: pick a piece, show its moves, slide it, list the
//! captures). It differs from the accepted dream code in these places:
//! - There is no `GridRow` and no `GridLayerOf`. The board, the highlights, and the captured panel
//!   are three `Panel` layers of one stack, and the highlights are an `OverlayLayer` over the
//!   board's rectangle. `FitToWindow` sits on the stack, not on the camera, and its size is the
//!   18 by 8 stack cells that the dream code passed (the board plus the 10 cell wide panel).
//! - The highlight layer is drawn through a `GridWriter` query, because a spawned `TerminalGrid`
//!   is read-only; `Cell::TRANSPARENT` and `set_background` are the dream code's calls.
//! - The tint has an alpha of 0.4 instead of 0.5, so the driver script can compare exact colors.
//! - `PieceCaptured` is an `EntityEvent` on the captured panel with an observer, not a `Message`
//!   (the batch rule that notices are events), and the observer calls `push_line`.
//! - The click observer is global and checks the layer of the `CellClicked`, so it keeps working
//!   after a savestate load (observers on an entity are not saved). The `Selection` resource is
//!   one field of `ChessGame`, which also holds whose turn it is and the captured letters, so a
//!   savestate keeps them. `WrappedText` is not saved, so a system builds it again from them.
//! - The squares are cells of the board layer and the pieces are letters (white ones in cream and
//!   black ones in red, because dark glyphs vanish on the dark squares), not chess symbols.

use std::collections::HashMap;

use asciibevy::{prelude::*, save_state::SaveStateAppExt};
use bevy::{
    ecs::reflect::{ReflectComponent, ReflectResource},
    prelude::*,
};

use crate::demo::{DRAWING_FONT, DemoScene, DemoScreen, DemoScreenContent};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::ChessBoard);
const NAME: &str = "Chess board";
const BOARD_SIDE: i32 = 8;
const BOARD_RECTANGLE: CellRectangle =
    CellRectangle::new(0, 0, BOARD_SIDE.cast_unsigned(), BOARD_SIDE.cast_unsigned());
/// The captured panel: 10 by 8 stack cells, right of the board.
const CAPTURED_RECTANGLE: CellRectangle =
    CellRectangle::new(BOARD_SIDE, 0, 10, BOARD_SIDE.cast_unsigned());
/// The smallest stack that `FitToWindow` keeps on screen: the board and the captured panel.
const MINIMUM_CELLS: UVec2 = UVec2::new(18, 8);
const CAPTURED_TITLE: &str = "Captured";
const SLIDE_SECONDS: f32 = 0.25;
const LIGHT_SQUARE: Color = Color::srgb(0.18, 0.2, 0.28);
const DARK_SQUARE: Color = Color::srgb(0.1, 0.12, 0.2);
const WHITE_PIECE: Color = Color::srgb(1.0, 1.0, 0.85);
const BLACK_PIECE: Color = Color::srgb(0.95, 0.4, 0.35);
const MOVE_TINT: Color = Color::srgba(0.2, 0.8, 0.2, 0.4);
const SELECTED_TINT: Color = Color::srgba(1.0, 0.8, 0.2, 0.4);
const BACK_RANK: [PieceKind; 8] = [
    PieceKind::Rook,
    PieceKind::Knight,
    PieceKind::Bishop,
    PieceKind::Queen,
    PieceKind::King,
    PieceKind::Bishop,
    PieceKind::Knight,
    PieceKind::Rook,
];
const ORTHOGONAL_STEPS: [IVec2; 4] = [IVec2::X, IVec2::NEG_X, IVec2::Y, IVec2::NEG_Y];
const DIAGONAL_STEPS: [IVec2; 4] = [
    IVec2::new(1, 1),
    IVec2::new(1, -1),
    IVec2::new(-1, 1),
    IVec2::new(-1, -1),
];
const ALL_STEPS: [IVec2; 8] = [
    IVec2::X,
    IVec2::NEG_X,
    IVec2::Y,
    IVec2::NEG_Y,
    IVec2::new(1, 1),
    IVec2::new(1, -1),
    IVec2::new(-1, 1),
    IVec2::new(-1, -1),
];
const KNIGHT_JUMPS: [IVec2; 8] = [
    IVec2::new(1, 2),
    IVec2::new(2, 1),
    IVec2::new(2, -1),
    IVec2::new(1, -2),
    IVec2::new(-1, -2),
    IVec2::new(-2, -1),
    IVec2::new(-2, 1),
    IVec2::new(-1, 2),
];

/// One of the two players. White starts at the bottom (rows 6 and 7) and moves up.
#[derive(Reflect, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[reflect(Default)]
enum Side {
    #[default]
    White,
    Black,
}

impl Side {
    const fn other(self) -> Self {
        match self {
            Self::White => Self::Black,
            Self::Black => Self::White,
        }
    }

    /// The row step of a pawn: up the board (toward row 0) for white, down for black.
    const fn forward(self) -> i32 {
        match self {
            Self::White => -1,
            Self::Black => 1,
        }
    }

    /// The row a pawn starts on, from where it may step two cells.
    const fn pawn_row(self) -> i32 {
        match self {
            Self::White => BOARD_SIDE - 2,
            Self::Black => 1,
        }
    }

    const fn color(self) -> Color {
        match self {
            Self::White => WHITE_PIECE,
            Self::Black => BLACK_PIECE,
        }
    }
}

/// The kind of a piece, which decides how it moves.
#[derive(Reflect, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[reflect(Default)]
enum PieceKind {
    King,
    Queen,
    Rook,
    Bishop,
    Knight,
    #[default]
    Pawn,
}

impl PieceKind {
    const fn letter(self) -> char {
        match self {
            Self::King => 'K',
            Self::Queen => 'Q',
            Self::Rook => 'R',
            Self::Bishop => 'B',
            Self::Knight => 'N',
            Self::Pawn => 'P',
        }
    }
}

/// One piece. Its cell is where it is meant to be; the glyph's own `GridCell` follows when the
/// piece's slide ends.
#[derive(Component, Reflect, Clone, Copy, Debug, Default, PartialEq)]
#[reflect(Component, Default)]
struct ChessPiece {
    kind: PieceKind,
    side: Side,
    cell: IVec2,
}

/// Marks the board layer that the pieces sit on and that clicks land on.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct ChessBoardLayer;

/// Marks the layer drawn above the board that tints the legal moves.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct ChessHighlights;

/// Marks the panel that lists the captured pieces.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct CapturedPanel;

/// The scene's state. It is game state, so savestates keep it.
#[derive(Resource, Reflect, Debug, Clone, Default, PartialEq, Eq)]
#[reflect(Resource, Default)]
struct ChessGame {
    /// The cell of the selected piece.
    selected: Option<IVec2>,
    /// The side that moves next.
    turn: Side,
    /// The letters of the captured pieces, in capture order.
    captured: Vec<char>,
}

/// A piece was captured. It is triggered on the captured panel, which lists it.
#[derive(EntityEvent, Clone, Debug)]
struct PieceCaptured {
    #[event_target]
    panel: Entity,
    glyph: char,
}

/// Registers the chess board scene.
pub fn register(app: &mut App) {
    app.init_resource::<ChessGame>()
        .register_saved_resource::<ChessGame>()
        .register_saved_component::<ChessPiece>()
        .register_saved_component::<ChessBoardLayer>()
        .register_saved_component::<ChessHighlights>()
        .register_saved_component::<CapturedPanel>()
        .add_observer(on_board_clicked)
        .add_observer(list_captured)
        .add_systems(OnEnter(SCREEN), spawn_chess_board)
        .add_systems(Update, restore_captured_text.run_if(in_state(SCREEN)));
}

fn spawn_chess_board(mut commands: Commands) {
    commands.insert_resource(ChessGame::default());
    let mut stack = commands.spawn((
        Name::new(format!("{NAME} stack")),
        GridStack,
        StackCellFont::new(DRAWING_FONT),
        FitToWindow::new(MINIMUM_CELLS),
        DemoScreenContent,
        Saved,
    ));
    let board = stack.push_layer((
        Name::new(format!("{NAME} board")),
        ChessBoardLayer,
        Panel::new(BOARD_RECTANGLE),
        TerminalGrid::from(build_board()),
        DRAWING_FONT,
        PickEmptyCells,
    ));
    stack.push_layer((
        Name::new(format!("{NAME} highlights")),
        ChessHighlights,
        OverlayLayer,
        Panel::new(BOARD_RECTANGLE),
        TerminalGrid::from(GridCanvas::new(
            BOARD_SIDE.cast_unsigned(),
            BOARD_SIDE.cast_unsigned(),
            Cell::TRANSPARENT,
        )),
        DRAWING_FONT,
    ));
    stack.push_layer((
        Name::new(format!("{NAME} captured")),
        CapturedPanel,
        Panel::new(CAPTURED_RECTANGLE),
        GridFont::SAIKSISTT_8X16,
        captured_text(&[]),
    ));
    for piece in starting_pieces() {
        spawn_piece(commands.reborrow(), board, piece);
    }
}

fn spawn_piece(mut commands: Commands, board: Entity, piece: ChessPiece) {
    commands.spawn((
        piece,
        GridGlyph::new(piece.kind.letter(), piece.side.color()),
        GridCell::at(piece.cell),
        ChildOf(board),
        Saved,
    ));
}

/// The 32 pieces of a new game.
fn starting_pieces() -> Vec<ChessPiece> {
    let mut pieces = Vec::new();
    for (column, kind) in (0..).zip(BACK_RANK) {
        for (side, back_row) in [(Side::Black, 0), (Side::White, BOARD_SIDE - 1)] {
            pieces.push(ChessPiece {
                kind,
                side,
                cell: IVec2::new(column, back_row),
            });
            pieces.push(ChessPiece {
                kind: PieceKind::Pawn,
                side,
                cell: IVec2::new(column, side.pawn_row()),
            });
        }
    }
    pieces
}

/// The board's checkered squares.
fn build_board() -> GridCanvas {
    let mut canvas = GridCanvas::new(
        BOARD_SIDE.cast_unsigned(),
        BOARD_SIDE.cast_unsigned(),
        Cell::new(' ', Color::WHITE, DARK_SQUARE),
    );
    for y in 0..BOARD_SIDE {
        for x in 0..BOARD_SIDE {
            let background = if (x + y) % 2 == 0 {
                LIGHT_SQUARE
            } else {
                DARK_SQUARE
            };
            canvas.set(IVec2::new(x, y), Cell::new(' ', Color::WHITE, background));
        }
    }
    canvas
}

fn inside_board(cell: IVec2) -> bool {
    cell.cmpge(IVec2::ZERO).all() && cell.cmplt(IVec2::splat(BOARD_SIDE)).all()
}

/// The cells `piece` may move to, given `side_at`, which says which side has a piece on a cell.
fn legal_moves(piece: ChessPiece, side_at: &impl Fn(IVec2) -> Option<Side>) -> Vec<IVec2> {
    match piece.kind {
        PieceKind::King => step_moves(piece, &ALL_STEPS, side_at),
        PieceKind::Knight => step_moves(piece, &KNIGHT_JUMPS, side_at),
        PieceKind::Rook => ray_moves(piece, &ORTHOGONAL_STEPS, side_at),
        PieceKind::Bishop => ray_moves(piece, &DIAGONAL_STEPS, side_at),
        PieceKind::Queen => ray_moves(piece, &ALL_STEPS, side_at),
        PieceKind::Pawn => pawn_moves(piece, side_at),
    }
}

/// One jump per step, onto the board and not onto a piece of the same side.
fn step_moves(
    piece: ChessPiece,
    steps: &[IVec2],
    side_at: &impl Fn(IVec2) -> Option<Side>,
) -> Vec<IVec2> {
    steps
        .iter()
        .map(|step| piece.cell + *step)
        .filter(|target| inside_board(*target) && side_at(*target) != Some(piece.side))
        .collect()
}

/// Every cell along each step direction, up to the first piece: an enemy there can be captured.
fn ray_moves(
    piece: ChessPiece,
    steps: &[IVec2],
    side_at: &impl Fn(IVec2) -> Option<Side>,
) -> Vec<IVec2> {
    let mut moves = Vec::new();
    for step in steps {
        let mut target = piece.cell + *step;
        while inside_board(target) {
            match side_at(target) {
                None => moves.push(target),
                Some(side) => {
                    if side != piece.side {
                        moves.push(target);
                    }
                    break;
                }
            }
            target += *step;
        }
    }
    moves
}

/// A pawn steps forward onto an empty cell (two from its start row) and captures diagonally.
fn pawn_moves(piece: ChessPiece, side_at: &impl Fn(IVec2) -> Option<Side>) -> Vec<IVec2> {
    let mut moves = Vec::new();
    let forward = IVec2::new(0, piece.side.forward());
    let one_step = piece.cell + forward;
    if inside_board(one_step) && side_at(one_step).is_none() {
        moves.push(one_step);
        let two_steps = one_step + forward;
        if piece.cell.y == piece.side.pawn_row() && side_at(two_steps).is_none() {
            moves.push(two_steps);
        }
    }
    for sideways in [IVec2::NEG_X, IVec2::X] {
        let target = one_step + sideways;
        if inside_board(target) && side_at(target) == Some(piece.side.other()) {
            moves.push(target);
        }
    }
    moves
}

/// The piece on `cell`, with its entity, if there is one.
fn piece_at(
    pieces: &Query<(Entity, &mut ChessPiece)>,
    cell: IVec2,
) -> Option<(Entity, ChessPiece)> {
    pieces
        .iter()
        .find(|(_, piece)| piece.cell == cell)
        .map(|(entity, piece)| (entity, *piece))
}

/// A click on the board: a click on a tinted cell moves the selected piece there (and captures
/// what stands on it), a click on a piece of the side to move selects it, and any other click
/// clears the selection.
fn on_board_clicked(
    click: On<CellClicked>,
    boards: Query<(), With<ChessBoardLayer>>,
    mut game: ResMut<ChessGame>,
    mut pieces: Query<(Entity, &mut ChessPiece)>,
    mut highlight_layers: Query<GridWriter, With<ChessHighlights>>,
    panels: Query<Entity, With<CapturedPanel>>,
    mut commands: Commands,
) -> Result {
    // Other scenes' layers send cell events to this observer too, and they have no highlight
    // layer or panel, so those are looked up only after this guard.
    if !boards.contains(click.layer) {
        return Ok(());
    }
    let mut highlights = highlight_layers.single_mut()?;
    let panel = panels.single()?;
    let cell = click.cell;
    let sides: HashMap<IVec2, Side> = pieces
        .iter()
        .map(|(_, piece)| (piece.cell, piece.side))
        .collect();
    let side_at = |position: IVec2| sides.get(&position).copied();
    let selected = game.selected.and_then(|from| piece_at(&pieces, from));
    highlights.clear(Cell::TRANSPARENT);
    if let Some((mover, piece)) = selected
        && legal_moves(piece, &side_at).contains(&cell)
    {
        if let Some((victim, captured)) = piece_at(&pieces, cell) {
            commands.entity(victim).despawn();
            commands.trigger(PieceCaptured {
                panel,
                glyph: captured.kind.letter(),
            });
        }
        pieces.get_mut(mover)?.1.cell = cell;
        commands
            .entity(mover)
            .insert(GridSlide::to(cell, SLIDE_SECONDS, EaseFunction::CubicOut));
        game.selected = None;
        game.turn = game.turn.other();
        return Ok(());
    }
    match piece_at(&pieces, cell) {
        Some((_, piece)) if piece.side == game.turn => {
            highlights.set_background(cell, SELECTED_TINT);
            for target in legal_moves(piece, &side_at) {
                highlights.set_background(target, MOVE_TINT);
            }
            game.selected = Some(cell);
        }
        _ => game.selected = None,
    }
    Ok(())
}

/// Adds a line such as `x P` to the captured panel, and remembers the letter for savestates.
fn list_captured(
    captured: On<PieceCaptured>,
    mut panels: Query<&mut WrappedText, With<CapturedPanel>>,
    mut game: ResMut<ChessGame>,
) -> Result {
    panels
        .get_mut(captured.panel)?
        .push_line(format!("x {}", captured.glyph));
    game.captured.push(captured.glyph);
    Ok(())
}

/// The panel's text: a title and one line per captured letter.
fn captured_text(glyphs: &[char]) -> WrappedText {
    let mut text = WrappedText::new(CAPTURED_TITLE);
    for glyph in glyphs {
        text.push_line(format!("x {glyph}"));
    }
    text
}

/// Gives the captured panel its text again after a savestate load, which does not keep
/// `WrappedText`.
fn restore_captured_text(
    game: Res<ChessGame>,
    panels: Query<Entity, (With<CapturedPanel>, Without<WrappedText>)>,
    mut commands: Commands,
) {
    for panel in &panels {
        commands.entity(panel).insert(captured_text(&game.captured));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn piece(kind: PieceKind, side: Side, x: i32, y: i32) -> ChessPiece {
        ChessPiece {
            kind,
            side,
            cell: IVec2::new(x, y),
        }
    }

    fn nobody(_: IVec2) -> Option<Side> {
        None
    }

    #[test]
    fn a_knight_in_the_corner_has_two_jumps() {
        let mut moves = legal_moves(piece(PieceKind::Knight, Side::White, 0, 0), &nobody);
        moves.sort_by_key(|cell| (cell.x, cell.y));
        assert_eq!(moves, [IVec2::new(1, 2), IVec2::new(2, 1)]);
    }

    #[test]
    fn a_king_steps_to_every_free_neighbor() {
        let corner = legal_moves(piece(PieceKind::King, Side::White, 0, 0), &nobody);
        assert_eq!(corner.len(), 3);
        let middle = legal_moves(piece(PieceKind::King, Side::White, 3, 3), &nobody);
        assert_eq!(middle.len(), 8);
    }

    #[test]
    fn a_queen_in_the_middle_reaches_27_cells_and_a_bishop_13() {
        let queen = legal_moves(piece(PieceKind::Queen, Side::White, 3, 3), &nobody);
        assert_eq!(queen.len(), 27);
        let bishop = legal_moves(piece(PieceKind::Bishop, Side::White, 3, 3), &nobody);
        assert_eq!(bishop.len(), 13);
    }

    #[test]
    fn a_rook_stops_before_its_own_piece_and_on_an_enemy() {
        let sides = |cell: IVec2| match (cell.x, cell.y) {
            (0, 3) => Some(Side::White),
            (3, 0) => Some(Side::Black),
            _ => None,
        };
        let moves = legal_moves(piece(PieceKind::Rook, Side::White, 0, 0), &sides);
        assert_eq!(moves.len(), 5);
        assert!(moves.contains(&IVec2::new(0, 2)));
        assert!(!moves.contains(&IVec2::new(0, 3)));
        assert!(moves.contains(&IVec2::new(3, 0)));
        assert!(!moves.contains(&IVec2::new(4, 0)));
    }

    #[test]
    fn a_pawn_steps_one_or_two_from_its_start_and_one_after() {
        let start = legal_moves(piece(PieceKind::Pawn, Side::White, 4, 6), &nobody);
        assert_eq!(start, [IVec2::new(4, 5), IVec2::new(4, 4)]);
        let moved = legal_moves(piece(PieceKind::Pawn, Side::White, 4, 4), &nobody);
        assert_eq!(moved, [IVec2::new(4, 3)]);
        let black = legal_moves(piece(PieceKind::Pawn, Side::Black, 3, 1), &nobody);
        assert_eq!(black, [IVec2::new(3, 2), IVec2::new(3, 3)]);
    }

    #[test]
    fn a_pawn_is_blocked_ahead_and_captures_only_enemies_diagonally() {
        let sides = |cell: IVec2| match (cell.x, cell.y) {
            (4 | 3, 5) => Some(Side::Black),
            (5, 5) => Some(Side::White),
            _ => None,
        };
        let moves = legal_moves(piece(PieceKind::Pawn, Side::White, 4, 6), &sides);
        assert_eq!(moves, [IVec2::new(3, 5)]);
    }

    #[test]
    fn a_pawn_on_the_last_row_has_no_moves() {
        assert!(legal_moves(piece(PieceKind::Pawn, Side::White, 4, 0), &nobody).is_empty());
    }

    #[test]
    fn a_new_game_has_32_pieces_and_a_king_each() {
        let pieces = starting_pieces();
        assert_eq!(pieces.len(), 32);
        for side in [Side::White, Side::Black] {
            let kings = pieces
                .iter()
                .filter(|piece| piece.side == side && piece.kind == PieceKind::King)
                .count();
            assert_eq!(kings, 1);
        }
        assert!(pieces.iter().all(|piece| inside_board(piece.cell)));
    }

    #[test]
    fn the_sides_take_turns() {
        assert_eq!(Side::White.other(), Side::Black);
        assert_eq!(Side::Black.other(), Side::White);
    }

    #[test]
    fn the_captured_text_has_a_title_and_a_line_per_capture() {
        assert_eq!(captured_text(&[]).markup(), Some("Captured"));
        assert_eq!(
            captured_text(&['P', 'N']).markup(),
            Some("Captured\nx P\nx N")
        );
    }

    #[test]
    fn the_scene_fits_the_minimum_size() {
        const { assert!(BOARD_SIDE <= CAPTURED_RECTANGLE.x) };
        const { assert!(BOARD_RECTANGLE.width <= MINIMUM_CELLS.x) };
        const {
            assert!(
                CAPTURED_RECTANGLE.x.cast_unsigned() + CAPTURED_RECTANGLE.width <= MINIMUM_CELLS.x
            )
        };
        const { assert!(CAPTURED_RECTANGLE.height <= MINIMUM_CELLS.y) };
    }
}
