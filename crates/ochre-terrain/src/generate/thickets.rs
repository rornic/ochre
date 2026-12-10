//! Tall thickets: leafy understory 7 to 12 blocks tall in patches of a forest, a pure function of seed and place like trees.

use crate::generate::trees::TreeGround;
use crate::grass::tall_scrub_in;
use bevy::math::{I64Vec2, Vec3};
use ochre_base::terrain_source::TerrainSource;

// One thicket may stand in each cell of this many blocks, at a hashed column in it.
const CELL: i64 = 4;
// How tall a thicket stands, in blocks, and how wide round its stem its leaves spread.
const HEIGHT: (f32, f32) = (7.0, 12.0);
const RADIUS: (f32, f32) = (1.5, 2.2);
// needs feel check: a thicket's leaves against the grass's tint, younger and lighter than a crown's
const TINT: Vec3 = Vec3::new(0.9, 1.0, 0.78);
const TINT_WANDER: f32 = 0.1;
const SALT: u32 = 8000;

/// A thicket's placement: the middle of its stem's column at the ground's height, how tall, how wide, and its tint over the grass's.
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
        2 => thicket.rank < 0.32,
        c if c <= THICKET_MAX_CELL => thicket.rank < 0.18,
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
    if hash(x, z, 2) >= tall_scrub_in(noise.seed(), x as f64, z as f64, biome) || ground.wet(x, z) || ground.rocky(x, z) {
        return None;
    }
    let height = HEIGHT.0 + (HEIGHT.1 - HEIGHT.0) * hash(x, z, 3);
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

// Leaves from this far up the stem; at full detail cards this far apart in blocks over the surface, as wide as a near crown's.
const FIRST: f32 = 1.0;
const SPACING: f32 = 1.5;
const CARD_SIZE: (f32, f32) = (2.0, 2.7);
// Its outline is a vase: this share of the radius at the foot, full from this far up, drawn in over the top this share of its height.
const FOOT: f32 = 0.45;
const FULL_AT: f32 = 0.55;
const CROWN: f32 = 0.3;
// Each card's radius strays this much either way so the outline is lumpy, and its centre sits this share of it out.
const LUMP: f32 = 0.18;
const SIT: f32 = 0.78;
// Facing strays this much off the surface's, lighting leans this much up, and cards darken to this at the foot, straying this much.
const STRAY: f32 = 0.45;
const LIGHT_UP: f32 = 0.35;
const FOOT_SHADE: f32 = 0.62;
const SHADE_WANDER: f32 = 0.08;
// The core: crossed cards this dark up the stem, so no gap between the outer cards shows the far side.
const CORE_SHADE: f32 = 0.5;
// Coarser cells: two rows of two and then one, as the far trees' crowns have fewer cards, tipped up this much.
const TIP_UP: f32 = 0.2;

impl Thicket {
    // Its radius `up` (0 at the first leaves, 1 at the top) of the way up, before lumps.
    fn width_at(&self, up: f32) -> f32 {
        let rise = (up / FULL_AT).min(1.0);
        let rise = FOOT + (1.0 - FOOT) * rise * (2.0 - rise);
        let over = ((up - (1.0 - CROWN)) / CROWN).max(0.0);
        self.radius * rise * libm::sqrtf((1.0 - over * over).max(0.15))
    }

    /// Its leaf cards for cells `detail` blocks wide (1 at full detail), none narrower than `least`.
    pub fn cards(&self, detail: f32, least: f32) -> Vec<ThicketCard> {
        let (x, z) = (self.base.x.floor() as i64, self.base.z.floor() as i64);
        let span = self.height - 1.0 - FIRST;
        let mut cards = Vec::new();
        if detail <= 1.0 {
            let bands = ((span / SPACING).round() as usize).max(2);
            for band in 0..=bands {
                let up = band as f32 / bands as f32;
                let ring = self.width_at(up);
                let round = ((std::f32::consts::TAU * ring / SPACING).round() as usize).max(3);
                let turn = hash(x + band as i64, z, 10) * std::f32::consts::TAU;
                for k in 0..round {
                    let h = |salt: u32| hash(x + k as i64 * 31, z + band as i64 * 17, salt);
                    let angle = turn + (k as f32 + (h(12) - 0.5) * 0.6) * std::f32::consts::TAU / round as f32;
                    let (sin, cos) = libm::sincosf(angle);
                    let out = Vec3::new(cos, 0.0, sin);
                    let lift = (h(13) - 0.5) * SPACING * 0.6;
                    let up_at = (up + lift / span).clamp(0.0, 1.0);
                    // the surface's facing: out round the stem, more up toward the top as it rounds over
                    let surface = (out + Vec3::Y * (up_at - 0.4).max(0.0) * 1.6).normalize();
                    let stray = (Vec3::new(h(14), h(15), h(16)) - 0.5) * 2.0 * STRAY;
                    cards.push(ThicketCard {
                        centre: self.base + out * self.width_at(up_at) * SIT * (1.0 + (h(17) - 0.5) * 2.0 * LUMP) + Vec3::Y * (FIRST + span * up_at),
                        facing: (surface + stray).normalize(),
                        shading: (surface + Vec3::Y * LIGHT_UP).normalize(),
                        size: (CARD_SIZE.0 + (CARD_SIZE.1 - CARD_SIZE.0) * h(11)).max(least),
                        shade: FOOT_SHADE + (1.0 - FOOT_SHADE) * up_at + (h(18) - 0.5) * 2.0 * SHADE_WANDER,
                    });
                }
            }
            // the core, crossed so it fills from every side, lit from above so it reads as shadow, not a sheet
            let core = (self.height * 0.45).ceil() as usize;
            for k in 0..core {
                let up = (k as f32 + 0.5) / core as f32;
                let (sin, cos) = libm::sincosf(hash(x, z + k as i64, 19) * std::f32::consts::TAU);
                cards.push(ThicketCard {
                    centre: self.base + Vec3::Y * (FIRST + span * up),
                    facing: Vec3::new(cos, 0.0, sin),
                    shading: Vec3::Y,
                    size: (self.width_at(up) * 1.4).max(least),
                    shade: CORE_SHADE,
                });
            }
        } else {
            let (ups, round): (Vec<f32>, usize) = if detail < 4.0 { (vec![0.3, 0.75], 2) } else { (vec![0.5], 2) };
            for (layer, up) in ups.into_iter().enumerate() {
                let turn = hash(x + layer as i64, z, 10) * std::f32::consts::TAU;
                for k in 0..round {
                    let (sin, cos) = libm::sincosf(turn + k as f32 * std::f32::consts::TAU / round as f32);
                    let out = Vec3::new(cos, 0.0, sin);
                    cards.push(ThicketCard {
                        centre: self.base + out * self.width_at(up) * 0.5 + Vec3::Y * (FIRST + span * up),
                        facing: (out + Vec3::Y * TIP_UP).normalize(),
                        shading: (out + Vec3::Y * LIGHT_UP).normalize(),
                        size: (CARD_SIZE.1 * 1.2).max(least),
                        shade: FOOT_SHADE + (1.0 - FOOT_SHADE) * up,
                    });
                }
            }
        }
        // a cap facing up, so the top isn't open from a hill
        cards.push(ThicketCard {
            centre: self.base + Vec3::Y * (self.height - 0.8),
            facing: Vec3::new(0.3, 1.0, 0.2).normalize(),
            shading: Vec3::Y,
            size: (CARD_SIZE.1 * 0.8).max(least),
            shade: 1.0,
        });
        cards
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::math::Vec2;

    #[test]
    fn a_thickets_cards_fill_its_height_and_stay_within_its_reach() {
        let thicket = Thicket { base: Vec3::new(10.5, 60.0, -3.5), height: 11.0, radius: 2.2, tint: TINT, rank: 0.3 };
        let cards = thicket.cards(1.0, 0.0);
        assert!(cards.len() >= 16, "{}", cards.len());
        let (low, high) = cards.iter().fold((f32::MAX, f32::MIN), |(l, h), c| (l.min(c.centre.y), h.max(c.centre.y)));
        assert!(low - 60.0 <= FIRST + 1e-4 && high - 60.0 >= thicket.height - 1.0, "{low} {high}");
        for card in &cards {
            let across = Vec2::new(card.centre.x - thicket.base.x, card.centre.z - thicket.base.z).length() + card.size * 0.5 * 1.3;
            assert!(across <= THICKET_REACH as f32, "{across}");
        }
        assert!(thicket.cards(4.0, 6.0).len() < cards.len());
    }
}
