use super::buffers::{
    tiled_uvs, ChunkMeshes, GrassTint, MeshBuffers, MeshStyle, BOX_TEXTURE_MAX_CELL, CUBE,
    OXBLOOD_TINT, TEXTURED, TEXTURED_SOLID,
};
use super::greedy::mesh_opaque_greedy;
use super::shading::{
    corner_signs, vertex_shore_distance, vertex_shore_factor, vertex_water_depth, water_corner,
    WaterCorner, FACE_NORMAL_OFFSET, WATER_BANK_MARGIN, WATER_BED_MARGIN, WATER_DROP,
};
use super::source::{grid_index, BlockSource, BoxFaces, BoxShape, GridView, TreeFaces};
use super::terrain::is_solid;
use super::trees_mesh::{far_shape, is_stem, mesh_trees, stem};
use crate::chunk::CHUNK_SIZE;
use crate::generate::light::SkyLight;
use crate::generate::light::MAX_LIGHT;
use crate::generate::region_store::water_block_top;
use bevy::math::IVec3;
use bevy::math::{Vec3, Vec4};
use super::buffers::Vertex;
use bevy::math::{Vec2, Vec3Swizzles};
use ochre_base::block::BlockType;
use ochre_base::block::Face;
use ochre_base::block::Tile;
use ochre_base::noise::unit;
use crate::floor::Floor;
use crate::lod::FloraFade;
use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Deref;

// How far, in blocks, a water surface reaches out over a sculpted bank to meet it.
const SHORE_REACH: f32 = 1.5;

// `cell_size` is how many blocks wide each cell of `source` is.
pub(super) fn mesh_blocks(
    real_source: &impl BlockSource,
    cell_size: i64,
    style: MeshStyle,
    grass_tint: &GrassTint,
    light: &impl Deref<Target = SkyLight>,
) -> ChunkMeshes {
    mesh_blocks_with(real_source, cell_size, style, grass_tint, light, |_| None)
}

// `mesh_blocks`, with the carpet's ground read off the full-detail floor while it's still indexed.
pub(super) fn mesh_blocks_with(
    real_source: &impl BlockSource,
    cell_size: i64,
    style: MeshStyle,
    grass_tint: &GrassTint,
    light: &impl Deref<Target = SkyLight>,
    carpet: impl FnOnce(&Floor) -> Option<super::carpet::CarpetGround>,
) -> ChunkMeshes {
    let MeshStyle { textured, .. } = style;
    // tree logs are drawn by `mesh_trees`, so the rest of the mesher sees air where they are
    let faces = TreeFaces::new(real_source, style.tree_shapes);
    let source = &faces;
    let mut opaque = MeshBuffers {
        untextured: !textured,
        ..Default::default()
    };
    let mut water = MeshBuffers::default();
    let mut spray = MeshBuffers::default();

    // how far the sides of a sloped top block reach down into the block under, to meet a lower surface
    const WATER_SKIRT: f32 = 0.25;
    // water's surface sits below a full block's height, see `WATER_TOP`
    let lowering = WATER_DROP / cell_size as f32;
    // `top_at` is a sloped surface's height at a corner and its slope there, which the top's normals follow
    let water_face =
        |i: usize,
         top: f32,
         skirt: bool,
         top_at: &mut dyn FnMut([f32; 3]) -> Option<(f32, [f32; 2])>| {
            CUBE[i].map(|mut v| {
                if v.position[1] == 0.5 {
                    let at = top_at(v.position);
                    v.position[1] = at.map_or(top, |(height, _)| height);
                    if let Some((_, [x, z])) = at {
                        v.normal = Vec3::new(-x, 1.0, -z).normalize().to_array();
                    }
                } else if skirt && i != 4 && i != 5 {
                    v.position[1] = (v.position[1] - WATER_SKIRT)
                        .min(top_at(v.position).map_or(top, |(height, _)| height) - WATER_SKIRT);
                }
                v
            })
        };

    // columns' water depths, shared between the corners that sample them
    let mut depths = HashMap::new();
    let mut depth_of = |coord: IVec3| {
        // a sloped column is measured from its own top block so both sides of a step agree; at most a chunk down
        let level = source.water_block_level(coord.x, coord.z);
        let key = if level.is_some() {
            coord.with_y(i32::MIN)
        } else {
            coord
        };
        *depths.entry(key).or_insert_with(|| match level {
            Some(level) => {
                let top = coord.with_y(water_block_top(level) as i32 - 1);
                (0..CHUNK_SIZE as i32)
                    .take_while(|&d| source.terrain(top - IVec3::Y * d) == BlockType::Water)
                    .count() as f32
            }
            None => source.water_depth_blocks(coord),
        })
    };

    let size = CHUNK_SIZE as i32;
    let mut blocks = vec![BlockType::Air; (size * size * size) as usize];
    let non_air = source.non_air();
    for &(coord, block) in &non_air {
        blocks[grid_index(size, coord)] = block;
    }

    // each column's surface at each of its corners and the columns joining it there, shared by its blocks
    let corners = RefCell::new(HashMap::new());
    let corner_of = |block_coord: IVec3, level: f32, position: [f32; 3]| {
        let (dx, dz) = corner_signs(position);
        let key = (block_coord.x, block_coord.z, dx, dz);
        if let Some(&found) = corners.borrow().get(&key) {
            return found;
        }
        let mut corner = water_corner(
            &mut |x, z| source.water_level(x, z),
            (block_coord.x, block_coord.z),
            level,
            (dx, dz),
        );
        // held over the bed of every column joining it, or a ramp down a steep run dips under the beds and they show through
        let bed = corner
            .columns()
            .iter()
            .filter_map(|&(x, z)| {
                let top = water_block_top(source.water_block_level(x, z)?) as i32 - 1;
                let water = (0..CHUNK_SIZE as i32)
                    .take_while(|&d| source.terrain(IVec3::new(x, top - d, z)) == BlockType::Water)
                    .count() as i32;
                (water > 0).then_some((top - water + 1) as f32)
            })
            .fold(f32::NEG_INFINITY, f32::max);
        corner.height = corner.height.max(bed + WATER_DROP + WATER_BED_MARGIN);
        // held under the ground of any dry column solid just under the corner, which its blocks all see alike
        let under = (corner.height - WATER_DROP).floor() as i32 - 1;
        let bank = [(dx, 0), (0, dz), (dx, dz)]
            .into_iter()
            .map(|(ox, oz)| IVec3::new(block_coord.x + ox, under, block_coord.z + oz))
            .filter(|c| source.water_level(c.x, c.z).is_none() && is_solid(source.block(*c)))
            .map(|c| {
                (1..)
                    .find(|&up| !is_solid(source.block(c + IVec3::Y * up)))
                    .unwrap() as f32
                    + c.y as f32
            })
            .fold(f32::INFINITY, f32::min);
        if !source.flowing(block_coord.x, block_coord.z) {
            corner.height = corner.height.min(bank + WATER_DROP - WATER_BANK_MARGIN);
        }
        corners.borrow_mut().insert(key, corner);
        corner
    };

    // the ground first, as the water's shore is cut along it
    let mut floor = Floor::default();
    let from = opaque.indices.len();
    let (mut beside, mut drawn) = (Vec::new(), Vec::new());
    super::nets::mesh_nets(source, &mut opaque, grass_tint, light, cell_size, &mut beside, &mut drawn);
    // only full-detail ground carries plants, the player and a cut shore, which stand on its neighbours' edges too
    if cell_size == 1 {
        let mut triangles: Vec<[Vec3; 3]> = (from..opaque.indices.len())
            .step_by(3)
            .map(|i| std::array::from_fn(|k| Vec3::from(opaque.vertices[opaque.indices[i + k] as usize].position)))
            .collect();
        let (past, past_drawn): (Vec<_>, Vec<_>) = beside.into_iter().unzip();
        triangles.extend(past);
        drawn.extend(past_drawn);
        floor = Floor::with_drawn(triangles, drawn);
    }

    for &(block_coord, block) in &non_air {
        if block != BlockType::Water {
            continue;
        }

        // shallow water in a coarse cell is drawn to its real surface, not the cell's top
        let surface_top = source.water_surface_top(block_coord);
        let top = surface_top.map_or(0.5 - lowering, |top| (top - lowering).max(-0.45));
        let sheet = cell_size == 1 && source.water_sheet(block_coord.x, block_coord.z);
        let hush = cell_size == 1 && source.water_hush(block_coord.x, block_coord.z);
        // a sheet's sides are whole blocks, but its top follows the corners it shares with the surface beside it
        let top_level = if sheet {
            source.water_level(block_coord.x, block_coord.z)
        } else {
            None
        };
        // the sides of a fall's sheet reach the block above, or stacked blocks show a seam between them
        let top = if sheet && source.block(block_coord + IVec3::Y) == BlockType::Water {
            0.5
        } else {
            top
        };
        // fresh water at full detail is drawn to its spread surface, a slope down the river, not to whole blocks
        let level = if cell_size == 1
            && surface_top.is_none()
            && !source.water_sheet(block_coord.x, block_coord.z)
        {
            source.water_level(block_coord.x, block_coord.z)
        } else {
            None
        };
        // the block the real surface lies in (`water_block_top`): the surface may leave it, blocks under are cut to it
        let top_block = source
            .water_block_level(block_coord.x, block_coord.z)
            .is_some_and(|level| water_block_top(level) as i32 - 1 == block_coord.y);
        let open = |block: BlockType| {
            matches!(block, BlockType::Air | BlockType::Leaves) || block.is_flora()
        };
        let under = block_coord - IVec3::Y;
        let water_face_at = |i: usize| {
            // no skirt where flowing water under has a side of its own there, as down a fall, or the two overlap
            let skirt = level.is_some()
                && top_block
                && !(source.flowing(block_coord.x, block_coord.z)
                    && source.block(under) == BlockType::Water
                    && open(source.block(under + FACE_NORMAL_OFFSET[i])));
            // the top block's sides follow the corners too, so the sheet's edge is at the surface beside it
            let at_level = if i == 4 || top_block {
                level.or(top_level)
            } else {
                level
            };
            water_face(i, top, skirt, &mut |position| {
                let corner = corner_of(block_coord, at_level?, position);
                // unclamped to the block, so blocks either side of a step meet at their shared corner, even outside it
                let height = corner.height - WATER_DROP - block_coord.y as f32 - 0.5;
                Some((
                    if top_block { height } else { height.min(0.5) },
                    corner.slope,
                ))
            })
        };
        for (i, offset) in FACE_NORMAL_OFFSET.into_iter().enumerate() {
            if !open(source.block(block_coord + offset)) {
                continue;
            }
            let mut face = water_face_at(i);
            // the surface reaches out over a sculpted bank to meet it, each corner toward the dry columns round it, alike for all
            let mut shore = false;
            if i == 4 && top_block && cell_size == 1 {
                for v in face.iter_mut() {
                    let corner = block_coord.as_vec3() + Vec3::new(v.position[0], 0.0, v.position[2]);
                    let toward: Vec3 = [(-0.5, -0.5), (0.5, -0.5), (-0.5, 0.5), (0.5, 0.5)]
                        .into_iter()
                        .map(|(dx, dz)| Vec3::new(dx, 0.0, dz))
                        .filter(|d| {
                            let column = (corner + *d).round().as_ivec3().with_y(block_coord.y);
                            source.water_level(column.x, column.z).is_none() && super::nets::ground(source.block(column))
                        })
                        .sum();
                    let reach = toward.normalize_or_zero() * SHORE_REACH;
                    shore |= reach != Vec3::ZERO;
                    v.position[0] += reach.x;
                    v.position[2] += reach.z;
                }
            }
            // a sheet's sides face straight out, whatever the slope of the corner their top edge follows
            if i < 4 && sheet {
                for (v, flat) in face.iter_mut().zip(CUBE[i]) {
                    v.normal = flat.normal;
                }
            }
            // the foot of a fall's sheet reaches down to the pool's surface, which lies a little under the top of its block
            if i < 4 && sheet && source.block(block_coord + offset - IVec3::Y) == BlockType::Water {
                for v in face.iter_mut().filter(|v| v.position[1] <= -0.5) {
                    v.position[1] = -0.5 - lowering - 1.0;
                }
                let pool = source.water_level(block_coord.x + offset.x, block_coord.z + offset.z);
                if let Some(drop) = top_level.zip(pool).map(|(top, pool)| top - pool).filter(|&drop| drop >= MIST_FROM) {
                    push_mist(&mut spray, block_coord, i, drop, block_coord.y as f32 - 0.5 - lowering - 1.0);
                }
            }
            // a step down to a column whose surface meets this one's is closed by the sloped tops
            let beside = (block_coord.x + offset.x, block_coord.z + offset.z);
            if i < 4
                && level.is_some_and(|own| {
                    CUBE[i]
                        .iter()
                        .filter(|v| v.position[1] == 0.5)
                        .all(|v| corner_of(block_coord, own, v.position).joins(beside))
                })
            {
                continue;
            }
            // a side of a block the spread surface is lowered under
            if i < 4 && !top_block && face.iter().all(|v| v.position[1] <= -0.5) {
                continue;
            }
            // top face only carries shore, depth, flag, distance (RGBA); waves follow the flag so shared edges agree
            let colors = face.map(|v| {
                if i != 4 {
                    return [0.0, 0.0, 0.0, 1.0];
                }
                // swell here from neighbouring columns' water: zero at a fall's sheet, equal on shared corners
                let calm = if cell_size == 1 {
                    let (sx, sz) = corner_signs(v.position);
                    let (mut total, mut count) = (0.0, 0.0);
                    for (dx, dz) in [(0, 0), (sx, 0), (0, sz), (sx, sz)] {
                        let (cx, cz) = (block_coord.x + dx, block_coord.z + dz);
                        if source.water_level(cx, cz).is_some() {
                            total += source.water_calm(cx, cz);
                            count += 1.0;
                        }
                    }
                    if count > 0.0 {
                        total / count
                    } else {
                        1.0
                    }
                } else {
                    1.0
                };
                // a negative distance marks the top of a fall's water, whose back is not drawn
                [
                    if sheet {
                        0.0
                    } else {
                        vertex_shore_factor(source, block_coord, i, v.position)
                    },
                    vertex_water_depth(&mut depth_of, block_coord, i, v.position)
                        / CHUNK_SIZE as f32,
                    calm,
                    if hush {
                        -1.0
                    } else {
                        vertex_shore_distance(source, block_coord, i, v.position)
                    },
                ]
            });
            if shore {
                push_shore(&mut water, &face, &colors, block_coord.as_vec3(), Tile::Water.atlas_cell(), &floor);
            } else {
                water.push_face(&face, block_coord.as_vec3(), Tile::Water.atlas_cell(), &colors);
            }
            if let Some(own) = level.filter(|_| top_block) {
                let height = face.iter().map(|v| v.position[1]).sum::<f32>() / 4.0;
                if i == 4 && source.spring_pool(block_coord.x, block_coord.z) {
                    push_bubbles(&mut spray, block_coord, height);
                }
                push_spray(&mut spray, block_coord, i, own, height, source, &corner_of);
            }
        }
    }

    // the only cubes left are trees' when they're drawn as cubes, see `MeshStyle::tree_shapes`, and most chunks have none
    if non_air.iter().any(|&(_, block)| matches!(block, BlockType::Leaves | BlockType::Log)) {
        mesh_opaque_greedy(
            &GridView {
                size,
                blocks: &blocks,
                source,
            },
            &CUBE,
            &mut opaque,
            style,
            if textured { cell_size as f32 } else { 1.0 },
            grass_tint,
            light,
        );
    }
    if cell_size == 1 {
        let plants = non_air.iter().filter(|(_, block)| block.is_flora()).map(|&(coord, block)| (coord + grass_tint.origin, block));
        mesh_flora(plants, &mut opaque, grass_tint, source, light, &floor, None);
        if style.tree_shapes {
            // a trunk reaches a block down into sculpted ground, which can lie below its block's top
            mesh_trees(&faces, &mut opaque, grass_tint, light, 1.0);
        }
    } else if let Some(fade) = style.far_flora {
        mesh_flora(source.plants().iter().copied(), &mut opaque, grass_tint, source, light, &floor, Some(fade));
    }
    // sky light there is rarely bright under a canopy, and these boxes are too small to shade smoothly
    const BOX_LIGHT: f32 = 0.8;
    // boxes of wider cells fill leaves' holes, as one so wide would show through to its back where they line up
    let box_holes = cell_size <= BOX_TEXTURE_MAX_CELL;
    opaque.boxes = Some((
        opaque.vertices.len(),
        if box_holes { TEXTURED } else { TEXTURED_SOLID },
    ));
    let mut stems = [MeshBuffers::default(), MeshBuffers::default()];
    for tree_box in source.tree_boxes() {
        let (centre, extent) = (
            (tree_box.min + tree_box.max) / 2.0,
            tree_box.max - tree_box.min,
        );
        let tint = if tree_box.block.lod_tile().tinted() {
            grass_tint.at(centre) * tree_box.tint
        } else {
            tree_box.tint
        };
        if tree_box.shape != BoxShape::Cuboid {
            let cell = cell_size as f32;
            if !is_stem(tree_box, cell) {
                far_shape(&mut opaque, tree_box, tint, cell, BOX_LIGHT);
            } else if cell_size == 1 {
                stem(&mut stems[0], tree_box, tint, cell, BOX_LIGHT, false);
                stem(&mut stems[1], tree_box, tint, cell, BOX_LIGHT, true);
            } else {
                stem(&mut opaque, tree_box, tint, cell, BOX_LIGHT, true);
            }
            continue;
        }
        let faces = match tree_box.faces {
            BoxFaces::All => &CUBE[..],
            BoxFaces::Sides => &CUBE[..4],
        };
        for face in faces {
            let tile = tree_box.block.tile(Face::of_normal_y(face[0].normal[1]));
            let positions = std::array::from_fn(|j| {
                let mut corner = Vec3::from(face[j].position);
                if corner.y > 0.0 {
                    corner *= Vec3::new(1.0 - tree_box.taper, 1.0, 1.0 - tree_box.taper);
                }
                (centre + corner * extent).to_array()
            });
            let uvs = tiled_uvs(
                &positions,
                &std::array::from_fn(|j| face[j].uv),
                cell_size as f32,
            );
            opaque.push_tiled_quad(
                positions,
                face[0].normal,
                uvs,
                [tint.extend(tile.atlas_cell()).to_array(); 4],
                [BOX_LIGHT; 4],
            );
        }
    }

    let carpet = carpet(&floor).map(std::sync::Arc::new);
    let (floor, floor_drawn) = floor.into_parts();
    ChunkMeshes {
        floor,
        floor_drawn,
        opaque: opaque.build_mesh(),
        cutout: None,
        stems: (!stems[0].vertices.is_empty()).then(|| stems.map(|s| s.build_mesh())),
        water: (!water.vertices.is_empty()).then(|| water.build_mesh()),
        spray: (!spray.vertices.is_empty()).then(|| spray.build_mesh()),
        carpet,
    }
}

// Fresh water sprays where a run is steeper than this (a ~3 block drop spreads to it), eases off, and where it falls.
const SPRAY_SLOPE: f32 = 0.3;
// Rising plumes and scattering droplets thrown up at each.
const SPRAY_PLUMES: u32 = 2;
const SPRAY_DROPLETS: u32 = 4;
// A fall at least this high throws up mist where its sheet lands, the more of it and the bigger its puffs the higher it is.
const MIST_FROM: f32 = 8.0;
const MIST_PUFFS: u32 = 3;
// Bubbles rising through each block of a spring's pool.
const SPRING_BUBBLES: u32 = 3;
// The share of them left out at random.
const SPRAY_GAPS: f32 = 0.45;

// Three values 0..1 for the `k`th particle off face `i` of the block at `block_coord`.
fn spray_random(block_coord: IVec3, i: usize, k: u32) -> [f32; 3] {
    let seed = (block_coord.y as u32).wrapping_mul(97) ^ (i as u32 * 64 + k * 3);
    [0, 1, 2].map(|j| unit(seed + j, block_coord.x, block_coord.z) as f32)
}

// Mist off the foot of a fall's sheet at block `block_coord`, face `i`: big slow puffs, bigger the farther the water fell, which show from far off.
fn push_mist(spray: &mut MeshBuffers, block_coord: IVec3, i: usize, drop: f32, foot: f32) {
    let out = FACE_NORMAL_OFFSET[i].as_vec3();
    let size = (0.5 + drop * 0.03).min(4.0);
    for k in 0..MIST_PUFFS {
        let [u, v, seed] = spray_random(block_coord, i, k + 40);
        let at = Vec3::new(block_coord.x as f32, foot, block_coord.z as f32) + out * (0.6 + v) + Vec3::new(out.z, 0.0, out.x).abs() * (u - 0.5);
        spray.push_particle(at, out * 1.2 + Vec3::Y * (1.0 + size * 0.5), seed, size, false, spray_random(block_coord, i, k + 50)[0]);
    }
}

// A spring's pool bubbles up from its bed through the surface `height` up the block at `block_coord`.
fn push_bubbles(spray: &mut MeshBuffers, block_coord: IVec3, height: f32) {
    for k in 0..SPRING_BUBBLES {
        let [u, v, seed] = spray_random(block_coord, 4, k + 16);
        let at = block_coord.as_vec3() + Vec3::new(u - 0.5, height - 0.6, v - 0.5);
        spray.push_particle(
            at,
            Vec3::Y * 0.9,
            seed,
            0.06,
            false,
            spray_random(block_coord, 4, k + 20)[0],
        );
    }
}

// Spray off a sloped top block's face, surface `height` up it: at the foot of a steep run and of a fall down a side.
fn push_spray(
    spray: &mut MeshBuffers,
    block_coord: IVec3,
    i: usize,
    own: f32,
    height: f32,
    source: &impl BlockSource,
    corner_of: &impl Fn(IVec3, f32, [f32; 3]) -> WaterCorner,
) {
    let random = |k: u32| spray_random(block_coord, i, k);
    let slope_of = |column: IVec3, level: f32| {
        CUBE[4].iter().fold(Vec2::ZERO, |sum, v| {
            sum + Vec2::from(corner_of(column, level, v.position).slope) / 4.0
        })
    };
    // where on the face, which way it's thrown and how hard
    let (base, down, strength) = if i == 4 {
        let slope = slope_of(block_coord, own);
        let steep = slope.length();
        if steep <= SPRAY_SLOPE {
            return;
        }
        let down = -slope / steep;
        // only at the foot, a band where one of the next two columns downhill runs gentler, or there are none
        let step = if down.x.abs() > down.y.abs() {
            IVec3::new(down.x.signum() as i32, 0, 0)
        } else {
            IVec3::new(0, 0, down.y.signum() as i32)
        };
        let easing = [1, 2].into_iter().any(|n| {
            let next = block_coord + step * n;
            source
                .water_level(next.x, next.z)
                .is_none_or(|level| slope_of(next, level).length() < 0.75 * steep)
        });
        if !easing {
            return;
        }
        (
            block_coord.as_vec3() + Vec3::Y * height + down.extend(0.0).xzy() * 0.3,
            down,
            steep,
        )
    } else if i < 4 {
        // a fall, onto the lower water beside
        let offset = FACE_NORMAL_OFFSET[i];
        let Some(below) = source.water_level(block_coord.x + offset.x, block_coord.z + offset.z)
        else {
            return;
        };
        let foot = below - WATER_DROP - 0.5;
        let base = block_coord.with_y(0).as_vec3() + offset.as_vec3() * 0.6 + Vec3::Y * foot;
        (base, offset.as_vec3().xz(), (own - below).max(1.0))
    } else {
        return;
    };
    let along = Vec3::new(-down.y, 0.0, down.x);
    let burst = random(15)[0];
    for k in 0..SPRAY_PLUMES + SPRAY_DROPLETS {
        let [u, v, seed] = random(k);
        // some left out at random, so a foot's spray is scattered, not a row along it
        if random(k + 8)[0] < SPRAY_GAPS {
            continue;
        }
        let at = base + along * (u - 0.5) + down.extend(0.0).xzy() * (v - 0.5);
        if k < SPRAY_PLUMES {
            // a plume rises off the foot, leaning a little downstream
            let flow = down.extend(0.0).xzy() * 0.4 + Vec3::Y * (0.8 + 0.6 * strength.min(2.0));
            spray.push_particle(at, flow, seed, 0.16, false, burst);
        } else {
            // droplets scatter, mostly downstream, the shader spreading each life another way
            let flow = down.extend(0.0).xzy() * (1.2 + strength.min(2.0))
                + Vec3::Y * (1.5 + strength.min(2.0));
            spray.push_particle(at, flow, seed, 0.06, true, burst);
        }
    }
}

// How much of the way to the oxblood tint the long grasses go, where it is coldest.
const OXBLOOD_STRENGTH: f32 = 0.7;

// How far in from the block's corners flora's quads reach, so neighbouring plants don't touch.
const FLORA_INSET: f32 = 0.05;
// Plant offset from its block's centre and shortfall under a block; grass varies more, so meadows aren't cut level.
const FLORA_JITTER: f32 = 0.18;
const GRASS_SHORTEN: f32 = 0.45;
const FLORA_SHORTEN: f32 = 0.2;
// How dark a plant is at its roots, to its tips, as the grass round it shades them.
const FLORA_ROOT_SHADE: f32 = 0.65;
// Plant height and width as a share of its block, at least and at most; grasses may top a block where nothing is above.
const SIZE_RANGE: (f32, f32) = (0.7, 1.25);
const WIDTH_RANGE: (f32, f32) = (0.6, 1.3);
// How much wider a LOD node draws a clump's one plant than full detail's first, for the others it leaves out.
const FAR_CLUMP_WIDTH: f32 = 1.5;
// How far a block's further plants stand off its centre, at the most.
const FLORA_EXTRA_REACH: f32 = 0.3;
// Shrubs/heath: six planes in a star reaching past the block so clusters carpet; quad height and half width in blocks.
const SHRUB_HEIGHT: (f32, f32) = (1.8, 2.5);
const SHRUB_HALF_WIDTH: (f32, f32) = (1.3, 1.8);
const HEATH_HEIGHT: (f32, f32) = (1.6, 2.2);
const HEATH_HALF_WIDTH: (f32, f32) = (1.2, 1.6);
// The jungle's big fern (three crossed pairs, as the shrub) and the savanna's long grass, which grows over two blocks.
const BIG_FERN_HEIGHT: (f32, f32) = (1.9, 3.3);
const BIG_FERN_HALF_WIDTH: (f32, f32) = (1.1, 1.8);
const LONG_GRASS_HEIGHT: (f32, f32) = (1.7, 2.7);
// What the long grass's tint is multiplied by: the savanna's grass bleaches to straw in the sun.
const LONG_GRASS_GOLD: Vec3 = Vec3::new(1.06, 0.97, 0.80);
// Between 0 and 1 for the block at `coord`, the same every time it's meshed, so remeshing keeps what grows where.
pub fn hash01(coord: IVec3, salt: u32) -> f32 {
    let h = (coord.x as u32)
        .wrapping_mul(0x9E37_79B1)
        .wrapping_add((coord.z as u32).wrapping_mul(0x85EB_CA77))
        .wrapping_add((coord.y as u32).wrapping_mul(0x27D4_EB2F))
        .wrapping_add(salt.wrapping_mul(0xC2B2_AE3D));
    let h = (h ^ (h >> 15)).wrapping_mul(0x2C1B_3C6D);
    (h ^ (h >> 13)) as f32 / u32::MAX as f32
}

pub(super) fn between(range: (f32, f32), unit: f32) -> f32 {
    range.0 + (range.1 - range.0) * unit
}

// One plant: two quads crossed at right angles, turned by `angle`, rooted at `root`, tips leaning by `lean`.
pub(super) struct Tuft {
    pub(super) root: Vec3,
    // which way the ground under it faces: its foot follows that slope and it leans partway with it
    pub(super) ground: Vec3,
    pub(super) height: f32,
    pub(super) half_width: f32,
    pub(super) angle: f32,
    pub(super) lean: Vec3,
}

// Flora as two crossed quads, seen from both sides; v = 0 at the top so `foliage.wesl` sways tips; `scale` is blocks per unit.
pub(super) fn push_tuft(buffers: &mut MeshBuffers, tuft: &Tuft, scale: f32, atlas_cell: f32, tint: Vec3, lit: f32) {
    push_clump(buffers, tuft, scale, atlas_cell, tint * FLORA_ROOT_SHADE, tint, lit, 0.0);
}

// As `push_tuft`, tinted `root_tint` at the roots and `tip_tint` at the tips, its uvs' u moved on by `u_offset`.
#[allow(clippy::too_many_arguments)]
pub(super) fn push_clump(buffers: &mut MeshBuffers, tuft: &Tuft, scale: f32, atlas_cell: f32, root_tint: Vec3, tip_tint: Vec3, lit: f32, u_offset: f32) {
    push_spine(buffers, tuft, 1, scale, atlas_cell, (root_tint, tip_tint), lit, (u_offset, 0.0));
}

// As `push_clump` in `segments` stacked up its height, each leaning further than the one below (the lean goes by height squared), its uvs moved on by `offset`.
#[allow(clippy::too_many_arguments)]
pub(super) fn push_spine(buffers: &mut MeshBuffers, tuft: &Tuft, segments: u32, scale: f32, atlas_cell: f32, (root_tint, tip_tint): (Vec3, Vec3), lit: f32, (u_offset, v_offset): (f32, f32)) {
    let alpha = atlas_cell + flora_height_code(tuft.height * scale);
    let (sin, cos) = libm::sincosf(tuft.angle);
    for across in [Vec3::new(cos, 0.0, sin), Vec3::new(-sin, 0.0, cos)] {
        let ground = tuft.ground;
        // a corner follows the ground at most as far as it is across, so cliffs don't stretch a quad into a spike
        let slope = |d: Vec3| (-(ground.x * d.x + ground.z * d.z) / ground.y.max(0.1)).clamp(-d.length(), d.length());
        let tilt = Vec3::new(ground.x, 0.0, ground.z) * (SLOPE_LEAN * tuft.height);
        let corner = |side: f32, t: f32| {
            let out = across * (side * tuft.half_width);
            (tuft.root + out + Vec3::Y * (tuft.height * t + slope(out)) + (tuft.lean + tilt) * (t * t)).to_array()
        };
        let tint = |t: f32| (root_tint * (1.0 - t) + tip_tint * t).extend(alpha).to_array();
        for s in 0..segments {
            let (low, high) = (s as f32 / segments as f32, (s + 1) as f32 / segments as f32);
            let (v_low, v_high) = (v_offset + 1.0 - low, v_offset + 1.0 - high);
            buffers.push_tiled_quad(
                [corner(-1.0, high), corner(-1.0, low), corner(1.0, high), corner(1.0, low)],
                [0.0, 1.0, 0.0],
                [[u_offset, v_high], [u_offset, v_low], [u_offset + 1.0, v_high], [u_offset + 1.0, v_low]],
                [tint(high), tint(low), tint(high), tint(low)],
                [lit; 4],
            );
        }
    }
}

// A plant's height rides in its vertex alpha's fraction for `flora_height` in `foliage.wesl`; see `FLORA_HEIGHT_CODE`.
pub(crate) const FLORA_HEIGHT_SPAN: f32 = 4.0;
pub(crate) const FLORA_HEIGHT_CODE: f32 = 0.4;
// A half-float's step at atlas cells 32 to 39 is 1/32, so a coded height is good to half that many heights a unit.
pub(crate) const FLORA_HEIGHT_STEP: f32 = FLORA_HEIGHT_SPAN / (2.0 * FLORA_HEIGHT_CODE) / 64.0;

pub(super) fn flora_height_code(height: f32) -> f32 {
    ((height / FLORA_HEIGHT_SPAN).clamp(0.0, 1.0) * 2.0 - 1.0) * FLORA_HEIGHT_CODE
}

// How finely a shore's water surface is cut along the ground, in cuts a block.
const SHORE_CUTS: usize = 4;

// A water top `face` (corners -x+z, -x-z, +x+z, +x-z) cut where sculpted ground rises through it.
fn push_shore(water: &mut MeshBuffers, face: &[Vertex; 4], colors: &[[f32; 4]; 4], at: Vec3, cell: f32, floor: &Floor) {
    // the face's corners by where they lie across it, (s, t) = (0, 0), (1, 0), (0, 1), (1, 1)
    let [c00, c10, c01, c11] = [1, 3, 0, 2];
    let blend = |get: &dyn Fn(usize) -> Vec4, s: f32, t: f32| {
        get(c00).lerp(get(c10), s).lerp(get(c01).lerp(get(c11), s), t)
    };
    let point = |s: f32, t: f32| {
        let position = blend(&|c| Vec3::from(face[c].position).extend(0.0), s, t).truncate();
        let normal = blend(&|c| Vec3::from(face[c].normal).extend(0.0), s, t).truncate().normalize_or_zero();
        let uv = blend(&|c| Vec4::new(face[c].uv[0], face[c].uv[1], 0.0, 0.0), s, t);
        let color = blend(&|c| Vec4::from(colors[c]), s, t);
        // how far the water lies over the ground here: the highest face under it, or a bank up to a block and a half over it
        let world = position + at;
        let over = floor.surface(world, 3.0, 1.5).map_or(1.0, |(ground, _)| world.y - ground);
        (Vertex { position: position.to_array(), normal: normal.to_array(), uv: [uv.x, uv.y] }, color.to_array(), over)
    };
    let n = SHORE_CUTS;
    let grid: Vec<_> = (0..=n).flat_map(|j| (0..=n).map(move |i| (i, j))).map(|(i, j)| point(i as f32 / n as f32, j as f32 / n as f32)).collect();
    let at_grid = |i: usize, j: usize| &grid[j * (n + 1) + i];
    let mix = |a: &(Vertex, [f32; 4], f32), b: &(Vertex, [f32; 4], f32)| {
        let k = a.2 / (a.2 - b.2);
        let lerp3 = |p: [f32; 3], q: [f32; 3]| Vec3::from(p).lerp(Vec3::from(q), k).to_array();
        (
            Vertex { position: lerp3(a.0.position, b.0.position), normal: lerp3(a.0.normal, b.0.normal), uv: [a.0.uv[0] + (b.0.uv[0] - a.0.uv[0]) * k, a.0.uv[1] + (b.0.uv[1] - a.0.uv[1]) * k] },
            Vec4::from(a.1).lerp(Vec4::from(b.1), k).to_array(),
        )
    };
    let uv_scale = 1.0 / ochre_base::block::TILE_COUNT as f32;
    for j in 0..n {
        for i in 0..n {
            // round the cell as the face winds, keeping corners over ground and points between where the ground rises through
            let ring = [at_grid(i, j), at_grid(i + 1, j), at_grid(i + 1, j + 1), at_grid(i, j + 1)];
            let mut kept: Vec<(Vertex, [f32; 4])> = Vec::new();
            for k in 0..4 {
                let (a, b) = (ring[k], ring[(k + 1) % 4]);
                if a.2 > 0.0 {
                    kept.push((a.0, a.1));
                }
                if (a.2 > 0.0) != (b.2 > 0.0) {
                    kept.push(mix(a, b));
                }
            }
            if kept.len() < 3 {
                continue;
            }
            let first = water.vertices.len() as u32;
            for (v, color) in &kept {
                water.vertices.push(Vertex {
                    position: (Vec3::from(v.position) + at).into(),
                    normal: v.normal,
                    uv: [uv_scale * (v.uv[0] + cell), v.uv[1]],
                });
                water.colors.push(*color);
            }
            for k in 1..kept.len() as u32 - 1 {
                water.indices.extend([first, first + k, first + k + 1]);
            }
        }
    }
}

// How far a plant's root sinks into sculpted ground, so a slope doesn't show daylight under one side.
const ROOT_SINK: f32 = 0.08;
// How far down and up from its block's foot a plant looks for sculpted ground (smoothing can move it a block or more).
const ROOT_REACH: (f32, f32) = (2.0, 0.6);
// How much of the slope it stands on a plant leans with.
const SLOPE_LEAN: f32 = 0.5;

// Plants (block and kind) drawn in the mesh `grass_tint` places; a LOD node passes `far` to skip those past `mid`.
fn mesh_flora(
    plants: impl IntoIterator<Item = (IVec3, BlockType)>,
    buffers: &mut MeshBuffers,
    grass_tint: &GrassTint,
    source: &impl BlockSource,
    light: &impl Deref<Target = SkyLight>,
    floor: &Floor,
    far: Option<FloraFade>,
) {
    let scale = grass_tint.scale;
    let cell = |world: IVec3| grass_tint.local_of(world.as_vec3()).round().as_ivec3();
    // a root on sculpted ground, and which way the ground there faces
    let rooted = |root: Vec3| {
        floor
            .surface(root, ROOT_REACH.0 / scale, ROOT_REACH.1 / scale)
            .map_or((root, Vec3::Y), |(y, facing)| (root.with_y(y - ROOT_SINK / scale), facing))
    };
    // a half-float vertex alpha codes a height to within `FLORA_HEIGHT_STEP`, which the shader may read as taller
    let drawn = |height: f32| far.is_none_or(|fade| fade.gone_at(height + FLORA_HEIGHT_STEP) > fade.mid);
    for (world, block) in plants {
        // by where it is in the world, so every chunk's flora isn't the same, and a LOD node's is full detail's
        let jitter = |salt: u32| hash01(world, salt);
        let grass = matches!(
            block,
            BlockType::TallGrass | BlockType::ShortGrass | BlockType::SeedGrass | BlockType::FeatherGrass | BlockType::LongGrass
        );
        let shorten = if grass { GRASS_SHORTEN } else { FLORA_SHORTEN };
        // grasses may top a block where the cell above is open; LOD nodes look past the ground's own cell
        let room = !source.block(cell(world + IVec3::Y * if far.is_some() { 2 } else { 1 })).is_opaque();
        let long = block == BlockType::LongGrass;
        let tallest = if long && room { LONG_GRASS_HEIGHT.1 } else if grass && room { SIZE_RANGE.1 } else { 1.0 };
        let base_height = if long {
            between(LONG_GRASS_HEIGHT, jitter(4)).min(tallest)
        } else {
            ((1.0 - jitter(3) * shorten) * between(SIZE_RANGE, jitter(4))).min(tallest)
        };
        let big = match block {
            BlockType::Shrub => Some((SHRUB_HEIGHT, SHRUB_HALF_WIDTH)),
            BlockType::Heath => Some((HEATH_HEIGHT, HEATH_HALF_WIDTH)),
            BlockType::BigFern => Some((BIG_FERN_HEIGHT, BIG_FERN_HALF_WIDTH)),
            _ => None,
        };
        // under a roof or a branch a big plant stays within its block
        let big_height = big.map(|(heights, _)| between(heights, jitter(3)).min(if room { f32::MAX } else { 1.0 }));
        if !drawn(big_height.unwrap_or(base_height)) {
            continue;
        }
        let reach = (0.5 - FLORA_INSET) * std::f32::consts::SQRT_2;
        let tile = block.tile(Face::Side);
        // block foot in local units with only offsets after, so full detail's sums stay as small as chunk coordinates
        let foot = grass_tint.local_of(world.as_vec3()) - Vec3::Y * (0.5 / scale);
        // tinted just as the grass it grows from, see `mesh_opaque_greedy`
        let tint = if tile.tinted() || tile.stem_tinted() {
            let tint = grass_tint.cold_at(foot);
            // the long grasses in the cold go oxblood, to bridge between the heath, the short ones less so
            let oxblood = match block {
                BlockType::TallGrass | BlockType::SeedGrass => OXBLOOD_STRENGTH,
                BlockType::ShortGrass => OXBLOOD_STRENGTH * 0.4,
                _ => 0.0,
            } * grass_tint.oxblood_at(foot);
            let tint = tint.lerp(OXBLOOD_TINT, oxblood);
            // and in the patches the ground has, so a tuft is the colour of the grass it stands in
            let tint = match block {
                BlockType::TallGrass | BlockType::ShortGrass => grass_tint.mosaic(tint, foot),
                BlockType::SeedGrass => grass_tint.cotton(grass_tint.mosaic(tint, foot), foot),
                _ => tint,
            };
            tint * source.forest_shade(foot) * if long { LONG_GRASS_GOLD } else { Vec3::ONE }
        } else {
            Vec3::ONE
        };
        // a LOD cell the ground tops out in is solid and dark, though the plant stands in the air over it
        let above = if far.is_some() { 2 } else { 0 };
        let lit = (0..=above).map(|up| light.level(cell(world + IVec3::Y * up))).max().unwrap_or(0) as f32 / MAX_LIGHT as f32;
        let tuft = |(root, ground): (Vec3, Vec3), height: f32, half_width: f32, angle: f32| Tuft {
            root,
            ground,
            height: height / scale,
            half_width: half_width / scale,
            angle,
            lean: Vec3::ZERO,
        };
        if let (Some((_, widths)), Some(height)) = (big, big_height) {
            let angle = jitter(5) * std::f32::consts::FRAC_PI_2;
            let big_root = rooted(foot + Vec3::new((jitter(1) - 0.5) * FLORA_JITTER, 0.0, (jitter(2) - 0.5) * FLORA_JITTER) / scale);
            // three crossed pairs, 30 degrees apart, so it fills in seen from above and not a star of arms
            for turn in [0.0, std::f32::consts::FRAC_PI_6, std::f32::consts::FRAC_PI_3] {
                let tuft = tuft(big_root, height, between(widths, jitter(4)), angle + turn);
                push_tuft(buffers, &tuft, scale, tile.atlas_cell(), tint, lit);
            }
            continue;
        }
        // the first plant stays put and the rest stand round it, so a block is a clump; LOD nodes draw it a little wider
        let extras = if far.is_some() { 0 } else { match block {
            // a clump of long grass is thick, and each blade as tall
            BlockType::LongGrass => 2 + (jitter(10) < 0.6) as u32,
            _ if grass => 1 + (jitter(10) < 0.55) as u32,
            BlockType::Fern => (jitter(10) < 0.5) as u32,
            _ => (jitter(10) < 0.4) as u32,
        } };
        let clump = if far.is_some() { FAR_CLUMP_WIDTH } else { 1.0 };
        for k in 0..=extras {
            let salt = 20 * k;
            let (x, z) = if k == 0 {
                (
                    (jitter(1) - 0.5) * 2.0 * FLORA_JITTER,
                    (jitter(2) - 0.5) * 2.0 * FLORA_JITTER,
                )
            } else {
                (
                    (jitter(salt + 1) - 0.5) * 2.0 * FLORA_EXTRA_REACH,
                    (jitter(salt + 2) - 0.5) * 2.0 * FLORA_EXTRA_REACH,
                )
            };
            let height = if k == 0 {
                base_height
            } else {
                base_height * between((0.5, 0.95), jitter(salt + 3))
            };
            if !drawn(height) {
                continue;
            }
            let angle = if k == 0 {
                std::f32::consts::FRAC_PI_4
            } else {
                jitter(salt + 5) * std::f32::consts::PI
            };
            let tuft = tuft(rooted(foot + Vec3::new(x, 0.0, z) / scale), height, clump * reach * between(WIDTH_RANGE, jitter(salt + 4)), angle);
            push_tuft(buffers, &tuft, scale, tile.atlas_cell(), tint, lit);
        }
    }
}

