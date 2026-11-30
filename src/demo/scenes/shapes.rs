//! Circles, diamonds, squares, and an outline, drawn with the font's cell aspect.
//!
//! The aspect comparison lives on its own half-width grid: on the square cells of the drawing
//! font, a circle with and without the aspect correction would look the same. That grid sits at a
//! cell of the shapes stack with `PlacedAtCell`.
//!
//! Mocks caller task P2 (a side panel beside a board).

use bevy::prelude::*;
use bevy_save_state::Saved;

use crate::{
    demo::{DRAWING_FONT, DemoScene, DemoScreen, DemoScreenContent, SCENE_TOP_LEFT, label},
    terminal::{
        Cell, CellPaint, CenteredShape, DistanceMeasure, DrawTarget, GlyphFonts, GridCanvas,
        GridStack, PlacedAtCell, ShapeFill, TerminalGrid, TextOverlay,
    },
};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::Shapes);
const COLUMNS: u32 = 29;
const ROWS: u32 = 11;
const PAIR_COLUMNS: u32 = 21;
const PAIR_ROWS: u32 = 7;
/// Drawing columns of space between the shapes grid and the aspect pair grid.
const PAIR_GAP_COLUMNS: u32 = 1;
/// The pair grid's cell in the stack's cells: right of the shapes grid, with a gap.
const PAIR_CELL: IVec2 = IVec2::new((COLUMNS + PAIR_GAP_COLUMNS).cast_signed(), 0);
// A full block reads as a solid shape, where '#' leaves gaps between rows.
const SHAPE_GLYPH: char = '█';
const RADIUS_SMALL: f32 = 2.0;
const RADIUS_LARGE: f32 = 4.0;
const PAIR_CENTER_ROW: i32 = 4;
const PAIR_LABEL_ROW: i32 = 1;
const CENTER_ROW: i32 = 6;
const LABEL_ROW: i32 = 1;
const CIRCLE_COLOR: Color = Color::srgb(0.4, 0.9, 1.0);
const CORRECTED_COLOR: Color = Color::srgb(0.5, 1.0, 0.5);
const DIAMOND_COLOR: Color = Color::srgb(1.0, 0.6, 0.2);
const SQUARE_COLOR: Color = Color::srgb(1.0, 0.4, 0.9);
const OUTLINE_COLOR: Color = Color::srgb(1.0, 1.0, 0.4);

/// A labeled shape: the label sits at (`label_column`, `label_row`) and the shape is drawn in
/// `color`.
struct ShapeExample {
    label: &'static str,
    label_column: i32,
    label_row: i32,
    shape: CenteredShape,
    fill: ShapeFill,
    color: Color,
}

/// Registers the shapes scene.
pub fn register(app: &mut App) {
    app.add_systems(OnEnter(SCREEN), spawn_shapes_demo);
}

fn spawn_shapes_demo(mut commands: Commands, fonts: Res<GlyphFonts>) -> Result {
    let drawing_aspect = fonts.cell_aspect(&DRAWING_FONT)?;
    let mut text = TextOverlay::new(&fonts, &DRAWING_FONT, COLUMNS, ROWS)?;
    let pair_font = text.font().clone();
    let pair_aspect = fonts.cell_aspect(&pair_font)?;
    let drawing = build_shapes_demo(&mut text, drawing_aspect);
    // The stack is spawned here and its entity kept, because the aspect pair needs the stack's
    // entity to sit at a cell of it.
    let stack_entity = commands
        .spawn((
            Name::new("Shapes demo stack"),
            GridStack,
            Transform::from_translation(SCENE_TOP_LEFT),
            DemoScreenContent,
            Saved,
            children![
                (
                    Name::new("Shapes demo"),
                    TerminalGrid::from(drawing),
                    DRAWING_FONT
                ),
                (Name::new("Shapes demo text"), text.into_layer()),
            ],
        ))
        .id();
    commands.spawn((
        Name::new("Shapes aspect pair"),
        TerminalGrid::from(build_aspect_pair(pair_aspect)),
        pair_font,
        Transform::from_translation(SCENE_TOP_LEFT),
        DemoScreenContent,
        Saved,
        PlacedAtCell::new(stack_entity, PAIR_CELL),
    ));
    Ok(())
}

fn build_shapes_demo(text: &mut TextOverlay, aspect: f32) -> GridCanvas {
    let mut grid = GridCanvas::new(COLUMNS, ROWS, Cell::default());
    text.label(IVec2::ZERO, "Shapes demo");
    for example in measure_examples(aspect) {
        let label_position = IVec2::new(example.label_column, example.label_row);
        text.label(label_position, example.label);
        draw_shape_example(&mut grid, &example);
    }
    grid
}

fn build_aspect_pair(corrected_aspect: f32) -> GridCanvas {
    let mut grid = GridCanvas::new(PAIR_COLUMNS, PAIR_ROWS, Cell::default());
    for example in aspect_examples(corrected_aspect) {
        label(
            &mut grid,
            IVec2::new(example.label_column, example.label_row),
            example.label,
        );
        draw_shape_example(&mut grid, &example);
    }
    grid
}

/// The same circle with and without the font's aspect.
fn aspect_examples(corrected_aspect: f32) -> [ShapeExample; 2] {
    [
        ShapeExample {
            label: "Aspect 1",
            label_column: 0,
            label_row: PAIR_LABEL_ROW,
            shape: CenteredShape::circle(IVec2::new(2, PAIR_CENTER_ROW), RADIUS_SMALL),
            fill: ShapeFill::Filled,
            color: CIRCLE_COLOR,
        },
        ShapeExample {
            label: "Corrected",
            label_column: 12,
            label_row: PAIR_LABEL_ROW,
            shape: CenteredShape::circle(IVec2::new(16, PAIR_CENTER_ROW), RADIUS_SMALL)
                .with_cell_aspect(corrected_aspect),
            fill: ShapeFill::Filled,
            color: CORRECTED_COLOR,
        },
    ]
}

/// The three distance measures at the font's aspect.
fn measure_examples(aspect: f32) -> [ShapeExample; 3] {
    let large = |center_column, measure| {
        CenteredShape::new(IVec2::new(center_column, CENTER_ROW), RADIUS_LARGE, measure)
            .with_cell_aspect(aspect)
    };
    [
        ShapeExample {
            label: "Diamond",
            label_column: 0,
            label_row: LABEL_ROW,
            shape: large(4, DistanceMeasure::Manhattan),
            fill: ShapeFill::Filled,
            color: DIAMOND_COLOR,
        },
        ShapeExample {
            label: "Square",
            label_column: 10,
            label_row: LABEL_ROW,
            shape: large(14, DistanceMeasure::Chebyshev),
            fill: ShapeFill::Filled,
            color: SQUARE_COLOR,
        },
        ShapeExample {
            label: "Outline",
            label_column: 20,
            label_row: LABEL_ROW,
            shape: large(24, DistanceMeasure::Euclidean),
            fill: ShapeFill::Outlined,
            color: OUTLINE_COLOR,
        },
    ]
}

fn draw_shape_example(grid: &mut GridCanvas, example: &ShapeExample) {
    grid.draw_shape(
        example.shape,
        example.fill,
        SHAPE_GLYPH,
        CellPaint::new(example.color, Color::BLACK),
    );
}
