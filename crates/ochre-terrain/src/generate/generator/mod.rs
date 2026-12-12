mod buffers;
mod canopy;
mod carpet;
mod chunk;
#[cfg(test)]
mod determinism;
mod flora;
mod greedy;
mod lod;
mod mesh;
mod nets;
mod plant;
pub(crate) use nets::EDIT_REACH;
mod shading;
mod source;
mod terrain;
#[cfg(test)]
mod tests;
mod trees_mesh;

pub(crate) use buffers::{ChunkMeshes, INNER_LEAVES_BAND, INNER_LEAVES_REACH};
pub use mesh::hash01;
pub use carpet::{carpet_mesh, bush_cards_mesh, CarpetGround, CARPET_REACH, BUSH_CARD_REACH};
pub(crate) use chunk::LIGHT_MARGIN;
pub use chunk::{generate_chunk, generate_chunk_mesh_with, generate_chunk_with, ChunkPasses};
pub(crate) use chunk::generate_chunk_mesh;
pub use lod::generate_lod_mesh;
pub use plant::{plant_mesh, plant_tint, tree_mesh};
#[cfg(test)]
pub(crate) use mesh::{FLORA_HEIGHT_CODE, FLORA_HEIGHT_SPAN, FLORA_HEIGHT_STEP};
pub(crate) use lod::MAX_SKIRT_CELLS;
pub(super) use shading::FACE_NORMAL_OFFSET;
pub(super) use terrain::{block_gradient, column_block};
pub use terrain::{surface_block, FREEZE_TEMPERATURE};
/// How far over its block's middle a full water block's surface is drawn.
pub const WATER_SURFACE: f32 = shading::WATER_TOP;
