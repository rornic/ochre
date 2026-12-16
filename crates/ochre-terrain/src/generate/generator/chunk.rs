use super::buffers::{ChunkMeshes, GrassTint, MeshStyle};
use super::carpet::carpet_ground;
use super::flora::{flora_at, steppe_bare};
use super::mesh::mesh_blocks_with;
use super::lod::plant_boxes;
use super::source::{BlockSource, ChunkNeighbourhood, TreeBox};
use crate::generate::trees::TreeGround;
use bevy::math::I64Vec3;
use super::terrain::{
    block_gradient, column_block, cut_cliff, face_slope, ground_top, rocked, soil_depth,
    under_grass,
};
use crate::chunk::ChunkCoordinate;
use crate::chunk::ChunkData;
use crate::grass::Cover;
use crate::chunk::CHUNK_SIZE;
use crate::generate::light::SkyLight;
use crate::generate::light::MAX_LIGHT;
use crate::generate::region_store::{HeightSampler, RegionStore};
use crate::generate::rocks::rocks_near;
use crate::generate::region_store::stamp_fits;
use crate::generate::trees::grows_into;
use crate::generate::trees::trees_near;
use crate::generate::trees::TreeTints;
use crate::generate::trees::Tree;
use crate::generate::columns::ChunkColumns;
use ochre_base::biome::Biomes;
use crate::generate::trees::TREE_HEIGHT;
use bevy::math::I64Vec2;
use bevy::math::{IVec3, Vec3};
use ochre_base::block::BlockType;
use ochre_base::relief::{cliff_density, cliff_reach_boosted};
use ochre_base::terrain_source::SpringPart;
use ochre_base::WATER_LEVEL;
use std::cell::LazyCell;
use std::sync::Arc;

// Blocks above the sea desert ground must be to have cliffs; below that its steep ground is dunes.
const DESERT_CLIFFS_ABOVE: i64 = 90;

// Blocks under a column's surface the cliff pass leaves alone.
const SKIN: i64 = 3;

// Added to the gradient blocks are chosen by where the ground is bare rock, so grass gives way to stone.
const ROCK_GRADIENT: f64 = 4.0;

// Which of the passes laid over the terrain's blocks run, so a tool can tell which one made a block.
#[derive(Clone, Copy, Debug)]
pub struct ChunkPasses {
    pub cliffs: bool,
    pub trees: bool,
    pub flora: bool,
}

impl ChunkPasses {
    pub const ALL: Self = Self {
        cliffs: true,
        trees: true,
        flora: true,
    };
}

pub fn generate_chunk(regions: Arc<RegionStore>, chunk_pos: ChunkCoordinate) -> ChunkData {
    generate_chunk_with(regions, chunk_pos, ChunkPasses::ALL)
}

pub fn generate_chunk_with(
    regions: Arc<RegionStore>,
    chunk_pos: ChunkCoordinate,
    passes: ChunkPasses,
) -> ChunkData {
    let mut heights = regions.sampler();
    let biomes = regions.terrain().biomes();
    // the same for every chunk stacked over these columns, so worked out once for them all
    let columns = regions.chunk_columns(&mut heights, chunk_pos.0.x, chunk_pos.0.z);
    let (lowest, highest) = (columns.lowest, columns.highest);
    let size = CHUNK_SIZE as i64;
    let seed = regions.terrain().seed();
    let desert = biomes.id("desert");
    let world_y = chunk_pos.0.y * size;
    // cells in `ChunkData::from_cells` order, which is the order they're worked out in here
    let mut cells = Vec::with_capacity((size * size * size) as usize);
    let bedrock_top = regions.terrain().bounds().min_y + 16;

    for x in 0..size {
        for z in 0..size {
            let column_height = columns.height(x, z);
            let water_top = columns.water_top(x, z);
            let gradient = columns.gradient(x, z);
            // dunes' steep faces are not cliffs: desert has them only up in its mountains
            let dunes = Some(columns.biome(x, z)) == desert
                && column_height - WATER_LEVEL < DESERT_CLIFFS_ABOVE;
            // a river's or lake's bed isn't cut into cliffs either: rock would stand up through its water
            let fresh_water = water_top > WATER_LEVEL && water_top > column_height;
            // how far the surface here is cut or built up into cliffs, on steep ground
            let cliff = if !passes.cliffs || dunes || fresh_water {
                0.0
            } else {
                cliff_reach_boosted(gradient, columns.cliff_boost(x, z))
            };
            // a bank's cliffs are only cut, not built up: built up they leave a dry ledge between the water and the ground
            let water_by = if cliff > 0.0 {
                fresh_water_near(
                    &mut heights,
                    chunk_pos.0.x * size + x,
                    chunk_pos.0.z * size + z,
                )
            } else {
                None
            };
            // and ground at the waterline isn't cut at all, or a shore's edge is lowered into ragged water
            let cliff = if water_by.is_some_and(|top| column_height <= top + SHORE_HEIGHT) {
                0.0
            } else {
                cliff
            };
            let bank = water_by.is_some();
            // ground cut open floods only where fresh water stands in a column beside it, at its height, or the cut is a stray block of water
            let (world_x, world_z) = (chunk_pos.0.x * size + x, chunk_pos.0.z * size + z);
            let beside = if cliff > 0.0 && bank {
                [(1, 0), (-1, 0), (0, 1), (0, -1)].map(|(dx, dz)| {
                    (heights.ground_top(world_x + dx, world_z + dz), heights.water_top(world_x + dx, world_z + dz))
                })
            } else {
                [(i64::MAX, 0); 4]
            };
            let flood_top = |y: i64| {
                beside
                    .iter()
                    .filter(|&&(ground, top)| ground <= y && y < top)
                    .map(|&(_, top)| top)
                    .fold(water_top, i64::max)
            };
            let bulge = cliff.ceil() as i64;
            // above the ground and the water, the column is air here whatever its climate
            if world_y >= (ground_top(column_height) + bulge).max(water_top) {
                cells.extend(std::iter::repeat_n(BlockType::Air, size as usize));
                continue;
            }
            let (biome, temperature) = (columns.biome(x, z), columns.temperature(x, z));
            // the gradient the blocks are chosen by: meadow on a mountain takes grass up its faces
            let slope = block_gradient(
                biomes,
                biome,
                seed,
                chunk_pos.0.x * size + x,
                chunk_pos.0.z * size + z,
                gradient,
                columns.wall(x, z),
            );
            let slope = face_slope(slope, gradient, columns.exposed(x, z), 1);
            // the top of a kopje is bare rock whatever the slope
            let slope = if columns.rocky(x, z) {
                slope + ROCK_GRADIENT
            } else {
                slope
            };
            // a bank's ground is chosen by the river or lake beside it, so it's a beach
            let shore_top = columns.shore_top(x, z);
            // snow lies deep, in full blocks, with the packed stone only beneath it
            let snowy = column_block(
                biomes,
                biome,
                column_height - 1,
                column_height,
                slope,
                temperature,
                shore_top,
            ) == BlockType::Snow;
            // a spring's rim and the bed of its pool are the biome's own block
            let spring =
                (columns.spring(x, z) != SpringPart::None).then(|| biomes.spring_block(biome));
            let ice_cliffs = biomes.block(biome, BlockType::Rock, 20, 0.0) == BlockType::Ice;
            // cliff rock over the column's top makes its top blocks rock, not buried grass; lazy, cliff noise is dear
            let built_over = std::cell::LazyCell::new(|| {
                cliff != 0.0 && !bank && {
                    let over = column_block(biomes, biome, column_height, column_height, slope, temperature, shore_top);
                    let density = -0.5 + cliff * cliff_density(seed, world_x, column_height, world_z, column_height);
                    density > 0.0 && cut_cliff(over, true, column_height, temperature, water_top) == BlockType::Rock
                }
            });
            let soil = soil_depth(slope);
            let bare = biomes.name(biome) == Some("steppe") && steppe_bare(seed, world_x, world_z, columns.exposure(x, z));
            let column_block_at = |y: i64| {
                if let Some(block) = spring.filter(|_| y == column_height - 1) {
                    return block;
                }
                let block = under_grass(
                    column_block(
                        biomes,
                        biome,
                        y,
                        column_height,
                        slope,
                        temperature,
                        // the shore only picks the bank's material: water over dry ground is the column's own
                        if y < column_height { shore_top } else { water_top },
                    ),
                    y,
                    column_height,
                    1,
                    snowy,
                    soil,
                    columns.exposed(x, z),
                );
                // bare earth on the steppe's most exposed crests
                let block = if bare && y == column_height - 1 && block == BlockType::Grass {
                    BlockType::Dirt
                } else {
                    block
                };
                // cliffs are cut from the ground before the water fills what they open
                if cliff == 0.0 || (y - column_height).abs() > bulge || bank && y >= column_height {
                    return block;
                }
                // the top blocks stay, or the cliff noise pits the grass and shows the dirt, but rock built over them makes them rock
                if (column_height - SKIN..column_height).contains(&y) {
                    return match block {
                        BlockType::Grass | BlockType::Dirt | BlockType::Snow if *built_over => {
                            if ice_cliffs { BlockType::Ice } else { BlockType::Rock }
                        }
                        _ => block,
                    };
                }
                let density = (column_height - y) as f64 - 0.5
                    + cliff * cliff_density(seed, world_x, y, world_z, column_height);
                let cut = cut_cliff(block, density > 0.0, y, temperature, flood_top(y));
                // a glacier's built-up faces are ice, not the stone a cliff builds elsewhere
                if cut == BlockType::Rock && block != BlockType::Rock && ice_cliffs {
                    BlockType::Ice
                } else {
                    cut
                }
            };
            let (mut rock, mut bed) = (None, (0, 0, BlockType::Rock));
            cells.extend((world_y..world_y + size).map(|y| {
                if y < bedrock_top {
                    return BlockType::CompactedRock;
                }
                // stone is the rock the geology has there, found a bed at a time
                rocked(column_block_at(y), || {
                    if !(bed.0..bed.1).contains(&y) {
                        bed = rock
                            .get_or_insert_with(|| regions.terrain().rock_column(world_x, world_z))
                            .bed(y);
                    }
                    bed.2
                })
            }));
        }
    }
    let mut chunk_data = ChunkData::from_cells(cells);

    let origin = chunk_pos.0 * size;
    // any ground in the chunk is within the trees' reach, so flora sees every tree over it
    let mut trees = Vec::new();
    if passes.trees && trees_may_reach(origin.y, origin.y + size, lowest, highest) {
        let min = I64Vec2::new(origin.x, origin.z);
        trees = trees_near(regions.terrain(), &mut heights, min, min + size - 1);
        for tree in &trees {
            tree.plant(
                origin,
                1,
                (IVec3::ZERO, IVec3::splat(size as i32 - 1)),
                |coord, block| {
                    let coord = coord.as_u16vec3();
                    if grows_into(chunk_data.get_block_at(coord), block) {
                        chunk_data.set_block_at(coord, block);
                    }
                },
            );
        }
        chunk_data.trees = TreeTints::new(&trees, origin, 1);
        // boulders and mounds after the trees, so a trunk keeps its place
        for rock in rocks_near(regions.terrain(), &mut heights, min, min + size - 1, 1) {
            rock.plant(
                origin,
                1,
                (IVec3::ZERO, IVec3::splat(size as i32 - 1)),
                |coord, block| {
                    let coord = coord.as_u16vec3();
                    if rock.fits_into(chunk_data.get_block_at(coord)) {
                        chunk_data.set_block_at(coord, block);
                    }
                },
            );
        }
        // a game's own blocks last, so they stand over the boulders
        regions.run_stamp(origin, 1, (IVec3::ZERO, IVec3::splat(size as i32 - 1)), &mut |coord, block| {
            let coord = coord.as_u16vec3();
            if stamp_fits(chunk_data.get_block_at(coord)) {
                chunk_data.set_block_at(coord, block);
            }
        });
        let inside = 0..size as i32;
        let changes = regions.run_inlay(origin, 1, (IVec3::ZERO, IVec3::splat(size as i32 - 1)), &|coord| {
            (inside.contains(&coord.x) && inside.contains(&coord.y) && inside.contains(&coord.z)).then(|| chunk_data.get_block_at(coord.as_u16vec3()))
        });
        for (coord, block) in changes {
            chunk_data.set_block_at(coord.as_u16vec3(), block);
        }
    }

    // plants on the grass, in the air just over it, after the trees, so trunks keep their place
    if !passes.flora {
        return chunk_data;
    }
    for x in 0..size {
        for z in 0..size {
            let local_y = columns.height(x, z) - world_y;
            if !(0..size).contains(&local_y) {
                continue;
            }
            let coord = bevy::math::U16Vec3::new(x as u16, local_y as u16, z as u16);
            if chunk_data.get_block_at(coord) != BlockType::Air {
                continue;
            }
            if let Some(cover) = plant_at(&columns, biomes, seed, &trees, (origin.x, origin.z), (x, z)) {
                // shrubs and heath stay blocks; the rest grows in the carpet
                let woody = cover.accent.filter(|&a| matches!(a, BlockType::Shrub | BlockType::Heath));
                if let Some(plant) = woody {
                    chunk_data.set_block_at(coord, plant);
                }
                chunk_data.cover.push((coord, Cover { accent: cover.accent.filter(|_| woody.is_none()), ..cover }));
            }
        }
    }

    chunk_data
}

// What grows on the grass atop column (x, z) of `columns` (first at `origin`), if it's open grass; `trees` may shade it.
pub(super) fn plant_at(
    columns: &ChunkColumns,
    biomes: &Biomes,
    seed: u32,
    trees: &[Tree],
    origin: (i64, i64),
    (x, z): (i64, i64),
) -> Option<Cover> {
    if columns.rocky(x, z) || cliff_reach_boosted(columns.gradient(x, z), columns.cliff_boost(x, z)) > 0.0 {
        return None;
    }
    let column_height = columns.height(x, z);
    let (biome, temperature) = (columns.biome(x, z), columns.temperature(x, z));
    let (world_x, world_z) = (origin.0 + x, origin.1 + z);
    let gradient = block_gradient(biomes, biome, seed, world_x, world_z, columns.gradient(x, z), columns.wall(x, z));
    let ground = column_block(biomes, biome, column_height - 1, column_height, gradient, temperature, columns.shore_top(x, z));
    if ground != BlockType::Grass {
        return None;
    }
    // ferns grow on the forest floor, and in the shade of a lone tree's crown
    let shaded = matches!(biomes.name(biome), Some("forest" | "jungle"))
        || trees.iter().any(|tree| tree.shades(world_x as f64 + 0.5, world_z as f64 + 0.5));
    Some(Cover {
        accent: flora_at(seed, world_x, world_z, shaded, temperature, biomes.name(biome), columns.exposure(x, z)),
        shaded,
    })
}

// Blocks from fresh water within which ground's cliffs are cut but not built up.
const BANK_REACH: i64 = 4;

// Ground this many blocks or fewer over fresh water by it isn't cut into cliffs at all.
const SHORE_HEIGHT: i64 = 2;

// The highest river or lake water within `BANK_REACH` of the column, if any.
fn fresh_water_near(heights: &mut HeightSampler, x: i64, z: i64) -> Option<i64> {
    [
        (1, 0),
        (-1, 0),
        (0, 1),
        (0, -1),
        (1, 1),
        (-1, -1),
        (1, -1),
        (-1, 1),
    ]
    .into_iter()
    .map(|(dx, dz)| heights.water_top(x + dx * BANK_REACH, z + dz * BANK_REACH))
    .filter(|&top| top > WATER_LEVEL)
    .max()
}

// Whether trees on ground between `lowest` and `highest` could reach into blocks `bottom..top`.
// Trees stand on gentle ground, so neighbouring ground just outside is close in height.
pub(super) fn trees_may_reach(bottom: i64, top: i64, lowest: i64, highest: i64) -> bool {
    const NEARBY_GROUND: i64 = 4;
    top > lowest - NEARBY_GROUND && bottom < highest + NEARBY_GROUND + TREE_HEIGHT
}

pub(crate) fn generate_chunk_mesh(
    chunk: Arc<ChunkData>,
    adjacent_chunks: Vec<Option<Arc<ChunkData>>>,
    coord: ChunkCoordinate,
    regions: &RegionStore,
) -> ChunkMeshes {
    generate_chunk_mesh_with(chunk, adjacent_chunks, coord, regions, true)
}

/// As `generate_chunk_mesh`, with `tree_shapes` off to draw trees as cubes, which tests and `bench` compare against.
pub fn generate_chunk_mesh_with(
    chunk: Arc<ChunkData>,
    adjacent_chunks: Vec<Option<Arc<ChunkData>>>,
    coord: ChunkCoordinate,
    regions: &RegionStore,
    tree_shapes: bool,
) -> ChunkMeshes {
    let source = ChunkNeighbourhood::new(&chunk, &adjacent_chunks)
        .with_water(regions, (coord.0 * CHUNK_SIZE as i64).as_ivec3())
        .with_boxes(chunk_plants(&chunk, coord.0 * CHUNK_SIZE as i64, regions));
    let tint = GrassTint::new(regions, (coord.0 * CHUNK_SIZE as i64).as_vec3(), 1.0);
    // worked out only once there's a face to light: buried and empty chunks have none
    let light = LazyCell::new(|| {
        let mut light = neighbourhood_light(&source, coord);
        // a log drawn as a thin prism holds no light of its own, so what touches it takes the air's beside it
        if tree_shapes && !chunk.trees.is_empty() {
            light.open(&log_cells_around(&source));
        }
        light
    });
    let origin = tint.origin;
    mesh_blocks_with(
        &source,
        1,
        MeshStyle {
            ambient_occlusion: true,
            textured: true,
            tree_shapes,
            far_flora: None,
        },
        &tint,
        &light,
        |floor| if chunk.cover.is_empty() { None } else { carpet_ground(&chunk, origin, &source, &light, floor) },
    )
}

// The plants on stems whose feet stand on the chunk's grass, from the chunk's lowest block `origin`.
fn chunk_plants(chunk: &ChunkData, origin: I64Vec3, regions: &RegionStore) -> Vec<TreeBox> {
    if chunk.cover.is_empty() {
        return Vec::new();
    }
    let (min, land, growth, mut ground) = (I64Vec2::new(origin.x, origin.z), regions.terrain(), regions.growth(), regions.sampler());
    growth
        .plants(land, min, min + CHUNK_SIZE as i64, 1)
        .into_iter()
        .filter_map(|at| {
            let (x, z) = ((at.x - origin.x) as u16, (at.y - origin.z) as u16);
            // standing on the chunk's own ground, the top of the block under the air cell its cover is kept by
            let &(cell, _) = chunk.cover.iter().find(|(cell, _)| cell.x == x && cell.z == z)?;
            if TreeGround::wet(&mut ground, at.x, at.y) || TreeGround::rocky(&mut ground, at.x, at.y) {
                return None;
            }
            let foot = Vec3::new(at.x as f32 + 0.5, (origin.y + cell.y as i64) as f32, at.y as f32 + 0.5);
            Some(plant_boxes(growth.plant(land, foot, 1), origin, 1))
        })
        .flatten()
        .collect()
}

// The logs in the chunk and the layer of blocks round it, which are the ones its faces and plants touch.
fn log_cells_around(source: &impl BlockSource) -> Vec<IVec3> {
    let size = CHUNK_SIZE as i32;
    let mut logs = Vec::new();
    for x in -1..=size {
        for z in -1..=size {
            for y in -1..=size {
                let cell = IVec3::new(x, y, z);
                if source.block(cell) == BlockType::Log {
                    logs.push(cell);
                }
            }
        }
    }
    logs
}

// Light into the top of a box whose highest block is at `top`, in `cell`-block boxes: full sky less any sea above.
pub(super) fn sky_above(top: i64, cell: i64) -> u8 {
    let water_above = ((WATER_LEVEL - 1 - top) / cell).clamp(0, MAX_LIGHT as i64) as u8;
    MAX_LIGHT.saturating_sub(water_above.saturating_mul(BlockType::Water.light_opacity()))
}

// How far to each side of a chunk its light counts blocks: light from further out would have faded to deep shade.
pub(crate) const LIGHT_MARGIN: i32 = 8;

// Sky light for the chunk and a block round it, open sky beyond; `remesh::chunks_reading` uses the same box.
fn neighbourhood_light(source: &ChunkNeighbourhood, coord: ChunkCoordinate) -> SkyLight {
    let size = CHUNK_SIZE as i32;
    let min = IVec3::new(-LIGHT_MARGIN, -1, -LIGHT_MARGIN);
    let span = IVec3::new(size + LIGHT_MARGIN, 2 * size, size + LIGHT_MARGIN) - min;
    let mut opacity = Vec::with_capacity((span.x * span.y * span.z) as usize);
    // in `SkyLight::index` order
    for x in 0..span.x {
        for z in 0..span.z {
            match source.column(min + IVec3::new(x, 0, z), span.y) {
                Some(column) => opacity.extend(column.iter().map(|block| block.light_opacity())),
                None => opacity.extend(
                    (0..span.y).map(|y| source.block(min + IVec3::new(x, y, z)).light_opacity()),
                ),
            }
        }
    }
    let top = coord.0.y * size as i64 + (min.y + span.y) as i64 - 1;
    SkyLight::new(min, span, sky_above(top, 1), opacity)
}

