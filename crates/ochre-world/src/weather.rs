//! The weather at the camera, from `storms::Forecast`: darker skies, rain, snow, wind, lightning, thunder, rainbows.
use std::f32::consts::{PI, TAU};

mod thunder;

use thunder::Thunder;

use bevy::{
    asset::RenderAssetUsages,
    audio::{AddAudioSource, Volume},
    camera::{visibility::NoFrustumCulling, Exposure},
    light::{NotShadowCaster, NotShadowReceiver},
    math::ops,
    mesh::{Indices, PrimitiveTopology},
    pbr::{MaterialPipeline, MaterialPipelineKey},
    prelude::*,
    reflect::TypePath,
    render::{
        mesh::MeshVertexBufferLayoutRef,
        render_resource::{AsBindGroup, RenderPipelineDescriptor, SpecializedMeshPipelineError},
        storage::ShaderBuffer,
    },
    shader::ShaderRef,
};

use crate::{
    ambience::AMBIENCE_TRIM,
    atmosphere::{Atmosphere, EasedFeel},
    clouds::CloudMaterial,
    sky::{
        camera_exposure, moon_illuminance, sun_direction, sun_illuminance, DaylightShare, Moon, Sun, TimeOfDay,
        TICKS_PER_SECOND,
    },
    storms::{seconds, Forecast},
};
use bevy::math::DVec2;
use ochre_base::{block::BlockType, math::smoothstep};
use ochre_terrain::{
    curvature::{Curvature, WORLD_CURVE},
    material::{push_shader_defs, water_level},
    world::World,
};

/// Rain, snow, storms and rainbows. `clear_sky` keeps only fair-weather cloud, so a wound-on recording avoids storms.
#[derive(Default)]
pub struct WeatherPlugin {
    pub clear_sky: bool,
}

impl Plugin for WeatherPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins((
            MaterialPlugin::<RainMaterial>::default(),
            MaterialPlugin::<SnowMaterial>::default(),
            MaterialPlugin::<RainbowMaterial>::default(),
            MaterialPlugin::<BoltMaterial>::default(),
        ))
        .add_audio_source::<Thunder>()
        .init_resource::<TimeOfDay>()
        .init_resource::<DaylightShare>()
        .init_resource::<RainCover>()
        .init_resource::<Curvature>()
        .insert_resource(Weather {
            calm: self.clear_sky,
            ..default()
        })
        .add_systems(Startup, spawn_weather)
        .add_systems(
            Update,
            (
                start_forecast,
                run_weather,
                (darken_sky, fall_rain, strike_lightning, veil_bolts, show_rainbow, mix_rain),
            )
                .chain(),
        );
    }
}

/// The time of day and the weather, for systems that act on both. `weather` is none without `WeatherPlugin`.
#[derive(bevy::ecs::system::SystemParam)]
pub struct SkyNow<'w> {
    pub clock: Res<'w, TimeOfDay>,
    pub share: Res<'w, DaylightShare>,
    pub weather: Option<Res<'w, Weather>>,
}

/// How the weather is where the camera is, from the world's `Forecast`.
#[derive(Resource)]
pub struct Weather {
    /// How hard it's raining, 0..1: what falls where it's too warm for snow.
    pub rain: f32,
    /// How hard it's snowing, 0..1: what falls where grass lies under snow.
    pub snow: f32,
    /// The share of the sky clouded over, 0..1.
    pub cloud: f32,
    /// How much of a storm's dark cloud is overhead, 0..1.
    pub storm: f32,
    /// How much of a thunderstorm's core is overhead, 0..1.
    pub thunder: f32,
    /// How strong the rainbow after rain is, 0..1.
    pub rainbow: f32,
    /// The way storms drift, in blocks a game second, x and z.
    pub wind: Vec2,
    // whether the sky's held clear, see `WeatherPlugin`
    calm: bool,
}

impl Default for Weather {
    fn default() -> Self {
        Self {
            rain: 0.0,
            snow: 0.0,
            cloud: 0.0,
            storm: 0.0,
            thunder: 0.0,
            rainbow: 0.0,
            wind: Vec2::X,
            calm: false,
        }
    }
}

impl Weather {
    /// Whether the sky's held clear, see `WeatherPlugin::clear_sky`.
    pub fn calm(&self) -> bool {
        self.calm
    }

    /// How hard rain or snow is falling, 0..1.
    pub fn precipitation(&self) -> f32 {
        self.rain + self.snow
    }

    /// Whether rain or snow falls hard enough that what's out and about takes shelter.
    pub fn sheltering(&self) -> bool {
        self.precipitation() > SHELTER_RAIN || self.gloom() > SHELTER_GLOOM
    }

    /// How much the storm overhead darkens the day, 0..1: its cloud before the rain or snow arrives, then what falls.
    pub fn gloom(&self) -> f32 {
        self.precipitation().max(GLOOM_BEFORE_RAIN * self.storm)
    }
}

fn rain_and_snow(sky: &crate::storms::Sky) -> (f32, f32) {
    (sky.precipitation * (1.0 - sky.snow), sky.precipitation * sky.snow)
}

// How hard rain or snow falls, see `Weather::precipitation`, before birds and insects take shelter.
const SHELTER_RAIN: f32 = 0.2;
// ... or when a storm's dark cloud has come over, before its rain or without any.
const SHELTER_GLOOM: f32 = 0.3;
// How dark a storm's cloud makes the day before its rain arrives, as a share of the rain's gloom.
const GLOOM_BEFORE_RAIN: f32 = 0.8;
// A rainbow shows after rain: how far back to look, in game seconds, for how hard it rained at the most.
const RAINBOW_LOOK_BACK: f32 = 1200.0;
const RAINBOW_LOOKS: u32 = 8;

/// How strong a rainbow is when it rained `was` hard lately and rains `now` hard now, both 0..1.
fn rainbow_after(was: f32, now: f32) -> f32 {
    smoothstep(0.35, 0.6, was) * (1.0 - smoothstep(0.05, 0.2, now))
}

// The world's weather, once its world is loaded.
fn start_forecast(
    mut commands: Commands,
    world: Option<Res<World>>,
    forecast: Option<Res<Forecast>>,
) {
    if let (Some(world), None) = (world, forecast) {
        let forecast = Forecast::from_world(&world);
        info!(
            "weather: storms drift at {:.1} blocks a second toward ({:.2}, {:.2})",
            forecast.wind().length(),
            forecast.wind().normalize_or_zero().x,
            forecast.wind().normalize_or_zero().y
        );
        commands.insert_resource(forecast);
    }
}

// The weather at the camera, on game time so winding the clock winds it; lightning keeps real time, or it'd strobe.
fn run_weather(
    clock: Res<TimeOfDay>,
    forecast: Option<Res<Forecast>>,
    camera: Query<&GlobalTransform, With<Camera3d>>,
    mut weather: ResMut<Weather>,
    // when the rain lately was last looked back at, and the most there was
    mut last_look: Local<Option<(u64, f32)>>,
) {
    // a sky held clear keeps the weather at nothing
    let (Some(forecast), Ok(camera), false) = (forecast, camera.single(), weather.calm) else {
        return;
    };
    let eye = camera.translation();
    let (x, z) = (eye.x as f64, eye.z as f64);
    let sky = forecast.sky(x, z, clock.0);
    // the rain lately changes slowly, so it's looked back at once a game second
    if last_look.is_none_or(|(tick, _)| clock.0.abs_diff(tick) >= TICKS_PER_SECOND) {
        let step = (RAINBOW_LOOK_BACK / RAINBOW_LOOKS as f32 * TICKS_PER_SECOND as f32) as u64;
        let was = (1..=RAINBOW_LOOKS)
            .map(|k| {
                rain_and_snow(&forecast.sky(x, z, clock.0.saturating_sub(k as u64 * step))).0
            })
            .fold(0.0f32, f32::max);
        *last_look = Some((clock.0, was));
    }
    let was = last_look.map_or(0.0, |(_, was)| was);
    (weather.rain, weather.snow) = rain_and_snow(&sky);
    weather.cloud = sky.cloud;
    weather.storm = sky.storm;
    weather.thunder = sky.thunder;
    weather.rainbow = rainbow_after(was, weather.rain);
    weather.wind = forecast.wind().as_vec2();
}

// How much of the sun's and moon's light gets through the storm's clouds at the heaviest rain.
const STORM_LIGHT: f32 = 0.3;
// How dark the clouds themselves get at the heaviest rain.
const STORM_CLOUD: f32 = 0.42;
// Lightning's flash, in stops brighter, held then dying away over seconds, with a fainter flicker after.
const FLASH_STOPS: f32 = 3.2;
const FLASH_HOLD_SECONDS: f32 = 0.08;
const FLASH_SECONDS: f32 = 0.5;
const FLICKER_STOPS: f32 = 2.2;

#[derive(Component)]
struct Flash {
    // seconds since the strike, and when the second, fainter flicker comes
    age: f32,
    flicker: f32,
    // how much of a full flash it is, 0..1, less the farther off the bolt
    strength: f32,
}

impl Flash {
    // How many stops brighter it lights everything now.
    fn stops(&self) -> f32 {
        let dying = |since: f32| {
            let t = ((since - FLASH_HOLD_SECONDS) / FLASH_SECONDS).clamp(0.0, 1.0);
            if since < 0.0 {
                0.0
            } else {
                (1.0 - t).powf(2.5)
            }
        };
        self.strength * (FLASH_STOPS * dying(self.age)).max(FLICKER_STOPS * dying(self.age - self.flicker))
    }
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn darken_sky(
    weather: Res<Weather>,
    time: Res<Time>,
    mut lights: Query<(&mut DirectionalLight, Has<Sun>), Or<(With<Sun>, With<Moon>)>>,
    clouds: Option<ResMut<Assets<CloudMaterial>>>,
    mut cameras: Query<&mut Exposure, With<Camera3d>>,
    mut flashes: Query<(Entity, &mut Flash)>,
    mut commands: Commands,
    mut last_shade: Local<f32>,
    feel: Option<Res<EasedFeel>>,
) {
    let atmosphere = Atmosphere::of(&feel.map_or_else(Default::default, |feel| feel.0));
    // a storm dims the light deeper in the country that is exposed to it
    let gloom = (weather.gloom() * atmosphere.storm).min(1.0);
    let shade = 1.0 - (1.0 - STORM_LIGHT) * gloom;
    for (mut light, is_sun) in &mut lights {
        light.illuminance = shade
            * if is_sun {
                sun_illuminance() * atmosphere.sun
            } else {
                moon_illuminance()
            };
        if is_sun {
            light.color = atmosphere.sun_color();
        }
    }
    let cloud_shade = 1.0 - (1.0 - STORM_CLOUD) * gloom;
    if (cloud_shade - *last_shade).abs() > 0.002 {
        *last_shade = cloud_shade;
        if let Some(mut clouds) = clouds {
            for (_, cloud) in clouds.iter_mut() {
                cloud.set_shade(cloud_shade);
            }
        }
    }

    // lightning lights everything the moment it strikes, holds, dies away and flickers once
    let mut stops = 0.0f32;
    for (entity, mut flash) in &mut flashes {
        flash.age += time.delta_secs();
        stops = stops.max(flash.stops());
        if flash.age > flash.flicker + FLASH_HOLD_SECONDS + FLASH_SECONDS {
            commands.entity(entity).despawn();
        }
    }
    for mut exposure in &mut cameras {
        exposure.ev100 = camera_exposure().ev100 - stops;
    }
}

// What every effect's material shares: the one uniform it takes.
trait Effect: Asset {
    fn params(&self) -> Vec4;
    fn set_params(&mut self, params: Vec4);
}

// Sets an effect's uniform, only when it changes, as writing marks it for the GPU again.
fn set_params<M: Effect>(materials: &mut Assets<M>, handle: &Handle<M>, params: Vec4) {
    if materials
        .get(handle)
        .is_some_and(|material| material.params() != params)
    {
        if let Some(mut material) = materials.get_mut(handle) {
            material.set_params(params);
        }
    }
}

// A see-through effect drawn from both sides by its own shaders, casting nothing, taking one uniform of what it needs
macro_rules! effect_material {
    ($(#[$doc:meta])* $material:ident, vertex: $vertex:expr, fragment: $fragment:literal) => {
        $(#[$doc])*
        #[derive(Asset, TypePath, AsBindGroup, Debug, Clone)]
        pub struct $material {
            #[uniform(0)]
            params: Vec4,
        }

        impl Effect for $material {
            fn params(&self) -> Vec4 {
                self.params
            }

            fn set_params(&mut self, params: Vec4) {
                self.params = params;
            }
        }

        impl Material for $material {
            fn vertex_shader() -> ShaderRef {
                $vertex
            }

            fn fragment_shader() -> ShaderRef {
                $fragment.into()
            }

            fn alpha_mode(&self) -> AlphaMode {
                AlphaMode::Premultiplied
            }

            fn enable_prepass() -> bool {
                false
            }

            fn enable_shadows() -> bool {
                false
            }

            fn specialize(
                _pipeline: &MaterialPipeline,
                descriptor: &mut RenderPipelineDescriptor,
                _layout: &MeshVertexBufferLayoutRef,
                _key: MaterialPipelineKey<Self>,
            ) -> Result<(), SpecializedMeshPipelineError> {
                descriptor.primitive.cull_mode = None;
                Ok(())
            }
        }
    };
}

effect_material!(
    /// The streaks of rain, falling in `rain.wesl`.
    RainMaterial,
    vertex: "shaders/rain.wesl".into(),
    fragment: "shaders/rain.wesl"
);
effect_material!(
    /// The flakes of snow, falling in `snow.wesl`.
    SnowMaterial,
    vertex: "shaders/snow.wesl".into(),
    fragment: "shaders/snow.wesl"
);
effect_material!(
    /// The rainbow's band, coloured in `rainbow.wesl`.
    RainbowMaterial,
    vertex: ShaderRef::Default,
    fragment: "shaders/rainbow.wesl"
);

/// A bolt of lightning, light added through the haze and rain between it and the camera, see `bolt.wesl`.
#[derive(Asset, TypePath, AsBindGroup, Debug, Clone)]
pub struct BoltMaterial {
    #[uniform(0)]
    params: Vec4,
    // what the land bends around, see `curvature::Curvature`
    #[storage(8, read_only)]
    curvature: Handle<ShaderBuffer>,
}

impl Effect for BoltMaterial {
    fn params(&self) -> Vec4 {
        self.params
    }

    fn set_params(&mut self, params: Vec4) {
        self.params = params;
    }
}

impl Material for BoltMaterial {
    fn fragment_shader() -> ShaderRef {
        "shaders/bolt.wesl".into()
    }

    fn alpha_mode(&self) -> AlphaMode {
        AlphaMode::Premultiplied
    }

    fn enable_prepass() -> bool {
        false
    }

    fn enable_shadows() -> bool {
        false
    }

    fn specialize(
        _pipeline: &MaterialPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _layout: &MeshVertexBufferLayoutRef,
        _key: MaterialPipelineKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        descriptor.primitive.cull_mode = None;
        push_shader_defs(descriptor, &[water_level()]);
        Ok(())
    }
}

// The box of rain round the camera, in blocks; matches `BOX` in `rain.wesl`.
const RAIN_BOX: Vec3 = Vec3::new(48.0, 32.0, 48.0);
// Streaks filling it in the heaviest rain.
const STREAKS: usize = 14_000;
// How hard the rain slants with the storm's wind, in blocks a second, in light rain and in the heaviest.
const RAIN_SLANT: (f32, f32) = (2.0, 4.5);
// The box of snow round the camera, in blocks, smaller than the rain's as far flakes are lost; matches `snow.wesl`.
const SNOW_BOX: Vec3 = Vec3::new(40.0, 24.0, 40.0);
// Flakes filling it in the heaviest snow.
const FLAKES: usize = 18_000;
// How fast snow drifts with the storm's wind, in blocks a second, light to heaviest: about its fall speed (`FALL`).
const SNOW_DRIFT: (f32, f32) = (0.8, 2.4);
// How much of the daylight the flakes lose in the heaviest snow, and the drops in the heaviest rain.
const SNOW_GLOOM: f32 = 0.35;
const RAIN_GLOOM: f32 = 0.5;

#[derive(Resource)]
struct WeatherHandles {
    rain: Handle<RainMaterial>,
    snow: Handle<SnowMaterial>,
    rainbow: Handle<RainbowMaterial>,
    bolt: Handle<BoltMaterial>,
}

#[derive(Component)]
struct Rainbow;

/// The streaks of rain round the camera, hidden while it's dry.
#[derive(Component)]
struct RainCurtain;

/// The flakes of snow round the camera, hidden while none falls.
#[derive(Component)]
struct SnowCurtain;

// Shows or hides an effect only when it differs, or change detection re-extracts it every frame.
fn show_if(visibility: &mut Mut<Visibility>, shown: bool) {
    visibility.set_if_neq(if shown {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    });
}

#[allow(clippy::too_many_arguments)]
fn spawn_weather(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut rains: ResMut<Assets<RainMaterial>>,
    mut snows: ResMut<Assets<SnowMaterial>>,
    mut rainbows: ResMut<Assets<RainbowMaterial>>,
    mut bolts: ResMut<Assets<BoltMaterial>>,
    curvature: Res<Curvature>,
    assets: Res<AssetServer>,
) {
    let rain = rains.add(RainMaterial { params: Vec4::ZERO });
    let snow = snows.add(SnowMaterial { params: Vec4::ZERO });
    let rainbow = rainbows.add(RainbowMaterial { params: Vec4::ZERO });
    commands.spawn((
        RainCurtain,
        Mesh3d(meshes.add(scatter_mesh(STREAKS, RAIN_BOX))),
        MeshMaterial3d(rain.clone()),
        Transform::default(),
        NoFrustumCulling,
        NotShadowCaster,
        NotShadowReceiver,
    ));
    commands.spawn((
        SnowCurtain,
        Mesh3d(meshes.add(scatter_mesh(FLAKES, SNOW_BOX))),
        MeshMaterial3d(snow.clone()),
        Transform::default(),
        NoFrustumCulling,
        NotShadowCaster,
        NotShadowReceiver,
    ));
    commands.spawn((
        Rainbow,
        Mesh3d(meshes.add(rainbow_mesh())),
        MeshMaterial3d(rainbow.clone()),
        Transform::default(),
        NoFrustumCulling,
        NotShadowCaster,
        NotShadowReceiver,
    ));
    let bolt = bolts.add(BoltMaterial {
        params: Vec4::ZERO,
        curvature: curvature.buffer.clone(),
    });
    commands.insert_resource(WeatherHandles {
        rain,
        snow,
        rainbow,
        bolt,
    });
    commands.spawn((
        RainLoop { muffled: false },
        AudioPlayer::<AudioSource>(assets.load("sounds/rain.ogg")),
        PlaybackSettings::LOOP.with_volume(Volume::SILENT),
    ));
    commands.spawn((
        RainLoop { muffled: true },
        AudioPlayer::<AudioSource>(assets.load("sounds/rain_muffled.ogg")),
        PlaybackSettings::LOOP.with_volume(Volume::SILENT),
    ));
}

/// How far the listener is under cover from the rain, 0 in the open to 1 under a roof: the rain's sound crossfades to `sounds/rain_muffled.ogg`. A game sets it; the engine never does.
#[derive(Resource, Default, Clone, Copy, Debug)]
pub struct RainCover(pub f32);

/// The loop of rain on the garden, `sounds/rain.ogg`, as loud as the rain is heavy, or its muffled take heard from under cover.
#[derive(Component)]
struct RainLoop {
    muffled: bool,
}

// Rain loop loudness as recorded and wanted at full rain, in LUFS: its drips stand 25 dB over its bed.
const RAIN_LOUDNESS: (f32, f32) = (-31.3, -31.5);
// The muffled take's loudness as recorded and wanted under cover at full rain: quieter than in the open, but not as much quieter as the low pass alone left it.
const MUFFLED_LOUDNESS: (f32, f32) = (-49.3, -40.0);
// How long the rain's sound takes to follow the rain, in seconds, and the volume below which a loop is paused.
const RAIN_FOLLOW_SECONDS: f32 = 1.5;
const RAIN_SILENT: f32 = 1e-3;

/// The volume of the open or `muffled` rain loop when it rains `rain` hard with the listener `cover` under cover, crossfaded by power.
fn rain_loop_volume(rain: f32, cover: f32, muffled: bool) -> f32 {
    match muffled {
        false => rain_volume(rain) * (1.0 - cover).sqrt(),
        true => rain_volume(rain) * cover.sqrt() * 10f32.powf((MUFFLED_LOUDNESS.1 - MUFFLED_LOUDNESS.0 - (RAIN_LOUDNESS.1 - RAIN_LOUDNESS.0)) / 20.0),
    }
}

/// The volume the rain loop plays at when it rains `rain` hard, 0..1.
fn rain_volume(rain: f32) -> f32 {
    let gain = 10f32.powf((RAIN_LOUDNESS.1 - RAIN_LOUDNESS.0) / 20.0);
    // square-rooted, as loudness goes by power
    rain.clamp(0.0, 1.0).sqrt() * gain
}

fn mix_rain(time: Res<Time>, weather: Res<Weather>, cover: Res<RainCover>, mut rain: Query<(&mut AudioSink, &RainLoop)>) {
    let follow = 1.0 - (-time.delta_secs() / RAIN_FOLLOW_SECONDS).exp();
    let cover = cover.0.clamp(0.0, 1.0);
    for (mut sink, rain_loop) in &mut rain {
        let wanted = rain_loop_volume(weather.rain, cover, rain_loop.muffled) * AMBIENCE_TRIM;
        let volume = sink.volume().to_linear();
        let volume = volume + (wanted - volume) * follow;
        sink.set_volume(Volume::Linear(volume));
        // a loop no one can hear is paused, so it isn't decoded for nothing
        let silent = volume < RAIN_SILENT && wanted < RAIN_SILENT;
        if silent && !sink.is_paused() {
            sink.pause();
        } else if !silent && sink.is_paused() {
            sink.play();
        }
    }
}

// `count` streaks or flakes scattered through a box of `size`, each quad's four corners at one spot, told apart by uv
fn scatter_mesh(count: usize, size: Vec3) -> Mesh {
    let mut positions = Vec::with_capacity(count * 4);
    let mut uvs = Vec::with_capacity(count * 4);
    let mut indices = Vec::with_capacity(count * 6);
    for i in 0..count {
        let spot = Vec3::new(
            rand::random_range(-0.5..0.5),
            rand::random_range(-0.5..0.5),
            rand::random_range(-0.5..0.5),
        ) * size;
        let start = (i * 4) as u32;
        for uv in [[-1.0, 0.0], [1.0, 0.0], [-1.0, 1.0], [1.0, 1.0]] {
            positions.push(spot.to_array());
            uvs.push(uv);
        }
        indices.extend([0, 2, 1, 1, 2, 3].map(|k| start + k));
    }
    let count = positions.len();
    Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::RENDER_WORLD,
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0.0, 1.0, 0.0]; count])
    .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
    // `rain.wesl` and `snow.wesl` pass their own values along in the colour
    .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, vec![[1.0f32; 4]; count])
    .with_inserted_indices(Indices::U32(indices))
}

// A unit ring in its xy plane, its band from 0.95 to 1 of the way out, uv.x across the band.
fn rainbow_mesh() -> Mesh {
    const SEGMENTS: usize = 128;
    const INNER: f32 = 0.95;
    let mut positions = Vec::new();
    let mut uvs = Vec::new();
    let mut indices = Vec::new();
    for i in 0..=SEGMENTS {
        let angle = i as f32 / SEGMENTS as f32 * TAU;
        let (sin, cos) = ops::sin_cos(angle);
        positions.push([cos * INNER, sin * INNER, 0.0]);
        positions.push([cos, sin, 0.0]);
        uvs.push([0.0, 0.0]);
        uvs.push([1.0, 0.0]);
        if i < SEGMENTS {
            let k = (i * 2) as u32;
            indices.extend([k, k + 1, k + 2, k + 2, k + 1, k + 3]);
        }
    }
    let count = positions.len();
    Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::RENDER_WORLD,
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0.0, 0.0, 1.0]; count])
    .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
    .with_inserted_indices(Indices::U32(indices))
}

/// How bright the daylight is, 0..1, for things that aren't lit by the world's shaders.
fn unlit_light(clock: &TimeOfDay, share: &DaylightShare) -> f32 {
    ((sun_direction(share.sun_days(clock.days())).y + 0.1) / 0.4).clamp(0.05, 1.0)
}

/// How fast and which way falling rain or snow (`amount` 0..1) is blown, in blocks a second, `light` to `heavy`.
fn blown(wind: Vec2, amount: f32, (light, heavy): (f32, f32)) -> Vec2 {
    wind.normalize_or(Vec2::X) * (light + (heavy - light) * amount.clamp(0.0, 1.0))
}

// The rain's streaks and the snow's flakes round the camera, as hard as each falls.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn fall_rain(
    weather: Res<Weather>,
    clock: Res<TimeOfDay>,
    share: Res<DaylightShare>,
    world: Res<World>,
    handles: Option<Res<WeatherHandles>>,
    camera: Query<&GlobalTransform, With<Camera3d>>,
    mut rains: ResMut<Assets<RainMaterial>>,
    mut snows: ResMut<Assets<SnowMaterial>>,
    mut curtains: Query<
        (&mut Visibility, Has<SnowCurtain>),
        Or<(With<RainCurtain>, With<SnowCurtain>)>,
    >,
) {
    let (Some(handles), Ok(camera)) = (handles, camera.single()) else {
        return;
    };
    let eye = camera.translation();
    // none underwater, nor once high above the clouds' base
    let dry = world.get_block_at(eye.floor().as_i64vec3()) == BlockType::Water
        || eye.y > crate::clouds::CLOUD_BASE;
    let (rain, snow) = if dry {
        (0.0, 0.0)
    } else {
        (weather.rain, weather.snow)
    };
    for (mut visibility, is_snow) in &mut curtains {
        show_if(&mut visibility, if is_snow { snow } else { rain } > 0.0);
    }
    let daylight = unlit_light(&clock, &share);
    let slant = blown(weather.wind, rain, RAIN_SLANT);
    let light = daylight * (1.0 - RAIN_GLOOM * weather.rain);
    set_params(
        &mut rains,
        &handles.rain,
        Vec4::new(rain, light, slant.x, slant.y),
    );
    let drift = blown(weather.wind, snow, SNOW_DRIFT);
    let light = daylight * (1.0 - SNOW_GLOOM * weather.snow);
    set_params(
        &mut snows,
        &handles.snow,
        Vec4::new(snow, light, drift.x, drift.y),
    );
}

// Seconds between strikes at a thunderstorm core's edge.
const STRIKE_SECONDS: (f32, f32) = (7.0, 22.0);
// How many times as often it strikes at the heart.
const STRIKE_FRENZY: f32 = 3.0;
// Strikes land from this far off, in blocks (a metre each).
const STRIKE_DISTANCE: (f32, f32) = (30.0, 520.0);
// Blocks a second thunder rolls in at, the speed of sound.
const THUNDER_SPEED: f32 = 343.0;
// How long a bolt shows, in seconds.
const BOLT_SECONDS: f32 = 0.3;
// Lightning is seen in thunderstorms this far off, in blocks, and heard only from the nearer ones.
const FAR_STRIKE_REACH: f32 = 28_000.0;
const FAR_THUNDER_HEARD: f32 = 12_000.0;
// At most this many claps sound at once: a nearer or louder one takes the place of the quietest, so a far storm's claps don't stack into a steady roar.
const MAX_THUNDER: usize = 3;
// A clap fades as this power of its distance past `STRIKE_DISTANCE.1`.
const THUNDER_FALLOFF: f32 = 0.75;
// A strike lights the sky this far off, in blocks, at full strength within the near range.
const FLASH_REACH: f32 = 2_500.0;
// Blocks of the heaviest rain that hide all but 1/e of a bolt's light; matches `RAIN_VEIL` in `bolt.wesl`.
const RAIN_VEIL: f32 = 1500.0;
// Strikes are decided a slot of game seconds at a time, from seed and storms alone, so every client agrees.
const STRIKE_SLOT: f64 = 4.0;
// A strike lands within this many blocks of its core.
const CORE_SCATTER: f64 = 1_500.0;
// ...where the sky thunders at least this hard.
const STRIKE_THUNDER_MIN: f32 = 0.4;
// How many slots behind the clock are caught up on.
const STRIKE_CATCH_UP: i64 = 3;
// How long past its moment a bolt is still shown, in seconds.
const LATE_STRIKE: f64 = 3.0;
// How many times faster than real time the clock may run for lightning to show, or it would strobe.
const MAX_STRIKE_PACE: f64 = 8.0;

#[derive(Component)]
struct Bolt {
    age: f32,
}

// How much of a full flash a bolt `distance` blocks off gives: its light falls with the square of the distance past the near range, to nothing at the flash's reach, and the rain between takes its share.
fn flash_strength(distance: f32, rain: f32) -> f32 {
    let spread = (STRIKE_DISTANCE.1 / distance.max(1.0)).powi(2).min(1.0);
    let reach = 1.0 - smoothstep(FLASH_REACH * 0.5, FLASH_REACH, distance);
    spread * reach * (-rain * distance / RAIN_VEIL).exp()
}

// Tells the bolts' shader how hard it rains at the camera.
fn veil_bolts(weather: Res<Weather>, handles: Option<Res<WeatherHandles>>, mut bolts: ResMut<Assets<BoltMaterial>>) {
    if let Some(handles) = handles {
        set_params(&mut bolts, &handles.bolt, Vec4::new(weather.rain, 0.0, 0.0, 0.0));
    }
}

#[derive(Component)]
struct ThunderHeard(f32);

#[derive(Component)]
struct ThunderDue {
    in_seconds: f32,
    distance: f32,
    seed: u64,
}

// One bolt of lightning: when it strikes (game seconds), where, and a seed for the show: wander, flicker, thunder.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Strike {
    at: f64,
    foot: Vec2,
    seed: u64,
}

// A stream of draws from a seed: the same seed gives the same draws on every machine, unlike `rand`'s.
struct Draws(u64);

impl Draws {
    fn new(seed: u32, a: i64, b: i64, c: i64) -> Self {
        Self([a, b, c].into_iter().fold(mix(seed as u64 ^ 0x9E37_79B9_7F4A_7C15), |h, x| mix(h ^ x as u64)))
    }

    // From 0 up to but not including 1.
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        (mix(self.0) >> 11) as f64 / (1u64 << 53) as f64
    }

    // From -1 up to but not including 1.
    fn signed(&mut self) -> f32 {
        self.next() as f32 * 2.0 - 1.0
    }
}

// SplitMix64's finalizer.
fn mix(mut x: u64) -> u64 {
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

// Bolts of thunderstorms within `reach` of `eye` in the slot at `slot * STRIKE_SLOT`: pure, so players see the same.
fn strikes_in_slot(forecast: &Forecast, seed: u32, slot: i64, eye: DVec2, reach: f64) -> Vec<Strike> {
    let t = slot as f64 * STRIKE_SLOT;
    let wind = forecast.wind();
    let mut strikes = Vec::new();
    for core in forecast.thunderstorms_near(eye, reach, t) {
        // a core drifts with the wind, so where it began, to the nearest few blocks, names it from one slot to the next
        let began = core - wind * t;
        let mut draws = Draws::new(seed, (began.x / 8.0).round() as i64, (began.y / 8.0).round() as i64, slot);
        let at = (slot as f64 + draws.next()) * STRIKE_SLOT;
        let spot = core + DVec2::new(draws.next() * 2.0 - 1.0, draws.next() * 2.0 - 1.0) * CORE_SCATTER;
        let thunder = forecast.sky(spot.x, spot.y, (at * TICKS_PER_SECOND as f64) as u64).thunder;
        if thunder < STRIKE_THUNDER_MIN {
            continue;
        }
        // the harder the storm, the sooner the next bolt: this slot's share of the mean wait
        let pace = 1.0 + STRIKE_FRENZY * ((thunder - STRIKE_THUNDER_MIN) / (1.0 - STRIKE_THUNDER_MIN)).clamp(0.0, 1.0);
        let wait = (STRIKE_SECONDS.0 + STRIKE_SECONDS.1) as f64 / 2.0 / pace as f64;
        if draws.next() < STRIKE_SLOT / wait {
            strikes.push(Strike { at, foot: spot.as_vec2(), seed: draws.0 });
        }
    }
    strikes
}

// Which slots to decide when the clock is in `now` and `last` was last decided: those since, or just `now` on a jump
fn slots_to_decide(last: Option<i64>, now: i64) -> (bool, std::ops::RangeInclusive<i64>) {
    match last {
        Some(last) if now >= last && now - last <= STRIKE_CATCH_UP => (false, last + 1..=now),
        _ => (true, now..=now),
    }
}

#[derive(Default)]
struct Strikes {
    // the last slot decided, and the bolts decided but not yet due
    slot: Option<i64>,
    due: Vec<Strike>,
    // the clock when last seen, in game seconds
    seen: Option<f64>,
}

#[allow(clippy::too_many_arguments)]
fn strike_lightning(
    mut commands: Commands,
    time: Res<Time>,
    clock: Res<TimeOfDay>,
    weather: Res<Weather>,
    world: Res<World>,
    forecast: Option<Res<Forecast>>,
    handles: Option<Res<WeatherHandles>>,
    camera: Query<(&GlobalTransform, &Projection), With<Camera3d>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut thunders: ResMut<Assets<Thunder>>,
    mut bolts: Query<(Entity, &mut Bolt, &mut Visibility)>,
    mut due: Query<(Entity, &mut ThunderDue)>,
    heard: Query<(Entity, &ThunderHeard)>,
    mut strikes: Local<Strikes>,
) {
    let dt = time.delta_secs();
    for (entity, mut bolt, mut visibility) in &mut bolts {
        bolt.age += dt;
        // it flickers as it goes
        *visibility = if bolt.age < BOLT_SECONDS && (bolt.age * 30.0) as u32 % 3 != 1 {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
        if bolt.age > BOLT_SECONDS {
            commands.entity(entity).despawn();
        }
    }
    let mut sounding: Vec<(Entity, f32)> = heard.iter().map(|(entity, volume)| (entity, volume.0)).collect();
    for (entity, mut thunder) in &mut due {
        thunder.in_seconds -= dt;
        if thunder.in_seconds <= 0.0 {
            commands.entity(entity).despawn();
            // far off, only a quiet rumble
            let volume = ops::powf((STRIKE_DISTANCE.1 / thunder.distance).min(1.0), THUNDER_FALLOFF) * AMBIENCE_TRIM;
            if sounding.len() >= MAX_THUNDER {
                let quietest = (0..sounding.len()).min_by(|&a, &b| sounding[a].1.total_cmp(&sounding[b].1)).unwrap();
                if sounding[quietest].1 >= volume {
                    continue;
                }
                commands.entity(sounding.swap_remove(quietest).0).despawn();
            }
            let player = commands
                .spawn((
                    ThunderHeard(volume),
                    AudioPlayer(thunders.add(Thunder {
                        distance: thunder.distance,
                        seed: thunder.seed,
                    })),
                    PlaybackSettings::DESPAWN.with_volume(Volume::Linear(volume)),
                ))
                .id();
            sounding.push((player, volume));
        }
    }

    let (Some(handles), Some(forecast), Ok((camera, projection))) = (handles, forecast, camera.single()) else {
        return;
    };
    let t = seconds(clock.0);
    // a wound clock, or one far faster than real time, would only strobe, so it gets no lightning until it settles
    let pace = strikes.seen.replace(t).map_or(1.0, |before| if dt > 0.0 { (t - before).abs() / dt as f64 } else { 0.0 });
    if weather.calm || pace > MAX_STRIKE_PACE {
        strikes.slot = None;
        strikes.due.clear();
        return;
    }
    let slot = (t / STRIKE_SLOT).floor() as i64;
    let (fresh, slots) = slots_to_decide(strikes.slot, slot);
    if fresh {
        strikes.due.clear();
    }
    let eye = camera.translation();
    // drawn short of the far plane, or it's cut off
    let far = match projection {
        Projection::Perspective(perspective) => perspective.far * 0.9,
        _ => FAR_STRIKE_REACH,
    };
    let reach = FAR_STRIKE_REACH.min(far);
    for slot in slots {
        let found = strikes_in_slot(&forecast, world.seed(), slot, DVec2::new(eye.x as f64, eye.z as f64), reach as f64);
        strikes.due.extend(found);
    }
    strikes.slot = Some(slot);

    // the bolts whose moment has come, less any long past, which a stall left behind
    let (ready, waiting): (Vec<Strike>, Vec<Strike>) = std::mem::take(&mut strikes.due).into_iter().partition(|strike| strike.at <= t);
    strikes.due = waiting;
    for strike in ready.into_iter().filter(|strike| t - strike.at < LATE_STRIKE) {
        let foot = Vec3::new(strike.foot.x, 0.0, strike.foot.y);
        let distance = foot.with_y(eye.y).distance(eye);
        if distance > reach {
            continue;
        }
        // from the noise, as the region there may not be worked out and doing so here would stall the strike's frame
        let ground = world
            .region_store
            .terrain()
            .sample(foot.x.floor() as f64, foot.z.floor() as f64)
            .height
            .max(ochre_base::WATER_LEVEL as f64) as f32;
        // far off, drawn dropped with the land and clouds round the world's curve
        let drop = WORLD_CURVE.drop_at(distance, eye.y);
        let foot = foot.with_y(ground - drop);
        let top = foot.with_y(crate::clouds::CLOUD_BASE - drop);
        commands.spawn((
            Bolt { age: 0.0 },
            Mesh3d(meshes.add(bolt_mesh(top, foot, eye, distance, strike.seed))),
            MeshMaterial3d(handles.bolt.clone()),
            Transform::default(),
            Visibility::Visible,
            NoFrustumCulling,
            NotShadowCaster,
            NotShadowReceiver,
        ));
        let mut draws = Draws(strike.seed);
        // a strike lights everything up, fully within the near range and less farther off, to nothing at the flash's reach
        if distance < FLASH_REACH {
            commands.spawn(Flash {
                age: 0.0,
                flicker: 0.12 + 0.10 * draws.next() as f32,
                strength: flash_strength(distance, weather.rain),
            });
        }
        if distance < FAR_THUNDER_HEARD {
            commands.spawn(ThunderDue {
                in_seconds: distance / THUNDER_SPEED,
                distance,
                seed: strike.seed,
            });
        }
    }
}

// A forked bolt from `top` to `foot` as quads facing `eye`: a jagged trunk and a branch or two, thinner close up.
fn bolt_mesh(top: Vec3, foot: Vec3, eye: Vec3, distance: f32, seed: u64) -> Mesh {
    let mut draws = Draws(seed);
    let scale = (distance / 160.0).clamp(0.4, 1.0).max(distance / 450.0);
    let mut positions = Vec::new();
    let mut indices: Vec<u32> = Vec::new();
    let mut segment = |a: Vec3, b: Vec3, width: f32| {
        let along = (b - a).normalize_or(Vec3::Y);
        let across = along
            .cross((eye - a).normalize_or(Vec3::Z))
            .normalize_or(Vec3::X)
            * width;
        let k = positions.len() as u32;
        positions.extend([a - across, a + across, b - across, b + across].map(|p| p.to_array()));
        indices.extend([0, 2, 1, 1, 2, 3].map(|i| k + i));
    };
    let jagged = |draws: &mut Draws, from: Vec3, to: Vec3, steps: usize, wander: f32| {
        let mut points = vec![from];
        for i in 1..steps {
            let t = i as f32 / steps as f32;
            let jitter = Vec3::new(draws.signed(), 0.0, draws.signed()) * wander;
            points.push(from.lerp(to, t) + jitter);
        }
        points.push(to);
        points
    };
    let trunk = jagged(&mut draws, top, foot, 18, 14.0 * scale);
    for pair in trunk.windows(2) {
        segment(pair[0], pair[1], 1.4 * scale);
    }
    for _ in 0..1 + (draws.next() * 3.0) as usize {
        let from = trunk[3 + (draws.next() * (trunk.len() - 7) as f64) as usize];
        let reach = Vec3::new(draws.signed() * 60.0, -(40.0 + draws.next() as f32 * 70.0), draws.signed() * 60.0) * scale.max(1.0).sqrt();
        let branch = jagged(&mut draws, from, from + reach, 7, 8.0 * scale);
        for pair in branch.windows(2) {
            segment(pair[0], pair[1], 0.7 * scale);
        }
    }
    let count = positions.len();
    Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::RENDER_WORLD,
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0.0, 1.0, 0.0]; count])
    .with_inserted_indices(Indices::U32(indices))
}

// How far off the rainbow hangs, in blocks, near enough to sit in front of the far hills' fog.
const RAINBOW_DISTANCE: f32 = 700.0;
// How far the bow is from the point opposite the sun, as real ones are.
const RAINBOW_ANGLE: f32 = 42.0 * PI / 180.0;

fn show_rainbow(
    weather: Res<Weather>,
    clock: Res<TimeOfDay>,
    share: Res<DaylightShare>,
    handles: Option<Res<WeatherHandles>>,
    camera: Query<&GlobalTransform, With<Camera3d>>,
    mut bows: Query<(&mut Transform, &mut Visibility), With<Rainbow>>,
    mut materials: ResMut<Assets<RainbowMaterial>>,
) {
    let (Some(handles), Ok(camera)) = (handles, camera.single()) else {
        return;
    };
    let eye = camera.translation();
    let away = -sun_direction(share.sun_days(clock.days()));
    // only by day, with the sun low enough that some of the bow clears the horizon: any higher, all of it is below
    let sun_height = -away.y;
    let strength = weather.rainbow
        * smoothstep(-0.02, 0.08, sun_height)
        * (1.0 - smoothstep(0.6, 0.68, sun_height));
    if let Ok((mut transform, mut visibility)) = bows.single_mut() {
        show_if(&mut visibility, strength > 0.0);
        if strength > 0.0 {
            *transform = Transform::from_translation(eye + away * RAINBOW_DISTANCE)
                .looking_to(away, Vec3::Y)
                .with_scale(Vec3::splat(RAINBOW_DISTANCE * ops::tan(RAINBOW_ANGLE)));
        }
    }
    let params = Vec4::new(strength, unlit_light(&clock, &share), 0.0, 0.0);
    if materials
        .get(&handles.rainbow)
        .is_some_and(|material| material.params != params)
    {
        if let Some(mut material) = materials.get_mut(&handles.rainbow) {
            material.params = params;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The most of any weather at the camera over six game days of a stormy jungle, with the sky held clear or not.
    fn most_weather(calm: bool) -> f32 {
        use bevy::ecs::system::RunSystemOnce;
        let mut world = bevy::ecs::world::World::new();
        world.insert_resource(Forecast::new(4, [1.0, 0.0], |_, _| {
            ochre_base::biome::Climate {
                temperature: 0.8,
                humidity: 0.95,
            }
        }));
        world.insert_resource(Weather {
            calm,
            ..Weather::default()
        });
        world.insert_resource(TimeOfDay(0));
        world.spawn((Camera3d::default(), GlobalTransform::default()));
        let mut most = 0.0f32;
        for step in 0..6 * 48 {
            world.resource_mut::<TimeOfDay>().0 = step * crate::sky::DAY_TICKS / 48;
            world.run_system_once(run_weather).unwrap();
            let weather = world.resource::<Weather>();
            most = most
                .max(weather.precipitation())
                .max(weather.storm)
                .max(weather.thunder)
                .max(weather.rainbow);
        }
        most
    }

    fn jungle(humidity: f32) -> Forecast {
        Forecast::new(4, [1.0, 0.0], move |_, _| ochre_base::biome::Climate { temperature: 0.8, humidity })
    }

    // The first slot, looking every ten minutes of game time over six days, with a thunderstorm in reach of the origin.
    fn stormy_slot(forecast: &Forecast) -> i64 {
        let slots_in_ten_minutes = (600.0 / STRIKE_SLOT) as usize;
        (0..(6.0 * crate::sky::DAY_SECONDS as f64 / STRIKE_SLOT) as i64)
            .step_by(slots_in_ten_minutes)
            .find(|slot| !forecast.thunderstorms_near(DVec2::ZERO, 28_000.0, *slot as f64 * STRIKE_SLOT).is_empty())
            .expect("no thunderstorm in six days of a stormy jungle's weather")
    }

    fn strikes_over(forecast: &Forecast, seed: u32, eye: DVec2, slots: std::ops::Range<i64>) -> Vec<Strike> {
        slots.flat_map(|slot| strikes_in_slot(forecast, seed, slot, eye, 28_000.0)).collect()
    }

    #[test]
    fn test_a_far_strike_flashes_less_and_rain_dims_it() {
        assert_eq!(1.0, flash_strength(STRIKE_DISTANCE.1, 0.0));
        let far = [1000.0, 1600.0, 2200.0].map(|d| flash_strength(d, 0.0));
        assert!(far[0] < 0.3 && far[0] > far[1] && far[1] > far[2], "{far:?}");
        assert_eq!(0.0, flash_strength(FLASH_REACH, 0.0));
        assert!(flash_strength(1000.0, 1.0) < 0.6 * flash_strength(1000.0, 0.0));
    }

    #[test]
    fn test_the_same_slot_strikes_the_same_bolts_wherever_the_viewer_stands() {
        let forecast = jungle(0.95);
        let from = stormy_slot(&forecast);
        let slots = from..from + 400;
        let here = strikes_over(&forecast, 4, DVec2::ZERO, slots.clone());
        assert!(here.len() >= 10, "only {} bolts in {} slots", here.len(), slots.end - slots.start);
        // a block away sees the same storms, so the same bolts, and asking again changes nothing
        assert_eq!(here, strikes_over(&forecast, 4, DVec2::new(1.0, -1.0), slots.clone()));
        assert_eq!(here, strikes_over(&forecast, 4, DVec2::ZERO, slots.clone()));
        // and each falls in its slot, in the thunder it was drawn for
        for strike in &here {
            let slot = (strike.at / STRIKE_SLOT).floor() as i64;
            assert!(slots.contains(&slot));
        }
        // another seed, which draws differently, strikes elsewhere and at other moments
        assert_ne!(here, strikes_over(&forecast, 5, DVec2::ZERO, slots));
    }

    #[test]
    fn test_a_dry_climate_is_struck_by_nothing() {
        let forecast = jungle(0.02);
        let struck: usize = (0..2000).map(|slot| strikes_in_slot(&forecast, 4, slot * 15, DVec2::ZERO, 28_000.0).len()).sum();
        assert_eq!(struck, 0);
    }

    #[test]
    fn test_a_clock_that_jumps_or_is_wound_back_starts_afresh_and_one_that_runs_is_followed() {
        assert_eq!(slots_to_decide(None, 10), (true, 10..=10));
        assert!(slots_to_decide(Some(10), 10).1.is_empty());
        assert_eq!(slots_to_decide(Some(10), 12), (false, 11..=12));
        assert_eq!(slots_to_decide(Some(10), 10 + STRIKE_CATCH_UP), (false, 11..=10 + STRIKE_CATCH_UP));
        assert_eq!(slots_to_decide(Some(10), 11 + STRIKE_CATCH_UP), (true, 11 + STRIKE_CATCH_UP..=11 + STRIKE_CATCH_UP));
        assert_eq!(slots_to_decide(Some(10), 5), (true, 5..=5));
    }

    #[test]
    fn test_draws_are_a_fixed_stream_of_a_seed_spread_over_0_to_1() {
        // integer arithmetic throughout, so these are the same on every platform
        assert_eq!(Draws::new(7, 1, 2, 3).0, GOLDEN_STATE);
        let mut draws = Draws::new(7, 1, 2, 3);
        let mut sum = 0.0;
        for _ in 0..20_000 {
            let draw = draws.next();
            assert!((0.0..1.0).contains(&draw));
            sum += draw;
        }
        assert!((sum / 20_000.0 - 0.5).abs() < 0.01, "{}", sum / 20_000.0);
        assert_ne!(Draws::new(7, 1, 2, 3).0, Draws::new(7, 1, 2, 4).0);
        assert_ne!(Draws::new(7, 1, 2, 3).0, Draws::new(8, 1, 2, 3).0);
    }

    const GOLDEN_STATE: u64 = 12470662751008037559;

    #[test]
    fn test_a_calm_sky_stays_clear_through_days_of_weather() {
        assert_eq!(0.0, most_weather(true));
        // and the same weather, not calm, has stormed by then
        let most = most_weather(false);
        assert!(most > 0.5, "{most}");
    }

    #[test]
    fn test_the_rain_is_silent_without_rain_and_grows_with_it_to_the_target() {
        assert_eq!(rain_volume(0.0), 0.0);
        assert_eq!(rain_volume(-1.0), 0.0);
        let mut last = 0.0;
        for i in 1..=20 {
            let now = rain_volume(i as f32 / 20.0);
            assert!(now > last);
            last = now;
        }
        // full rain is the wanted loudness, and more rain than there is changes nothing
        let gain = 10f32.powf((RAIN_LOUDNESS.1 - RAIN_LOUDNESS.0) / 20.0);
        assert!((rain_volume(1.0) - gain).abs() < 1e-6);
        assert_eq!(rain_volume(3.0), rain_volume(1.0));
        // a light drizzle is heard but well under a storm
        assert!(rain_volume(0.05) > RAIN_SILENT && rain_volume(0.05) < 0.5 * rain_volume(1.0));
    }

    #[test]
    fn test_snow_falls_silently() {
        let snowing = Weather {
            snow: 1.0,
            ..default()
        };
        assert_eq!(rain_volume(snowing.rain), 0.0);
        // in the open only the open loop plays, under a roof only the muffled one, quieter
        assert_eq!((rain_loop_volume(1.0, 0.0, false), rain_loop_volume(1.0, 0.0, true)), (rain_volume(1.0), 0.0));
        assert_eq!(rain_loop_volume(1.0, 1.0, false), 0.0);
        let heard = |volume: f32, recorded: f32| 20.0 * volume.log10() + recorded;
        let (open, roofed) = (heard(rain_loop_volume(1.0, 0.0, false), RAIN_LOUDNESS.0), heard(rain_loop_volume(1.0, 1.0, true), MUFFLED_LOUDNESS.0));
        assert!(open - roofed > 6.0 && open - roofed < 12.0, "{open} in the open, {roofed} under cover");
        assert!(snowing.sheltering());
    }

    #[test]
    fn test_rain_and_snow_blow_along_the_wind_harder_as_they_fall_harder() {
        let wind = Vec2::new(3.0, -4.0);
        for range in [RAIN_SLANT, SNOW_DRIFT] {
            let light = blown(wind, 0.0, range);
            let heavy = blown(wind, 1.0, range);
            assert!((light.normalize() - wind.normalize()).length() < 1e-5);
            assert!((light.length() - range.0).abs() < 1e-5);
            assert!((heavy.length() - range.1).abs() < 1e-5);
            assert_eq!(blown(wind, 5.0, range), heavy);
        }
        // with no wind it still blows somewhere, and snow drifts gentler than rain slants
        assert!(blown(Vec2::ZERO, 0.5, SNOW_DRIFT).length() > 0.0);
        assert!(SNOW_DRIFT.1 < RAIN_SLANT.1);
    }

    #[test]
    fn test_streaks_and_flakes_are_scattered_through_their_box() {
        let mesh = scatter_mesh(500, SNOW_BOX);
        let Some(bevy::mesh::VertexAttributeValues::Float32x3(positions)) =
            mesh.attribute(Mesh::ATTRIBUTE_POSITION)
        else {
            panic!("no positions");
        };
        assert_eq!(positions.len(), 500 * 4);
        assert_eq!(mesh.indices().map(|indices| indices.len()), Some(500 * 6));
        assert!(positions
            .iter()
            .all(|p| (Vec3::from_array(*p) / SNOW_BOX).abs().max_element() <= 0.5));
        // the four corners of each are at one spot
        assert!(positions
            .chunks(4)
            .all(|corners| corners.iter().all(|p| *p == corners[0])));
    }

    #[test]
    fn test_a_rainbow_follows_the_rain_once_it_clears() {
        // none without rain, nor while it still pours
        assert_eq!(0.0, rainbow_after(0.0, 0.0));
        assert_eq!(0.0, rainbow_after(1.0, 0.9));
        // a full one once a downpour has cleared
        assert_eq!(1.0, rainbow_after(0.9, 0.0));
        // and it fades in as the rain thins
        assert!(rainbow_after(0.9, 0.1) > 0.0 && rainbow_after(0.9, 0.1) < 1.0);
    }

    #[test]
    fn test_a_storm_darkens_the_day_before_its_rain() {
        let mut weather = Weather {
            storm: 1.0,
            ..default()
        };
        assert!(weather.gloom() > 0.5);
        weather.rain = 1.0;
        assert_eq!(1.0, weather.gloom());
        assert!(!Weather::default().sheltering() && weather.sheltering());
        // what is out takes shelter from a dry storm's dark cloud as it comes, and not from a far, thin one
        assert!(Weather { storm: 0.5, ..default() }.sheltering());
        assert!(!Weather { storm: 0.2, ..default() }.sheltering());
    }
}
