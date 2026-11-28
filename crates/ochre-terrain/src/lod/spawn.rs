use super::key::LodKey;
use super::loader::{lod_transform, GenerateLodMesh, LodLoader, LodNode, RemeshLodMesh};
use super::selection::{spawn_order, LOD_RESORT_INTERVAL};
use super::state::{lod_state, ChunkStates, LodState};
use crate::chunk::CHUNK_SIZE;
use crate::generate::columns::COARSE_CELL;
use crate::generate::generator::generate_lod_mesh;
use crate::generate::region_store::RegionStore;
use crate::generate::trees::TREE_HEIGHT;
use crate::generate::trees::TREE_REACH;
use crate::world::World;
use bevy::camera::visibility::Visibility;
use bevy::ecs::query::With;
use bevy::ecs::system::Commands;
use bevy::ecs::system::Local;
use bevy::ecs::system::Query;
use bevy::ecs::system::Res;
use bevy::ecs::system::ResMut;
use bevy::math::I64Vec2;
use bevy::tasks::AsyncComputeTaskPool;
use bevy::time::Time;
use ochre_base::WATER_LEVEL;

// LOD meshes take well under a millisecond, so enough stay in flight that the once-per-frame refill isn't the limit.
pub(super) const LOD_TASKS_PER_THREAD: usize = 32;

// Nodes known to have nothing to draw are added straight away without a task or an entity, up to this many a frame.
pub(super) const LOD_EMPTY_NODES_PER_FRAME: usize = 8192;

pub(crate) fn spawn_lods(
    mut commands: Commands,
    mut lods: ResMut<LodLoader>,
    world: Res<World>,
    time: Res<Time>,
    chunks: ChunkStates,
    pending: Query<(), With<GenerateLodMesh>>,
    mut since_resort: Local<f32>,
) {
    *since_resort += time.delta_secs();
    if *since_resort >= LOD_RESORT_INTERVAL {
        *since_resort = 0.0;
        let lods = &mut *lods;
        if let Some(anchor) = lods.anchor {
            let remaining = std::mem::take(&mut lods.to_spawn);
            lod_state!(state, lods, anchor, &lods.selected, &pending, |chunk| {
                chunks.get(chunk)
            });
            lods.to_spawn = spawn_order(&state, remaining.into_iter());
        }
    }

    let task_pool = AsyncComputeTaskPool::get();
    for (min, max) in std::mem::take(&mut lods.remesh) {
        for (&key, &entity) in &lods.nodes {
            let Some(entity) = entity else { continue };
            let (from, to) = reach_of(key);
            if from.cmpgt(max).any() || to.cmplt(min).any() {
                continue;
            }
            let regions = world.region_store.clone();
            let flora = Some(lods.layout.flora_fade());
            commands.entity(entity).try_insert(RemeshLodMesh {
                task: task_pool.spawn(async move {
                    generate_lod_mesh(regions, key, flora).map(crate::group::pack_group)
                }),
            });
        }
    }
    let max_in_flight = LOD_TASKS_PER_THREAD * task_pool.thread_num();
    let mut in_flight = pending.iter().count();
    let mut empty_nodes = 0;

    while empty_nodes < LOD_EMPTY_NODES_PER_FRAME {
        let Some(key) = lods.to_spawn.pop() else {
            break;
        };
        if lods.nodes.contains_key(&key) {
            continue;
        }
        let stand_in = lods.stand_ins.contains(&key);
        // a stand-in is only needed until its chunks are ready
        let chunks_ready = || key.chunks().all(|chunk| chunks.get(chunk).ready());
        if !lods.selected.contains(&key) && !(stand_in && !chunks_ready()) {
            continue;
        }
        // nothing to mesh, so the node is ready as soon as it exists
        if known_empty(key, &world.region_store) {
            lods.add_node(key, None);
            if stand_in {
                lods.retiring.push(key);
            }
            empty_nodes += 1;
            continue;
        }
        if in_flight >= max_in_flight {
            lods.to_spawn.push(key);
            break;
        }

        let regions = world.region_store.clone();
        let flora = Some(lods.layout.flora_fade());
        let entity = commands
            .spawn((
                LodNode { key },
                GenerateLodMesh {
                    task: task_pool.spawn(async move {
                        generate_lod_mesh(regions, key, flora).map(crate::group::pack_group)
                    }),
                },
                lod_transform(key),
                Visibility::Hidden,
            ))
            .id();
        lods.add_node(key, Some(entity));
        if stand_in {
            lods.retiring.push(key);
        }
        in_flight += 1;
    }
}

// The x, z blocks whose ground, trees and rocks `key`'s mesh can read: a cell past its edges, a block for slopes, and trees just outside reaching in.
fn reach_of(key: LodKey) -> (I64Vec2, I64Vec2) {
    let min = key.min_block();
    let margin = key.cell_size() + 1 + TREE_REACH;
    let width = key.width() * CHUNK_SIZE as i64;
    (I64Vec2::new(min.x, min.z) - margin, I64Vec2::new(min.x, min.z) + width - 1 + margin)
}

// Whether `key` has nothing to draw, from already-sampled data so it runs on the main thread; wrong if LODs show edits.
pub(super) fn known_empty(key: LodKey, regions: &RegionStore) -> bool {
    let min = key.min_block();
    let cell = key.cell_size();
    let width = key.width() * CHUNK_SIZE as i64;
    let (min_xz, max_xz) = reach_of(key);
    let range = if cell >= COARSE_CELL {
        regions.column_height_range(key)
    } else {
        regions.loaded_height_range(min_xz, max_xz)
    };
    let Some((lowest, highest)) = range else {
        return false;
    };
    let (bottom, top) = (
        min.y - cell,
        min.y + width + cell * crate::generate::generator::MAX_SKIRT_CELLS as i64,
    );
    // coarse nodes' canopies stand at least a cell tall
    let above_terrain = bottom > highest.round() as i64 + 1 + TREE_HEIGHT.max(cell);
    let in_air = bottom > WATER_LEVEL;
    let under_water = top < WATER_LEVEL - 1;
    // a cliff can cut as far under the lowest ground as it reaches
    let buried =
        top < lowest.round() as i64 - 1 - ochre_base::relief::MAX_CLIFF_REACH.ceil() as i64;
    above_terrain && (in_air || under_water) || buried
}
