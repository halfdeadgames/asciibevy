//! Sliding pieces: an 8 by 8 board of glyph pieces that slide between cells, as a puzzle or board
//! game would build it.
//!
//! Every piece is an entity of its own with a `GridGlyph`, a `GridCell`, and a `ChildOf` the board
//! layer. The arrow keys select a piece, and W, A, S, and D slide it one cell: the piece in the way
//! slides the other way, so the two swap. Space swaps the piece with the one in the opposite corner,
//! a long slide that crosses the board. A key pressed while pieces move starts a new `GridSlide`
//! from where each piece is drawn. A status line shows the last `GridSlideFinished` that an
//! observer saw.
//!
//! A piece has no cell of its own: `GlyphsOnCells` finds the pieces on the selected cell and the
//! target cell, counting a sliding piece at its slide's target, so a swap pressed mid-slide still
//! picks the pieces that are heading to those cells.
//!
//! The panel at the bottom is a layer clipped by a `Panel`; the C key slides a glyph in and out of
//! its right edge, so the glyph is cut off by the clip while it moves.
//!
//! Mocks caller tasks P1 (a match puzzle: an 8 by 8 board of pieces that slide) and P2 (a
//! chess-like board: a piece moves with an animation).

use asciibevy::{prelude::*, save_state::SaveStateAppExt};
use bevy::{
    ecs::reflect::{ReflectComponent, ReflectResource},
    prelude::*,
};

use crate::demo::{DRAWING_FONT, DemoScene, DemoScreen, DemoScreenContent, SCENE_TOP_LEFT};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::SlidingPieces);
const NAME: &str = "Sliding pieces";
/// The scene is 79 by 43 cells of 16 by 16 pixels.
const SCREEN_COLUMNS: u32 = 79;
const SCREEN_ROWS: u32 = 43;
const BOARD_SIDE: i32 = 8;
/// The board's top-left cell in stack cells.
const BOARD_CORNER: IVec2 = IVec2::new(2, 4);
/// The clip window: 6 by 3 cells at the bottom left of the scene.
const CLIP_RECTANGLE: CellRectangle = CellRectangle::new(2, 16, 6, 3);
/// The cell of the clip window's glyph when it is inside, and when it is out of the window.
const CLIP_INSIDE_CELL: IVec2 = IVec2::new(4, 1);
const CLIP_OUTSIDE_CELL: IVec2 = IVec2::new(6, 1);
const STATUS_POSITION: IVec2 = IVec2::new(2, 13);
const STATUS_WIDTH: u32 = 80;
const SLIDE_SECONDS: f32 = 0.25;
const SWAP_SECONDS: f32 = 0.6;
const CLIP_SECONDS: f32 = 0.8;
const SELECTED_COLOR: Color = Color::srgb(1.0, 0.95, 0.3);
const CLIP_GLYPH_COLOR: Color = Color::srgb(1.0, 0.8, 0.2);
const LIGHT_SQUARE: Color = Color::srgb(0.18, 0.2, 0.28);
const DARK_SQUARE: Color = Color::srgb(0.1, 0.12, 0.2);
const BOARD_BOUNDS: LayerBounds = LayerBounds::cells(
    BOARD_CORNER.x,
    BOARD_CORNER.y,
    BOARD_SIDE.cast_unsigned(),
    BOARD_SIDE.cast_unsigned(),
);
/// The look of each kind of piece.
const PIECE_STYLES: [(char, Color); 4] = [
    ('@', Color::srgb(1.0, 0.45, 0.4)),
    ('#', Color::srgb(0.45, 0.95, 0.5)),
    ('%', Color::srgb(0.5, 0.75, 1.0)),
    ('&', Color::srgb(1.0, 0.7, 0.35)),
];
const STATUS_PAINT: CellPaint = CellPaint::new(Color::WHITE, Color::BLACK);

/// One piece. Where it stands is its glyph's `GridCell`, or its slide's target while it moves,
/// found with `GlyphsOnCells`.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct Piece {
    kind: u32,
}

/// Marks the board layer that the pieces sit on.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct PiecesBoard;

/// Marks the text layer.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct PiecesText;

/// The glyph in the clip window, and whether it was last sent outside.
#[derive(Component, Reflect, Default, Debug)]
#[reflect(Component, Default)]
struct ClipGlyph {
    outside: bool,
}

/// The scene's state. It is game state, so savestates keep it.
#[derive(Resource, Reflect, Debug, Clone, Default, PartialEq, Eq)]
#[reflect(Resource, Default)]
struct SlidingPiecesDemo {
    /// The cell of the selected piece.
    selected: IVec2,
    /// Slides that ended since the scene opened.
    finished_slides: u32,
    /// The character of the glyph whose slide ended last.
    last_character: Option<char>,
    /// The cell that glyph ended on.
    last_cell: IVec2,
}

/// Registers the sliding pieces scene.
pub fn register(app: &mut App) {
    app.init_resource::<SlidingPiecesDemo>()
        .register_saved_resource::<SlidingPiecesDemo>()
        .register_saved_component::<Piece>()
        .register_saved_component::<PiecesBoard>()
        .register_saved_component::<PiecesText>()
        .register_saved_component::<ClipGlyph>()
        .add_observer(record_finished_slide)
        .add_systems(OnEnter(SCREEN), spawn_sliding_pieces)
        .add_systems(
            Update,
            (
                select_piece,
                slide_selected_piece,
                slide_clip_glyph,
                color_pieces,
                write_status,
            )
                .chain()
                .run_if(in_state(SCREEN)),
        );
}

fn spawn_sliding_pieces(mut commands: Commands, fonts: Res<GlyphFonts>) -> Result {
    let mut text = TextOverlay::new(&fonts, &DRAWING_FONT, SCREEN_COLUMNS, SCREEN_ROWS)?;
    text.label(
        IVec2::new(2, 1),
        "GridGlyph, GridCell, and GridSlide: pieces that slide between cells",
    );
    text.label(
        IVec2::new(13, 4),
        "Arrows  select a piece (it turns yellow)",
    );
    text.label(
        IVec2::new(13, 5),
        "W A S D  slide it one cell; the piece in the way slides back",
    );
    text.label(
        IVec2::new(13, 6),
        "Space    swap it with the piece in the opposite corner",
    );
    text.label(
        IVec2::new(13, 7),
        "C        slide the # in and out of the clip window",
    );
    text.label(IVec2::new(2, 15), "Clip window (a Panel)");
    commands.insert_resource(SlidingPiecesDemo::default());
    let mut stack = commands.spawn((
        Name::new(format!("{NAME} stack")),
        GridStack,
        StackCellFont::new(DRAWING_FONT),
        Transform::from_translation(SCENE_TOP_LEFT),
        DemoScreenContent,
        Saved,
    ));
    let board = stack.push_layer((
        Name::new(format!("{NAME} board")),
        PiecesBoard,
        TerminalGrid::from(build_board()),
        DRAWING_FONT,
        BOARD_BOUNDS,
    ));
    stack.push_layer((
        Name::new(format!("{NAME} text")),
        PiecesText,
        text.into_layer(),
    ));
    let clip_window = stack.push_layer((
        Name::new(format!("{NAME} clip window")),
        Panel::new(CLIP_RECTANGLE),
    ));
    for y in 0..BOARD_SIDE {
        for x in 0..BOARD_SIDE {
            spawn_piece(commands.reborrow(), board, IVec2::new(x, y));
        }
    }
    commands.spawn((
        ClipGlyph::default(),
        GridGlyph::new('#', CLIP_GLYPH_COLOR),
        GridCell::at(CLIP_INSIDE_CELL),
        ChildOf(clip_window),
        Saved,
    ));
    Ok(())
}

/// The pieces' kind at `cell`: a fixed pattern, so every run starts the same.
fn kind_at(cell: IVec2) -> u32 {
    (cell.x.unsigned_abs() * 3 + cell.y.unsigned_abs() * 5) % 4
}

fn style_of(kind: u32) -> (char, Color) {
    PIECE_STYLES[kind as usize % PIECE_STYLES.len()]
}

fn spawn_piece(mut commands: Commands, board: Entity, cell: IVec2) {
    let kind = kind_at(cell);
    let (character, color) = style_of(kind);
    commands.spawn((
        Piece { kind },
        GridGlyph::new(character, color),
        GridCell::at(cell),
        ChildOf(board),
        Saved,
    ));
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

/// The cell one step from `cell` toward `direction`, or `None` when it is off the board.
fn neighbor_cell(cell: IVec2, direction: IVec2) -> Option<IVec2> {
    let neighbor = cell + direction;
    inside_board(neighbor).then_some(neighbor)
}

/// The cell diagonally across the board from `cell`.
fn opposite_corner(cell: IVec2) -> IVec2 {
    IVec2::splat(BOARD_SIDE - 1) - cell
}

/// Records the glyph whose slide just ended, for the status line.
fn record_finished_slide(
    finished: On<GridSlideFinished>,
    glyphs: Query<(&GridGlyph, &GridCell)>,
    mut demo: ResMut<SlidingPiecesDemo>,
) -> Result {
    let (glyph, cell) = glyphs.get(finished.entity)?;
    demo.finished_slides += 1;
    demo.last_character = Some(glyph.character());
    demo.last_cell = cell.cell();
    Ok(())
}

/// The arrow keys move the selection one cell, and keep it on the board.
fn select_piece(keys: Res<ButtonInput<KeyCode>>, mut demo: ResMut<SlidingPiecesDemo>) {
    let steps = [
        (KeyCode::ArrowLeft, IVec2::NEG_X),
        (KeyCode::ArrowRight, IVec2::X),
        (KeyCode::ArrowUp, IVec2::NEG_Y),
        (KeyCode::ArrowDown, IVec2::Y),
    ];
    for (key, direction) in steps {
        if keys.just_pressed(key)
            && let Some(selected) = neighbor_cell(demo.selected, direction)
        {
            demo.selected = selected;
        }
    }
}

/// A swap that a key asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
struct SwapRequest {
    /// The cell the selected piece moves to.
    target: IVec2,
    seconds: f32,
    easing: EaseFunction,
}

/// The swap the keys pressed this frame ask for, if any. W, A, S, and D swap with a neighbor;
/// Space swaps with the opposite corner.
fn requested_swap(keys: &ButtonInput<KeyCode>, selected: IVec2) -> Option<SwapRequest> {
    if keys.just_pressed(KeyCode::Space) {
        return Some(SwapRequest {
            target: opposite_corner(selected),
            seconds: SWAP_SECONDS,
            easing: EaseFunction::CubicInOut,
        });
    }
    let directions = [
        (KeyCode::KeyA, IVec2::NEG_X),
        (KeyCode::KeyD, IVec2::X),
        (KeyCode::KeyW, IVec2::NEG_Y),
        (KeyCode::KeyS, IVec2::Y),
    ];
    directions.into_iter().find_map(|(key, direction)| {
        if !keys.just_pressed(key) {
            return None;
        }
        neighbor_cell(selected, direction).map(|target| SwapRequest {
            target,
            seconds: SLIDE_SECONDS,
            easing: EaseFunction::QuadraticOut,
        })
    })
}

/// Swaps the selected piece with the piece at the requested cell. Both get a `GridSlide` to the
/// other's cell, and the selection goes with the piece.
fn slide_selected_piece(
    keys: Res<ButtonInput<KeyCode>>,
    mut demo: ResMut<SlidingPiecesDemo>,
    board: Single<Entity, With<PiecesBoard>>,
    glyphs: GlyphsOnCells,
    mut commands: Commands,
) {
    let Some(request) = requested_swap(&keys, demo.selected) else {
        return;
    };
    let from = demo.selected;
    for (cell, to) in [(from, request.target), (request.target, from)] {
        if let Some(piece) = glyphs.top_at(*board, cell) {
            commands
                .entity(piece)
                .insert(GridSlide::to(to, request.seconds, request.easing));
        }
    }
    demo.selected = request.target;
}

/// The C key slides the clip window's glyph out through the window's right edge, and back.
fn slide_clip_glyph(
    keys: Res<ButtonInput<KeyCode>>,
    mut glyph: Single<(Entity, &mut ClipGlyph)>,
    mut commands: Commands,
) {
    if !keys.just_pressed(KeyCode::KeyC) {
        return;
    }
    let (entity, clip_glyph) = &mut *glyph;
    clip_glyph.outside = !clip_glyph.outside;
    let target = if clip_glyph.outside {
        CLIP_OUTSIDE_CELL
    } else {
        CLIP_INSIDE_CELL
    };
    commands.entity(*entity).insert(GridSlide::to(
        target,
        CLIP_SECONDS,
        EaseFunction::QuadraticOut,
    ));
}

/// Colors every piece by its kind, and the selected one in yellow.
fn color_pieces(
    demo: Res<SlidingPiecesDemo>,
    board: Single<Entity, With<PiecesBoard>>,
    glyphs: GlyphsOnCells,
    mut pieces: Query<(Entity, &Piece, &mut GridGlyph)>,
) {
    let selected = glyphs.top_at(*board, demo.selected);
    for (entity, piece, mut glyph) in &mut pieces {
        let color = if selected == Some(entity) {
            SELECTED_COLOR
        } else {
            style_of(piece.kind).1
        };
        if glyph.foreground() != color {
            glyph.set_foreground(color);
        }
    }
}

/// The status line: how many slides ended and which one ended last.
fn status_text(demo: &SlidingPiecesDemo) -> String {
    let Some(last_character) = demo.last_character else {
        return format!("Slides finished: {}  last: none", demo.finished_slides);
    };
    format!(
        "Slides finished: {}  last: {} at {},{}",
        demo.finished_slides, last_character, demo.last_cell.x, demo.last_cell.y
    )
}

fn write_status(demo: Res<SlidingPiecesDemo>, mut text: Single<GridWriter, With<PiecesText>>) {
    text.write_truncated_text(
        TextLine::new(
            IVec2::new(STATUS_POSITION.x * 2, STATUS_POSITION.y),
            STATUS_WIDTH,
        ),
        &format!(
            "{:<width$}",
            status_text(&demo),
            width = STATUS_WIDTH as usize
        ),
        STATUS_PAINT,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_neighbor_off_the_board_does_not_exist() {
        assert_eq!(neighbor_cell(IVec2::ZERO, IVec2::NEG_X), None);
        assert_eq!(neighbor_cell(IVec2::ZERO, IVec2::NEG_Y), None);
        assert_eq!(neighbor_cell(IVec2::ZERO, IVec2::X), Some(IVec2::new(1, 0)));
        let corner = IVec2::splat(BOARD_SIDE - 1);
        assert_eq!(neighbor_cell(corner, IVec2::X), None);
        assert_eq!(neighbor_cell(corner, IVec2::Y), None);
    }

    #[test]
    fn the_opposite_corner_mirrors_both_axes() {
        assert_eq!(opposite_corner(IVec2::ZERO), IVec2::splat(BOARD_SIDE - 1));
        assert_eq!(opposite_corner(IVec2::new(2, 5)), IVec2::new(5, 2));
    }

    #[test]
    fn every_kind_of_piece_appears_on_the_board() {
        let mut seen = [false; 4];
        for y in 0..BOARD_SIDE {
            for x in 0..BOARD_SIDE {
                seen[kind_at(IVec2::new(x, y)) as usize] = true;
            }
        }
        assert!(seen.iter().all(|&appears| appears));
    }

    #[test]
    fn keys_ask_for_a_swap_with_a_neighbor_or_the_opposite_corner() {
        let mut keys = ButtonInput::<KeyCode>::default();
        assert_eq!(requested_swap(&keys, IVec2::ZERO), None);
        keys.press(KeyCode::KeyD);
        let request = requested_swap(&keys, IVec2::ZERO);
        assert_eq!(request.map(|request| request.target), Some(IVec2::X));
        // A key that would leave the board asks for nothing.
        let mut leaving = ButtonInput::<KeyCode>::default();
        leaving.press(KeyCode::KeyA);
        assert_eq!(requested_swap(&leaving, IVec2::ZERO), None);
        let mut across = ButtonInput::<KeyCode>::default();
        across.press(KeyCode::Space);
        let request = requested_swap(&across, IVec2::new(1, 2));
        assert_eq!(
            request.map(|request| request.target),
            Some(IVec2::new(6, 5))
        );
    }

    #[test]
    fn the_status_line_counts_and_names_the_last_slide() {
        let mut demo = SlidingPiecesDemo::default();
        assert_eq!(status_text(&demo), "Slides finished: 0  last: none");
        demo.finished_slides = 2;
        demo.last_character = Some('@');
        demo.last_cell = IVec2::new(1, 0);
        assert_eq!(status_text(&demo), "Slides finished: 2  last: @ at 1,0");
    }

    #[test]
    fn the_scene_fits_the_screen() {
        const { assert!(BOARD_CORNER.x + BOARD_SIDE <= SCREEN_COLUMNS.cast_signed()) };
        const { assert!(BOARD_CORNER.y + BOARD_SIDE <= SCREEN_ROWS.cast_signed()) };
        const { assert!(CLIP_RECTANGLE.y + 3 <= SCREEN_ROWS.cast_signed()) };
        // The status line's text columns are twice the drawing columns.
        const { assert!(STATUS_POSITION.x.cast_unsigned() * 2 + STATUS_WIDTH <= SCREEN_COLUMNS * 2) };
    }
}
