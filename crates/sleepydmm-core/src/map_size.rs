//! New maps and resizing. A new map gets the default turf and area (`/world`'s, as everywhere
//! else in the editor); tiles a map gains by growing copy those of its bottom right corner.

use sleepydmm_map::{
    AtomKind, Coord3, EditError, GridMap, MAX_TILES, Op, Prefab, Transaction, atom_kind,
};

use crate::tile_edit::TileDefaults;

/// What tiles gained on z-level `z` get: the turf and area of its bottom right corner, or the
/// default for either it lacks, in map order.
fn corner_fill(map: &GridMap, z: i32, defaults: &TileDefaults) -> Vec<Prefab> {
    let corner = map.grid().get(Coord3::new(map.size().x, 1, z));
    let of_kind = |kind, default: &Prefab| {
        let found: Vec<Prefab> = corner
            .iter()
            .flat_map(|tile| &tile.prefabs)
            .filter(|prefab| atom_kind(&prefab.path) == kind)
            .cloned()
            .collect();
        if found.is_empty() {
            vec![default.clone()]
        } else {
            found
        }
    };
    let mut fill = of_kind(AtomKind::Turf, &defaults.turf);
    fill.extend(of_kind(AtomKind::Area, &defaults.area));
    fill
}

/// Resizes the map to `size`. Coordinates stay put: the map grows or shrinks at the top, the
/// right and the last z-levels. New tiles get the turf and area of the bottom right corner of
/// their z-level; new z-levels, those of the last old one.
pub fn resize(map: &GridMap, size: Coord3, defaults: &TileDefaults) -> Transaction {
    let old = map.size();
    let fills: Vec<Vec<Prefab>> = (1..=old.z).map(|z| corner_fill(map, z, defaults)).collect();
    let mut tx = Transaction::new();
    tx.push(Op::Resize {
        size,
        fill: fills[0].clone(),
    });
    // Applying rejects a bad size; don't walk its tiles first.
    let tiles = i64::from(size.x) * i64::from(size.y) * i64::from(size.z);
    if size.x < 1 || size.y < 1 || size.z < 1 || tiles > MAX_TILES {
        return tx;
    }
    for z in 1..=size.z {
        let fill = &fills[(z.min(old.z) - 1) as usize];
        if *fill == fills[0] {
            continue;
        }
        for y in 1..=size.y {
            for x in 1..=size.x {
                if x > old.x || y > old.y || z > old.z {
                    tx.set_tile(Coord3::new(x, y, z), fill.clone());
                }
            }
        }
    }
    tx
}

/// A new map of `size` with the default turf and area on every tile. Fails if the size is too
/// small (under 1) or too big.
pub fn new_map(size: Coord3, defaults: &TileDefaults) -> Result<GridMap, EditError> {
    let fill = vec![defaults.turf.clone(), defaults.area.clone()];
    let mut map = GridMap::new(Coord3::new(1, 1, 1), fill);
    let tx = resize(&map, size, defaults);
    map.apply(tx)?;
    Ok(map)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Document;

    fn defaults() -> TileDefaults {
        TileDefaults {
            turf: Prefab::from_path("/turf/space"),
            area: Prefab::from_path("/area/space"),
        }
    }

    #[test]
    fn new_maps_are_filled_with_the_defaults_and_save() {
        let map = new_map(Coord3::new(4, 3, 2), &defaults()).unwrap();
        assert_eq!(map.size(), Coord3::new(4, 3, 2));
        let expected = vec![
            Prefab::from_path("/turf/space"),
            Prefab::from_path("/area/space"),
        ];
        assert!(map.grid().tiles().iter().all(|t| t.prefabs == expected));

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("new.dmm");
        map.save(&path).unwrap();
        let loaded = GridMap::from_file(&path).unwrap();
        assert_eq!(loaded.size(), map.size());
        assert!(loaded.grid().tiles().iter().all(|t| t.prefabs == expected));

        assert!(new_map(Coord3::new(0, 3, 1), &defaults()).is_err());
        assert!(new_map(Coord3::new(10_000, 10_000, 1), &defaults()).is_err());
    }

    #[test]
    fn resizing_keeps_coordinates_and_undoes() {
        let mut doc =
            Document::new(new_map(Coord3::new(3, 3, 1), &TileDefaults::default()).unwrap());
        let before = doc.map().clone();
        // Mark a tile, so its place can be checked.
        let mut tx = Transaction::new();
        let marked = vec![
            Prefab::from_path("/obj/x"),
            Prefab::from_path("/turf"),
            Prefab::from_path("/area"),
        ];
        tx.set_tile(Coord3::new(2, 2, 1), marked.clone());
        doc.apply("mark", tx).unwrap();
        let marked_map = doc.map().clone();

        let tx = resize(doc.map(), Coord3::new(5, 4, 2), &defaults());
        let changes = doc.apply("Resize", tx).unwrap();
        assert!(changes.whole_map);
        assert_eq!(doc.map().size(), Coord3::new(5, 4, 2));
        assert_eq!(
            doc.map().grid().get(Coord3::new(2, 2, 1)).unwrap().prefabs,
            marked
        );
        let new_tile = &doc.map().grid().get(Coord3::new(5, 4, 2)).unwrap().prefabs;
        assert_eq!(new_tile[0].path, "/turf");

        let tx = resize(doc.map(), Coord3::new(2, 2, 1), &defaults());
        doc.apply("Resize", tx).unwrap();
        assert_eq!(doc.map().size(), Coord3::new(2, 2, 1));
        assert_eq!(
            doc.map().grid().get(Coord3::new(2, 2, 1)).unwrap().prefabs,
            marked
        );

        // Too small: an error, and nothing changes.
        for bad in [Coord3::new(0, 2, 1), Coord3::new(4096, 4096, 4096)] {
            let tx = resize(doc.map(), bad, &defaults());
            assert!(doc.apply("Resize", tx).is_err());
        }
        assert_eq!(doc.map().size(), Coord3::new(2, 2, 1));

        doc.undo();
        doc.undo();
        assert_eq!(doc.map().grid(), marked_map.grid());
        doc.undo();
        assert_eq!(doc.map().grid(), before.grid());
    }

    #[test]
    fn new_tiles_copy_the_bottom_right_corner_of_their_level() {
        let tile = |paths: &[&str]| -> Vec<Prefab> {
            paths.iter().map(|path| Prefab::from_path(*path)).collect()
        };
        let mut doc = Document::new(new_map(Coord3::new(2, 2, 2), &defaults()).unwrap());
        let mut tx = Transaction::new();
        // Objects aren't copied, and a corner without an area gets the default.
        tx.set_tile(
            Coord3::new(2, 1, 1),
            tile(&["/obj/x", "/turf/sand", "/area/beach"]),
        );
        tx.set_tile(Coord3::new(2, 1, 2), tile(&["/turf/open"]));
        doc.apply("corners", tx).unwrap();
        let before = doc.map().clone();

        let tx = resize(doc.map(), Coord3::new(3, 3, 3), &defaults());
        doc.apply("Resize", tx).unwrap();
        let at = |x, y, z| {
            doc.map()
                .grid()
                .get(Coord3::new(x, y, z))
                .unwrap()
                .prefabs
                .clone()
        };
        let beach = tile(&["/turf/sand", "/area/beach"]);
        let open = tile(&["/turf/open", "/area/space"]);
        assert_eq!(at(3, 1, 1), beach);
        assert_eq!(at(1, 3, 1), beach);
        assert_eq!(at(3, 3, 2), open);
        assert_eq!(at(1, 1, 3), open);
        assert_eq!(at(1, 1, 1), tile(&["/turf/space", "/area/space"]));

        doc.undo();
        assert_eq!(doc.map().grid(), before.grid());
    }
}
