//! Color effects for drawn layers, whole layer stacks, and the screen.
//!
//! The effects run in the grid shader on every drawn pixel, so they cost nothing per cell and
//! never touch cell data. The foreground (the glyph) and the background (the color behind it)
//! get their own [`ColorEffect`], applied before the two are composited.

use std::fmt;

use bevy::{
    asset::AssetEventSystems,
    ecs::{
        reflect::{ReflectComponent, ReflectResource},
        system::SystemParam,
    },
    prelude::*,
};

use super::{
    grid::TerminalGrid,
    grid_material::{
        GridMaterial, GridMaterialEffect, GridMaterialEffects, GridMaterialLayerEffect,
    },
    layers::GridDrawing,
    stack::GridStack,
};
use crate::save_support::SaveStateAppExt;

/// One color change: saturation, tint, mix, invert, and alpha.
///
/// The steps run in this fixed order: saturation, tint, mix, invert, alpha. All colors are blended
/// in linear light. [`ColorEffect::default`] changes nothing. Values outside their range are
/// clamped when drawn, and a value that is not finite counts as the neutral value.
#[derive(Reflect, Clone, Copy, Debug, PartialEq)]
#[reflect(Default)]
pub struct ColorEffect {
    saturation: f32,
    tint_color: Color,
    tint_strength: f32,
    mix_color: Color,
    mix_amount: f32,
    invert_amount: f32,
    alpha: f32,
}

impl ColorEffect {
    /// The effect that changes nothing.
    pub const NEUTRAL: Self = Self {
        saturation: 1.0,
        tint_color: Color::WHITE,
        tint_strength: 0.0,
        mix_color: Color::BLACK,
        mix_amount: 0.0,
        invert_amount: 0.0,
        alpha: 1.0,
    };

    /// The effect with saturation `saturation`: 1 keeps the colors, 0 makes them gray, and more
    /// than 1 pushes them further from gray. Negative values count as 0.
    #[must_use]
    pub const fn with_saturation(self, saturation: f32) -> Self {
        Self { saturation, ..self }
    }

    /// The effect that multiplies colors by `color`, `strength` of the way from no change (0) to
    /// the full multiplication (1).
    #[must_use]
    pub const fn with_tint(self, color: Color, strength: f32) -> Self {
        Self {
            tint_color: color,
            tint_strength: strength,
            ..self
        }
    }

    /// The effect that blends colors toward `color`: 0 keeps them, 1 replaces them with `color`.
    #[must_use]
    pub const fn with_mix(self, color: Color, amount: f32) -> Self {
        Self {
            mix_color: color,
            mix_amount: amount,
            ..self
        }
    }

    /// The effect that blends colors toward their opposites: 0 keeps them, 1 inverts them fully.
    #[must_use]
    pub const fn with_invert(self, amount: f32) -> Self {
        Self {
            invert_amount: amount,
            ..self
        }
    }

    /// The effect that multiplies opacity by `alpha`: 1 keeps it, 0 hides what it applies to.
    #[must_use]
    pub const fn with_alpha(self, alpha: f32) -> Self {
        Self { alpha, ..self }
    }

    /// The saturation, 1 for no change.
    pub const fn saturation(&self) -> f32 {
        self.saturation
    }

    /// The color the tint multiplies by.
    pub const fn tint_color(&self) -> Color {
        self.tint_color
    }

    /// How far the tint applies, 0 for no tint.
    pub const fn tint_strength(&self) -> f32 {
        self.tint_strength
    }

    /// The color the mix blends toward.
    pub const fn mix_color(&self) -> Color {
        self.mix_color
    }

    /// How far the mix blends toward its color, 0 for no mix.
    pub const fn mix_amount(&self) -> f32 {
        self.mix_amount
    }

    /// How far colors are inverted, 0 for no inversion.
    pub const fn invert_amount(&self) -> f32 {
        self.invert_amount
    }

    /// The opacity multiplier, 1 for no change.
    pub const fn alpha(&self) -> f32 {
        self.alpha
    }

    /// The values the shader reads: clamped to their ranges, with non-finite values neutral, and
    /// colors in linear light.
    fn to_uniform(self) -> GridMaterialEffect {
        GridMaterialEffect {
            tint_color: linear_color(self.tint_color, 1.0),
            mix_color: linear_color(self.mix_color, 0.0),
            saturation: finite_or(self.saturation, 1.0).max(0.0),
            tint_strength: unit_or(self.tint_strength, 0.0),
            mix_amount: unit_or(self.mix_amount, 0.0),
            invert_amount: unit_or(self.invert_amount, 0.0),
            alpha: unit_or(self.alpha, 1.0),
        }
    }
}

impl Default for ColorEffect {
    fn default() -> Self {
        Self::NEUTRAL
    }
}

fn finite_or(value: f32, neutral: f32) -> f32 {
    if value.is_finite() { value } else { neutral }
}

fn unit_or(value: f32, neutral: f32) -> f32 {
    finite_or(value, neutral).clamp(0.0, 1.0)
}

/// The largest linear channel value the shader receives. Larger values (a bright HDR color)
/// are clamped to it, so one huge channel cannot blow a cell out to pure white.
const MAXIMUM_LINEAR_CHANNEL: f32 = 16.0;

/// Converts to linear light for the shader. A non-finite channel becomes `neutral` (1 for a
/// tint, which multiplies, and 0 for a mix, which blends toward it), and every channel is clamped
/// to 0 up to [`MAXIMUM_LINEAR_CHANNEL`].
fn linear_color(color: Color, neutral: f32) -> Vec4 {
    let linear = LinearRgba::from(color);
    let channel = |value: f32| finite_or(value, neutral).clamp(0.0, MAXIMUM_LINEAR_CHANNEL);
    Vec4::new(
        channel(linear.red),
        channel(linear.green),
        channel(linear.blue),
        0.0,
    )
}

/// A color change for everything a layer draws, or for a whole [`GridStack`] when placed on the
/// stack entity.
///
/// The foreground effect changes each cell's glyph color, including glyphs drawn in their own
/// colors, and the background effect changes the color behind it. Both run before the glyph and
/// the background are composited. A layer's own effect runs first, then its stack's effect, then
/// the [`ScreenEffect`], each on the result of the one before.
///
/// [`LayerEffect::default`] changes nothing.
#[derive(Component, Reflect, Clone, Copy, Debug, PartialEq)]
#[reflect(Component, Default)]
pub struct LayerEffect {
    foreground: ColorEffect,
    background: ColorEffect,
}

impl LayerEffect {
    /// The effect that changes nothing.
    pub const NEUTRAL: Self = Self::both(ColorEffect::NEUTRAL);

    /// An effect that applies `effect` to the foreground and the background alike.
    pub const fn both(effect: ColorEffect) -> Self {
        Self {
            foreground: effect,
            background: effect,
        }
    }

    /// The same effect with `effect` on the foreground.
    #[must_use]
    pub const fn with_foreground(self, effect: ColorEffect) -> Self {
        Self {
            foreground: effect,
            ..self
        }
    }

    /// The same effect with `effect` on the background.
    #[must_use]
    pub const fn with_background(self, effect: ColorEffect) -> Self {
        Self {
            background: effect,
            ..self
        }
    }

    /// The effect on the glyph colors.
    pub const fn foreground(&self) -> &ColorEffect {
        &self.foreground
    }

    /// The effect on the colors behind the glyphs.
    pub const fn background(&self) -> &ColorEffect {
        &self.background
    }

    fn to_uniform(self) -> GridMaterialLayerEffect {
        GridMaterialLayerEffect {
            foreground: self.foreground.to_uniform(),
            background: self.background.to_uniform(),
        }
    }
}

impl Default for LayerEffect {
    fn default() -> Self {
        Self::NEUTRAL
    }
}

/// A color change for everything on the screen that the terminal draws, applied after every
/// layer's and stack's own [`LayerEffect`].
///
/// The default changes nothing. It is saved with savestates.
#[derive(Resource, Reflect, Clone, Copy, Debug, Default, PartialEq)]
#[reflect(Resource, Default)]
pub struct ScreenEffect {
    effect: LayerEffect,
}

impl ScreenEffect {
    /// A screen effect that applies `effect`.
    pub const fn new(effect: LayerEffect) -> Self {
        Self { effect }
    }

    /// The effect applied to the screen.
    pub const fn effect(&self) -> &LayerEffect {
        &self.effect
    }

    /// Replaces the effect applied to the screen.
    pub const fn set(&mut self, effect: LayerEffect) {
        self.effect = effect;
    }
}

fn uniform_or_neutral(effect: Option<&LayerEffect>) -> GridMaterialLayerEffect {
    effect.map_or(GridMaterialLayerEffect::NEUTRAL, |effect| {
        effect.to_uniform()
    })
}

/// The three effects a drawing shows, in the order the shader applies them. Glyph drawings use it
/// too (their shader applies the foreground part only).
pub(super) fn compose_effects(
    layer_effect: Option<&LayerEffect>,
    stack_effect: Option<&LayerEffect>,
    screen_effect: &ScreenEffect,
) -> GridMaterialEffects {
    GridMaterialEffects {
        layer_effect: uniform_or_neutral(layer_effect),
        stack_effect: uniform_or_neutral(stack_effect),
        screen_effect: screen_effect.effect.to_uniform(),
    }
}

/// The effects for the drawing of `layer`, read straight from the world, or `None` when there is
/// no [`ScreenEffect`].
///
/// A rebuilt drawing needs its effects before the effect system next runs.
pub(super) fn effects_in_world(world: &World, layer: Entity) -> Option<GridMaterialEffects> {
    let screen_effect = world.get_resource::<ScreenEffect>()?;
    let stack_effect = world
        .get::<ChildOf>(layer)
        .map(|parent| parent.parent())
        .filter(|&parent| world.get::<GridStack>(parent).is_some())
        .and_then(|parent| world.get::<LayerEffect>(parent));
    Some(compose_effects(
        world.get::<LayerEffect>(layer),
        stack_effect,
        screen_effect,
    ))
}

/// Whether the foreground alpha is 0 at some level and the background alpha is 0 at some level,
/// so nothing of the layer is visible. One part alone at 0 leaves the other showing.
fn hides_everything(effects: [Option<&LayerEffect>; 3]) -> bool {
    let has_zero_alpha = |part: fn(&LayerEffect) -> &ColorEffect| {
        effects
            .iter()
            .copied()
            .flatten()
            .any(|effect| part(effect).to_uniform().alpha <= 0.0)
    };
    has_zero_alpha(LayerEffect::foreground) && has_zero_alpha(LayerEffect::background)
}

/// What picking reads to skip layers that the effects make fully transparent.
#[derive(SystemParam)]
pub(super) struct EffectHiding<'w, 's> {
    stacks: Query<'w, 's, &'static LayerEffect, With<GridStack>>,
    screen_effect: Res<'w, ScreenEffect>,
}

impl EffectHiding<'_, '_> {
    /// Whether the combined foreground alpha and the combined background alpha of the layer, its
    /// stack, and the screen are both exactly 0. `parent` is the layer's `ChildOf`; a parent
    /// without a stack effect counts as none.
    pub(super) fn hides_layer(
        &self,
        layer_effect: Option<&LayerEffect>,
        parent: Option<&ChildOf>,
    ) -> bool {
        let stack_effect = parent.and_then(|parent| self.stacks.get(parent.parent()).ok());
        hides_everything([layer_effect, stack_effect, Some(&self.screen_effect.effect)])
    }
}

/// A drawing's material is missing from `Assets<GridMaterial>`.
#[derive(Debug)]
struct MaterialMissing;

impl fmt::Display for MaterialMissing {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "a drawing's material is not in Assets<GridMaterial>"
        )
    }
}

impl std::error::Error for MaterialMissing {}

/// Stores `wanted` in the material only when it differs, because Bevy uploads a flagged material
/// again. Returns whether it wrote.
fn write_effects_if_changed(
    materials: &mut Assets<GridMaterial>,
    handle: &Handle<GridMaterial>,
    wanted: GridMaterialEffects,
) -> Result<bool, MaterialMissing> {
    if materials.get(handle).ok_or(MaterialMissing)?.effects == wanted {
        return Ok(false);
    }
    materials
        .get_mut(handle)
        .ok_or(MaterialMissing)?
        .into_inner()
        .effects = wanted;
    Ok(true)
}

/// Writes each drawing's composed effects into its material, only when they differ.
///
/// A drawing whose parent is not a grid yet is skipped: that happens while a savestate loads.
///
/// # Errors
///
/// Returns an error when a drawing's material is gone from its asset collection.
pub(super) fn apply_effects(
    drawings: Query<(&ChildOf, &MeshMaterial2d<GridMaterial>), With<GridDrawing>>,
    layers: Query<(Option<&LayerEffect>, Option<&ChildOf>), With<TerminalGrid>>,
    stacks: Query<&LayerEffect, With<GridStack>>,
    screen_effect: Res<ScreenEffect>,
    mut materials: ResMut<Assets<GridMaterial>>,
) -> Result {
    for (drawing_parent, material) in &drawings {
        let Ok((layer_effect, layer_parent)) = layers.get(drawing_parent.parent()) else {
            continue;
        };
        let stack_effect = layer_parent.and_then(|parent| stacks.get(parent.parent()).ok());
        let wanted = compose_effects(layer_effect, stack_effect, &screen_effect);
        write_effects_if_changed(&mut materials, &material.0, wanted)?;
    }
    Ok(())
}

/// Registers the effect types for savestates and keeps every drawing's material up to date.
pub(super) fn add_effect_systems(app: &mut App) {
    app.init_resource::<ScreenEffect>()
        .register_saved_component::<LayerEffect>()
        .register_saved_resource::<ScreenEffect>()
        .add_systems(PostUpdate, apply_effects.before(AssetEventSystems));
}

#[cfg(test)]
mod tests {
    use bevy::ecs::system::RunSystemOnce;

    use super::*;
    use crate::terminal::{Cell, atlas::AtlasLayout};

    const LUMINANCE_WEIGHTS: Vec3 = Vec3::new(0.2126, 0.7152, 0.0722);

    /// The shader's `apply_effect`, written the same way; keep the two in sync. The glyph shader
    /// (`apply_glyph_effect` in grid_glyph.wesl) is a copy of it, so change all three together.
    fn mirror_effect(color: Vec4, effect: &GridMaterialEffect) -> Vec4 {
        let mut rgb = color.truncate();
        if effect.saturation != 1.0 {
            let luminance = Vec3::splat(rgb.dot(LUMINANCE_WEIGHTS));
            rgb = luminance.lerp(rgb, effect.saturation).max(Vec3::ZERO);
        }
        if effect.tint_strength > 0.0 {
            rgb *= Vec3::ONE.lerp(effect.tint_color.truncate(), effect.tint_strength);
        }
        if effect.mix_amount > 0.0 {
            rgb = rgb.lerp(effect.mix_color.truncate(), effect.mix_amount);
        }
        if effect.invert_amount > 0.0 {
            rgb = rgb.lerp(Vec3::ONE - rgb, effect.invert_amount);
        }
        rgb.extend(color.w * effect.alpha)
    }

    /// The shader's foreground chain: layer, then stack, then screen. The glyph shader runs the
    /// same chain on a glyph's color, so keep grid_glyph.wesl in sync too.
    fn mirror_foreground(color: Vec4, effects: &GridMaterialEffects) -> Vec4 {
        let color = mirror_effect(color, &effects.layer_effect.foreground);
        let color = mirror_effect(color, &effects.stack_effect.foreground);
        mirror_effect(color, &effects.screen_effect.foreground)
    }

    /// The shader's background chain: layer, then stack, then screen.
    fn mirror_background(color: Vec4, effects: &GridMaterialEffects) -> Vec4 {
        let color = mirror_effect(color, &effects.layer_effect.background);
        let color = mirror_effect(color, &effects.stack_effect.background);
        mirror_effect(color, &effects.screen_effect.background)
    }

    fn assert_close(actual: Vec4, expected: Vec4) {
        assert!(
            actual.abs_diff_eq(expected, 1e-5),
            "{actual} is not {expected}"
        );
    }

    #[test]
    fn the_default_effect_changes_nothing_bit_for_bit() {
        let samples = [
            Vec4::new(0.0, 0.0, 0.0, 0.0),
            Vec4::new(1.0, 1.0, 1.0, 1.0),
            Vec4::new(0.2, 0.7, 0.05, 0.3),
            Vec4::new(0.123_456, 0.654_321, 0.999, 0.5),
        ];
        let default_effect = LayerEffect::default();
        let neutral = compose_effects(
            Some(&default_effect),
            Some(&default_effect),
            &ScreenEffect::default(),
        );
        for sample in samples {
            assert_eq!(mirror_foreground(sample, &neutral), sample);
            assert_eq!(mirror_background(sample, &neutral), sample);
        }
    }

    #[test]
    fn non_finite_and_huge_color_channels_become_neutral_or_clamped() {
        let broken = Color::linear_rgb(f32::NAN, f32::INFINITY, -f32::INFINITY);
        let uniform = ColorEffect::NEUTRAL
            .with_tint(broken, 1.0)
            .with_mix(broken, 1.0)
            .to_uniform();
        assert_eq!(uniform.tint_color.truncate(), Vec3::ONE);
        assert_eq!(uniform.mix_color.truncate(), Vec3::ZERO);
        let huge = ColorEffect::NEUTRAL
            .with_tint(Color::linear_rgb(1.0e30, 0.5, 0.25), 1.0)
            .to_uniform();
        assert_eq!(
            huge.tint_color.truncate(),
            Vec3::new(MAXIMUM_LINEAR_CHANNEL, 0.5, 0.25)
        );
    }

    #[test]
    fn steps_run_in_the_order_saturation_tint_mix_invert_alpha() {
        let green = Vec4::new(0.0, 1.0, 0.0, 1.0);
        let gray_then_red = ColorEffect::NEUTRAL
            .with_saturation(0.0)
            .with_tint(Color::LinearRgba(LinearRgba::RED), 1.0);
        // Saturation first: green turns gray, then the red tint keeps only the red channel.
        let gray = LUMINANCE_WEIGHTS.y;
        assert_close(
            mirror_effect(green, &gray_then_red.to_uniform()),
            Vec4::new(gray, 0.0, 0.0, 1.0),
        );
        let black_then_inverted = ColorEffect::NEUTRAL
            .with_mix(Color::BLACK, 1.0)
            .with_invert(1.0)
            .with_alpha(0.5);
        // Mix first: black, then inverted to white, with half the alpha.
        assert_close(
            mirror_effect(green, &black_then_inverted.to_uniform()),
            Vec4::new(1.0, 1.0, 1.0, 0.5),
        );
    }

    #[test]
    fn layer_runs_before_stack_and_stack_before_screen() {
        let layer_effect = LayerEffect::both(ColorEffect::NEUTRAL.with_mix(Color::WHITE, 1.0));
        let screen_effect =
            ScreenEffect::new(LayerEffect::both(ColorEffect::NEUTRAL.with_invert(1.0)));
        let composed = compose_effects(Some(&layer_effect), None, &screen_effect);
        // White from the layer, then inverted by the screen. The other order would end white.
        let gray = Vec4::new(0.3, 0.3, 0.3, 1.0);
        let black = Vec4::new(0.0, 0.0, 0.0, 1.0);
        assert_close(mirror_foreground(gray, &composed), black);
        assert_close(mirror_background(gray, &composed), black);
        let stack_effect = LayerEffect::both(ColorEffect::NEUTRAL.with_alpha(0.5));
        let composed = compose_effects(None, Some(&stack_effect), &ScreenEffect::default());
        assert_eq!(composed.layer_effect, GridMaterialLayerEffect::NEUTRAL);
        assert_eq!(composed.stack_effect.foreground.alpha, 0.5);
        assert_eq!(composed.screen_effect.background.alpha, 1.0);
    }

    #[test]
    fn foreground_and_background_change_separately() {
        let effect = LayerEffect::NEUTRAL
            .with_background(ColorEffect::NEUTRAL.with_invert(1.0))
            .with_foreground(ColorEffect::NEUTRAL.with_alpha(0.25));
        let composed = compose_effects(Some(&effect), None, &ScreenEffect::default());
        let color = Vec4::new(0.2, 0.4, 0.6, 1.0);
        assert_close(
            mirror_foreground(color, &composed),
            Vec4::new(0.2, 0.4, 0.6, 0.25),
        );
        assert_close(
            mirror_background(color, &composed),
            Vec4::new(0.8, 0.6, 0.4, 1.0),
        );
    }

    #[test]
    fn unusable_values_are_clamped_or_neutral() {
        let effect = ColorEffect::NEUTRAL
            .with_saturation(f32::NAN)
            .with_tint(Color::WHITE, 4.0)
            .with_mix(Color::WHITE, -1.0)
            .with_invert(f32::INFINITY)
            .with_alpha(-3.0)
            .to_uniform();
        assert_eq!(effect.saturation, 1.0);
        assert_eq!(effect.tint_strength, 1.0);
        assert_eq!(effect.mix_amount, 0.0);
        assert_eq!(effect.invert_amount, 0.0);
        assert_eq!(effect.alpha, 0.0);
        let negative = ColorEffect::NEUTRAL.with_saturation(-2.0).to_uniform();
        assert_eq!(negative.saturation, 0.0);
    }

    #[test]
    fn a_layer_is_hidden_only_when_both_parts_reach_alpha_zero() {
        let clear = ColorEffect::NEUTRAL.with_alpha(0.0);
        let faint = ColorEffect::NEUTRAL.with_alpha(0.001);
        let clear_foreground = LayerEffect::NEUTRAL.with_foreground(clear);
        let clear_background = LayerEffect::NEUTRAL.with_background(clear);
        let faint_both = LayerEffect::both(faint);
        assert!(!hides_everything([None, None, None]));
        assert!(!hides_everything([Some(&faint_both); 3]));
        assert!(!hides_everything([Some(&clear_foreground), None, None]));
        assert!(!hides_everything([None, Some(&clear_background), None]));
        assert!(hides_everything([
            Some(&LayerEffect::both(clear)),
            None,
            None
        ]));
        assert!(hides_everything([
            None,
            None,
            Some(&LayerEffect::both(clear))
        ]));
        // Foreground cleared by the layer and background by the screen still hides everything.
        assert!(hides_everything([
            Some(&clear_foreground),
            None,
            Some(&clear_background)
        ]));
    }

    fn test_material() -> GridMaterial {
        let layout = AtlasLayout::with_dimensions(UVec2::new(8, 8), 4, 4, 1);
        GridMaterial::new(Handle::default(), Handle::default(), &layout, 1)
    }

    #[test]
    fn the_system_writes_layer_stack_and_screen_effects_into_the_material() -> Result {
        let mut world = World::new();
        world.init_resource::<Assets<GridMaterial>>();
        let screen_effect = LayerEffect::both(ColorEffect::NEUTRAL.with_invert(1.0));
        world.insert_resource(ScreenEffect::new(screen_effect));
        let stack_effect = LayerEffect::both(ColorEffect::NEUTRAL.with_alpha(0.5));
        let layer_effect =
            LayerEffect::NEUTRAL.with_foreground(ColorEffect::NEUTRAL.with_saturation(0.0));
        let stack = world.spawn((GridStack, stack_effect)).id();
        let layer = world
            .spawn((
                TerminalGrid::new(1, 1, Cell::default()),
                layer_effect,
                ChildOf(stack),
            ))
            .id();
        let handle = world
            .resource_mut::<Assets<GridMaterial>>()
            .add(test_material());
        world.spawn((GridDrawing, ChildOf(layer), MeshMaterial2d(handle.clone())));

        let applied: Result = world
            .run_system_once(apply_effects)
            .expect("the effect system runs");
        applied?;

        let materials = world.resource::<Assets<GridMaterial>>();
        let effects = materials.get(&handle).ok_or(MaterialMissing)?.effects;
        assert_eq!(effects.layer_effect, layer_effect.to_uniform());
        assert_eq!(effects.stack_effect, stack_effect.to_uniform());
        assert_eq!(effects.screen_effect, screen_effect.to_uniform());
        Ok(())
    }

    #[test]
    fn the_material_is_written_only_when_the_effects_differ() -> Result {
        let mut materials = Assets::<GridMaterial>::default();
        let handle = materials.add(test_material());
        let neutral = GridMaterialEffects::NEUTRAL;
        assert!(!write_effects_if_changed(&mut materials, &handle, neutral)?);
        let changed = compose_effects(
            Some(&LayerEffect::both(ColorEffect::NEUTRAL.with_invert(1.0))),
            None,
            &ScreenEffect::default(),
        );
        assert!(write_effects_if_changed(&mut materials, &handle, changed)?);
        assert!(!write_effects_if_changed(&mut materials, &handle, changed)?);
        assert!(write_effects_if_changed(&mut materials, &handle, neutral)?);
        Ok(())
    }

    #[test]
    fn effects_in_world_use_only_a_stacks_own_effect() {
        let mut world = World::new();
        world.insert_resource(ScreenEffect::default());
        let stack_effect = LayerEffect::both(ColorEffect::NEUTRAL.with_alpha(0.25));
        let stack = world.spawn((GridStack, stack_effect)).id();
        let in_stack = world.spawn(ChildOf(stack)).id();
        let plain_parent = world.spawn(stack_effect).id();
        let under_plain = world.spawn(ChildOf(plain_parent)).id();
        let in_stack_effects = effects_in_world(&world, in_stack);
        assert_eq!(
            in_stack_effects.map(|effects| effects.stack_effect.background.alpha),
            Some(0.25)
        );
        let under_plain_effects = effects_in_world(&world, under_plain);
        assert_eq!(
            under_plain_effects.map(|effects| effects.stack_effect),
            Some(GridMaterialLayerEffect::NEUTRAL)
        );
    }

    #[test]
    fn effects_in_world_need_the_screen_effect() {
        let mut world = World::new();
        let layer = world.spawn_empty().id();
        assert!(effects_in_world(&world, layer).is_none());
    }
}
