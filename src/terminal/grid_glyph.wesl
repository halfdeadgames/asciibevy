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

// Keep in sync with GridMaterialEffect in grid_material.rs, GridEffect in grid_material.wesl, and
// the mirror in effects.rs.
struct GlyphEffect {
    tint_color: vec4<f32>,
    mix_color: vec4<f32>,
    saturation: f32,
    tint_strength: f32,
    mix_amount: f32,
    invert_amount: f32,
    alpha: f32,
}

// A glyph uses only the foreground part, but the uniform has the same layout as the grid's.
struct GlyphLayerEffect {
    foreground: GlyphEffect,
    background: GlyphEffect,
}

struct GlyphEffects {
    layer_effect: GlyphLayerEffect,
    stack_effect: GlyphLayerEffect,
    screen_effect: GlyphLayerEffect,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(0) var atlas: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(1) var<uniform> settings: GlyphSettings;
@group(constants::MATERIAL_BIND_GROUP) @binding(2) var<uniform> paint: GlyphPaint;
@group(constants::MATERIAL_BIND_GROUP) @binding(3) var<uniform> clip: GlyphClip;
@group(constants::MATERIAL_BIND_GROUP) @binding(4) var<uniform> effects: GlyphEffects;

const MINIMUM_VISIBLE_ALPHA: f32 = 0.001;
const LUMINANCE_WEIGHTS: vec3<f32> = vec3<f32>(0.2126, 0.7152, 0.0722);

// Copied from apply_effect in grid_material.wesl, with the effect struct renamed. Both shaders
// change colors the same way, and effects.rs mirrors it in Rust, so change all three together.
fn apply_glyph_effect(color: vec4<f32>, effect: GlyphEffect) -> vec4<f32> {
    var rgb = color.rgb;
    if (effect.saturation != 1.0) {
        let luminance = vec3<f32>(dot(rgb, LUMINANCE_WEIGHTS));
        rgb = max(mix(luminance, rgb, effect.saturation), vec3<f32>(0.0));
    }
    if (effect.tint_strength > 0.0) {
        rgb = rgb * mix(vec3<f32>(1.0), effect.tint_color.rgb, effect.tint_strength);
    }
    if (effect.mix_amount > 0.0) {
        rgb = mix(rgb, effect.mix_color.rgb, effect.mix_amount);
    }
    if (effect.invert_amount > 0.0) {
        rgb = mix(rgb, vec3<f32>(1.0) - rgb, effect.invert_amount);
    }
    return vec4<f32>(rgb, color.a * effect.alpha);
}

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

    // The layer's, the stack's, and the screen's effects, in that order, like a grid's glyphs.
    foreground = apply_glyph_effect(foreground, effects.layer_effect.foreground);
    foreground = apply_glyph_effect(foreground, effects.stack_effect.foreground);
    foreground = apply_glyph_effect(foreground, effects.screen_effect.foreground);
    if (foreground.a < MINIMUM_VISIBLE_ALPHA) {
        discard;
    }
    return foreground;
}
