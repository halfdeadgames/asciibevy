//! One module per demo scene. Each registers its own spawner for `OnEnter` and its own keys, which
//! only act while that scene is showing.

mod atlas_stress;
mod camera_framing;
mod cell_effects;
mod chess_board;
mod color_gradients;
mod color_keyed_sheets;
mod crossings;
mod dialogue_box;
mod drop_downs;
mod drop_shadows;
mod eighth_block_bars;
mod fallback_sheet;
mod file_browser;
mod fill_and_dim;
mod fit_to_window;
mod font_cycle;
mod glyph_art;
mod hyphenated_wrap;
mod junction_gallery;
mod labels_and_skins;
mod layer_color_effects;
mod layer_panels;
mod layer_placement;
mod layer_stack;
mod line_styles;
mod lines_and_distances;
mod map_and_hud;
mod map_window;
mod match_puzzle;
mod message_log;
mod mixed_borders;
mod off_edge_and_ovals;
mod piece_effects;
mod pointer_picking;
mod progress_bars;
mod resize_and_scroll;
mod scrollbars;
mod scrolling_journal;
mod settings_screen;
mod shapes;
mod sliders_and_buttons;
mod sliding_pieces;
mod spell_targeting;
mod subcell_drawing;
mod test_card;
mod text_paint;
mod text_styles;
mod text_tags;
mod true_type_font;
mod tween_timeline;
mod viewport_picking;
mod wide_characters;
mod word_wrap;
mod wrapped_text_page;

use asciibevy::prelude::*;
use bevy::prelude::*;

use super::BOX_PAINT;

/// The styles the junction scenes combine, with their display names.
const JUNCTION_STYLES: [(&str, LineStyle); 3] = [
    ("Single", LineStyle::Single),
    ("Double", LineStyle::Double),
    ("Heavy", LineStyle::Heavy),
];

fn draw_scene_horizontal_line(grid: &mut GridCanvas, start: IVec2, length: u32, style: LineStyle) {
    grid.draw_horizontal_line(start, length, style, BOX_PAINT);
}

fn draw_scene_vertical_line(grid: &mut GridCanvas, start: IVec2, length: u32, style: LineStyle) {
    grid.draw_vertical_line(start, length, style, BOX_PAINT);
}

fn draw_scene_box(grid: &mut GridCanvas, rectangle: CellRectangle, style: LineStyle) {
    grid.draw_box(rectangle, style, BOX_PAINT);
}

/// Registers every demo scene.
pub struct ScenesPlugin;

impl Plugin for ScenesPlugin {
    fn build(&self, app: &mut App) {
        test_card::register(app);
        font_cycle::register(app);
        fallback_sheet::register(app);
        line_styles::register(app);
        crossings::register(app);
        junction_gallery::register(app);
        mixed_borders::register(app);
        fill_and_dim::register(app);
        eighth_block_bars::register(app);
        lines_and_distances::register(app);
        shapes::register(app);
        off_edge_and_ovals::register(app);
        atlas_stress::register(app);
        layer_stack::register(app);
        resize_and_scroll::register(app);
        color_gradients::register(app);
        pointer_picking::register(app);
        viewport_picking::register(app);
        word_wrap::register(app);
        color_keyed_sheets::register(app);
        map_window::register(app);
        layer_color_effects::register(app);
        hyphenated_wrap::register(app);
        tween_timeline::register(app);
        text_paint::register(app);
        cell_effects::register(app);
        layer_placement::register(app);
        true_type_font::register(app);
        camera_framing::register(app);
        subcell_drawing::register(app);
        layer_panels::register(app);
        text_tags::register(app);
        drop_shadows::register(app);
        text_styles::register(app);
        wide_characters::register(app);
        wrapped_text_page::register(app);
        glyph_art::register(app);
        scrolling_journal::register(app);
        sliding_pieces::register(app);
        fit_to_window::register(app);
        file_browser::register(app);
        piece_effects::register(app);
        chess_board::register(app);
        dialogue_box::register(app);
        message_log::register(app);
        spell_targeting::register(app);
        match_puzzle::register(app);
        map_and_hud::register(app);
        labels_and_skins::register(app);
        sliders_and_buttons::register(app);
        drop_downs::register(app);
        settings_screen::register(app);
        scrollbars::register(app);
        progress_bars::register(app);
    }
}
