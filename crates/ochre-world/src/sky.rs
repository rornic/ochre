use bevy::{
    app::{App, Plugin, PostUpdate, Startup, Update},
    asset::Assets,
    camera::{Camera3d, Exposure},
    color::Color,
    ecs::{
        bundle::Bundle,
        component::Component,
        entity::Entity,
        query::{With, Without},
        resource::Resource,
        schedule::IntoScheduleConfigs,
        system::{Commands, Local, Query, Res, ResMut},
    },
    input::{keyboard::KeyCode, ButtonInput},
    light::{
        atmosphere::ScatteringMedium, Atmosphere, AtmosphereEnvironmentMapLight,
        CascadeShadowConfig, CascadeShadowConfigBuilder, DirectionalLight, DirectionalLightShadowMap, SimulationLightSystems, SunDisk,
    },
    math::{Quat, UVec2, UVec3, Vec3},
    pbr::{
        generate::{downsampling_system, GeneratorBindGroups},
        AtmosphereSettings, DistanceFog, FogFalloff, GpuAtmosphereSettings,
    },
    render::{Render, RenderApp, RenderSystems},
    time::Time,
    transform::{
        components::{GlobalTransform, Transform},
        TransformSystems,
    },
};

use std::f32::consts::{PI, TAU};

use crate::godrays::shining;
use ochre_terrain::chunk::CHUNK_SIZE;
use ochre_terrain::curvature::WORLD_CURVE;
use ochre_terrain::settings::RendererSettings;
use ochre_terrain::world::World;
use serde::Deserialize;

pub const FOG_MAX_OPACITY: f32 = 0.8;

/// Where the sun is at noon: its path is the great circle through this and the horizon; see `path_basis`.
pub(crate) const SUN_DIRECTION: Vec3 = Vec3::new(-0.45, 0.8, 0.4);
/// Seconds in a full day/night cycle: six hours, giving three hours of daylight.
pub(crate) const DAY_SECONDS: f32 = 21_600.0;
/// The clock counts whole ticks, so it stays exact however long the game runs.
pub const TICKS_PER_SECOND: u64 = 20;
pub const DAY_TICKS: u64 = DAY_SECONDS as u64 * TICKS_PER_SECOND;
/// Days of the clock the world starts at: 0 is midnight, 0.5 is noon.
pub const START_TIME: f32 = 0.4;
// How fast `[` and `]` wind the clock, in days a second.
const SCRUB_SPEED: f32 = 0.1;
const SCRUB_BACK_KEY: KeyCode = KeyCode::BracketLeft;
const SCRUB_FORWARD_KEY: KeyCode = KeyCode::BracketRight;
// How far past opposite the sun the moon rides, in radians, which keeps it nearly full.
const MOON_LAG: f32 = 0.5;
/// Warm, to stand out against the cool light from the sky.
pub(crate) const SUN_COLOR: Color = Color::srgb(1.0, 0.9, 0.75);
/// How bright sunlight is in the world shaders, where the camera's exposure cancels out.
const SUN_BRIGHTNESS: f32 = 1.3;
/// How many times brighter the sun is made than shading needs, to lift the sky; `lighting.wesl` divides it back out.
const SKY_GAIN: f32 = 4.0;
const CAMERA_EV100: f32 = Exposure::EV100_SUNLIGHT;
const FIRST_CASCADE_DISTANCE: f32 = 20.0;
// Bevy's defaults, which clear the self-shadow stripes on gentle slopes that lower normal biases leave.
const SHADOW_DEPTH_BIAS: f32 = 0.02;
const SHADOW_NORMAL_BIAS: f32 = 1.8;
// How much of the camera's height over ground the first cascade starts at, and the start under which they stay put.
const CASCADE_START_SHARE: f32 = 0.5;
const CASCADE_START_FROM: f32 = 16.0;
const CASCADE_OVERLAP: f32 = 0.4;
const ENVIRONMENT_MAP_SIZE: u32 = 64;
// About twice the real sun's size; matches `DISC_SIZE` in `sun_glare.wesl`, which draws it so clouds can hide it.
const SUN_DISC_SIZE: f32 = 0.02;
/// Colour of moonlight, cool against the sun's.
const MOON_COLOR: Color = Color::srgb(0.65, 0.78, 1.0);
/// How many times more light the shaders make of the moon's, so its scattering can't light the sky; see `MOON_BOOST`.
const MOON_BOOST: f32 = 400.0;
/// How bright moonlight is in the world shaders at full moon, as `SUN_BRIGHTNESS` is for sunlight.
const MOON_BRIGHTNESS: f32 = 0.1;

/// The sun's illuminance in clear air, which a storm dims, see `weather.rs`.
pub(crate) fn sun_illuminance() -> f32 {
    SUN_BRIGHTNESS * SKY_GAIN / camera_exposure().exposure()
}

pub(crate) fn moon_illuminance() -> f32 {
    MOON_BRIGHTNESS * SKY_GAIN / MOON_BOOST / camera_exposure().exposure()
}

/// How much it's day, 0 at night to 1 once the sun's well up, for what's about by day.
pub fn daylight(clock: &TimeOfDay, share: &DaylightShare) -> f32 {
    ((sun_direction(share.sun_days(clock.days())).y + 0.05) / 0.25).clamp(0.0, 1.0)
}

/// The sun, with shadows out to `shadow_distance` blocks in `cascades` slices.
pub fn sun(shadow_distance: f32, cascades: usize) -> impl Bundle {
    (
        DirectionalLight {
            color: SUN_COLOR,
            illuminance: sun_illuminance(),
            shadow_maps_enabled: true,
            shadow_depth_bias: SHADOW_DEPTH_BIAS,
            shadow_normal_bias: SHADOW_NORMAL_BIAS,
            ..Default::default()
        },
        Sun,
        SunShadows(shining_from(sun_direction(START_TIME)).rotation),
        // its size still dims the light as it sets; the disc itself is drawn by `sun_glare.wesl`
        SunDisk {
            angular_size: SUN_DISC_SIZE,
            intensity: 0.0,
        },
        shining_from(sun_direction(START_TIME)),
        CascadeShadowConfigBuilder {
            num_cascades: cascades.max(1),
            first_cascade_far_bound: FIRST_CASCADE_DISTANCE,
            maximum_distance: shadow_distance,
            overlap_proportion: CASCADE_OVERLAP,
            ..Default::default()
        }
        .build(),
    )
}

/// On the sun, see `move_sky`.
#[derive(Component)]
pub(crate) struct Sun;

/// Which way the sun casts its shadows: turned in steps, see `aim_sun_shadows`.
#[derive(Component)]
struct SunShadows(Quat);

// The shadow map turns in steps so texels stay put and edges don't crawl; the sun moves under 0.02 degrees a second.
const SHADOW_STEP_TICKS: u64 = 3 * TICKS_PER_SECOND;

/// On the moon, see `move_sky`. Not volumetric, so the patched `bevy_pbr` sorts it after the sun (`sky.wesl`).
#[derive(Component)]
pub(crate) struct Moon;

/// The moon, too faint to light the sky with the atmosphere but not the land, see `MOON_BOOST`.
pub(crate) fn moon() -> impl Bundle {
    (
        DirectionalLight {
            color: MOON_COLOR,
            illuminance: moon_illuminance(),
            shadow_maps_enabled: false,
            ..Default::default()
        },
        Moon,
        shining_from(moon_direction(START_TIME)),
    )
}

/// The time in ticks since midnight of day 0, see `DAY_TICKS` and `START_TIME`.
#[derive(Resource)]
pub struct TimeOfDay(pub u64);

impl Default for TimeOfDay {
    fn default() -> Self {
        Self::from_days(START_TIME)
    }
}

impl TimeOfDay {
    pub fn from_days(days: f32) -> Self {
        Self((days.max(0.0) * DAY_TICKS as f32).round() as u64)
    }

    /// How far through the day it is, 0..1: 0 is midnight, 0.5 is noon.
    pub fn days(&self) -> f32 {
        (self.0 % DAY_TICKS) as f32 / DAY_TICKS as f32
    }
}

/// The share of each day the sun is up: 0.5 by default, more for long days and short nights.
#[derive(Resource, Clone, Copy, Debug, PartialEq)]
pub struct DaylightShare(pub f32);

impl Default for DaylightShare {
    fn default() -> Self {
        Self(0.5)
    }
}

impl DaylightShare {
    /// Where the sun stands on its turn `days` through the clock's day, rising at a quarter and setting at three quarters as at 0.5.
    pub fn sun_days(&self, days: f32) -> f32 {
        if self.0 == 0.5 {
            return days;
        }
        let share = self.0.clamp(0.05, 0.95);
        let rise = 0.5 - share / 2.0;
        let day = days.fract();
        if (rise..=1.0 - rise).contains(&day) {
            0.25 + (day - rise) / share * 0.5
        } else {
            0.75 + (day - (1.0 - rise)).rem_euclid(1.0) / (1.0 - share) * 0.5
        }
    }
}

/// Where the sun is on its path at `days` through the day, in radians: 0 as it rises, a quarter turn at noon.
fn sun_angle(days: f32) -> f32 {
    TAU * (days.fract() - 0.25)
}

// The sun's path as a circle through `east` and `peak`, square to each other; matches `stars.wesl`.
fn path_basis() -> (Vec3, Vec3) {
    let peak = SUN_DIRECTION.normalize();
    (Vec3::new(peak.z, 0.0, -peak.x).normalize(), peak)
}

fn on_path(angle: f32) -> Vec3 {
    let (east, peak) = path_basis();
    east * angle.cos() + peak * angle.sin()
}

/// Toward the sun `time` of the way through the day.
pub(crate) fn sun_direction(time: f32) -> Vec3 {
    on_path(sun_angle(time))
}

/// Toward the moon `time` of the way through the day: opposite the sun, so it rises as the sun sets.
pub(crate) fn moon_direction(time: f32) -> Vec3 {
    on_path(sun_angle(time) + PI + MOON_LAG)
}

/// Game seconds per real second, 1 normally; bigger speeds the day up to watch weather as a timelapse.
#[derive(Resource, Clone, Copy, Debug, PartialEq)]
pub(crate) struct TimeScale(pub f32);

/// Stops `[` and `]` winding the clock, for a game that sets it from somewhere else.
#[derive(Resource)]
pub struct ClockLocked;

/// Runs the clock, at `TimeScale` and wound with `[` and `]`, and moves the sun and moon to it.
#[allow(clippy::too_many_arguments)]
fn move_sky(
    keys: Res<ButtonInput<KeyCode>>,
    time: Res<Time>,
    scale: Res<TimeScale>,
    locked: Option<Res<ClockLocked>>,
    share: Res<DaylightShare>,
    mut clock: ResMut<TimeOfDay>,
    mut sun: Query<(&mut Transform, &mut SunShadows), Without<Moon>>,
    mut moon: Query<&mut Transform, (With<Moon>, Without<Sun>)>,
    // the part of a tick not yet counted
    mut carry: Local<f32>,
) {
    let wound = if locked.is_some() { 0 } else { keys.pressed(SCRUB_FORWARD_KEY) as i32 - keys.pressed(SCRUB_BACK_KEY) as i32 };
    *carry += time.delta_secs()
        * (scale.0 * TICKS_PER_SECOND as f32 + wound as f32 * SCRUB_SPEED * DAY_TICKS as f32);
    let whole = carry.floor();
    *carry -= whole;
    clock.0 = clock.0.saturating_add_signed(whole as i64);
    // on between ticks too: stepped 20 times a second, the sun's shadow-map texels jump and shadows crawl
    let days = share.sun_days(clock.days() + *carry / DAY_TICKS as f32);
    if let Ok((mut transform, mut shadows)) = sun.single_mut() {
        *transform = shining_from(sun_direction(days));
        shadows.0 = shining_from(sun_direction(share.sun_days(shadow_days(clock.0)))).rotation;
    }
    if let Ok(mut transform) = moon.single_mut() {
        *transform = shining_from(moon_direction(days));
    }
}

// Cascade bounds are distances from the camera, so high over land fine ones cover empty air: start half as far.
fn fit_cascades_to_ground(
    world: Option<Res<World>>,
    camera: Query<&GlobalTransform, With<Camera3d>>,
    mut sun: Query<&mut CascadeShadowConfig, With<Sun>>,
    // the start distance now fitted to, in steps of root two so texels change size only a few times in a climb
    mut fitted: Local<f32>,
) {
    let (Some(world), Ok(camera), Ok(mut config)) = (world, camera.single(), sun.single_mut()) else {
        return;
    };
    let eye = camera.translation();
    let ground = world.region_store.terrain().sample(eye.x as f64, eye.z as f64).height as f32;
    let wanted = ((eye.y - ground) * CASCADE_START_SHARE).max(0.0);
    let start = fitted_start(wanted, *fitted);
    if start == *fitted {
        return;
    }
    *fitted = start;
    let Some(&reach) = config.bounds.last() else {
        return;
    };
    let min = start.min(reach * 0.4);
    *config = CascadeShadowConfigBuilder {
        num_cascades: config.bounds.len(),
        minimum_distance: min.max(0.1),
        first_cascade_far_bound: (min * 3.0).max(FIRST_CASCADE_DISTANCE).min(reach * 0.6),
        maximum_distance: reach,
        overlap_proportion: CASCADE_OVERLAP,
    }
    .build();
}

// Cascade start for a `wanted` one, held at `fitted` within 20% so hovering on a step's edge doesn't flip.
fn fitted_start(wanted: f32, fitted: f32) -> f32 {
    if wanted < CASCADE_START_FROM {
        0.0
    } else if fitted > 0.0 && (wanted / fitted - 1.0).abs() < 0.2 {
        fitted
    } else {
        2.0_f32.powf((wanted.log2() * 2.0).round() / 2.0)
    }
}

/// The day fraction the sun's shadows follow: held at the last step until the next.
fn shadow_days(ticks: u64) -> f32 {
    let step = ticks.div_euclid(SHADOW_STEP_TICKS) * SHADOW_STEP_TICKS;
    (step % DAY_TICKS) as f32 / DAY_TICKS as f32
}

/// Turns the sun to `SunShadows` while its shadow maps fit, as turning them every frame makes the texels crawl.
fn aim_sun_shadows(mut sun: Query<(&mut GlobalTransform, &SunShadows)>) {
    for (mut transform, shadows) in &mut sun {
        *transform = GlobalTransform::from_rotation(shadows.0);
    }
}

/// Turns the sun back once its shadow maps are fitted, so its light and disc still move smoothly.
fn aim_sun_light(mut sun: Query<(&mut GlobalTransform, &Transform), With<SunShadows>>) {
    for (mut global, transform) in &mut sun {
        *global = GlobalTransform::from(*transform);
    }
}

// A light shines along its forward, away from where it is in the sky.
fn shining_from(direction: Vec3) -> Transform {
    Transform::default().looking_to(-direction, Vec3::Y)
}

pub(crate) fn camera_exposure() -> Exposure {
    Exposure {
        ev100: CAMERA_EV100,
    }
}

/// What a camera needs to see the atmosphere, and to light with it.
pub fn atmosphere_camera() -> impl Bundle {
    (
        camera_exposure(),
        atmosphere_settings(),
        AtmosphereEnvironmentMapLight {
            size: UVec2::splat(ENVIRONMENT_MAP_SIZE),
            ..Default::default()
        },
    )
}

// Smaller than Bevy's defaults: the sky is smooth, and only its colour is read for fog and ambient light.
fn atmosphere_settings() -> AtmosphereSettings {
    AtmosphereSettings {
        sky_view_lut_size: UVec2::new(192, 96),
        aerial_view_lut_size: UVec3::new(16, 16, 32),
        ..Default::default()
    }
}

// The sky's slow work is redone one frame in this many: its light on the land, and the tables that only change with the air.
const SLOW_SKY_FRAMES: u32 = 8;

// Whether this is the frame for the sky's light, and whether it's the one for its tables, half a turn apart so no frame does both.
fn slow_sky_turn(frame: u32) -> (bool, bool) {
    let turn = frame % SLOW_SKY_FRAMES;
    (turn == 0, turn == SLOW_SKY_FRAMES / 2)
}

// Bevy redoes all of it every frame, with no setting to rest it, so this takes away what its passes read. Their textures keep the last turn's result.
fn rest_slow_sky(
    mut frame: Local<u32>,
    mut commands: Commands,
    probes: Query<Entity, With<GeneratorBindGroups>>,
    mut skies: Query<&mut GpuAtmosphereSettings>,
) {
    let (light, tables) = slow_sky_turn(*frame);
    *frame = frame.wrapping_add(1);
    if !light {
        for probe in &probes {
            commands.entity(probe).remove::<GeneratorBindGroups>();
        }
    }
    if !tables {
        // read only for how many workgroups to run by now: the textures and the shaders' copy are already made
        for mut sky in &mut skies {
            sky.transmittance_lut_size = UVec2::ZERO;
            sky.multiscattering_lut_size = UVec2::ZERO;
        }
    }
}

/// The planet, with its ground at y = 0.
fn spawn_atmosphere(mut commands: Commands, mut media: ResMut<Assets<ScatteringMedium>>) {
    let medium = media.add(ScatteringMedium::earth(256, 256));
    commands.spawn(Atmosphere::earth(medium));
}

/// Sinks the atmosphere's planet so the horizon dips as far as the land's edge (`WORLD_CURVE`).
fn match_sky_horizon(
    camera: Query<(&GlobalTransform, &DistanceFog), With<Camera3d>>,
    mut planets: Query<(&Atmosphere, &mut GlobalTransform), Without<Camera3d>>,
) {
    let Ok((camera, fog)) = camera.single() else {
        return;
    };
    let Ok((atmosphere, mut planet)) = planets.single_mut() else {
        return;
    };
    let eye = camera.translation();
    // the land's edge is where the fog ends, as in `horizon.wesl`; underwater it's all murk
    let FogFalloff::Linear { end, .. } = fog.falloff else {
        return;
    };
    let dip = WORLD_CURVE.edge_dip(eye.y, end);
    // a sphere's horizon dips by the slope s from (R + h) / R = sqrt(1 + s²)
    let matched = atmosphere.inner_radius * ((1.0 + dip * dip).sqrt() - 1.0);
    // the planet's ground is at y = 0, as Bevy puts it, until the land's edge dips further
    let altitude = eye.y.max(matched);
    *planet = GlobalTransform::from_translation(Vec3::new(
        eye.x,
        eye.y - altitude - atmosphere.inner_radius,
        eye.z,
    ));
}

/// What `[sky]` in `settings.toml` sets.
#[derive(Resource, Deserialize, Clone, Copy)]
#[serde(default)]
pub struct SkySettings {
    /// How far the sun casts shadows, in chunks, or as far as the land is drawn if that's nearer.
    pub shadow_distance: u32,
    /// Shadow map cascades, each drawing the terrain in its slice again.
    pub shadow_cascades: usize,
    /// Width of each cascade's shadow map in texels, a power of two: 4096 halves texel size for ~4 ms on an RTX 2060.
    pub shadow_resolution: usize,
}

impl Default for SkySettings {
    fn default() -> Self {
        Self {
            shadow_distance: 64,
            shadow_cascades: 4,
            shadow_resolution: 2048,
        }
    }
}

/// The clock, sun, moon and atmosphere. The night sky, clouds, weather and light shafts are plugins of their own.
pub struct SkyPlugin {
    pub settings: SkySettings,
    /// What time of day the clock starts at, in days, see `TimeOfDay`.
    pub start: f32,
    /// How many game seconds pass each real second, see `TimeScale`.
    pub time_scale: f32,
    /// The share of each day the sun is up, see `DaylightShare`.
    pub daylight_share: f32,
}

impl SkyPlugin {
    pub fn new(settings: SkySettings) -> Self {
        Self {
            settings,
            start: START_TIME,
            time_scale: 1.0,
            daylight_share: DaylightShare::default().0,
        }
    }
}

// The sun and moon, the sun's shadows reaching as far as the land is drawn at most.
fn spawn_sun_and_moon(
    mut commands: Commands,
    sky: Res<SkySettings>,
    renderer: Option<Res<RendererSettings>>,
) {
    let fog = renderer.map_or(f32::MAX, |renderer| renderer.fog_distance());
    let distance = (sky.shadow_distance as f32 * CHUNK_SIZE as f32).min(fog);
    // always volumetric, godrays or not: the patched `bevy_pbr` sorts the volumetric sun first, which `SUN_LIGHT` needs
    commands.spawn((sun(distance, sky.shadow_cascades), shining()));
    commands.spawn(moon());
}

impl Plugin for SkyPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(self.settings)
            .insert_resource(DirectionalLightShadowMap { size: self.settings.shadow_resolution })
            .insert_resource(TimeOfDay::from_days(self.start))
            .insert_resource(TimeScale(self.time_scale))
            .insert_resource(DaylightShare(self.daylight_share))
            .add_systems(Startup, (spawn_atmosphere, spawn_sun_and_moon))
            .add_systems(Update, (move_sky, fit_cascades_to_ground))
        // once the camera's moved, see `TransformSystems::Propagate`
        .add_systems(
            PostUpdate,
            (
                match_sky_horizon.after(TransformSystems::Propagate),
                aim_sun_shadows
                    .after(TransformSystems::Propagate)
                    .before(SimulationLightSystems::UpdateDirectionalLightCascades),
                aim_sun_light.after(SimulationLightSystems::UpdateDirectionalLightCascades),
            ),
        );
        if let Some(render) = app.get_sub_app_mut(RenderApp) {
            render.add_systems(
                Render,
                rest_slow_sky
                    .after(RenderSystems::PrepareBindGroups)
                    .before(downsampling_system)
                    .before(RenderSystems::Render),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn test_shadows_hold_for_a_step_then_jump_to_the_next() {
        let step = super::SHADOW_STEP_TICKS;
        let day = super::DAY_TICKS as f32;
        assert_eq!(step, 3 * super::TICKS_PER_SECOND);
        let held = super::shadow_days(3 * step);
        assert_eq!(held, super::shadow_days(4 * step - 1));
        let next = super::shadow_days(4 * step);
        assert!(next > held);
        assert!((next - 4.0 * step as f32 / day).abs() < 1e-8, "{next}");
    }

    use super::*;

    #[test]
    fn test_the_slow_sky_rests_most_frames_and_never_does_both_halves_in_one() {
        let turns: Vec<_> = (0..SLOW_SKY_FRAMES * 3).map(slow_sky_turn).collect();
        assert_eq!(turns.iter().filter(|(light, _)| *light).count(), 3);
        assert_eq!(turns.iter().filter(|(_, tables)| *tables).count(), 3);
        assert!(!turns.contains(&(true, true)));
    }

    #[test]
    fn test_a_locked_clock_ignores_the_winding_keys() {
        use bevy::ecs::system::RunSystemOnce;
        let clock_after = |locked: bool| {
            let mut world = bevy::ecs::world::World::new();
            let mut keys = ButtonInput::<KeyCode>::default();
            keys.press(SCRUB_FORWARD_KEY);
            world.insert_resource(keys);
            let mut time = Time::<()>::default();
            time.advance_by(std::time::Duration::from_secs(1));
            world.insert_resource(time);
            world.insert_resource(TimeScale(0.0));
            world.insert_resource(TimeOfDay(1000));
            world.insert_resource(DaylightShare::default());
            if locked {
                world.insert_resource(ClockLocked);
            }
            world.run_system_once(move_sky).unwrap();
            world.resource::<TimeOfDay>().0
        };
        // a second of `]` winds a tenth of a day, and a locked clock stays where it was
        assert!(clock_after(false) > 1000 + DAY_TICKS / 20);
        assert_eq!(clock_after(true), 1000);
    }

    #[test]
    fn test_cascades_start_at_the_ground_in_steps_that_hold() {
        assert_eq!(fitted_start(5.0, 0.0), 0.0);
        let high = fitted_start(100.0, 0.0);
        assert!(high > 80.0 && high < 120.0, "{high}");
        assert_eq!(fitted_start(105.0, high), high);
        assert_eq!(fitted_start(95.0, high), high);
        assert!(fitted_start(200.0, high) > 1.3 * high);
        assert_eq!(fitted_start(3.0, high), 0.0);
    }

    #[test]
    fn test_sun_rises_peaks_and_sets_on_its_path() {
        assert!(sun_direction(0.25).y.abs() < 1e-5);
        assert!((sun_direction(0.5) - SUN_DIRECTION.normalize()).length() < 1e-5);
        assert!(sun_direction(0.75).y.abs() < 1e-5);
        assert!(sun_direction(0.0).y < -0.7);
        for time in [0.0, 0.1, 0.3, 0.6, 0.9] {
            assert!((sun_direction(time).length() - 1.0).abs() < 1e-5);
            assert!((moon_direction(time).length() - 1.0).abs() < 1e-5);
        }
    }

    #[test]
    fn test_daylight_share_sets_how_long_the_sun_is_up() {
        let up = |share: f32| (0..1000).filter(|i| sun_direction(DaylightShare(share).sun_days(*i as f32 / 1000.0)).y > 0.0).count();
        assert_eq!(up(0.5), 499);
        assert!((up(2.0 / 3.0) as i32 - 667).abs() <= 2);
        let long = DaylightShare(2.0 / 3.0);
        assert!((long.sun_days(0.5) - 0.5).abs() < 1e-6);
        for days in [0.0, 0.1, 0.3, 0.6, 0.9, 0.999] {
            assert_eq!(DaylightShare::default().sun_days(days), days);
            assert!((0.0..1.25).contains(&long.sun_days(days)));
        }
    }

    #[test]
    fn test_path_basis_matches_the_shaders() {
        let (east, peak) = path_basis();
        assert!((east - Vec3::new(0.66436, 0.0, 0.74738)).length() < 1e-4);
        assert!((peak - Vec3::new(-0.44944, 0.79900, 0.39950)).length() < 1e-4);
        assert!(east.dot(peak).abs() < 1e-5);
    }

    #[test]
    fn test_moon_stays_opposite_the_sun_and_rises_as_it_sets() {
        for time in [0.0, 0.5, 2.3, 4.5] {
            let opposite = -sun_direction(time).dot(moon_direction(time));
            assert!((opposite - MOON_LAG.cos()).abs() < 1e-4);
        }
        // at sunset the moon's already up, and at noon it's well down
        assert!(moon_direction(0.75).y > 0.0);
        assert!(moon_direction(0.5).y < -0.5);
    }
}
