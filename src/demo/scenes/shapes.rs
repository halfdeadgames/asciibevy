//! Circles, diamonds, squares, and an outline, drawn with the font's cell aspect.

use bevy::prelude::*;

use crate::{
    demo::{DemoError, DemoScene, DemoScreen, SCENE_TOP_LEFT, label, spawn_grid},
    terminal::{
        Cell, CenteredShape, DistanceMeasure, DrawTarget, GlyphFonts, GridCanvas, GridFont,
        ShapeFill,
    },
};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::Shapes);
const SHAPES_FONT: GridFont = GridFont::SAIKSISTT_8X16;
const COLUMNS: u32 = 30;
const ROWS: u32 = 13;
// A full block reads as a solid shape, where '#' leaves gaps between rows.
const SHAPE_GLYPH: char = '█';
const RADIUS_SMALL: f32 = 2.0;
const RADIUS_LARGE: f32 = 4.0;
const ROUND_CELL_ASPECT: f32 = 1.0;
const UPPER_CENTER_ROW: u32 = 4;
const LOWER_CENTER_ROW: u32 = 10;
const UPPER_LABEL_ROW: u32 = 1;
const LOWER_LABEL_ROW: u32 = 7;
const CIRCLE_COLOR: Color = Color::srgb(0.4, 0.9, 1.0);
const CORRECTED_COLOR: Color = Color::srgb(0.5, 1.0, 0.5);
const DIAMOND_COLOR: Color = Color::srgb(1.0, 0.6, 0.2);
const SQUARE_COLOR: Color = Color::srgb(1.0, 0.4, 0.9);
const OUTLINE_COLOR: Color = Color::srgb(1.0, 1.0, 0.4);

/// A labeled shape: the label sits at (`label_x`, `label_y`) and the shape is drawn in `color`.
struct ShapeExample {
    label: &'static str,
    label_x: u32,
    label_y: u32,
    shape: CenteredShape,
    fill: ShapeFill,
    color: Color,
}

/// Registers the shapes scene.
pub fn register(app: &mut App) {
    app.add_systems(OnEnter(SCREEN), spawn_shapes_demo);
}

fn spawn_shapes_demo(mut commands: Commands, glyph_fonts: Res<GlyphFonts>) -> Result {
    let font = glyph_fonts
        .get(&SHAPES_FONT)
        .ok_or(DemoError::FontNotLoaded(SHAPES_FONT))?;
    spawn_grid(
        &mut commands,
        "Shapes demo",
        build_shapes_demo(font.cell_aspect()),
        SHAPES_FONT,
        SCENE_TOP_LEFT,
    );
    Ok(())
}

fn build_shapes_demo(cell_aspect: f32) -> GridCanvas {
    let mut grid = GridCanvas::new(COLUMNS, ROWS, Cell::default());
    label(&mut grid, 0, 0, "Shapes demo");
    for example in shape_examples(cell_aspect) {
        draw_shape_example(&mut grid, &example);
    }
    grid
}

/// The upper pair shows the same circle with and without the font's aspect, and the lower row
/// shows the three measures at the font's aspect.
fn shape_examples(corrected_aspect: f32) -> [ShapeExample; 5] {
    let large = |center_x, measure| {
        CenteredShape::new(
            UVec2::new(center_x, LOWER_CENTER_ROW),
            RADIUS_LARGE,
            corrected_aspect,
            measure,
        )
    };
    [
        ShapeExample {
            label: "Aspect 1",
            label_x: 0,
            label_y: UPPER_LABEL_ROW,
            shape: CenteredShape::circle(
                UVec2::new(2, UPPER_CENTER_ROW),
                RADIUS_SMALL,
                ROUND_CELL_ASPECT,
            ),
            fill: ShapeFill::Filled,
            color: CIRCLE_COLOR,
        },
        ShapeExample {
            label: "Corrected",
            label_x: 12,
            label_y: UPPER_LABEL_ROW,
            shape: CenteredShape::circle(
                UVec2::new(16, UPPER_CENTER_ROW),
                RADIUS_SMALL,
                corrected_aspect,
            ),
            fill: ShapeFill::Filled,
            color: CORRECTED_COLOR,
        },
        ShapeExample {
            label: "Diamond",
            label_x: 0,
            label_y: LOWER_LABEL_ROW,
            shape: large(4, DistanceMeasure::Manhattan),
            fill: ShapeFill::Filled,
            color: DIAMOND_COLOR,
        },
        ShapeExample {
            label: "Square",
            label_x: 10,
            label_y: LOWER_LABEL_ROW,
            shape: large(14, DistanceMeasure::Chebyshev),
            fill: ShapeFill::Filled,
            color: SQUARE_COLOR,
        },
        ShapeExample {
            label: "Outline",
            label_x: 20,
            label_y: LOWER_LABEL_ROW,
            shape: large(24, DistanceMeasure::Euclidean),
            fill: ShapeFill::Outlined,
            color: OUTLINE_COLOR,
        },
    ]
}

fn draw_shape_example(grid: &mut GridCanvas, example: &ShapeExample) {
    label(grid, example.label_x, example.label_y, example.label);
    grid.draw_shape(
        example.shape,
        example.fill,
        Cell::new(SHAPE_GLYPH, example.color, Color::BLACK),
    );
}
