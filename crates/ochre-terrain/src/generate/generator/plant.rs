//! A lone plant or tree drawn as the mesher draws the ones that grow from blocks, for a game that stands plants off the block grid or moves a tree on its own.
use bevy::math::{I64Vec3, IVec3, Vec3};
use bevy::platform::collections::HashMap;
use bevy::render::mesh::Mesh;
use ochre_base::block::{BlockType, Face};
use ochre_base::terrain_source::TerrainSource;
use ochre_base::MAX_LIGHT;

use super::buffers::{GrassTint, MeshBuffers};
use super::mesh::{push_tuft, Tuft};
use super::source::{BlockSource, TreeFaces};
use super::trees_mesh::mesh_trees;
use crate::generate::light::SkyLight;
use crate::generate::region_store::RegionStore;
use crate::growth::NoGrowth;
use crate::generate::trees::{Tree, TreeLook, TreeTints};

/// The vertex tint the mesher gives a plant of `block` standing at (x, z): the climate's, and 1 where the plant keeps its own colour.
pub fn plant_tint(terrain: &dyn TerrainSource, block: BlockType, x: f64, z: f64) -> Vec3 {
    if !block.tile(Face::Side).tinted() && !block.tile(Face::Side).stem_tinted() {
        return Vec3::ONE;
    }
    GrassTint::over(terrain, &NoGrowth, Vec3::new(x as f32 + 0.5, 0.0, z as f32 + 0.5), 1.0).cold_at(Vec3::ZERO)
}

/// One plant of `block`, rooted at the origin and `height` tall, drawn across `half_width` either side with `ChunkMaterial`.
///
/// A shrub, heath or big fern is three crossed pairs of cards, turned by `angle`, and any other plant one pair. `tint` is from `plant_tint`.
pub fn plant_mesh(block: BlockType, tint: Vec3, height: f32, half_width: f32, angle: f32) -> Mesh {
    let mut buffers = MeshBuffers::default();
    let big = matches!(block, BlockType::Shrub | BlockType::Heath | BlockType::BigFern);
    let turns: &[f32] = if big { &[0.0, std::f32::consts::FRAC_PI_6, std::f32::consts::FRAC_PI_3] } else { &[0.0] };
    for turn in turns {
        let tuft = Tuft { root: Vec3::ZERO, ground: Vec3::Y, height, half_width, angle: angle + turn, lean: Vec3::ZERO };
        push_tuft(&mut buffers, &tuft, 1.0, block.tile(Face::Side).atlas_cell(), tint, 1.0);
    }
    buffers.build_mesh()
}

/// `tree` drawn as chunks draw it, logs as prisms and leaves as cards, of its blocks only those `keep` takes, in blocks from the middle of its lowest log; draw it with `ChunkMaterial`.
pub fn tree_mesh(regions: &RegionStore, tree: &Tree, keep: impl Fn(I64Vec3, BlockType) -> bool) -> Mesh {
    let mut blocks = HashMap::new();
    tree.plant(tree.base, 1, (IVec3::MIN, IVec3::MAX), |cell, block| {
        if keep(tree.base + cell.as_i64vec3(), block) {
            blocks.insert(cell, block);
        }
    });
    let mut look = TreeTints::new([tree], tree.base, 1).look_at(IVec3::ZERO).expect("a tree has a look");
    // a pine's boughs are drawn from its trunk, so with none of its other logs kept they go too
    look.pine &= blocks.iter().any(|(&c, &b)| b == BlockType::Log && !look.in_trunk(c));
    let lone = LoneTree { blocks, look };
    // lit as if it stood alone, a block of open air round it
    let (min, max) = lone.blocks.keys().fold((IVec3::MAX, IVec3::MIN), |(lo, hi), &c| (lo.min(c), hi.max(c)));
    let (min, size) = if lone.blocks.is_empty() { (IVec3::ZERO, IVec3::ONE) } else { (min - 1, max - min + 3) };
    let mut opacity = vec![0; (size.x * size.y * size.z) as usize];
    for (&cell, block) in &lone.blocks {
        opacity[SkyLight::index(size, cell - min)] = block.light_opacity();
    }
    let mut light = SkyLight::new(min, size, MAX_LIGHT, opacity);
    let logs: Vec<IVec3> = lone.blocks.iter().filter(|(_, b)| **b == BlockType::Log).map(|(c, _)| *c).collect();
    light.open(&logs);
    let tint = GrassTint::new(regions, tree.base.as_vec3(), 1.0);
    let mut buffers = MeshBuffers::default();
    // standing on nothing, its foot reaches no lower than its block
    mesh_trees(&TreeFaces::new(&lone, true), &mut buffers, &tint, &Box::new(light), 0.0);
    buffers.build_mesh()
}

// One tree's blocks, in blocks from its lowest log, with air all round.
struct LoneTree {
    blocks: HashMap<IVec3, BlockType>,
    look: TreeLook,
}

impl BlockSource for LoneTree {
    fn block(&self, coord: IVec3) -> BlockType {
        self.blocks.get(&coord).copied().unwrap_or(BlockType::Air)
    }

    fn non_air(&self) -> Vec<(IVec3, BlockType)> {
        let mut all: Vec<(IVec3, BlockType)> = self.blocks.iter().map(|(c, b)| (*c, *b)).collect();
        // in one order every run, not the map's
        all.sort_by_key(|(c, _)| c.to_array());
        all
    }

    fn leaf_tint(&self, _coord: IVec3) -> Vec3 {
        self.look.tint
    }

    fn tree_look(&self, _coord: IVec3) -> Option<TreeLook> {
        Some(self.look)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::render::mesh::VertexAttributeValues;

    #[test]
    fn a_shrub_is_three_crossed_pairs_of_shrub_cards_in_its_tint() {
        let tint = Vec3::new(0.6, 0.9, 0.4);
        let mesh = plant_mesh(BlockType::Shrub, tint, 1.0, 0.5, 0.3);
        let Some(VertexAttributeValues::Float32x4(colors)) = mesh.attribute(Mesh::ATTRIBUTE_COLOR) else { panic!("no colours") };
        assert_eq!(24, colors.len());
        let cell = ochre_base::block::Tile::Shrub.atlas_cell();
        assert!(colors.iter().all(|c| (c[3] - cell).abs() < 0.5 && c[1] >= tint.y * 0.6));
        assert_eq!(8, plant_mesh(BlockType::TallGrass, tint, 1.0, 0.5, 0.0).count_vertices());
    }

    #[test]
    fn a_lone_tree_is_drawn_with_bark_prisms_and_leaf_cards_and_only_the_blocks_kept() {
        use crate::generate::region_store::RegionStore;
        use crate::generate::trees::{Tree, TreeKind};
        let regions = RegionStore::new(ochre_world::worldmap::test_terrain(1));
        let cells = |mesh: &Mesh| {
            let Some(VertexAttributeValues::Float32x4(colors)) = mesh.attribute(Mesh::ATTRIBUTE_COLOR) else { panic!("no colours") };
            colors.iter().map(|c| c[3].round() as i32).collect::<std::collections::HashSet<_>>()
        };
        let leaf = BlockType::Leaves.tile(Face::Side).atlas_cell().round() as i32;
        for (kind, trunk, spread) in [(TreeKind::Broadleaf, 14, 5.5), (TreeKind::Pine, 16, 4.5)] {
            let tree = &Tree::new(kind, I64Vec3::new(8, 70, 8), trunk, spread, 0.7, 5);
            let whole = tree_mesh(&regions, tree, |_, _| true);
            assert!(cells(&whole).contains(&leaf), "{kind:?}: no leaf cards");
            assert_eq!(whole.count_vertices(), tree_mesh(&regions, tree, |_, _| true).count_vertices());
            // the trunk alone, its foot cut off: no cards, no boughs, nothing below the cut
            let width = tree.width();
            let trunk_only = tree_mesh(&regions, tree, |at, block| block == BlockType::Log && at.y > tree.base.y && (0..width).contains(&(at.x - tree.base.x)) && (0..width).contains(&(at.z - tree.base.z)));
            assert!(!cells(&trunk_only).contains(&leaf), "{kind:?}: cards on a bare trunk");
            assert!(trunk_only.count_vertices() > 0 && trunk_only.count_vertices() * 3 < whole.count_vertices());
            let Some(VertexAttributeValues::Float32x3(positions)) = trunk_only.attribute(Mesh::ATTRIBUTE_POSITION) else { panic!("no positions") };
            assert!(positions.iter().all(|p| p[1] >= 0.5 - 1e-4), "{kind:?}: drawn below the cut");
            let reach = positions.iter().map(|p| Vec3::new(p[0], 0.0, p[2]).length()).fold(0.0, f32::max);
            assert!(reach < width as f32 + 1.0, "{kind:?}: a bough on a bare trunk, {reach} blocks out");
        }
    }

    #[test]
    fn each_side_of_a_trunk_is_its_own_tone_of_bark() {
        use super::super::trees_mesh::{FACET_TONE, QUAD_STRAY};
        use crate::generate::region_store::RegionStore;
        use crate::generate::trees::{Tree, TreeKind};
        let regions = RegionStore::new(ochre_world::worldmap::test_terrain(1));
        let tree = &Tree::new(TreeKind::Broadleaf, I64Vec3::new(8, 70, 8), 14, 5.5, 0.7, 5);
        let bark = BlockType::Log.tile(Face::Side).atlas_cell();
        let mesh = tree_mesh(&regions, tree, |at, block| block == BlockType::Log && at.x == tree.base.x && at.z == tree.base.z);
        let Some(VertexAttributeValues::Float32x4(colors)) = mesh.attribute(Mesh::ATTRIBUTE_COLOR) else { panic!("no colours") };
        let tones: Vec<f32> = colors.iter().filter(|c| (c[3] - bark).abs() < 0.5).map(|c| c[0]).collect();
        let (low, high) = tones.iter().fold((f32::MAX, f32::MIN), |(lo, hi), &t| (lo.min(t), hi.max(t)));
        assert!(high - low > 0.1, "the sides are all one tone, {low} to {high}");
        assert!(low >= FACET_TONE.0 * (1.0 - QUAD_STRAY) - 1e-4 && high <= FACET_TONE.1 * (1.0 + QUAD_STRAY) + 1e-4, "{low} to {high}");
    }
}
