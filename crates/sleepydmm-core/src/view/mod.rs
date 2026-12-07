//! The map view without UI: camera maths, visibility filters, and the draw list cut into chunks.
//!
//! The app only turns [`Chunk`] quads into meshes and input into [`Camera`] calls.

mod atom_filter;
mod camera;
mod chunks;
pub(crate) mod dir_offsets;
pub mod door_paint;
mod geom;
mod lighting;
mod looks;
pub mod smoothing;
mod visibility;

pub use atom_filter::AtomFilter;
pub use camera::{
    Camera, MAX_ZOOM_STEP, MIN_ZOOM_STEP, TILE_SIZE, map_world_size, tile_at, tile_rect,
};
pub use chunks::{
    AtomHit, CHUNK_TILES, Chunk, ChunkCache, ChunkId, Quad, UpdateResult, build_chunk, ghost_quads,
    level_quads, place_quad,
};
pub use geom::{Point, Rect};
pub use lighting::{Light, Lighting};
pub use looks::{Look, LookCache};
pub use visibility::Visibility;

#[cfg(test)]
mod tests;
