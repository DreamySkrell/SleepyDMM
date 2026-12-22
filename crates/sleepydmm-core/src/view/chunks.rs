//! The map's draw list, cut into chunks of 16×16 tiles that are built when first seen and rebuilt
//! only when their tiles change or the visibility filter does.
//!
//! A chunk holds sorted quads in world pixels: plain data, which the UI turns into meshes. A dirty
//! chunk keeps its old quads until it is rebuilt, so the view never flashes empty, and chunks are
//! rebuilt within a time budget per frame, visible ones only, so opening a large map or toggling a
//! filter never stalls the UI.

use std::ops::RangeInclusive;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use sleepydmm_map::{Changes, Coord3, GridMap, Prefab};

use super::atom_filter::AtomFilter;
use super::camera::{TILE_SIZE, tile_rect};
use super::geom::{Point, Rect};
use super::looks::Look;
use super::visibility::Visibility;
use crate::Document;
use sleepydmm_env::{Atlas, DrawOrder};

/// Chunk size in tiles.
pub const CHUNK_TILES: i32 = 16;

/// How far outside the view (in world pixels) chunks are built, so that sprites bigger than a
/// tile or offset by `pixel_x/y` are there when they reach into the view.
const BUILD_MARGIN: f32 = CHUNK_TILES as f32 * TILE_SIZE;

/// One textured rectangle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quad {
    /// Atlas page.
    pub page: usize,
    /// Where, in world pixels.
    pub rect: Rect,
    /// Texture coordinates `[min_x, min_y, max_x, max_y]`.
    pub uv: [f32; 4],
    /// Unpremultiplied RGBA tint.
    pub color: [u8; 4],
    /// The atom's draw order: chunks are painted together by it, and lighting leaves planes above
    /// its own unlit.
    pub order: DrawOrder,
    /// The atom drawn: its tile (x, y; the chunk has the z) and index in the tile's prefabs.
    pub tile: [i32; 2],
    pub index: usize,
}

/// The quads of one chunk, in draw order.
#[derive(Debug, Clone)]
pub struct Chunk {
    pub quads: Vec<Quad>,
    /// Union of the quads' rects; [`Rect::NOTHING`] if there are none.
    pub bounds: Rect,
    /// Unique to each build of any chunk, so the UI knows when to rebuild its mesh.
    pub version: u64,
}

/// Which chunk; stable for a map size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ChunkId {
    pub z: i32,
    /// Chunk column, from 0 at x = 1.
    pub cx: i32,
    /// Chunk row, from 0 at y = 1.
    pub cy: i32,
}

#[derive(Debug, Default)]
struct Slot {
    chunk: Option<Chunk>,
    dirty: bool,
}

/// What a call to [`ChunkCache::update`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UpdateResult {
    pub built: usize,
    /// Chunks in the view are still out of date: call again next frame.
    pub pending: bool,
}

/// Every chunk of a map, built lazily.
#[derive(Debug)]
pub struct ChunkCache {
    size: Coord3,
    columns: i32,
    rows: i32,
    slots: Vec<Slot>,
    visibility_generation: Option<u64>,
    /// [`LookCache::generation`](super::LookCache::generation) the chunks were built with.
    looks_generation: Option<u64>,
    atom_filter: AtomFilter,
    /// The document revision the cache has caught up with ([`ChunkCache::sync`]).
    revision: u64,
}

/// Source of [`Chunk::version`]s: unique across caches, so a cache that starts over never reuses
/// a version a UI has a mesh for.
static NEXT_VERSION: AtomicU64 = AtomicU64::new(1);

impl ChunkCache {
    pub fn new(size: Coord3) -> ChunkCache {
        let columns = (size.x + CHUNK_TILES - 1) / CHUNK_TILES;
        let rows = (size.y + CHUNK_TILES - 1) / CHUNK_TILES;
        let count = (columns * rows * size.z).max(0) as usize;
        let mut slots = Vec::with_capacity(count);
        slots.resize_with(count, || Slot {
            chunk: None,
            dirty: true,
        });
        ChunkCache {
            size,
            columns,
            rows,
            slots,
            visibility_generation: None,
            looks_generation: None,
            atom_filter: AtomFilter::Off,
            revision: 0,
        }
    }

    pub fn size(&self) -> Coord3 {
        self.size
    }

    /// The chunk a tile is in.
    pub fn chunk_of(coord: Coord3) -> ChunkId {
        ChunkId {
            z: coord.z,
            cx: (coord.x - 1) / CHUNK_TILES,
            cy: (coord.y - 1) / CHUNK_TILES,
        }
    }

    fn index(&self, id: ChunkId) -> Option<usize> {
        let inside = (1..=self.size.z).contains(&id.z)
            && (0..self.columns).contains(&id.cx)
            && (0..self.rows).contains(&id.cy);
        inside.then(|| (((id.z - 1) * self.rows + id.cy) * self.columns + id.cx) as usize)
    }

    /// The world rectangle of a chunk's tiles (sprites can reach outside it).
    pub fn tile_area(&self, id: ChunkId) -> Rect {
        let x0 = id.cx * CHUNK_TILES + 1;
        let y0 = id.cy * CHUNK_TILES + 1;
        let x1 = ((id.cx + 1) * CHUNK_TILES).min(self.size.x);
        let y1 = ((id.cy + 1) * CHUNK_TILES).min(self.size.y);
        tile_rect(x0, y1, self.size).union(&tile_rect(x1, y0, self.size))
    }

    /// The built chunk, possibly out of date.
    pub fn get(&self, id: ChunkId) -> Option<&Chunk> {
        self.slots[self.index(id)?].chunk.as_ref()
    }

    /// True if the chunk must be (re)built before it is up to date.
    pub fn is_dirty(&self, id: ChunkId) -> bool {
        self.index(id).is_some_and(|index| self.slots[index].dirty)
    }

    /// Every chunk of a z-level, rows from the top, as tiles are drawn.
    pub fn ids(&self, z: i32) -> impl Iterator<Item = ChunkId> + use<> {
        let (columns, rows) = (self.columns, self.rows);
        (0..rows)
            .rev()
            .flat_map(move |cy| (0..columns).map(move |cx| ChunkId { z, cx, cy }))
    }

    /// Built chunks of a z-level whose quads reach into `view` (world pixels).
    ///
    /// Sprites reach into neighbouring chunks, so chunks can't be painted whole, one after
    /// another: paint the quads of all of them by [`Quad::order`], ties in the order given here.
    pub fn visible(&self, z: i32, view: Rect) -> impl Iterator<Item = (ChunkId, &Chunk)> + '_ {
        self.ids(z).filter_map(move |id| {
            let chunk = self.get(id)?;
            chunk.bounds.intersects(&view).then_some((id, chunk))
        })
    }

    /// Marks the chunks an edit touched as out of date. After a resize or a whole-grid change
    /// the cache starts over.
    pub fn invalidate(&mut self, map: &GridMap, changes: &Changes) {
        if changes.whole_map || map.size() != self.size {
            let filter = std::mem::take(&mut self.atom_filter);
            *self = ChunkCache::new(map.size());
            self.atom_filter = filter;
            return;
        }
        // Tiles around too: a smoothed atom looks different when the tile beside it changes, and a
        // table when a quarter-window spawner two tiles away does (its windows depend on its own
        // neighbours).
        for &coord in &changes.tiles {
            for (dx, dy) in (-2..=2).flat_map(|dx| (-2..=2).map(move |dy| (dx, dy))) {
                let near = Coord3::new(coord.x + dx, coord.y + dy, coord.z);
                if let Some(index) = self.index(Self::chunk_of(near)) {
                    self.slots[index].dirty = true;
                }
            }
        }
    }

    /// Marks every chunk out of date if atoms may look different than when they were built:
    /// pass [`LookCache::generation`](super::LookCache::generation) before each
    /// [`update`](Self::update).
    pub fn sync_looks(&mut self, generation: u64) {
        if self.looks_generation != Some(generation) {
            if self.looks_generation.is_some() {
                self.invalidate_all();
            }
            self.looks_generation = Some(generation);
        }
    }

    /// [Invalidates](Self::invalidate) whatever changed in `doc` since the last call, however it
    /// was changed. Call it before building or drawing; every view of a map has its own cache.
    pub fn sync(&mut self, doc: &Document) {
        let map = doc.map();
        match doc.changes_since(self.revision) {
            Some(changes) if changes.is_empty() && map.size() == self.size => {}
            Some(changes) => self.invalidate(map, &changes),
            // Too far behind to know what changed: redo it all.
            None if map.size() == self.size => self.invalidate_all(),
            None => self.invalidate(map, &Changes::default()),
        }
        self.revision = doc.revision();
    }

    /// Hides single atoms on top of the type filters; the chunks it changes are rebuilt.
    pub fn set_atom_filter(&mut self, filter: &AtomFilter) {
        if *filter == self.atom_filter {
            return;
        }
        match self.atom_filter.changed_tiles(filter) {
            Some(tiles) => {
                for coord in tiles {
                    if let Some(index) = self.index(Self::chunk_of(coord)) {
                        self.slots[index].dirty = true;
                    }
                }
            }
            None => self.invalidate_all(),
        }
        self.atom_filter = filter.clone();
    }

    pub fn atom_filter(&self) -> &AtomFilter {
        &self.atom_filter
    }

    /// Marks every chunk out of date (they keep their quads until rebuilt).
    pub fn invalidate_all(&mut self) {
        for slot in &mut self.slots {
            slot.dirty = true;
        }
    }

    /// Rebuilds out-of-date chunks of z-level `z` near `view` (world pixels), until `budget` is
    /// used up; at least one is built per call, so progress is always made.
    pub fn update(
        &mut self,
        map: &GridMap,
        z: i32,
        view: Rect,
        visibility: &Visibility,
        budget: Duration,
        look: &mut dyn FnMut(&GridMap, Coord3, &Prefab) -> Look,
    ) -> UpdateResult {
        let start = Instant::now();
        if self.visibility_generation != Some(visibility.generation()) {
            self.visibility_generation = Some(visibility.generation());
            self.invalidate_all();
        }
        let area = view.expand(BUILD_MARGIN);
        let mut result = UpdateResult {
            built: 0,
            pending: false,
        };
        for id in self.ids(z) {
            let Some(index) = self.index(id) else {
                continue;
            };
            if !self.slots[index].dirty || !self.tile_area(id).intersects(&area) {
                continue;
            }
            if result.built > 0 && start.elapsed() >= budget {
                result.pending = true;
                break;
            }
            let version = NEXT_VERSION.fetch_add(1, Ordering::Relaxed);
            let chunk = build_chunk(map, id, visibility, &self.atom_filter, version, look);
            self.slots[index] = Slot {
                chunk: Some(chunk),
                dirty: false,
            };
            result.built += 1;
        }
        result
    }
}

/// An atom drawn at a point, as [`ChunkCache::atom_at`] finds it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AtomHit {
    pub coord: Coord3,
    /// Index in the tile's prefabs.
    pub index: usize,
    /// Where its sprite is drawn, in world pixels.
    pub rect: Rect,
    /// The quad drawing it, to draw it again highlighted.
    pub quad: Quad,
}

impl ChunkCache {
    /// The topmost atom drawn at `world` (world pixels) on z-level `z`, as StrongDMM finds the
    /// hovered instance: the last quad in draw order whose sprite pixel there isn't transparent.
    /// Uses the chunks as last built, so it matches what is on screen.
    pub fn atom_at(&self, z: i32, world: Point, atlas: &Atlas) -> Option<AtomHit> {
        let page_size = atlas.page_size() as f32;
        // Chunks are painted together by draw order, ties in `ids` order (see `visible`).
        let mut top: Option<Quad> = None;
        for id in self.ids(z) {
            let Some(chunk) = self.get(id) else { continue };
            if !chunk.bounds.contains(world) {
                continue;
            }
            for quad in chunk.quads.iter().rev() {
                if top.is_some_and(|top| quad.order < top.order) {
                    break;
                }
                if quad.color[3] == 0 || !quad.rect.contains(world) {
                    continue;
                }
                // A quad is its sprite at 1 world pixel per sprite pixel.
                let x = (quad.uv[0] * page_size + (world.x - quad.rect.min.x)).floor() as u32;
                let y = (quad.uv[1] * page_size + (world.y - quad.rect.min.y)).floor() as u32;
                let pixels = atlas.pages()[quad.page].pixels();
                let alpha = pixels[(y as usize * atlas.page_size() as usize + x as usize) * 4 + 3];
                if alpha != 0 {
                    top = Some(*quad);
                    break;
                }
            }
        }
        top.map(|quad| AtomHit {
            coord: Coord3::new(quad.tile[0], quad.tile[1], z),
            index: quad.index,
            rect: quad.rect,
            quad,
        })
    }
}

/// The quad drawing an atom that looks like `look` on tile (x, y), index `index` in the tile, of
/// a map of `size`: the sprite's bottom-left at the tile's bottom-left, moved by its offset.
/// `None` if it has no sprite.
pub fn place_quad(look: &Look, x: i32, y: i32, index: usize, size: Coord3) -> Option<Quad> {
    let slot = look.slot?;
    let (width, height) = (slot.width as f32, slot.height as f32);
    let bottom = tile_rect(x, y, size).max.y;
    let min = Point::new(
        (x - 1) as f32 * TILE_SIZE + look.offset[0] as f32,
        bottom - height - look.offset[1] as f32,
    );
    Some(Quad {
        page: slot.page,
        rect: Rect::from_min_size(min, Point::new(width, height)),
        uv: look.uv,
        color: look.color,
        order: look.order,
        tile: [x, y],
        index,
    })
}

/// Quads of a prefab that looks like `look` placed on each of `tiles` (the ghost Add and Fill
/// show), in draw order: rows from the top, so southern ones cover northern ones. Only tiles whose
/// sprite meets `view` (world pixels). Their `index` is 0, since they are on no tile yet.
pub fn ghost_quads(look: &Look, tiles: &[Coord3], size: Coord3, view: Rect) -> Vec<Quad> {
    let mut tiles = tiles.to_vec();
    tiles.sort_by_key(|c| (std::cmp::Reverse(c.y), c.x));
    tiles
        .into_iter()
        .filter_map(|c| place_quad(look, c.x, c.y, 0, size))
        .filter(|quad| quad.rect.intersects(&view))
        .collect()
}

/// One quad before sorting.
struct Unsorted {
    order: DrawOrder,
    quad: Quad,
}

/// Builds a chunk: the quads of its tiles.
pub fn build_chunk(
    map: &GridMap,
    id: ChunkId,
    visibility: &Visibility,
    atom_filter: &AtomFilter,
    version: u64,
    look: &mut dyn FnMut(&GridMap, Coord3, &Prefab) -> Look,
) -> Chunk {
    let size = map.size();
    let x_range = (id.cx * CHUNK_TILES + 1)..=((id.cx + 1) * CHUNK_TILES).min(size.x);
    let y_range = (id.cy * CHUNK_TILES + 1)..=((id.cy + 1) * CHUNK_TILES).min(size.y);
    let quads = area_quads(map, id.z, x_range, y_range, visibility, atom_filter, look);
    let bounds = quads
        .iter()
        .fold(Rect::NOTHING, |bounds, quad| bounds.union(&quad.rect));
    Chunk {
        quads,
        bounds,
        version,
    }
}

/// The quads of a whole z-level, sorted over all of it.
pub fn level_quads(
    map: &GridMap,
    z: i32,
    visibility: &Visibility,
    atom_filter: &AtomFilter,
    look: &mut dyn FnMut(&GridMap, Coord3, &Prefab) -> Look,
) -> Vec<Quad> {
    let size = map.size();
    area_quads(
        map,
        z,
        1..=size.x,
        1..=size.y,
        visibility,
        atom_filter,
        look,
    )
}

/// The quads of a rectangle of tiles: every visible prefab with a sprite (not hidden by type or
/// by `atom_filter`), sorted by draw order. Ties keep tile order (rows from the top, so southern
/// atoms cover northern ones) and map order.
fn area_quads(
    map: &GridMap,
    z: i32,
    x_range: RangeInclusive<i32>,
    y_range: RangeInclusive<i32>,
    visibility: &Visibility,
    atom_filter: &AtomFilter,
    look: &mut dyn FnMut(&GridMap, Coord3, &Prefab) -> Look,
) -> Vec<Quad> {
    let size = map.size();
    let mut unsorted = Vec::new();
    for y in y_range.rev() {
        for x in x_range.clone() {
            let Some(tile) = map.grid().get(Coord3::new(x, y, z)) else {
                continue;
            };
            for (index, prefab) in tile.prefabs.iter().enumerate() {
                let coord = Coord3::new(x, y, z);
                if visibility.is_hidden(&prefab.path)
                    || atom_filter.hides(coord, index, &prefab.path)
                {
                    continue;
                }
                let look = look(map, coord, prefab);
                if let Some(quad) = place_quad(&look, x, y, index, size) {
                    unsorted.push(Unsorted {
                        order: look.order,
                        quad,
                    });
                }
            }
        }
    }
    // Stable, so equal orders keep tile and map order.
    unsorted.sort_by_key(|quad| quad.order);
    unsorted.into_iter().map(|quad| quad.quad).collect()
}
