//! The feel of each kind of country, as sun, grade, haze and storms, blended smoothly by climate.

use bevy::{prelude::*, render::view::ColorGrading};
use ochre_base::{
    biome::{Climate, Modifier},
    math::smoothstep,
    terrain_source::TerrainSource,
};

/// How much the country at a point is each kind, each 0..1 and smooth in climate; they overlap where kinds meet.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Feel {
    pub cold: f32,
    pub hot: f32,
    pub jungle: f32,
    pub forest: f32,
    pub steppe: f32,
    /// Over mountain, smooth across its edge.
    pub mountain: f32,
    /// Over volcanic country, which a biome's border makes a step of, and easing smooths for the camera.
    pub volcanic: f32,
}

impl Feel {
    pub fn at(terrain: &dyn TerrainSource, x: f64, z: f64) -> Self {
        let biome = terrain.biome(x, z);
        Self {
            mountain: terrain.mountain_cover(x, z),
            volcanic: (terrain.biomes().modifier(biome) == Modifier::Volcanic) as u8 as f32,
            ..Self::of(terrain.climate(x, z), terrain.temperature(x, z))
        }
    }

    /// The feel of country with this `climate`; `sea_temperature` is the map's temperature there, for judging the cold.
    pub fn of(climate: Climate, sea_temperature: f32) -> Self {
        let (t, h) = (climate.temperature, climate.humidity);
        let warm = smoothstep(0.50, 0.62, t);
        let jungle = warm * smoothstep(0.55, 0.70, h);
        Self {
            cold: 1.0 - smoothstep(0.15, 0.35, sea_temperature),
            // jungle is humid, not scorching
            hot: warm * (1.0 - smoothstep(0.45, 0.75, h)),
            jungle,
            forest: smoothstep(0.38, 0.58, h) * smoothstep(0.12, 0.26, t) * (1.0 - jungle),
            steppe: (1.0 - smoothstep(0.25, 0.35, h)) * smoothstep(0.20, 0.30, t) * (1.0 - warm),
            mountain: 0.0,
            volcanic: 0.0,
        }
    }

    /// Moves each weight `step` (0..1) of the way to `target`, to an exact zero once it is near one that is.
    pub fn ease_towards(&mut self, target: Feel, step: f32) {
        let ease = |now: &mut f32, to: f32| {
            *now += (to - *now) * step;
            if to == 0.0 && *now < 1e-3 {
                *now = 0.0;
            }
        };
        ease(&mut self.cold, target.cold);
        ease(&mut self.hot, target.hot);
        ease(&mut self.jungle, target.jungle);
        ease(&mut self.forest, target.forest);
        ease(&mut self.steppe, target.steppe);
        ease(&mut self.mountain, target.mountain);
        ease(&mut self.volcanic, target.volcanic);
    }
}

/// `Surroundings::feel` eased over a few seconds, since it is sensed in steps, for the grade, sun and haze to follow.
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq)]
pub struct EasedFeel(pub Feel);

/// How much of the country's height fog and ground mist (`Atmosphere::fog`, `Atmosphere::mist`) is drawn: 1 for all, 0 for none.
#[derive(Resource, Clone, Copy, Debug, PartialEq)]
pub struct HeightFog {
    pub bed: f32,
    pub mist: f32,
}

impl Default for HeightFog {
    fn default() -> Self {
        Self { bed: 1.0, mist: 1.0 }
    }
}

/// What a kind of country does at full weight, as changes to a neutral look; the cold's grade is in `tonemap`.
struct Row {
    // how much more (or less) of the sun's strength
    sun: f32,
    sun_colour: [f32; 3],
    // added to the grade's white balance, and its saturation and midtone contrast as shares more
    temperature: f32,
    saturation: f32,
    contrast: f32,
    // what the haze is multiplied by, and how much more (or less) of it there is
    haze_tint: [f32; 3],
    haze_density: f32,
    // how much deeper a storm dims the light
    storm: f32,
    // fog that thins with height over the low ground: per-block density at its floor and blocks per e-fold up, and ground mist's per-block density at dawn
    fog: f32,
    fog_rise: f32,
    mist: f32,
    // how far nearer haze leans to the sky's blue, so ridges step back in paler, bluer bands, and how much more the haze glows toward a low sun
    aerial: f32,
    scatter: f32,
    // how far that veil takes the haze's own colour instead of the sky's blue, for dust and ash, and how much more mist lies by rivers and lakes
    veil_warm: f32,
    wet_mist: f32,
}

const SUN: [f32; 3] = [1.0, 0.9, 0.75]; // `sky::SUN_COLOR`, which a test checks
const COLD: Row = Row { sun: 0.0, sun_colour: SUN, temperature: 0.0, saturation: 0.0, contrast: 0.0, haze_tint: [0.88, 0.95, 1.08], haze_density: 0.45, storm: 0.0, fog: 0.001, fog_rise: 30.0, mist: 0.02, aerial: 0.6, scatter: 2.0, veil_warm: 0.0, wet_mist: 0.015 };
// a hard, hot sun on bleached land, in a thick warm haze
const HOT: Row = Row { sun: 0.5, sun_colour: [1.0, 0.86, 0.66], temperature: 0.03, saturation: 0.04, contrast: 0.06, haze_tint: [1.0, 0.86, 0.64], haze_density: 1.2, storm: 0.0, fog: 0.0008, fog_rise: 60.0, mist: 0.0, aerial: 0.7, scatter: 3.0, veil_warm: 1.0, wet_mist: 0.01 };
// hot, sticky and wet: vibrant colour in a thick, green haze that closes in past a kilometre, the sun filtered
const JUNGLE: Row = Row { sun: -0.12, sun_colour: [1.0, 0.92, 0.70], temperature: 0.015, saturation: 0.20, contrast: -0.04, haze_tint: [0.92, 1.0, 0.90], haze_density: 3.0, storm: 0.0, fog: 0.002, fog_rise: 30.0, mist: 0.05, aerial: 0.5, scatter: 3.0, veil_warm: 0.3, wet_mist: 0.03 };
// sheltered, cosy and gloomier: a dimmer, warmer sun and a soft close haze. A taiga is this with the cold over it
const FOREST: Row = Row { sun: -0.2, sun_colour: [1.0, 0.89, 0.72], temperature: 0.01, saturation: 0.04, contrast: -0.03, haze_tint: [0.95, 0.95, 0.90], haze_density: 0.8, storm: 0.0, fog: 0.0012, fog_rise: 30.0, mist: 0.035, aerial: 0.7, scatter: 3.0, veil_warm: 0.0, wet_mist: 0.025 };
// vast, desolate and exposed: drained colour, a hard clear light, long views stepping back in bluer bands over dawn mist in the low ground, and a sky that turns on you
const STEPPE: Row = Row { sun: 0.1, sun_colour: [0.99, 0.93, 0.82], temperature: -0.004, saturation: -0.10, contrast: 0.10, haze_tint: [0.92, 0.95, 1.0], haze_density: 0.3, storm: 0.5, fog: 0.0025, fog_rise: 35.0, mist: 0.06, aerial: 1.0, scatter: 4.0, veil_warm: 0.0, wet_mist: 0.0 };

// high, thin, crisp air: a clear hard light and far views, and weather that comes up fast
const MOUNTAIN: Row = Row { sun: 0.15, sun_colour: [0.99, 0.93, 0.82], temperature: -0.01, saturation: -0.04, contrast: 0.08, haze_tint: [0.92, 0.96, 1.04], haze_density: -0.4, storm: 0.3, fog: 0.001, fog_rise: 15.0, mist: 0.025, aerial: 0.9, scatter: 2.0, veil_warm: 0.0, wet_mist: 0.015 };
// ashen and ominous: a dim red sun through a grey-brown veil, drained colour, maroon shadows, and dry air that takes the mist off the woods it lies over
const VOLCANIC: Row = Row { sun: -0.2, sun_colour: [1.0, 0.78, 0.6], temperature: 0.01, saturation: -0.12, contrast: 0.1, haze_tint: [0.85, 0.78, 0.75], haze_density: 1.2, storm: 0.3, fog: 0.001, fog_rise: 60.0, mist: -0.1, aerial: 0.8, scatter: 1.5, veil_warm: 0.8, wet_mist: -0.06 };

/// What the country's feel makes of the light: multipliers on a neutral look, exactly neutral at no feel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Atmosphere {
    pub sun: f32,
    pub sun_colour: [f32; 3],
    pub temperature: f32,
    pub saturation: f32,
    pub contrast: f32,
    pub haze_tint: [f32; 3],
    pub haze_density: f32,
    pub storm: f32,
    /// Per-block density of the fog that thins with height at its floor, and blocks per e-fold up: 0 density for none.
    pub fog: f32,
    pub fog_rise: f32,
    /// Per-block density of ground mist at its thickest, at dawn: 0 for none.
    pub mist: f32,
    /// How far the nearer haze leans to the sky's blue, 0 none, and how much more the haze glows toward a low sun, 0 as it does anyway.
    pub aerial: f32,
    pub scatter: f32,
    /// How far the far veil takes the haze's own colour rather than the sky's blue, 0 to 1, and the per-block mist added at full nearness to rivers and lakes.
    pub veil_warm: f32,
    pub wet_mist: f32,
}

impl Atmosphere {
    pub fn of(feel: &Feel) -> Self {
        let mut a = Atmosphere {
            sun: 1.0,
            sun_colour: SUN,
            temperature: 0.0,
            saturation: 1.0,
            contrast: 1.0,
            haze_tint: [1.0; 3],
            haze_density: 1.0,
            storm: 1.0,
            fog: 0.0,
            fog_rise: 0.0,
            mist: 0.0,
            aerial: 0.0,
            scatter: 0.0,
            veil_warm: 0.0,
            wet_mist: 0.0,
        };
        let (mut rise_weight, mut veil_weight) = (0.0, 0.0);
        // the jungle's haze goes by the fourth power of its weight, so a jungle's edge isn't 3x hazy, and the heat's dust and veil start only once the country is more hot than not, so a warm steppe keeps its own air
        for (weight, haze_power, air_from, row) in [(feel.cold, 1, 0.0, &COLD), (feel.hot, 1, 0.5, &HOT), (feel.jungle, 4, 0.0, &JUNGLE), (feel.forest, 1, 0.0, &FOREST), (feel.steppe, 1, 0.0, &STEPPE), (feel.mountain, 1, 0.0, &MOUNTAIN), (feel.volcanic, 1, 0.0, &VOLCANIC)] {
            let air = ((weight - air_from) / (1.0 - air_from)).max(0.0);
            a.sun += weight * row.sun;
            a.temperature += weight * row.temperature;
            a.saturation += weight * row.saturation;
            a.contrast += weight * row.contrast;
            a.haze_density += weight.powi(haze_power) * row.haze_density;
            a.storm += weight * row.storm;
            a.fog += air * row.fog;
            a.mist += air * row.mist;
            a.aerial += air * row.aerial;
            a.scatter += air * row.scatter;
            a.wet_mist += air * row.wet_mist;
            // the veil's colour is its rows' mean, weighted by how much veil each lays
            a.veil_warm += air * row.aerial * row.veil_warm;
            veil_weight += air * row.aerial;
            // a fog's rise is its rows' mean, so a fog thinning at a border doesn't flatten too
            if row.fog > 0.0 {
                a.fog_rise += air * row.fog_rise;
                rise_weight += air;
            }
            for (i, base) in SUN.into_iter().enumerate() {
                a.sun_colour[i] += weight * (row.sun_colour[i] - base);
                a.haze_tint[i] += weight * (row.haze_tint[i] - 1.0);
            }
        }
        a.sun = a.sun.max(0.4);
        a.saturation = a.saturation.max(0.6);
        a.haze_density = a.haze_density.max(0.3);
        a.mist = a.mist.max(0.0);
        a.wet_mist = a.wet_mist.max(0.0);
        a.fog_rise = if rise_weight > 0.0 { a.fog_rise / rise_weight } else { 0.0 };
        a.veil_warm = if veil_weight > 0.0 { a.veil_warm / veil_weight } else { 0.0 };
        a.aerial = a.aerial.min(1.0);
        a
    }

    pub fn sun_color(&self) -> Color {
        Color::srgb(self.sun_colour[0], self.sun_colour[1], self.sun_colour[2])
    }

    /// `grading` with this feel's white balance, saturation and contrast laid over it: unchanged at a neutral feel.
    pub fn grade(&self, grading: &ColorGrading) -> ColorGrading {
        let mut graded = grading.clone();
        graded.global.temperature += self.temperature;
        graded.global.post_saturation *= self.saturation;
        graded.midtones.contrast *= self.contrast;
        graded
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{sky::SUN_COLOR, tonemap::dry_color_grading};

    fn feel_of(temperature: f32, humidity: f32) -> Feel {
        Feel::of(Climate { temperature, humidity }, temperature)
    }

    #[test]
    fn no_feel_leaves_the_light_exactly_as_it_was() {
        let none = Atmosphere::of(&Feel::default());
        assert_eq!(1.0, none.sun);
        assert_eq!(SUN_COLOR, none.sun_color());
        assert_eq!([1.0; 3], none.haze_tint);
        assert_eq!(1.0, none.haze_density);
        let dry = dry_color_grading();
        assert_eq!(dry, none.grade(&dry));
    }

    #[test]
    fn each_kind_of_country_is_found_where_it_grows() {
        let (hot, jungle, forest, steppe, tundra) = (feel_of(0.8, 0.05), feel_of(0.8, 0.9), feel_of(0.45, 0.8), feel_of(0.45, 0.1), feel_of(0.15, 0.1));
        assert!(hot.hot > 0.99 && hot.jungle == 0.0 && hot.steppe == 0.0);
        assert!(jungle.jungle > 0.99 && jungle.hot == 0.0);
        assert!(forest.forest > 0.99 && forest.jungle == 0.0 && forest.hot == 0.0);
        assert!(steppe.steppe > 0.99 && steppe.forest == 0.0);
        assert!(tundra.cold > 0.99 && tundra.forest == 0.0);
        // a taiga is a forest's gloom under the cold
        let taiga = feel_of(0.2, 0.8);
        assert!(taiga.forest > 0.5 && taiga.cold > 0.5);
    }

    #[test]
    fn the_feels_pull_the_light_the_way_they_are_meant_to() {
        let at = |t, h| Atmosphere::of(&feel_of(t, h));
        let (hot, jungle, forest, steppe) = (at(0.8, 0.05), at(0.8, 0.9), at(0.45, 0.8), at(0.45, 0.1));
        assert!(hot.sun > 1.3 && jungle.sun < 1.0 && forest.sun < jungle.sun && steppe.sun > 1.0);
        assert!(jungle.saturation > hot.saturation && steppe.saturation < 1.0);
        assert!(jungle.haze_density > forest.haze_density && forest.haze_density > 1.0 && steppe.haze_density < forest.haze_density);
        assert!(steppe.storm > 1.0 && forest.storm == 1.0);
        // the cold's haze is bluer than the hot's
        let cold = at(0.1, 0.1);
        assert!(cold.haze_tint[2] > cold.haze_tint[0] && hot.haze_tint[0] > hot.haze_tint[2]);
    }

    #[test]
    fn mountains_are_crisp_and_volcanic_country_is_dim_and_ashen() {
        let none = Atmosphere::of(&Feel::default());
        let mountain = Atmosphere::of(&Feel { mountain: 1.0, ..Feel::default() });
        let volcanic = Atmosphere::of(&Feel { volcanic: 1.0, ..Feel::default() });
        assert!(mountain.sun > none.sun && mountain.haze_density < 1.0 && mountain.storm > 1.0);
        assert!(volcanic.sun < none.sun && volcanic.haze_density > 1.0);
        assert!(volcanic.sun_colour[2] < none.sun_colour[2] && volcanic.haze_tint[0] < 1.0);
        // the weights add where the kinds overlap, and stay inside what the light can take
        let both = Atmosphere::of(&Feel { cold: 1.0, hot: 1.0, jungle: 1.0, forest: 1.0, steppe: 1.0, mountain: 1.0, volcanic: 1.0 });
        assert!(both.sun >= 0.4 && both.saturation >= 0.6 && both.haze_density >= 0.3);
    }

    #[test]
    fn each_kind_of_country_lays_its_own_air_and_a_warm_steppe_keeps_the_steppes() {
        let at = |t, h| Atmosphere::of(&feel_of(t, h));
        let (hot, jungle, forest, steppe) = (at(0.8, 0.05), at(0.8, 0.9), at(0.45, 0.8), at(0.45, 0.1));
        // humid woods lie in the thickest dawn mist, the desert in none but a warm veil
        assert!(jungle.mist > forest.mist && forest.mist > 0.0 && hot.mist == 0.0);
        assert!(hot.veil_warm == 1.0 && steppe.veil_warm == 0.0 && hot.aerial > 0.0);
        let mountain = Atmosphere::of(&Feel { mountain: 1.0, ..Feel::default() });
        let volcanic = Atmosphere::of(&Feel { volcanic: 1.0, ..Feel::default() });
        assert!(mountain.fog_rise < steppe.fog_rise && volcanic.mist == 0.0 && volcanic.veil_warm > 0.5);
        // volcanic woods, wet as they are, lie under ash rather than mist
        let ashen_woods = Atmosphere::of(&Feel { volcanic: 1.0, ..feel_of(0.45, 0.9) });
        assert!(ashen_woods.mist == 0.0 && ashen_woods.wet_mist == 0.0);
        // where steppe and heat meet, the heat's air only starts once it is the larger part
        let warm_steppe = feel_of(0.551, 0.046);
        assert!(warm_steppe.hot > 0.3 && warm_steppe.hot < 0.5);
        let (with, without) = (Atmosphere::of(&warm_steppe), Atmosphere::of(&Feel { hot: 0.0, ..warm_steppe }));
        assert_eq!((with.fog, with.fog_rise, with.mist, with.aerial, with.scatter, with.veil_warm, with.wet_mist), (without.fog, without.fog_rise, without.mist, without.aerial, without.scatter, without.veil_warm, without.wet_mist));
    }
}
