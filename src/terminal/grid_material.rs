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
    /// The number of glyph slots in the font. Larger glyph indices draw no glyph.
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
}

impl GridMaterial {
    /// Creates the material for an atlas planned as `layout` that holds `glyph_count` glyphs.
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
        }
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
    use crate::terminal::atlas::{AtlasError, AtlasLimits};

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
    fn shader_formula_matches_a_one_layer_font() -> Result<(), AtlasError> {
        let limits = AtlasLimits {
            maximum_dimension: 2048,
            maximum_layers: 256,
        };
        let layout = AtlasLayout::plan(UVec2::new(8, 16), 881, limits)?;
        assert_shader_matches_layout(&layout, 881);
        Ok(())
    }

    #[test]
    fn shader_formula_matches_a_multi_layer_font() -> Result<(), AtlasError> {
        let limits = AtlasLimits {
            maximum_dimension: 32,
            maximum_layers: 16,
        };
        let layout = AtlasLayout::plan(UVec2::new(8, 8), 100, limits)?;
        assert!(layout.layer_count() > 1);
        assert_shader_matches_layout(&layout, 100);
        Ok(())
    }

    #[test]
    fn settings_copy_the_layout() -> Result<(), AtlasError> {
        let limits = AtlasLimits {
            maximum_dimension: 32,
            maximum_layers: 8,
        };
        let layout = AtlasLayout::plan(UVec2::new(8, 8), 17, limits)?;
        let material = GridMaterial::new(Handle::default(), Handle::default(), &layout, 17);
        assert_eq!(material.settings.cell_size, UVec2::new(8, 8));
        assert_eq!(material.settings.columns, 4);
        assert_eq!(material.settings.glyphs_per_layer, 12);
        assert_eq!(material.settings.glyph_count, 17);
        Ok(())
    }

    #[test]
    fn huge_layers_saturate_instead_of_panicking() -> Result<(), AtlasError> {
        let limits = AtlasLimits {
            maximum_dimension: u32::MAX,
            maximum_layers: 1,
        };
        let layout = AtlasLayout::plan(UVec2::ONE, u32::MAX, limits)?;
        let settings = GridMaterialSettings::new(&layout, u32::MAX);
        assert_eq!(settings.glyphs_per_layer, u32::MAX);
        Ok(())
    }
}
