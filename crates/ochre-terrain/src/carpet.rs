//! The grass carpet drawn round the camera: each meshed chunk's `CarpetGround` built into a mesh once it's near.

use std::sync::Arc;

use bevy::{
    asset::{Assets, Handle},
    camera::Camera3d,
    ecs::{
        entity::Entity,
        query::With,
        resource::Resource,
        system::{Commands, Query, Res, ResMut},
    },
    math::{Vec2, Vec3},
    mesh::{Mesh, Mesh3d},
    pbr::MeshMaterial3d,
    platform::collections::HashMap,
    tasks::{futures, AsyncComputeTaskPool, Task},
    transform::components::{GlobalTransform, Transform},
};

use crate::chunk::{ChunkCoordinate, CHUNK_SIZE};
use crate::generate::generator::{carpet_mesh, CarpetGround, CARPET_REACH};
use crate::material::ChunkMaterial;
use crate::world::World;

// A chunk's carpet is built once any of it could be within `CARPET_REACH` of the camera, and dropped a margin past that.
const BUILD_MARGIN: f32 = CHUNK_SIZE as f32;
const DROP_MARGIN: f32 = 2.0 * CHUNK_SIZE as f32;
// Most carpets building at once, so a teleport doesn't hold up the chunks' own meshing.
const MOST_TASKS: usize = 8;

#[derive(Resource)]
pub struct CarpetLoader {
    material: Handle<ChunkMaterial>,
    ground: HashMap<ChunkCoordinate, Arc<CarpetGround>>,
    drawn: HashMap<ChunkCoordinate, Entity>,
    building: HashMap<ChunkCoordinate, Task<Option<Mesh>>>,
}

impl CarpetLoader {
    pub(crate) fn new(material: Handle<ChunkMaterial>) -> Self {
        Self { material, ground: HashMap::new(), drawn: HashMap::new(), building: HashMap::new() }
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
        self.building.remove(&coord);
        if let Some(entity) = self.drawn.remove(&coord) {
            commands.entity(entity).despawn();
        }
    }

    /// How many chunks' carpets are drawn.
    pub fn drawn(&self) -> usize {
        self.drawn.len()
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
    world: Res<World>,
    camera: Query<&GlobalTransform, With<Camera3d>>,
    mut meshes: ResMut<Assets<Mesh>>,
) {
    let (Some(mut loader), Ok(camera)) = (loader, camera.single()) else { return };
    let loader = &mut *loader;
    let eye = camera.translation();
    let far: Vec<ChunkCoordinate> = loader
        .drawn
        .keys()
        .chain(loader.building.keys())
        .copied()
        .filter(|&coord| distance(coord, eye) > CARPET_REACH + DROP_MARGIN)
        .collect();
    for coord in far {
        loader.building.remove(&coord);
        if let Some(entity) = loader.drawn.remove(&coord) {
            commands.entity(entity).despawn();
        }
    }
    let mut wanted: Vec<(f32, ChunkCoordinate)> = loader
        .ground
        .keys()
        .filter(|coord| !loader.drawn.contains_key(*coord) && !loader.building.contains_key(*coord))
        .map(|&coord| (distance(coord, eye), coord))
        .filter(|&(d, _)| d <= CARPET_REACH + BUILD_MARGIN)
        .collect();
    wanted.sort_by(|a, b| a.0.total_cmp(&b.0));
    let pool = AsyncComputeTaskPool::get();
    for (_, coord) in wanted.into_iter().take(MOST_TASKS.saturating_sub(loader.building.len())) {
        let (ground, regions) = (loader.ground[&coord].clone(), world.region_store.clone());
        loader.building.insert(coord, pool.spawn(async move { carpet_mesh(&ground, regions.terrain()) }));
    }
    let ready: Vec<(ChunkCoordinate, Option<Mesh>)> = loader
        .building
        .iter_mut()
        .filter_map(|(&coord, task)| futures::check_ready(task).map(|mesh| (coord, mesh)))
        .collect();
    for (coord, mesh) in ready {
        loader.building.remove(&coord);
        let Some(mesh) = mesh else { continue };
        let entity = commands
            .spawn((
                Mesh3d(meshes.add(mesh)),
                MeshMaterial3d(loader.material.clone()),
                Transform::from_translation(coord.0.as_vec3() * CHUNK_SIZE as f32),
            ))
            .id();
        loader.drawn.insert(coord, entity);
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
}
