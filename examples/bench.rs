// Times each stage of building terrain around spawn on one thread, for comparing before and after a change.
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bevy::math::I64Vec3;
use ochre_base::terrain_source::TerrainSource;
use ochre_terrain::chunk::{ChunkCoordinate, ChunkData, CHUNK_SIZE};
use ochre_terrain::generate::generator::{carpet_mesh, generate_chunk, scrub_cards_mesh, generate_chunk_mesh_with, generate_lod_mesh};
use ochre_terrain::generate::region_store::RegionStore;
use ochre_terrain::lod::LodKey;
use ochre_world::worldmap::{WorldConfig, WorldTerrain};

// Chunks across the area generated, and how many layers of them up from below the surface.
const ACROSS: i64 = 20;
const LAYERS: i64 = 8;
// LOD nodes meshed at each level, in a square round spawn.
const NODES_ACROSS: i64 = 4;
const LEVELS: std::ops::RangeInclusive<u8> = 1..=8;

fn timed<T>(label: &str, f: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let result = f();
    println!("{label:>16}: {:>8.1?}", start.elapsed());
    result
}

fn main() {
    let seed = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(1);
    let map = timed("map", || {
        ochre_world::worldmap::generate(
            seed,
            ochre_world::worldmap::character::world_config(seed, WorldConfig::default()),
        )
    });
    let map_copy = Arc::new(map);
    let noise: Arc<dyn TerrainSource> =
        timed("terrain", || Arc::new(WorldTerrain::new(map_copy.clone())));
    let (sx, sz, sh) = if std::env::var("BENCH_MOUNTAIN").is_ok() {
        // the middle of a stretch of mountain, over the sea by 150 blocks or more
        let map = map_copy.as_ref();
        let dim = map.dim();
        let found = (20..dim - 20)
            .step_by(3)
            .flat_map(|z| (20..dim - 20).step_by(3).map(move |x| (x, z)))
            .find(|&(x, z)| {
                (-6..=6).step_by(3).all(|d| {
                    let i = map.index((x as i64 + d) as usize, (z as i64 + d) as usize);
                    map.landform[i] == ochre_world::worldmap::landform::MOUNTAIN
                        && map.height[i] > ochre_base::WATER_LEVEL as f32 + 150.0
                })
            })
            .expect("no mountain");
        let (x, z) = map.cell_centre(found.0, found.1);
        let h = noise.sample(x, z).height;
        (x as i64, z as i64, h)
    } else if let Some((x, z)) = std::env::var("BENCH_AT").ok().and_then(|s| {
        let (x, z) = s.split_once(',')?;
        Some((x.trim().parse::<i64>().ok()?, z.trim().parse::<i64>().ok()?))
    }) {
        // BENCH_AT=x,z centres on a place, such as a river
        (x, z, noise.sample(x as f64, z as f64).height)
    } else {
        noise.find_spawn()
    };
    let spawn = ChunkCoordinate::containing(I64Vec3::new(sx, sh as i64, sz)).0;
    let regions = Arc::new(RegionStore::new(noise.clone()));
    if std::env::args().nth(2).as_deref() != Some("lod") {
        chunks(&regions, spawn);
    }
    lods(&regions, spawn);
    flora_ring(&regions, spawn);
}

fn chunks(regions: &Arc<RegionStore>, spawn: I64Vec3) {
    let coords: Vec<ChunkCoordinate> = (-ACROSS / 2..ACROSS / 2)
        .flat_map(|x| {
            (-LAYERS / 2..LAYERS / 2).flat_map(move |y| {
                (-ACROSS / 2..ACROSS / 2)
                    .map(move |z| ChunkCoordinate(spawn + I64Vec3::new(x, y, z)))
            })
        })
        .collect();
    // a ring beyond the area, which generating a chunk reads from too
    timed("regions", || {
        let size = CHUNK_SIZE as i64;
        for x in -ACROSS / 2 - 2..ACROSS / 2 + 2 {
            for z in -ACROSS / 2 - 2..ACROSS / 2 + 2 {
                regions
                    .sampler()
                    .height((spawn.x + x) * size, (spawn.z + z) * size);
            }
        }
    });
    let data: HashMap<ChunkCoordinate, Arc<ChunkData>> = timed("generate chunks", || {
        coords
            .iter()
            .map(|&c| (c, Arc::new(generate_chunk(regions.clone(), c))))
            .collect()
    });
    // the inner chunks, which have all their neighbours
    let meshed: Vec<ChunkCoordinate> = coords
        .iter()
        .copied()
        .filter(|c| c.neighbors_26().iter().all(|n| data.contains_key(n)))
        .collect();
    // BENCH_CUBES=1 draws trees as cubes, the baseline the shapes were measured against
    let tree_shapes = std::env::var("BENCH_CUBES").is_err();
    let mut best = Duration::MAX;
    let mut vertices = 0;
    let mut grounds = Vec::new();
    for _ in 0..3 {
        let start = Instant::now();
        vertices = 0;
        grounds.clear();
        for &c in &meshed {
            let neighbours = c
                .neighbors_26()
                .iter()
                .map(|n| data.get(n).cloned())
                .collect();
            let meshes =
                generate_chunk_mesh_with(data[&c].clone(), neighbours, c, regions, tree_shapes);
            vertices += meshes.opaque.count_vertices();
            grounds.extend(meshes.carpet);
        }
        best = best.min(start.elapsed());
    }
    println!(
        "{:>16}: {best:>8.1?} best of 3, {} chunks, {vertices} vertices",
        "mesh chunks",
        meshed.len()
    );
    // every grass carpet here, though a game builds only those near the camera
    let mut best = Duration::MAX;
    for _ in 0..3 {
        let start = Instant::now();
        vertices = grounds.iter().filter_map(|g| carpet_mesh(g, regions.terrain(), &[])).map(|m| m.count_vertices()).sum();
        best = best.min(start.elapsed());
    }
    println!("{:>16}: {best:>8.1?} best of 3, {} chunks, {vertices} vertices", "carpets", grounds.len());
    let cards: usize = grounds.iter().filter_map(|g| scrub_cards_mesh(g, regions.terrain(), &[])).map(|m| m.count_vertices()).sum();
    println!("{:>16}: {cards} vertices", "scrub cards");
}

// Best of 3 per level, after a first pass that fills the regions and column grids neighbouring nodes share.
fn lods(regions: &Arc<RegionStore>, spawn: I64Vec3) {
    let keys = |level: u8| {
        let centre = LodKey::containing(ChunkCoordinate(spawn), level).coord;
        (-NODES_ACROSS / 2..NODES_ACROSS / 2).flat_map(move |x| {
            (-NODES_ACROSS / 2..NODES_ACROSS / 2).flat_map(move |z| {
                (-1..=1).map(move |y| LodKey {
                    level,
                    coord: centre + I64Vec3::new(x, y, z),
                })
            })
        })
    };
    // the game's own flora fade, so level 1 carries the plants it draws
    let flora = ochre_engine::settings::Settings::read("assets/settings.toml")
        .map(|s| s.renderer.lod_layout().flora_fade())
        .ok();
    let mesh = |level: u8| {
        keys(level)
            .filter_map(|key| generate_lod_mesh(regions.clone(), key, flora))
            .map(|meshes| meshes.opaque.count_vertices())
            .sum::<usize>()
    };
    for level in LEVELS {
        mesh(level);
    }
    let (mut total, mut vertices) = (Duration::ZERO, 0);
    for level in LEVELS {
        let mut best = Duration::MAX;
        for _ in 0..3 {
            let start = Instant::now();
            vertices += mesh(level);
            best = best.min(start.elapsed());
        }
        total += best;
        println!(
            "{:>16}: {best:>8.1?}  {} vertices over {} nodes",
            format!("lod level {level}"),
            mesh(level),
            keys(level).count()
        );
    }
    println!(
        "{:>16}: {total:>8.1?}, {} vertices",
        "lod total",
        vertices / 3
    );
}

// Level-1 nodes round the spawn with flora and without, for what drawing the tallest plants past full detail costs.
fn flora_ring(regions: &Arc<RegionStore>, spawn: I64Vec3) {
    let Ok(settings) = ochre_engine::settings::Settings::read("assets/settings.toml") else {
        return;
    };
    let layout = settings.renderer.lod_layout();
    let anchor = ChunkCoordinate(spawn);
    let centre = LodKey::containing(anchor, 1).coord;
    let across = (layout.reach(1) / 2.0).ceil() as i64 + 1;
    let keys: Vec<LodKey> = (-across..=across)
        .flat_map(|x| (-across..=across).flat_map(move |z| (-1..=1).map(move |y| LodKey { level: 1, coord: centre + I64Vec3::new(x, y, z) })))
        .filter(|&key| !layout.splits(key, anchor) && LodKey::containing(ChunkCoordinate(key.min_chunk()), 2).distance(anchor) < layout.reach(1))
        .collect();
    let count = |flora| {
        keys.iter()
            .filter_map(|&key| generate_lod_mesh(regions.clone(), key, flora))
            .map(|meshes| meshes.opaque.count_vertices())
            .sum::<usize>()
    };
    let start = Instant::now();
    let with = count(Some(layout.flora_fade()));
    let took = start.elapsed();
    let without = count(None);
    println!(
        "{:>16}: {took:>8.1?}  {with} vertices over {} nodes, {without} without flora",
        "level 1 ring",
        keys.len()
    );
}
