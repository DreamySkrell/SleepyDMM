//! Chunk cache tests, with a fake look per type path so no codebase is needed.

use std::time::Duration;

use sleepydmm_env::{AtlasSlot, DrawOrder};
use sleepydmm_map::{Changes, Coord3, GridMap, Op, Prefab, Transaction};

use super::*;
use crate::Document;

/// Draws each type as a 32×32 sprite whose atlas x tells which type it is; `/obj` above `/turf`
/// above `/area`. `/obj/big` is 64×64 and `/obj/offset` is moved by (5, 7). `/obj/none` has no
/// icon.
fn fake(prefab: &Prefab) -> Look {
    let path = prefab.path.as_str();
    let (plane, layer, kind) = if path.starts_with("/obj") {
        (0, 3.0, 2)
    } else if path.starts_with("/turf") {
        (0, 2.0, 0)
    } else {
        (0, 1.0, 0)
    };
    let size = if path == "/obj/big" { 64 } else { 32 };
    let x = path.bytes().map(u32::from).sum::<u32>();
    let slot = (path != "/obj/none").then_some(AtlasSlot {
        page: 0,
        x,
        y: 0,
        width: size,
        height: size,
    });
    Look {
        order: DrawOrder { plane, layer, kind },
        slot,
        uv: [x as f32, 0.0, 0.0, 0.0],
        offset: if path == "/obj/offset" {
            [5, 7]
        } else {
            [0, 0]
        },
        color: [255; 4],
    }
}

/// [`fake`], as chunk building asks for it.
fn fake_look(_: &GridMap, _: Coord3, prefab: &Prefab) -> Look {
    fake(prefab)
}

#[test]
fn edits_redraw_the_neighbouring_chunks() {
    let map = floor_map(Coord3::new(40, 40, 1));
    let mut cache = ChunkCache::new(map.size());
    let visibility = Visibility::new();
    let everything = |cache: &mut ChunkCache| {
        cache.update(
            &map,
            1,
            everywhere(),
            &visibility,
            Duration::MAX,
            &mut fake_look,
        );
    };
    everything(&mut cache);
    let chunk = |cx, cy| ChunkId { z: 1, cx, cy };
    // A tile on the left edge of chunk (1, 0): smoothed walls in chunk (0, 0) may join it.
    let changes = Changes {
        tiles: vec![Coord3::new(17, 5, 1)],
        whole_map: false,
    };
    cache.invalidate(&map, &changes);
    assert!(cache.is_dirty(chunk(1, 0)));
    assert!(cache.is_dirty(chunk(0, 0)));
    assert!(!cache.is_dirty(chunk(0, 1)));
    assert!(!cache.is_dirty(chunk(2, 0)));
    // A corner tile: the three chunks around it.
    everything(&mut cache);
    let changes = Changes {
        tiles: vec![Coord3::new(16, 16, 1)],
        whole_map: false,
    };
    cache.invalidate(&map, &changes);
    for (cx, cy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
        assert!(cache.is_dirty(chunk(cx, cy)), "{cx}, {cy}");
    }
    assert!(!cache.is_dirty(chunk(2, 2)));
}

#[test]
fn new_looks_redraw_everything() {
    let map = floor_map(Coord3::new(40, 40, 1));
    let mut cache = ChunkCache::new(map.size());
    let visibility = Visibility::new();
    cache.sync_looks(0);
    cache.update(
        &map,
        1,
        everywhere(),
        &visibility,
        Duration::MAX,
        &mut fake_look,
    );
    let id = ChunkId { z: 1, cx: 1, cy: 1 };
    cache.sync_looks(0);
    assert!(!cache.is_dirty(id));
    cache.sync_looks(1);
    assert!(cache.is_dirty(id));
}

fn uv_of(path: &str) -> f32 {
    fake(&Prefab::from_path(path)).uv[0]
}

fn floor_map(size: Coord3) -> GridMap {
    GridMap::new(
        size,
        vec![
            Prefab::from_path("/turf/floor"),
            Prefab::from_path("/area/a"),
        ],
    )
}

fn everywhere() -> Rect {
    Rect::from_min_size(Point::new(-1e6, -1e6), Point::new(2e6, 2e6))
}

fn build_all(cache: &mut ChunkCache, map: &GridMap, z: i32, visibility: &Visibility) {
    let result = cache.update(
        map,
        z,
        everywhere(),
        visibility,
        Duration::MAX,
        &mut fake_look,
    );
    assert!(!result.pending);
}

#[test]
fn quads_are_placed_and_sorted() {
    let mut map = floor_map(Coord3::new(3, 3, 1));
    let mut tx = Transaction::new();
    // Map order on a tile is movables, turf, area; draw order must put the area first.
    tx.set_tile(
        Coord3::new(2, 2, 1),
        vec![
            Prefab::from_path("/obj/offset"),
            Prefab::from_path("/turf/floor"),
            Prefab::from_path("/area/a"),
        ],
    );
    tx.set_tile(
        Coord3::new(1, 1, 1),
        vec![
            Prefab::from_path("/obj/big"),
            Prefab::from_path("/obj/none"),
            Prefab::from_path("/turf/floor"),
            Prefab::from_path("/area/a"),
        ],
    );
    map.apply(tx).unwrap();

    let chunk = build_chunk(
        &map,
        ChunkId { z: 1, cx: 0, cy: 0 },
        &Visibility::new(),
        &AtomFilter::Off,
        7,
        &mut fake_look,
    );
    assert_eq!(chunk.version, 7);
    // 9 areas, 9 turfs, 2 drawn objs (`/obj/none` has no sprite).
    assert_eq!(chunk.quads.len(), 20);
    let kinds: Vec<f32> = chunk.quads.iter().map(|q| q.uv[0]).collect();
    let area = uv_of("/area/a");
    let turf = uv_of("/turf/floor");
    assert!(kinds[..9].iter().all(|&k| k == area));
    assert!(kinds[9..18].iter().all(|&k| k == turf));

    // Objs: rows from the top, so (2,2) comes before (1,1).
    let offset = chunk.quads[18];
    assert_eq!(offset.uv[0], uv_of("/obj/offset"));
    // Tile (2,2) of a 3-high map: x from 32, bottom at 64; moved right 5 and up 7.
    assert_eq!(offset.rect.min, Point::new(37.0, 64.0 - 32.0 - 7.0));
    let big = chunk.quads[19];
    assert_eq!(big.uv[0], uv_of("/obj/big"));
    // Tile (1,1): bottom-left at (0, 96); a 64×64 sprite grows up and right.
    assert_eq!(big.rect.min, Point::new(0.0, 32.0));
    assert_eq!(big.rect.max, Point::new(64.0, 96.0));

    assert_eq!(chunk.bounds.min, Point::new(0.0, 0.0));
    assert_eq!(chunk.bounds.max, Point::new(96.0, 96.0));
}

#[test]
fn hidden_types_leave_no_quads() {
    let map = floor_map(Coord3::new(4, 4, 1));
    let mut visibility = Visibility::new();
    visibility.toggle("/area");
    let id = ChunkId { z: 1, cx: 0, cy: 0 };
    let chunk = build_chunk(&map, id, &visibility, &AtomFilter::Off, 0, &mut fake_look);
    assert_eq!(chunk.quads.len(), 16);
    assert!(chunk.quads.iter().all(|q| q.uv[0] == uv_of("/turf/floor")));

    visibility.toggle("/turf");
    let chunk = build_chunk(&map, id, &visibility, &AtomFilter::Off, 0, &mut fake_look);
    assert!(chunk.quads.is_empty());
    assert_eq!(chunk.bounds, Rect::NOTHING);
}

#[test]
fn atom_filter_hides_atoms_and_rebuilds_their_chunks() {
    // 40 wide: two chunks across.
    let map = floor_map(Coord3::new(40, 4, 1));
    let mut cache = ChunkCache::new(map.size());
    build_all(&mut cache, &map, 1, &Visibility::new());
    let left = ChunkId { z: 1, cx: 0, cy: 0 };
    let right = ChunkId { z: 1, cx: 1, cy: 0 };
    let floor = (Coord3::new(1, 1, 1), 0);
    cache.set_atom_filter(&AtomFilter::Hide([floor].into()));
    assert!(cache.is_dirty(left));
    assert!(!cache.is_dirty(right), "only the chunk of the hidden atom");
    build_all(&mut cache, &map, 1, &Visibility::new());
    // 16x4 tiles of a turf and an area, one turf hidden.
    assert_eq!(cache.get(left).unwrap().quads.len(), 16 * 4 * 2 - 1);
    // The same filter again changes nothing.
    cache.set_atom_filter(&AtomFilter::Hide([floor].into()));
    assert!(!cache.is_dirty(left));
    // Only found: turfs and areas stay, so every chunk may change.
    cache.set_atom_filter(&AtomFilter::Only([floor].into()));
    assert!(cache.is_dirty(left) && cache.is_dirty(right));
}

#[test]
fn chunk_layout() {
    let size = Coord3::new(40, 20, 2);
    let cache = ChunkCache::new(size);
    assert_eq!(cache.ids(1).count(), 3 * 2);
    assert_eq!(
        ChunkCache::chunk_of(Coord3::new(17, 16, 2)),
        ChunkId { z: 2, cx: 1, cy: 0 }
    );
    // The last column is 8 tiles wide; the top row is 4 tiles high and at the top of the world.
    let area = cache.tile_area(ChunkId { z: 1, cx: 2, cy: 1 });
    assert_eq!(area.min, Point::new(32.0 * 32.0, 0.0));
    assert_eq!(area.max, Point::new(40.0 * 32.0, 4.0 * 32.0));
    let area = cache.tile_area(ChunkId { z: 1, cx: 0, cy: 0 });
    assert_eq!(area.min, Point::new(0.0, 4.0 * 32.0));
    assert_eq!(area.max, Point::new(16.0 * 32.0, 20.0 * 32.0));
}

#[test]
fn builds_lazily_near_the_view() {
    let map = floor_map(Coord3::new(100, 100, 2));
    let mut cache = ChunkCache::new(map.size());
    let visibility = Visibility::new();
    // A view of the top-left 2×2 tiles.
    let view = Rect::from_min_size(Point::ZERO, Point::new(64.0, 64.0));
    let result = cache.update(&map, 1, view, &visibility, Duration::MAX, &mut fake_look);
    assert!(!result.pending);
    // The chunk under the view plus its neighbours within the margin, on z 1 only.
    let built: Vec<ChunkId> = cache.ids(1).filter(|&id| cache.get(id).is_some()).collect();
    assert_eq!(built.len(), result.built);
    assert!(result.built >= 1 && result.built < cache.ids(1).count());
    assert!(cache.ids(2).all(|id| cache.get(id).is_none()));
    // Top-left chunk: x from 1, y at the top.
    assert!(built.contains(&ChunkId { z: 1, cx: 0, cy: 6 }));
    assert_eq!(cache.visible(1, view).count(), 1);

    // A zero budget still builds one chunk per call, and reports the rest as pending.
    let everything = everywhere();
    let result = cache.update(
        &map,
        1,
        everything,
        &visibility,
        Duration::ZERO,
        &mut fake_look,
    );
    assert_eq!(result.built, 1);
    assert!(result.pending);
    build_all(&mut cache, &map, 1, &visibility);
    assert!(cache.ids(1).all(|id| !cache.is_dirty(id)));
}

#[test]
fn edits_dirty_their_chunks() {
    let mut doc = Document::new(floor_map(Coord3::new(40, 40, 1)));
    let mut cache = ChunkCache::new(doc.map().size());
    let visibility = Visibility::new();
    build_all(&mut cache, doc.map(), 1, &visibility);
    let versions = |cache: &ChunkCache| -> Vec<u64> {
        cache
            .ids(1)
            .map(|id| cache.get(id).unwrap().version)
            .collect()
    };
    let before = versions(&cache);

    let mut tx = Transaction::new();
    let coord = Coord3::new(20, 5, 1);
    tx.set_tile(
        coord,
        vec![
            Prefab::from_path("/obj/big"),
            Prefab::from_path("/turf/floor"),
            Prefab::from_path("/area/a"),
        ],
    );
    let changes = doc.apply("place", tx).unwrap();
    cache.invalidate(doc.map(), &changes);
    let dirty: Vec<ChunkId> = cache.ids(1).filter(|&id| cache.is_dirty(id)).collect();
    assert_eq!(dirty, vec![ChunkCache::chunk_of(coord)]);
    // Out of date, but still drawn until rebuilt.
    assert!(cache.get(dirty[0]).is_some());

    build_all(&mut cache, doc.map(), 1, &visibility);
    let after = versions(&cache);
    let changed: Vec<usize> = (0..before.len())
        .filter(|&i| before[i] != after[i])
        .collect();
    assert_eq!(changed.len(), 1);
    assert_eq!(cache.get(dirty[0]).unwrap().quads.len(), 16 * 16 * 2 + 1);

    // Undoing dirties the same chunk and restores its quads.
    let changes = doc.undo().unwrap();
    cache.invalidate(doc.map(), &changes);
    assert!(cache.is_dirty(dirty[0]));
    build_all(&mut cache, doc.map(), 1, &visibility);
    assert_eq!(cache.get(dirty[0]).unwrap().quads.len(), 16 * 16 * 2);
}

#[test]
fn filter_and_resize_rebuild_everything() {
    let mut doc = Document::new(floor_map(Coord3::new(20, 20, 1)));
    let mut cache = ChunkCache::new(doc.map().size());
    let mut visibility = Visibility::new();
    build_all(&mut cache, doc.map(), 1, &visibility);

    visibility.toggle("/area");
    // Dirty only once the cache sees the new filter; old quads stay until then.
    build_all(&mut cache, doc.map(), 1, &visibility);
    for id in cache.ids(1) {
        let chunk = cache.get(id).unwrap();
        assert!(chunk.quads.iter().all(|q| q.uv[0] != uv_of("/area/a")));
    }

    let mut tx = Transaction::new();
    tx.push(sleepydmm_map::Op::Resize {
        size: Coord3::new(40, 20, 1),
        fill: vec![
            Prefab::from_path("/turf/floor"),
            Prefab::from_path("/area/a"),
        ],
    });
    let changes = doc.apply("resize", tx).unwrap();
    cache.invalidate(doc.map(), &changes);
    assert_eq!(cache.size(), Coord3::new(40, 20, 1));
    assert_eq!(cache.ids(1).count(), 3 * 2);
    assert!(cache.ids(1).all(|id| cache.get(id).is_none()));
}

#[test]
fn atom_at_finds_the_topmost_opaque_pixel() {
    let mut atlas = sleepydmm_env::Atlas::new(256);
    let opaque = atlas.insert(32, 32, |_, row| row.fill(255)).unwrap();
    // Only the right half is opaque.
    let right_half = atlas
        .insert(32, 32, |_, row| {
            for (i, pixel) in row.chunks_exact_mut(4).enumerate() {
                pixel.fill(if i >= 16 { 255 } else { 0 });
            }
        })
        .unwrap();
    let mut look = |_: &GridMap, _: Coord3, prefab: &Prefab| {
        let slot = if prefab.path == "/obj/half" {
            right_half
        } else {
            opaque
        };
        Look {
            slot: Some(slot),
            uv: slot.uv(atlas.page_size()),
            ..fake(prefab)
        }
    };
    let mut map = floor_map(Coord3::new(2, 1, 1));
    let mut tx = Transaction::new();
    tx.set_tile(
        Coord3::new(1, 1, 1),
        vec![
            Prefab::from_path("/obj/half"),
            Prefab::from_path("/turf/floor"),
            Prefab::from_path("/area/a"),
        ],
    );
    map.apply(tx).unwrap();

    let atom_at =
        |visibility: &Visibility, look: &mut dyn FnMut(&GridMap, Coord3, &Prefab) -> Look, x, y| {
            let mut cache = ChunkCache::new(map.size());
            cache.update(&map, 1, everywhere(), visibility, Duration::MAX, look);
            cache.atom_at(1, Point::new(x, y), &atlas).map(|hit| {
                // The quad that draws it comes along, to draw it highlighted.
                assert_eq!(hit.quad.rect, hit.rect);
                assert_eq!(hit.quad.tile, [hit.coord.x, hit.coord.y]);
                assert_eq!(hit.quad.index, hit.index);
                (hit.coord, hit.index)
            })
        };
    let tile = Coord3::new(1, 1, 1);
    let mut visibility = Visibility::new();
    // The obj's opaque half, then through its transparent half to the turf above the area.
    assert_eq!(atom_at(&visibility, &mut look, 20.0, 10.0), Some((tile, 0)));
    assert_eq!(atom_at(&visibility, &mut look, 5.0, 10.0), Some((tile, 1)));
    assert_eq!(
        atom_at(&visibility, &mut look, 40.0, 10.0),
        Some((Coord3::new(2, 1, 1), 0))
    );
    // Hidden atoms aren't drawn, so they can't be hit.
    visibility.set_hidden("/turf", true);
    assert_eq!(atom_at(&visibility, &mut look, 5.0, 10.0), Some((tile, 2)));
    visibility.set_hidden("/area", true);
    assert_eq!(atom_at(&visibility, &mut look, 5.0, 10.0), None);
    // Outside the map.
    assert_eq!(atom_at(&visibility, &mut look, -5.0, 10.0), None);
}

/// Sprites reaching into the next chunk are drawn over its turfs, whichever side it is on.
#[test]
fn draw_order_holds_across_chunks() {
    let mut atlas = sleepydmm_env::Atlas::new(256);
    let slot = atlas.insert(32, 32, |_, row| row.fill(255)).unwrap();
    let mut look = |_: &GridMap, _: Coord3, prefab: &Prefab| Look {
        slot: Some(slot),
        uv: slot.uv(atlas.page_size()),
        offset: match prefab.path.as_str() {
            "/obj/north" => [0, 22],
            "/obj/south" => [0, -22],
            "/obj/east" => [22, 0],
            "/obj/west" => [-22, 0],
            _ => [0, 0],
        },
        ..fake(prefab)
    };
    let size = Coord3::new(32, 32, 1);
    // The obj, its tile next to a chunk border, and the tile it reaches into.
    for (path, from, into) in [
        ("/obj/north", (5, 16), (5, 17)),
        ("/obj/south", (5, 17), (5, 16)),
        ("/obj/east", (16, 5), (17, 5)),
        ("/obj/west", (17, 5), (16, 5)),
    ] {
        let mut map = floor_map(size);
        let from = Coord3::new(from.0, from.1, 1);
        let mut tx = Transaction::new();
        tx.set_tile(
            from,
            vec![
                Prefab::from_path(path),
                Prefab::from_path("/turf/floor"),
                Prefab::from_path("/area/a"),
            ],
        );
        map.apply(tx).unwrap();
        let mut cache = ChunkCache::new(size);
        let visibility = Visibility::new();
        cache.update(&map, 1, everywhere(), &visibility, Duration::MAX, &mut look);

        // The middle of where the sprite overlaps the other chunk's tile.
        let sprite = cache
            .visible(1, everywhere())
            .flat_map(|(_, chunk)| &chunk.quads)
            .find(|quad| quad.order.kind == 2)
            .unwrap()
            .rect;
        let tile = tile_rect(into.0, into.1, size);
        let point = Point::new(
            (sprite.min.x.max(tile.min.x) + sprite.max.x.min(tile.max.x)) / 2.0,
            (sprite.min.y.max(tile.min.y) + sprite.max.y.min(tile.max.y)) / 2.0,
        );
        let hit = cache.atom_at(1, point, &atlas).unwrap();
        assert_eq!((hit.coord, hit.index), (from, 0), "{path}");

        // Painted as `visible` says, it is on top there too.
        let mut quads: Vec<Quad> = cache
            .visible(1, everywhere())
            .flat_map(|(_, chunk)| chunk.quads.iter().copied())
            .collect();
        quads.sort_by_key(|quad| quad.order);
        let top = quads.iter().rfind(|quad| quad.rect.contains(point));
        assert_eq!(top, Some(&hit.quad), "{path}");
    }
}

#[test]
fn ghost_quads_are_placed_as_atoms_are() {
    let size = Coord3::new(3, 3, 1);
    let look = fake(&Prefab::from_path("/obj/offset"));
    let tiles = [
        Coord3::new(1, 1, 1),
        Coord3::new(2, 2, 1),
        Coord3::new(3, 2, 1),
    ];
    let quads = ghost_quads(&look, &tiles, size, everywhere());
    // Rows from the top: (2,2), (3,2), then (1,1).
    let placed: Vec<[i32; 2]> = quads.iter().map(|q| q.tile).collect();
    assert_eq!(placed, [[2, 2], [3, 2], [1, 1]]);
    // Placed exactly as a built chunk places the same atom.
    assert_eq!(
        quads[0].rect,
        place_quad(&look, 2, 2, 0, size).unwrap().rect
    );
    assert_eq!(quads[0].rect.min, Point::new(37.0, 64.0 - 32.0 - 7.0));
    // Only those that meet the view.
    let view = Rect::from_min_size(Point::new(0.0, 64.0), Point::new(10.0, 10.0));
    let placed: Vec<[i32; 2]> = ghost_quads(&look, &tiles, size, view)
        .iter()
        .map(|q| q.tile)
        .collect();
    assert_eq!(placed, [[1, 1]]);
    // Nothing for a prefab without a sprite.
    let none = fake(&Prefab::from_path("/obj/none"));
    assert!(ghost_quads(&none, &tiles, size, everywhere()).is_empty());
}

#[test]
fn every_cache_catches_up_with_the_document() {
    let mut doc = Document::new(floor_map(Coord3::new(40, 40, 1)));
    let visibility = Visibility::new();
    let mut caches = [
        ChunkCache::new(doc.map().size()),
        ChunkCache::new(doc.map().size()),
    ];
    for cache in &mut caches {
        cache.sync(&doc);
        build_all(cache, doc.map(), 1, &visibility);
    }
    let coord = Coord3::new(20, 5, 1);
    let mut tx = Transaction::new();
    tx.set_tile(
        coord,
        vec![
            Prefab::from_path("/turf/floor"),
            Prefab::from_path("/area/a"),
        ],
    );
    tx.set_tile(coord, vec![Prefab::from_path("/turf/floor")]);
    doc.apply("edit", tx).unwrap();
    let dirty = |cache: &ChunkCache| -> Vec<ChunkId> {
        cache.ids(1).filter(|&id| cache.is_dirty(id)).collect()
    };
    for cache in &mut caches {
        cache.sync(&doc);
        assert_eq!(dirty(cache), [ChunkCache::chunk_of(coord)]);
        build_all(cache, doc.map(), 1, &visibility);
        // Nothing new: nothing to redo.
        cache.sync(&doc);
        assert!(dirty(cache).is_empty());
    }
    // A resize starts the caches over at the new size.
    let size = Coord3::new(20, 20, 1);
    let fill = vec![Prefab::from_path("/turf/floor")];
    doc.apply("resize", [Op::Resize { size, fill }].into_iter().collect())
        .unwrap();
    for cache in &mut caches {
        cache.sync(&doc);
        assert_eq!(cache.size(), size);
    }
}
