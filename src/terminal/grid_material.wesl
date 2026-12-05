import bevy_sprite_render::mesh2d::vertex_output::VertexOutput;

struct GridSettings {
    cell_size: vec2<u32>,
    columns: u32,
    glyphs_per_layer: u32,
    glyph_count: u32,
}

// Keep in sync with GridMaterialEffect in grid_material.rs and the mirror in effects.rs.
struct GridEffect {
    tint_color: vec4<f32>,
    mix_color: vec4<f32>,
    saturation: f32,
    tint_strength: f32,
    mix_amount: f32,
    invert_amount: f32,
    alpha: f32,
}

struct GridLayerEffect {
    foreground: GridEffect,
    background: GridEffect,
}

struct GridEffects {
    layer_effect: GridLayerEffect,
    stack_effect: GridLayerEffect,
    screen_effect: GridLayerEffect,
}

// Keep in sync with GridMaterialClip in grid_material.rs.
struct GridClip {
    world_to_stack: mat4x4<f32>,
    // Left, top, right, and bottom in stack pixels, y down. Right and bottom are outside.
    rectangle: vec4<f32>,
    enabled: u32,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(0) var atlas: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(1) var cell_data: texture_2d<u32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(2) var<uniform> settings: GridSettings;
@group(constants::MATERIAL_BIND_GROUP) @binding(3) var<uniform> effects: GridEffects;
@group(constants::MATERIAL_BIND_GROUP) @binding(4) var<uniform> clip: GridClip;

const MINIMUM_VISIBLE_ALPHA: f32 = 0.001;

// The alpha channel of a cell texel (see cell_data.rs): bit 0 is the tint, bits 1 to 8 the style.
const TINT_OWN_COLORS_BIT: u32 = 1u;
const STYLE_SHIFT: u32 = 1u;
const STYLE_MASK: u32 = 0xFFu;
const STYLE_UNDERLINE_BIT: u32 = 1u;
const STYLE_STRIKETHROUGH_BIT: u32 = 2u;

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

const LUMINANCE_WEIGHTS: vec3<f32> = vec3<f32>(0.2126, 0.7152, 0.0722);

// Each step is skipped at its neutral value, so a neutral effect returns the color bit for bit.
// Tint multiplies by a color blended in from white, so strength 1 gives the full tint color.
fn apply_effect(color: vec4<f32>, effect: GridEffect) -> vec4<f32> {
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

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    if (clip.enabled != 0u) {
        let stack_point = (clip.world_to_stack * vec4<f32>(in.world_position.xyz, 1.0)).xy;
        let stack_pixel = vec2<f32>(stack_point.x, -stack_point.y);
        if (any(stack_pixel < clip.rectangle.xy) || any(stack_pixel >= clip.rectangle.zw)) {
            discard;
        }
    }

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
    if ((texel.a & TINT_OWN_COLORS_BIT) == TINT_OWN_COLORS_BIT) {
        foreground = glyph * vec4<f32>(1.0, 1.0, 1.0, foreground_color.a);
    }
    // The decoration pixel acts as an opaque white glyph pixel, so it takes the foreground
    // color in both tint modes and meets the effects below like any glyph pixel.
    let style = (texel.a >> STYLE_SHIFT) & STYLE_MASK;
    let underline_row = settings.cell_size.y - 1u;
    let strikethrough_row = settings.cell_size.y / 2u;
    let on_underline = (style & STYLE_UNDERLINE_BIT) != 0u && local_pixel.y == underline_row;
    let on_strikethrough = (style & STYLE_STRIKETHROUGH_BIT) != 0u
        && local_pixel.y == strikethrough_row;
    if (on_underline || on_strikethrough) {
        foreground = foreground_color;
    }
    if (foreground.a < MINIMUM_VISIBLE_ALPHA) {
        foreground.a = 0.0;
    }

    // The glyph and the background change on their own, before they are composited.
    foreground = apply_effect(foreground, effects.layer_effect.foreground);
    foreground = apply_effect(foreground, effects.stack_effect.foreground);
    foreground = apply_effect(foreground, effects.screen_effect.foreground);
    background = apply_effect(background, effects.layer_effect.background);
    background = apply_effect(background, effects.stack_effect.background);
    background = apply_effect(background, effects.screen_effect.background);

    let background_weight = background.a * (1.0 - foreground.a);
    let output_alpha = foreground.a + background_weight;
    if (output_alpha < MINIMUM_VISIBLE_ALPHA) {
        discard;
    }

    let output_color = (foreground.rgb * foreground.a + background.rgb * background_weight)
        / output_alpha;
    return vec4<f32>(output_color, output_alpha);
}
