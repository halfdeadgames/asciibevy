import bevy_sprite_render::mesh2d::vertex_output::VertexOutput;

// Keep in sync with GridMaterialSettings in grid_material.rs.
struct GlyphSettings {
    cell_size: vec2<u32>,
    columns: u32,
    glyphs_per_layer: u32,
    glyph_count: u32,
}

// Keep in sync with GridGlyphPaint in grid_glyph.rs. The color is linear.
struct GlyphPaint {
    color: vec4<f32>,
    spot: u32,
}

// Keep in sync with GridMaterialClip in grid_material.rs.
struct GlyphClip {
    world_to_stack: mat4x4<f32>,
    // Left, top, right, and bottom in stack pixels, y down. Right and bottom are outside.
    rectangle: vec4<f32>,
    enabled: u32,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(0) var atlas: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(1) var<uniform> settings: GlyphSettings;
@group(constants::MATERIAL_BIND_GROUP) @binding(2) var<uniform> paint: GlyphPaint;
@group(constants::MATERIAL_BIND_GROUP) @binding(3) var<uniform> clip: GlyphClip;

const MINIMUM_VISIBLE_ALPHA: f32 = 0.001;

// Copied from glyph_texel in grid_material.wesl, with the settings struct renamed. Both shaders
// find a glyph spot in the same atlas layout, so change them together.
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
    if (clip.enabled != 0u) {
        let stack_point = (clip.world_to_stack * vec4<f32>(in.world_position.xyz, 1.0)).xy;
        let stack_pixel = vec2<f32>(stack_point.x, -stack_point.y);
        if (any(stack_pixel < clip.rectangle.xy) || any(stack_pixel >= clip.rectangle.zw)) {
            discard;
        }
    }

    // The quad's uv runs 0 to 1 over the glyph's cell, with 0 at the top left.
    let position_in_cell = clamp(in.uv, vec2<f32>(0.0), vec2<f32>(1.0))
        * vec2<f32>(settings.cell_size);
    let local_pixel = clamp(
        vec2<u32>(floor(position_in_cell)),
        vec2<u32>(0u),
        settings.cell_size - vec2<u32>(1u),
    );

    // The glyph pixel times the foreground color, like a cell of a grid.
    var foreground = glyph_texel(paint.spot, local_pixel) * paint.color;
    if (foreground.a < MINIMUM_VISIBLE_ALPHA) {
        discard;
    }
    return foreground;
}
