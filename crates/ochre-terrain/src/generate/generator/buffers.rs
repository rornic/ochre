use crate::chunk::CHUNK_SIZE;
use crate::generate::region_store::RegionStore;
use crate::generate::trees::TreeGround;
use crate::grass::{grass_in, Country, Place};
use super::flora::drift_flower;
use super::mesh::hash01;
use crate::lod::FloraFade;
use bevy::asset::RenderAssetUsages;
use bevy::math::{IVec3, Vec3};
use bevy::render::mesh::Indices;
use bevy::render::mesh::Mesh;
use bevy::render::mesh::VertexAttributeValues;
use ochre_base::biome::grass_tint;
use ochre_base::math::smoothstep;
use crate::generate::trees::hash;
use ochre_base::block::{BlockType, TILE_COUNT};
use ochre_base::terrain_source::TerrainSource;

// One mesh's vertex, index and colour data: opaque blocks and water get one each, as water needs alpha blending.
#[derive(Default)]
pub(super) struct MeshBuffers {
    pub(super) vertices: Vec<Vertex>,
    pub(super) indices: Vec<u32>,
    pub(super) colors: Vec<[f32; 4]>,
    // sky light per vertex, for block faces only, see `world.wesl`
    pub(super) lights: Vec<f32>,
    // whether faces draw their block's mean colour instead of its texture, see `world.wesl`
    pub(super) untextured: bool,
    // where tree boxes start and how they draw, which is on their own terms
    pub(super) boxes: Option<(usize, f32)>,
    // per vertex, what the sculpted ground packs in its mode (`uv_b.y`), for the vertices that have one, see `nets`
    pub(super) blends: Vec<f32>,
}

// The cube's faces along z store their normals reversed, so every mesh's do.
pub(super) fn stored_normal(normal: Vec3) -> [f32; 3] {
    [normal.x, normal.y, -normal.z]
}

// The value at `(u, v)` across a quad from its values at the four corners, [along ta][along tb].
fn blend_corners(corners: [[f32; 2]; 2], u: f32, v: f32) -> f32 {
    let along = |c: [f32; 2]| c[0] + (c[1] - c[0]) * v;
    along(corners[0]) + (along(corners[1]) - along(corners[0])) * u
}

// How a face draws, in each vertex's second uv (`world.wesl`): own tile, tile with leaf holes filled, or mean colour.
pub(super) const TEXTURED: f32 = 0.0;
pub(super) const TEXTURED_SOLID: f32 = 0.75;
pub(super) const UNTEXTURED: f32 = 1.0;

// Offset on `x` of mesh-computed uvs so `material_uv` reads them as blocks from the chunk's corner.
pub(super) const UNFOLDED: f32 = 1024.0;

impl MeshBuffers {
    pub(super) fn push_face(
        &mut self,
        vs: &[Vertex],
        position: Vec3,
        uv_offset: f32,
        colors: &[[f32; 4]],
    ) {
        let uv_scale = 1.0 / TILE_COUNT as f32;

        let triangle_start: u32 = self.vertices.len() as u32;
        for (v, color) in vs.iter().zip(colors.iter()) {
            self.vertices.push(Vertex {
                position: (Vec3::from(v.position) + position).into(),
                normal: v.normal,
                uv: [uv_scale * (v.uv[0] + uv_offset), v.uv[1]],
            });
            self.colors.push(*color);
        }
        self.push_quad_indices(triangle_start);
    }

    // A spray particle: corners at `base` the shader faces to the camera, thrown along `flow` (blocks/s).
    pub(super) fn push_particle(
        &mut self,
        base: Vec3,
        flow: Vec3,
        seed: f32,
        size: f32,
        droplet: bool,
        burst: f32,
    ) {
        let start = self.vertices.len() as u32;
        for uv in [[-1.0, -1.0], [1.0, -1.0], [-1.0, 1.0], [1.0, 1.0]] {
            self.vertices.push(Vertex {
                position: base.to_array(),
                normal: flow.to_array(),
                uv,
            });
            self.colors
                .push([seed, size, if droplet { 1.0 } else { 0.0 }, burst]);
        }
        self.push_quad_indices(start);
    }

    fn push_quad_indices(&mut self, start: u32) {
        self.indices.extend([0, 1, 2, 2, 1, 3].map(|i| start + i));
    }

    // `uvs` count tiles across the quad, and the colour alpha carries the atlas cell, see `world.wesl`.
    pub(super) fn push_tiled_quad(
        &mut self,
        positions: [[f32; 3]; 4],
        normal: [f32; 3],
        uvs: [[f32; 2]; 4],
        colors: [[f32; 4]; 4],
        lights: [f32; 4],
    ) {
        let triangle_start: u32 = self.vertices.len() as u32;
        for j in 0..4 {
            self.vertices.push(Vertex {
                position: positions[j],
                normal,
                uv: uvs[j],
            });
            self.colors.push(colors[j]);
            self.lights.push(lights[j]);
        }
        self.push_quad_indices(triangle_start);
    }

    // Triangles over `vertices` (position, normal, uv, colour), drawn from both sides with one light, for tiny shapes the material culls the backs of. The cutout material, which leaves and plants draw with, culls neither side, so they push each triangle once.
    pub(super) fn push_double_sided_mesh(
        &mut self,
        vertices: &[(Vec3, Vec3, [f32; 2], [f32; 4])],
        light: f32,
        triangles: &[[u32; 3]],
    ) {
        let both: Vec<[u32; 3]> = triangles.iter().flat_map(|&[a, b, c]| [[a, b, c], [a, c, b]]).collect();
        self.push_mesh(vertices, light, &both);
    }

    // As `push_double_sided_mesh`, each triangle once: for what the cutout material draws, and shapes whose insides never show, wound outward as `push_tiled_quad` is.
    pub(super) fn push_mesh(&mut self, vertices: &[(Vec3, Vec3, [f32; 2], [f32; 4])], light: f32, triangles: &[[u32; 3]]) {
        let start = self.vertices.len() as u32;
        for &(position, normal, uv, color) in vertices {
            self.vertices.push(Vertex {
                position: position.to_array(),
                normal: stored_normal(normal),
                uv,
            });
            self.colors.push(color);
            self.lights.push(light);
        }
        self.indices.extend(triangles.as_flattened().iter().map(|i| start + i));
    }

    // A fan from the first (centre) position to each rim position, with one light and normal, each triangle once as the cutout material draws both sides.
    pub(super) fn push_cutout_fan(
        &mut self,
        positions: &[[f32; 3]],
        normal: [f32; 3],
        uvs: &[[f32; 2]],
        colors: &[[f32; 4]],
        light: f32,
    ) {
        let start = self.vertices.len() as u32;
        for ((&position, &uv), &color) in positions.iter().zip(uvs).zip(colors) {
            self.vertices.push(Vertex {
                position,
                normal,
                uv,
            });
            self.colors.push(color);
            self.lights.push(light);
        }
        let rim = positions.len() as u32 - 1;
        for i in 0..rim {
            let (a, b) = (start + 1 + i, start + 1 + (i + 1) % rim);
            self.indices.extend([start, a, b]);
        }
    }

    // Vertices at every block step round the border, so neighbours share exact edge points and leave no cracks.
    pub(super) fn push_fan_quad(&mut self, quad: FanQuad) {
        let (w, h) = quad.size;
        let mut ring = Vec::with_capacity(2 * (w + h));
        ring.extend((0..w).map(|i| (i, 0)));
        ring.extend((0..h).map(|j| (w, j)));
        ring.extend((1..=w).rev().map(|i| (i, h)));
        ring.extend((1..=h).rev().map(|j| (0, j)));
        let mut push = |i: f32, j: f32| {
            let position = quad.corner + quad.ta * i + quad.tb * j;
            self.vertices.push(Vertex {
                position: position.into(),
                normal: quad.normal,
                uv: (quad.uv_at)(i, j),
            });
            let (u, v) = (i / w as f32, j / h as f32);
            self.colors.push((quad.color)(blend_corners(quad.ao, u, v), position));
            self.lights.push(blend_corners(quad.light, u, v));
            self.vertices.len() as u32 - 1
        };
        let centre = push(w as f32 / 2.0, h as f32 / 2.0);
        let first = centre + 1;
        for &(i, j) in &ring {
            push(i as f32, j as f32);
        }
        for k in 0..ring.len() as u32 {
            let (from, to) = (first + k, first + (k + 1) % ring.len() as u32);
            if quad.reversed {
                self.indices.extend([centre, to, from]);
            } else {
                self.indices.extend([centre, from, to]);
            }
        }
    }

    pub(super) fn build_mesh(self) -> Mesh {
        let mut mesh = Mesh::new(
            bevy::render::mesh::PrimitiveTopology::TriangleList,
            RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD,
        );
        mesh.insert_indices(Indices::U32(self.indices));
        mesh.insert_attribute(
            Mesh::ATTRIBUTE_POSITION,
            VertexAttributeValues::Float32x3(self.vertices.iter().map(|v| v.position).collect()),
        );
        mesh.insert_attribute(
            Mesh::ATTRIBUTE_NORMAL,
            VertexAttributeValues::Float32x3(self.vertices.iter().map(|v| v.normal).collect()),
        );
        mesh.insert_attribute(
            Mesh::ATTRIBUTE_UV_0,
            VertexAttributeValues::Float32x2(self.vertices.iter().map(|v| v.uv).collect()),
        );
        mesh.insert_attribute(
            Mesh::ATTRIBUTE_COLOR,
            VertexAttributeValues::Float32x4(self.colors),
        );
        if !self.lights.is_empty() {
            assert_eq!(
                self.lights.len(),
                self.vertices.len(),
                "only some vertices carry light"
            );
            let lights: Vec<[f32; 2]> = self
                .lights
                .into_iter()
                .enumerate()
                .map(|(i, l)| match self.boxes {
                    Some((start, flag)) if i >= start => [l, flag],
                    _ => [
                        l,
                        (if self.untextured { UNTEXTURED } else { TEXTURED }) + self.blends.get(i).copied().unwrap_or(0.0),
                    ],
                })
                .collect();
            mesh.insert_attribute(
                Mesh::ATTRIBUTE_UV_1,
                VertexAttributeValues::Float32x2(lights),
            );
        }
        mesh
    }
}

pub(super) struct FanQuad<'a> {
    pub(super) corner: Vec3,
    pub(super) ta: Vec3,
    pub(super) tb: Vec3,
    pub(super) size: (usize, usize),
    pub(super) normal: [f32; 3],
    // the colour at a position, given its ambient occlusion
    pub(super) color: &'a dyn Fn(f32, Vec3) -> [f32; 4],
    // ambient occlusion and sky light at the quad's corners, [along ta][along tb], blended across it
    pub(super) ao: [[f32; 2]; 2],
    pub(super) light: [[f32; 2]; 2],
    pub(super) uv_at: &'a dyn Fn(f32, f32) -> [f32; 2],
    pub(super) reversed: bool,
}

// `textured` is whether faces draw their own tile, not the one their block's colour is read from.
#[derive(Clone, Copy)]
pub(super) struct MeshStyle {
    pub(super) ambient_occlusion: bool,
    pub(super) textured: bool,
    // trees drawn as low-poly shapes, see `trees_mesh`
    pub(super) tree_shapes: bool,
    // how flora shrinks away, which a LOD node draws its tall plants by, see `BlockSource::plants`
    pub(super) far_flora: Option<FloraFade>,
}

pub struct ChunkMeshes {
    pub opaque: Mesh,
    /// Outer foliage separated before upload, while generation retains its original mesh order.
    pub cutout: Option<Mesh>,
    /// Full detail's thin stems, as drawn near the camera and from `crate::group::STEMS_NEAR` out.
    pub stems: Option<[Mesh; 2]>,
    pub water: Option<Mesh>,
    /// Fresh water's spray, see `SprayMaterial`.
    pub spray: Option<Mesh>,
    /// Sculpted ground's triangles in mesh units, for what stands on it, see `crate::floor`.
    pub floor: Vec<[Vec3; 3]>,
    /// In step with `floor`, the blocks its corners are drawn from, see `crate::floor::Drawn`.
    pub floor_drawn: Vec<crate::floor::Drawn>,
    /// What a full-detail chunk's grass carpet stands on, built into a mesh only near the camera, see `crate::carpet`.
    pub carpet: Option<std::sync::Arc<super::CarpetGround>>,
}

impl ChunkMeshes {
    /// Whether there's anything to draw: buried chunks mesh to nothing.
    pub fn has_geometry(&self) -> bool {
        self.opaque.count_vertices() > 0
            || self.cutout.is_some()
            || self.stems.is_some()
            || self.water.is_some()
            || self.spray.is_some()
    }
}

/// Past this many blocks from the camera leaf holes fill with the shade behind, dithered in over `INNER_LEAVES_BAND`.
pub(crate) const INNER_LEAVES_REACH: f32 = 64.0;

pub(crate) const INNER_LEAVES_BAND: f32 = 16.0;

// Temperatures between which long grasses go from oxblood to the grass's own colour: full below the first, none above.
const OXBLOOD_FULL_BELOW: f32 = 0.08;
const OXBLOOD_NONE_ABOVE: f32 = 0.17;
/// The cold's long grasses and heath tint toward a deep reddish brown, darker than tan grass so they read on russet.
pub(super) const OXBLOOD_TINT: Vec3 = Vec3::new(0.30, 0.11, 0.08);

// Rust-red grass patches in the cold, on a `RUSSET_PATCH`-block grid, from noise `RUSSET_FROM` to full at `RUSSET_TO`.
const RUSSET_PATCH: f32 = 40.0;
const RUSSET_SALT: u64 = 0x2E55_E7ED;
const RUSSET_FROM: f32 = 0.5;
const RUSSET_TO: f32 = 0.78;
const RUSSET_STRENGTH: f32 = 0.9;
const RUSSET_TINT: Vec3 = Vec3::new(0.58, 0.19, 0.12);
// Cold grass tints toward a dull khaki redder than olive: full below 0.12, gone by 0.19 so taiga warmth stays green.
const BROWN_FULL_BELOW: f32 = 0.12;
const BROWN_NONE_ABOVE: f32 = 0.19;
const BROWN_TINT: Vec3 = Vec3::new(0.46, 0.32, 0.17);
const BROWN_STRENGTH: f32 = 0.92;

// Cold ground's straw, lichen and peat patches over khaki, under russet: a `MOSAIC_LARGE` field mixed with a small one.
const MOSAIC_SMALL: f32 = 40.0;
const MOSAIC_LARGE: f32 = 150.0;
const MOSAIC_LARGE_SHARE: f32 = 0.55;

struct Patch {
    salt: u64,
    from: f32,
    to: f32,
    strength: f32,
    tint: Vec3,
}
const STRAW: Patch = Patch { salt: 0x57A4_0001, from: 0.56, to: 0.70, strength: 0.85, tint: Vec3::new(0.60, 0.52, 0.32) };
const LICHEN: Patch = Patch { salt: 0x11C4_E200, from: 0.58, to: 0.72, strength: 0.85, tint: Vec3::new(0.36, 0.42, 0.30) };
const PEAT: Patch = Patch { salt: 0x9EA7_0003, from: 0.60, to: 0.74, strength: 0.85, tint: Vec3::new(0.26, 0.20, 0.15) };

// The tundra's seed grass goes cream in wet patches `COTTON_PATCH` blocks across, which peat adds to.
const COTTON_PATCH: f32 = 18.0;
const COTTON_SALT: u64 = 0xC077_0A55;
const COTTON_FROM: f32 = 0.64;
const COTTON_TO: f32 = 0.80;
const COTTON_PEAT: f32 = 0.25;
const COTTON_STRENGTH: f32 = 0.9;
const COTTON_TINT: Vec3 = Vec3::new(1.0, 0.96, 0.82);

// What the cold's rock is dimmed to, by rock: the white marble most, the dark basalt least.
pub(super) fn rock_darkening(block: BlockType) -> Option<f32> {
    match block {
        BlockType::Marble => Some(0.62),
        BlockType::Limestone => Some(0.72),
        BlockType::Rock | BlockType::Granite | BlockType::Shale => Some(0.8),
        BlockType::Basalt => Some(0.9),
        _ => None,
    }
}

// Tints grass by climate, sampled on a coarse grid over the mesh and blended, as climate drifts over 1000s of blocks.
pub(super) struct GrassTint<'a> {
    // none for land with no store, which grows nothing of a game's
    regions: Option<&'a RegionStore>,
    // a square grid of samples over the mesh, row by row from (-x, -z), outer ones on its edges so meshes share tints
    pub(super) corners: Vec<Vec3>,
    // cold at the same samples, 0 to 1, over which the long grasses go oxblood as the heath does (`oxblood_at`)
    cold: Vec<f32>,
    // how brown the ground's grass goes at the same samples, 0 to 1, over a warmer ramp than `cold`, see `cold_at`
    brown: Vec<f32>,
    // what the hollows' macro occlusion leaves of the light at the same samples, 0..1, see `shade_at`
    shade: Vec<f32>,
    // the block the mesh's local origin is, so what grows where can follow the world and not repeat per mesh
    pub(super) origin: IVec3,
    // how many blocks one local unit is, to find where a local position is in the world
    pub(super) scale: f32,
    // where the local origin is in blocks, block centres on whole numbers, which `origin` rounds down
    local_origin: Vec3,
    seed: u32,
    // the carpet's country and the temperature at the same samples, for the meadow the ground carries past it
    countries: Vec<(Country, f32)>,
}

impl<'a> GrassTint<'a> {
    // `origin` is where the mesh's local origin is in the world, and `scale` how many blocks one local unit is.
    pub(super) fn new(regions: &'a RegionStore, origin: Vec3, scale: f32) -> Self {
        Self { regions: Some(regions), ..Self::over(regions.terrain(), origin, scale) }
    }

    // As `new`, for land with no store.
    pub(super) fn over(noise: &dyn TerrainSource, origin: Vec3, scale: f32) -> Self {
        let size = CHUNK_SIZE as f32;
        // a coarse node samples every `TINT_SPACING` blocks or so, so a valley or river shows; a chunk keeps four corners
        let side = ((size * scale / TINT_SPACING).round() as usize + 1).clamp(2, TINT_MAX_SIDE);
        let step = size / (side - 1) as f32;
        let world_at = |i: usize| {
            let (x, z) = ((i % side) as f32 * step, (i / side) as f32 * step);
            origin + Vec3::new(x - 0.5, 0.0, z - 0.5) * scale
        };
        let climates: Vec<_> = (0..side * side)
            .map(|i| {
                let world = world_at(i);
                noise.tint_climate(world.x as f64, world.z as f64)
            })
            .collect();
        Self {
            shade: (0..side * side)
                .map(|i| {
                    let world = world_at(i);
                    let hollow = 1.0 - smoothstep(HOLLOW_FROM, HOLLOW_TO, noise.exposure(world.x as f64, world.z as f64));
                    1.0 - MACRO_AO * hollow
                })
                .collect(),
            corners: climates.iter().map(|&c| grass_tint(c)).collect(),
            // the tundra reads 0.04 to 0.15 and a taiga 0.11 to 0.25, a forest 0.26 and up
            cold: climates.iter().map(|c| 1.0 - smoothstep(OXBLOOD_FULL_BELOW, OXBLOOD_NONE_ABOVE, c.temperature)).collect(),
            brown: climates.iter().map(|c| 1.0 - smoothstep(BROWN_FULL_BELOW, BROWN_NONE_ABOVE, c.temperature)).collect(),
            countries: (0..side * side)
                .map(|i| {
                    let world = world_at(i);
                    let (x, z) = (world.x as f64, world.z as f64);
                    let biome = noise.biomes().name(noise.biome(x, z));
                    let temperature = climates[i].temperature;
                    (Country::of(&Place { biome, shaded: false, temperature, exposure: 0.5, wet: 0.0 }), temperature)
                })
                .collect(),
            seed: noise.seed(),
            regions: None,
            origin: origin.floor().as_ivec3(),
            scale,
            local_origin: origin,
        }
    }

    // Where a point in blocks, block centres on whole numbers, is in the mesh's local units.
    pub(super) fn local_of(&self, world: Vec3) -> Vec3 {
        (world - self.local_origin) / self.scale
    }

    // Whether grass here is varied by `mosaic`, so its faces mustn't merge into quads that would smear the patches.
    pub(super) fn varied_at(&self, local: Vec3) -> bool {
        self.scale <= 1.0 && self.oxblood_at(local) > 0.01
    }

    // Smooth noise, 0 to 1, over the world in a grid of `size` blocks, the same wherever it's meshed.
    fn noise_at(&self, salt: u64, size: f32, local: Vec3) -> f32 {
        let world = (self.origin.as_vec3() + local * self.scale) / size;
        let (cell, at) = (world.floor(), world - world.floor());
        let corner = |dx: f32, dz: f32| {
            (hash(salt, (cell.x + dx) as i64, (cell.z + dz) as i64) >> 11) as f32 / (1u64 << 53) as f32
        };
        let (u, v) = (smoothstep(0.0, 1.0, at.x), smoothstep(0.0, 1.0, at.z));
        let top = corner(0.0, 0.0) + (corner(1.0, 0.0) - corner(0.0, 0.0)) * u;
        let bottom = corner(0.0, 1.0) + (corner(1.0, 1.0) - corner(0.0, 1.0)) * u;
        top + (bottom - top) * v
    }

    // Noise at two scales, `large_share` of it from the larger.
    fn mixed_noise_at(&self, salt: u64, (small, large): (f32, f32), large_share: f32, local: Vec3) -> f32 {
        large_share * self.noise_at(salt, large, local) + (1.0 - large_share) * self.noise_at(salt ^ 0xA5A5, small, local)
    }

    // How far grass at `local` has gone to `RUSSET_TINT`, 0 to 1: `RUSSET_PATCH`-block patches, in the cold only.
    pub(super) fn russet_at(&self, local: Vec3) -> f32 {
        let cold = self.oxblood_at(local);
        // far terrain keeps the plain tint, or a third of it going red reads as a flat brown band along the horizon
        if cold <= 0.01 || self.scale > 1.0 {
            return 0.0;
        }
        cold * RUSSET_STRENGTH * smoothstep(RUSSET_FROM, RUSSET_TO, self.noise_at(RUSSET_SALT, RUSSET_PATCH, local))
    }

    // How far the ground at `local` has gone to `patch`'s tint, 0 to 1, in the cold only and not on far terrain.
    fn patch_at(&self, patch: &Patch, local: Vec3) -> f32 {
        let cold = self.oxblood_at(local);
        if cold <= 0.01 || self.scale > 1.0 {
            return 0.0;
        }
        let field = self.mixed_noise_at(patch.salt, (MOSAIC_SMALL, MOSAIC_LARGE), MOSAIC_LARGE_SHARE, local);
        cold * patch.strength * smoothstep(patch.from, patch.to, field)
    }

    // `tint` of grass at `local` taken through the cold ground's patches of straw, lichen, peat and russet.
    pub(super) fn mosaic(&self, tint: Vec3, local: Vec3) -> Vec3 {
        [&STRAW, &LICHEN, &PEAT]
            .into_iter()
            .fold(tint, |tint, patch| tint.lerp(patch.tint, self.patch_at(patch, local)))
            .lerp(RUSSET_TINT, self.russet_at(local))
    }

    // `tint` of a seed grass at `local`, taken to cream in the tundra's wet patches.
    pub(super) fn cotton(&self, tint: Vec3, local: Vec3) -> Vec3 {
        let brown = self.brown_at(local);
        if brown <= 0.01 || self.scale > 1.0 {
            return tint;
        }
        let wet = self.noise_at(COTTON_SALT, COTTON_PATCH, local) + COTTON_PEAT * self.patch_at(&PEAT, local);
        tint.lerp(COTTON_TINT, brown * COTTON_STRENGTH * smoothstep(COTTON_FROM, COTTON_TO, wet))
    }

    // What a rock at `local` is multiplied by to weather it in the cold: a plain dimming; `Vec3::ONE` for anything else.
    pub(super) fn weathered_at(&self, block: BlockType, local: Vec3) -> Vec3 {
        match rock_darkening(block) {
            Some(dark) => Vec3::ONE.lerp(Vec3::splat(dark), self.oxblood_at(local)),
            None => Vec3::ONE,
        }
    }

    // The climate's grass tint at `local`, pulled to `BROWN_TINT` by the cold so tundra grass is never olive.
    pub(super) fn cold_at(&self, local: Vec3) -> Vec3 {
        self.at(local).lerp(BROWN_TINT, self.brown_at(local) * BROWN_STRENGTH)
    }

    // The tint of the grass on the ground at `local`: khaki in the cold, with its patches.
    pub(super) fn ground_at(&self, local: Vec3) -> Vec3 {
        self.mosaic(self.cold_at(local), local)
    }

    // How far the long grasses at `local` have gone from the grass's tint to `OXBLOOD_TINT`, 0 to 1.
    pub(super) fn oxblood_at(&self, local: Vec3) -> f32 {
        self.across(&self.cold, local)
    }

    // How far the grass at `local` goes to `BROWN_TINT`, 0 to 1.
    pub(super) fn brown_at(&self, local: Vec3) -> f32 {
        self.across(&self.brown, local)
    }

    // `values` over the mesh's grid, blended to `local`.
    fn across(&self, values: &[f32], local: Vec3) -> f32 {
        grid_blend(values, |a, b, t| a + (b - a) * t, local)
    }

    pub(super) fn at(&self, local: Vec3) -> Vec3 {
        grid_blend(&self.corners, |a, b, t| a.lerp(b, t), local)
    }

    // Grass ground's `tint` at `local` as it carries the carpet: darker and richer in long grass, flecked in flower drifts.
    pub(super) fn meadow(&self, tint: Vec3, local: Vec3) -> Vec3 {
        let keep = 1.0 - smoothstep(MEADOW_CELL.0, MEADOW_CELL.1, self.scale);
        if keep <= 0.0 {
            return tint;
        }
        let world = local * self.scale + self.local_origin;
        let side = self.countries.len().isqrt();
        let nearest = |t: f32| ((t + 0.5) / CHUNK_SIZE as f32 * (side - 1) as f32).round().clamp(0.0, (side - 1) as f32) as usize;
        let (country, temperature) = self.countries[nearest(local.z) * side + nearest(local.x)];
        let grass = grass_in(self.seed, world.x as f64, world.z as f64, country, temperature, 0.5, 0.0);
        let tint = tint * Vec3::ONE.lerp(LONG_GROUND, smoothstep(LONG_WASH.0, LONG_WASH.1, grass.height) * keep);
        let block = world.round().as_ivec3();
        // block by block between what has fallen there
        let wash = self.regions.and_then(|r| {
            let wash = r.growth().wash(r.terrain(), world.x as f64, world.z as f64, country)?;
            r.sampler().holds_plants(world.x.floor() as i64, world.z.floor() as i64).then_some(wash)
        });
        let tint = match wash {
            Some(wash) => tint.lerp(wash.from.lerp(wash.to, hash01(block, FLECK_SALT + 1)), wash.share * keep),
            None => tint,
        };
        match drift_flower(self.seed, block.x as i64, block.z as i64, country) {
            Some((flower, thick)) => tint.lerp(flower_colour(flower), FLECK * thick * keep * hash01(block, FLECK_SALT)),
            None => tint,
        }
    }

    // What light is multiplied by at `local` for the lie of the land: hollows and valley floors are darker.
    // How deep in a hollow `local` lies, 0 on open ground to 1 in the deepest, see `shade_at`.
    pub(super) fn hollow_at(&self, local: Vec3) -> f32 {
        (1.0 - self.shade_at(local)) / MACRO_AO
    }

    pub(super) fn shade_at(&self, local: Vec3) -> f32 {
        self.across(&self.shade, local)
    }
}

// Long grass's ground is multiplied by `LONG_GROUND` over these heights, and cells this wide and wider carry no meadow.
const LONG_WASH: (f32, f32) = (0.5, 1.0);
const LONG_GROUND: Vec3 = Vec3::new(0.86, 0.93, 0.8);
const MEADOW_CELL: (f32, f32) = (4.0, 16.0);
// needs feel check: how far a flower drift's ground goes to its flower's colour at the most, block by block
const FLECK: f32 = 0.25;
const FLECK_SALT: u32 = 0xF1EC_0001;

fn flower_colour(flower: BlockType) -> Vec3 {
    match flower {
        BlockType::Poppy => Vec3::new(0.72, 0.13, 0.11),
        BlockType::Dandelion => Vec3::new(0.95, 0.78, 0.18),
        _ => Vec3::new(0.73, 0.63, 0.76),
    }
}

// Exposures (`TerrainSource::exposure`) that read as the deepest hollow and level ground, and the hollow's light loss.
const HOLLOW_FROM: f32 = 0.15;
const HOLLOW_TO: f32 = 0.55;
const MACRO_AO: f32 = 0.3;

// Blocks between samples across a coarse node, at most a chunk's width so it samples where chunk neighbours do.
const TINT_SPACING: f32 = 16.0;
const TINT_MAX_SIDE: usize = 17;

// `values`, a square grid over a mesh, bilinear at `local`: past the grid's edge the outer cell continues.
fn grid_blend<T: Copy>(values: &[T], mix: impl Fn(T, T, f32) -> T, local: Vec3) -> T {
    let side = values.len().isqrt();
    let size = CHUNK_SIZE as f32;
    let cell = |t: f32| {
        let at = t * (side - 1) as f32;
        let i = (at.floor().max(0.0) as usize).min(side - 2);
        (i, at - i as f32)
    };
    let ((i, u), (j, v)) = (cell((local.x + 0.5) / size), cell((local.z + 0.5) / size));
    let row = |j: usize| mix(values[j * side + i], values[j * side + i + 1], u);
    mix(row(j), row(j + 1), v)
}

// Cells wider than this draw their block's mean colour, not a tiled texture: a tile is under a pixel there.
pub(super) const TEXTURE_MAX_CELL_SIZE: i64 = 4;

// Tree boxes keep leaf-texture holes up to cells this wide; wider ones are too thick to see through.
pub(super) const BOX_TEXTURE_MAX_CELL: i64 = 8;

// A quad's `uvs` scaled to count blocks across it, so a texture isn't stretched over a whole box.
pub(super) fn tiled_uvs(
    positions: &[[f32; 3]; 4],
    uvs: &[[f32; 2]; 4],
    cell: f32,
) -> [[f32; 2]; 4] {
    let length = |axis: usize| {
        let other = |j: usize, k: usize| {
            uvs[j][1 - axis] == uvs[k][1 - axis] && uvs[j][axis] != uvs[k][axis]
        };
        let (j, k) = (0..4)
            .flat_map(|j| (0..4).map(move |k| (j, k)))
            .find(|&(j, k)| other(j, k))
            .unwrap_or((0, 0));
        (Vec3::from(positions[j]) - Vec3::from(positions[k])).length() * cell
    };
    let blocks = [length(0), length(1)];
    std::array::from_fn(|j| [uvs[j][0] * blocks[0], uvs[j][1] * blocks[1]])
}

#[derive(Default, Copy, Clone)]
pub(super) struct Vertex {
    pub(super) position: [f32; 3],
    pub(super) normal: [f32; 3],
    pub(super) uv: [f32; 2],
}

const fn v(position: [f32; 3], normal: [f32; 3], uv: [f32; 2]) -> Vertex {
    Vertex {
        position,
        normal,
        uv,
    }
}

// A unit cube's faces, in `FACE_NORMAL_OFFSET` order; side faces put v = 0 at their top, as atlas tiles do.
pub(super) const CUBE: [[Vertex; 4]; 6] = [
    // front
    [
        v([-0.5, 0.5, -0.5], [0.0, 0.0, 1.0], [0.0, 0.0]),
        v([-0.5, -0.5, -0.5], [0.0, 0.0, 1.0], [0.0, 1.0]),
        v([0.5, 0.5, -0.5], [0.0, 0.0, 1.0], [1.0, 0.0]),
        v([0.5, -0.5, -0.5], [0.0, 0.0, 1.0], [1.0, 1.0]),
    ],
    // right
    [
        v([0.5, 0.5, -0.5], [1.0, 0.0, 0.0], [0.0, 0.0]),
        v([0.5, -0.5, -0.5], [1.0, 0.0, 0.0], [0.0, 1.0]),
        v([0.5, 0.5, 0.5], [1.0, 0.0, 0.0], [1.0, 0.0]),
        v([0.5, -0.5, 0.5], [1.0, 0.0, 0.0], [1.0, 1.0]),
    ],
    // left
    [
        v([-0.5, 0.5, 0.5], [-1.0, 0.0, 0.0], [1.0, 0.0]),
        v([-0.5, -0.5, 0.5], [-1.0, 0.0, 0.0], [1.0, 1.0]),
        v([-0.5, 0.5, -0.5], [-1.0, 0.0, 0.0], [0.0, 0.0]),
        v([-0.5, -0.5, -0.5], [-1.0, 0.0, 0.0], [0.0, 1.0]),
    ],
    // back
    [
        v([0.5, 0.5, 0.5], [0.0, 0.0, -1.0], [1.0, 0.0]),
        v([0.5, -0.5, 0.5], [0.0, 0.0, -1.0], [1.0, 1.0]),
        v([-0.5, 0.5, 0.5], [0.0, 0.0, -1.0], [0.0, 0.0]),
        v([-0.5, -0.5, 0.5], [0.0, 0.0, -1.0], [0.0, 1.0]),
    ],
    // top
    [
        v([-0.5, 0.5, 0.5], [0.0, 1.0, 0.0], [0.0, 1.0]),
        v([-0.5, 0.5, -0.5], [0.0, 1.0, 0.0], [1.0, 1.0]),
        v([0.5, 0.5, 0.5], [0.0, 1.0, 0.0], [0.0, 0.0]),
        v([0.5, 0.5, -0.5], [0.0, 1.0, 0.0], [1.0, 0.0]),
    ],
    // bottom
    [
        v([-0.5, -0.5, -0.5], [0.0, -1.0, 0.0], [0.0, 1.0]),
        v([-0.5, -0.5, 0.5], [0.0, -1.0, 0.0], [1.0, 1.0]),
        v([0.5, -0.5, -0.5], [0.0, -1.0, 0.0], [0.0, 0.0]),
        v([0.5, -0.5, 0.5], [0.0, -1.0, 0.0], [1.0, 0.0]),
    ],
];

#[cfg(test)]
mod russet_tests {
    use super::*;

    // The least red over green the khaki holds, in the tundra's cold half and warmest quarter, where plain tint mixes in.
    const OVER_COLD: f32 = 1.3;
    const OVER_WARMEST: f32 = 1.2;

    fn tint(cold: f32) -> GrassTint<'static> {
        GrassTint {
            regions: None,
            corners: vec![Vec3::ONE; 4],
            cold: vec![cold; 4],
            brown: vec![cold; 4],
            shade: vec![1.0; 4],
            origin: IVec3::new(1000, 0, -2000),
            scale: 1.0,
            local_origin: Vec3::new(1000.0, 0.0, -2000.0),
            seed: 1,
            countries: vec![(Country::Meadow, 0.6); 4],
        }
    }

    // The tundra reads 0.03-0.15 temperature, up to ~0.13 humidity on one seed; this runs past both: khaki, never green.
    #[test]
    fn test_cold_grass_is_khaki_and_never_green_where_warm_grass_stays_green() {
        use ochre_base::biome::{grass_tint, Climate};
        let at = |temperature: f32, humidity: f32| GrassTint {
            regions: None,
            corners: vec![grass_tint(Climate { temperature, humidity }); 4],
            cold: vec![1.0 - smoothstep(OXBLOOD_FULL_BELOW, OXBLOOD_NONE_ABOVE, temperature); 4],
            brown: vec![1.0 - smoothstep(BROWN_FULL_BELOW, BROWN_NONE_ABOVE, temperature); 4],
            shade: vec![1.0; 4],
            origin: IVec3::new(1000, 0, -2000),
            scale: 1.0,
            local_origin: Vec3::new(1000.0, 0.0, -2000.0),
            seed: 1,
            countries: vec![(Country::Meadow, temperature); 4],
        };
        for (temperatures, humidities, over) in [
            (&[0.03, 0.06, 0.08, 0.10, 0.12][..], &[0.0, 0.1, 0.2, 0.4, 0.6][..], OVER_COLD),
            (&[0.14, 0.15][..], &[0.0, 0.07, 0.13][..], OVER_WARMEST),
        ] {
            for &temperature in temperatures {
                for &humidity in humidities {
                    let khaki = at(temperature, humidity).cold_at(Vec3::ZERO);
                    assert!(khaki.x > khaki.y * over, "not khaki at temperature {temperature}, humidity {humidity}: {khaki}");
                    assert!(khaki.x > khaki.z, "{khaki}");
                }
            }
        }
        // the plain tint does go green in the same cold wet corner, which is what this replaces, and warm grass keeps its own
        let wet = grass_tint(Climate { temperature: 0.10, humidity: 0.6 });
        assert!(wet.y > wet.x, "{wet}");
        let warm = at(0.5, 0.7);
        let grassland = warm.ground_at(Vec3::ZERO);
        assert!(grassland.y > grassland.x, "{grassland}");
        assert_eq!(grassland, warm.at(Vec3::ZERO));
    }

    #[test]
    fn test_khaki_is_duller_than_the_orange_it_replaces() {
        let saturation = |c: Vec3| (c.max_element() - c.min_element()) / c.max_element();
        assert!(saturation(BROWN_TINT) < saturation(Vec3::new(0.49, 0.28, 0.11)) - 0.1, "{}", saturation(BROWN_TINT));
    }

    #[test]
    fn test_mosaic_patches_are_in_the_cold_only_each_cover_a_part_and_vary_smoothly() {
        let (cold, warm) = (tint(1.0), tint(0.0));
        let at = |x: i32, z: i32| Vec3::new(x as f32, 0.0, z as f32);
        for patch in [&STRAW, &LICHEN, &PEAT] {
            let mut weights = Vec::new();
            for x in (0..2400).step_by(8) {
                for z in (0..2400).step_by(8) {
                    assert_eq!(0.0, warm.patch_at(patch, at(x, z)));
                    let weight = cold.patch_at(patch, at(x, z));
                    assert!((0.0..=patch.strength).contains(&weight), "{weight}");
                    weights.push(weight);
                }
            }
            let share = |f: &dyn Fn(f32) -> bool| weights.iter().filter(|&&w| f(w)).count() as f32 / weights.len() as f32;
            assert!((0.08..0.35).contains(&share(&|w| w > 0.4)), "{:#x}: {}", patch.salt, share(&|w| w > 0.4));
            assert!(share(&|w| w == 0.0) > 0.4, "{:#x}: {}", patch.salt, share(&|w| w == 0.0));
            for x in 0..300 {
                let step = (cold.patch_at(patch, at(x + 1, 0)) - cold.patch_at(patch, at(x, 0))).abs();
                assert!(step < 0.3, "{step} between neighbours at {x}");
            }
        }
        // a warm country's ground is its plain tint, and far terrain keeps it in the cold
        let coarse = GrassTint { scale: 4.0, ..tint(1.0) };
        for x in 0..100 {
            assert_eq!(Vec3::ONE, warm.mosaic(Vec3::ONE, at(x * 7, x * 3)));
            assert_eq!(Vec3::ONE, coarse.mosaic(Vec3::ONE, at(x * 7, x * 3)));
        }
        // each kind reads: straw paler, peat darker, lichen greener than the khaki, and none darker than the oxblood grasses
        let luma = |c: Vec3| c.dot(Vec3::new(0.2126, 0.7152, 0.0722));
        assert!(luma(STRAW.tint) > luma(BROWN_TINT) && luma(PEAT.tint) < luma(BROWN_TINT));
        let greenness = |c: Vec3| c.y / c.x;
        assert!(greenness(LICHEN.tint) > 1.0 && greenness(LICHEN.tint) > greenness(BROWN_TINT));
        assert!(luma(PEAT.tint) > luma(OXBLOOD_TINT));
    }

    #[test]
    fn test_cotton_grass_is_in_the_cold_only_in_wet_patches_and_cream() {
        let (cold, warm) = (tint(1.0), tint(0.0));
        let at = |x: i32, z: i32| Vec3::new(x as f32, 0.0, z as f32);
        let grass = Vec3::new(0.4, 0.3, 0.2);
        let mut cream = 0;
        let mut total = 0;
        for x in (0..1200).step_by(5) {
            for z in (0..1200).step_by(5) {
                assert_eq!(grass, warm.cotton(grass, at(x, z)));
                let tinted = cold.cotton(grass, at(x, z));
                let (low, high) = (grass.min(COTTON_TINT), grass.max(COTTON_TINT));
                assert!(tinted.cmpge(low - 1e-5).all() && tinted.cmple(high + 1e-5).all(), "{tinted}");
                cream += (tinted.x > 0.8) as u32;
                total += 1;
            }
        }
        let share = cream as f32 / total as f32;
        assert!((0.03..0.25).contains(&share), "{share}");
        // the tundra's edge, where it's not cold enough to be brown, and far terrain, have none
        let edge = GrassTint { brown: vec![0.0; 4], ..tint(1.0) };
        let coarse = GrassTint { scale: 4.0, ..tint(1.0) };
        for x in 0..200 {
            assert_eq!(grass, edge.cotton(grass, at(x, x)));
            assert_eq!(grass, coarse.cotton(grass, at(x, x)));
        }
    }

    #[test]
    fn test_rock_is_dimmed_in_the_cold_only_by_a_plain_tint() {
        let (cold, warm) = (tint(1.0), tint(0.0));
        let at = |x: i32, z: i32| Vec3::new(x as f32, 3.0, z as f32);
        for x in (0..400).step_by(7) {
            for z in (0..400).step_by(7) {
                assert_eq!(Vec3::ONE, warm.weathered_at(BlockType::Marble, at(x, z)));
                for block in [BlockType::Grass, BlockType::Dirt, BlockType::CompactedMarble, BlockType::Sandstone] {
                    assert_eq!(Vec3::ONE, cold.weathered_at(block, at(x, z)));
                }
                // one colour wherever it is: no stains
                assert_eq!(Vec3::splat(0.62), cold.weathered_at(BlockType::Marble, at(x, z)));
            }
        }
        // marble dims most, far terrain is dimmed the same, and half way into the cold is half way dimmed
        assert!(rock_darkening(BlockType::Marble) < rock_darkening(BlockType::Rock));
        let coarse = GrassTint { scale: 4.0, ..tint(1.0) };
        assert_eq!(Vec3::splat(0.62), coarse.weathered_at(BlockType::Marble, at(10, 10)));
        assert!((tint(0.5).weathered_at(BlockType::Marble, at(10, 10)).max_element() - 0.81).abs() < 1e-6);
    }

    #[test]
    fn test_russet_patches_are_in_the_cold_only_cover_a_part_of_it_and_vary_smoothly() {
        let (cold, warm) = (tint(1.0), tint(0.0));
        let at = |x: i32, z: i32| Vec3::new(x as f32, 0.0, z as f32);
        let mut russet = Vec::new();
        for x in 0..200 {
            for z in 0..200 {
                assert_eq!(0.0, warm.russet_at(at(x, z)), "russet in a warm climate");
                assert!(!warm.varied_at(at(x, z)));
                russet.push(cold.russet_at(at(x, z)));
            }
        }
        let share = |f: &dyn Fn(f32) -> bool| russet.iter().filter(|&&r| f(r)) .count() as f32 / russet.len() as f32;
        // about a third of the ground is mostly red, a third not at all
        assert!((0.15..0.5).contains(&share(&|r| r > 0.45)), "{}", share(&|r| r > 0.45));
        assert!((0.2..0.6).contains(&share(&|r| r == 0.0)), "{}", share(&|r| r == 0.0));
        // and a block along it changes little, so the patches are soft
        for x in 0..199 {
            for z in 0..199 {
                let step = (cold.russet_at(at(x + 1, z)) - cold.russet_at(at(x, z))).abs();
                assert!(step < 0.3, "{step} between neighbours at {x}, {z}");
            }
        }
        // far terrain, in cells wider than a block, keeps the plain tint, or the far land reads as a brown band
        let coarse = GrassTint { scale: 4.0, ..tint(1.0) };
        assert!((0..200).all(|x| coarse.russet_at(at(x, x)) == 0.0));
        assert!(cold.varied_at(at(0, 0)));
    }
}
