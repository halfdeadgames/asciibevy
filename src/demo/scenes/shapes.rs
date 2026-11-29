//! Circles, diamonds, squares, and an outline, drawn with the font's cell aspect.
//!
//! The aspect comparison lives on its own half-width grid: on the square cells of the drawing
//! font, a circle with and without the aspect correction would look the same.

use bevy::prelude::*;

use crate::{
    demo::{
        DRAWING_FONT, DemoError, DemoScene, DemoScreen, OverlayFont, SCENE_TOP_LEFT, TextLayer,
        label, spawn_grid, spawn_grid_pair,
    },
    terminal::{
        Cell, CellPaint, CenteredShape, DistanceMeasure, DrawTarget, GlyphFonts, GridCanvas,
        ShapeFill,
    },
};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::Shapes);
const COLUMNS: u32 = 29;
const ROWS: u32 = 11;
const PAIR_COLUMNS: u32 = 21;
const PAIR_ROWS: u32 = 7;
/// Drawing columns of space between the shapes grid and the aspect pair grid.
const PAIR_GAP_COLUMNS: u32 = 1;
// A full block reads as a solid shape, where '#' leaves gaps between rows.
const SHAPE_GLYPH: char = '█';
const RADIUS_SMALL: f32 = 2.0;
const RADIUS_LARGE: f32 = 4.0;
const ROUND_CELL_ASPECT: f32 = 1.0;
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
    let drawing_loaded = fonts
        .get(&DRAWING_FONT)
        .ok_or(DemoError::FontNotLoaded(DRAWING_FONT))?;
    let drawing_aspect = drawing_loaded.cell_aspect();
    let pair_offset_x = ((COLUMNS + PAIR_GAP_COLUMNS) * drawing_loaded.cell_size().x) as f32;
    let overlay_font = OverlayFont::resolve(&fonts, &DRAWING_FONT)?;
    let pair_aspect = fonts
        .get(overlay_font.font())
        .ok_or_else(|| DemoError::FontNotLoaded(overlay_font.font().clone()))?
        .cell_aspect();
    let mut text = TextLayer::new(&overlay_font, COLUMNS, ROWS);
    let drawing = build_shapes_demo(&mut text, drawing_aspect);
    spawn_grid_pair(
        commands.reborrow(),
        "Shapes demo",
        DRAWING_FONT,
        drawing,
        text,
    );
    spawn_grid(
        &mut commands,
        "Shapes aspect pair",
        build_aspect_pair(pair_aspect),
        overlay_font.font().clone(),
        SCENE_TOP_LEFT + Vec3::new(pair_offset_x, 0.0, 0.0),
    );
    Ok(())
}

fn build_shapes_demo(text: &mut TextLayer, aspect: f32) -> GridCanvas {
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
            shape: CenteredShape::circle(
                IVec2::new(2, PAIR_CENTER_ROW),
                RADIUS_SMALL,
                ROUND_CELL_ASPECT,
            ),
            fill: ShapeFill::Filled,
            color: CIRCLE_COLOR,
        },
        ShapeExample {
            label: "Corrected",
            label_column: 12,
            label_row: PAIR_LABEL_ROW,
            shape: CenteredShape::circle(
                IVec2::new(16, PAIR_CENTER_ROW),
                RADIUS_SMALL,
                corrected_aspect,
            ),
            fill: ShapeFill::Filled,
            color: CORRECTED_COLOR,
        },
    ]
}

/// The three distance measures at the font's aspect.
fn measure_examples(aspect: f32) -> [ShapeExample; 3] {
    let large = |center_column, measure| {
        CenteredShape::new(
            IVec2::new(center_column, CENTER_ROW),
            RADIUS_LARGE,
            aspect,
            measure,
        )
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
