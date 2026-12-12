use super::buffers::{GrassTint, MeshBuffers};
use super::mesh::{between, hash01, push_clump, push_spine, Tuft};
use super::source::BlockSource;
use crate::chunk::ChunkData;
use crate::floor::Floor;
use crate::generate::light::{SkyLight, MAX_LIGHT};
use crate::generate::thickets::leaf_tint;
use crate::grass::{grass_at, scrub_in, scrub_stature, smoothstep, tall_scrub_in, Country, Cover, Place};
use bevy::math::{IVec3, Vec2, Vec3};
use bevy::render::mesh::Mesh;
use ochre_base::block::{BlockType, Face};
use ochre_base::noise::fbm;
use ochre_base::terrain_source::TerrainSource;
use std::ops::Deref;

/// What a chunk's carpet stands on, kept from meshing the chunk so the carpet can be built when the camera comes near.
pub struct CarpetGround {
    origin: IVec3,
    columns: Vec<Column>,
}

struct Column {
    // the air cell over the ground, local to the chunk
    cell: IVec3,
    cover: Cover,
    lit: f32,
    shade: f32,
    // the sculpted ground's height at the 3 by 3 points from -0.5 to 0.5 across the block, x outer, see `surface`
    heights: [f32; 9],
}

// Each clump carries the distance, in steps of `FADE_STEP` blocks, at which it shrinks into its roots (`foliage.wesl`).
const FADE_STEP: f32 = 80.0 / 63.0;
// The fades the clumps of a meadow are dropped over, so it thins by a hash from full at 40 blocks to none at 80.
const MAIN_FADE: (u32, u32) = (32, 63);
// And the lawn's further clumps, which thicken short grass near the camera.
const LAWN_FADE: (u32, u32) = (6, 24);
// Flowers and ferns stand out longest, as the patches of colour and the floor's texture.
const ACCENT_FADE: (u32, u32) = (50, 63);
/// How far from the camera the carpet reaches, in blocks: its last clump's fade.
pub const CARPET_REACH: f32 = MAIN_FADE.1 as f32 * FADE_STEP;

// Scrub: the most bushes a block holds in a thicket's heart, a bush's height from knee-high to over the head and how much likelier a low one is, how much taller in a thicket, and its half width and lean as shares of its height.
const SCRUB_MOST: f32 = 0.2;
const SCRUB_HEIGHT: (f32, f32) = (0.5, 2.7);
const SCRUB_LOW: f32 = 1.4;
const THICKET: (f32, f32) = (0.75, 1.0);
const THICKET_RISE: f32 = 0.8;
const SCRUB_HALF_WIDTH: (f32, f32) = (0.4, 0.55);
const SCRUB_LEAN: f32 = 0.35;
// Bushes over this tall stand in three segments, others in two, so they bend round a body as a stem does.
const SCRUB_TALL: f32 = 1.6;
// needs feel check: how bright a bush's leaves, of the thickets' kinds, are against theirs, and how dark its foot
const SCRUB_TINT: f32 = 0.88;
const SCRUB_ROOT: f32 = 0.45;
// needs feel check: how far each bush's colour strays to yellower or bluer
const SCRUB_HUE: f32 = 0.07;
// The fades a bush shrinks away over, about 40 to 51 blocks, as its middle card grows in, and the card's own, about 142 to 152.
const SCRUB_FADE: (u32, u32) = (32, 40);
const SCRUB_CARD_FADE: (u32, u32) = (112, 120);
/// How far from the camera scrub's middle cards reach, in blocks.
pub const SCRUB_CARD_REACH: f32 = SCRUB_CARD_FADE.1 as f32 * FADE_STEP;
const SCRUB_SALT: u32 = 7000;

// Clumps a block of meadow holds, and how many more where it is short, so a lawn hides the ground.
const CLUMPS: f32 = 6.0;
const LAWN_CLUMPS: f32 = 6.0;
const LAWN: (f32, f32) = (0.25, 0.6);
// How much of its height grass under a flower keeps, so the flower stands clear of it.
const UNDER_FLOWER: f32 = 0.45;
// A clump's card half width in blocks, and how far its tip leans off upright as a share of its height.
const HALF_WIDTH: (f32, f32) = (0.12, 0.26);
const LEAN: f32 = 0.25;
// A clump's height as a share of its country's, and how many stand taller still.
const CLUMP_HEIGHT: (f32, f32) = (0.75, 1.35);
const TALL_SHARE: f32 = 0.15;
const TALL_BOOST: f32 = 1.35;
// Grass up to this tall may be a short sprite, whose blades fill only its lower half; past this seed heads may show.
const SHORT_SPRITE: f32 = 0.45;
const SEED_SPRITE: f32 = 0.6;
// How far a clump's tint wanders brighter or darker, how much lighter its tip is, and how dark its root against the ground.
const TINT_WANDER: f32 = 0.12;
const TIP_LIFT: f32 = 1.1;
const ROOT_GROUND: f32 = 0.8;
// needs feel check: the tips' swing from greener in damp hollows to golden on rises and in long grass, by a slow patch noise
const GREENER: Vec3 = Vec3::new(0.7, 0.98, 0.68);
const GOLDEN: Vec3 = Vec3::new(1.26, 1.06, 0.58);
const TINT_PATCH: f64 = 28.0;
const TINT_PATCH_WEIGHT: f32 = 2.2;
// needs feel check: how much a hollow pulls the tint green
const HOLLOW_GREEN: f32 = 1.2;
const TINT_SALT: u32 = 0x6CA2_9E73;
// needs feel check: cold sedge runs from dun on rises to olive in hollows, its own colour rather than the ground's green
const SEDGE_DUN: Vec3 = Vec3::new(0.52, 0.44, 0.28);
const SEDGE_OLIVE: Vec3 = Vec3::new(0.4, 0.4, 0.22);
// Grass in a clearing is cut to this height in blocks, and grows back to full from this share of its radius out.
const STUBBLE: f32 = 0.08;
const CLEARING_EDGE: f32 = 0.6;
// Heath stands as its block did, about half a block, over the sedge.
const HEATH_HEIGHT: f32 = 0.5;
// How far a clump's root sinks into the ground, so a slope doesn't show daylight under it, and how much further for each unit of slope.
const SINK: f32 = 0.05;
const SLOPE_SINK: f32 = 0.1;
// How far over a block's top the ground may rise and still be that block's, as a slope can rise a block across it.
const SURFACE_ABOVE: f32 = 1.5;
// A flower or fern as the flora blocks drew them: height and width as a share of a block, and how much shorter at most.
const PLANT_SIZE: (f32, f32) = (0.7, 1.25);
const PLANT_WIDTH: (f32, f32) = (0.6, 1.3);
const PLANT_SHORTEN: f32 = 0.2;
const PLANT_REACH: f32 = 0.45 * std::f32::consts::SQRT_2;
// A flower's card as a share of the grass's height, so its head stands just over the grass, its tallest, and its card's width as a share of its height.
const FLOWER_HEIGHT: (f32, f32) = (1.3, 1.8);
const FLOWER_TALLEST: (f32, f32) = (0.5, 1.2);
const FLOWER_WIDTH: (f32, f32) = (0.6, 0.8);
const BIG_FERN_HEIGHT: (f32, f32) = (1.9, 3.3);
const BIG_FERN_HALF_WIDTH: (f32, f32) = (1.1, 1.8);
const FLORA_ROOT_SHADE: f32 = 0.65;

impl Country {
    // The tint a country's tips are multiplied by, before the patches' green and gold.
    fn tint(self) -> Vec3 {
        match self {
            Country::Savanna | Country::Steppe => Vec3::new(1.12, 1.0, 0.72),
            Country::Meadow | Country::Forest | Country::Heath | Country::Tundra => Vec3::ONE,
        }
    }
}

/// The carpet's ground in a chunk at `origin` (its first block), from what meshing it worked out; None if it has no grass.
pub(super) fn carpet_ground(
    chunk: &ChunkData,
    origin: IVec3,
    source: &impl BlockSource,
    light: &impl Deref<Target = SkyLight>,
    floor: &Floor,
) -> Option<CarpetGround> {
    let columns: Vec<Column> = chunk
        .cover
        .iter()
        .filter_map(|&(cell, cover)| {
            let cell = cell.as_ivec3();
            // an edit since may have built over it or dug its ground away
            if source.block(cell) != BlockType::Air || source.block(cell - IVec3::Y) != BlockType::Grass {
                return None;
            }
            let top = cell.as_vec3() - Vec3::Y * 0.5;
            let found = std::array::from_fn(|i| {
                let at = top + Vec3::new((i / 3) as f32 * 0.5 - 0.5, 0.0, (i % 3) as f32 * 0.5 - 0.5);
                floor.surface(at, 2.0, SURFACE_ABOVE).map(|(y, _)| y)
            });
            let heights = fill_heights(found, top.y);
            Some(Column {
                cell,
                cover,
                lit: light.level(cell) as f32 / MAX_LIGHT as f32,
                shade: source.forest_shade(top),
                heights,
            })
        })
        .collect();
    (!columns.is_empty()).then_some(CarpetGround { origin, columns })
}

// Samples the floor misses (past a steep rise, or off the edge of the chunk's floor) take the mean of those it found, not the block's flat top, which sank slopes' clumps.
fn fill_heights(found: [Option<f32>; 9], flat: f32) -> [f32; 9] {
    let known: Vec<f32> = found.iter().flatten().copied().collect();
    let mean = if known.is_empty() { flat } else { known.iter().sum::<f32>() / known.len() as f32 };
    found.map(|h| h.unwrap_or(mean))
}

impl Column {
    // The ground's height at `offset` across the block (each -0.5..0.5) and which way it faces there.
    fn surface(&self, offset: Vec3) -> (f32, Vec3) {
        let (u, v) = ((offset.x + 0.5) * 2.0, (offset.z + 0.5) * 2.0);
        let (i, j) = ((u.floor() as usize).min(1), (v.floor() as usize).min(1));
        let (fu, fv) = (u - i as f32, v - j as f32);
        let h = |a: usize, b: usize| self.heights[a * 3 + b];
        let y = (h(i, j) * (1.0 - fu) + h(i + 1, j) * fu) * (1.0 - fv) + (h(i, j + 1) * (1.0 - fu) + h(i + 1, j + 1) * fu) * fv;
        let (dx, dz) = ((h(i + 1, j) - h(i, j)) * 2.0, (h(i, j + 1) - h(i, j)) * 2.0);
        (y, Vec3::new(-dx, 1.0, -dz).normalize())
    }
}

/// The chunk's carpet: clumps of painted blades off the block grid, each fading at its own distance from the camera.
/// It's cut short within `clearings`, each a centre and a radius in blocks.
pub fn carpet_mesh(ground: &CarpetGround, noise: &dyn TerrainSource, clearings: &[(Vec3, f32)]) -> Option<Mesh> {
    let tint = GrassTint::new(noise, ground.origin.as_vec3(), 1.0);
    let mut buffers = MeshBuffers::default();
    for column in &ground.columns {
        mesh_column(column, ground.origin, &tint, noise, clearings, &mut buffers);
    }
    (!buffers.vertices.is_empty()).then(|| buffers.build_mesh())
}

/// The chunk's scrub as it stands from about 40 blocks out: one card a bush, growing in as its clump in the carpet shrinks away, swaying, parting round nothing.
pub fn scrub_cards_mesh(ground: &CarpetGround, noise: &dyn TerrainSource, clearings: &[(Vec3, f32)]) -> Option<Mesh> {
    let tint = GrassTint::new(noise, ground.origin.as_vec3(), 1.0);
    let mut buffers = MeshBuffers::default();
    for column in &ground.columns {
        let world = column.cell + ground.origin;
        let place = place_of(column, world, noise);
        if let Some(bush) = bush(column, ground.origin, &place, &tint, noise, clearings) {
            let out = fade_code(SCRUB_CARD_FADE, hash01(world, SCRUB_SALT + 9));
            push_spine(&mut buffers, &bush.tuft, 1, 1.0, bush.sprite, bush.tints, column.lit, (out, bush.fade));
        }
    }
    (!buffers.vertices.is_empty()).then(|| buffers.build_mesh())
}

struct Bush {
    tuft: Tuft,
    sprite: f32,
    tints: (Vec3, Vec3),
    // its fade code, at which its clump shrinks away and its card grows in
    fade: f32,
}

// The bush on `column`, if scrub there grows one: a pure function of the place, so its clump and its card agree.
fn bush(column: &Column, origin: IVec3, place: &Place, grass_tint: &GrassTint, noise: &dyn TerrainSource, clearings: &[(Vec3, f32)]) -> Option<Bush> {
    let world = column.cell + origin;
    let jitter = |salt: u32| hash01(world, SCRUB_SALT + salt);
    let (x, z) = (world.x as f64, world.z as f64);
    // a tall thicket's foot is a thicket of bushes, which part where its leaves above don't
    let thick = scrub_in(noise.seed(), x, z, Country::of(place)).max(tall_scrub_in(noise.seed(), x, z, place.biome));
    if jitter(0) >= thick * SCRUB_MOST {
        return None;
    }
    let top = column.cell.as_vec3() - Vec3::Y * 0.5;
    let offset = Vec3::new(jitter(1) - 0.5, 0.0, jitter(2) - 0.5) * 0.6;
    if uncut(top + offset + origin.as_vec3(), clearings) < 0.5 {
        return None;
    }
    let (y, facing) = column.surface(offset);
    let height = between(SCRUB_HEIGHT, libm::powf(jitter(3), SCRUB_LOW)) * scrub_stature(noise.seed(), x, z) + THICKET_RISE * smoothstep(THICKET.0, THICKET.1, thick) * jitter(4);
    let root = (top + offset).with_y(y - SINK);
    let tip = grass_tint.ground_at(root) * column.shade * SCRUB_TINT * leaf_tint(jitter(13)) * hue(jitter(12)) * (TIP_LIFT + (jitter(5) - 0.5) * 2.0 * TINT_WANDER);
    Some(Bush {
        tuft: Tuft {
            root,
            ground: facing,
            height,
            half_width: height * between(SCRUB_HALF_WIDTH, jitter(6)),
            angle: jitter(7) * std::f32::consts::PI,
            lean: Vec3::new(jitter(8) - 0.5, 0.0, jitter(10) - 0.5) * (2.0 * SCRUB_LEAN * height),
        },
        sprite: BlockType::Shrub.tile(Face::Side).atlas_cell(),
        tints: (tip * SCRUB_ROOT, tip),
        fade: fade_code(SCRUB_FADE, jitter(11)),
    })
}

// A plant's tint strayed a little yellower or bluer, by `unit` 0..1.
fn hue(unit: f32) -> Vec3 {
    let by = (unit - 0.5) * 2.0 * SCRUB_HUE;
    Vec3::new(1.0 + by, 1.0, 1.0 - by)
}

fn place_of<'a>(column: &Column, world: IVec3, noise: &'a dyn TerrainSource) -> Place<'a> {
    let (x, z) = (world.x as f64, world.z as f64);
    Place {
        biome: noise.biomes().name(noise.biome(x, z)),
        shaded: column.cover.shaded,
        temperature: noise.temperature(x, z),
        exposure: noise.exposure(x, z),
        wet: noise.water_closeness(x, z),
    }
}

// How much of its height grass at `world` keeps among `clearings`, 0 at a clearing's heart to 1 outside it.
fn uncut(world: Vec3, clearings: &[(Vec3, f32)]) -> f32 {
    clearings
        .iter()
        .map(|&(centre, radius)| smoothstep(radius * CLEARING_EDGE, radius, Vec2::new(world.x - centre.x, world.z - centre.z).length()))
        .fold(1.0, f32::min)
}

fn mesh_column(column: &Column, origin: IVec3, grass_tint: &GrassTint, noise: &dyn TerrainSource, clearings: &[(Vec3, f32)], buffers: &mut MeshBuffers) {
    let cell = |block: BlockType| block.tile(Face::Side).atlas_cell();
    let world = column.cell + origin;
    let (x, z) = (world.x as f64, world.z as f64);
    let place = place_of(column, world, noise);
    let grass = grass_at(noise.seed(), x, z, &place);
    if let Some(bush) = bush(column, origin, &place, grass_tint, noise, clearings) {
        let segments = if bush.tuft.height > SCRUB_TALL { 3 } else { 2 };
        push_spine(buffers, &bush.tuft, segments, 1.0, bush.sprite, bush.tints, column.lit, (bush.fade, 0.0));
    }
    let accent = column.cover.accent;
    let flower = matches!(accent, Some(BlockType::Poppy | BlockType::Dandelion | BlockType::SteppeFlower));
    let top = column.cell.as_vec3() - Vec3::Y * 0.5;
    let ground_here = grass_tint.ground_at(top);
    // a lawn is a meadow's and a savanna's: tussocks, a forest's floor and sedge stay thin
    let lawn = if matches!(grass.country, Country::Meadow | Country::Savanna) { 1.0 - smoothstep(LAWN.0, LAWN.1, grass.height) } else { 0.0 };
    let main = (CLUMPS * grass.density).round() as u32;
    let clumps = main + (LAWN_CLUMPS * lawn * grass.density).round() as u32;
    let patch = fbm(noise.seed() ^ TINT_SALT, x, z, TINT_PATCH, 2) as f32;
    let dry_base = patch * TINT_PATCH_WEIGHT - HOLLOW_GREEN * grass_tint.hollow_at(top);
    let country_tint = grass.country.tint() * column.shade;
    let sprites = Sprites {
        tall: cell(BlockType::TallGrass),
        short: cell(BlockType::ShortGrass),
        seed: cell(BlockType::SeedGrass),
        feather: cell(BlockType::FeatherGrass),
        heath: cell(BlockType::Heath),
    };
    // the accent's own sprite among the grass, as a few more clumps
    let (extra, extra_sprite) = match accent {
        Some(BlockType::LongGrass) => (3, Some(sprites.tall)),
        Some(BlockType::FeatherGrass) => (2, Some(sprites.feather)),
        Some(BlockType::SeedGrass) => (1, Some(sprites.seed)),
        Some(BlockType::Heath) => (4, Some(sprites.heath)),
        _ => (0, None),
    };
    // a grass accent on the steppe's bare ground between tussocks stays bare
    let extra = if grass.density > 0.0 || accent == Some(BlockType::Heath) { extra } else { 0 };
    let cold = matches!(grass.country, Country::Heath | Country::Tundra);
    for k in 0..clumps + extra {
        let jitter = |salt: u32| hash01(world, 40 * k + salt);
        let offset = Vec3::new(jitter(1) - 0.5, 0.0, jitter(2) - 0.5);
        let (y, facing) = column.surface(offset);
        let root = (top + offset).with_y(y - SINK - SLOPE_SINK * (1.0 - facing.y * facing.y).sqrt() / facing.y.max(0.5));
        let long = accent == Some(BlockType::LongGrass) && k >= clumps;
        let base = match accent {
            Some(BlockType::LongGrass) if long => grass.country.tallest(),
            Some(BlockType::Heath) if k >= clumps => HEATH_HEIGHT,
            _ => grass.height,
        };
        let taller = if jitter(12) < TALL_SHARE { TALL_BOOST } else { 1.0 };
        let height = base * between(CLUMP_HEIGHT, jitter(3)) * taller * if flower { UNDER_FLOWER } else { 1.0 };
        let cut = STUBBLE.min(height);
        let height: f32 = cut + (height - cut) * uncut(root + origin.as_vec3(), clearings);
        let sprite = match extra_sprite {
            Some(sprite) if k >= clumps => sprite,
            _ => sprites.pick(grass.country, height, jitter(4)),
        };
        // short sprites' blades fill their lower half, so their cards stand twice the grass's height
        let card = if sprite == sprites.short || sprite == sprites.heath { height * 2.0 } else { height };
        let fade = if k >= main && k < clumps { LAWN_FADE } else { MAIN_FADE };
        let tuft = Tuft {
            root,
            ground: facing,
            height: card,
            half_width: between(HALF_WIDTH, jitter(8)) * (0.45 + height).min(1.2),
            angle: jitter(9) * std::f32::consts::PI,
            lean: Vec3::new(jitter(6) - 0.5, 0.0, jitter(7) - 0.5) * (2.0 * LEAN * height * (0.2 + 1.8 * jitter(11) * jitter(11))),
        };
        let ground_tint = grass_tint.ground_at(root);
        let dry = (dry_base + 0.9 * (height - 0.5)).clamp(-1.0, 1.0) * 0.5 + 0.5;
        let wander = TIP_LIFT + (jitter(10) - 0.5) * 2.0 * TINT_WANDER;
        let (root_tint, tip) = if sprite == sprites.heath {
            (Vec3::splat(FLORA_ROOT_SHADE) * column.shade, Vec3::splat(wander) * column.shade)
        } else if cold {
            let sedge = SEDGE_OLIVE.lerp(SEDGE_DUN, dry) * column.shade * wander;
            (sedge * ROOT_GROUND, sedge)
        } else {
            (ground_tint * ROOT_GROUND, ground_tint * country_tint * GREENER.lerp(GOLDEN, dry) * wander)
        };
        push_clump(buffers, &tuft, 1.0, sprite, root_tint, tip, column.lit, fade_code(fade, jitter(5)));
    }
    let standing = uncut(top + origin.as_vec3(), clearings) > 0.5;
    if let Some(plant) = accent.filter(|&a| standing && (flower || matches!(a, BlockType::Fern | BlockType::BigFern))) {
        // a flower's stems take the tint the grass round them has at its tips
        let dry_here = (dry_base + 0.9 * (grass.height - 0.5)).clamp(-1.0, 1.0) * 0.5 + 0.5;
        let stem = if cold { SEDGE_OLIVE.lerp(SEDGE_DUN, dry_here) * column.shade } else { ground_here * country_tint * GREENER.lerp(GOLDEN, dry_here) } * TIP_LIFT;
        mesh_plant(plant, world, top, column, grass_tint, (grass.height, stem), buffers);
    }
}

struct Sprites {
    tall: f32,
    short: f32,
    seed: f32,
    feather: f32,
    heath: f32,
}

impl Sprites {
    fn pick(&self, country: Country, height: f32, roll: f32) -> f32 {
        let short = height < SHORT_SPRITE;
        match country {
            Country::Steppe if !short && roll < 0.4 => self.feather,
            Country::Savanna | Country::Meadow if height > SEED_SPRITE && roll < 0.3 => self.seed,
            _ if short && roll < 0.6 => self.short,
            _ => self.tall,
        }
    }
}

// The `uv.x` offset that carries a clump's fade distance to the shader: a whole even number from 2 up.
fn fade_code(range: (u32, u32), roll: f32) -> f32 {
    let fade = range.0 + ((range.1 - range.0 + 1) as f32 * roll).min((range.1 - range.0) as f32) as u32;
    2.0 * (1 + fade) as f32
}

// A flower or fern standing over the grass, sized as its block was.
fn mesh_plant(plant: BlockType, world: IVec3, top: Vec3, column: &Column, grass_tint: &GrassTint, (grass_height, stem): (f32, Vec3), buffers: &mut MeshBuffers) {
    let jitter = |salt: u32| hash01(world, 900 + salt);
    let atlas = plant.tile(Face::Side).atlas_cell();
    let tint = if plant.tile(Face::Side).tinted() { grass_tint.ground_at(top) * column.shade } else { Vec3::ONE };
    let flower = plant.tile(Face::Side).stem_tinted();
    let fade = fade_code(ACCENT_FADE, jitter(0));
    if plant == BlockType::BigFern {
        let offset = Vec3::new(jitter(1) - 0.5, 0.0, jitter(2) - 0.5) * 0.36;
        let (y, facing) = column.surface(offset);
        let (height, half_width) = (between(BIG_FERN_HEIGHT, jitter(3)), between(BIG_FERN_HALF_WIDTH, jitter(4)));
        for turn in [0.0, std::f32::consts::FRAC_PI_6, std::f32::consts::FRAC_PI_3] {
            let tuft = Tuft { root: (top + offset).with_y(y - SINK), ground: facing, height, half_width, angle: jitter(5) * 1.57 + turn, lean: Vec3::ZERO };
            push_clump(buffers, &tuft, 1.0, atlas, tint * FLORA_ROOT_SHADE, tint, column.lit, fade);
        }
        return;
    }
    let extras = (jitter(10) < 0.4) as u32;
    for k in 0..=extras {
        let salt = 20 * k;
        let reach = if k == 0 { 0.36 } else { 0.6 };
        let offset = Vec3::new(jitter(salt + 1) - 0.5, 0.0, jitter(salt + 2) - 0.5) * reach;
        let (y, facing) = column.surface(offset);
        let base = (1.0 - jitter(3) * PLANT_SHORTEN) * between(PLANT_SIZE, jitter(4));
        let height = if k == 0 { base } else { base * between((0.5, 0.95), jitter(salt + 3)) };
        let (height, half_width) = if flower {
            let height = (grass_height * between(FLOWER_HEIGHT, jitter(4)) * (1.0 - jitter(3) * PLANT_SHORTEN)).clamp(FLOWER_TALLEST.0, FLOWER_TALLEST.1);
            let height = if k == 0 { height } else { height * between((0.6, 0.95), jitter(salt + 3)) };
            (height, height * between(FLOWER_WIDTH, jitter(salt + 4)))
        } else {
            (height.min(1.0), PLANT_REACH * between(PLANT_WIDTH, jitter(salt + 4)))
        };
        let tuft = Tuft {
            root: (top + offset).with_y(y - SINK),
            ground: facing,
            height,
            half_width,
            angle: if k == 0 { std::f32::consts::FRAC_PI_4 } else { jitter(salt + 5) * std::f32::consts::PI },
            lean: Vec3::ZERO,
        };
        let (root_tint, tip_tint) = if flower { (stem * ROOT_GROUND, stem) } else { (tint * FLORA_ROOT_SHADE, tint) };
        push_clump(buffers, &tuft, 1.0, atlas, root_tint, tip_tint, column.lit, fade);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fade_codes_are_even_whole_numbers_from_two_within_the_shaders_range() {
        for range in [MAIN_FADE, LAWN_FADE, ACCENT_FADE] {
            for roll in [0.0, 0.3, 0.999, 1.0] {
                let code = fade_code(range, roll);
                let fade = code as u32 / 2 - 1;
                assert_eq!(0.0, code % 2.0);
                assert!((range.0..=range.1).contains(&fade) && fade <= MAIN_FADE.1, "{code}");
            }
        }
        assert!((MAIN_FADE.1 as f32 * FADE_STEP - CARPET_REACH).abs() < 1e-4);
        assert!((MAIN_FADE.0 as f32 * FADE_STEP - 40.0).abs() < 1.0);
        // a bush's clump has shrunk away before the carpet's last is dropped, and its card is gone before scrub's cards are
        assert!(SCRUB_FADE.1 < MAIN_FADE.1 && SCRUB_CARD_FADE.0 > SCRUB_FADE.1);
        assert!((SCRUB_CARD_FADE.1 as f32 * FADE_STEP - SCRUB_CARD_REACH).abs() < 1e-4);
    }

    #[test]
    fn the_shader_reads_the_fade_step_it_was_given() {
        let foliage = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/shaders/foliage.wesl")).unwrap();
        assert!(foliage.contains(&format!("const CARPET_FADE_STEP: f32 = {:?};", FADE_STEP)), "{FADE_STEP:?}");
    }

    #[test]
    fn a_spine_curves_each_segment_leaning_further_than_the_one_below() {
        let mut buffers = MeshBuffers::default();
        let tuft = Tuft { root: Vec3::ZERO, ground: Vec3::Y, height: 2.0, half_width: 0.5, angle: 0.0, lean: Vec3::new(0.0, 0.0, 0.9) };
        push_spine(&mut buffers, &tuft, 3, 1.0, 40.0, (Vec3::ZERO, Vec3::ONE), 1.0, (6.0, 0.0));
        assert_eq!(2 * 3 * 4, buffers.vertices.len());
        // the first card runs along x, so its corners' z is the lean alone
        for vertex in &buffers.vertices[..12] {
            let t = vertex.position[1] / 2.0;
            assert!((vertex.position[2] - 0.9 * t * t).abs() < 1e-5, "{:?}", vertex.position);
            assert!((vertex.uv[1] - (1.0 - t)).abs() < 1e-5 && vertex.uv[0] >= 6.0, "{:?}", vertex.uv);
        }
        assert!(buffers.vertices[..12].iter().any(|v| (v.position[1] - 2.0 / 3.0).abs() < 1e-5));
    }

    #[test]
    fn grass_is_cut_to_stubble_in_a_clearing_and_grows_back_toward_its_edge() {
        let clearing = [(Vec3::new(10.0, 64.0, 10.0), 3.0)];
        assert_eq!(0.0, uncut(Vec3::new(10.5, 64.0, 10.0), &clearing));
        let edge = uncut(Vec3::new(12.4, 64.0, 10.0), &clearing);
        assert!(edge > 0.0 && edge < 1.0, "{edge}");
        assert_eq!(1.0, uncut(Vec3::new(14.0, 64.0, 10.0), &clearing));
        assert_eq!(1.0, uncut(Vec3::ZERO, &[]));
    }

    #[test]
    fn a_missed_sample_takes_the_mean_of_the_ground_found_not_the_flat_top() {
        let mut found = [Some(1.0); 9];
        found[4] = None;
        found[0] = Some(3.0);
        assert_eq!(1.25, fill_heights(found, 0.0)[4]);
        assert_eq!([7.0; 9], fill_heights([None; 9], 7.0));
    }

    #[test]
    fn a_column_reads_its_grounds_height_and_slope_between_its_samples() {
        let column = Column {
            cell: IVec3::ZERO,
            cover: Cover { accent: None, shaded: false },
            lit: 1.0,
            shade: 1.0,
            // rising half a block across x
            heights: std::array::from_fn(|i| (i / 3) as f32 * 0.25),
        };
        let (y, facing) = column.surface(Vec3::new(0.25, 0.0, -0.1));
        assert!((y - 0.375).abs() < 1e-5, "{y}");
        assert!(facing.x < 0.0 && facing.z.abs() < 1e-5);
    }
}
