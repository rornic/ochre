//! The grass carpet drawn round the camera: each meshed chunk's `CarpetGround` built into a mesh once it's near.

use std::sync::Arc;

use bevy::{
    asset::{Assets, Handle},
    camera::Camera3d,
    ecs::{
        entity::Entity,
        query::With,
        resource::Resource,
        system::{Commands, Local, Query, Res, ResMut},
    },
    time::Time,
    math::{Vec2, Vec3},
    mesh::{Mesh, Mesh3d},
    light::NotShadowCaster,
    pbr::MeshMaterial3d,
    platform::collections::HashMap,
    tasks::{futures, AsyncComputeTaskPool, Task},
    transform::components::{GlobalTransform, Transform},
};

use crate::chunk::{ChunkCoordinate, CHUNK_SIZE};
use crate::curvature::{Curvature, PARTINGS};
use crate::generate::generator::{carpet_mesh, scrub_cards_mesh, CarpetGround, CARPET_REACH, SCRUB_CARD_REACH};
use crate::material::ChunkMaterial;
use crate::trodden::{StampMode, TroddenField};
use crate::world::World;

// A chunk's carpet is built once any of it could be within its layer's reach of the camera, and dropped a margin past that.
const BUILD_MARGIN: f32 = CHUNK_SIZE as f32;
const DROP_MARGIN: f32 = 2.0 * CHUNK_SIZE as f32;
// Most carpets building at once in each layer, so a teleport doesn't hold up the chunks' own meshing.
const MOST_TASKS: usize = 8;
// How long a pressed patch takes to spring back once nothing presses it, in seconds.
const SPRING: f32 = 2.4;
// How far a body moves, as a share of its radius, before it presses a fresh patch and leaves the last to spring back.
const PRESS_STEP: f32 = 0.8;
// How far a body moves between frames to press the field along its way, and the most before it counts as a jump.
const MIN_STEP: f32 = 0.005;
const MOST_STEP: f32 = 2.0;
// How far the grass leans from a body, as a multiple of the body's radius, so it parts well clear of the feet.
const PART_REACH: f32 = 2.2;

/// Bodies the carpet bends away from, set by the game each frame: where each stands and its radius in blocks.
/// The carpet springs back over a couple of seconds once they've passed, leaving a trail; only the nearest few dozen are kept.
#[derive(Resource, Default)]
pub struct CarpetBodies(pub Vec<(Vec3, f32)>);

/// Places the carpet is cut short, set by the game: a centre and a radius in blocks. Carpets they touch are rebuilt when they change.
#[derive(Resource, Default, PartialEq)]
pub struct CarpetClearings(pub Vec<(Vec3, f32)>);

// The patches bodies have pressed: where, how wide, and when last pressed.
#[derive(Resource, Default)]
pub(crate) struct Presses(Vec<(Vec2, f32, f32)>);

// One mesh a chunk built from its carpet's ground: the carpet itself near the camera, or scrub's middle cards further out.
#[derive(Default)]
struct Layer {
    drawn: HashMap<ChunkCoordinate, Entity>,
    building: HashMap<ChunkCoordinate, Task<Option<Mesh>>>,
    // drawn meshes a clearing has changed over since they were built
    stale: Vec<ChunkCoordinate>,
}

type Build = fn(&CarpetGround, &dyn ochre_base::terrain_source::TerrainSource, &[(Vec3, f32)]) -> Option<Mesh>;

// Each layer's reach, how it's built and whether it casts a shadow.
const LAYERS: [(f32, Build, bool); 2] = [(CARPET_REACH, carpet_mesh, true), (SCRUB_CARD_REACH, scrub_cards_mesh, false)];

#[derive(Resource)]
pub struct CarpetLoader {
    material: Handle<ChunkMaterial>,
    ground: HashMap<ChunkCoordinate, Arc<CarpetGround>>,
    layers: [Layer; 2],
    // the clearings the drawn carpets were built with
    cleared: Vec<(Vec3, f32)>,
}

impl CarpetLoader {
    pub(crate) fn new(material: Handle<ChunkMaterial>) -> Self {
        Self { material, ground: HashMap::new(), layers: Default::default(), cleared: Vec::new() }
    }

    /// The chunk at `coord` was meshed again: its carpet is built anew from `ground`, or goes if it has none.
    pub(crate) fn replace(&mut self, commands: &mut Commands, coord: ChunkCoordinate, ground: Option<Arc<CarpetGround>>) {
        self.remove(commands, coord);
        if let Some(ground) = ground {
            self.ground.insert(coord, ground);
        }
    }

    pub(crate) fn remove(&mut self, commands: &mut Commands, coord: ChunkCoordinate) {
        self.ground.remove(&coord);
        for layer in &mut self.layers {
            layer.building.remove(&coord);
            if let Some(entity) = layer.drawn.remove(&coord) {
                commands.entity(entity).despawn();
            }
        }
    }

    /// How many chunks' carpets are drawn.
    pub fn drawn(&self) -> usize {
        self.layers[0].drawn.len()
    }
}

// Whether `clearing` reaches any of the chunk's columns.
fn touches(coord: ChunkCoordinate, (centre, radius): (Vec3, f32)) -> bool {
    distance(coord, centre) <= radius
}

/// Presses the carpet aside round each of `CarpetBodies` and hands the shader the patches still springing back.
pub(crate) fn part_carpet(
    bodies: Option<Res<CarpetBodies>>,
    mut presses: ResMut<Presses>,
    curvature: Option<ResMut<Curvature>>,
    mut field: ResMut<TroddenField>,
    mut last: Local<Vec<Vec3>>,
    time: Res<Time>,
) {
    let now = time.elapsed_secs();
    let bodies = bodies.as_deref().map_or(&[][..], |b| &b.0);
    let live = &bodies[..bodies.len().min(PARTINGS / 2)];
    press(&mut presses.0, live, now);
    let press_strength = field.body_press;
    if press_strength > 0.0 {
        for &(at, radius) in live {
            // a body is the nearest place one last frame, if it was within a step of there
            let before = last.iter().filter(|b| b.distance(at) < MOST_STEP).min_by(|a, b| a.distance(at).total_cmp(&b.distance(at)));
            if let Some(&before) = before {
                let step = Vec2::new(at.x - before.x, at.z - before.z);
                if step.length() > MIN_STEP {
                    field.stamp(Vec2::new(at.x, at.z), radius, press_strength, step, StampMode::Max);
                }
            }
        }
    }
    last.clear();
    last.extend(live.iter().map(|b| b.0));
    let Some(mut curvature) = curvature else { return };
    // each body presses at exactly where it is drawn, so the lean follows it between the trail's patches
    let held = live.iter().map(|&(at, radius)| (Vec2::new(at.x, at.z), radius, 1.0));
    let trail = presses.0.iter().map(|&(at, radius, when)| {
        let strength = 1.0 - ((now - when) / SPRING).clamp(0.0, 1.0);
        (at, radius, strength * strength * (3.0 - 2.0 * strength))
    });
    let mut used = 0;
    for (i, (at, radius, strength)) in held.chain(trail).take(PARTINGS).enumerate() {
        curvature.parting[i * 4..i * 4 + 4].copy_from_slice(&[at.x, at.y, radius * PART_REACH, strength]);
        used = i + 1;
    }
    curvature.sway[1] = used as f32;
}

// Each body presses where it stands, refreshing a patch it hasn't left; patches sprung back go, the oldest first when full.
fn press(presses: &mut Vec<(Vec2, f32, f32)>, bodies: &[(Vec3, f32)], now: f32) {
    presses.retain(|p| now - p.2 < SPRING);
    for &(at, radius) in bodies {
        let at = Vec2::new(at.x, at.z);
        match presses.iter_mut().find(|p| p.0.distance(at) < radius * PRESS_STEP && p.1 == radius) {
            Some(p) => p.2 = now,
            None => presses.push((at, radius, now)),
        }
    }
    // the other half of the slots is for the bodies themselves
    if presses.len() > PARTINGS / 2 {
        presses.sort_by(|a, b| b.2.total_cmp(&a.2));
        presses.truncate(PARTINGS / 2);
    }
}

// How far the camera is across the ground from the nearest of the chunk's columns, in blocks.
fn distance(coord: ChunkCoordinate, eye: Vec3) -> f32 {
    let size = CHUNK_SIZE as f32;
    let min = Vec2::new(coord.0.x as f32, coord.0.z as f32) * size;
    let eye = Vec2::new(eye.x, eye.z);
    (eye - eye.clamp(min, min + size)).length()
}

/// Builds the carpets of chunks coming near the camera, draws those built, and drops those it has left behind.
pub(crate) fn load_carpets(
    mut commands: Commands,
    loader: Option<ResMut<CarpetLoader>>,
    clearings: Option<Res<CarpetClearings>>,
    world: Res<World>,
    camera: Query<&GlobalTransform, With<Camera3d>>,
    mut meshes: ResMut<Assets<Mesh>>,
) {
    let (Some(mut loader), Ok(camera)) = (loader, camera.single()) else { return };
    let loader = &mut *loader;
    let eye = camera.translation();
    let clearings = clearings.as_deref().map_or(&[][..], |c| &c.0);
    let changed: Vec<(Vec3, f32)> = if clearings != loader.cleared.as_slice() {
        clearings
            .iter()
            .filter(|c| !loader.cleared.contains(c))
            .chain(loader.cleared.iter().filter(|c| !clearings.contains(c)))
            .copied()
            .collect()
    } else {
        Vec::new()
    };
    loader.cleared = clearings.to_vec();
    let pool = AsyncComputeTaskPool::get();
    for (layer, &(reach, build, shadow)) in loader.layers.iter_mut().zip(&LAYERS) {
        let stale: Vec<ChunkCoordinate> = layer
            .drawn
            .keys()
            .chain(layer.building.keys())
            .copied()
            .filter(|&coord| changed.iter().any(|&c| touches(coord, c)))
            .collect();
        for coord in stale {
            // one building with the old clearings starts again, one drawn stays until its rebuild is ready
            if layer.building.remove(&coord).is_none() {
                layer.stale.push(coord);
            }
        }
        let far: Vec<ChunkCoordinate> = layer
            .drawn
            .keys()
            .chain(layer.building.keys())
            .copied()
            .filter(|&coord| distance(coord, eye) > reach + DROP_MARGIN)
            .collect();
        for coord in far {
            layer.building.remove(&coord);
            if let Some(entity) = layer.drawn.remove(&coord) {
                commands.entity(entity).despawn();
            }
        }
        let mut wanted: Vec<(f32, ChunkCoordinate)> = loader
            .ground
            .keys()
            .filter(|coord| (!layer.drawn.contains_key(*coord) || layer.stale.contains(coord)) && !layer.building.contains_key(*coord))
            .map(|&coord| (distance(coord, eye), coord))
            .filter(|&(d, _)| d <= reach + BUILD_MARGIN)
            .collect();
        layer.stale.retain(|coord| layer.drawn.contains_key(coord) && loader.ground.contains_key(coord));
        wanted.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (_, coord) in wanted.into_iter().take(MOST_TASKS.saturating_sub(layer.building.len())) {
            let (ground, regions) = (loader.ground[&coord].clone(), world.region_store.clone());
            let cleared: Vec<(Vec3, f32)> = loader.cleared.iter().copied().filter(|&c| touches(coord, c)).collect();
            layer.stale.retain(|&c| c != coord);
            layer.building.insert(coord, pool.spawn(async move { build(&ground, regions.terrain(), &cleared) }));
        }
        let ready: Vec<(ChunkCoordinate, Option<Mesh>)> = layer
            .building
            .iter_mut()
            .filter_map(|(&coord, task)| futures::check_ready(task).map(|mesh| (coord, mesh)))
            .collect();
        for (coord, mesh) in ready {
            layer.building.remove(&coord);
            if let Some(old) = layer.drawn.remove(&coord) {
                commands.entity(old).despawn();
            }
            let Some(mesh) = mesh else { continue };
            let mut entity = commands.spawn((
                Mesh3d(meshes.add(mesh)),
                MeshMaterial3d(loader.material.clone()),
                Transform::from_translation(coord.0.as_vec3() * CHUNK_SIZE as f32),
            ));
            if !shadow {
                entity.insert(NotShadowCaster);
            }
            layer.drawn.insert(coord, entity.id());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::math::I64Vec3;

    #[test]
    fn a_chunks_distance_is_to_its_nearest_column_and_ignores_height() {
        let chunk = ChunkCoordinate(I64Vec3::new(1, 5, 0));
        assert_eq!(0.0, distance(chunk, Vec3::new(20.0, -300.0, 4.0)));
        assert_eq!(4.0, distance(chunk, Vec3::new(12.0, 0.0, 8.0)));
        assert_eq!(5.0, distance(chunk, Vec3::new(35.0, 0.0, 20.0)));
    }

    #[test]
    fn a_body_presses_where_it_stands_and_leaves_patches_behind_to_spring_back() {
        let mut presses = Vec::new();
        press(&mut presses, &[(Vec3::ZERO, 1.0)], 0.0);
        press(&mut presses, &[(Vec3::new(0.2, 0.0, 0.0), 1.0)], 0.5);
        assert_eq!(1, presses.len(), "standing still refreshes its patch");
        assert_eq!(0.5, presses[0].2);
        press(&mut presses, &[(Vec3::new(3.0, 0.0, 0.0), 1.0)], 1.0);
        assert_eq!(2, presses.len(), "walking on leaves the last patch behind");
        press(&mut presses, &[], 1.1 + SPRING);
        assert!(presses.is_empty(), "both have sprung back");
        let crowd: Vec<(Vec3, f32)> = (0..PARTINGS + 10).map(|i| (Vec3::new(i as f32 * 5.0, 0.0, 0.0), 1.0)).collect();
        press(&mut presses, &crowd, 2.0);
        assert_eq!(PARTINGS / 2, presses.len());
    }
}
