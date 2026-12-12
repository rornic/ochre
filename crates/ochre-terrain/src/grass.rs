//! The grass on open ground at any place: a pure function of the world's seed and the place, the same on every machine.

use ochre_base::block::BlockType;
use ochre_base::noise::fbm;
use ochre_base::terrain_source::TerrainSource;

/// What grows on one column of grass ground, kept with the chunk when it's generated, see `ChunkData::cover`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cover {
    /// The plant the flora rules put here, drawn within the carpet: a flower, fern, heath or a kind of grass.
    pub accent: Option<BlockType>,
    /// Under a tree's crown or on a forest's floor.
    pub shaded: bool,
}

/// The kinds of carpet, each country's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Country {
    Meadow,
    Savanna,
    Steppe,
    Forest,
    Heath,
    Tundra,
}

/// Where a column is, for the grass on it.
#[derive(Clone, Copy, Debug)]
pub struct Place<'a> {
    pub biome: Option<&'a str>,
    pub shaded: bool,
    pub temperature: f32,
    /// `TerrainSource::exposure`: hollows low, crests high.
    pub exposure: f32,
    /// `TerrainSource::water_closeness`: 1 by water, 0 far from it.
    pub wet: f32,
}

/// The carpet at a place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grass {
    pub country: Country,
    /// How tall the grass stands, in blocks.
    pub height: f32,
    /// How thick it grows, 0..1, a share of the clumps a meadow holds.
    pub density: f32,
}

/// Lawn to long meadow grass, in blocks; the savanna's long drifts grow to `SAVANNA_HEIGHT`.
pub const HEIGHT: (f32, f32) = (0.1, 1.1);
pub const SAVANNA_HEIGHT: f32 = 1.8;
// How wide the drifts long grass gathers in are, and how fine the variation within them, in blocks.
const DRIFT: f64 = 14.0;
const FINE: f64 = 3.5;
// Height of the short to middling grass across the fine variation, and the drift noise over which it grows long.
const SHORT: (f32, f32) = (0.12, 0.5);
const LONG_FROM: (f32, f32) = (0.05, 0.4);
// How much taller grass grows in the deepest hollow, as a share of the long grass's rise.
const HOLLOW_LONG: f32 = 0.35;
// The temperatures grass shortens and thins between, to its least at the first, as the flora rules' `COLD`.
const COLD: (f32, f32) = (0.10, 0.35);
// Steppe tussocks: how wide a tussock is, and the share of ground they cover, more in hollows and by water.
const TUSSOCK: f64 = 2.5;
const TUSSOCK_COVER: f32 = 0.42;
const TUSSOCK_HOLLOW: f32 = 0.2;
const TUSSOCK_WET: f32 = 0.35;
const TUSSOCK_EDGE: f32 = 0.12;
// Cold sedge stands upright between these heights, never cut down to a lawn.
const SEDGE: (f32, f32) = (0.22, 0.5);
// A forest floor's grass thins in gloomy patches this wide, in blocks, to this share of its thickness in the gloomiest.
const GLOOM: f64 = 9.0;
const GLOOM_LEAST: f32 = 0.45;
const GLOOM_SALT: u32 = 0x6CA2_9E75;
const DRIFT_SALT: u32 = 0x6CA2_9E71;
const TUSSOCK_SALT: u32 = 0x6CA2_9E74;
const FINE_SALT: u32 = 0x6CA2_9E72;

impl Country {
    pub fn of(place: &Place) -> Self {
        match place.biome {
            _ if place.shaded => Country::Forest,
            Some("forest" | "jungle") => Country::Forest,
            Some("savanna") => Country::Savanna,
            Some("steppe") => Country::Steppe,
            Some("taiga") => Country::Heath,
            Some("tundra") => Country::Tundra,
            _ => Country::Meadow,
        }
    }

    // How tall and how thick its grass grows against a meadow's.
    fn scale(self) -> (f32, f32) {
        match self {
            Country::Meadow | Country::Savanna => (1.0, 1.0),
            Country::Steppe => (0.75, 1.0),
            Country::Forest => (0.75, 0.85),
            Country::Heath => (1.0, 0.3),
            Country::Tundra => (0.7, 0.15),
        }
    }

    /// The tallest its long grass grows, in blocks.
    pub fn tallest(self) -> f32 {
        if self == Country::Savanna { SAVANNA_HEIGHT } else { HEIGHT.1 }
    }
}

/// The grass at (x, z), in blocks, on open grass ground at `place`.
pub fn grass_at(seed: u32, x: f64, z: f64, place: &Place) -> Grass {
    grass_in(seed, x, z, Country::of(place), place.temperature, place.exposure, place.wet)
}

// `grass_at` in `country`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn grass_in(seed: u32, x: f64, z: f64, country: Country, temperature: f32, exposure: f32, wet: f32) -> Grass {
    let (tall, thick) = country.scale();
    let warm = ((temperature - COLD.0) / (COLD.1 - COLD.0)).clamp(0.0, 1.0);
    let hollow = (1.0 - exposure).clamp(0.0, 1.0);
    // fbm is about -1..1 but seldom past 0.6
    let drift = fbm(seed ^ DRIFT_SALT, x, z, DRIFT, 3) as f32;
    let fine = (fbm(seed ^ FINE_SALT, x, z, FINE, 2) as f32 * 0.8 + 0.5).clamp(0.0, 1.0);
    let long = (smoothstep(LONG_FROM.0, LONG_FROM.1, drift) + HOLLOW_LONG * hollow).min(1.0);
    let (height, density) = match country {
        // sparse upright tufts of sedge, thinning with the cold but never shrinking flat
        Country::Heath | Country::Tundra => ((SEDGE.0 + (SEDGE.1 - SEDGE.0) * (0.6 * fine + 0.4 * long)) * tall, thick * (0.4 + 0.6 * warm)),
        _ => {
            let height = (SHORT.0 + (SHORT.1 - SHORT.0) * fine + long * (country.tallest() - SHORT.1)) * tall * (0.4 + 0.6 * warm);
            (height, thick * (0.3 + 0.7 * warm))
        }
    };
    let density = match country {
        Country::Steppe => density * tussock(seed, x, z, hollow, wet),
        Country::Forest => density * (GLOOM_LEAST + (1.0 - GLOOM_LEAST) * smoothstep(-0.2, 0.25, fbm(seed ^ GLOOM_SALT, x, z, GLOOM, 2) as f32)) * (1.0 - LITTER_THINS * litter_in(seed, x, z, country)),
        _ => density,
    };
    let shortest = if matches!(country, Country::Heath | Country::Tundra) { SEDGE.0 } else { HEIGHT.0 };
    Grass {
        country,
        height: height.clamp(shortest, country.tallest()),
        density: density.clamp(0.0, 1.0),
    }
}

// How much of a steppe tussock stands at (x, z): 1 in its heart, 0 on the bare ground between.
fn tussock(seed: u32, x: f64, z: f64, hollow: f32, wet: f32) -> f32 {
    let cover = (TUSSOCK_COVER + TUSSOCK_HOLLOW * hollow + TUSSOCK_WET * wet).min(0.95);
    // the noise is near normal with a spread of about 0.23, so this ranks it about evenly over 0..1
    let n = 1.0 / (1.0 + libm::expf(-7.4 * fbm(seed ^ TUSSOCK_SALT, x, z, TUSSOCK, 2) as f32));
    smoothstep(0.0, TUSSOCK_EDGE, cover - n)
}

// Scrub gathers in patches this wide, in blocks, and stands in this share of a forest's ground, about.
const SCRUB_PATCH: f64 = 22.0;
const SCRUB_FROM: (f32, f32) = (-0.05, 0.35);
const SCRUB_SALT: u32 = 0x6CA2_9E76;

/// How thick scrub grows at (x, z) in `country`, 0..1: patches in a forest, some of it open, and none elsewhere yet.
pub fn scrub_in(seed: u32, x: f64, z: f64, country: Country) -> f32 {
    if country != Country::Forest {
        return 0.0;
    }
    smoothstep(SCRUB_FROM.0, SCRUB_FROM.1, fbm(seed ^ SCRUB_SALT, x, z, SCRUB_PATCH, 2) as f32)
}

// Tall thickets gather in patches this wide, in blocks, over about this much of a forest.
const TALL_PATCH: f64 = 16.0;
const TALL_FROM: (f32, f32) = (0.22, 0.42);
const TALL_SALT: u32 = 0x6CA2_9E77;
// needs feel check: over stretches this wide, in blocks, patches swell by up to this much of their noise and run together into big ones
const TALL_STRETCH: f64 = 90.0;
const TALL_SWELL: f32 = 0.3;

fn tall_noise(seed: u32, x: f64, z: f64) -> f32 {
    let swell = smoothstep(0.05, 0.35, fbm(seed ^ TALL_SALT.rotate_left(7), x, z, TALL_STRETCH, 2) as f32);
    fbm(seed ^ TALL_SALT, x, z, TALL_PATCH, 2) as f32 + TALL_SWELL * swell
}

/// How thick tall thickets (`generate::thickets`) grow at (x, z) in `biome`, 0..1: patches in forest and jungle, none elsewhere.
pub fn tall_scrub_in(seed: u32, x: f64, z: f64, biome: Option<&str>) -> f32 {
    if !matches!(biome, Some("forest" | "jungle")) {
        return 0.0;
    }
    smoothstep(TALL_FROM.0, TALL_FROM.1, tall_noise(seed, x, z))
}

// needs feel check: the tall patches' noise over which a forest's ground goes to litter, wider than the thickets so it blends out past them, and how far low scrub takes it there
const LITTER_FROM: (f32, f32) = (0.1, 0.34);
const LITTER_UNDER_SCRUB: f32 = 0.45;
// How much of its grass a forest loses where its ground is all litter.
const LITTER_THINS: f32 = 0.7;

/// How far a forest's ground at (x, z) has gone to earth and dead leaves, 0..1: all the way under a thicket, partway under low scrub.
pub fn litter_in(seed: u32, x: f64, z: f64, country: Country) -> f32 {
    if country != Country::Forest {
        return 0.0;
    }
    let under_tall = smoothstep(LITTER_FROM.0, LITTER_FROM.1, tall_noise(seed, x, z));
    under_tall.max(LITTER_UNDER_SCRUB * scrub_in(seed, x, z, country))
}

// needs feel check: how far gone to litter ground is before mud and dead leaves take it, and how far that strays over a few blocks, so it ends in tongues and islands
const FLOOR_FROM: f32 = 0.5;
const FLOOR_RAGGED: f32 = 0.5;
const FLOOR_PATCH: f64 = 5.0;
const FLOOR_SALT: u32 = 0x6CA2_9E79;

/// Whether the ground at (x, z) in `biome` is a forest's floor of mud and dead leaves, with no grass painted on it: under every thicket, and in patches under low scrub.
pub fn forest_floor(seed: u32, x: f64, z: f64, biome: Option<&str>) -> bool {
    if !matches!(biome, Some("forest" | "jungle")) {
        return false;
    }
    let litter = litter_in(seed, x, z, Country::Forest);
    litter > 0.0 && litter + FLOOR_RAGGED * fbm(seed ^ FLOOR_SALT, x, z, FLOOR_PATCH, 2) as f32 > FLOOR_FROM
}

const STATURE_PATCH: f64 = 45.0;
const STATURE_SALT: u32 = 0x6CA2_9E78;

/// How tall scrub and thickets at (x, z) grow against others of their kind, 0.7 to 1.15: patch by patch.
pub(crate) fn scrub_stature(seed: u32, x: f64, z: f64) -> f32 {
    0.7 + 0.45 * smoothstep(-0.3, 0.3, fbm(seed ^ STATURE_SALT, x, z, STATURE_PATCH, 2) as f32)
}

/// `grass_at` with the place read from `source`, for a game that has no chunk at hand, such as a server.
pub fn grass_from(source: &dyn TerrainSource, x: f64, z: f64, shaded: bool) -> Grass {
    let biome = source.biomes().name(source.biome(x, z));
    let place = Place {
        biome,
        shaded,
        temperature: source.temperature(x, z),
        exposure: source.exposure(x, z),
        wet: source.water_closeness(x, z),
    };
    grass_at(source.seed(), x, z, &place)
}

pub(crate) fn smoothstep(from: f32, to: f32, x: f32) -> f32 {
    let t = ((x - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(biome: Option<&str>, temperature: f32) -> Place<'_> {
        Place { biome, shaded: false, temperature, exposure: 0.5, wet: 0.0 }
    }

    fn heights(place: &Place) -> Vec<f32> {
        (0..600).map(|i| grass_at(7, i as f64 * 3.1, i as f64 * 1.7, place).height).collect()
    }

    #[test]
    fn a_meadow_runs_from_lawn_to_long_grass_and_is_mostly_short_to_middling() {
        let meadow = heights(&place(Some("grassland"), 0.6));
        assert!(meadow.iter().all(|h| (HEIGHT.0..=HEIGHT.1).contains(h)));
        let savanna = heights(&place(Some("savanna"), 0.8));
        assert!(savanna.iter().any(|&h| h > 1.5) && savanna.iter().all(|&h| h <= SAVANNA_HEIGHT));
        let long = meadow.iter().filter(|&&h| h > 0.75).count();
        let short = meadow.iter().filter(|&&h| h < 0.35).count();
        assert!(long > 20 && long < meadow.len() / 3, "{long} of {} long", meadow.len());
        assert!(short > 20, "{short} short");
    }

    #[test]
    fn the_cold_and_the_forest_floor_grow_shorter_thinner_grass_than_a_meadow() {
        let mean = |p: &Place| heights(p).iter().sum::<f32>() / 600.0;
        let meadow = place(Some("grassland"), 0.6);
        assert!(mean(&place(Some("tundra"), 0.15)) < mean(&meadow) * 0.5);
        assert!(mean(&place(Some("savanna"), 0.8)) > mean(&meadow));
        let floor = Place { shaded: true, ..meadow };
        assert_eq!(Country::Forest, grass_at(7, 0.0, 0.0, &floor).country);
        assert!(grass_at(7, 0.0, 0.0, &floor).density < grass_at(7, 0.0, 0.0, &meadow).density);
    }

    #[test]
    fn a_forest_floor_keeps_a_real_carpet_that_thins_in_patches() {
        let floor = Place { shaded: true, ..place(Some("forest"), 0.6) };
        let meadow = place(Some("grassland"), 0.6);
        let mean = |p: &Place| (0..2000).map(|i| grass_at(7, i as f64 * 1.3, i as f64 * 0.7, p).density).sum::<f32>() / 2000.0;
        let (forest, open) = (mean(&floor), mean(&meadow));
        assert!(forest > open * 0.4 && forest < open * 0.85, "{forest} against {open}");
        let thin = (0..2000).filter(|&i| grass_at(7, i as f64 * 1.3, i as f64 * 0.7, &floor).density < open * 0.5).count();
        assert!(thin > 100 && thin < 1400, "{thin} thin");
    }

    #[test]
    fn steppe_is_tussocks_with_about_half_its_ground_bare_and_more_cover_in_hollows_and_by_water() {
        let bare = |exposure: f32, wet: f32| {
            let p = Place { exposure, wet, ..place(Some("steppe"), 0.6) };
            (0..2000).filter(|&i| grass_at(7, i as f64 * 1.3, i as f64 * 0.7, &p).density == 0.0).count() as f32 / 2000.0
        };
        let level = bare(0.5, 0.0);
        assert!((0.35..0.65).contains(&level), "{level}");
        assert!(bare(0.1, 0.0) < level - 0.05 && bare(0.5, 1.0) < level - 0.2, "{} {}", bare(0.1, 0.0), bare(0.5, 1.0));
    }

    #[test]
    fn cold_sedge_is_sparse_and_upright_never_a_flat_lawn() {
        for biome in ["taiga", "tundra"] {
            for t in [0.0, 0.15, 0.3] {
                let p = place(Some(biome), t);
                assert!(heights(&p).iter().all(|&h| h >= SEDGE.0), "{biome} {t}");
                assert!(grass_at(7, 3.0, 4.0, &p).density <= 0.3);
            }
        }
    }

    #[test]
    fn scrub_grows_in_patches_of_a_forest_leaving_some_of_it_open_and_nowhere_else() {
        let thickness: Vec<f32> = (0..2000).map(|i| scrub_in(7, i as f64 * 1.3, i as f64 * 0.7, Country::Forest)).collect();
        let open = thickness.iter().filter(|&&t| t == 0.0).count();
        let thick = thickness.iter().filter(|&&t| t > 0.8).count();
        assert!(open > 300 && open < 1700, "{open} open");
        assert!(thick > 50, "{thick} thick");
        assert_eq!(0.0, scrub_in(7, 3.0, 4.0, Country::Meadow));
        let tall = (0..2000).filter(|&i| tall_scrub_in(7, i as f64 * 1.3, i as f64 * 0.7, Some("forest")) > 0.5).count();
        assert!(tall > 40 && tall < 700, "{tall} in tall patches");
        assert_eq!(0.0, tall_scrub_in(7, 3.0, 4.0, Some("grassland")));
        // the ground under every thicket is litter, and none is outside the forest
        for i in 0..2000 {
            let (x, z) = (i as f64 * 1.3, i as f64 * 0.7);
            assert!(litter_in(7, x, z, Country::Forest) >= tall_scrub_in(7, x, z, Some("forest")));
            assert_eq!(0.0, litter_in(7, x, z, Country::Meadow));
            assert!(tall_scrub_in(7, x, z, Some("forest")) < 0.9 || forest_floor(7, x, z, Some("forest")), "grass under a thicket's heart at {x} {z}");
            assert!(!forest_floor(7, x, z, Some("grassland")));
        }
    }

    #[test]
    fn the_same_place_gives_the_same_grass_and_another_seed_other_grass() {
        let p = place(Some("grassland"), 0.6);
        assert_eq!(grass_at(7, 120.0, -40.0, &p), grass_at(7, 120.0, -40.0, &p));
        let differs = (0..50).any(|i| grass_at(7, i as f64 * 5.0, 0.0, &p) != grass_at(8, i as f64 * 5.0, 0.0, &p));
        assert!(differs);
    }
}
