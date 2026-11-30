//! Boxes whose lines meet in different styles.

use bevy::prelude::*;
use bevy_save_state::Saved;

use super::{
    JUNCTION_STYLES, draw_scene_box, draw_scene_horizontal_line, draw_scene_vertical_line,
};
use crate::{
    demo::{BOX_PAINT, DRAWING_FONT, DemoScene, DemoScreen, DemoScreenContent, SCENE_TOP_LEFT},
    terminal::{
        Cell, CellRectangle, DrawTarget, GlyphFonts, GridCanvas, GridStack, LineStyle,
        TerminalGrid, TextOverlay,
    },
};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::MixedBorders);
const BOX_WIDTH: u32 = 12;
const BOX_HEIGHT: u32 = 5;

/// The height of a box as a row distance, for positions.
const BOX_HEIGHT_ROWS: i32 = BOX_HEIGHT.cast_signed();

const TABLE_LABEL_WIDTH: i32 = 14;
const TABLE_COLUMN_PITCH: i32 = 16;
const TABLE_ROW_PITCH: i32 = 6;
const TABLE_HEADER_ROW: i32 = 1;
const TABLE_FIRST_ROW: i32 = 2;
const TABLE_BOTTOM: i32 = TABLE_FIRST_ROW + 2 * TABLE_ROW_PITCH + BOX_HEIGHT_ROWS;

const CUSTOM_JOINS_COLUMN: i32 = 62;
const CUSTOM_JOINS_WIDTH: u32 = 12;

const CORNERS_LABEL_ROW: i32 = TABLE_BOTTOM + 1;
const CORNERS_FIRST_ROW: i32 = CORNERS_LABEL_ROW + 1;
// Room for the longest label, "Double top and bottom, heavy sides" (17 drawing columns).
const CORNERS_COLUMN_PITCH: i32 = 18;
const CORNERS_ROW_PITCH: i32 = BOX_HEIGHT_ROWS + 2;
const CORNERS_PER_ROW: i32 = 3;
const CORNER_BAND_COUNT: i32 = 2;

const COLUMNS: u32 = CUSTOM_JOINS_COLUMN.cast_unsigned() + CUSTOM_JOINS_WIDTH;
const ROWS: u32 = (CORNERS_FIRST_ROW + CORNER_BAND_COUNT * CORNERS_ROW_PITCH - 1).cast_unsigned();

/// Registers the mixed borders scene.
pub fn register(app: &mut App) {
    app.add_systems(OnEnter(SCREEN), spawn_mixed_borders);
}

fn spawn_mixed_borders(mut commands: Commands, fonts: Res<GlyphFonts>) -> Result {
    let mut text = TextOverlay::new(&fonts, &DRAWING_FONT, COLUMNS, ROWS)?;
    let drawing = build_mixed_borders(&mut text);
    commands.spawn((
        Name::new("Mixed borders stack"),
        GridStack,
        Transform::from_translation(SCENE_TOP_LEFT),
        DemoScreenContent,
        Saved,
        children![
            (
                Name::new("Mixed borders"),
                TerminalGrid::from(drawing),
                DRAWING_FONT
            ),
            (Name::new("Mixed borders text"), text.into_layer()),
        ],
    ));
    Ok(())
}

fn build_mixed_borders(text: &mut TextOverlay) -> GridCanvas {
    let mut grid = GridCanvas::new(COLUMNS, ROWS, Cell::default());
    draw_frame_and_divider_table(&mut grid, text);
    draw_custom_joins(&mut grid, text);
    draw_mixed_corners(&mut grid, text);
    grid
}

fn draw_frame_and_divider_table(grid: &mut GridCanvas, text: &mut TextOverlay) {
    text.label(IVec2::ZERO, "Frame and divider");
    for (column_index, (name, _)) in (0i32..).zip(JUNCTION_STYLES) {
        let x = TABLE_LABEL_WIDTH + column_index * TABLE_COLUMN_PITCH;
        text.label(IVec2::new(x, TABLE_HEADER_ROW), &format!("{name} divider"));
    }
    for (row_index, (row_name, frame)) in (0i32..).zip(JUNCTION_STYLES) {
        let y = TABLE_FIRST_ROW + row_index * TABLE_ROW_PITCH;
        text.label(
            IVec2::new(0, y + BOX_HEIGHT_ROWS / 2),
            &format!("{row_name} frame"),
        );
        for (column_index, (_, divider)) in (0i32..).zip(JUNCTION_STYLES) {
            let x = TABLE_LABEL_WIDTH + column_index * TABLE_COLUMN_PITCH;
            let rectangle = CellRectangle::new(x, y, BOX_WIDTH, BOX_HEIGHT);
            draw_divided_box(grid, rectangle, frame, divider);
        }
    }
}

fn draw_divided_box(
    grid: &mut GridCanvas,
    rectangle: CellRectangle,
    frame: LineStyle,
    divider: LineStyle,
) {
    draw_scene_box(grid, rectangle, frame);
    draw_scene_horizontal_line(
        grid,
        IVec2::new(
            rectangle.x,
            rectangle.y + (rectangle.height / 2).cast_signed(),
        ),
        rectangle.width,
        divider,
    );
    draw_scene_vertical_line(
        grid,
        IVec2::new(
            rectangle.x + (rectangle.width / 2).cast_signed(),
            rectangle.y,
        ),
        rectangle.height,
        divider,
    );
}

/// A double box split by heavy lines, so heavy meets double at four tees that only the fonts'
/// custom junction glyphs can draw.
fn draw_custom_joins(grid: &mut GridCanvas, text: &mut TextOverlay) {
    text.label(IVec2::new(CUSTOM_JOINS_COLUMN, 0), "Custom joins");
    let frame = CellRectangle::new(CUSTOM_JOINS_COLUMN, 1, CUSTOM_JOINS_WIDTH, 7);
    draw_scene_box(grid, frame, LineStyle::Double);
    draw_scene_horizontal_line(
        grid,
        IVec2::new(frame.x, frame.y + 3),
        frame.width,
        LineStyle::Heavy,
    );
    let vertical_lines = [
        (frame.x + 4, LineStyle::Single),
        (frame.x + 8, LineStyle::Heavy),
    ];
    for (x, style) in vertical_lines {
        draw_scene_vertical_line(grid, IVec2::new(x, frame.y), frame.height, style);
    }
}

fn draw_mixed_corners(grid: &mut GridCanvas, text: &mut TextOverlay) {
    text.label(IVec2::new(0, CORNERS_LABEL_ROW), "Mixed corners");
    for (name, rectangle, top_and_bottom, sides) in mixed_corner_boxes() {
        draw_mixed_corner_box(grid, rectangle, top_and_bottom, sides);
        text.label(
            IVec2::new(rectangle.x, rectangle.y + BOX_HEIGHT_ROWS),
            &name,
        );
    }
}

/// Every ordered pair of different styles with its label and where its box goes.
fn mixed_corner_boxes() -> impl Iterator<Item = (String, CellRectangle, LineStyle, LineStyle)> {
    let pairs = JUNCTION_STYLES.into_iter().flat_map(|top_and_bottom| {
        JUNCTION_STYLES
            .into_iter()
            .filter(move |sides| sides.1 != top_and_bottom.1)
            .map(move |sides| (top_and_bottom, sides))
    });
    (0i32..).zip(pairs).map(
        |(index, ((top_and_bottom_name, top_and_bottom), (sides_name, sides)))| {
            let column = index % CORNERS_PER_ROW;
            let band = index / CORNERS_PER_ROW;
            let name = format!(
                "{top_and_bottom_name} top and bottom, {} sides",
                sides_name.to_lowercase()
            );
            let rectangle = CellRectangle::new(
                column * CORNERS_COLUMN_PITCH,
                CORNERS_FIRST_ROW + band * CORNERS_ROW_PITCH,
                BOX_WIDTH,
                BOX_HEIGHT,
            );
            (name, rectangle, top_and_bottom, sides)
        },
    )
}

/// Top and bottom edges in `top_and_bottom`, left and right sides in `sides`.
fn draw_mixed_corner_box(
    grid: &mut GridCanvas,
    rectangle: CellRectangle,
    top_and_bottom: LineStyle,
    sides: LineStyle,
) {
    grid.draw_box_with_side_styles(rectangle, top_and_bottom, sides, BOX_PAINT);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::GridFont;

    const PLAIN_CORNERS: &str = "┌┍┎┏┐┑┒┓└┕┖┗┘┙┚┛╒╓╔╕╖╗╘╙╚╛╜╝";
    const CUSTOM_FIRST: u32 = 0xF_0000;

    /// Whether the glyph has exactly one vertical and one horizontal arm.
    fn is_corner_glyph(glyph: char) -> bool {
        if PLAIN_CORNERS.contains(glyph) {
            return true;
        }
        let Some(offset) = u32::from(glyph)
            .checked_sub(CUSTOM_FIRST)
            .filter(|&offset| offset < 256)
        else {
            return false;
        };
        let digits = [offset / 64 % 4, offset / 16 % 4, offset / 4 % 4, offset % 4];
        let present = |first: u32, second: u32| (first != 0) != (second != 0);
        present(digits[0], digits[1]) && present(digits[2], digits[3])
    }

    #[test]
    fn every_mixed_corner_is_a_corner_glyph() {
        let mut grid = GridCanvas::new(COLUMNS, ROWS, Cell::default());
        let mut text = TextOverlay::from_text_font(GridFont::SAIKSISTT_8X16, 2, COLUMNS, ROWS);
        draw_mixed_corners(&mut grid, &mut text);
        let boxes: Vec<_> = mixed_corner_boxes().collect();
        assert_eq!(boxes.len(), 6);
        for (name, rectangle, _, _) in boxes {
            let (left, top) = (rectangle.x, rectangle.y);
            let right = left + rectangle.width.cast_signed() - 1;
            let bottom = top + rectangle.height.cast_signed() - 1;
            for (x, y) in [(left, top), (right, top), (left, bottom), (right, bottom)] {
                let glyph = grid.get(IVec2::new(x, y)).map(|cell| cell.glyph);
                assert!(
                    glyph.is_some_and(is_corner_glyph),
                    "{name}: corner {x},{y} is {glyph:?}"
                );
            }
        }
    }
}
