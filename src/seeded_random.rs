//! One master seed per run, split into independent random streams by purpose.

// The game has no random features yet, so the public API is only used by tests for now.
#![cfg_attr(
    not(test),
    expect(dead_code, reason = "no game system draws random numbers yet")
)]

use std::collections::BTreeMap;

use bevy::prelude::*;
use bevy_save_state::SaveStateAppExt;
use rand::rngs::{ChaCha8Rng, SysRng};
use rand::{SeedableRng, TryRng};
use serde::{Deserialize, Serialize};

#[cfg(feature = "input_driver")]
use bevy_input_driver::DriverSeed;

/// What a random stream is used for.
///
/// Add new purposes with new numbers. Never renumber or reuse a number, because that
/// changes what existing seeds produce.
#[repr(u64)]
#[derive(Reflect, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RandomStream {
    /// Anything that has no stream of its own yet.
    General = 0,
}

/// Everything needed to rebuild a [`ChaCha8Rng`] at exactly the same point in its sequence.
#[derive(Serialize, Deserialize)]
struct GeneratorSnapshot {
    seed: [u8; 32],
    stream: u64,
    word_position: u128,
}

impl From<SaveableChaCha8Rng> for GeneratorSnapshot {
    fn from(saveable: SaveableChaCha8Rng) -> Self {
        Self::of(&saveable.0)
    }
}

impl GeneratorSnapshot {
    fn of(generator: &ChaCha8Rng) -> Self {
        Self {
            seed: generator.get_seed(),
            stream: generator.get_stream(),
            word_position: generator.get_word_pos(),
        }
    }
}

impl From<GeneratorSnapshot> for SaveableChaCha8Rng {
    fn from(snapshot: GeneratorSnapshot) -> Self {
        let mut generator = ChaCha8Rng::from_seed(snapshot.seed);
        // The stream must be set first: changing it afterwards would move the word position.
        generator.set_stream(snapshot.stream);
        generator.set_word_pos(snapshot.word_position);
        Self(generator)
    }
}

/// A [`ChaCha8Rng`] that Bevy reflection and the savestate file can store.
///
/// The generator itself has no serde or reflection support, so it is saved as its seed,
/// stream, and word position.
#[derive(Reflect, Serialize, Deserialize, Debug)]
#[reflect(opaque, Serialize, Deserialize, Clone, Debug)]
#[serde(from = "GeneratorSnapshot", into = "GeneratorSnapshot")]
struct SaveableChaCha8Rng(ChaCha8Rng);

// rand 0.10 leaves ChaCha8Rng without Clone so streams are not duplicated by accident.
// Reflection and serde need copies only while saving, so rebuilding at the same position is safe.
impl Clone for SaveableChaCha8Rng {
    fn clone(&self) -> Self {
        GeneratorSnapshot::of(&self.0).into()
    }
}

/// The master seed of this run and the generators derived from it.
///
/// Game systems take `ResMut<RandomStreams>` and draw only from their own purpose's stream.
/// Never call `rand::rng()` or other unseeded sources in game code, or a seed can no longer
/// reproduce a run. The resource is ready from `Startup` on. It is a saved resource, so a
/// savestate load continues every sequence exactly where it was.
#[derive(Resource, Reflect, Debug)]
#[reflect(Resource)]
pub struct RandomStreams {
    master_seed: u64,
    // Ordered map so the save text is identical on every run.
    generators: BTreeMap<RandomStream, SaveableChaCha8Rng>,
}

impl RandomStreams {
    fn from_master_seed(master_seed: u64) -> Self {
        Self {
            master_seed,
            generators: BTreeMap::new(),
        }
    }

    /// The master seed every stream of this run derives from.
    pub fn master_seed(&self) -> u64 {
        self.master_seed
    }

    /// The generator for `purpose`, created on first use.
    pub fn stream(&mut self, purpose: RandomStream) -> &mut ChaCha8Rng {
        let master_seed = self.master_seed;
        &mut self
            .generators
            .entry(purpose)
            .or_insert_with(|| SaveableChaCha8Rng(generator_for(master_seed, purpose)))
            .0
    }
}

// Deriving by a fixed purpose number means adding, removing, or reordering streams never
// changes what existing seeds produce. ChaCha8 is a fixed, portable algorithm, unlike StdRng,
// whose algorithm may change between rand versions.
fn generator_for(master_seed: u64, purpose: RandomStream) -> ChaCha8Rng {
    let mut generator = ChaCha8Rng::seed_from_u64(master_seed);
    generator.set_stream(purpose as u64);
    generator
}

/// Provides [`RandomStreams`] for the whole game.
pub struct SeededRandomPlugin;

impl Plugin for SeededRandomPlugin {
    fn build(&self, app: &mut App) {
        // PreStartup so the driver's seed exists whatever the plugin order, and game
        // Startup systems can already use the streams.
        app.register_saved_resource::<RandomStreams>()
            .add_systems(PreStartup, insert_random_streams);

        #[cfg(feature = "input_driver")]
        app.add_systems(Startup, log_first_general_value)
            .add_systems(
                Update,
                reseed_when_driver_seed_changes.run_if(resource_changed::<DriverSeed>),
            );
    }
}

fn pick_os_seed() -> Result<u64, BevyError> {
    Ok(SysRng.try_next_u64()?)
}

#[cfg(feature = "input_driver")]
fn insert_random_streams(mut commands: Commands, driver_seed: Res<DriverSeed>) -> Result {
    let master_seed = match driver_seed.0 {
        Some(seed) => seed,
        None => pick_os_seed()?,
    };
    log_master_seed(master_seed);
    commands.insert_resource(RandomStreams::from_master_seed(master_seed));
    Ok(())
}

#[cfg(not(feature = "input_driver"))]
fn insert_random_streams(mut commands: Commands) -> Result {
    let master_seed = pick_os_seed()?;
    log_master_seed(master_seed);
    commands.insert_resource(RandomStreams::from_master_seed(master_seed));
    Ok(())
}

fn log_master_seed(master_seed: u64) {
    info!("master random seed: {master_seed} (rerun with --seed {master_seed} under cargo dev)");
}

/// Rebuilds every stream when a test sets a seed live, even the current one, so re-sending
/// the same seed replays the random sequences from their start.
#[cfg(feature = "input_driver")]
fn reseed_when_driver_seed_changes(
    driver_seed: Res<DriverSeed>,
    mut streams: ResMut<RandomStreams>,
) {
    // The first change is the driver inserting the launch seed, which PreStartup already used.
    if driver_seed.is_added() {
        return;
    }
    let Some(new_seed) = driver_seed.0 else {
        return;
    };
    *streams = RandomStreams::from_master_seed(new_seed);
    log_master_seed(new_seed);
}

/// Draws from a separate generator so the check never consumes game randomness.
#[cfg(feature = "input_driver")]
fn log_first_general_value(streams: Res<RandomStreams>) {
    use rand::Rng as _;

    let value = generator_for(streams.master_seed, RandomStream::General).next_u64();
    info!("random check: first General value {value}");
}

#[cfg(test)]
mod tests {
    use rand::Rng as _;

    use super::*;

    const OTHER_PURPOSE_NUMBER: u64 = 7;

    fn draw_values(generator: &mut ChaCha8Rng) -> [u64; 4] {
        std::array::from_fn(|_| generator.next_u64())
    }

    fn general_values(streams: &mut RandomStreams) -> [u64; 4] {
        draw_values(streams.stream(RandomStream::General))
    }

    #[test]
    fn same_master_and_purpose_give_the_same_sequence() {
        let first = general_values(&mut RandomStreams::from_master_seed(42));
        let second = general_values(&mut RandomStreams::from_master_seed(42));
        assert_eq!(first, second);
    }

    #[test]
    fn different_purposes_give_different_sequences() {
        let mut general = generator_for(42, RandomStream::General);
        let mut other = ChaCha8Rng::seed_from_u64(42);
        other.set_stream(OTHER_PURPOSE_NUMBER);
        assert_ne!(draw_values(&mut general), draw_values(&mut other));
    }

    #[test]
    fn different_masters_give_different_sequences() {
        let first = general_values(&mut RandomStreams::from_master_seed(42));
        let second = general_values(&mut RandomStreams::from_master_seed(43));
        assert_ne!(first, second);
    }

    #[test]
    fn rebuilding_from_a_new_seed_resets_streams() {
        let mut streams = RandomStreams::from_master_seed(42);
        let _ = general_values(&mut streams);
        streams = RandomStreams::from_master_seed(43);
        assert!(streams.generators.is_empty());
        assert_eq!(streams.master_seed(), 43);
        assert_eq!(
            general_values(&mut streams),
            general_values(&mut RandomStreams::from_master_seed(43))
        );
    }

    #[test]
    fn rebuilding_from_the_same_seed_replays_from_the_start() {
        let mut streams = RandomStreams::from_master_seed(42);
        let first_run = general_values(&mut streams);
        let _ = general_values(&mut streams);
        streams = RandomStreams::from_master_seed(42);
        assert_eq!(general_values(&mut streams), first_run);
    }

    fn next_three_general_values(app: &mut App) -> [u64; 3] {
        let mut streams = app.world_mut().resource_mut::<RandomStreams>();
        let generator = streams.stream(RandomStream::General);
        std::array::from_fn(|_| generator.next_u64())
    }

    #[test]
    fn savestate_load_continues_the_sequence_exactly() -> Result<(), bevy_save_state::SaveStateError>
    {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy_save_state::SaveStatePlugin))
            .register_saved_resource::<RandomStreams>()
            .insert_resource(RandomStreams::from_master_seed(42));
        let _ = next_three_general_values(&mut app);

        let saved_text = bevy_save_state::save_world_to_string(app.world_mut())?;
        let expected_next = next_three_general_values(&mut app);
        bevy_save_state::load_world_from_string(app.world_mut(), &saved_text)?;

        assert_eq!(next_three_general_values(&mut app), expected_next);
        bevy_save_state::load_world_from_string(app.world_mut(), &saved_text)?;
        assert_eq!(
            bevy_save_state::save_world_to_string(app.world_mut())?,
            saved_text
        );
        Ok(())
    }

    #[test]
    fn independently_built_generators_agree() {
        let mut from_streams = RandomStreams::from_master_seed(42);
        let mut by_hand = ChaCha8Rng::seed_from_u64(42);
        by_hand.set_stream(0);
        assert_eq!(
            from_streams.stream(RandomStream::General).next_u64(),
            by_hand.next_u64()
        );
    }
}
