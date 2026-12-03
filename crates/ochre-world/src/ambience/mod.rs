//! What the world sounds like at the camera: wind, and wave, underwater and leaf loops. Wildlife is a game's to add.
mod haze;
mod wind;

use std::f32::consts::TAU;

use bevy::{
    app::{App, Plugin, Startup, Update},
    asset::AssetServer,
    audio::{
        AddAudioSource, AudioPlayer, AudioSink, AudioSinkPlayback, AudioSource, PlaybackSettings,
        SpatialListener, Volume,
    },
    camera::Camera3d,
    ecs::{
        component::Component,
        entity::Entity,
        query::{With, Without},
        resource::Resource,
        schedule::{IntoScheduleConfigs, SystemSet},
        system::{Commands, Local, Query, Res, ResMut},
    },
    math::{ops, Vec3},
    time::Time,
    transform::components::GlobalTransform,
};

use crate::atmosphere::{EasedFeel, Feel};
use crate::sky::{sun_direction, DaylightShare, TimeOfDay};
pub(crate) use ochre_base::math::smoothstep;
use ochre_base::WATER_LEVEL;
use ochre_terrain::world::World;
pub(crate) use wind::SAMPLE_RATE;
pub use haze::MistBanks;
pub use wind::{gust_at, wind_direction, wind_strength, Wind, WindDials};

/// Wind and loops, each as loud as the camera's `Surroundings` call for.
pub struct AmbiencePlugin;

impl Plugin for AmbiencePlugin {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<SurroundingsPlugin>() {
            app.add_plugins(SurroundingsPlugin);
        }
        app.add_audio_source::<Wind>()
            .init_resource::<LoopTrims>()
            .add_systems(Startup, (wind::play_wind, play_loops))
            .add_systems(
                Update,
                (
                    listen_from_camera,
                    (wind::update_wind, mix_loops).after(SenseSurroundings),
                ),
            );
    }
}

/// Keeps `Surroundings` current. Added by `AmbiencePlugin`, or by a game's own plugin that reads it.
pub struct SurroundingsPlugin;

impl Plugin for SurroundingsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<TimeOfDay>()
            .init_resource::<DaylightShare>()
            .init_resource::<WindDials>()
            .init_resource::<Surroundings>()
            .init_resource::<EasedFeel>()
            .init_resource::<crate::atmosphere::HeightFog>()
            .init_resource::<MistBanks>()
            .add_systems(Update, sense_surroundings.in_set(SenseSurroundings))
            .add_systems(Update, ease_feel.after(SenseSurroundings))
            .add_systems(Update, haze::sense_haze.after(ease_feel));
    }
}

// Seconds for the feel to cover most of the way to the country the camera is in.
const FEEL_EASE: f32 = 2.0;

fn ease_feel(around: Res<Surroundings>, time: Res<Time>, mut eased: ResMut<EasedFeel>) {
    let step = 1.0 - (-time.delta_secs() / FEEL_EASE).exp();
    eased.0.ease_towards(around.feel, step);
}

/// The system that updates `Surroundings`, for systems that read it to run after.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct SenseSurroundings;

/// What's round the camera, as far as what it hears goes. The fractions are 0..1.
#[derive(Resource, Debug, Clone, Copy, PartialEq)]
pub struct Surroundings {
    // how high the camera is over the ground or sea, in blocks
    pub altitude: f32,
    // how fast it's moving, in blocks a second
    pub speed: f32,
    pub underwater: bool,
    // how much of what's round it is sea; the rest is land
    pub water: f32,
    // how thick the forest round it is, and right round it, under the trees' crowns
    pub trees: f32,
    pub trees_overhead: f32,
    // 0 where it's cold enough to freeze, up to 1 where it's mild
    pub warmth: f32,
    // how much of each kind of country it is round the camera, see `atmosphere::Feel`
    pub feel: Feel,
    // 1 over desert
    pub desert: f32,
    // how much of what's round it is steppe, 0..1
    pub steppe: f32,
    // how far the ground stands over its surroundings, 0..1: 0.5 on level ground, up on crests, down in hollows
    pub exposure: f32,
    // the climate biome under the camera, None over the base terrain
    pub biome: Option<&'static str>,
    // 1 by day, 0 by night, in between at dawn and dusk
    pub day: f32,
    // how much of a breeze is blowing, see `WindDials`
    pub breeze: f32,
}

impl Default for Surroundings {
    fn default() -> Self {
        Self {
            altitude: 0.0,
            speed: 0.0,
            underwater: false,
            water: 0.0,
            trees: 0.0,
            trees_overhead: 0.0,
            warmth: 1.0,
            feel: Feel::default(),
            desert: 0.0,
            steppe: 0.0,
            exposure: 0.5,
            biome: None,
            day: 1.0,
            breeze: 0.0,
        }
    }
}

// Seconds between samples of the terrain round the camera; the loops glide to new volumes anyway.
const SENSE_SECONDS: f32 = 0.25;
// Rings of columns round the camera: radius in blocks, weight per column; the camera's column weighs as the inner
const RINGS: [(f32, f32); 2] = [(24.0, 2.0), (64.0, 1.0)];
const RING_COLUMNS: usize = 8;
const CENTRE_WEIGHT: f32 = 2.0;
// The tree density, see `Biome::tree_density`, that sounds like the depths of a forest.
const DENSE_FOREST: f64 = 0.4;
// Every ambient sound's share of its own level (-10 dB), so the whole bed sits under the music.
pub(crate) const AMBIENCE_TRIM: f32 = 0.32;
// The temperatures, see `NoiseGenerator::temperature`, between which the cold sets in.
const FREEZING: (f32, f32) = (0.15, 0.35);

/// When the camera was last sensed, and where it was, for its speed.
#[derive(Default)]
struct Sensed {
    since: f32,
    last: Option<Vec3>,
}

#[allow(clippy::too_many_arguments)]
fn sense_surroundings(
    time: Res<Time>,
    world: Res<World>,
    clock: Res<TimeOfDay>,
    share: Res<DaylightShare>,
    dials: Res<WindDials>,
    camera: Query<&GlobalTransform, With<Camera3d>>,
    mut around: ResMut<Surroundings>,
    mut sensed: Local<Sensed>,
) {
    let Ok(camera) = camera.single() else {
        return;
    };
    sensed.since += time.delta_secs();
    if sensed.last.is_some() && sensed.since < SENSE_SECONDS {
        return;
    }
    let eye = camera.translation();
    let speed = match sensed.last.replace(eye) {
        Some(last) if sensed.since > 0.0 => last.distance(eye) / sensed.since,
        _ => 0.0,
    };
    sensed.since = 0.0;

    let store = &world.region_store;
    let noise = store.terrain();
    let ground = store
        .get_height(eye.x.floor() as i64, eye.z.floor() as i64)
        .max(WATER_LEVEL as f64) as f32;
    let (mut water, mut trees, mut total, mut steppe) = (0.0, 0.0, 0.0, 0.0);
    let (mut overhead, mut overhead_total) = (0.0, 0.0);
    // the camera's own column and the inner ring count as overhead
    let mut sample = |x: f32, z: f32, weight: f32, is_overhead: bool| {
        let column = noise.sample(x as f64, z as f64);
        let mut cover = 0.0;
        if column.height < WATER_LEVEL as f64 {
            water += weight;
        } else {
            cover = (column.trees / DENSE_FOREST).min(1.0) as f32;
            trees += weight * cover;
            steppe += weight * (noise.biomes().name(column.biome) == Some("steppe")) as u8 as f32;
        }
        total += weight;
        if is_overhead {
            overhead += weight * cover;
            overhead_total += weight;
        }
    };
    sample(eye.x, eye.z, CENTRE_WEIGHT, true);
    for (ring, (radius, weight)) in RINGS.into_iter().enumerate() {
        for i in 0..RING_COLUMNS {
            let (sin, cos) = ops::sin_cos(i as f32 / RING_COLUMNS as f32 * TAU);
            sample(
                eye.x + cos * radius,
                eye.z + sin * radius,
                weight,
                ring == 0,
            );
        }
    }
    let here = noise.sample(eye.x as f64, eye.z as f64);
    let temperature = noise.temperature(eye.x as f64, eye.z as f64);
    let biome = noise.biomes().name(here.biome);

    *around = Surroundings {
        altitude: eye.y - ground,
        speed,
        underwater: world.under_water(eye),
        water: water / total,
        trees: trees / total,
        trees_overhead: overhead / overhead_total,
        warmth: smoothstep(FREEZING.0, FREEZING.1, temperature),
        feel: Feel::at(noise, eye.x as f64, eye.z as f64),
        desert: (biome == Some("desert")) as u8 as f32,
        steppe: steppe / total,
        exposure: noise.exposure(eye.x as f64, eye.z as f64),
        biome,
        day: smoothstep(-0.05, 0.2, sun_direction(share.sun_days(clock.days())).y),
        breeze: dials.breeze(),
    };
}

/// How loud each recorded loop plays, as a share of its own level: 1 by default. A game that plays its own leaf sounds sets `leaves` to 0.
#[derive(Resource, Clone, Copy, Debug, PartialEq)]
pub struct LoopTrims {
    pub leaves: f32,
}

impl Default for LoopTrims {
    fn default() -> Self {
        Self { leaves: 1.0 }
    }
}

impl LoopTrims {
    fn of(&self, kind: Loop) -> f32 {
        if kind == Loop::Leaves { self.leaves.max(0.0) } else { 1.0 }
    }
}

/// A recorded loop, and how loud it plays at most, as the files are all levelled alike.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Loop {
    Waves,
    Underwater,
    Leaves,
}

impl Loop {
    const ALL: [Loop; 3] = [Loop::Waves, Loop::Underwater, Loop::Leaves];

    fn file(self) -> &'static str {
        match self {
            Loop::Waves => "sounds/waves.ogg",
            Loop::Underwater => "sounds/underwater.ogg",
            Loop::Leaves => "sounds/leaves.ogg",
        }
    }

    // Each file's measured loudness and the loudness it plays at in full, in LUFS.
    fn loudness(self) -> (f32, f32) {
        match self {
            Loop::Waves => (-19.7, -30.0),
            Loop::Underwater => (-18.4, -22.0),
            Loop::Leaves => (-20.2, -35.0),
        }
    }

    fn gain(self) -> f32 {
        let (measured, wanted) = self.loudness();
        10f32.powf((wanted - measured) / 20.0) * AMBIENCE_TRIM
    }

    /// How loud this loop should be in these surroundings, 0..1, before its gain.
    pub fn level(self, around: &Surroundings) -> f32 {
        if around.underwater {
            return (self == Loop::Underwater) as u8 as f32;
        }
        // what's on the ground fades as the camera climbs away from it
        let near = |from, to| 1.0 - smoothstep(from, to, around.altitude);
        match self {
            // frozen sea doesn't break on the shore
            Loop::Waves => around.water * around.warmth * near(10.0, 120.0),
            Loop::Underwater => 0.0,
            // only under the trees' crowns, and only while a breeze stirs them
            Loop::Leaves => around.trees_overhead * around.breeze * near(8.0, 40.0),
        }
    }
}

// How long the loops take to follow the surroundings, in seconds.
const LOOP_FOLLOW_SECONDS: f32 = 1.5;

fn play_loops(mut commands: Commands, assets: Res<AssetServer>) {
    for kind in Loop::ALL {
        commands.spawn((
            kind,
            AudioPlayer::<AudioSource>(assets.load(kind.file())),
            PlaybackSettings::LOOP.with_volume(Volume::SILENT),
        ));
    }
}

fn mix_loops(
    time: Res<Time>,
    around: Res<Surroundings>,
    trims: Res<LoopTrims>,
    mut loops: Query<(&Loop, &mut AudioSink)>,
) {
    let follow = 1.0 - (-time.delta_secs() / LOOP_FOLLOW_SECONDS).exp();
    for (kind, mut sink) in &mut loops {
        let current = sink.volume().to_linear();
        // square-rooted, as loudness goes by power: a third the thickness is about 5 dB quieter, not 10
        let wanted = kind.level(&around).sqrt() * kind.gain() * trims.of(*kind);
        let volume = current + (wanted - current) * follow;
        sink.set_volume(Volume::Linear(volume));
        // a loop no one can hear is paused, so it isn't decoded for nothing
        let silent = volume < SILENT && wanted < SILENT;
        if silent && !sink.is_paused() {
            sink.pause();
        } else if !silent && sink.is_paused() {
            sink.play();
        }
    }
}

// How quiet a loop is, as a linear volume, before it's paused, see `mix_loops`.
const SILENT: f32 = 1e-3;

/// Hears from the camera, for sounds a game places in the world.
fn listen_from_camera(
    mut commands: Commands,
    cameras: Query<Entity, (With<Camera3d>, Without<SpatialListener>)>,
) {
    for camera in &cameras {
        commands.entity(camera).insert(SpatialListener::default());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn levels(around: Surroundings) -> Vec<(Loop, f32)> {
        Loop::ALL
            .into_iter()
            .map(|kind| (kind, kind.level(&around)))
            .filter(|(_, level)| *level > 0.01)
            .collect()
    }

    #[test]
    fn test_leaves_rustle_only_under_trees_in_a_breeze() {
        let still = Surroundings {
            trees: 0.9,
            trees_overhead: 0.9,
            ..Default::default()
        };
        assert_eq!(0.0, Loop::Leaves.level(&still));
        let breeze = Surroundings {
            breeze: 1.0,
            ..still
        };
        assert!(Loop::Leaves.level(&breeze) > 0.8);
        // forest down the slope doesn't rustle over a bare peak
        let peak = Surroundings {
            trees_overhead: 0.0,
            ..breeze
        };
        assert_eq!(0.0, Loop::Leaves.level(&peak));
    }

    #[test]
    fn test_underwater_hears_only_the_water() {
        let around = Surroundings {
            underwater: true,
            water: 1.0,
            trees: 0.5,
            ..Default::default()
        };
        assert_eq!(vec![(Loop::Underwater, 1.0)], levels(around));
    }

    #[test]
    fn test_the_ground_falls_quiet_high_up_and_the_sea_freezes_silent() {
        let coast = Surroundings {
            water: 0.5,
            trees: 0.5,
            ..Default::default()
        };
        assert!(Loop::Waves.level(&coast) > 0.4);
        let high = Surroundings {
            altitude: 200.0,
            ..coast
        };
        assert!(levels(high).is_empty());
        let frozen = Surroundings {
            warmth: 0.0,
            ..coast
        };
        assert_eq!(0.0, Loop::Waves.level(&frozen));
    }
}
