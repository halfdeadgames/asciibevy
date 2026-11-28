"""Builds the two color-keyed test sheets from test-12x12.png, with the same geometry (12x12
cells, 16 by 16, a 2-pixel margin, and 1-pixel spacing, in Code Page 437 order):

- test-12x12-keyed/test-12x12-keyed.png: a magenta (255, 0, 255) background, gaps, and margin,
  with dark gray (64, 64, 64) glyphs. It only becomes tintable when the loader turns the key
  color transparent and whitens the glyphs.
- test-12x12-colors/test-12x12-colors.png: the same magenta background, with multicolored glyphs:
  a body whose hue changes with the glyph's row in the sheet, and a dark outline around it. It
  tests keeping a sheet's own colors.

Run from the project root, after make_test_sheet.py:
    python assets/fonts/test-12x12-keyed/make_keyed_sheets.py
"""

import colorsys
from pathlib import Path

from PIL import Image

SOURCE = Path("assets/fonts/test-12x12/test-12x12.png")
KEYED_TARGET = Path("assets/fonts/test-12x12-keyed/test-12x12-keyed.png")
COLORS_TARGET = Path("assets/fonts/test-12x12-colors/test-12x12-colors.png")
KEY = (255, 0, 255, 255)
GRAY = (64, 64, 64, 255)
OUTLINE = (24, 16, 40, 255)
CELL = 12
COLUMNS = 16
ROWS = 16
MARGIN = 2
SPACING = 1


def cell_origin(slot: int) -> tuple[int, int]:
    row, column = divmod(slot, COLUMNS)
    return MARGIN + column * (CELL + SPACING), MARGIN + row * (CELL + SPACING)


def body_color(slot: int) -> tuple[int, int, int, int]:
    row = slot // COLUMNS
    red, green, blue = colorsys.hsv_to_rgb(row / ROWS, 0.65, 1.0)
    return round(red * 255), round(green * 255), round(blue * 255), 255


def main() -> None:
    source = Image.open(SOURCE).convert("RGBA")
    width, height = source.size
    keyed = Image.new("RGBA", (width, height), KEY)
    colors = Image.new("RGBA", (width, height), KEY)
    source_pixels = source.load()
    keyed_pixels = keyed.load()
    colors_pixels = colors.load()
    for slot in range(COLUMNS * ROWS):
        left, top = cell_origin(slot)

        def is_glyph(x: int, y: int) -> bool:
            inside = left <= x < left + CELL and top <= y < top + CELL
            return inside and source_pixels[x, y][3] > 0

        for y in range(top, top + CELL):
            for x in range(left, left + CELL):
                if is_glyph(x, y):
                    keyed_pixels[x, y] = GRAY
                    colors_pixels[x, y] = body_color(slot)
                elif any(
                    is_glyph(x + step_x, y + step_y)
                    for step_x, step_y in ((1, 0), (-1, 0), (0, 1), (0, -1))
                ):
                    colors_pixels[x, y] = OUTLINE
    KEYED_TARGET.parent.mkdir(parents=True, exist_ok=True)
    COLORS_TARGET.parent.mkdir(parents=True, exist_ok=True)
    keyed.save(KEYED_TARGET)
    colors.save(COLORS_TARGET)


if __name__ == "__main__":
    main()
