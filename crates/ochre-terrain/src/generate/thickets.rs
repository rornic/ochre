//! Tall thickets: patches of a forest packed with stemmed understory plants from head height to 12 blocks tall, a pure function of seed and place like trees.

use crate::generate::trees::TreeGround;
use crate::grass::{scrub_stature, tall_scrub_in};
use bevy::math::{I64Vec2, Vec2, Vec3};
use ochre_base::terrain_source::TerrainSource;

// One plant may stand in each cell of this many blocks, at a hashed column in it, so a patch's heart is packed and its plants grow into each other.
const CELL: i64 = 2;
// needs feel check: how tall plants in a patch's heart stand, in blocks: short, middling and tall ones mixed, each with the share of plants up to it, the share of that height one at the edge stands, and how far round its foot its stems lean out.
const HEIGHTS: [(f32, (f32, f32)); 3] = [(0.3, (2.0, 4.2)), (0.6, (4.5, 7.5)), (1.0, (8.0, 12.0))];
const TALLEST: f32 = HEIGHTS[2].1 .1;
const EDGE: f32 = 0.5;
// The patch strength a plant needs to stand, and how packed its cells are at the heart.
const INSIDE: f32 = 0.4;
const FULL: f32 = 1.4;
const RADIUS: (f32, f32) = (1.0, 1.6);
// needs feel check: the kinds of leaf scrub mixes, against the grass's tint, each with the share of plants up to it: mid green, yellow olive, deep blue green, pale new growth, and a few turning russet
const TINTS: [(f32, Vec3); 5] = [
    (0.34, Vec3::new(0.9, 1.0, 0.78)),
    (0.58, Vec3::new(2.0, 1.1, 0.4)),
    (0.78, Vec3::new(0.5, 0.72, 1.7)),
    (0.93, Vec3::new(1.9, 1.55, 0.9)),
    (1.0, Vec3::new(3.6, 0.85, 0.6)),
];
const TINT_WANDER: f32 = 0.14;
const HUE_WANDER: f32 = 0.1;
// How far each branch strays from its plant's colour, yellower or bluer.
const SPRAY_HUE: f32 = 0.12;
const SALT: u32 = 8000;

/// One plant of a thicket: the middle of its foot's column at the ground's height, how tall, how far its stems lean out, and its tint over the grass's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Thicket {
    pub base: Vec3,
    pub height: f32,
    pub radius: f32,
    pub tint: Vec3,
    /// A hashed 0..1, so coarser meshes can keep the same few of a patch's thickets.
    pub rank: f32,
}

/// The widest cells that draw thickets; past them one is a few pixels, and they go with the ground.
pub const THICKET_MAX_CELL: i64 = 4;

/// Whether a mesh of `cell`-block cells draws `thicket`: all at full detail, then fewer, with longer sprays, to keep each LOD level within 10%.
pub fn drawn_at(thicket: &Thicket, cell: i64) -> bool {
    match cell {
        1 => true,
        2 => thicket.rank < 0.12,
        c if c <= THICKET_MAX_CELL => thicket.rank < 0.06,
        _ => false,
    }
}

/// The farthest a thicket's leaves reach from its stem's column, in blocks.
pub const THICKET_REACH: i64 = 4;

fn hash(x: i64, z: i64, salt: u32) -> f32 {
    let h = (x as u32).wrapping_mul(0x9E37_79B1) ^ (z as u32).wrapping_mul(0x85EB_CA77) ^ (SALT + salt).wrapping_mul(0xC2B2_AE3D);
    let h = (h ^ (h >> 15)).wrapping_mul(0x2C1B_3C6D);
    (h ^ (h >> 13)) as f32 / u32::MAX as f32
}

/// The thickets whose stems stand in columns `min..max` (x and z, max exclusive).
pub fn thickets_near(noise: &dyn TerrainSource, ground: &mut impl TreeGround, min: I64Vec2, max: I64Vec2) -> Vec<Thicket> {
    let (first, last) = (min.div_euclid(I64Vec2::splat(CELL)), (max - 1).div_euclid(I64Vec2::splat(CELL)));
    let mut found = Vec::new();
    for cz in first.y..=last.y {
        for cx in first.x..=last.x {
            let (x, z) = (cx * CELL + (hash(cx, cz, 0) * CELL as f32) as i64, cz * CELL + (hash(cx, cz, 1) * CELL as f32) as i64);
            if x < min.x || x >= max.x || z < min.y || z >= max.y {
                continue;
            }
            if let Some(thicket) = thicket_at(noise, ground, x, z) {
                found.push(thicket);
            }
        }
    }
    found
}

/// The colour of leaf a plant of scrub picked by `pick`, 0..1, has against the grass's tint.
pub(crate) fn leaf_tint(pick: f32) -> Vec3 {
    TINTS.into_iter().find(|t| pick <= t.0).unwrap_or(TINTS[0]).1
}

fn thicket_at(noise: &dyn TerrainSource, ground: &mut impl TreeGround, x: i64, z: i64) -> Option<Thicket> {
    let biome = noise.biomes().name(ground.biome(x, z));
    let patch = tall_scrub_in(noise.seed(), x as f64, z as f64, biome);
    // only well inside a patch, packed to its heart, so none stands alone as a column at its edge
    if patch < INSIDE || hash(x, z, 2) >= (patch - INSIDE) / (1.0 - INSIDE) * FULL || ground.wet(x, z) || ground.rocky(x, z) {
        return None;
    }
    // shorter toward a patch's edge, so a patch rises to its heart as a mound of plants
    let pick = hash(x, z, 3);
    let (_, (low, high)) = HEIGHTS.into_iter().find(|h| pick <= h.0).unwrap_or(HEIGHTS[2]);
    let height = (low + (high - low) * hash(x, z, 7)) * (EDGE + (1.0 - EDGE) * patch) * scrub_stature(noise.seed(), x as f64, z as f64);
    let hue = (hash(x, z, 8) - 0.5) * 2.0 * HUE_WANDER;
    Some(Thicket {
        base: Vec3::new(x as f32 + 0.5, ground.height(x, z) as f32, z as f32 + 0.5),
        height: height.min(TALLEST),
        radius: RADIUS.0 + (RADIUS.1 - RADIUS.0) * hash(x, z, 4),
        tint: leaf_tint(hash(x, z, 9)) * Vec3::new(1.0 + hue, 1.0, 1.0 - hue) * (1.0 + (hash(x, z, 5) - 0.5) * 2.0 * TINT_WANDER),
        rank: hash(x, z, 6),
    })
}

/// One leafy branch of a thicket, drawn as a painted card rooted on its stem: its foot, the way and how far it runs, half its width across, the way it's lit from, its shade and colour over its plant's, and which of the two branches it is painted as.
#[derive(Clone, Copy, Debug)]
pub struct Spray {
    pub foot: Vec3,
    pub along: Vec3,
    pub across: Vec3,
    pub shading: Vec3,
    pub shade: Vec3,
    pub wide: bool,
}

/// One stem of a thicket's plant: its foot, how far its top leans off it (bowing as height squared), how tall and how thick, in world blocks.
#[derive(Clone, Copy, Debug)]
pub struct ThicketStem {
    pub foot: Vec3,
    pub lean: Vec2,
    pub height: f32,
    pub radius: f32,
}

// A plant's stems: how many, how far apart at its foot, how high they reach as shares of its height, and how thick, the shortest's first.
const STEMS: (usize, usize) = (3, 4);
const FOOT_SPREAD: f32 = 0.35;
const STEM_TOP: (f32, f32) = (0.6, 0.9);
const STEM_RADIUS: (f32, f32) = (0.025, 0.075);
// Branches from this share up a stem, the least on a short plant, this far apart along it as a share of their length, and how long on the shortest plant and the tallest.
const LEAVES_FROM: (f32, f32) = (0.12, 0.35);
const SPRAY_STEP: f32 = 0.28;
const SPRAY_LENGTH: (f32, f32) = (1.1, 2.1);
// A branch rises this much for each block out low on the stem and near its top, is drawn this much shorter toward it, and as wide as this share of its length.
const RISE: (f32, f32) = (0.45, 1.6);
const TOP_SHORTER: f32 = 0.3;
const HALF_WIDTH: f32 = 0.5;
// A branch turns this far either way about its own length, in radians, off lying flat to the light, so a plant shows leaves from every side.
const ROLL: f32 = 1.1;
// Lighting leans this much up, and branches darken to this at the foot, straying this much.
const LIGHT_UP: f32 = 0.35;
const FOOT_SHADE: f32 = 0.6;
const SHADE_WANDER: f32 = 0.08;
// Each branch stands this many radians round the stem from the one below, as leaves spiral.
const SPIRAL: f32 = 2.399_963;
// Coarser cells draw no stems: branches stand round the plant's middle, one every so many blocks up, each this long.
const COARSE_STEP: f32 = 1.6;
const COARSE_LENGTH: f32 = 3.2;

impl Thicket {
    fn h(&self, a: i64, b: i64, salt: u32) -> f32 {
        hash(self.base.x.floor() as i64 * 7 + a, self.base.z.floor() as i64 * 13 + b, salt)
    }

    // 0 for the shortest plant to 1 for the tallest.
    fn size(&self) -> f32 {
        ((self.height - 2.0) / (TALLEST - 2.0)).clamp(0.0, 1.0)
    }

    /// Its stems: thin, bowing out from its foot like a vase, the leaves held up along their upper part.
    pub fn stems(&self) -> Vec<ThicketStem> {
        let count = STEMS.0 + (self.h(0, 0, 20) * (STEMS.1 - STEMS.0 + 1) as f32) as usize;
        let turn = self.h(0, 0, 21) * std::f32::consts::TAU;
        (0..count.min(STEMS.1))
            .map(|k| {
                let h = |salt: u32| self.h(k as i64, 0, salt);
                let (sin, cos) = libm::sincosf(turn + (k as f32 + (h(22) - 0.5) * 0.7) * std::f32::consts::TAU / count as f32);
                let out = Vec2::new(cos, sin);
                ThicketStem {
                    foot: self.base + Vec3::new(out.x, 0.0, out.y) * FOOT_SPREAD * h(23),
                    lean: out * self.radius * (0.6 + 0.4 * h(24)),
                    height: self.height * (STEM_TOP.0 + (STEM_TOP.1 - STEM_TOP.0) * h(25)),
                    radius: STEM_RADIUS.0 + (STEM_RADIUS.1 - STEM_RADIUS.0) * self.size() * (0.6 + 0.4 * h(26)),
                }
            })
            .collect()
    }

    // The branch from `foot`, `up` of the way up the plant, held out `out` and rising `rise` for each block out.
    fn spray(&self, foot: Vec3, out: Vec3, rise: f32, length: f32, salt: (i64, i64)) -> Spray {
        let h = |s: u32| self.h(salt.0, salt.1, s);
        let up = ((foot.y - self.base.y) / self.height).clamp(0.0, 1.0);
        let along = (out + Vec3::Y * rise).normalize();
        let flat = along.cross(Vec3::Y).normalize_or(Vec3::X);
        let (sin, cos) = libm::sincosf((h(12) - 0.5) * 2.0 * ROLL);
        // flipped on half of them, so two of a kind don't match
        let side = if h(13) < 0.5 { -1.0 } else { 1.0 };
        let hue = (h(19) - 0.5) * 2.0 * SPRAY_HUE;
        Spray {
            foot,
            along: along * length,
            across: (flat * cos + along.cross(flat) * sin) * (side * HALF_WIDTH * length * (0.85 + 0.3 * h(14))),
            shading: (out + Vec3::Y * (0.2 + 0.8 * up * up + LIGHT_UP)).normalize(),
            shade: Vec3::new(1.0 + hue, 1.0, 1.0 - hue) * (FOOT_SHADE + (1.0 - FOOT_SHADE) * up + (h(18) - 0.5) * 2.0 * SHADE_WANDER),
            wide: h(15) < 0.5,
        }
    }

    /// Its leafy branches, for cells `detail` blocks wide (1 at full detail).
    pub fn sprays(&self, detail: f32) -> Vec<Spray> {
        let round = |turn: f32| {
            let (sin, cos) = libm::sincosf(turn);
            Vec3::new(cos, 0.0, sin)
        };
        let mut sprays = Vec::new();
        if detail > 1.0 {
            let count = ((self.height / COARSE_STEP) as usize).max(2);
            for k in 0..count {
                let t = k as f32 / count as f32;
                let out = round(k as f32 * SPIRAL + self.h(0, 1, 10) * std::f32::consts::TAU);
                sprays.push(self.spray(self.base + Vec3::Y * (self.height - 0.8 * COARSE_LENGTH).max(0.0) * t, out, RISE.1, COARSE_LENGTH * detail.sqrt() / 2.0_f32.sqrt(), (k as i64, 1)));
            }
            return sprays;
        }
        let length = SPRAY_LENGTH.0 + (SPRAY_LENGTH.1 - SPRAY_LENGTH.0) * self.size();
        for (k, stem) in self.stems().into_iter().enumerate() {
            // each stem's own, or a plant's leaves all start at one height and its stems look sawn off there
            let from = LEAVES_FROM.0 + (LEAVES_FROM.1 - LEAVES_FROM.0) * self.size() * self.h(k as i64, 2, 10);
            let count = ((stem.height * (1.0 - from) / (length * SPRAY_STEP)).round() as usize).max(2);
            let turn = self.h(k as i64, 2, 11) * std::f32::consts::TAU;
            for j in 0..=count {
                let t = from + (1.0 - from) * j as f32 / count as f32;
                let foot = stem.foot + Vec3::new(stem.lean.x, 0.0, stem.lean.y) * t * t + Vec3::Y * stem.height * t;
                let salt = (k as i64 * 31 + j as i64, 5);
                // the last stands on the stem's tip and carries it on up
                let rise = if j == count { 2.0 * RISE.1 } else { RISE.0 + (RISE.1 - RISE.0) * t * t };
                let long = length * (1.0 - TOP_SHORTER * t) * (0.8 + 0.4 * self.h(salt.0, salt.1, 17));
                sprays.push(self.spray(foot, round(turn + j as f32 * SPIRAL), rise, long, salt));
            }
        }
        sprays
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plants_branches_grow_from_its_stems_up_its_height_and_all_stay_within_its_reach() {
        for seed in 0..60 {
            let height = [2.0, 6.0, TALLEST][seed % 3];
            let thicket = Thicket { base: Vec3::new(10.5 + seed as f32 * 2.0, 60.0, -3.5), height, radius: RADIUS.1, tint: Vec3::ONE, rank: 0.3 };
            let (stems, sprays) = (thicket.stems(), thicket.sprays(1.0));
            assert!((STEMS.0..=STEMS.1).contains(&stems.len()), "{}", stems.len());
            assert!(stems.iter().all(|s| s.height < thicket.height && s.radius > 0.0));
            let high = sprays.iter().map(|s| s.foot.y + s.along.y - 60.0).fold(f32::MIN, f32::max);
            assert!(high >= height * 0.75 && high <= height + 2.0, "a plant {height} tall has leaves to {high}");
            let across = |at: Vec3| Vec2::new(at.x - thicket.base.x, at.z - thicket.base.z).length();
            for spray in &sprays {
                let tip = spray.foot + spray.along;
                assert!([tip + spray.across, tip - spray.across].into_iter().all(|at| across(at) <= THICKET_REACH as f32), "a branch reaches {}", across(tip + spray.across));
                let on_stem = stems.iter().any(|s| {
                    let t = (spray.foot.y - s.foot.y) / s.height;
                    (s.foot + Vec3::new(s.lean.x * t * t, s.height * t, s.lean.y * t * t)).distance(spray.foot) < 1e-3
                });
                assert!(on_stem, "a branch hangs in the air at {}", spray.foot);
                assert!(spray.along.dot(spray.across).abs() < 1e-3);
            }
            assert!(thicket.sprays(2.0).len() < sprays.len());
        }
    }
}
