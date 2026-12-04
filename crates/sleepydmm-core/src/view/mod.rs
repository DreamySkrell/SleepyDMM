//! The map view without UI: camera maths, visibility filters, and the draw list cut into chunks.
//!
//! The app only turns [`Chunk`] quads into meshes and input into [`Camera`] calls.

mod camera;
mod chunks;
mod geom;
mod looks;
mod visibility;

pub use camera::{
    Camera, MAX_ZOOM_STEP, MIN_ZOOM_STEP, TILE_SIZE, map_world_size, tile_at, tile_rect,
};
pub use chunks::{
    AtomHit, CHUNK_TILES, Chunk, ChunkCache, ChunkId, Quad, UpdateResult, build_chunk, ghost_quads,
    place_quad,
};
pub use geom::{Point, Rect};
pub use looks::{Look, LookCache};
pub use visibility::Visibility;

#[cfg(test)]
mod tests;
