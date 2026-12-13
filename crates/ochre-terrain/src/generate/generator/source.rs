use super::shading::{spread_water_levels, WATER_SLOPE_MAX_STEP, WATER_SPREAD_REACH};

// Columns from a fall over which the surface's swell fades in, from none beside it.
const WATER_CALM_REACH: i32 = 5;
use crate::chunk::{neighbor_26_index, ChunkData, CELLS, CHUNK_SIZE};
use crate::flow::surface;
use crate::generate::region_store::RegionStore;
use crate::generate::trees::{TreeGround, TreeLook};
use bevy::math::IVec3;
use bevy::math::{Vec2, Vec3};
use bevy::platform::collections::HashMap;
use ochre_base::block::{BlockType, Face, Tile};
use ochre_base::terrain_source::SpringPart;
use ochre_base::WATER_LEVEL;
use std::cell::OnceCell;
use std::sync::Arc;

// See `BlockSource::ground`.
fn ground_at(regions: &RegionStore, x: f64, z: f64) -> Option<Tile> {
    let terrain = regions.terrain();
    if terrain.steppe(x, z) {
        return Some(Tile::SteppeTop);
    }
    // what falls from plants lies only where they can stand
    regions.growth().ground(terrain, x, z).filter(|_| regions.sampler().holds_plants(x.floor() as i64, z.floor() as i64)).map(|block| block.tile(Face::Top))
}

pub(super) trait BlockSource {
    fn block(&self, coord: IVec3) -> BlockType;
    fn non_air(&self) -> Vec<(IVec3, BlockType)>;

    /// A LOD node's flora, each a block in the world and its plant, which its cells are too coarse to hold.
    fn plants(&self) -> &[(IVec3, BlockType)] {
        &[]
    }

    /// The terrain itself, without the skirts `block` adds around a LOD node's edges.
    fn terrain(&self, coord: IVec3) -> BlockType {
        self.block(coord)
    }

    /// Where the ground tops out in a LOD surface cell below the cell's top, in mesh units (`LodBlocks::surface_top`).
    fn surface_top(&self, _coord: IVec3) -> Option<f32> {
        None
    }

    /// Real water surface in a part-filled LOD cell, in mesh units from its centre, so shallow water isn't drawn full.
    fn water_surface_top(&self, _coord: IVec3) -> Option<f32> {
        None
    }

    /// Fresh-water surface at `x`, `z`, in blocks from the chunk base, where not whole: a river slopes along its course.
    fn water_level(&self, _x: i32, _z: i32) -> Option<f32> {
        None
    }

    /// The fresh water's real surface, which its blocks are filled to, where `water_level` is spread out.
    fn water_block_level(&self, _x: i32, _z: i32) -> Option<f32> {
        None
    }

    /// Whether the column's water is the sheet of a fall or the water over it, whose underside is not drawn.
    fn water_hush(&self, _x: i32, _z: i32) -> bool {
        false
    }

    /// How much of the swell the column's surface keeps: 0 beside a fall (where it meets the sheet) to 1 away from it.
    fn water_calm(&self, _x: i32, _z: i32) -> f32 {
        1.0
    }

    /// Whether the column's water is the sheet of a river's fall, drawn as whole blocks, not a surface that slopes.
    fn water_sheet(&self, _x: i32, _z: i32) -> bool {
        false
    }

    /// Whether the column's water is flowing, see `flow`, which stands over the ground beside it.
    fn flowing(&self, _x: i32, _z: i32) -> bool {
        false
    }

    /// Whether the column is in the pool of a spring a river rises in.
    fn spring_pool(&self, _x: i32, _z: i32) -> bool {
        false
    }

    /// Whether any cell has a `surface_top`, so meshing can skip asking when none do.
    fn has_surface_tops(&self) -> bool {
        false
    }

    /// How much light a leaf at a mesh position gets under its canopy, 0..1.
    fn canopy_shade(&self, _position: Vec3) -> f32 {
        1.0
    }

    /// How bright the ground at a mesh position is under the forest over it, 0..1.
    fn forest_shade(&self, _position: Vec3) -> f32 {
        1.0
    }

    /// The painting the column's grass ground draws instead of the grass's: the steppe's, or one its game chose (`Growth::ground`).
    fn ground(&self, _x: i32, _z: i32) -> Option<Tile> {
        None
    }

    /// Blocks from the chunk below-behind to above-ahead, x then z then y, raw (trees not hidden).
    fn neighbourhood(&self) -> Option<&[BlockType]> {
        None
    }

    /// The tint of the tree whose leaves are at `coord`, see `Tree::tint`.
    fn leaf_tint(&self, _coord: IVec3) -> Vec3 {
        Vec3::ONE
    }

    /// The tree whose trunk is nearest `coord`, see `TreeLook`.
    fn tree_look(&self, _coord: IVec3) -> Option<TreeLook> {
        None
    }

    /// Trunks and crowns too small for the cells they stand in, drawn as boxes of their own.
    fn tree_boxes(&self) -> &[TreeBox] {
        &[]
    }

    /// Whether faces on its edge are skirt walls hanging from its own ground, over what's beyond.
    fn has_skirts(&self) -> bool {
        false
    }

    /// How many cells deep a skirt hangs under the column at (`x`, `z`), 0 for a source without skirts.
    fn skirt_cells(&self, _x: i32, _z: i32) -> i32 {
        0
    }

    /// The water over the column at `coord`, in blocks, 0 for land.
    fn water_depth_blocks(&self, coord: IVec3) -> f32
    where
        Self: Sized,
    {
        water_depth(self, coord) as f32
    }
}

/// Part of a tree as a box of leaves or logs, in mesh units, for cells too wide to hold it.
#[derive(Debug, Copy, Clone)]
pub(super) struct TreeBox {
    pub(super) min: Vec3,
    pub(super) max: Vec3,
    pub(super) block: BlockType,
    // over the grass's tint, see `Tree::tint`
    pub(super) tint: Vec3,
    pub(super) faces: BoxFaces,
    // how much of its width the top is drawn in by, 0 for a box, so a crown isn't a cube
    pub(super) taper: f32,
    pub(super) shape: BoxShape,
}

#[derive(Debug, Copy, Clone, PartialEq)]
pub(super) enum BoxShape {
    Cuboid,
    // a trunk, bowed by `lean` at its top (in mesh units) and `radius` thick (in mesh units)
    Trunk { lean: Vec2, radius: f32 },
    // a leaf card as wide as the box, facing `facing` and lit as if facing `shading`
    Card { facing: Vec3, shading: Vec3 },
    // a painted branch from the box's middle, running `along` with its edges `across` (in mesh units), its tip drooping by `droop` of its length, lit as if facing `shading`, bending in `segments`
    Branch { along: Vec3, across: Vec3, droop: f32, shading: Vec3, sprite: Tile, segments: u32 },
}

// Which of a tree box's faces can be seen.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub(super) enum BoxFaces {
    All,
    // a trunk, standing on the ground with its top in the crown
    Sides,
}

// Blocks across a chunk's 3x3x3 neighbourhood, each way.
const SPAN: i32 = 3 * CHUNK_SIZE as i32;

// A column's fresh water, in blocks from the chunk's lowest: its real surface, its spread one, and a spring's pool.
#[derive(Clone, Copy)]
struct FreshColumn {
    block_level: f32,
    level: f32,
    pool: bool,
    // in the sheet of a fall, which is drawn as whole blocks of water
    sheet: bool,
    // how much of the swell the surface keeps, see `water_calm`
    calm: f32,
    // on the high side of a fall, see `water_hush`
    hush: bool,
}

/// A chunk with its 26 neighbours decoded into one dense grid, so meshing reads blocks without scanning runs.
pub(super) struct ChunkNeighbourhood<'a> {
    pub(super) chunk: &'a ChunkData,
    blocks: Vec<BlockType>,
    water: Option<(&'a RegionStore, IVec3)>,
    levels: OnceCell<Vec<Option<FreshColumn>>>,
    // `ground` of each of the chunk's own columns, by `x * CHUNK_SIZE + z`; a neighbour's are looked up uncached
    grounds: OnceCell<Vec<Option<Tile>>>,
    // the surface of the flowing water in each column it's in, from the chunk's lowest block, see `flow`
    flowing: HashMap<(i32, i32), f32>,
    // shapes drawn as far trees' are, as the plants on stems standing in the chunk are
    boxes: Vec<TreeBox>,
}

impl<'a> ChunkNeighbourhood<'a> {
    /// `neighbours` in `neighbor_26_index` order.
    pub(super) fn new(chunk: &'a ChunkData, neighbours: &[Option<Arc<ChunkData>>]) -> Self {
        let size = CHUNK_SIZE as i32;
        let mut blocks = vec![BlockType::Air; (SPAN * SPAN * SPAN) as usize];
        let mut cells = [BlockType::Air; CELLS];
        let mut flowing_cells = Vec::new();
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    let data = match (dx, dy, dz) {
                        (0, 0, 0) => chunk,
                        _ => match &neighbours[neighbor_26_index(dx, dy, dz)] {
                            Some(data) if !data.empty() => data,
                            _ => continue,
                        },
                    };
                    for (local, level) in data.iter_flowing() {
                        let at = IVec3::new(dx, dy, dz) * size + local.as_ivec3();
                        if (-1..=size).contains(&at.x) && (-1..=size).contains(&at.z) {
                            flowing_cells.push((at, level));
                        }
                    }
                    data.decode_into(&mut cells);
                    // both grids run y innermost, so each column copies across whole
                    for x in 0..size {
                        for z in 0..size {
                            let from = ((x * size + z) * size) as usize;
                            let to =
                                Self::index(IVec3::new(dx * size + x, dy * size, dz * size + z));
                            blocks[to..to + size as usize]
                                .copy_from_slice(&cells[from..from + size as usize]);
                        }
                    }
                }
            }
        }
        // a column's flowing surface is only where it's open above: flowing water under still water is the still water's
        let mut flowing = HashMap::new();
        for (at, level) in flowing_cells {
            let above = at + IVec3::Y;
            if Self::contains(above) && blocks[Self::index(above)] == BlockType::Water {
                continue;
            }
            let top = at.y as f32 + surface(level);
            let column = flowing.entry((at.x, at.z)).or_insert(top);
            *column = f32::max(*column, top);
        }
        Self {
            chunk,
            blocks,
            water: None,
            levels: OnceCell::new(),
            grounds: OnceCell::new(),
            flowing,
            boxes: Vec::new(),
        }
    }

    pub(super) fn with_boxes(mut self, boxes: Vec<TreeBox>) -> Self {
        self.boxes = boxes;
        self
    }

    /// Reads fresh water's surface from `regions` for the chunk whose lowest block is at `origin`.
    pub(super) fn with_water(mut self, regions: &'a RegionStore, origin: IVec3) -> Self {
        self.water = Some((regions, origin));
        self
    }

    // `coord` from the chunk's lowest block, -CHUNK_SIZE..2 * CHUNK_SIZE each way.
    fn index(coord: IVec3) -> usize {
        let c = coord + CHUNK_SIZE as i32;
        ((c.x * SPAN + c.z) * SPAN + c.y) as usize
    }

    /// The `len` blocks going up from `coord`, if all of them are inside the grid.
    pub(super) fn column(&self, coord: IVec3, len: i32) -> Option<&[BlockType]> {
        (Self::contains(coord) && Self::contains(coord + IVec3::new(0, len - 1, 0))).then(|| {
            let from = Self::index(coord);
            &self.blocks[from..from + len as usize]
        })
    }

    fn contains(coord: IVec3) -> bool {
        let size = CHUNK_SIZE as i32;
        coord.cmpge(IVec3::splat(-size)).all() && coord.cmplt(IVec3::splat(2 * size)).all()
    }

    fn fresh_at(&self, x: i32, z: i32) -> Option<FreshColumn> {
        if let Some(&level) = self.flowing.get(&(x, z)) {
            return Some(FreshColumn {
                block_level: level,
                level,
                pool: false,
                sheet: false,
                calm: 1.0,
                hush: false,
            });
        }
        let (regions, origin) = self.water?;
        let size = CHUNK_SIZE as i32;
        let span = size + 2;
        if !(-1..=size).contains(&x) || !(-1..=size).contains(&z) {
            return None;
        }
        // the sea is flat and over the chunks that can reach fresh water only
        if (origin.y + size) as i64 <= WATER_LEVEL + 1 {
            return None;
        }
        let levels = self.levels.get_or_init(|| {
            let pad = 1 + WATER_SPREAD_REACH;
            let wide = size + 2 * pad;
            let mut sampler = regions.sampler();
            let raw: Vec<f32> = (0..wide * wide)
                .map(|i| {
                    let (wx, wz) = (origin.x + i / wide - pad, origin.z + i % wide - pad);
                    sampler
                        .fresh_water(wx as i64, wz as i64)
                        .map_or(f32::NAN, |surface| surface - origin.y as f32)
                })
                .collect();
            let spread = spread_water_levels(&raw, wide);
            // a fall's sheet and the water a column round it, drawn as blocks too, so the two meet with no slope between
            let falls: Vec<bool> = (0..wide * wide)
                .map(|i| {
                    let (wx, wz) = (origin.x + i / wide - pad, origin.z + i % wide - pad);
                    !raw[i as usize].is_nan() && sampler.fall(wx as i64, wz as i64)
                })
                .collect();
            let any_fall = falls.contains(&true);
            // columns to the nearest fall up to `WATER_CALM_REACH`, and whether a fall within it is at this level (its high side)
            let near_falls = |at: i32| {
                let (x, z) = (at / wide, at % wide);
                let mut nearest = WATER_CALM_REACH + 1;
                let mut high_side = false;
                for dx in -WATER_CALM_REACH..=WATER_CALM_REACH {
                    for dz in -WATER_CALM_REACH..=WATER_CALM_REACH {
                        let (nx, nz) = (x + dx, z + dz);
                        if !(0..wide).contains(&nx)
                            || !(0..wide).contains(&nz)
                            || !falls[(nx * wide + nz) as usize]
                        {
                            continue;
                        }
                        nearest = nearest.min(dx.abs().max(dz.abs()));
                        high_side |= (raw[(nx * wide + nz) as usize] - raw[at as usize]).abs()
                            < WATER_SLOPE_MAX_STEP;
                    }
                }
                (nearest, high_side)
            };
            (0..span * span)
                .map(|i| {
                    let (x, z) = (i / span, i % span);
                    let at = ((x + WATER_SPREAD_REACH) * wide + z + WATER_SPREAD_REACH) as usize;
                    (!raw[at].is_nan()).then(|| {
                        let (distance, hush) = if any_fall {
                            near_falls(at as i32)
                        } else {
                            (WATER_CALM_REACH + 1, false)
                        };
                        // all the way within two columns, so the sheet's top and the surface beside it are one height
                        let t =
                            ((distance - 2) as f32 / (WATER_CALM_REACH - 2) as f32).clamp(0.0, 1.0);
                        let calm = t * t * (3.0 - 2.0 * t);
                        // beside a fall use the real level, not the spread one, which the lower water over the fall pulls down or up
                        let block_top = raw[at];
                        FreshColumn {
                            block_level: raw[at],
                            level: block_top + (spread[i as usize] - block_top) * calm,
                            pool: sampler
                                .spring((origin.x + x - 1) as i64, (origin.z + z - 1) as i64)
                                == SpringPart::Pool,
                            sheet: distance <= 1,
                            hush,
                            calm,
                        }
                    })
                })
                .collect()
        });
        levels[((x + 1) * span + z + 1) as usize]
    }
}

impl BlockSource for ChunkNeighbourhood<'_> {
    fn tree_boxes(&self) -> &[TreeBox] {
        &self.boxes
    }

    fn water_level(&self, x: i32, z: i32) -> Option<f32> {
        self.fresh_at(x, z).map(|fresh| fresh.level)
    }

    fn water_block_level(&self, x: i32, z: i32) -> Option<f32> {
        self.fresh_at(x, z).map(|fresh| fresh.block_level)
    }

    fn water_sheet(&self, x: i32, z: i32) -> bool {
        self.fresh_at(x, z).is_some_and(|fresh| fresh.sheet)
    }

    fn water_calm(&self, x: i32, z: i32) -> f32 {
        self.fresh_at(x, z).map_or(1.0, |fresh| fresh.calm)
    }

    fn water_hush(&self, x: i32, z: i32) -> bool {
        self.fresh_at(x, z).is_some_and(|fresh| fresh.hush)
    }

    fn spring_pool(&self, x: i32, z: i32) -> bool {
        self.fresh_at(x, z).is_some_and(|fresh| fresh.pool)
    }

    fn neighbourhood(&self) -> Option<&[BlockType]> {
        Some(&self.blocks)
    }

    fn ground(&self, x: i32, z: i32) -> Option<Tile> {
        let size = CHUNK_SIZE as i32;
        let (regions, origin) = self.water?;
        let at = |x: i32, z: i32| ground_at(regions, origin.x as f64 + x as f64 + 0.5, origin.z as f64 + z as f64 + 0.5);
        // the sculpted mesh's margin reaches into the neighbours' columns, which are looked up as they're asked for
        if !(0..size).contains(&x) || !(0..size).contains(&z) {
            return at(x, z);
        }
        self.grounds.get_or_init(|| (0..size * size).map(|i| at(i / size, i % size)).collect())[(x * size + z) as usize]
    }

    fn flowing(&self, x: i32, z: i32) -> bool {
        self.flowing.contains_key(&(x, z))
    }

    fn block(&self, coord: IVec3) -> BlockType {
        if Self::contains(coord) {
            self.blocks[Self::index(coord)]
        } else {
            BlockType::Air
        }
    }

    fn leaf_tint(&self, coord: IVec3) -> Vec3 {
        self.chunk.trees.at(coord)
    }

    fn tree_look(&self, coord: IVec3) -> Option<TreeLook> {
        self.chunk.trees.look_at(coord)
    }

    fn non_air(&self) -> Vec<(IVec3, BlockType)> {
        self.chunk
            .iter_non_air()
            .map(|(c, block)| (c.as_ivec3(), block))
            .collect()
    }
}

// Contiguous Water blocks straight down from `block_coord`, in this chunk only (no `World`); scales wave amplitude.
pub(super) fn water_depth(source: &impl BlockSource, block_coord: IVec3) -> u32 {
    let mut depth = 0u32;
    let mut y = block_coord.y;
    while y >= 0 {
        if source.terrain(IVec3::new(block_coord.x, y, block_coord.z)) != BlockType::Water {
            break;
        }
        depth += 1;
        y -= 1;
    }
    depth
}

pub(super) fn grid_index(size: i32, coord: IVec3) -> usize {
    ((coord.x * size + coord.y) * size + coord.z) as usize
}

// Reads blocks inside the chunk from a dense grid, which is much cheaper than `source`, and the rest from `source`.
pub(super) struct GridView<'a, S: BlockSource> {
    pub(super) size: i32,
    pub(super) blocks: &'a [BlockType],
    pub(super) source: &'a S,
}

impl<S: BlockSource> GridView<'_, S> {
    pub(super) fn contains(&self, coord: IVec3) -> bool {
        coord.min_element() >= 0 && coord.max_element() < self.size
    }
}

impl<S: BlockSource> BlockSource for GridView<'_, S> {
    fn block(&self, coord: IVec3) -> BlockType {
        if self.contains(coord) {
            self.blocks[grid_index(self.size, coord)]
        } else {
            self.source.block(coord)
        }
    }

    fn terrain(&self, coord: IVec3) -> BlockType {
        if self.contains(coord) {
            self.blocks[grid_index(self.size, coord)]
        } else {
            self.source.terrain(coord)
        }
    }

    fn non_air(&self) -> Vec<(IVec3, BlockType)> {
        self.source.non_air()
    }

    fn surface_top(&self, coord: IVec3) -> Option<f32> {
        self.source.surface_top(coord)
    }

    fn has_surface_tops(&self) -> bool {
        self.source.has_surface_tops()
    }

    fn canopy_shade(&self, position: Vec3) -> f32 {
        self.source.canopy_shade(position)
    }

    fn forest_shade(&self, position: Vec3) -> f32 {
        self.source.forest_shade(position)
    }

    fn ground(&self, x: i32, z: i32) -> Option<Tile> {
        self.source.ground(x, z)
    }

    fn leaf_tint(&self, coord: IVec3) -> Vec3 {
        self.source.leaf_tint(coord)
    }

    fn tree_look(&self, coord: IVec3) -> Option<TreeLook> {
        self.source.tree_look(coord)
    }

    fn tree_boxes(&self) -> &[TreeBox] {
        self.source.tree_boxes()
    }

    fn has_skirts(&self) -> bool {
        self.source.has_skirts()
    }

    fn skirt_cells(&self, x: i32, z: i32) -> i32 {
        self.source.skirt_cells(x, z)
    }
}

/// `source` with tree logs and leaves read as air so the mesher draws no cubes; `logs` and `leaves` keep them.
pub(super) struct TreeFaces<'a, S: BlockSource> {
    source: &'a S,
    hide: bool,
    pub(super) logs: Vec<IVec3>,
    pub(super) leaves: Vec<IVec3>,
    rest: Vec<(IVec3, BlockType)>,
}

impl<'a, S: BlockSource> TreeFaces<'a, S> {
    pub(super) fn new(source: &'a S, hide: bool) -> Self {
        let mut logs = Vec::new();
        let mut leaves = Vec::new();
        let mut rest = source.non_air();
        if hide {
            rest.retain(|&(coord, block)| {
                match block {
                    BlockType::Log => logs.push(coord),
                    BlockType::Leaves => leaves.push(coord),
                    _ => {}
                }
                !matches!(block, BlockType::Log | BlockType::Leaves)
            });
        }
        Self {
            source,
            hide,
            logs,
            leaves,
            rest,
        }
    }
}

impl<S: BlockSource> TreeFaces<'_, S> {
    pub(super) fn is_log(&self, coord: IVec3) -> bool {
        self.source.block(coord) == BlockType::Log
    }

    pub(super) fn is_leaf(&self, coord: IVec3) -> bool {
        self.source.block(coord) == BlockType::Leaves
    }

    /// Whether a leaf beside `coord` could be seen from it: air or a plant there.
    pub(super) fn is_open(&self, coord: IVec3) -> bool {
        let block = self.source.block(coord);
        block == BlockType::Air || block.is_flora()
    }
}

impl<S: BlockSource> BlockSource for TreeFaces<'_, S> {
    fn block(&self, coord: IVec3) -> BlockType {
        match self.source.block(coord) {
            BlockType::Log | BlockType::Leaves if self.hide => BlockType::Air,
            block => block,
        }
    }

    fn terrain(&self, coord: IVec3) -> BlockType {
        match self.source.terrain(coord) {
            BlockType::Log | BlockType::Leaves if self.hide => BlockType::Air,
            block => block,
        }
    }

    fn non_air(&self) -> Vec<(IVec3, BlockType)> {
        self.rest.clone()
    }

    fn plants(&self) -> &[(IVec3, BlockType)] {
        self.source.plants()
    }

    fn surface_top(&self, coord: IVec3) -> Option<f32> {
        self.source.surface_top(coord)
    }

    fn water_surface_top(&self, coord: IVec3) -> Option<f32> {
        self.source.water_surface_top(coord)
    }

    fn water_level(&self, x: i32, z: i32) -> Option<f32> {
        self.source.water_level(x, z)
    }

    fn water_block_level(&self, x: i32, z: i32) -> Option<f32> {
        self.source.water_block_level(x, z)
    }

    fn water_hush(&self, x: i32, z: i32) -> bool {
        self.source.water_hush(x, z)
    }

    fn water_calm(&self, x: i32, z: i32) -> f32 {
        self.source.water_calm(x, z)
    }

    fn water_sheet(&self, x: i32, z: i32) -> bool {
        self.source.water_sheet(x, z)
    }

    fn flowing(&self, x: i32, z: i32) -> bool {
        self.source.flowing(x, z)
    }

    fn spring_pool(&self, x: i32, z: i32) -> bool {
        self.source.spring_pool(x, z)
    }

    fn has_surface_tops(&self) -> bool {
        self.source.has_surface_tops()
    }

    fn canopy_shade(&self, position: Vec3) -> f32 {
        self.source.canopy_shade(position)
    }

    fn forest_shade(&self, position: Vec3) -> f32 {
        self.source.forest_shade(position)
    }

    fn ground(&self, x: i32, z: i32) -> Option<Tile> {
        self.source.ground(x, z)
    }

    fn neighbourhood(&self) -> Option<&[BlockType]> {
        self.source.neighbourhood()
    }

    fn leaf_tint(&self, coord: IVec3) -> Vec3 {
        self.source.leaf_tint(coord)
    }

    fn tree_look(&self, coord: IVec3) -> Option<TreeLook> {
        self.source.tree_look(coord)
    }

    fn tree_boxes(&self) -> &[TreeBox] {
        self.source.tree_boxes()
    }

    fn has_skirts(&self) -> bool {
        self.source.has_skirts()
    }

    fn skirt_cells(&self, x: i32, z: i32) -> i32 {
        self.source.skirt_cells(x, z)
    }
}
