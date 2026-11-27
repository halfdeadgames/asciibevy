//! Boxes whose lines meet in different styles.

use bevy::prelude::*;

use super::{
    JUNCTION_STYLES, draw_scene_box, draw_scene_horizontal_line, draw_scene_vertical_line,
};
use crate::{
    demo::{
        BOX_FOREGROUND, DRAWING_FONT, DemoScene, DemoScreen, OverlayFont, TextLayer,
        spawn_grid_pair,
    },
    terminal::{Cell, CellRectangle, DrawTarget, GlyphFonts, GridCanvas, LineStyle},
};

const SCREEN: DemoScreen = DemoScreen::Scene(DemoScene::MixedBorders);
const BOX_WIDTH: u32 = 12;
const BOX_HEIGHT: u32 = 5;

const TABLE_LABEL_WIDTH: u32 = 14;
const TABLE_COLUMN_PITCH: u32 = 16;
const TABLE_ROW_PITCH: u32 = 6;
const TABLE_HEADER_ROW: u32 = 1;
const TABLE_FIRST_ROW: u32 = 2;
const TABLE_BOTTOM: u32 = TABLE_FIRST_ROW + 2 * TABLE_ROW_PITCH + BOX_HEIGHT;

const CUSTOM_JOINS_COLUMN: u32 = 62;
const CUSTOM_JOINS_WIDTH: u32 = 12;

const CORNERS_LABEL_ROW: u32 = TABLE_BOTTOM + 1;
const CORNERS_FIRST_ROW: u32 = CORNERS_LABEL_ROW + 1;
// Room for the longest label, "Double top and bottom, heavy sides" (17 drawing columns).
const CORNERS_COLUMN_PITCH: u32 = 18;
const CORNERS_ROW_PITCH: u32 = BOX_HEIGHT + 2;
const CORNERS_PER_ROW: u32 = 3;
const CORNER_BAND_COUNT: u32 = 2;

const COLUMNS: u32 = CUSTOM_JOINS_COLUMN + CUSTOM_JOINS_WIDTH;
const ROWS: u32 = CORNERS_FIRST_ROW + CORNER_BAND_COUNT * CORNERS_ROW_PITCH - 1;

/// Registers the mixed borders scene.
pub fn register(app: &mut App) {
    app.add_systems(OnEnter(SCREEN), spawn_mixed_borders);
}

fn spawn_mixed_borders(mut commands: Commands, fonts: Res<GlyphFonts>) -> Result {
    let overlay_font = OverlayFont::resolve(&fonts, &DRAWING_FONT)?;
    let mut text = TextLayer::new(&overlay_font, COLUMNS, ROWS);
    let drawing = build_mixed_borders(&mut text);
    spawn_grid_pair(
        commands.reborrow(),
        "Mixed borders",
        DRAWING_FONT,
        drawing,
        text,
    );
    Ok(())
}

fn build_mixed_borders(text: &mut TextLayer) -> GridCanvas {
    let mut grid = GridCanvas::new(COLUMNS, ROWS, Cell::default());
    draw_frame_and_divider_table(&mut grid, text);
    draw_custom_joins(&mut grid, text);
    draw_mixed_corners(&mut grid, text);
    grid
}

fn draw_frame_and_divider_table(grid: &mut GridCanvas, text: &mut TextLayer) {
    text.label(0, 0, "Frame and divider");
    for (column_index, (name, _)) in (0u32..).zip(JUNCTION_STYLES) {
        let x = TABLE_LABEL_WIDTH + column_index * TABLE_COLUMN_PITCH;
        text.label(x, TABLE_HEADER_ROW, &format!("{name} divider"));
    }
    for (row_index, (row_name, frame)) in (0u32..).zip(JUNCTION_STYLES) {
        let y = TABLE_FIRST_ROW + row_index * TABLE_ROW_PITCH;
        text.label(0, y + BOX_HEIGHT / 2, &format!("{row_name} frame"));
        for (column_index, (_, divider)) in (0u32..).zip(JUNCTION_STYLES) {
            let x = TABLE_LABEL_WIDTH + column_index * TABLE_COLUMN_PITCH;
            let rectangle =
                CellRectangle::new(x.cast_signed(), y.cast_signed(), BOX_WIDTH, BOX_HEIGHT);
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
        rectangle.x,
        rectangle.y + (rectangle.height / 2).cast_signed(),
        rectangle.width,
        divider,
    );
    draw_scene_vertical_line(
        grid,
        rectangle.x + (rectangle.width / 2).cast_signed(),
        rectangle.y,
        rectangle.height,
        divider,
    );
}

/// A double box split by heavy lines, so heavy meets double at four tees that only the fonts'
/// custom junction glyphs can draw.
fn draw_custom_joins(grid: &mut GridCanvas, text: &mut TextLayer) {
    text.label(CUSTOM_JOINS_COLUMN, 0, "Custom joins");
    let frame = CellRectangle::new(CUSTOM_JOINS_COLUMN.cast_signed(), 1, CUSTOM_JOINS_WIDTH, 7);
    draw_scene_box(grid, frame, LineStyle::Double);
    draw_scene_horizontal_line(grid, frame.x, frame.y + 3, frame.width, LineStyle::Heavy);
    let vertical_lines = [
        (frame.x + 4, LineStyle::Single),
        (frame.x + 8, LineStyle::Heavy),
    ];
    for (x, style) in vertical_lines {
        draw_scene_vertical_line(grid, x, frame.y, frame.height, style);
    }
}

fn draw_mixed_corners(grid: &mut GridCanvas, text: &mut TextLayer) {
    text.label(0, CORNERS_LABEL_ROW, "Mixed corners");
    for (name, rectangle, top_and_bottom, sides) in mixed_corner_boxes() {
        draw_mixed_corner_box(grid, rectangle, top_and_bottom, sides);
        text.label(
            rectangle.x.cast_unsigned(),
            rectangle.y.cast_unsigned() + BOX_HEIGHT,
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
    (0u32..).zip(pairs).map(
        |(index, ((top_and_bottom_name, top_and_bottom), (sides_name, sides)))| {
            let column = index % CORNERS_PER_ROW;
            let band = index / CORNERS_PER_ROW;
            let name = format!(
                "{top_and_bottom_name} top and bottom, {} sides",
                sides_name.to_lowercase()
            );
            let rectangle = CellRectangle::new(
                (column * CORNERS_COLUMN_PITCH).cast_signed(),
                (CORNERS_FIRST_ROW + band * CORNERS_ROW_PITCH).cast_signed(),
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
    grid.draw_box_with_side_styles(
        rectangle,
        top_and_bottom,
        sides,
        BOX_FOREGROUND,
        Color::BLACK,
    );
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
        let overlay_font = OverlayFont {
            font: GridFont::SAIKSISTT_8X16,
            column_scale: 2,
        };
        let mut text = TextLayer::new(&overlay_font, COLUMNS, ROWS);
        draw_mixed_corners(&mut grid, &mut text);
        let boxes: Vec<_> = mixed_corner_boxes().collect();
        assert_eq!(boxes.len(), 6);
        for (name, rectangle, _, _) in boxes {
            let (left, top) = (rectangle.x.cast_unsigned(), rectangle.y.cast_unsigned());
            let right = left + rectangle.width - 1;
            let bottom = top + rectangle.height - 1;
            for (x, y) in [(left, top), (right, top), (left, bottom), (right, bottom)] {
                let glyph = grid.get(x, y).map(|cell| cell.glyph);
                assert!(
                    glyph.is_some_and(is_corner_glyph),
                    "{name}: corner {x},{y} is {glyph:?}"
                );
            }
        }
    }
}
