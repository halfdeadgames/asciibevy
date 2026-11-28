import bevy_sprite_render::mesh2d::vertex_output::VertexOutput;

struct GridSettings {
    cell_size: vec2<u32>,
    columns: u32,
    glyphs_per_layer: u32,
    glyph_count: u32,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(0) var atlas: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(1) var cell_data: texture_2d<u32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(2) var<uniform> settings: GridSettings;

const MINIMUM_VISIBLE_ALPHA: f32 = 0.001;

// The standard sRGB transfer curve. The render target expects linear light, so cell colors,
// which arrive as sRGB bytes, are decoded here; otherwise every mid-tone shows too light.
fn srgb_to_linear(encoded: vec3<f32>) -> vec3<f32> {
    let low_segment = encoded / 12.92;
    let high_segment = pow((encoded + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4));
    return select(high_segment, low_segment, encoded <= vec3<f32>(0.04045));
}

fn unpack_color(packed: u32) -> vec4<f32> {
    let red = f32(packed & 0xFFu);
    let green = f32((packed >> 8u) & 0xFFu);
    let blue = f32((packed >> 16u) & 0xFFu);
    let alpha = f32((packed >> 24u) & 0xFFu);
    let encoded = vec4<f32>(red, green, blue, alpha) / 255.0;
    return vec4<f32>(srgb_to_linear(encoded.rgb), encoded.a);
}

fn glyph_texel(glyph_index: u32, local_pixel: vec2<u32>) -> vec4<f32> {
    if (glyph_index >= settings.glyph_count) {
        return vec4<f32>(0.0);
    }
    let layer = glyph_index / settings.glyphs_per_layer;
    let within_layer = glyph_index % settings.glyphs_per_layer;
    let column = within_layer % settings.columns;
    let row = within_layer / settings.columns;
    let pixel_origin = vec2<u32>(column, row) * settings.cell_size;
    let pixel = pixel_origin + local_pixel;
    // The settings may describe a bigger atlas than the texture that is bound for a frame.
    if (layer >= textureNumLayers(atlas) || any(pixel >= textureDimensions(atlas, 0))) {
        return vec4<f32>(0.0);
    }
    return textureLoad(atlas, pixel, layer, 0);
}

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    let grid_size = textureDimensions(cell_data, 0);
    let grid_position = clamp(in.uv, vec2<f32>(0.0), vec2<f32>(1.0)) * vec2<f32>(grid_size);
    let cell = clamp(vec2<u32>(floor(grid_position)), vec2<u32>(0u), grid_size - vec2<u32>(1u));
    let position_in_cell = grid_position - vec2<f32>(cell);
    let local_pixel = clamp(
        vec2<u32>(floor(position_in_cell * vec2<f32>(settings.cell_size))),
        vec2<u32>(0u),
        settings.cell_size - vec2<u32>(1u),
    );

    let texel = textureLoad(cell_data, cell, 0);

    var background = unpack_color(texel.b);
    if (background.a < MINIMUM_VISIBLE_ALPHA) {
        background.a = 0.0;
    }

    // Tint 0 multiplies the glyph by the foreground color. Tint 1 keeps the glyph's own colors
    // and lets only the foreground's alpha through, so it can fade the glyph.
    let glyph = glyph_texel(texel.r, local_pixel);
    let foreground_color = unpack_color(texel.g);
    var foreground = glyph * foreground_color;
    if (texel.a == 1u) {
        foreground = glyph * vec4<f32>(1.0, 1.0, 1.0, foreground_color.a);
    }
    if (foreground.a < MINIMUM_VISIBLE_ALPHA) {
        foreground.a = 0.0;
    }

    let background_weight = background.a * (1.0 - foreground.a);
    let output_alpha = foreground.a + background_weight;
    if (output_alpha < MINIMUM_VISIBLE_ALPHA) {
        discard;
    }

    let output_color = (foreground.rgb * foreground.a + background.rgb * background_weight)
        / output_alpha;
    return vec4<f32>(output_color, output_alpha);
}
