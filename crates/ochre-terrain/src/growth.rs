//! What a game grows on the land past the engine's own trees, grass and flowers: plants on stems, woody bushes in the carpet, the ground's painting under them and the shape of each tree. Set it with `RegionStore::set_growth` before any chunk is generated. Every answer must be a pure function of the world and the place, as chunks, distant meshes and every peer each ask for themselves.
use bevy::math::{I64Vec2, IVec3, Vec2, Vec3};
use ochre_base::biome::TreeScale;
use ochre_base::block::BlockType;
use ochre_base::terrain_source::TerrainSource;

use crate::generate::trees::TreeKind;
use crate::grass::{Country, Place};

/// The widest cells, in blocks, that draw plants on stems.
pub const PLANT_MAX_CELL: i64 = 4;

pub trait Growth: Send + Sync {
    /// The columns in `min..max` (x and z, max exclusive) plants on stems stand in, as a mesh of `cell`-block cells draws them, 1 at full detail and up to `PLANT_MAX_CELL`. Those under water or on bare rock are left out.
    fn plants(&self, _land: &dyn TerrainSource, _min: I64Vec2, _max: I64Vec2, _cell: i64) -> Vec<I64Vec2> {
        Vec::new()
    }

    /// The plant in one of `plants`' columns, its foot's middle at `foot`, in world blocks. Keep it within 11 blocks of its foot (`GROUP_OVERHANG`), or it vanishes while still in view.
    fn plant(&self, _land: &dyn TerrainSource, _foot: Vec3, _cell: i64) -> Plant {
        Plant::default()
    }

    /// The bush in the grass carpet over the block at `at`, if one grows there.
    fn bush(&self, _land: &dyn TerrainSource, _at: IVec3, _place: &Place) -> Option<Bush> {
        None
    }

    /// The block whose painting grass ground at (x, z) is drawn with, in place of the grass's. Not asked of rock and cliffs, where no plant stands, and nor is `wash`.
    fn ground(&self, _land: &dyn TerrainSource, _x: f64, _z: f64) -> Option<BlockType> {
        None
    }

    /// How far growth at (x, z) takes the ground's colour and the grass on it.
    fn wash(&self, _land: &dyn TerrainSource, _x: f64, _z: f64, _country: Country) -> Option<Wash> {
        None
    }

    /// The shape of a tree; None for the engine's own.
    fn tree(&self, _tree: Seedling) -> Option<TreeShape> {
        None
    }
}

/// Grows nothing of its own.
pub struct NoGrowth;

impl Growth for NoGrowth {}

/// A plant's stems and the leafy branches on them, in world blocks.
#[derive(Clone, Debug, Default)]
pub struct Plant {
    pub stems: Vec<Stem>,
    pub branches: Vec<Branch>,
}

/// A thin stem in bark: its foot, how far its top leans off it (bowing as height squared), how tall and how thick, and its tint over the bark's. Under 0.15 blocks in radius it bends round bodies with its branches.
#[derive(Clone, Copy, Debug)]
pub struct Stem {
    pub foot: Vec3,
    pub lean: Vec2,
    pub height: f32,
    pub radius: f32,
    pub tint: Vec3,
}

/// A painted branch, drawn as a card: its foot, the way and how far it runs, half its width across, how far its tip droops as a share of its length, the way it's lit from, its tint over the grass's, and the game block (`Flora::Branch`) it is painted as.
#[derive(Clone, Copy, Debug)]
pub struct Branch {
    pub foot: Vec3,
    pub along: Vec3,
    pub across: Vec3,
    pub droop: f32,
    pub shading: Vec3,
    pub tint: Vec3,
    pub sprite: BlockType,
}

/// A bush in the carpet: where it stands off its block's middle, its height and half its width in blocks, its turn and its lean, its tint over the ground's and how dark its foot is against it, and the block it is painted as. Past about 45 blocks it goes to one card, and past about 150 to nothing.
#[derive(Clone, Copy, Debug)]
pub struct Bush {
    pub offset: Vec2,
    pub height: f32,
    pub half_width: f32,
    pub angle: f32,
    pub lean: Vec2,
    pub tint: Vec3,
    pub foot: f32,
    pub sprite: BlockType,
}

/// Ground covered by what falls from growth: each block's colour goes `share` of the way to one between `from` and `to`, and the grass loses `thins` of its clumps.
#[derive(Clone, Copy, Debug)]
pub struct Wash {
    pub from: Vec3,
    pub to: Vec3,
    pub share: f32,
    pub thins: f32,
}

/// A tree about to be shaped: its kind, how far it has grown (0..1), its biome's scale, whether it stands over the canopy, and its own seed.
#[derive(Clone, Copy, Debug)]
pub struct Seedling {
    pub kind: TreeKind,
    pub growth: f64,
    pub scale: TreeScale,
    pub giant: bool,
    pub seed: u64,
}

/// A tree's shape: the kind it's drawn as, logs up its trunk, how far its crown spreads and how flat it is, the trunk's radius as drawn, and how many blocks across it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TreeShape {
    pub kind: TreeKind,
    pub trunk: i64,
    pub spread: f64,
    pub squash: f64,
    pub radius: f32,
    pub width: i64,
}
