//! The material that draws a whole grid in one pass from an atlas and a cell data texture.
//!
//! Only uniform buffers and texture loads are used, so it runs under WebGL2 limits.

use bevy::{
    asset::{AssetPath, embedded_asset, embedded_path},
    prelude::*,
    render::render_resource::{AsBindGroup, ShaderType},
    shader::ShaderRef,
    sprite_render::{AlphaMode2d, Material2d, Material2dPlugin},
};

use super::atlas::AtlasLayout;

/// Embeds the grid shader and registers [`GridMaterial`].
pub(crate) struct GridMaterialPlugin;

impl Plugin for GridMaterialPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "grid_material.wesl");
        app.add_plugins(Material2dPlugin::<GridMaterial>::default());
    }
}

/// The numbers the shader needs to find glyph N in the atlas.
#[derive(ShaderType, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct GridMaterialSettings {
    /// The size of one glyph cell in pixels.
    pub(crate) cell_size: UVec2,
    /// The glyphs in each row of an atlas layer.
    pub(crate) columns: u32,
    /// The glyphs in each atlas layer. At least one.
    pub(crate) glyphs_per_layer: u32,
    /// The glyph spots the atlas texture holds, used or not. Larger spots draw no glyph.
    pub(crate) glyph_count: u32,
}

impl GridMaterialSettings {
    /// Reads the shader numbers from `layout`. A layer holding more glyphs than `u32` can count
    /// is reported as `u32::MAX`, which still sends every glyph index to layer zero.
    pub(crate) fn new(layout: &AtlasLayout, glyph_count: u32) -> Self {
        Self {
            cell_size: layout.cell_size(),
            columns: layout.columns(),
            glyphs_per_layer: u32::try_from(layout.glyphs_per_layer()).unwrap_or(u32::MAX),
            glyph_count,
        }
    }
}

/// One color effect as the shader reads it, in linear color. Only `vec4` and `f32` fields, so the
/// layout is the same under WebGL2's uniform rules.
#[derive(ShaderType, Clone, Copy, Debug, PartialEq)]
pub(crate) struct GridMaterialEffect {
    /// Linear RGB in x, y, and z. The w component is unused.
    pub(crate) tint_color: Vec4,
    /// Linear RGB in x, y, and z. The w component is unused.
    pub(crate) mix_color: Vec4,
    pub(crate) saturation: f32,
    pub(crate) tint_strength: f32,
    pub(crate) mix_amount: f32,
    pub(crate) invert_amount: f32,
    pub(crate) alpha: f32,
}

impl GridMaterialEffect {
    /// The effect that changes nothing.
    pub(crate) const NEUTRAL: Self = Self {
        tint_color: Vec4::new(1.0, 1.0, 1.0, 0.0),
        mix_color: Vec4::ZERO,
        saturation: 1.0,
        tint_strength: 0.0,
        mix_amount: 0.0,
        invert_amount: 0.0,
        alpha: 1.0,
    };
}

/// The effects of one level on the glyph colors and on the colors behind them.
#[derive(ShaderType, Clone, Copy, Debug, PartialEq)]
pub(crate) struct GridMaterialLayerEffect {
    pub(crate) foreground: GridMaterialEffect,
    pub(crate) background: GridMaterialEffect,
}

impl GridMaterialLayerEffect {
    /// The effects that change nothing.
    pub(crate) const NEUTRAL: Self = Self {
        foreground: GridMaterialEffect::NEUTRAL,
        background: GridMaterialEffect::NEUTRAL,
    };
}

/// The effects of a drawing's layer, its stack, and the screen, applied in that order.
#[derive(ShaderType, Clone, Copy, Debug, PartialEq)]
pub(crate) struct GridMaterialEffects {
    pub(crate) layer_effect: GridMaterialLayerEffect,
    pub(crate) stack_effect: GridMaterialLayerEffect,
    pub(crate) screen_effect: GridMaterialLayerEffect,
}

impl GridMaterialEffects {
    /// The effects that change nothing.
    pub(crate) const NEUTRAL: Self = Self {
        layer_effect: GridMaterialLayerEffect::NEUTRAL,
        stack_effect: GridMaterialLayerEffect::NEUTRAL,
        screen_effect: GridMaterialLayerEffect::NEUTRAL,
    };
}

/// The clip of one drawing: a rectangle in stack pixels outside of which nothing is drawn.
///
/// The shader turns a fragment's world position into stack pixels with `world_to_stack` (x right,
/// y up, in world units), flips y so it grows down like layer pixels, and discards the fragment
/// when it is outside `rectangle`. Only a `mat4x4`, a `vec4`, and a `u32` are used, so the layout
/// is the same under WebGL2's uniform rules.
#[derive(ShaderType, Clone, Copy, Debug, PartialEq)]
pub(crate) struct GridMaterialClip {
    /// The inverse of the stack's world transform.
    pub(crate) world_to_stack: Mat4,
    /// Left, top, right, and bottom edges in stack pixels, y down. The right and bottom edges
    /// are outside.
    pub(crate) rectangle: Vec4,
    /// 1 when the clip applies, 0 when the drawing is not clipped.
    pub(crate) enabled: u32,
}

impl GridMaterialClip {
    /// The clip that never discards.
    pub(crate) const NONE: Self = Self {
        world_to_stack: Mat4::IDENTITY,
        rectangle: Vec4::ZERO,
        enabled: 0,
    };
}

/// Draws one grid: each cell's background, then its glyph tinted with the foreground color.
#[derive(Asset, TypePath, AsBindGroup, Clone, Debug)]
pub(crate) struct GridMaterial {
    /// The glyph atlas, an array texture with many glyphs per layer.
    #[texture(0, dimension = "2d_array")]
    pub(crate) atlas: Handle<Image>,
    /// One `Rgba32Uint` texel per cell (see the `cell_data` module).
    #[texture(1, sample_type = "u_int")]
    pub(crate) cell_data: Handle<Image>,
    /// Where each glyph sits in the atlas.
    #[uniform(2)]
    pub(crate) settings: GridMaterialSettings,
    /// The color effects applied to the drawn pixels.
    #[uniform(3)]
    pub(crate) effects: GridMaterialEffects,
    /// The rectangle the drawing is clipped to, if its layer has bounds.
    #[uniform(4)]
    pub(crate) clip: GridMaterialClip,
}

impl GridMaterial {
    /// Creates the material for an atlas texture laid out as `layout` with `glyph_count` spots,
    /// with no color effects.
    pub(crate) fn new(
        atlas: Handle<Image>,
        cell_data: Handle<Image>,
        layout: &AtlasLayout,
        glyph_count: u32,
    ) -> Self {
        Self {
            atlas,
            cell_data,
            settings: GridMaterialSettings::new(layout, glyph_count),
            effects: GridMaterialEffects::NEUTRAL,
            clip: GridMaterialClip::NONE,
        }
    }

    /// The same material with `effects`.
    pub(crate) fn with_effects(mut self, effects: GridMaterialEffects) -> Self {
        self.effects = effects;
        self
    }
}

impl Material2d for GridMaterial {
    fn fragment_shader() -> ShaderRef {
        ShaderRef::Path(
            AssetPath::from_path_buf(embedded_path!("grid_material.wesl")).with_source("embedded"),
        )
    }

    fn alpha_mode(&self) -> AlphaMode2d {
        AlphaMode2d::Blend
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shader's index-to-position formula, written the same way.
    fn shader_position(settings: &GridMaterialSettings, glyph_index: u32) -> (u32, UVec2) {
        let layer = glyph_index / settings.glyphs_per_layer;
        let within = glyph_index % settings.glyphs_per_layer;
        let column = within % settings.columns;
        let row = within / settings.columns;
        (layer, UVec2::new(column, row) * settings.cell_size)
    }

    fn assert_shader_matches_layout(layout: &AtlasLayout, glyph_count: u32) {
        let settings = GridMaterialSettings::new(layout, glyph_count);
        for glyph_index in 0..glyph_count {
            let position = layout.position(glyph_index);
            assert_eq!(
                shader_position(&settings, glyph_index),
                (position.layer, position.pixel_origin),
                "glyph {glyph_index}"
            );
        }
    }

    #[test]
    fn shader_formula_matches_a_one_layer_font() {
        let layout = AtlasLayout::with_dimensions(UVec2::new(8, 16), 256, 4, 1);
        assert_shader_matches_layout(&layout, 881);
    }

    #[test]
    fn shader_formula_matches_a_multi_layer_font() {
        let layout = AtlasLayout::with_dimensions(UVec2::new(8, 8), 4, 4, 7);
        assert_shader_matches_layout(&layout, 100);
    }

    #[test]
    fn settings_copy_the_layout() {
        let layout = AtlasLayout::with_dimensions(UVec2::new(8, 8), 4, 3, 2);
        let material = GridMaterial::new(Handle::default(), Handle::default(), &layout, 17);
        assert_eq!(material.settings.cell_size, UVec2::new(8, 8));
        assert_eq!(material.settings.columns, 4);
        assert_eq!(material.settings.glyphs_per_layer, 12);
        assert_eq!(material.settings.glyph_count, 17);
    }

    #[test]
    fn huge_layers_saturate_instead_of_panicking() {
        let layout = AtlasLayout::with_dimensions(UVec2::ONE, u32::MAX, u32::MAX, 1);
        let settings = GridMaterialSettings::new(&layout, u32::MAX);
        assert_eq!(settings.glyphs_per_layer, u32::MAX);
    }
}
