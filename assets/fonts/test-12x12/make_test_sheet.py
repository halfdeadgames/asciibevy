"""Builds test-12x12.png: the first 256 Saiksistt 8x8 glyphs (Code Page 437 order) scaled to
12x12 cells, laid out 16 by 16 with a 2-pixel margin and 1-pixel spacing.

It exists to test loading a sheet with a margin, spacing, the built-in Code Page 437 order, and
a cell size that the Saiksistt fallback glyphs must be resized to. Run from the project root:
    python assets/fonts/test-12x12/make_test_sheet.py
"""

from pathlib import Path

from PIL import Image

SOURCE = Path("assets/fonts/saiksistt/saiksistt-8x8.png")
TARGET = Path("assets/fonts/test-12x12/test-12x12.png")
SOURCE_CELL = 8
TARGET_CELL = 12
COLUMNS = 16
ROWS = 16
MARGIN = 2
SPACING = 1


def main() -> None:
    source = Image.open(SOURCE).convert("RGBA")
    side = 2 * MARGIN + COLUMNS * TARGET_CELL + (COLUMNS - 1) * SPACING
    sheet = Image.new("RGBA", (side, side), (0, 0, 0, 0))
    for slot in range(COLUMNS * ROWS):
        row, column = divmod(slot, COLUMNS)
        glyph = source.crop(
            (
                column * SOURCE_CELL,
                row * SOURCE_CELL,
                (column + 1) * SOURCE_CELL,
                (row + 1) * SOURCE_CELL,
            )
        ).resize((TARGET_CELL, TARGET_CELL), Image.Resampling.NEAREST)
        left = MARGIN + column * (TARGET_CELL + SPACING)
        top = MARGIN + row * (TARGET_CELL + SPACING)
        sheet.paste(glyph, (left, top))
    sheet.save(TARGET)


if __name__ == "__main__":
    main()
