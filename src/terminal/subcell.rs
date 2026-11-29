//! Drawing at sub-cell resolution: a canvas of dots that stamps itself onto a grid as Braille,
//! square-font dot, quadrant, or octant characters.
//!
//! A [`SubCellCanvas`] is a pixel-like surface whose dots are smaller than a grid cell. With a
//! [`SubCellGrid::TwoByFour`] canvas each cell holds 2 dots across and 4 down (the shape of Braille
//! and octant characters, which suit tall cells such as 8 by 16). With [`SubCellGrid::TwoByTwo`]
//! each cell holds 2 by 2 dots (quadrants and the square-font dots, which suit square cells).
//! Dot positions count from the canvas's top-left dot, `x` grows right and `y` grows down. Dots
//! outside the canvas are ignored, never an error.
//!
//! [`SubCellCanvas::stamp_onto`] writes one character per cell that has a dot. The fonts draw those
//! characters themselves: every font gets generated glyphs for them at load (see the `dot_shape`
//! field in [`GlyphSheetLayout`](super::glyph_sheet::GlyphSheetLayout)).
//!
//! # Bit order
//!
//! Inside a cell, dots are numbered row by row, left to right: bit 0 is the top-left dot, bit 1 the
//! one right of it, bit 2 the left dot of the second row, and so on. Quadrants, square-font dots,
//! and octants use that order directly. Braille uses Unicode's own order, which
//! [`pattern_character`] converts.

use bevy::prelude::*;

use super::{CellPaint, DrawTarget, LineSteps, line_cells};

/// First code point of the 16 square-font dot characters, one per 2 by 2 pattern.
const SQUARE_DOT_FIRST_CODE_POINT: u32 = 0xF1000;
/// First code point of the 256 Braille characters.
const BRAILLE_FIRST_CODE_POINT: u32 = 0x2800;

/// Where each Braille dot sits in a 2 by 4 cell as `(column, row)`, indexed by Unicode's Braille bit
/// number: bit 0 is dot 1 (left, row 1), bit 3 is dot 4 (right, row 1), bit 6 is dot 7 (left, row 4),
/// and bit 7 is dot 8 (right, row 4).
const BRAILLE_DOT_POSITIONS: [(u32, u32); 8] = [
    (0, 0),
    (0, 1),
    (0, 2),
    (1, 0),
    (1, 1),
    (1, 2),
    (0, 3),
    (1, 3),
];

/// The Braille characters U+2800 to U+28FF, indexed by Unicode's Braille bits.
const BRAILLE_CHARACTERS: [char; 256] = consecutive_characters(BRAILLE_FIRST_CODE_POINT);

/// The square-font dot characters U+F1000 to U+F100F, indexed by 2 by 2 row-major bits.
const SQUARE_DOT_CHARACTERS: [char; 16] = consecutive_characters(SQUARE_DOT_FIRST_CODE_POINT);

/// The quadrant block characters, indexed by 2 by 2 row-major bits: bit 0 top left, bit 1 top
/// right, bit 2 bottom left, bit 3 bottom right.
pub(crate) const QUADRANT_CHARACTERS: [char; 16] = [
    ' ',        // 0 none
    '\u{2598}', // 1 upper left
    '\u{259D}', // 2 upper right
    '\u{2580}', // 3 upper half
    '\u{2596}', // 4 lower left
    '\u{258C}', // 5 left half
    '\u{259E}', // 6 upper right and lower left
    '\u{259B}', // 7 all but lower right
    '\u{2597}', // 8 lower right
    '\u{259A}', // 9 upper left and lower right
    '\u{2590}', // 10 right half
    '\u{259C}', // 11 all but lower left
    '\u{2584}', // 12 lower half
    '\u{2599}', // 13 all but upper right
    '\u{259F}', // 14 all but upper left
    '\u{2588}', // 15 full block
];

/// `COUNT` characters whose code points start at `first`. A code point that is not a character
/// stops the build, so a wrong constant cannot compile.
const fn consecutive_characters<const COUNT: usize>(first: u32) -> [char; COUNT] {
    let mut table = [' '; COUNT];
    let mut index = 0;
    let mut code_point = first;
    while index < COUNT {
        table[index] = match char::from_u32(code_point) {
            Some(character) => character,
            None => panic!("code point is not a character"),
        };
        index += 1;
        code_point += 1;
    }
    table
}

/// The block character for each 2 by 4 octant pattern, indexed by pattern bits.
/// Bit n (0-based) is Unicode octant dot n + 1; dots are numbered 1 2 / 3 4 / 5 6 / 7 8, left
/// then right, top row first. Generated from the Unicode 17 character names; 230 entries are
/// BLOCK OCTANT characters (U+1CD00 to U+1CDE5) and 26 reuse older block characters.
pub(crate) const OCTANT_CHARACTERS: [char; 256] = [
    '\u{20}',    //   0 space
    '\u{1CEA8}', //   1 left half upper one quarter block
    '\u{1CEAB}', //   2 right half upper one quarter block
    '\u{1FB82}', //   3 upper one quarter block
    '\u{1CD00}', //   4 block octant-3
    '\u{2598}',  //   5 quadrant upper left
    '\u{1CD01}', //   6 block octant-23
    '\u{1CD02}', //   7 block octant-123
    '\u{1CD03}', //   8 block octant-4
    '\u{1CD04}', //   9 block octant-14
    '\u{259D}',  //  10 quadrant upper right
    '\u{1CD05}', //  11 block octant-124
    '\u{1CD06}', //  12 block octant-34
    '\u{1CD07}', //  13 block octant-134
    '\u{1CD08}', //  14 block octant-234
    '\u{2580}',  //  15 upper half block
    '\u{1CD09}', //  16 block octant-5
    '\u{1CD0A}', //  17 block octant-15
    '\u{1CD0B}', //  18 block octant-25
    '\u{1CD0C}', //  19 block octant-125
    '\u{1FBE6}', //  20 middle left one quarter block
    '\u{1CD0D}', //  21 block octant-135
    '\u{1CD0E}', //  22 block octant-235
    '\u{1CD0F}', //  23 block octant-1235
    '\u{1CD10}', //  24 block octant-45
    '\u{1CD11}', //  25 block octant-145
    '\u{1CD12}', //  26 block octant-245
    '\u{1CD13}', //  27 block octant-1245
    '\u{1CD14}', //  28 block octant-345
    '\u{1CD15}', //  29 block octant-1345
    '\u{1CD16}', //  30 block octant-2345
    '\u{1CD17}', //  31 block octant-12345
    '\u{1CD18}', //  32 block octant-6
    '\u{1CD19}', //  33 block octant-16
    '\u{1CD1A}', //  34 block octant-26
    '\u{1CD1B}', //  35 block octant-126
    '\u{1CD1C}', //  36 block octant-36
    '\u{1CD1D}', //  37 block octant-136
    '\u{1CD1E}', //  38 block octant-236
    '\u{1CD1F}', //  39 block octant-1236
    '\u{1FBE7}', //  40 middle right one quarter block
    '\u{1CD20}', //  41 block octant-146
    '\u{1CD21}', //  42 block octant-246
    '\u{1CD22}', //  43 block octant-1246
    '\u{1CD23}', //  44 block octant-346
    '\u{1CD24}', //  45 block octant-1346
    '\u{1CD25}', //  46 block octant-2346
    '\u{1CD26}', //  47 block octant-12346
    '\u{1CD27}', //  48 block octant-56
    '\u{1CD28}', //  49 block octant-156
    '\u{1CD29}', //  50 block octant-256
    '\u{1CD2A}', //  51 block octant-1256
    '\u{1CD2B}', //  52 block octant-356
    '\u{1CD2C}', //  53 block octant-1356
    '\u{1CD2D}', //  54 block octant-2356
    '\u{1CD2E}', //  55 block octant-12356
    '\u{1CD2F}', //  56 block octant-456
    '\u{1CD30}', //  57 block octant-1456
    '\u{1CD31}', //  58 block octant-2456
    '\u{1CD32}', //  59 block octant-12456
    '\u{1CD33}', //  60 block octant-3456
    '\u{1CD34}', //  61 block octant-13456
    '\u{1CD35}', //  62 block octant-23456
    '\u{1FB85}', //  63 upper three quarters block
    '\u{1CEA3}', //  64 left half lower one quarter block
    '\u{1CD36}', //  65 block octant-17
    '\u{1CD37}', //  66 block octant-27
    '\u{1CD38}', //  67 block octant-127
    '\u{1CD39}', //  68 block octant-37
    '\u{1CD3A}', //  69 block octant-137
    '\u{1CD3B}', //  70 block octant-237
    '\u{1CD3C}', //  71 block octant-1237
    '\u{1CD3D}', //  72 block octant-47
    '\u{1CD3E}', //  73 block octant-147
    '\u{1CD3F}', //  74 block octant-247
    '\u{1CD40}', //  75 block octant-1247
    '\u{1CD41}', //  76 block octant-347
    '\u{1CD42}', //  77 block octant-1347
    '\u{1CD43}', //  78 block octant-2347
    '\u{1CD44}', //  79 block octant-12347
    '\u{2596}',  //  80 quadrant lower left
    '\u{1CD45}', //  81 block octant-157
    '\u{1CD46}', //  82 block octant-257
    '\u{1CD47}', //  83 block octant-1257
    '\u{1CD48}', //  84 block octant-357
    '\u{258C}',  //  85 left half block
    '\u{1CD49}', //  86 block octant-2357
    '\u{1CD4A}', //  87 block octant-12357
    '\u{1CD4B}', //  88 block octant-457
    '\u{1CD4C}', //  89 block octant-1457
    '\u{259E}',  //  90 quadrant upper right and lower left
    '\u{1CD4D}', //  91 block octant-12457
    '\u{1CD4E}', //  92 block octant-3457
    '\u{1CD4F}', //  93 block octant-13457
    '\u{1CD50}', //  94 block octant-23457
    '\u{259B}',  //  95 quadrant upper left and upper right and lower left
    '\u{1CD51}', //  96 block octant-67
    '\u{1CD52}', //  97 block octant-167
    '\u{1CD53}', //  98 block octant-267
    '\u{1CD54}', //  99 block octant-1267
    '\u{1CD55}', // 100 block octant-367
    '\u{1CD56}', // 101 block octant-1367
    '\u{1CD57}', // 102 block octant-2367
    '\u{1CD58}', // 103 block octant-12367
    '\u{1CD59}', // 104 block octant-467
    '\u{1CD5A}', // 105 block octant-1467
    '\u{1CD5B}', // 106 block octant-2467
    '\u{1CD5C}', // 107 block octant-12467
    '\u{1CD5D}', // 108 block octant-3467
    '\u{1CD5E}', // 109 block octant-13467
    '\u{1CD5F}', // 110 block octant-23467
    '\u{1CD60}', // 111 block octant-123467
    '\u{1CD61}', // 112 block octant-567
    '\u{1CD62}', // 113 block octant-1567
    '\u{1CD63}', // 114 block octant-2567
    '\u{1CD64}', // 115 block octant-12567
    '\u{1CD65}', // 116 block octant-3567
    '\u{1CD66}', // 117 block octant-13567
    '\u{1CD67}', // 118 block octant-23567
    '\u{1CD68}', // 119 block octant-123567
    '\u{1CD69}', // 120 block octant-4567
    '\u{1CD6A}', // 121 block octant-14567
    '\u{1CD6B}', // 122 block octant-24567
    '\u{1CD6C}', // 123 block octant-124567
    '\u{1CD6D}', // 124 block octant-34567
    '\u{1CD6E}', // 125 block octant-134567
    '\u{1CD6F}', // 126 block octant-234567
    '\u{1CD70}', // 127 block octant-1234567
    '\u{1CEA0}', // 128 right half lower one quarter block
    '\u{1CD71}', // 129 block octant-18
    '\u{1CD72}', // 130 block octant-28
    '\u{1CD73}', // 131 block octant-128
    '\u{1CD74}', // 132 block octant-38
    '\u{1CD75}', // 133 block octant-138
    '\u{1CD76}', // 134 block octant-238
    '\u{1CD77}', // 135 block octant-1238
    '\u{1CD78}', // 136 block octant-48
    '\u{1CD79}', // 137 block octant-148
    '\u{1CD7A}', // 138 block octant-248
    '\u{1CD7B}', // 139 block octant-1248
    '\u{1CD7C}', // 140 block octant-348
    '\u{1CD7D}', // 141 block octant-1348
    '\u{1CD7E}', // 142 block octant-2348
    '\u{1CD7F}', // 143 block octant-12348
    '\u{1CD80}', // 144 block octant-58
    '\u{1CD81}', // 145 block octant-158
    '\u{1CD82}', // 146 block octant-258
    '\u{1CD83}', // 147 block octant-1258
    '\u{1CD84}', // 148 block octant-358
    '\u{1CD85}', // 149 block octant-1358
    '\u{1CD86}', // 150 block octant-2358
    '\u{1CD87}', // 151 block octant-12358
    '\u{1CD88}', // 152 block octant-458
    '\u{1CD89}', // 153 block octant-1458
    '\u{1CD8A}', // 154 block octant-2458
    '\u{1CD8B}', // 155 block octant-12458
    '\u{1CD8C}', // 156 block octant-3458
    '\u{1CD8D}', // 157 block octant-13458
    '\u{1CD8E}', // 158 block octant-23458
    '\u{1CD8F}', // 159 block octant-123458
    '\u{2597}',  // 160 quadrant lower right
    '\u{1CD90}', // 161 block octant-168
    '\u{1CD91}', // 162 block octant-268
    '\u{1CD92}', // 163 block octant-1268
    '\u{1CD93}', // 164 block octant-368
    '\u{259A}',  // 165 quadrant upper left and lower right
    '\u{1CD94}', // 166 block octant-2368
    '\u{1CD95}', // 167 block octant-12368
    '\u{1CD96}', // 168 block octant-468
    '\u{1CD97}', // 169 block octant-1468
    '\u{2590}',  // 170 right half block
    '\u{1CD98}', // 171 block octant-12468
    '\u{1CD99}', // 172 block octant-3468
    '\u{1CD9A}', // 173 block octant-13468
    '\u{1CD9B}', // 174 block octant-23468
    '\u{259C}',  // 175 quadrant upper left and upper right and lower right
    '\u{1CD9C}', // 176 block octant-568
    '\u{1CD9D}', // 177 block octant-1568
    '\u{1CD9E}', // 178 block octant-2568
    '\u{1CD9F}', // 179 block octant-12568
    '\u{1CDA0}', // 180 block octant-3568
    '\u{1CDA1}', // 181 block octant-13568
    '\u{1CDA2}', // 182 block octant-23568
    '\u{1CDA3}', // 183 block octant-123568
    '\u{1CDA4}', // 184 block octant-4568
    '\u{1CDA5}', // 185 block octant-14568
    '\u{1CDA6}', // 186 block octant-24568
    '\u{1CDA7}', // 187 block octant-124568
    '\u{1CDA8}', // 188 block octant-34568
    '\u{1CDA9}', // 189 block octant-134568
    '\u{1CDAA}', // 190 block octant-234568
    '\u{1CDAB}', // 191 block octant-1234568
    '\u{2582}',  // 192 lower one quarter block
    '\u{1CDAC}', // 193 block octant-178
    '\u{1CDAD}', // 194 block octant-278
    '\u{1CDAE}', // 195 block octant-1278
    '\u{1CDAF}', // 196 block octant-378
    '\u{1CDB0}', // 197 block octant-1378
    '\u{1CDB1}', // 198 block octant-2378
    '\u{1CDB2}', // 199 block octant-12378
    '\u{1CDB3}', // 200 block octant-478
    '\u{1CDB4}', // 201 block octant-1478
    '\u{1CDB5}', // 202 block octant-2478
    '\u{1CDB6}', // 203 block octant-12478
    '\u{1CDB7}', // 204 block octant-3478
    '\u{1CDB8}', // 205 block octant-13478
    '\u{1CDB9}', // 206 block octant-23478
    '\u{1CDBA}', // 207 block octant-123478
    '\u{1CDBB}', // 208 block octant-578
    '\u{1CDBC}', // 209 block octant-1578
    '\u{1CDBD}', // 210 block octant-2578
    '\u{1CDBE}', // 211 block octant-12578
    '\u{1CDBF}', // 212 block octant-3578
    '\u{1CDC0}', // 213 block octant-13578
    '\u{1CDC1}', // 214 block octant-23578
    '\u{1CDC2}', // 215 block octant-123578
    '\u{1CDC3}', // 216 block octant-4578
    '\u{1CDC4}', // 217 block octant-14578
    '\u{1CDC5}', // 218 block octant-24578
    '\u{1CDC6}', // 219 block octant-124578
    '\u{1CDC7}', // 220 block octant-34578
    '\u{1CDC8}', // 221 block octant-134578
    '\u{1CDC9}', // 222 block octant-234578
    '\u{1CDCA}', // 223 block octant-1234578
    '\u{1CDCB}', // 224 block octant-678
    '\u{1CDCC}', // 225 block octant-1678
    '\u{1CDCD}', // 226 block octant-2678
    '\u{1CDCE}', // 227 block octant-12678
    '\u{1CDCF}', // 228 block octant-3678
    '\u{1CDD0}', // 229 block octant-13678
    '\u{1CDD1}', // 230 block octant-23678
    '\u{1CDD2}', // 231 block octant-123678
    '\u{1CDD3}', // 232 block octant-4678
    '\u{1CDD4}', // 233 block octant-14678
    '\u{1CDD5}', // 234 block octant-24678
    '\u{1CDD6}', // 235 block octant-124678
    '\u{1CDD7}', // 236 block octant-34678
    '\u{1CDD8}', // 237 block octant-134678
    '\u{1CDD9}', // 238 block octant-234678
    '\u{1CDDA}', // 239 block octant-1234678
    '\u{2584}',  // 240 lower half block
    '\u{1CDDB}', // 241 block octant-15678
    '\u{1CDDC}', // 242 block octant-25678
    '\u{1CDDD}', // 243 block octant-125678
    '\u{1CDDE}', // 244 block octant-35678
    '\u{2599}',  // 245 quadrant upper left and lower left and lower right
    '\u{1CDDF}', // 246 block octant-235678
    '\u{1CDE0}', // 247 block octant-1235678
    '\u{1CDE1}', // 248 block octant-45678
    '\u{1CDE2}', // 249 block octant-145678
    '\u{259F}',  // 250 quadrant upper right and lower left and lower right
    '\u{1CDE3}', // 251 block octant-1245678
    '\u{2586}',  // 252 lower three quarters block
    '\u{1CDE4}', // 253 block octant-1345678
    '\u{1CDE5}', // 254 block octant-2345678
    '\u{2588}',  // 255 full block
];

/// How many dots one grid cell holds, which decides the characters a canvas stamps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubCellGrid {
    /// 2 dots across and 2 down. Stamps square-font dots or quadrants. Suits square cells.
    TwoByTwo,
    /// 2 dots across and 4 down. Stamps Braille or octants. Suits cells at least twice as tall as
    /// wide, such as 8 by 16.
    TwoByFour,
}

impl SubCellGrid {
    /// The grid that gives roughly square dots in cells of `cell_size` pixels: `TwoByFour` when the
    /// cell is at least twice as tall as wide, else `TwoByTwo`.
    pub fn for_cell_size(cell_size: UVec2) -> Self {
        if cell_size.y >= 2 * cell_size.x {
            Self::TwoByFour
        } else {
            Self::TwoByTwo
        }
    }

    /// Dots in one cell as `(across, down)`.
    pub fn dots_per_cell(self) -> UVec2 {
        match self {
            Self::TwoByTwo => UVec2::new(2, 2),
            Self::TwoByFour => UVec2::new(2, 4),
        }
    }
}

/// Which characters a canvas stamps for its dots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubCellMode {
    /// Separate dots: Braille for a `TwoByFour` grid, square-font dots for a `TwoByTwo` grid.
    Dots,
    /// Solid blocks: octants for a `TwoByFour` grid, quadrants for a `TwoByTwo` grid.
    Blocks,
}

/// The character for a cell whose dots are `bits`, in the row-major order described in the module
/// docs (bit 0 top left, bit 1 the dot right of it, then the next row). Bits past the grid's
/// dot count are ignored. A `Dots` cell with no bits is the blank Braille or square-font dot
/// character, and a `Blocks` cell with no bits is a space.
pub fn pattern_character(grid: SubCellGrid, mode: SubCellMode, bits: u8) -> char {
    match (mode, grid) {
        (SubCellMode::Dots, SubCellGrid::TwoByFour) => {
            BRAILLE_CHARACTERS[usize::from(braille_bits(bits))]
        }
        (SubCellMode::Dots, SubCellGrid::TwoByTwo) => {
            SQUARE_DOT_CHARACTERS[usize::from(bits & 0x0F)]
        }
        (SubCellMode::Blocks, SubCellGrid::TwoByTwo) => {
            QUADRANT_CHARACTERS[usize::from(bits & 0x0F)]
        }
        (SubCellMode::Blocks, SubCellGrid::TwoByFour) => OCTANT_CHARACTERS[usize::from(bits)],
    }
}

/// Converts row-major 2 by 4 bits to Unicode's Braille bit order.
fn braille_bits(row_major_bits: u8) -> u8 {
    let mut braille = 0;
    for (braille_bit, (column, row)) in BRAILLE_DOT_POSITIONS.into_iter().enumerate() {
        if (row_major_bits >> (row * 2 + column)) & 1 == 1 {
            braille |= 1u8 << braille_bit;
        }
    }
    braille
}

/// The last dot of a rectangle that starts at `corner` and covers `size` dots, or `None` for an
/// empty rectangle. A size past `i32::MAX` is cut to it.
fn far_corner(corner: IVec2, size: UVec2) -> Option<IVec2> {
    if size.x == 0 || size.y == 0 {
        return None;
    }
    let largest = UVec2::splat(i32::MAX.cast_unsigned());
    let extent = size.min(largest).as_ivec2() - IVec2::ONE;
    Some(corner.saturating_add(extent))
}

/// A surface of dots smaller than grid cells, drawn with lines and rectangles, then stamped onto a
/// grid with [`Self::stamp_onto`].
///
/// Dot positions count from the top-left dot, `x` right and `y` down. Every method ignores dots
/// outside the canvas and never panics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubCellCanvas {
    size_in_cells: UVec2,
    grid: SubCellGrid,
    /// One byte per cell, row by row; each set bit is a dot in the module docs' bit order.
    cell_bits: Vec<u8>,
}

impl SubCellCanvas {
    /// An empty canvas of `cells` columns and rows of cells, each holding the dots of `grid`.
    pub fn new(cells: UVec2, grid: SubCellGrid) -> Self {
        let length = cells.x as usize * cells.y as usize;
        Self {
            size_in_cells: cells,
            grid,
            cell_bits: vec![0; length],
        }
    }

    /// Width and height of the canvas in cells.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub fn size_in_cells(&self) -> UVec2 {
        self.size_in_cells
    }

    /// Width and height of the canvas in dots.
    pub fn size_in_dots(&self) -> UVec2 {
        self.size_in_cells.saturating_mul(self.grid.dots_per_cell())
    }

    /// The dot layout of each cell.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub fn grid(&self) -> SubCellGrid {
        self.grid
    }

    /// The index of the cell holding the dot at `position` and the dot's bit, or `None` outside the
    /// canvas.
    fn locate(&self, position: IVec2) -> Option<(usize, u8)> {
        let dot_x = u32::try_from(position.x).ok()?;
        let dot_y = u32::try_from(position.y).ok()?;
        let per_cell = self.grid.dots_per_cell();
        let (cell_x, cell_y) = (dot_x / per_cell.x, dot_y / per_cell.y);
        if cell_x >= self.size_in_cells.x || cell_y >= self.size_in_cells.y {
            return None;
        }
        let index = cell_y as usize * self.size_in_cells.x as usize + cell_x as usize;
        let bit = (dot_y % per_cell.y) * per_cell.x + dot_x % per_cell.x;
        Some((index, 1 << bit))
    }

    /// Turns the dot at `position` on. A position outside the canvas does nothing.
    pub fn set_dot(&mut self, position: IVec2) {
        if let Some((index, mask)) = self.locate(position) {
            self.cell_bits[index] |= mask;
        }
    }

    /// Turns the dot at `position` off. A position outside the canvas does nothing.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub fn clear_dot(&mut self, position: IVec2) {
        if let Some((index, mask)) = self.locate(position) {
            self.cell_bits[index] &= !mask;
        }
    }

    /// Whether the dot at `position` is on. A position outside the canvas gives `false`.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub fn dot(&self, position: IVec2) -> bool {
        self.locate(position)
            .is_some_and(|(index, mask)| self.cell_bits[index] & mask != 0)
    }

    /// Turns every dot off.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "public API that no game code uses yet")
    )]
    pub fn clear(&mut self) {
        self.cell_bits.fill(0);
    }

    /// Turns on the dots of the straight line from `from` to `to`, both ends included. The ends may
    /// lie outside the canvas; the cost does not depend on how far.
    pub fn line(&mut self, from: IVec2, to: IVec2) {
        let size = self.size_in_dots();
        let mut dots = line_cells(from, to, LineSteps::WithDiagonals);
        dots.skip_to_inside(size.x, size.y);
        for position in dots {
            self.set_dot(position);
        }
    }

    /// Turns on the dots of the one-dot-wide outline of a rectangle whose top-left dot is `corner`
    /// and that spans `size` dots across and down. A zero side draws nothing.
    pub fn rectangle(&mut self, corner: IVec2, size: UVec2) {
        let Some(far) = far_corner(corner, size) else {
            return;
        };
        self.line(corner, IVec2::new(far.x, corner.y));
        self.line(IVec2::new(corner.x, far.y), far);
        self.line(corner, IVec2::new(corner.x, far.y));
        self.line(IVec2::new(far.x, corner.y), far);
    }

    /// Turns on every dot of a rectangle whose top-left dot is `corner` and that spans `size` dots
    /// across and down. A zero side draws nothing.
    pub fn fill_rectangle(&mut self, corner: IVec2, size: UVec2) {
        let Some(far) = far_corner(corner, size) else {
            return;
        };
        let first = corner.max(IVec2::ZERO);
        let last = far.min(self.size_in_dots().as_ivec2() - IVec2::ONE);
        for y in first.y..=last.y {
            for x in first.x..=last.x {
                self.set_dot(IVec2::new(x, y));
            }
        }
    }

    /// Writes one character per cell that has at least one dot onto `target`, with the canvas's
    /// top-left cell at the cell `origin`. Cells without dots are left as they are, and cells that
    /// land outside `target` are skipped. `paint` colors each stamped cell; a color it does not
    /// set stays as it was in that cell.
    pub fn stamp_onto(
        &self,
        target: &mut impl DrawTarget,
        origin: IVec2,
        mode: SubCellMode,
        paint: CellPaint,
    ) {
        let columns = self.size_in_cells.x as usize;
        for (index, bits) in self.cell_bits.iter().enumerate() {
            if *bits == 0 {
                continue;
            }
            let x = i64::from(origin.x) + (index % columns) as i64;
            let y = i64::from(origin.y) + (index / columns) as i64;
            let (Ok(x), Ok(y)) = (i32::try_from(x), i32::try_from(y)) else {
                continue;
            };
            let glyph = pattern_character(self.grid, mode, *bits);
            let position = IVec2::new(x, y);
            if let Some(existing) = target.get(position).copied() {
                target.set(position, paint.apply(existing, Some(glyph)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::{Cell, GridCanvas};

    const STAMP_PAINT: CellPaint = CellPaint::new(Color::WHITE, Color::BLACK);

    fn one_cell(grid: SubCellGrid) -> SubCellCanvas {
        SubCellCanvas::new(UVec2::ONE, grid)
    }

    fn stamped_glyph(canvas: &SubCellCanvas, mode: SubCellMode) -> char {
        let mut target = GridCanvas::new(1, 1, Cell::default());
        canvas.stamp_onto(&mut target, IVec2::ZERO, mode, STAMP_PAINT);
        target
            .get(IVec2::ZERO)
            .map(|cell| cell.glyph)
            .unwrap_or('!')
    }

    fn dot_count(canvas: &SubCellCanvas) -> usize {
        let size = canvas.size_in_dots().as_ivec2();
        (0..size.y)
            .flat_map(|y| (0..size.x).map(move |x| IVec2::new(x, y)))
            .filter(|position| canvas.dot(*position))
            .count()
    }

    #[test]
    fn braille_follows_the_unicode_bit_order() {
        let expected_positions = [
            (0, 0),
            (0, 1),
            (0, 2),
            (1, 0),
            (1, 1),
            (1, 2),
            (0, 3),
            (1, 3),
        ];
        for (bit, (x, y)) in expected_positions.into_iter().enumerate() {
            let mut canvas = one_cell(SubCellGrid::TwoByFour);
            canvas.set_dot(IVec2::new(x, y));
            let expected = char::from_u32(0x2800 + (1 << bit)).unwrap();
            assert_eq!(stamped_glyph(&canvas, SubCellMode::Dots), expected, "{bit}");
        }
    }

    #[test]
    fn braille_dot_one_dot_eight_and_dots_one_and_four() {
        let mut canvas = one_cell(SubCellGrid::TwoByFour);
        canvas.set_dot(IVec2::new(0, 0));
        assert_eq!(stamped_glyph(&canvas, SubCellMode::Dots), '\u{2801}');
        canvas.set_dot(IVec2::new(1, 0));
        assert_eq!(stamped_glyph(&canvas, SubCellMode::Dots), '\u{2809}');
        let mut eighth = one_cell(SubCellGrid::TwoByFour);
        eighth.set_dot(IVec2::new(1, 3));
        assert_eq!(stamped_glyph(&eighth, SubCellMode::Dots), '\u{2880}');
    }

    #[test]
    fn square_font_dots_use_the_private_use_range_in_row_major_order() {
        let mut canvas = one_cell(SubCellGrid::TwoByTwo);
        canvas.set_dot(IVec2::new(0, 0));
        canvas.set_dot(IVec2::new(1, 0));
        assert_eq!(stamped_glyph(&canvas, SubCellMode::Dots), '\u{F1003}');
        canvas.set_dot(IVec2::new(1, 1));
        assert_eq!(stamped_glyph(&canvas, SubCellMode::Dots), '\u{F100B}');
    }

    #[test]
    fn every_quadrant_pattern_has_its_character() {
        let expected = [
            ' ', '\u{2598}', '\u{259D}', '\u{2580}', '\u{2596}', '\u{258C}', '\u{259E}',
            '\u{259B}', '\u{2597}', '\u{259A}', '\u{2590}', '\u{259C}', '\u{2584}', '\u{2599}',
            '\u{259F}', '\u{2588}',
        ];
        for (bits, character) in (0u8..).zip(expected) {
            assert_eq!(
                pattern_character(SubCellGrid::TwoByTwo, SubCellMode::Blocks, bits),
                character,
                "{bits}"
            );
        }
        let mut canvas = one_cell(SubCellGrid::TwoByTwo);
        canvas.set_dot(IVec2::new(0, 1));
        canvas.set_dot(IVec2::new(1, 1));
        assert_eq!(stamped_glyph(&canvas, SubCellMode::Blocks), '\u{2584}');
    }

    #[test]
    fn quadrants_match_the_same_shapes_in_the_octant_table() {
        for quadrants in 0u8..16 {
            let mut octants = 0u8;
            for (quadrant_bit, octant_bits) in [0b0101_u8, 0b1010, 0b0101_0000, 0b1010_0000]
                .into_iter()
                .enumerate()
            {
                if (quadrants >> quadrant_bit) & 1 == 1 {
                    octants |= octant_bits;
                }
            }
            assert_eq!(
                OCTANT_CHARACTERS[usize::from(octants)],
                QUADRANT_CHARACTERS[usize::from(quadrants)],
                "{quadrants}"
            );
        }
    }

    #[test]
    fn octant_patterns_pick_the_table_entry() {
        let mut canvas = one_cell(SubCellGrid::TwoByFour);
        canvas.set_dot(IVec2::new(0, 0));
        assert_eq!(stamped_glyph(&canvas, SubCellMode::Blocks), '\u{1CEA8}');
        canvas.fill_rectangle(IVec2::ZERO, UVec2::new(2, 4));
        assert_eq!(stamped_glyph(&canvas, SubCellMode::Blocks), '\u{2588}');
    }

    #[test]
    fn octant_table_has_256_distinct_characters() {
        let mut sorted = OCTANT_CHARACTERS.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), 256);
    }

    #[test]
    fn block_octants_ascend_by_one_code_point_in_pattern_order() {
        let octants: Vec<u32> = OCTANT_CHARACTERS
            .iter()
            .map(|character| u32::from(*character))
            .filter(|code_point| (0x1CD00..=0x1CDE5).contains(code_point))
            .collect();
        assert_eq!(octants.len(), 230);
        for (offset, code_point) in (0u32..).zip(octants) {
            assert_eq!(code_point, 0x1CD00 + offset);
        }
    }

    #[test]
    fn grid_choice_follows_the_cell_shape() {
        assert_eq!(
            SubCellGrid::for_cell_size(UVec2::new(8, 16)),
            SubCellGrid::TwoByFour
        );
        assert_eq!(
            SubCellGrid::for_cell_size(UVec2::new(16, 16)),
            SubCellGrid::TwoByTwo
        );
        assert_eq!(
            SubCellGrid::for_cell_size(UVec2::new(8, 15)),
            SubCellGrid::TwoByTwo
        );
        assert_eq!(SubCellGrid::TwoByFour.dots_per_cell(), UVec2::new(2, 4));
        assert_eq!(SubCellGrid::TwoByTwo.dots_per_cell(), UVec2::new(2, 2));
    }

    #[test]
    fn canvas_reports_its_sizes_and_grid() {
        let canvas = SubCellCanvas::new(UVec2::new(3, 2), SubCellGrid::TwoByFour);
        assert_eq!(canvas.size_in_cells(), UVec2::new(3, 2));
        assert_eq!(canvas.size_in_dots(), UVec2::new(6, 8));
        assert_eq!(canvas.grid(), SubCellGrid::TwoByFour);
    }

    #[test]
    fn dots_set_clear_and_read_back() {
        let mut canvas = SubCellCanvas::new(UVec2::new(2, 2), SubCellGrid::TwoByFour);
        let position = IVec2::new(3, 5);
        assert!(!canvas.dot(position));
        canvas.set_dot(position);
        assert!(canvas.dot(position));
        assert_eq!(dot_count(&canvas), 1);
        canvas.clear_dot(position);
        assert!(!canvas.dot(position));
        canvas.set_dot(position);
        canvas.clear();
        assert_eq!(dot_count(&canvas), 0);
    }

    #[test]
    fn dots_outside_the_canvas_are_ignored() {
        let mut canvas = SubCellCanvas::new(UVec2::new(2, 1), SubCellGrid::TwoByTwo);
        for position in [
            IVec2::new(-1, 0),
            IVec2::new(0, -1),
            IVec2::new(4, 0),
            IVec2::new(0, 2),
            IVec2::new(i32::MAX, i32::MIN),
        ] {
            canvas.set_dot(position);
            canvas.clear_dot(position);
            assert!(!canvas.dot(position));
        }
        assert_eq!(dot_count(&canvas), 0);
    }

    #[test]
    fn a_horizontal_line_sets_one_dot_per_column() {
        let mut canvas = SubCellCanvas::new(UVec2::new(4, 1), SubCellGrid::TwoByFour);
        canvas.line(IVec2::new(0, 1), IVec2::new(7, 1));
        assert_eq!(dot_count(&canvas), 8);
    }

    #[test]
    fn a_diagonal_line_sets_one_dot_per_step() {
        let mut canvas = SubCellCanvas::new(UVec2::new(2, 1), SubCellGrid::TwoByFour);
        canvas.line(IVec2::new(0, 0), IVec2::new(3, 3));
        assert_eq!(dot_count(&canvas), 4);
        assert!(canvas.dot(IVec2::new(2, 2)));
    }

    #[test]
    fn a_line_far_outside_the_canvas_keeps_only_the_dots_inside() {
        let mut canvas = SubCellCanvas::new(UVec2::new(3, 1), SubCellGrid::TwoByFour);
        canvas.line(IVec2::new(i32::MIN, 2), IVec2::new(i32::MAX, 2));
        assert_eq!(dot_count(&canvas), 6);
    }

    #[test]
    fn a_rectangle_outline_has_its_perimeter_in_dots() {
        let mut canvas = SubCellCanvas::new(UVec2::new(4, 2), SubCellGrid::TwoByTwo);
        canvas.rectangle(IVec2::new(1, 0), UVec2::new(4, 3));
        assert_eq!(dot_count(&canvas), 10);
        assert!(canvas.dot(IVec2::new(1, 0)));
        assert!(canvas.dot(IVec2::new(4, 2)));
        assert!(!canvas.dot(IVec2::new(2, 1)));
    }

    #[test]
    fn a_filled_rectangle_sets_every_dot_inside_the_canvas() {
        let mut canvas = SubCellCanvas::new(UVec2::new(4, 2), SubCellGrid::TwoByTwo);
        canvas.fill_rectangle(IVec2::new(1, 0), UVec2::new(4, 3));
        assert_eq!(dot_count(&canvas), 12);
        let mut clipped = SubCellCanvas::new(UVec2::new(2, 1), SubCellGrid::TwoByTwo);
        clipped.fill_rectangle(IVec2::new(-3, -3), UVec2::new(100, 100));
        assert_eq!(dot_count(&clipped), 8);
        clipped.clear();
        clipped.fill_rectangle(IVec2::ZERO, UVec2::new(0, 5));
        clipped.rectangle(IVec2::ZERO, UVec2::new(5, 0));
        assert_eq!(dot_count(&clipped), 0);
    }

    #[test]
    fn stamping_skips_cells_without_dots() {
        let mut canvas = SubCellCanvas::new(UVec2::new(3, 1), SubCellGrid::TwoByFour);
        canvas.set_dot(IVec2::new(2, 0));
        let mut target = GridCanvas::new(3, 1, Cell::new('x', Color::WHITE, Color::BLACK));
        canvas.stamp_onto(&mut target, IVec2::ZERO, SubCellMode::Dots, STAMP_PAINT);
        let glyphs: Vec<Option<char>> = (0..3)
            .map(|x| target.get(IVec2::new(x, 0)).map(|cell| cell.glyph))
            .collect();
        assert_eq!(glyphs, vec![Some('x'), Some('\u{2801}'), Some('x')]);
    }

    #[test]
    fn stamping_follows_the_origin_and_skips_cells_off_the_target() {
        let mut canvas = SubCellCanvas::new(UVec2::new(3, 1), SubCellGrid::TwoByFour);
        canvas.fill_rectangle(IVec2::ZERO, UVec2::new(6, 4));
        let mut target = GridCanvas::new(2, 1, Cell::default());
        canvas.stamp_onto(
            &mut target,
            IVec2::new(-1, 0),
            SubCellMode::Blocks,
            STAMP_PAINT,
        );
        let glyphs: Vec<Option<char>> = (0..2)
            .map(|x| target.get(IVec2::new(x, 0)).map(|cell| cell.glyph))
            .collect();
        assert_eq!(glyphs, vec![Some('\u{2588}'), Some('\u{2588}')]);
        let mut shifted = GridCanvas::new(2, 1, Cell::default());
        canvas.stamp_onto(
            &mut shifted,
            IVec2::new(1, 5),
            SubCellMode::Blocks,
            STAMP_PAINT,
        );
        assert_eq!(
            shifted.get(IVec2::new(1, 0)).map(|cell| cell.glyph),
            Some(' ')
        );
    }
}
