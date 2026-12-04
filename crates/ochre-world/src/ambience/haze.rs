//! Hands the land's shaders the haze of the country round the camera, on 16 compass points and 3 rings.

use std::f32::consts::TAU;

use bevy::prelude::*;
use ochre_base::{math::smoothstep, WATER_LEVEL};
use ochre_terrain::{curvature::Curvature, world::World};

use super::{wind_direction, EasedFeel};
use crate::atmosphere::{Atmosphere, Feel, HeightFog};
use crate::sky::{sun_direction, TimeOfDay};

const POINTS: usize = 16;
// Blocks out to each ring, matching `HAZE_RINGS` in `curvature.wesl`.
const RINGS: [f32; 3] = [1000.0, 3000.0, 8000.0];
// Seconds between senses, and for the rings to glide to what they last sensed.
const SENSE_SECONDS: f32 = 0.5;
const EASE_SECONDS: f32 = 2.0;

// Blocks out to the rings of ground the fog's floor is sensed on, and the share of the land among them under it: the low ground, not the lowest pit.
const FLOOR_RINGS: [f32; 3] = [150.0, 500.0, 1500.0];
const FLOOR_SHARE: f32 = 0.25;
// The most of the view the fog's bed and a mist bank may hide.
const BED_MOST: f32 = 0.7;
const MIST_MOST: f32 = 0.75;
// Mist banks' tops rise and fall this many blocks about the low ground, in shapes this many blocks across that drift downwind this many blocks a second.
const BANK_DEPTH: f32 = 14.0;
const BANK_SIZE: f32 = 140.0;
const BANK_DRIFT: f32 = 0.8;
// How much of the banks is burned off at their thickest, and how much more once the sun has taken them all.
const BURN_LEAST: f32 = 0.3;
const BURN_MORE: f32 = 0.5;

/// How much of a country's fog lies when the sun is `sun_height` up `days` through the day (0 midnight, 0.5 noon), as shares of its bed and its ground mist: the bed thickens as the sun sinks, and ground mist forms after dusk, is thickest at dawn and burns off by mid-morning.
fn fog_by_time(days: f32, sun_height: f32) -> (f32, f32) {
    let bed = 0.7 + 0.3 * (1.0 - smoothstep(0.0, 0.45, sun_height));
    let days = days.rem_euclid(1.0);
    let mist = if days < 0.26 {
        0.6 + 0.4 * smoothstep(0.0, 0.26, days)
    } else if days < 0.5 {
        1.0 - smoothstep(0.26, 0.38, days)
    } else {
        0.6 * smoothstep(0.72, 1.0, days)
    };
    (bed, mist)
}

/// Mist banks lying in the low ground round the camera, as `fog.wesl` draws them, so a game can put things on or in them: 0 density for none.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq)]
pub struct MistBanks {
    /// per-block density inside a bank
    pub density: f32,
    /// the low ground a bank's top rises and falls about, and by how much
    pub floor: f32,
    pub depth: f32,
    /// how far the banks have drifted, in blocks
    pub drift: Vec2,
    /// how much of them the sun has burned off: at 1 only hollows under the floor keep any
    pub burn: f32,
}

impl MistBanks {
    /// The height of the mist's top at `x`, `z`: ground under it lies in a bank. `bank_top` in `fog.wesl` is the same.
    pub fn top(&self, x: f32, z: f32) -> f32 {
        self.floor + self.depth * (value_noise((Vec2::new(x, z) - self.drift) / BANK_SIZE) - self.burn)
    }
}

// `hash2` in `hash.wesl`: 0..1 for the whole-number cell `p` is in.
fn hash2(p: Vec2) -> f32 {
    let (x, y) = (p.x.floor() as i32 as u32, p.y.floor() as i32 as u32);
    let mut h = x.wrapping_mul(0x8da6b343) ^ y.wrapping_mul(0xd8163841);
    h = (h ^ (h >> 15)).wrapping_mul(0x2c1b3c6d);
    h = (h ^ (h >> 12)).wrapping_mul(0x297a2d39);
    h ^= h >> 15;
    h as f32 / 4294967295.0
}

// `value_noise` in `hash.wesl`.
fn value_noise(p: Vec2) -> f32 {
    let cell = p.floor();
    let f = p - cell;
    let u = f * f * (3.0 - 2.0 * f);
    let bottom = hash2(cell).lerp(hash2(cell + Vec2::X), u.x);
    let top = hash2(cell + Vec2::Y).lerp(hash2(cell + Vec2::ONE), u.x);
    bottom.lerp(top, u.y)
}

// A haze's tint and how much more or less of it there is: what a ring point hands the shader.
type Haze = [f32; 4];

fn haze_of(atmosphere: &Atmosphere) -> Haze {
    let [r, g, b] = atmosphere.haze_tint;
    [r, g, b, atmosphere.haze_density]
}

// The ground or sea's height at `x`, `z`, from the world map: a region read here would be computed on the main thread, far past what is loaded.
fn store_height(world: &World, x: f32, z: f32) -> f32 {
    world.region_store.terrain().height(x.floor() as f64, z.floor() as f64).max(WATER_LEVEL as f64) as f32
}

#[derive(Default)]
pub(super) struct Rings {
    since: f32,
    started: bool,
    target: [[Haze; 3]; POINTS],
    now: [[Haze; 3]; POINTS],
    // the height of the low ground round the camera, sensed and as eased
    floor_target: f32,
    floor: f32,
    // how near rivers and lakes the ground round the camera is, sensed and as eased
    wet_target: f32,
    wet: f32,
    drift: Vec2,
    // the sense under way: the next compass point, and the heights and water closeness gathered so far
    point: usize,
    heights: Vec<f32>,
    wet_sum: f32,
}

// One compass point of a sense: its haze on the three rings, and the ground and water on the floor's rings.
fn sense_point(rings: &mut Rings, world: &World, eye: Vec3, point: usize) {
    let terrain = world.region_store.terrain();
    // the shader's turn is 0 at -pi round to 16 at pi, see `haze_toward`
    let angle = (point as f32 / POINTS as f32 - 0.5) * TAU;
    for (ring, distance) in RINGS.into_iter().enumerate() {
        let (x, z) = ((eye.x + angle.cos() * distance) as f64, (eye.z + angle.sin() * distance) as f64);
        rings.target[point][ring] = haze_of(&Atmosphere::of(&Feel::at(terrain, x, z)));
    }
    let angle = point as f32 / POINTS as f32 * TAU;
    rings.heights.extend(FLOOR_RINGS.map(|distance| store_height(world, eye.x + angle.cos() * distance, eye.z + angle.sin() * distance)));
    let (x, z) = (eye.x + angle.cos() * FLOOR_RINGS[0], eye.z + angle.sin() * FLOOR_RINGS[0]);
    rings.wet_sum += terrain.water_closeness(x as f64, z as f64);
}

#[allow(clippy::too_many_arguments)]
pub(super) fn sense_haze(
    time: Res<Time>,
    world: Res<World>,
    eased: Res<EasedFeel>,
    clock: Res<TimeOfDay>,
    height_fog: Res<HeightFog>,
    camera: Query<&GlobalTransform, With<Camera3d>>,
    curvature: Option<ResMut<Curvature>>,
    mut banks: ResMut<MistBanks>,
    mut rings: Local<Rings>,
) {
    let (Ok(camera), Some(mut curvature)) = (camera.single(), curvature) else {
        return;
    };
    rings.since += time.delta_secs();
    let eye = camera.translation();
    // a sense starts only once the last is done, as at a low frame rate a sweep can outlast `SENSE_SECONDS`
    if !rings.started || (rings.since >= SENSE_SECONDS && rings.point > POINTS) {
        rings.since = 0.0;
        rings.point = 0;
        rings.heights = vec![store_height(&world, eye.x, eye.z)];
        rings.wet_sum = world.region_store.terrain().water_closeness(eye.x as f64, eye.z as f64);
    }
    // a sense samples the full terrain about a hundred times, so it is spread a compass point a frame, all at once only on the first
    while rings.point < POINTS {
        let point = rings.point;
        sense_point(&mut rings, &world, eye, point);
        rings.point += 1;
        if rings.started {
            break;
        }
    }
    if rings.point == POINTS {
        rings.point += 1;
        rings.wet_target = rings.wet_sum / (POINTS + 1) as f32;
        // the low ground of the land only: on a coast the sea would set the floor and leave the gorges and hollows inland clear
        let mut heights = std::mem::take(&mut rings.heights);
        heights.retain(|&height| height > WATER_LEVEL as f32);
        if heights.is_empty() {
            heights.push(WATER_LEVEL as f32);
        }
        heights.sort_by(f32::total_cmp);
        rings.floor_target = heights[(heights.len() as f32 * FLOOR_SHARE) as usize];
        if !rings.started {
            rings.floor = rings.floor_target;
            rings.wet = rings.wet_target;
            rings.now = rings.target;
            rings.started = true;
        }
    }
    let step = 1.0 - (-time.delta_secs() / EASE_SECONDS).exp();
    let atmosphere = Atmosphere::of(&eased.0);
    let here = haze_of(&atmosphere);
    rings.floor += (rings.floor_target - rings.floor) * step;
    rings.wet += (rings.wet_target - rings.wet) * step;
    let days = clock.days();
    let (bed, mist) = fog_by_time(days, sun_direction(days).y);
    let downwind = wind_direction(world.region_store.terrain().prevailing_wind());
    rings.drift += downwind * BANK_DRIFT * time.delta_secs();
    // the banks thin as the sun climbs, and shrink from their edges, so the deepest hollows keep theirs longest
    *banks = MistBanks { density: (atmosphere.mist + rings.wet * atmosphere.wet_mist) * mist.sqrt() * height_fog.mist, floor: rings.floor, depth: BANK_DEPTH, drift: rings.drift, burn: BURN_LEAST + BURN_MORE * (1.0 - mist) };
    curvature.fog_layers = [
        atmosphere.fog * bed * height_fog.bed,
        rings.floor,
        atmosphere.fog_rise.max(1.0),
        BED_MOST,
        banks.density,
        banks.floor,
        banks.depth,
        MIST_MOST,
        banks.drift.x,
        banks.drift.y,
        banks.burn,
        BANK_SIZE,
        atmosphere.aerial,
        atmosphere.scatter,
        downwind.x,
        downwind.y,
        atmosphere.veil_warm,
        0.0,
        0.0,
        0.0,
    ];
    for point in 0..POINTS {
        for ring in 0..3 {
            let target = rings.target[point][ring];
            for (now, to) in rings.now[point][ring].iter_mut().zip(target) {
                *now += (to - *now) * step;
            }
        }
        let (first, hazes) = (point * 16, [here, rings.now[point][0], rings.now[point][1], rings.now[point][2]]);
        for (i, haze) in hazes.into_iter().enumerate() {
            curvature.haze[first + i * 4..first + i * 4 + 4].copy_from_slice(&haze);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fog_lies_thickest_while_the_sun_is_low_and_mist_burns_off_by_mid_morning() {
        let (dawn, morning, noon, dusk, night) = (fog_by_time(0.26, 0.0), fog_by_time(0.4, 0.6), fog_by_time(0.5, 0.8), fog_by_time(0.74, 0.0), fog_by_time(0.0, -0.8));
        assert!(dawn.0 > morning.0 && noon.0 == 0.7 && dusk.0 == 1.0 && night.0 == 1.0);
        assert!(dawn.1 > night.1 && night.1 > dusk.1 && morning.1 == 0.0 && noon.1 == 0.0);
        // no step where the day wraps
        assert!((fog_by_time(0.9999, -0.8).1 - night.1).abs() < 1e-3);
    }

    #[test]
    fn mist_banks_part_into_bodies_and_burn_off_from_their_edges() {
        let banks = MistBanks { density: 0.03, floor: 40.0, depth: BANK_DEPTH, drift: Vec2::ZERO, burn: BURN_LEAST };
        let lies = |banks: &MistBanks| (0..400).filter(|i| banks.top((i % 20) as f32 * 37.0, (i / 20) as f32 * 37.0) > banks.floor).count();
        // some of the level ground lies in a bank and some is clear
        let dawn = lies(&banks);
        assert!(dawn > 80 && dawn < 400, "{dawn}");
        let later = lies(&MistBanks { burn: BURN_LEAST + 0.3, ..banks });
        assert!(later > 0 && later < dawn, "{later} of {dawn}");
        // the same top drifts along with the banks
        let moved = MistBanks { drift: Vec2::new(50.0, -20.0), ..banks };
        assert!((moved.top(150.0, 80.0) - banks.top(100.0, 100.0)).abs() < 1e-4);
    }

    #[test]
    fn sensing_the_fogs_floor_computes_no_region_on_the_main_thread() {
        let world = World::with_terrain(1, 4, crate::worldmap::test_terrain(1));
        let far = world.spawn().xz() + Vec2::splat(1500.0);
        let floor = store_height(&world, far.x, far.y);
        assert!(floor >= WATER_LEVEL as f32);
        // nor does sensing how near rivers and lakes it is, for the wet mist
        let _ = world.region_store.terrain().water_closeness(far.x as f64, far.y as f64);
        let block = bevy::math::I64Vec2::new(far.x as i64, far.y as i64);
        assert!(world.region_store.loaded_height_range(block, block).is_none(), "a region was computed to sense the fog's floor");
    }
}
