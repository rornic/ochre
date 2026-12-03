use std::{fmt::Debug, sync::Arc};

use bevy::prelude::Resource;
use bevy::{
    math::{I64Vec3, U16Vec3, Vec3},
    platform::collections::{HashMap, HashSet},
};

use crate::generate::region_store::{resident_cap_for, RegionStore};
use ochre_base::block::BlockType;
use ochre_base::terrain_source::TerrainSource;
use ochre_base::WorldBounds;

use crate::chunk::{ChunkCoordinate, ChunkData, CHUNK_SIZE};

// Blocks over the ground the player spawns.
const DEFAULT_SPAWN_LIFT: f32 = 20.0;

#[derive(Resource)]
pub struct World {
    seed: u32,
    pub bounds: WorldBounds,
    chunks: HashMap<ChunkCoordinate, Arc<ChunkData>>,
    // what lies below and above the world, which isn't generated, see `beyond_world`
    below: Arc<ChunkData>,
    above: Arc<ChunkData>,
    pub region_store: Arc<RegionStore>,
    spawn: Vec3,
    // blocks changed since `take_edits` was last asked, whose chunks need meshing again
    edits: Vec<I64Vec3>,
    // every change so far, put back over a chunk when it's generated again; memory only, not saved
    changed: HashMap<ChunkCoordinate, HashMap<U16Vec3, (BlockType, Option<u8>)>>,
    // blocks whose water may flow differently since `take_stirred`: changed ones and those beside them
    stirred: HashSet<I64Vec3>,
}

impl World {
    /// A world over `terrain`, spawning on its nearest lowland.
    pub fn with_terrain(seed: u32, region_distance: u32, terrain: Arc<dyn TerrainSource>) -> Self {
        let bounds = terrain.bounds();
        bounds.validate().expect("invalid world bounds");
        let (spawn_x, spawn_z, spawn_height) = terrain.find_spawn();
        let region_distance_blocks = region_distance as i64 * CHUNK_SIZE as i64;
        Self {
            seed,
            bounds,
            chunks: HashMap::new(),
            below: Arc::new(ChunkData::from_cells(std::iter::repeat_n(
                BlockType::Rock,
                (CHUNK_SIZE as usize).pow(3),
            ))),
            above: Arc::new(ChunkData::default()),
            region_store: Arc::new(
                RegionStore::new(terrain)
                    .with_resident_cap(resident_cap_for(region_distance_blocks)),
            ),
            spawn: Vec3::new(
                spawn_x as f32,
                spawn_height as f32 + DEFAULT_SPAWN_LIFT,
                spawn_z as f32,
            ),
            edits: Vec::new(),
            changed: HashMap::new(),
            stirred: HashSet::new(),
        }
    }

    /// A world over the same terrain and region cache with no chunks or edits, for a second reader of the map.
    pub fn sharing(&self) -> Self {
        Self {
            seed: self.seed,
            bounds: self.bounds,
            chunks: HashMap::new(),
            below: self.below.clone(),
            above: self.above.clone(),
            region_store: self.region_store.clone(),
            spawn: self.spawn,
            edits: Vec::new(),
            changed: HashMap::new(),
            stirred: HashSet::new(),
        }
    }

    /// This world with the player spawning over `x`, `z`, `lift` blocks above the ground.
    pub fn with_spawn(mut self, x: f64, z: f64, lift: Option<f64>) -> Self {
        let height = self.region_store.terrain().sample(x, z).height;
        let lift = lift.map_or(DEFAULT_SPAWN_LIFT, |lift| lift as f32);
        self.spawn = Vec3::new((x as i64) as f32, height as f32 + lift, (z as i64) as f32);
        self
    }

    pub fn seed(&self) -> u32 {
        self.seed
    }

    pub fn spawn(&self) -> Vec3 {
        self.spawn
    }

    pub fn insert_chunk(&mut self, coord: ChunkCoordinate, mut data: ChunkData) -> Arc<ChunkData> {
        for (&local, &(block, flow)) in self.changed.get(&coord).into_iter().flatten() {
            if block == BlockType::Water {
                data.set_flow_at(local, flow);
            } else {
                data.set_block_at(local, block);
            }
        }
        let data = Arc::new(data);
        self.chunks.insert(coord, data.clone());
        data
    }

    /// The chunk layers the world is generated in, from the bottom up.
    pub fn layers(bounds: WorldBounds) -> std::ops::Range<i64> {
        bounds.layers()
    }

    // Solid below the world and open sky above, so edge chunks still have neighbours to mesh against.
    fn chunk(&self, coord: ChunkCoordinate) -> Option<&Arc<ChunkData>> {
        let layers = Self::layers(self.bounds);
        if coord.0.y < layers.start {
            Some(&self.below)
        } else if coord.0.y >= layers.end {
            Some(&self.above)
        } else {
            self.chunks.get(&coord)
        }
    }

    pub fn get_chunk_data(&self, coord: ChunkCoordinate) -> Option<Arc<ChunkData>> {
        self.chunk(coord).cloned()
    }

    pub fn clear_chunk(&mut self, coord: ChunkCoordinate) {
        self.chunks.remove(&coord);
    }

    pub fn adjacent_chunk_data(&self, coord: ChunkCoordinate) -> Vec<Option<Arc<ChunkData>>> {
        coord
            .neighbors_26()
            .into_iter()
            .map(|c| self.get_chunk_data(c))
            .collect()
    }

    pub fn is_chunk_generated(&self, coord: ChunkCoordinate) -> bool {
        self.chunk(coord).is_some()
    }

    /// Whether the chunk and the chunks against its faces are all opaque, so it has no faces to draw.
    pub fn is_chunk_buried(&self, coord: ChunkCoordinate) -> bool {
        let opaque = |c| self.chunk(c).is_some_and(|data| data.opaque());
        opaque(coord) && coord.adjacent().into_iter().all(opaque)
    }

    /// The block at `block`, or air in a chunk not generated yet.
    /// Whether a point is under the water's drawn surface (`WATER_SURFACE` into its top block): the one test the view's murk and the ambience's underwater sound share, so they change together.
    pub fn under_water(&self, at: bevy::math::Vec3) -> bool {
        let block = at.round().as_i64vec3();
        self.get_block_at(block) == BlockType::Water && (at.y < block.y as f32 + crate::generate::generator::WATER_SURFACE || self.get_block_at(block + I64Vec3::Y) == BlockType::Water)
    }

    pub fn get_block_at(&self, block: I64Vec3) -> BlockType {
        let size = CHUNK_SIZE as i64;
        self.chunk(ChunkCoordinate::containing(block))
            .map_or(BlockType::Air, |data| {
                data.get_block_at(block.rem_euclid(I64Vec3::splat(size)).as_u16vec3())
            })
    }

    /// Sets the block at `block` in a generated chunk and records the edit (`take_edits`); returns whether it changed.
    pub fn set_block_at(&mut self, block: I64Vec3, to: BlockType) -> bool {
        let size = CHUNK_SIZE as i64;
        // only the world's own chunks: what lies beyond it isn't for changing
        let Some(data) = self.chunks.get_mut(&ChunkCoordinate::containing(block)) else {
            return false;
        };
        let local = block.rem_euclid(I64Vec3::splat(size)).as_u16vec3();
        if data.get_block_at(local) == to {
            return false;
        }
        // a copy, if meshing still holds this one
        Arc::make_mut(data).set_block_at(local, to);
        self.remember(block, local, (to, None));
        self.changed(block);
        true
    }

    /// The level of the water flowing at `block`, None for still water or any other block.
    pub fn flow_at(&self, block: I64Vec3) -> Option<u8> {
        let size = CHUNK_SIZE as i64;
        self.chunk(ChunkCoordinate::containing(block))
            .and_then(|data| data.flow_at(block.rem_euclid(I64Vec3::splat(size)).as_u16vec3()))
    }

    /// Makes the block water flowing at `level`, or still if None, in a generated chunk; returns whether it changed.
    pub(crate) fn set_flow_at(&mut self, block: I64Vec3, level: Option<u8>) -> bool {
        let size = CHUNK_SIZE as i64;
        let Some(data) = self.chunks.get_mut(&ChunkCoordinate::containing(block)) else {
            return false;
        };
        let local = block.rem_euclid(I64Vec3::splat(size)).as_u16vec3();
        if data.get_block_at(local) == BlockType::Water && data.flow_at(local) == level {
            return false;
        }
        Arc::make_mut(data).set_flow_at(local, level);
        self.remember(block, local, (BlockType::Water, level));
        self.changed(block);
        true
    }

    fn remember(&mut self, block: I64Vec3, local: U16Vec3, to: (BlockType, Option<u8>)) {
        let chunk = ChunkCoordinate::containing(block);
        self.changed.entry(chunk).or_default().insert(local, to);
    }

    fn changed(&mut self, block: I64Vec3) {
        self.edits.push(block);
        self.stirred.insert(block);
        self.stirred
            .extend(crate::flow::SIDES.map(|side| block + side));
        self.stirred
            .extend([block + I64Vec3::Y, block - I64Vec3::Y]);
    }

    /// The blocks stirred since this was last asked, in a fixed order.
    pub(crate) fn take_stirred(&mut self) -> Vec<I64Vec3> {
        let mut stirred: Vec<_> = self.stirred.drain().collect();
        stirred.sort_unstable_by_key(|block| block.to_array());
        stirred
    }

    /// Every block changed so far that isn't water, in a fixed order, for a game to save and give back with `restore_change`.
    pub fn changes(&self) -> Vec<(I64Vec3, BlockType)> {
        let size = CHUNK_SIZE as i64;
        let mut changes: Vec<_> = self
            .changed
            .iter()
            .flat_map(|(chunk, blocks)| blocks.iter().filter(|(_, (block, _))| *block != BlockType::Water).map(move |(local, (block, _))| (chunk.0 * size + local.as_i64vec3(), *block)))
            .collect();
        changes.sort_unstable_by_key(|(block, _)| block.to_array());
        changes
    }

    /// Sets the block at `block` to `to` whether or not its chunk is generated: now if it is, and over the chunk whenever it is.
    pub fn restore_change(&mut self, block: I64Vec3, to: BlockType) {
        if !self.set_block_at(block, to) {
            let local = block.rem_euclid(I64Vec3::splat(CHUNK_SIZE as i64)).as_u16vec3();
            self.remember(block, local, (to, None));
        }
    }

    /// Breaks the block, leaving air, unless it can't be broken; returns what was broken.
    pub fn break_block(&mut self, block: I64Vec3) -> Option<BlockType> {
        let broken = self.get_block_at(block);
        (broken.is_breakable() && self.set_block_at(block, BlockType::Air)).then_some(broken)
    }

    /// The blocks changed since this was last asked.
    pub fn take_edits(&mut self) -> Vec<I64Vec3> {
        std::mem::take(&mut self.edits)
    }
}

impl Debug for World {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("World").field("seed", &self.seed).finish()
    }
}

#[cfg(test)]
mod tests {
    use bevy::math::I64Vec3;

    use super::World;
    use crate::chunk::{ChunkCoordinate, ChunkData, CHUNK_SIZE};
    use ochre_base::block::BlockType;

    #[test]
    fn changes_read_out_go_back_over_chunks_generated_later() {
        let mut world = World::with_terrain(1, 16, ochre_world::worldmap::test_terrain(1));
        let loaded = ChunkCoordinate(I64Vec3::new(3, 40, 5));
        world.insert_chunk(loaded, ChunkData::default());
        let size = CHUNK_SIZE as i64;
        let (here, there) = (loaded.0 * size + I64Vec3::new(1, 2, 3), I64Vec3::new(-40, 7 * size + 1, 9));
        assert!(world.set_block_at(here, BlockType::Marble));
        let saved = world.changes();
        assert_eq!(saved, vec![(here, BlockType::Marble)]);
        let mut later = world.sharing();
        for (block, to) in saved {
            later.restore_change(block, to);
        }
        later.restore_change(there, BlockType::Granite);
        later.insert_chunk(loaded, ChunkData::default());
        later.insert_chunk(ChunkCoordinate::containing(there), ChunkData::default());
        assert_eq!(later.get_block_at(here), BlockType::Marble);
        assert_eq!(later.get_block_at(there), BlockType::Granite);
        assert_eq!(later.changes().len(), 2);
    }

    #[test]
    fn a_sharing_world_has_the_same_map_and_region_cache_but_none_of_the_chunks() {
        let mut world = World::with_terrain(1, 16, ochre_world::worldmap::test_terrain(1));
        let at = ChunkCoordinate(I64Vec3::new(3, 40, 5));
        world.insert_chunk(at, ChunkData::default());
        let other = world.sharing();
        assert!(std::sync::Arc::ptr_eq(&world.region_store, &other.region_store));
        assert_eq!((other.seed(), other.spawn(), other.bounds), (world.seed(), world.spawn(), world.bounds));
        assert!(world.is_chunk_generated(at));
        assert!(!other.is_chunk_generated(at), "a chunk loaded in one world appeared in the other");
    }

    #[test]
    fn test_chunk_is_buried_only_when_it_and_its_face_neighbours_are_opaque() {
        let filled = |block| {
            let mut data = ChunkData::default();
            for x in 0..CHUNK_SIZE {
                for y in 0..CHUNK_SIZE {
                    for z in 0..CHUNK_SIZE {
                        data.set_block_at(bevy::math::U16Vec3::new(x, y, z), block);
                    }
                }
            }
            data
        };
        let mut world = World::with_terrain(1, 16, ochre_world::worldmap::test_terrain(1));
        let centre = ChunkCoordinate(I64Vec3::ZERO);
        world.insert_chunk(centre, filled(BlockType::Rock));
        // its diagonal neighbours don't matter, as faces only meet the chunks against them
        for side in centre.adjacent() {
            world.insert_chunk(side, filled(BlockType::Dirt));
        }
        assert!(world.is_chunk_buried(centre));

        // leaves show what's behind them
        world.insert_chunk(ChunkCoordinate(I64Vec3::Y), filled(BlockType::Leaves));
        assert!(!world.is_chunk_buried(centre));
        world.insert_chunk(ChunkCoordinate(I64Vec3::Y), ChunkData::default());
        assert!(!world.is_chunk_buried(centre));
        // nor is a chunk buried by one not generated yet
        world.clear_chunk(ChunkCoordinate(I64Vec3::Y));
        assert!(!world.is_chunk_buried(centre));
    }

    #[test]
    fn test_breaking_leaves_air_and_remembers_the_edit() {
        let mut world = World::with_terrain(1, 16, ochre_world::worldmap::test_terrain(1));
        let mut data = ChunkData::default();
        data.set_block_at(bevy::math::U16Vec3::new(1, 2, 3), BlockType::Dirt);
        let held = world.insert_chunk(ChunkCoordinate(I64Vec3::new(-1, 0, 0)), data);
        let block = I64Vec3::new(-15, 2, 3);

        assert_eq!(Some(BlockType::Dirt), world.break_block(block));
        assert_eq!(BlockType::Air, world.get_block_at(block));
        assert_eq!(vec![block], world.take_edits());
        assert!(world.take_edits().is_empty());
        // what meshing was handed before is left as it was
        assert_eq!(
            BlockType::Dirt,
            held.get_block_at(bevy::math::U16Vec3::new(1, 2, 3))
        );
        // and there's nothing left to break
        assert_eq!(None, world.break_block(block));
        assert!(world.take_edits().is_empty());
    }

    #[test]
    fn test_compacted_stone_air_and_ungenerated_chunks_are_not_broken() {
        let mut world = World::with_terrain(1, 16, ochre_world::worldmap::test_terrain(1));
        let mut data = ChunkData::default();
        data.set_block_at(bevy::math::U16Vec3::ZERO, BlockType::CompactedRock);
        world.insert_chunk(ChunkCoordinate(I64Vec3::ZERO), data);

        assert_eq!(None, world.break_block(I64Vec3::ZERO));
        assert_eq!(BlockType::CompactedRock, world.get_block_at(I64Vec3::ZERO));
        assert_eq!(None, world.break_block(I64Vec3::new(1, 0, 0)));
        // not generated, and under the world
        assert_eq!(None, world.break_block(I64Vec3::new(100, 0, 0)));
        assert_eq!(None, world.break_block(I64Vec3::new(0, -1, 0)));
        assert!(world.take_edits().is_empty());
    }

    #[test]
    fn test_changes_survive_the_chunk_unloading_and_generating_again() {
        let mut world = World::with_terrain(1, 16, ochre_world::worldmap::test_terrain(1));
        let coord = ChunkCoordinate(I64Vec3::ZERO);
        let generated = || {
            let mut data = ChunkData::default();
            for x in 0..3 {
                data.set_block_at(bevy::math::U16Vec3::new(x, 0, 0), BlockType::Rock);
            }
            data
        };
        world.insert_chunk(coord, generated());
        let (broken, flowing, wet) = (I64Vec3::ZERO, I64Vec3::X, I64Vec3::new(2, 0, 0));
        world.break_block(broken);
        world.set_flow_at(flowing, Some(3));
        world.set_flow_at(wet, Some(5));
        // a later change to a block replaces the one before
        world.set_block_at(wet, BlockType::Sand);

        world.clear_chunk(coord);
        world.insert_chunk(coord, generated());
        assert_eq!(BlockType::Air, world.get_block_at(broken));
        assert_eq!(BlockType::Water, world.get_block_at(flowing));
        assert_eq!(Some(3), world.flow_at(flowing));
        assert_eq!(BlockType::Sand, world.get_block_at(wet));
        assert_eq!(None, world.flow_at(wet));
    }

    #[test]
    fn test_beyond_the_world_is_solid_below_and_open_above() {
        let world = World::with_terrain(1, 16, ochre_world::worldmap::test_terrain(1));
        let top = World::layers(world.bounds).end;
        let (below, inside, above) = (
            ChunkCoordinate(I64Vec3::new(3, world.bounds.layers().start - 1, 2)),
            ChunkCoordinate(I64Vec3::new(3, 0, 2)),
            ChunkCoordinate(I64Vec3::new(3, top, 2)),
        );
        assert!(world.is_chunk_generated(below) && world.is_chunk_generated(above));
        assert!(!world.is_chunk_generated(inside));
        assert!(world.get_chunk_data(below).unwrap().opaque());
        assert!(world.get_chunk_data(above).unwrap().empty());
        assert_eq!(
            BlockType::Rock,
            world.get_block_at(I64Vec3::new(0, world.bounds.min_y - 1, 0))
        );
    }
}
