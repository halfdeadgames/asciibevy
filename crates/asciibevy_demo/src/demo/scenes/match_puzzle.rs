//! Match puzzle: an 8 by 8 board of five kinds of pieces that fits a phone screen, as a match-three
//! puzzle would build it.
//!
//! One `Terminal` of 8 by 11 cells of 16 by 16 pixels, with a `FitToWindow`, holds two `Panel`
//! layers: a score panel of one row at row 1, with rows 0 and 2 left empty (a `WrappedText` in
//! the 8 by 16 font, centered with `TextAlignment::Center`), and the board panel on rows 3 to 10 (checkered background and
//! `PickEmptyCells`). Every piece is a `GridGlyph` that is a child of the board layer, and the
//! panel clips the glyphs that enter from above the board.
//!
//! Drag a piece onto a neighbor (a `CellDragEnd` on the board, from a mouse or a finger), or tap a
//! piece and then tap a neighbor (two `CellClicked`; the selected piece bounces). The two pieces
//! swap with two `GridSlide`s. If the swap makes no run of three or more in a row or column, the
//! pieces slide back. Otherwise the run pops and fades (`GridPop`, `GridFade`, and
//! `DespawnWhenDone`), the score grows by 10 for each piece, the pieces above fall with a
//! `GridSlide`, and new pieces slide in from above the board. A fall can make new runs, which clear
//! the same way. Input is ignored while pieces move. The P key (there is no hint on screen)
//! loads a practice board while nothing moves: the same layout every time, with one swap that
//! makes a run, so drive scripts know a swap to make.
//!
//! The game state is a saved resource (`MatchGame`) and the pieces are saved entities, so a
//! savestate keeps a game mid-animation. The starting board comes from the `General` stream of the
//! seeded random, and has no runs of three.
//!
//! Mocks caller task P1 (a match puzzle on a phone). It differs from the accepted dream code in
//! these places:
//! - A `Terminal` with two `Panel` layers and `FitToWindow` replaces the camera-level
//!   `TerminalViewFit` and `GridAnchor`: the score and the board are panels of one stack, and the
//!   stack is fitted to the window.
//! - The score is a `WrappedText` on a panel with `WrapRules::fill().aligned(..)`, not a
//!   `GridText` child with an anchor, and the label calls `set_text`, not `set`.
//! - Cells are `IVec2` (`GridCell::at`, `GridSlide::to`, and the pointer events all use it), not
//!   `UVec2`.
//! - `Cell::default()` stands for `Cell::BLANK`, and the board grid is a `GridCanvas` that is
//!   turned into the panel's grid, not `TerminalGrid::filled`.
//! - The drag and tap observers act on the pieces at once: there is no `PieceSwapRequested`
//!   message. The phase of the game (`Phase`) says what resolves next.
//! - The game waits for the pieces to stop (no `GridSlide` and no `DespawnWhenDone` is left) with
//!   one system, instead of counting `GridSlideFinished` events.
//! - `PieceKind::random(x, y)` is the `General` stream of the seeded random, and the matched pieces
//!   also fade (`GridFade::out`) before `DespawnWhenDone` removes them.
//! - The tapped or dragged piece is found with `GlyphsOnCells::top_at` on the board layer (a
//!   sliding piece counts at its target). The `Board` model that finds runs and falls still reads
//!   the `Piece` cells, because it must leave out the pieces that are fading.
//! - The practice board (P) is an addition: it gives a drive script a known swap.
//! - The score panel is one row tall, so the text sits in the middle of the rows above the board.

use std::fmt;

use asciibevy::{prelude::*, save_state::SaveStateAppExt};
use bevy::{
    ecs::reflect::{ReflectComponent, ReflectResource},
    prelude::*,
};
use rand::{RngExt as _, rngs::ChaCha8Rng};

use crate::{
    demo::{DRAWING_FONT, DemoScene, DemoScreen, DemoScreenContent},
    seeded_random::{RandomStream, RandomStreams},
};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::MatchPuzzle);
const NAME: &str = "Match puzzle";
const BOARD_SIDE: i32 = 8;
/// The board's first row: the rows above it are the score panel.
const BOARD_TOP: i32 = 3;
/// The score panel's one row, in the middle of the three rows above the board.
const SCORE_ROW: i32 = 1;
/// The whole screen: the board and the score panel above it.
const SCREEN_CELLS: UVec2 = UVec2::new(BOARD_SIDE.cast_unsigned(), 11);
/// The cells of the board, `BOARD_SIDE` times `BOARD_SIDE` (a test checks they agree).
const CELL_COUNT: usize = 64;
const MINIMUM_RUN: usize = 3;
const POINTS_PER_PIECE: u32 = 10;
const SWAP_SECONDS: f32 = 0.2;
const CLEAR_SECONDS: f32 = 0.15;
const FALL_CELLS_PER_SECOND: f32 = 12.0;
const SELECTED_BOUNCE_PIXELS: f32 = 4.0;
const SELECTED_BOUNCE_SECONDS: f32 = 0.5;
const LIGHT_SQUARE: Color = Color::srgb(0.18, 0.2, 0.28);
const DARK_SQUARE: Color = Color::srgb(0.1, 0.12, 0.2);

/// One of the five kinds of piece, each with its own character and color.
#[derive(Reflect, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[reflect(Default)]
enum PieceKind {
    #[default]
    Red,
    Green,
    Blue,
    Yellow,
    Purple,
}

impl PieceKind {
    const ALL: [Self; 5] = [
        Self::Red,
        Self::Green,
        Self::Blue,
        Self::Yellow,
        Self::Purple,
    ];

    const fn glyph(self) -> char {
        match self {
            Self::Red => '@',
            Self::Green => '#',
            Self::Blue => '%',
            Self::Yellow => '&',
            Self::Purple => '$',
        }
    }

    const fn color(self) -> Color {
        match self {
            Self::Red => Color::srgb(1.0, 0.45, 0.4),
            Self::Green => Color::srgb(0.45, 0.95, 0.5),
            Self::Blue => Color::srgb(0.5, 0.75, 1.0),
            Self::Yellow => Color::srgb(1.0, 0.85, 0.3),
            Self::Purple => Color::srgb(0.85, 0.55, 1.0),
        }
    }
}

/// One piece. Its cell is where it is meant to be; the glyph's own `GridCell` follows when the
/// piece's slide ends.
#[derive(Component, Reflect, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[reflect(Component, Default)]
struct Piece {
    kind: PieceKind,
    cell: IVec2,
}

/// Marks the board layer that the pieces sit on and that taps and drags land on.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct MatchBoard;

/// Marks the score panel.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct ScoreLabel;

/// What the game resolves next, once the pieces stop moving.
#[derive(Reflect, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[reflect(Default)]
enum Phase {
    /// Nothing moves: taps and drags are accepted.
    #[default]
    Idle,
    /// Two pieces slide into each other's cells. `matched` says whether that makes a run.
    Swapping {
        first: IVec2,
        second: IVec2,
        matched: bool,
    },
    /// The two pieces of a swap that made no run slide back.
    SwappingBack,
    /// The pieces of a run pop and fade.
    Clearing,
    /// The pieces above the gaps fall, and new pieces slide in.
    Falling,
}

/// The scene's state. It is game state, so savestates keep it.
#[derive(Resource, Reflect, Clone, Debug, Default, PartialEq, Eq)]
#[reflect(Resource, Default)]
struct MatchGame {
    score: u32,
    phase: Phase,
    /// The cell of the piece that was tapped and waits for a second tap.
    selected: Option<IVec2>,
}

/// Something the scene's own rules say cannot happen.
#[derive(Debug)]
enum PuzzleError {
    /// No kind of piece is allowed on a cell, which needs five kinds and at most two forbidden.
    NoKindAllowed,
    /// The board has no piece on a cell that must have one.
    NoPieceAt(IVec2),
}

impl fmt::Display for PuzzleError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoKindAllowed => write!(formatter, "no kind of piece is allowed on the cell"),
            Self::NoPieceAt(cell) => write!(formatter, "the board has no piece on cell {cell}"),
        }
    }
}

impl std::error::Error for PuzzleError {}

/// A piece that moves down to a lower cell of its column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Fall {
    from: IVec2,
    to: IVec2,
}

/// A new piece that slides from above the board to an empty cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Refill {
    target: IVec2,
    spawn: IVec2,
}

/// The kind on every cell of the board, as plain data that the rules work on.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Board {
    kinds: [Option<PieceKind>; CELL_COUNT],
}

impl Board {
    const fn empty() -> Self {
        Self {
            kinds: [None; CELL_COUNT],
        }
    }

    fn index(cell: IVec2) -> Option<usize> {
        if inside_board(cell) {
            usize::try_from(cell.y * BOARD_SIDE + cell.x).ok()
        } else {
            None
        }
    }

    fn get(&self, cell: IVec2) -> Option<PieceKind> {
        Self::index(cell).and_then(|index| self.kinds.get(index).copied().flatten())
    }

    /// Sets the kind of a cell on the board. A cell off the board changes nothing.
    fn set(&mut self, cell: IVec2, kind: Option<PieceKind>) {
        if let Some(slot) = Self::index(cell).and_then(|index| self.kinds.get_mut(index)) {
            *slot = kind;
        }
    }

    fn swapped(&self, first: IVec2, second: IVec2) -> Self {
        let mut board = self.clone();
        board.set(first, self.get(second));
        board.set(second, self.get(first));
        board
    }

    /// Every cell in a run of `MINIMUM_RUN` or more equal kinds, in a row or a column, once each.
    fn matched_cells(&self) -> Vec<IVec2> {
        let mut matched = Vec::new();
        for direction in [IVec2::X, IVec2::Y] {
            for start in all_cells() {
                let Some(kind) = self.get(start) else {
                    continue;
                };
                // Only a run's first cell counts it, so a long run is found once.
                if self.get(start - direction) == Some(kind) {
                    continue;
                }
                let run: Vec<IVec2> = (0_i32..)
                    .map(|step| start + direction * step)
                    .take_while(|cell| self.get(*cell) == Some(kind))
                    .collect();
                if run.len() >= MINIMUM_RUN {
                    for cell in run {
                        if !matched.contains(&cell) {
                            matched.push(cell);
                        }
                    }
                }
            }
        }
        matched
    }

    /// How the pieces fall to fill the gaps, and where new pieces enter. A new piece starts as
    /// many rows above the board as its column has gaps, so the pieces of a column follow each
    /// other in.
    fn plan_falls(&self) -> (Vec<Fall>, Vec<Refill>) {
        let mut falls = Vec::new();
        let mut refills = Vec::new();
        for x in 0..BOARD_SIDE {
            let mut free_row = BOARD_SIDE - 1;
            for y in (0..BOARD_SIDE).rev() {
                if self.get(IVec2::new(x, y)).is_some() {
                    if y != free_row {
                        falls.push(Fall {
                            from: IVec2::new(x, y),
                            to: IVec2::new(x, free_row),
                        });
                    }
                    free_row -= 1;
                }
            }
            let gaps = free_row + 1;
            for target_row in 0..=free_row {
                refills.push(Refill {
                    target: IVec2::new(x, target_row),
                    spawn: IVec2::new(x, target_row - gaps),
                });
            }
        }
        (falls, refills)
    }
}

fn inside_board(cell: IVec2) -> bool {
    cell.cmpge(IVec2::ZERO).all() && cell.cmplt(IVec2::splat(BOARD_SIDE)).all()
}

fn all_cells() -> impl Iterator<Item = IVec2> {
    (0..BOARD_SIDE).flat_map(|y| (0..BOARD_SIDE).map(move |x| IVec2::new(x, y)))
}

fn are_neighbors(first: IVec2, second: IVec2) -> bool {
    (first - second).abs().element_sum() == 1
}

fn score_text(score: u32) -> String {
    format!("Score: {score}")
}

/// A kind chosen with `rng` that is not one of `forbidden`.
fn pick_kind(rng: &mut ChaCha8Rng, forbidden: &[PieceKind]) -> Result<PieceKind, PuzzleError> {
    let allowed: Vec<PieceKind> = PieceKind::ALL
        .into_iter()
        .filter(|kind| !forbidden.contains(kind))
        .collect();
    if allowed.is_empty() {
        return Err(PuzzleError::NoKindAllowed);
    }
    let index = rng.random_range(0..allowed.len());
    allowed
        .get(index)
        .copied()
        .ok_or(PuzzleError::NoKindAllowed)
}

/// A full board with no run of three, filled row by row. A cell avoids the kind that two equal
/// cells to its left, and two above it, would turn into a run.
fn random_board(rng: &mut ChaCha8Rng) -> Result<Board, PuzzleError> {
    let mut board = Board::empty();
    for cell in all_cells() {
        let mut forbidden = Vec::new();
        for step in [IVec2::NEG_X, IVec2::NEG_Y] {
            let nearer = board.get(cell + step);
            if nearer.is_some() && nearer == board.get(cell + step * 2) {
                forbidden.extend(nearer);
            }
        }
        board.set(cell, Some(pick_kind(rng, &forbidden)?));
    }
    Ok(board)
}

/// The same board every time: kind `(x + 2 * y) % 5` with two cells changed. It has no run.
/// Swapping the cells (4, 0) and (4, 1) makes one run of three on row 0, and swapping (0, 7) and
/// (1, 7) makes none.
fn practice_board() -> Board {
    let mut board = Board::empty();
    for cell in all_cells() {
        let index = usize::try_from((cell.x + 2 * cell.y) % 5).ok();
        board.set(
            cell,
            index.and_then(|index| PieceKind::ALL.get(index).copied()),
        );
    }
    board.set(IVec2::new(3, 0), Some(PieceKind::Red));
    board.set(IVec2::new(4, 1), Some(PieceKind::Red));
    board
}

/// The board's checkered squares.
fn build_board() -> GridCanvas {
    let mut canvas = GridCanvas::new(
        BOARD_SIDE.cast_unsigned(),
        BOARD_SIDE.cast_unsigned(),
        Cell::default(),
    );
    for cell in all_cells() {
        let background = if (cell.x + cell.y) % 2 == 0 {
            LIGHT_SQUARE
        } else {
            DARK_SQUARE
        };
        canvas.set(cell, Cell::new(' ', Color::WHITE, background));
    }
    canvas
}

/// Registers the match puzzle scene.
pub fn register(app: &mut App) {
    app.init_resource::<MatchGame>()
        .register_saved_resource::<MatchGame>()
        .register_saved_component::<Piece>()
        .add_observer(on_board_dragged)
        .add_observer(on_board_clicked)
        .add_systems(OnEnter(SCREEN), spawn_match_puzzle)
        .add_systems(
            Update,
            (load_practice_board, advance_game, update_score_label)
                .chain()
                .run_if(in_state(SCREEN)),
        );
}

fn spawn_match_puzzle(mut commands: Commands, mut streams: ResMut<RandomStreams>) -> Result {
    commands.insert_resource(MatchGame::default());
    let screen = commands
        .spawn((
            Name::new(format!("{NAME} screen")),
            Terminal::new(SCREEN_CELLS, DRAWING_FONT),
            FitToWindow::new(SCREEN_CELLS),
            DemoScreenContent,
            Saved,
        ))
        .id();
    commands.spawn((
        Name::new(format!("{NAME} score")),
        ScoreLabel,
        Panel::new(CellRectangle::new(0, SCORE_ROW, SCREEN_CELLS.x, 1)),
        GridFont::SAIKSISTT_8X16,
        WrappedText::new(score_text(0))
            .with_rules(WrapRules::fill().aligned(TextAlignment::Center)),
        ChildOf(screen),
    ));
    let board = commands
        .spawn((
            Name::new(format!("{NAME} board")),
            MatchBoard,
            Panel::new(CellRectangle::new(
                0,
                BOARD_TOP,
                BOARD_SIDE.cast_unsigned(),
                BOARD_SIDE.cast_unsigned(),
            )),
            TerminalGrid::from(build_board()),
            PickEmptyCells,
            ChildOf(screen),
        ))
        .id();
    let start = random_board(streams.stream(RandomStream::General))?;
    spawn_pieces(commands.reborrow(), board, &start);
    Ok(())
}

/// Spawns a piece on every filled cell of `board`, as a child of the board layer.
fn spawn_pieces(mut commands: Commands<'_, '_>, board_layer: Entity, board: &Board) {
    for cell in all_cells() {
        if let Some(kind) = board.get(cell) {
            spawn_piece(commands.reborrow(), board_layer, kind, cell, cell);
        }
    }
}

/// Spawns a piece that belongs on `cell` and is drawn on `start` until it slides.
fn spawn_piece(
    mut commands: Commands<'_, '_>,
    board_layer: Entity,
    kind: PieceKind,
    cell: IVec2,
    start: IVec2,
) -> Entity {
    commands
        .spawn((
            Piece { kind, cell },
            GridGlyph::new(kind.glyph(), kind.color()),
            GridCell::at(start),
            ChildOf(board_layer),
            Saved,
        ))
        .id()
}

fn board_of(pieces: &Query<(Entity, &mut Piece)>) -> Board {
    let mut board = Board::empty();
    for (_, piece) in pieces {
        board.set(piece.cell, Some(piece.kind));
    }
    board
}

fn piece_entity_at(
    pieces: &Query<(Entity, &mut Piece)>,
    cell: IVec2,
) -> Result<Entity, PuzzleError> {
    pieces
        .iter()
        .find(|(_, piece)| piece.cell == cell)
        .map(|(entity, _)| entity)
        .ok_or(PuzzleError::NoPieceAt(cell))
}

/// The piece a tap or a drag named: the glyph on `cell` of the board layer. A piece that slides
/// counts at its target, which is the cell of its `Piece`.
fn glyph_at(
    glyphs: &GlyphsOnCells,
    board_layer: Entity,
    cell: IVec2,
) -> Result<Entity, PuzzleError> {
    glyphs
        .top_at(board_layer, cell)
        .ok_or(PuzzleError::NoPieceAt(cell))
}

/// Removes the bounce of the tapped piece and forgets the tap.
fn clear_selection(
    game: &mut MatchGame,
    glyphs: &GlyphsOnCells,
    board_layer: Entity,
    mut commands: Commands<'_, '_>,
) -> Result {
    if let Some(cell) = game.selected.take() {
        let entity = glyph_at(glyphs, board_layer, cell)?;
        commands.entity(entity).remove::<GridBounce>();
    }
    Ok(())
}

/// Makes the piece on `cell` bounce until the next tap.
fn select_piece(
    game: &mut MatchGame,
    glyphs: &GlyphsOnCells,
    board_layer: Entity,
    mut commands: Commands<'_, '_>,
    cell: IVec2,
) -> Result {
    let entity = glyph_at(glyphs, board_layer, cell)?;
    commands.entity(entity).insert(GridBounce::forever(
        SELECTED_BOUNCE_PIXELS,
        SELECTED_BOUNCE_SECONDS,
    ));
    game.selected = Some(cell);
    Ok(())
}

/// Swaps the cells of two pieces and slides each to its new cell.
fn exchange_cells(
    mut pieces: Query<'_, '_, (Entity, &mut Piece)>,
    mut commands: Commands<'_, '_>,
    first: Entity,
    second: Entity,
) -> Result {
    let first_cell = pieces.get(first)?.1.cell;
    let second_cell = pieces.get(second)?.1.cell;
    pieces.get_mut(first)?.1.cell = second_cell;
    pieces.get_mut(second)?.1.cell = first_cell;
    for (entity, target) in [(first, second_cell), (second, first_cell)] {
        commands.entity(entity).insert(GridSlide::to(
            target,
            SWAP_SECONDS,
            EaseFunction::QuadraticOut,
        ));
    }
    Ok(())
}

/// Starts the swap of two neighbors, and works out whether it makes a run.
fn start_swap(
    game: &mut MatchGame,
    mut pieces: Query<'_, '_, (Entity, &mut Piece)>,
    glyphs: &GlyphsOnCells,
    board_layer: Entity,
    commands: Commands<'_, '_>,
    first: IVec2,
    second: IVec2,
) -> Result {
    let first_entity = glyph_at(glyphs, board_layer, first)?;
    let second_entity = glyph_at(glyphs, board_layer, second)?;
    let matched = !board_of(&pieces)
        .swapped(first, second)
        .matched_cells()
        .is_empty();
    exchange_cells(pieces.reborrow(), commands, first_entity, second_entity)?;
    game.phase = Phase::Swapping {
        first,
        second,
        matched,
    };
    Ok(())
}

/// A drag from a piece to a neighbor swaps them. A drag anywhere else does nothing.
fn on_board_dragged(
    drag: On<CellDragEnd>,
    boards: Query<(), With<MatchBoard>>,
    mut game: ResMut<MatchGame>,
    glyphs: GlyphsOnCells,
    mut pieces: Query<(Entity, &mut Piece)>,
    mut commands: Commands,
) -> Result {
    if !boards.contains(drag.layer) || game.phase != Phase::Idle {
        return Ok(());
    }
    clear_selection(&mut game, &glyphs, drag.layer, commands.reborrow())?;
    if are_neighbors(drag.start_cell, drag.end_cell) {
        start_swap(
            &mut game,
            pieces.reborrow(),
            &glyphs,
            drag.layer,
            commands.reborrow(),
            drag.start_cell,
            drag.end_cell,
        )?;
    }
    Ok(())
}

/// A tap selects a piece. A second tap on a neighbor swaps the two, a tap on the selected piece
/// unselects it, and a tap anywhere else selects that piece instead.
fn on_board_clicked(
    click: On<CellClicked>,
    boards: Query<(), With<MatchBoard>>,
    mut game: ResMut<MatchGame>,
    glyphs: GlyphsOnCells,
    mut pieces: Query<(Entity, &mut Piece)>,
    mut commands: Commands,
) -> Result {
    if !boards.contains(click.layer) || game.phase != Phase::Idle {
        return Ok(());
    }
    let board_layer = click.layer;
    let tapped = click.cell;
    let Some(selected) = game.selected else {
        return select_piece(&mut game, &glyphs, board_layer, commands.reborrow(), tapped);
    };
    clear_selection(&mut game, &glyphs, board_layer, commands.reborrow())?;
    if are_neighbors(selected, tapped) {
        start_swap(
            &mut game,
            pieces.reborrow(),
            &glyphs,
            board_layer,
            commands.reborrow(),
            selected,
            tapped,
        )
    } else if selected == tapped {
        Ok(())
    } else {
        select_piece(&mut game, &glyphs, board_layer, commands.reborrow(), tapped)
    }
}

/// Replaces the pieces with the practice board while nothing moves.
fn load_practice_board(
    keys: Res<ButtonInput<KeyCode>>,
    mut game: ResMut<MatchGame>,
    pieces: Query<Entity, With<Piece>>,
    boards: Query<Entity, With<MatchBoard>>,
    mut commands: Commands,
) -> Result {
    if !keys.just_pressed(KeyCode::KeyP) || game.phase != Phase::Idle {
        return Ok(());
    }
    for piece in &pieces {
        commands.entity(piece).despawn();
    }
    spawn_pieces(commands.reborrow(), boards.single()?, &practice_board());
    *game = MatchGame::default();
    Ok(())
}

/// Pieces still sliding, or still popping and fading before they despawn.
type MovingPieces = Or<(With<GridSlide>, With<DespawnWhenDone>)>;

/// Moves the game on to its next phase once no piece slides, pops, or fades.
fn advance_game(
    mut game: ResMut<MatchGame>,
    moving: Query<(), MovingPieces>,
    mut pieces: Query<(Entity, &mut Piece)>,
    boards: Query<Entity, With<MatchBoard>>,
    mut streams: ResMut<RandomStreams>,
    mut commands: Commands,
) -> Result {
    if game.phase == Phase::Idle || !moving.is_empty() {
        return Ok(());
    }
    let phase = game.phase;
    match phase {
        Phase::Idle => {}
        Phase::Swapping {
            first,
            second,
            matched,
        } => {
            if matched {
                clear_matches(&mut game, &pieces, commands.reborrow())?;
            } else {
                let first_entity = piece_entity_at(&pieces, first)?;
                let second_entity = piece_entity_at(&pieces, second)?;
                exchange_cells(
                    pieces.reborrow(),
                    commands.reborrow(),
                    first_entity,
                    second_entity,
                )?;
                game.phase = Phase::SwappingBack;
            }
        }
        Phase::SwappingBack => game.phase = Phase::Idle,
        Phase::Clearing => {
            let rng = streams.stream(RandomStream::General);
            drop_pieces(
                &mut game,
                pieces.reborrow(),
                commands.reborrow(),
                boards.single()?,
                rng,
            )?;
        }
        Phase::Falling => {
            if !clear_matches(&mut game, &pieces, commands.reborrow())? {
                game.phase = Phase::Idle;
            }
        }
    }
    Ok(())
}

/// Pops and fades every piece in a run, scores them, and returns whether there was a run.
fn clear_matches(
    game: &mut MatchGame,
    pieces: &Query<(Entity, &mut Piece)>,
    mut commands: Commands<'_, '_>,
) -> Result<bool> {
    let matched = board_of(pieces).matched_cells();
    if matched.is_empty() {
        return Ok(false);
    }
    for cell in &matched {
        let entity = piece_entity_at(pieces, *cell)?;
        commands.entity(entity).remove::<Piece>().insert((
            GridPop::new(CLEAR_SECONDS),
            GridFade::out(CLEAR_SECONDS),
            DespawnWhenDone,
        ));
    }
    game.score += POINTS_PER_PIECE * u32::try_from(matched.len())?;
    game.phase = Phase::Clearing;
    Ok(true)
}

/// Slides the pieces above each gap down, and sends new pieces in from above the board.
fn drop_pieces(
    game: &mut MatchGame,
    mut pieces: Query<'_, '_, (Entity, &mut Piece)>,
    mut commands: Commands<'_, '_>,
    board_layer: Entity,
    rng: &mut ChaCha8Rng,
) -> Result {
    let (falls, refills) = board_of(&pieces).plan_falls();
    for fall in falls {
        let entity = piece_entity_at(&pieces, fall.from)?;
        pieces.get_mut(entity)?.1.cell = fall.to;
        commands
            .entity(entity)
            .insert(GridSlide::at_speed(fall.to, FALL_CELLS_PER_SECOND));
    }
    for refill in refills {
        let kind = pick_kind(rng, &[])?;
        let entity = spawn_piece(
            commands.reborrow(),
            board_layer,
            kind,
            refill.target,
            refill.spawn,
        );
        commands
            .entity(entity)
            .insert(GridSlide::at_speed(refill.target, FALL_CELLS_PER_SECOND));
    }
    game.phase = Phase::Falling;
    Ok(())
}

fn update_score_label(
    game: Res<MatchGame>,
    mut shown_score: Local<Option<u32>>,
    mut label: Single<&mut WrappedText, With<ScoreLabel>>,
) {
    if *shown_score != Some(game.score) {
        label.set_text(score_text(game.score));
        *shown_score = Some(game.score);
    }
}

#[cfg(test)]
mod tests {
    use rand::SeedableRng as _;

    use super::*;

    fn row_of(kind: PieceKind, from_x: i32, count: i32, y: i32) -> Board {
        let mut board = Board::empty();
        for x in from_x..from_x + count {
            board.set(IVec2::new(x, y), Some(kind));
        }
        board
    }

    #[test]
    fn an_empty_board_has_no_runs() {
        assert!(Board::empty().matched_cells().is_empty());
    }

    #[test]
    fn two_in_a_row_are_not_a_run() {
        assert!(row_of(PieceKind::Red, 2, 2, 5).matched_cells().is_empty());
    }

    #[test]
    fn three_in_a_row_are_a_run() {
        let matched = row_of(PieceKind::Blue, 2, 3, 5).matched_cells();
        assert_eq!(matched.len(), 3);
        for x in 2..5 {
            assert!(matched.contains(&IVec2::new(x, 5)));
        }
    }

    #[test]
    fn a_long_run_and_a_column_run_are_found_once_each() {
        let mut board = row_of(PieceKind::Green, 0, 5, 7);
        for y in 4..7 {
            board.set(IVec2::new(2, y), Some(PieceKind::Green));
        }
        // Five on the bottom row and three more above its third cell, which the column shares.
        assert_eq!(board.matched_cells().len(), 8);
    }

    #[test]
    fn the_board_has_one_cell_for_each_square() {
        assert_eq!(all_cells().count(), CELL_COUNT);
    }

    #[test]
    fn different_kinds_do_not_join_into_a_run() {
        let mut board = row_of(PieceKind::Red, 0, 2, 0);
        board.set(IVec2::new(2, 0), Some(PieceKind::Blue));
        board.set(IVec2::new(3, 0), Some(PieceKind::Red));
        assert!(board.matched_cells().is_empty());
    }

    #[test]
    fn the_practice_board_has_one_run_after_one_swap_and_none_after_another() {
        let board = practice_board();
        assert!(board.matched_cells().is_empty());
        let makes_a_run = board.swapped(IVec2::new(4, 0), IVec2::new(4, 1));
        let mut expected = vec![IVec2::new(3, 0), IVec2::new(4, 0), IVec2::new(5, 0)];
        let mut found = makes_a_run.matched_cells();
        let order = |cell: &IVec2| (cell.y, cell.x);
        expected.sort_by_key(order);
        found.sort_by_key(order);
        assert_eq!(found, expected);
        let makes_none = board.swapped(IVec2::new(0, 7), IVec2::new(1, 7));
        assert!(makes_none.matched_cells().is_empty());
    }

    #[test]
    fn a_random_board_is_full_and_has_no_runs_for_many_seeds() {
        for seed in 0..50 {
            let mut rng = ChaCha8Rng::seed_from_u64(seed);
            let board = random_board(&mut rng).expect("a kind is always allowed");
            assert!(all_cells().all(|cell| board.get(cell).is_some()), "{seed}");
            assert!(board.matched_cells().is_empty(), "{seed}");
        }
    }

    #[test]
    fn the_same_seed_gives_the_same_board() {
        let first = random_board(&mut ChaCha8Rng::seed_from_u64(7));
        let second = random_board(&mut ChaCha8Rng::seed_from_u64(7));
        assert_eq!(first.ok(), second.ok());
    }

    #[test]
    fn pieces_fall_into_the_gaps_below_them_and_new_ones_enter_from_above() {
        let mut board = practice_board();
        board.set(IVec2::new(2, 4), None);
        board.set(IVec2::new(2, 6), None);
        let (falls, refills) = board.plan_falls();
        // Rows 0 to 3 and row 5 of column 2 move down: 5 pieces.
        assert_eq!(falls.len(), 5);
        assert!(falls.contains(&Fall {
            from: IVec2::new(2, 5),
            to: IVec2::new(2, 6),
        }));
        assert!(falls.contains(&Fall {
            from: IVec2::new(2, 0),
            to: IVec2::new(2, 2),
        }));
        assert_eq!(
            refills,
            vec![
                Refill {
                    target: IVec2::new(2, 0),
                    spawn: IVec2::new(2, -2),
                },
                Refill {
                    target: IVec2::new(2, 1),
                    spawn: IVec2::new(2, -1),
                },
            ]
        );
    }

    #[test]
    fn only_orthogonal_neighbors_can_swap() {
        let cell = IVec2::new(3, 3);
        assert!(are_neighbors(cell, IVec2::new(4, 3)));
        assert!(are_neighbors(cell, IVec2::new(3, 2)));
        assert!(!are_neighbors(cell, IVec2::new(4, 4)));
        assert!(!are_neighbors(cell, IVec2::new(5, 3)));
        assert!(!are_neighbors(cell, cell));
    }

    #[test]
    fn the_five_kinds_look_different() {
        for first in PieceKind::ALL {
            for second in PieceKind::ALL {
                if first != second {
                    assert_ne!(first.glyph(), second.glyph());
                    assert_ne!(first.color(), second.color());
                }
            }
        }
    }
}
