use super::buffers::{ChunkMeshes, GrassTint, MeshStyle, TEXTURE_MAX_CELL_SIZE};
use super::canopy::{
    Canopy, BOX_CROWN_CELL, CANOPY_CELL, CANOPY_SHADE, CANOPY_SHADE_SPAN,
    FOREST_COVER, FOREST_DARKEN, TREE_MAX_CELL, TRUNK_MAX_CELL,
};
use super::chunk::{plant_at, sky_above, trees_may_reach};
use super::mesh::mesh_blocks;
use super::source::{water_depth, BlockSource, BoxFaces, BoxShape, TreeBox};
use super::terrain::{
    block_gradient, column_block, face_slope, freeze_cell, ground_top, is_solid, rocked,
    under_grass, underwater,
};
use crate::chunk::CHUNK_SIZE;
use crate::generate::columns::ColumnGrid;
use crate::generate::columns::COARSE_CELL;
use crate::generate::light::SkyLight;
use crate::generate::region_store::{HeightSampler, RegionStore};
use crate::generate::rocks::{rocks_near, Rock, ROCK_MAX_CELL};
use crate::growth::{Growth, Plant, PLANT_MAX_CELL};
use crate::generate::trees::grows_into;
use crate::generate::trees::trees_near;
use crate::generate::trees::Tree;
use crate::generate::trees::TreeGround;
use crate::generate::trees::TreeTints;
use crate::lod::{FloraFade, LodKey};
use bevy::math::I64Vec2;
use bevy::math::I64Vec3;
use bevy::math::IVec3;
use bevy::math::Vec3;
use ochre_base::biome::{BiomeId, Biomes};
use ochre_base::block::{BlockType, Face};
use crate::generate::region_store::{bed_top, stamp_fits, water_block_top};
use ochre_base::terrain_source::{TerrainSample, TerrainSource, WaterKind};
use ochre_base::WATER_LEVEL;
use std::cell::LazyCell;
use std::collections::HashSet;
use std::sync::Arc;

// A skirt hangs this many cells under its edge, more on steep ground to the max: coarser neighbours sit lower.
pub(crate) const SKIRT_CELLS: i32 = 3;
pub(crate) const MAX_SKIRT_CELLS: i32 = 40;

pub(super) struct LodBlocks {
    pub(super) size: i32,
    pub(super) cells: Vec<BlockType>,
    // the ground's height in blocks under each padded column, ground being below it
    pub(super) tops: Vec<i64>,
    // the height of the water over each padded column, empty when the sea's everywhere
    pub(super) water_tops: Vec<i64>,
    // the node's lowest block and cell size, to place `tops` among the cells
    pub(super) base_y: i64,
    pub(super) cell: i64,
    // `surface_top` for each padded cell, worked out once since meshing asks for every face
    pub(super) surface_tops: Vec<Option<f32>>,
    pub(super) any_surface_tops: bool,
    // the top of each padded column's canopy in blocks, `i64::MIN` where it has none, or empty with no canopies at all
    pub(super) canopy_tops: Vec<i64>,
    // each column's ground height before rounding, empty when not known
    pub(super) ground_heights: Vec<f32>,
    // how much of each padded column's ground forest covers, 0..1, or empty where trees are real
    pub(super) forest: Vec<f32>,
    pub(super) boxes: Vec<TreeBox>,
    // the trees whose leaves are among the cells
    pub(super) trees: TreeTints,
    // the flora full detail grows over the node, see `BlockSource::plants`
    pub(super) plants: Vec<(IVec3, BlockType)>,
}

// The ground a coarse node's trees stand on, read from its grid of columns.
pub(super) struct GridGround<'a> {
    pub(super) grid: &'a ColumnGrid,
    pub(super) noise: &'a dyn TerrainSource,
    pub(super) base: I64Vec2,
    pub(super) cell: i64,
    pub(super) size: i32,
    // the last point sampled, which trees ask about several times over
    pub(super) last: Option<(i64, i64, TerrainSample)>,
    pub(super) growth: &'a dyn Growth,
}

impl GridGround<'_> {
    fn sample(&mut self, x: i64, z: i64) -> TerrainSample {
        match self.last {
            Some((lx, lz, sample)) if (lx, lz) == (x, z) => sample,
            _ => {
                let sample = self.noise.sample(x as f64, z as f64);
                self.last = Some((x, z, sample));
                sample
            }
        }
    }

    pub(super) fn column(&self, x: i64, z: i64) -> (i32, i32) {
        let index = |world: i64, base: i64| {
            ((world - base).div_euclid(self.cell) as i32).clamp(-1, self.size)
        };
        (index(x, self.base.x), index(z, self.base.y))
    }
}

// Whether a tree grows comes from noise at its exact position, as in full detail, so every level grows the same trees.
impl TreeGround for GridGround<'_> {
    fn trees(&mut self, x: i64, z: i64) -> f64 {
        // stored as a byte
        (self.sample(x, z).trees * 255.0).round() / 255.0
    }

    fn height(&mut self, x: i64, z: i64) -> f64 {
        // stored as a float
        self.sample(x, z).height as f32 as f64
    }

    fn biome(&mut self, x: i64, z: i64) -> BiomeId {
        self.sample(x, z).biome
    }

    fn growth(&self) -> &dyn Growth {
        self.growth
    }

    // From the climate alone, far cheaper than `trees`' terrain; the density byte can round it up by half a step.
    fn rules_out(&mut self, x: i64, z: i64, chance: f64) -> bool {
        chance >= self.noise.tree_bound(x as f64, z as f64) + 1.0 / 255.0
    }

    // From the exact samples, as the regions full detail reads are made from them.
    fn shore_top(&mut self, x: i64, z: i64) -> i64 {
        let tops = |x: i64, z: i64| {
            let sample = self.noise.sample(x as f64, z as f64);
            let surface = if sample.water_kind == WaterKind::None {
                f32::NEG_INFINITY
            } else {
                sample.water_surface
            };
            let top = if surface.is_finite() { water_block_top(surface) } else { WATER_LEVEL };
            (top, bed_top(sample.height as f32, surface))
        };
        let (own, height) = tops(x, z);
        crate::generate::columns::shore_top(own, height, |dx, dz| {
            let (top, ground) = tops(x + dx, z + dz);
            (top > ground).then_some(top)
        })
    }

    fn base_height(&mut self, x: i64, z: i64) -> i64 {
        let (cx, cz) = self.column(x, z);
        self.grid.height(cx, cz).round() as i64
    }
}

impl LodBlocks {
    // The padded column under a mesh position; an edge vertex reads the far side's, close enough for a gradient.
    pub(super) fn column_at(&self, position: Vec3) -> usize {
        let column = |c: f32| ((c + 0.5).floor() as i32).clamp(-1, self.size);
        Self::column(self.size, column(position.x), column(position.z))
    }

    #[cfg(test)]
    pub(super) fn sample(regions: &RegionStore, key: LodKey) -> Self {
        Self::sample_with(regions, key, false)
    }

    // With the plants full detail grows over it, when `plants` and its cells are narrow enough (`FLORA_MAX_CELL`).
    pub(super) fn sample_with(regions: &RegionStore, key: LodKey, plants: bool) -> Self {
        if key.cell_size() >= COARSE_CELL {
            Self::sample_coarse(regions, key)
        } else {
            Self::sample_regions(regions, key, plants && key.cell_size() <= FLORA_MAX_CELL)
        }
    }

    // From noise at each cell's centre: real trees where cells are narrow enough, forests as a ground tint where not.
    pub(super) fn sample_coarse(regions: &RegionStore, key: LodKey) -> Self {
        let size = CHUNK_SIZE as i32;
        let padded = (size + 2) as usize;
        let cell = key.cell_size();
        let base = key.min_block();
        let mut cells = vec![BlockType::Air; padded * padded * padded];
        let mut tops = vec![0; padded * padded];
        let mut water_tops = vec![WATER_LEVEL; padded * padded];
        let mut ground_heights = vec![0.0; padded * padded];
        let mut canopy_tops = vec![i64::MIN; padded * padded];
        let mut boxes = Vec::new();
        let grid = regions.column_grid(key);
        let noise = regions.terrain();
        let real_trees = cell <= TREE_MAX_CELL;
        let mut forest = if real_trees {
            Vec::new()
        } else {
            vec![0.0; padded * padded]
        };
        let (mut lowest, mut highest) = (i64::MAX, i64::MIN);

        for cx in -1..=size {
            for cz in -1..=size {
                let exact_height = grid.height(cx, cz);
                let height = grid.ground_top(cx, cz);
                ground_heights[Self::column(size, cx, cz)] = exact_height as f32;
                (lowest, highest) = (lowest.min(height), highest.max(height));
                let gradient = grid.gradient(cx, cz);
                let biome = grid.biome(cx, cz);
                let world_x = base.x + cx as i64 * cell + cell / 2;
                let world_z = base.z + cz as i64 * cell + cell / 2;
                let gradient = block_gradient(
                    noise.biomes(),
                    biome,
                    noise.seed(),
                    world_x,
                    world_z,
                    gradient,
                    noise.valley_wall(world_x as f64, world_z as f64) as f64,
                );
                let gradient =
                    face_slope(gradient, grid.gradient(cx, cz), grid.exposed(cx, cz), cell);
                let temperature = noise.temperature(world_x as f64, world_z as f64);
                let water_top = grid.water_top(cx, cz);
                water_tops[Self::column(size, cx, cz)] = water_top;
                let ground = column_block(
                    noise.biomes(),
                    biome,
                    height - 1,
                    height,
                    gradient,
                    temperature,
                    water_top,
                );
                tops[Self::column(size, cx, cz)] = ground_top(height);
                if !real_trees && ground == BlockType::Grass {
                    forest[Self::column(size, cx, cz)] =
                        (grid.trees(cx, cz) * FOREST_COVER).min(1.0) as f32;
                }
                let mut rock = None;
                fill_column(
                    &mut cells,
                    noise.biomes(),
                    (base, cell),
                    (cx, cz),
                    biome,
                    (height, gradient, temperature, water_top, water_top),
                    &mut |y| {
                        rock.get_or_insert_with(|| noise.rock_column(world_x, world_z))
                            .at(y)
                    },
                );
            }
        }
        if real_trees {
            let span = (size + 1) as i64 * cell;
            if trees_may_reach(base.y - cell, base.y + span, lowest, highest) {
                let min = I64Vec2::new(base.x, base.z) - cell;
                let mut ground = GridGround {
                    grid: &grid,
                    noise,
                    base: I64Vec2::new(base.x, base.z),
                    cell,
                    size,
                    last: None,
                    growth: regions.growth(),
                };
                let mut trees = trees_near(noise, &mut ground, min, min + span + cell);
                trees.retain(|t| regions.draws_far_tree(I64Vec2::new(t.base.x, t.base.z)));
                if cell <= ROCK_MAX_CELL {
                    for rock in rocks_near(noise, &mut ground, min, min + span + cell, cell) {
                        plant_rock(&mut cells, base, cell, &rock);
                    }
                }
                plant_stamp(regions, &mut cells, base, cell);
                let canopy = (cell >= CANOPY_CELL).then(|| Canopy::new(&trees, base, cell, size));
                if let Some(canopy) = &canopy {
                    forest = canopy.cover.clone();
                    boxes = canopy.boxes(&ground_heights, base, cell, size);
                }
                // trees in a canopy are drawn as part of it
                let in_canopy = |tree: &Tree| {
                    canopy
                        .as_ref()
                        .is_some_and(|c| c.covers(tree, base, cell, size))
                };
                // past the canopy's cells a lone crown is under a pixel, and the ground is tinted for it
                let lone_trees = cell < CANOPY_CELL;
                for tree in trees.iter().filter(|t| lone_trees && !in_canopy(t)) {
                    // each tree's boxes are drawn by the one node its base is in
                    let at = (tree.base - base).div_euclid(I64Vec3::splat(cell));
                    if at.cmpge(I64Vec3::ZERO).all() && at.cmplt(I64Vec3::splat(size as i64)).all()
                    {
                        boxes.extend(far_boxes(tree, base, cell));
                    }
                    if cell < BOX_CROWN_CELL {
                        plant_tree(&mut cells, base, cell, tree);
                    }
                }
                if cell <= PLANT_MAX_CELL {
                    boxes.extend(node_plants(regions, &mut ground, (min, min + span + cell), base, cell, size));
                }
            }
            // leaves darken down from the top of each column's highest, see `canopy_shade`
            for cx in -1..=size {
                for cz in -1..=size {
                    let top = (-1..=size).rev().find(|&cy| {
                        cells[Self::index(size, IVec3::new(cx, cy, cz))] == BlockType::Leaves
                    });
                    if let Some(cy) = top {
                        canopy_tops[Self::column(size, cx, cz)] = base.y + (cy as i64 + 1) * cell;
                    }
                }
            }
        }
        Self {
            ground_heights,
            water_tops,
            canopy_tops,
            forest,
            boxes,
            ..Self::new(size, cells, tops, base.y, cell)
        }
    }

    // From full-detail regions, with real trees.
    pub(super) fn sample_regions(regions: &RegionStore, key: LodKey, plants: bool) -> Self {
        let size = CHUNK_SIZE as i32;
        let padded = (size + 2) as usize;
        let cell = key.cell_size();
        let base = key.min_block();
        let mut cells = vec![BlockType::Air; padded * padded * padded];
        let mut tops = vec![0; padded * padded];
        let mut ground_heights = vec![0.0; padded * padded];
        let mut water_tops = vec![WATER_LEVEL; padded * padded];
        let mut heights = regions.sampler();
        let noise = regions.terrain();
        let biomes = noise.biomes();
        let (mut lowest, mut highest) = (i64::MAX, i64::MIN);

        // the water over every block a bank looks at, where it stands over its ground, as chunks read it
        let reach = crate::generate::columns::SHORE_REACH;
        let low = I64Vec2::new(base.x, base.z) - cell + cell / 2 - reach;
        let span = (size as i64 + 1) * cell + 2 * reach + 1;
        let wet: Vec<Option<i64>> = (0..span * span)
            .map(|n| {
                let (x, z) = (low.x + n / span, low.y + n % span);
                let top = heights.water_top(x, z);
                (top > heights.ground_top(x, z)).then_some(top)
            })
            .collect();
        for cx in -1..=size {
            for cz in -1..=size {
                let world_x = base.x + cx as i64 * cell + cell / 2;
                let world_z = base.z + cz as i64 * cell + cell / 2;
                let exact_height = heights.height(world_x, world_z);
                let column_height = heights.ground_top(world_x, world_z);
                ground_heights[Self::column(size, cx, cz)] = exact_height as f32;
                (lowest, highest) = (lowest.min(column_height), highest.max(column_height));
                let (gradient_x, gradient_z) = heights.gradient(world_x, world_z);
                let combined_gradient = gradient_x.abs() + gradient_z.abs();
                let biome = heights.biome(world_x, world_z);
                let combined_gradient = block_gradient(
                    biomes,
                    biome,
                    noise.seed(),
                    world_x,
                    world_z,
                    combined_gradient,
                    noise.valley_wall(world_x as f64, world_z as f64) as f64,
                );
                let lowest_beside = [(cell, 0), (-cell, 0), (0, cell), (0, -cell)]
                    .map(|(dx, dz)| heights.ground_top(world_x + dx, world_z + dz))
                    .into_iter()
                    .min()
                    .unwrap_or(column_height);
                let combined_gradient = face_slope(
                    combined_gradient,
                    gradient_x.abs() + gradient_z.abs(),
                    (column_height - lowest_beside).max(0),
                    cell,
                );
                let temperature = noise.temperature(world_x as f64, world_z as f64);
                let water_top = heights.water_top(world_x, world_z);
                water_tops[Self::column(size, cx, cz)] = water_top;
                // a bank's sand, as full detail lays it (`TreeGround::shore_top`); coarse cells are wider than the beach
                let shore_top = crate::generate::columns::shore_top(water_top, column_height, |dx, dz| {
                    wet[((world_x + dx - low.x) * span + world_z + dz - low.y) as usize]
                });

                tops[Self::column(size, cx, cz)] = ground_top(column_height);
                let mut rock = None;
                fill_column(
                    &mut cells,
                    biomes,
                    (base, cell),
                    (cx, cz),
                    biome,
                    (column_height, combined_gradient, temperature, water_top, shore_top),
                    &mut |y| {
                        rock.get_or_insert_with(|| noise.rock_column(world_x, world_z))
                            .at(y)
                    },
                );
            }
        }

        let span = (size + 1) as i64 * cell;
        let mut trees = Vec::new();
        let mut rocks = Vec::new();
        let mut stemmed = Vec::new();
        if trees_may_reach(base.y - cell, base.y + span, lowest, highest) {
            let min = I64Vec2::new(base.x, base.z) - cell;
            if (2..=PLANT_MAX_CELL).contains(&cell) {
                stemmed = node_plants(regions, &mut heights, (min, min + span + cell), base, cell, size);
            }
            trees = trees_near(regions.terrain(), &mut heights, min, min + span + cell);
            trees.retain(|t| regions.draws_far_tree(I64Vec2::new(t.base.x, t.base.z)));
            for tree in &trees {
                plant_tree(&mut cells, base, cell, tree);
            }
            if cell <= ROCK_MAX_CELL {
                rocks = rocks_near(regions.terrain(), &mut heights, min, min + span + cell, cell);
                for rock in &rocks {
                    plant_rock(&mut cells, base, cell, rock);
                }
            }
            plant_stamp(regions, &mut cells, base, cell);
        }

        // each tree is drawn by the node its base is in, as the planted cells it stands in draw nothing
        let boxes = if cell >= 2 {
            trees
                .iter()
                .filter(|tree| {
                    let at = (tree.base - base).div_euclid(I64Vec3::splat(cell));
                    at.cmpge(I64Vec3::ZERO).all() && at.cmplt(I64Vec3::splat(size as i64)).all()
                })
                .flat_map(|tree| far_boxes(tree, base, cell))
                .chain(stemmed)
                .collect()
        } else {
            Vec::new()
        };
        let plants = if plants { far_plants(regions, &mut heights, key, &trees, &rocks) } else { Vec::new() };
        Self {
            ground_heights,
            water_tops,
            trees: TreeTints::new(&trees, base, cell),
            boxes,
            plants,
            ..Self::new(size, cells, tops, base.y, cell)
        }
    }

    pub(super) fn new(
        size: i32,
        cells: Vec<BlockType>,
        tops: Vec<i64>,
        base_y: i64,
        cell: i64,
    ) -> Self {
        let mut blocks = Self {
            size,
            cells,
            tops,
            water_tops: Vec::new(),
            base_y,
            cell,
            surface_tops: Vec::new(),
            any_surface_tops: false,
            canopy_tops: Vec::new(),
            ground_heights: Vec::new(),
            forest: Vec::new(),
            boxes: Vec::new(),
            trees: TreeTints::default(),
            plants: Vec::new(),
        };
        blocks.surface_tops = vec![None; blocks.cells.len()];
        for x in -1..=size {
            for z in -1..=size {
                for y in -1..=size {
                    let coord = IVec3::new(x, y, z);
                    blocks.surface_tops[Self::index(size, coord)] = blocks.find_surface_top(coord);
                }
            }
        }
        blocks.any_surface_tops = blocks.surface_tops.iter().any(Option::is_some);
        blocks
    }

    // Whether the ground's top lands inside the cell at `coord`, which is solid.
    pub(super) fn ground_tops_out_in(&self, coord: IVec3) -> bool {
        let top = self.tops[Self::column(self.size, coord.x, coord.z)];
        let bottom = self.base_y + coord.y as i64 * self.cell;
        bottom < top && top < bottom + self.cell && is_solid(self.raw(coord))
    }

    // The water's real surface in the cell it ends in, when that's under the cell's top.
    pub(super) fn find_water_surface_top(&self, coord: IVec3) -> Option<f32> {
        if self.raw(coord) != BlockType::Water || self.raw(coord + IVec3::Y) == BlockType::Water {
            return None;
        }
        let column = Self::column(
            self.size,
            coord.x.clamp(-1, self.size),
            coord.z.clamp(-1, self.size),
        );
        let top = *self.water_tops.get(column)?;
        let bottom = self.base_y + coord.y as i64 * self.cell;
        (bottom < top && top < bottom + self.cell)
            .then(|| (top - bottom) as f32 / self.cell as f32 - 0.5)
    }

    pub(super) fn surface_top(&self, coord: IVec3) -> Option<f32> {
        let coord = coord.clamp(IVec3::splat(-1), IVec3::splat(self.size));
        self.surface_tops[Self::index(self.size, coord)]
    }

    pub(super) fn column(size: i32, cx: i32, cz: i32) -> usize {
        let padded = size + 2;
        ((cx + 1) * padded + cz + 1) as usize
    }

    // The ground's surface cell is solid however little it fills, topped at its real height; only under open air.
    pub(super) fn find_surface_top(&self, coord: IVec3) -> Option<f32> {
        let top = self.tops[Self::column(self.size, coord.x, coord.z)];
        let bottom = self.base_y + coord.y as i64 * self.cell;
        if !(bottom < top && top < bottom + self.cell) {
            return None;
        }
        let ground = !matches!(
            self.raw(coord),
            BlockType::Air | BlockType::Water | BlockType::Log
        );
        let beside_water = [IVec3::X, IVec3::NEG_X, IVec3::Z, IVec3::NEG_Z]
            .iter()
            .any(|&side| self.raw(coord + side) == BlockType::Water);
        if !ground || beside_water || self.raw(coord + IVec3::Y) != BlockType::Air {
            return None;
        }
        Some((top - self.base_y) as f32 / self.cell as f32 - 0.5)
    }

    pub(super) fn index(size: i32, coord: IVec3) -> usize {
        let padded = (size + 2) as usize;
        let c = (coord + IVec3::ONE).as_uvec3();
        (c.x as usize * padded + c.z as usize) * padded + c.y as usize
    }

    pub(super) fn raw(&self, coord: IVec3) -> BlockType {
        let coord = coord.clamp(IVec3::splat(-1), IVec3::splat(self.size));
        self.cells[Self::index(self.size, coord)]
    }
}

impl BlockSource for LodBlocks {
    fn plants(&self) -> &[(IVec3, BlockType)] {
        &self.plants
    }

    fn terrain(&self, coord: IVec3) -> BlockType {
        self.raw(coord)
    }

    fn surface_top(&self, coord: IVec3) -> Option<f32> {
        LodBlocks::surface_top(self, coord)
    }

    fn water_surface_top(&self, coord: IVec3) -> Option<f32> {
        self.find_water_surface_top(coord)
    }

    fn has_surface_tops(&self) -> bool {
        self.any_surface_tops
    }

    fn leaf_tint(&self, coord: IVec3) -> Vec3 {
        self.trees.at(coord)
    }

    fn tree_boxes(&self) -> &[TreeBox] {
        &self.boxes
    }

    fn has_skirts(&self) -> bool {
        true
    }

    // more the steeper its ground
    fn skirt_cells(&self, x: i32, z: i32) -> i32 {
        let top = |x: i32, z: i32| {
            self.tops[Self::column(self.size, x.clamp(-1, self.size), z.clamp(-1, self.size))]
        };
        let here = top(x, z);
        let rise = [(1, 0), (-1, 0), (0, 1), (0, -1)]
            .iter()
            .map(|&(dx, dz)| (here - top(x + dx, z + dz)).abs())
            .max()
            .unwrap_or(0);
        (SKIRT_CELLS + (2 * rise / self.cell) as i32).min(MAX_SKIRT_CELLS)
    }

    // the seabed's real depth, not the cells' count, so deep colour shades smoothly however coarse they are
    fn water_depth_blocks(&self, coord: IVec3) -> f32 {
        if water_depth(self, coord) == 0 {
            return 0.0;
        }
        let column = Self::column(
            self.size,
            coord.x.clamp(-1, self.size),
            coord.z.clamp(-1, self.size),
        );
        let ground = self
            .ground_heights
            .get(column)
            .copied()
            .unwrap_or(self.tops[column] as f32);
        let top = self.water_tops.get(column).copied().unwrap_or(WATER_LEVEL);
        (top as f32 - ground).max(1.0)
    }

    fn forest_shade(&self, position: Vec3) -> f32 {
        if self.forest.is_empty() {
            return 1.0;
        }
        1.0 - (1.0 - FOREST_DARKEN) * self.forest[self.column_at(position)]
    }

    fn canopy_shade(&self, position: Vec3) -> f32 {
        if self.canopy_tops.is_empty() {
            return 1.0;
        }
        let top = self.canopy_tops[self.column_at(position)];
        if top == i64::MIN {
            return 1.0;
        }
        let y = self.base_y as f32 + (position.y + 0.5) * self.cell as f32;
        1.0 - CANOPY_SHADE * ((top as f32 - y) / CANOPY_SHADE_SPAN).clamp(0.0, 1.0)
    }

    fn block(&self, coord: IVec3) -> BlockType {
        let coord = coord.clamp(IVec3::splat(-1), IVec3::splat(self.size));
        let block = self.raw(coord);
        let outside = |c: i32| c < 0 || c >= self.size;
        if outside(coord.x) || outside(coord.z) {
            // the wall hangs from this node's own surface edge, or a coarser neighbour with lower ground would leave a gap
            let inner = IVec3::new(
                coord.x.clamp(0, self.size - 1),
                coord.y,
                coord.z.clamp(0, self.size - 1),
            );
            let depth = self.skirt_cells(inner.x, inner.z);
            for cell in [inner, coord] {
                if is_solid(self.raw(cell)) {
                    for dy in 1..=depth {
                        let above = self.raw(cell + IVec3::new(0, dy, 0));
                        if !is_solid(above) {
                            return above;
                        }
                    }
                }
            }
            // ground may run up into the node above, so cells within skirt depth of its top count; buried nodes grow no walls
            let ground = self.tops[Self::column(self.size, inner.x, inner.z)];
            let bottom = self.base_y + inner.y as i64 * self.cell;
            if is_solid(self.raw(inner)) && bottom + self.cell > ground - depth as i64 * self.cell {
                return BlockType::Air;
            }
        }
        // full detail can have the ground a block below a surface cell in the node above, so lid it
        if coord.y == self.size
            && !outside(coord.x)
            && !outside(coord.z)
            && self.ground_tops_out_in(coord)
        {
            return BlockType::Air;
        }
        block
    }

    fn non_air(&self) -> Vec<(IVec3, BlockType)> {
        let mut result = Vec::new();
        for x in 0..self.size {
            for z in 0..self.size {
                for y in 0..self.size {
                    let coord = IVec3::new(x, y, z);
                    let block = self.raw(coord);
                    if block != BlockType::Air {
                        result.push((coord, block));
                    }
                }
            }
        }
        result
    }
}

/// The node's meshes, with the tallest of full detail's flora where `flora` says it lasts out into the node.
pub fn generate_lod_mesh(regions: Arc<RegionStore>, key: LodKey, flora: Option<FloraFade>) -> Option<ChunkMeshes> {
    let cell_size = key.cell_size();
    // matches `lod_transform`
    let origin = key.min_block().as_vec3() + Vec3::splat(0.5 * cell_size as f32 - 0.5);
    let tint = GrassTint::new(&regions, origin, cell_size as f32);
    let blocks = LodBlocks::sample_with(&regions, key, flora.is_some());
    let top = key.min_block().y + (blocks.size as i64 + 1) * cell_size;
    // the padded cells are already in `SkyLight::index` order
    let light = LazyCell::new(|| {
        let opacity = blocks.cells.iter().map(BlockType::light_opacity).collect();
        SkyLight::new(
            IVec3::splat(-1),
            IVec3::splat(blocks.size + 2),
            sky_above(top, cell_size),
            opacity,
        )
    });
    let textured = cell_size <= TEXTURE_MAX_CELL_SIZE;
    // untextured leaves draw solid, textured ones are past `INNER_LEAVES_REACH` with holes filled: both hide leaves
    let meshes = mesh_blocks(
        &blocks,
        cell_size,
        MeshStyle {
            ambient_occlusion: true,
            textured,
            // lone trees are drawn from their boxes, and the cells they are planted in only shade the ground
            tree_shapes: true,
            far_flora: flora,
        },
        &tint,
        &light,
    );
    meshes.has_geometry().then_some(meshes)
}

// The widest cells a node draws flora in: level 1's, since `FloraFade::end` falls within its reach.
const FLORA_MAX_CELL: i64 = 2;

// The plants full detail grows over the node `key`, from the same columns, each a block in the world and its plant.
fn far_plants(regions: &RegionStore, heights: &mut HeightSampler, key: LodKey, trees: &[Tree], rocks: &[Rock]) -> Vec<(IVec3, BlockType)> {
    let size = CHUNK_SIZE as i64;
    let (min, blocks) = (key.min_block(), size * key.cell_size());
    let noise = regions.terrain();
    // shortcut: trunk footprints and rocks count as bare, but a low bough over ground isn't bare in full detail
    let mut taken = HashSet::new();
    // a trunk's footprint takes its whole column, under a height no block has
    const TRUNK: i64 = i64::MIN;
    for tree in trees {
        let width = tree.width();
        taken.extend((0..width * width).map(|i| I64Vec3::new(tree.base.x + i % width, TRUNK, tree.base.z + i / width)));
    }
    let bounds = (IVec3::ZERO, IVec3::splat(blocks as i32 - 1));
    for rock in rocks {
        rock.plant(min, 1, bounds, |coord, _| {
            taken.insert(min + coord.as_i64vec3());
        });
    }
    let mut plants = Vec::new();
    for chunk in 0..key.cell_size() * key.cell_size() {
        let (cx, cz) = (min.x.div_euclid(size) + chunk % key.cell_size(), min.z.div_euclid(size) + chunk / key.cell_size());
        let columns = regions.chunk_columns(heights, cx, cz);
        let origin = (cx * size, cz * size);
        for (x, z) in (0..size).flat_map(|x| (0..size).map(move |z| (x, z))) {
            let at = I64Vec3::new(origin.0 + x, columns.height(x, z), origin.1 + z);
            if !(min.y..min.y + blocks).contains(&at.y) || taken.contains(&at.with_y(TRUNK)) || taken.contains(&at) {
                continue;
            }
            // shrubs and heath alone are blocks, which a node draws past the carpet's reach
            if let Some(plant) = plant_at(&columns, noise.biomes(), noise.seed(), trees, origin, (x, z)).and_then(|c| c.accent).filter(|&a| matches!(a, BlockType::Shrub | BlockType::Heath)) {
                plants.push((at.as_ivec3(), plant));
            }
        }
    }
    plants
}

// Plants `tree` into the node's padded `cells` where it may grow.
fn plant_tree(cells: &mut [BlockType], base: I64Vec3, cell: i64, tree: &Tree) {
    let size = CHUNK_SIZE as i32;
    tree.plant(base, cell, (IVec3::splat(-1), IVec3::splat(size)), |coord, block| {
        let at = &mut cells[LodBlocks::index(size, coord)];
        if grows_into(*at, block) {
            *at = block;
        }
    });
}

// Plants `rock` into the node's padded `cells` where it fits.
fn plant_rock(cells: &mut [BlockType], base: I64Vec3, cell: i64, rock: &Rock) {
    let size = CHUNK_SIZE as i32;
    rock.plant(base, cell, (IVec3::splat(-1), IVec3::splat(size)), |coord, block| {
        let at = &mut cells[LodBlocks::index(size, coord)];
        if rock.fits_into(*at) {
            *at = block;
        }
    });
}

fn plant_stamp(regions: &RegionStore, cells: &mut [BlockType], base: I64Vec3, cell: i64) {
    let size = CHUNK_SIZE as i32;
    regions.run_stamp(base, cell, (IVec3::splat(-1), IVec3::splat(size)), &mut |coord, block| {
        let at = &mut cells[LodBlocks::index(size, coord)];
        if stamp_fits(*at) {
            *at = block;
        }
    });
    let inside = -1..size + 1;
    let changes = regions.run_inlay(base, cell, (IVec3::splat(-1), IVec3::splat(size)), &|coord| {
        (inside.contains(&coord.x) && inside.contains(&coord.y) && inside.contains(&coord.z)).then(|| cells[LodBlocks::index(size, coord)])
    });
    for (coord, block) in changes {
        cells[LodBlocks::index(size, coord)] = block;
    }
}

// A lone tree in a node with lowest block `base` and `cell`-block cells: a trunk prism (to 8) and crown cards.
pub(super) fn far_boxes(tree: &Tree, base: I64Vec3, cell: i64) -> Vec<TreeBox> {
    let mesh_at = |block: Vec3| (block - base.as_vec3()) / cell as f32 - 0.5;
    let mut boxes = Vec::new();
    if (2..=TRUNK_MAX_CELL).contains(&cell) {
        let width = tree.width();
        let (min, max) = (
            tree.base.as_vec3(),
            (tree.base + I64Vec3::new(width, tree.trunk, width)).as_vec3(),
        );
        boxes.push(TreeBox {
            min: mesh_at(min),
            max: mesh_at(max),
            block: BlockType::Log,
            tint: Vec3::ONE,
            faces: BoxFaces::Sides,
            taper: 0.0,
            shape: BoxShape::Trunk {
                lean: tree.lean() / cell as f32,
                radius: tree.trunk_radius() / cell as f32,
            },
        });
    }
    for card in tree.far_cards(2.0 / cell as f64) {
        let at = tree.base.as_dvec3() + card.centre;
        let half = Vec3::splat(card.size / 2.0);
        boxes.push(TreeBox {
            min: mesh_at(at.as_vec3() - half),
            max: mesh_at(at.as_vec3() + half),
            block: BlockType::Leaves,
            tint: tree.tint(),
            faces: BoxFaces::All,
            taper: 0.0,
            shape: BoxShape::Card { facing: card.facing, shading: card.facing },
        });
    }
    boxes
}

// A plant on stems in a mesh with lowest block `base` and `cell`-block cells.
pub(super) fn plant_boxes(plant: Plant, base: I64Vec3, cell: i64) -> Vec<TreeBox> {
    let mesh_at = |block: Vec3| (block - base.as_vec3()) / cell as f32 - 0.5;
    let stems = plant.stems.into_iter().map(|stem| TreeBox {
        min: mesh_at(stem.foot - Vec3::new(stem.radius, 0.0, stem.radius)),
        max: mesh_at(stem.foot + Vec3::new(stem.radius, stem.height, stem.radius)),
        block: BlockType::Log,
        tint: stem.tint,
        faces: BoxFaces::Sides,
        taper: 0.0,
        shape: BoxShape::Trunk { lean: stem.lean / cell as f32, radius: stem.radius / cell as f32 },
    });
    let branches = plant.branches.into_iter().map(|branch| TreeBox {
        min: mesh_at(branch.foot),
        max: mesh_at(branch.foot),
        block: BlockType::Leaves,
        tint: branch.tint,
        faces: BoxFaces::All,
        taper: 0.0,
        shape: BoxShape::Branch {
            along: branch.along / cell as f32,
            across: branch.across / cell as f32,
            droop: branch.droop,
            shading: branch.shading,
            sprite: branch.sprite.tile(Face::Side),
            // one that arches far needs more to show it as a curve
            segments: if branch.droop > super::trees_mesh::ARCHED { 4 } else { 2 } / if cell == 1 { 1 } else { 2 },
        },
    });
    stems.chain(branches).collect()
}

// The plants on stems in the node with lowest block `base`, `size` cells of `cell` blocks each way, standing in columns `min..max`.
fn node_plants(regions: &RegionStore, ground: &mut impl TreeGround, (min, max): (I64Vec2, I64Vec2), base: I64Vec3, cell: i64, size: i32) -> Vec<TreeBox> {
    let (land, growth) = (regions.terrain(), regions.growth());
    let mut boxes = Vec::new();
    for at in growth.plants(land, min, max, cell) {
        if ground.wet(at.x, at.y) || !ground.holds_plants(at.x, at.y) {
            continue;
        }
        let foot = Vec3::new(at.x as f32 + 0.5, ground.height(at.x, at.y) as f32, at.y as f32 + 0.5);
        if in_node(foot, base, cell, size) {
            boxes.extend(plant_boxes(growth.plant(land, foot, cell), base, cell));
        }
    }
    boxes
}

// Whether `at`, in world blocks, is in the node with lowest block `base`, `size` cells of `cell` blocks each way.
fn in_node(at: Vec3, base: I64Vec3, cell: i64, size: i32) -> bool {
    let cell_at = ((at - base.as_vec3()) / cell as f32).floor();
    cell_at.cmpge(Vec3::ZERO).all() && cell_at.cmplt(Vec3::splat(size as f32)).all()
}

// Fills column (`cx`, `cz`) of the node at `base` given ground `height`, `gradient` and `temperature`.
fn fill_column(
    cells: &mut [BlockType],
    biomes: &Biomes,
    (base, cell): (I64Vec3, i64),
    (cx, cz): (i32, i32),
    biome: BiomeId,
    (height, gradient, temperature, water_top, shore_top): (i64, f64, f32, i64, i64),
    rock: &mut dyn FnMut(i64) -> BlockType,
) {
    let size = CHUNK_SIZE as i32;
    // the shore only picks the bank's material: water over dry ground is the column's own
    let block_at = |y| column_block(biomes, biome, y, height, gradient, temperature, if y < height { shore_top } else { water_top });
    let top = ground_top(height);
    for cy in -1..=size {
        let bottom = base.y + cy as i64 * cell;
        let middle = bottom + cell / 2;
        let mut block = under_grass(block_at(middle), middle, height, cell, false, 0, 0);
        // snow lies on the ground's top block only, which a cell's middle usually misses
        if block == BlockType::Grass
            && top > bottom
            && top <= bottom + cell
            && block_at(top - 1) == BlockType::Snow
        {
            block = BlockType::Snow;
        }
        block = freeze_cell(block, temperature, middle + cell / 2, (cell, water_top));
        let water = || freeze_cell(BlockType::Water, temperature, middle + cell / 2, (cell, water_top));
        if block == BlockType::Air && bottom < top {
            // the ground's own block fills the cell, except under water, which a cell's middle misses and would turn to sand
            block = if water_top > top && water_top > bottom { water() } else { block_at(top - 1) };
        } else if block == BlockType::Air && water_top > bottom && water_top > top {
            // water reaching under halfway into a cell over the ground is still water there, or the sand under it would show
            block = water();
        }
        block = rocked(block, || rock(middle));
        cells[LodBlocks::index(size, IVec3::new(cx, cy, cz))] =
            underwater(block, bottom, cell, (height, water_top));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ochre_base::biome::Biomes;

    // The cell each of `heights` puts at the water's surface and at the ground's top, for a cold column.
    fn column(temperature: f32, biome: &str, height: i64, water_top: i64) -> Vec<(i64, BlockType)> {
        let biomes = Biomes::new(1);
        let size = CHUNK_SIZE as i32;
        let (base, cell) = (I64Vec3::new(0, 64, 0), 4);
        let mut cells = vec![BlockType::Air; ((size + 2) as usize).pow(3)];
        let id = biomes.id(biome).unwrap();
        fill_column(
            &mut cells,
            &biomes,
            (base, cell),
            (0, 0),
            id,
            (height, 0.0, temperature, water_top, water_top),
            &mut |_| BlockType::Rock,
        );
        (-1..=size)
            .map(|cy| {
                let at = LodBlocks::index(size, IVec3::new(0, cy, 0));
                (base.y + cy as i64 * cell, cells[at])
            })
            .collect()
    }

    #[test]
    fn test_a_frozen_lakes_surface_cell_is_ice_not_water() {
        let cells = column(0.05, "glacier", 100, 105);
        let surface = cells.iter().find(|(bottom, _)| *bottom == 104).unwrap();
        assert_eq!(BlockType::Ice, surface.1, "{cells:?}");
    }

    #[test]
    fn test_a_lake_in_a_warm_climate_is_water_in_a_wide_cell() {
        let cells = column(0.6, "forest", 100, 105);
        let surface = cells.iter().find(|(bottom, _)| *bottom == 104).unwrap();
        assert_eq!(BlockType::Water, surface.1, "{cells:?}");
        assert!(
            cells.iter().all(|(_, block)| *block != BlockType::Ice),
            "{cells:?}"
        );
    }

    #[test]
    fn test_snow_on_the_ground_shows_in_a_wider_cell() {
        // cold enough for snowy grass over ground 104 high: top block (103) is in cell 100..104, middle (102) under it
        let cells = column(0.2, "forest", 104, 0);
        let surface = cells.iter().find(|(bottom, _)| *bottom == 100).unwrap();
        assert_eq!(BlockType::Snow, surface.1, "{cells:?}");
    }
}
