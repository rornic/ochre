//! Tall thickets: patches of a forest packed with stemmed understory plants up to 7 to 12 blocks tall, a pure function of seed and place like trees.

use crate::generate::trees::TreeGround;
use crate::grass::tall_scrub_in;
use bevy::math::{I64Vec2, Vec2, Vec3};
use ochre_base::terrain_source::TerrainSource;

// One plant may stand in each cell of this many blocks, at a hashed column in it, so a patch's heart is packed and its plants grow into each other.
const CELL: i64 = 2;
// How tall a plant in a patch's heart stands, in blocks, the share of that one at its edge stands, and how far round its foot its stems lean out.
const HEIGHT: (f32, f32) = (7.0, 12.0);
const EDGE: f32 = 0.5;
// The patch strength a plant needs to stand, and how packed its cells are at the heart.
const INSIDE: f32 = 0.4;
const FULL: f32 = 1.4;
const RADIUS: (f32, f32) = (1.0, 1.6);
// needs feel check: a thicket's leaves against the grass's tint, younger and lighter than a crown's
const TINT: Vec3 = Vec3::new(0.9, 1.0, 0.78);
const TINT_WANDER: f32 = 0.1;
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

/// Whether a mesh of `cell`-block cells draws `thicket`: all at full detail, then fewer, with wider cards, to keep each LOD level within 10%.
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

fn thicket_at(noise: &dyn TerrainSource, ground: &mut impl TreeGround, x: i64, z: i64) -> Option<Thicket> {
    let biome = noise.biomes().name(ground.biome(x, z));
    let patch = tall_scrub_in(noise.seed(), x as f64, z as f64, biome);
    // only well inside a patch, packed to its heart, so none stands alone as a column at its edge
    if patch < INSIDE || hash(x, z, 2) >= (patch - INSIDE) / (1.0 - INSIDE) * FULL || ground.wet(x, z) || ground.rocky(x, z) {
        return None;
    }
    // shorter toward a patch's edge, so a patch rises to its heart as a mound of plants
    let height = (HEIGHT.0 + (HEIGHT.1 - HEIGHT.0) * hash(x, z, 3)) * (EDGE + (1.0 - EDGE) * patch);
    Some(Thicket {
        base: Vec3::new(x as f32 + 0.5, ground.height(x, z) as f32, z as f32 + 0.5),
        height,
        radius: RADIUS.0 + (RADIUS.1 - RADIUS.0) * hash(x, z, 4),
        tint: TINT * (1.0 + (hash(x, z, 5) - 0.5) * 2.0 * TINT_WANDER),
        rank: hash(x, z, 6),
    })
}

/// One leaf card of a thicket: its middle, the way it faces, the way it's lit from, its width across in world blocks, and how dark it is.
#[derive(Clone, Copy, Debug)]
pub struct ThicketCard {
    pub centre: Vec3,
    pub facing: Vec3,
    pub shading: Vec3,
    pub size: f32,
    pub shade: f32,
}

/// One stem of a thicket's plant: its foot, how far its top leans off it (bowing as height squared), how tall and how thick, in world blocks.
#[derive(Clone, Copy, Debug)]
pub struct ThicketStem {
    pub foot: Vec3,
    pub lean: Vec2,
    pub height: f32,
    pub radius: f32,
}

// A plant's stems: how many, how far apart at its foot, how high they reach as shares of its height, and how thick.
const STEMS: (usize, usize) = (3, 4);
const FOOT_SPREAD: f32 = 0.3;
const STEM_TOP: (f32, f32) = (0.6, 0.85);
const STEM_RADIUS: (f32, f32) = (0.045, 0.08);
// Leaves from this share up a stem, a clump of cards this far apart along it, standing out this far, as wide as these, and how many crown the top.
const LEAVES_FROM: f32 = 0.4;
const CLUMP_STEP: f32 = 1.5;
const CLUMP_OUT: (f32, f32) = (0.2, 0.55);
const CARD_SIZE: (f32, f32) = (1.7, 2.3);
const CROWN: usize = 3;
// Facing strays this much off out-and-up, lighting leans this much up, and cards darken to this at the foot, straying this much.
const STRAY: f32 = 0.5;
const LIGHT_UP: f32 = 0.35;
const FOOT_SHADE: f32 = 0.6;
const SHADE_WANDER: f32 = 0.08;
// Coarser cells: a couple of wide cards at these shares up, tipped up this much, as wide as this many radii.
const COARSE_UPS: [f32; 2] = [0.35, 0.75];
const TIP_UP: f32 = 0.2;
const COARSE_SIZE: f32 = 2.6;

impl Thicket {
    fn h(&self, a: i64, b: i64, salt: u32) -> f32 {
        hash(self.base.x.floor() as i64 * 7 + a, self.base.z.floor() as i64 * 13 + b, salt)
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
                    radius: STEM_RADIUS.0 + (STEM_RADIUS.1 - STEM_RADIUS.0) * h(26),
                }
            })
            .collect()
    }

    /// Its leaf cards for cells `detail` blocks wide (1 at full detail), none narrower than `least`.
    pub fn cards(&self, detail: f32, least: f32) -> Vec<ThicketCard> {
        let mut cards = Vec::new();
        let card = |centre: Vec3, out: Vec3, up: f32, size: f32, salt: (i64, i64)| {
            let h = |s: u32| self.h(salt.0, salt.1, s);
            let surface = (out + Vec3::Y * (0.2 + 0.8 * up * up)).normalize();
            let stray = (Vec3::new(h(14), h(15), h(16)) - 0.5) * 2.0 * STRAY;
            ThicketCard {
                centre,
                facing: (surface + stray).normalize(),
                shading: (surface + Vec3::Y * LIGHT_UP).normalize(),
                size: size.max(least),
                shade: FOOT_SHADE + (1.0 - FOOT_SHADE) * up + (h(18) - 0.5) * 2.0 * SHADE_WANDER,
            }
        };
        if detail > 1.0 {
            for (layer, up) in COARSE_UPS.into_iter().enumerate() {
                let (sin, cos) = libm::sincosf(self.h(layer as i64, 1, 10) * std::f32::consts::TAU);
                let out = Vec3::new(cos, 0.0, sin);
                let mut c = card(self.base + out * self.radius * 0.4 + Vec3::Y * self.height * up, out, up, self.radius * COARSE_SIZE, (layer as i64, 1));
                c.facing = (out + Vec3::Y * TIP_UP).normalize();
                cards.push(c);
            }
            return cards;
        }
        for (k, stem) in self.stems().into_iter().enumerate() {
            let clumps = ((stem.height * (1.0 - LEAVES_FROM) / CLUMP_STEP).round() as usize).max(1);
            for j in 0..=clumps {
                let t = LEAVES_FROM + (1.0 - LEAVES_FROM) * j as f32 / clumps as f32;
                let h = |s: u32| self.h(k as i64 * 31 + j as i64, 5, s);
                let on = stem.foot + Vec3::new(stem.lean.x, 0.0, stem.lean.y) * t * t + Vec3::Y * stem.height * t;
                let (sin, cos) = libm::sincosf((h(12) - 0.5) * 2.4 + stem.lean.y.atan2(stem.lean.x));
                let out = Vec3::new(cos, 0.0, sin);
                let reach = CLUMP_OUT.0 + (CLUMP_OUT.1 - CLUMP_OUT.0) * h(13);
                let up = (on.y - self.base.y) / self.height;
                cards.push(card(on + out * reach, out, up, CARD_SIZE.0 + (CARD_SIZE.1 - CARD_SIZE.0) * h(11), (k as i64 * 31 + j as i64, 5)));
            }
        }
        // a crown over the stems' tops, so the plant ends in leaves and not in bare tips
        for k in 0..CROWN {
            let h = |s: u32| self.h(k as i64, 9, s);
            let (sin, cos) = libm::sincosf(h(12) * std::f32::consts::TAU);
            let out = Vec3::new(cos, 0.0, sin);
            let centre = self.base + out * self.radius * (0.3 + 0.4 * h(13)) + Vec3::Y * (self.height - 0.4 - 0.8 * h(17));
            cards.push(card(centre, out, 1.0, CARD_SIZE.1, (k as i64, 9)));
        }
        cards
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plants_stems_hold_its_leaves_up_its_height_and_all_stay_within_its_reach() {
        for seed in 0..40 {
            let thicket = Thicket { base: Vec3::new(10.5 + seed as f32 * 2.0, 60.0, -3.5), height: 12.0, radius: RADIUS.1, tint: TINT, rank: 0.3 };
            let (stems, cards) = (thicket.stems(), thicket.cards(1.0, 0.0));
            assert!((STEMS.0..=STEMS.1).contains(&stems.len()), "{}", stems.len());
            assert!(stems.iter().all(|s| s.height < thicket.height && s.radius > 0.0));
            let high = cards.iter().map(|c| c.centre.y - 60.0).fold(f32::MIN, f32::max);
            assert!(high >= thicket.height - 1.5, "the leaves stop at {high}");
            let across = |at: Vec3, by: f32| Vec2::new(at.x - thicket.base.x, at.z - thicket.base.z).length() + by;
            for card in &cards {
                assert!(across(card.centre, card.size * 0.5 * 1.3) <= THICKET_REACH as f32, "a card reaches {}", across(card.centre, card.size * 0.65));
            }
            for stem in &stems {
                assert!(across(stem.foot + Vec3::new(stem.lean.x, 0.0, stem.lean.y), stem.radius) <= THICKET_REACH as f32);
            }
            assert!(thicket.cards(4.0, 6.0).len() < cards.len());
        }
    }
}
