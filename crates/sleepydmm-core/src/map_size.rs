//! New maps and resizing, as StrongDMM's "Create Map" and map size settings. New tiles get the
//! default turf and area (`/world`'s, as everywhere else in the editor).

use sleepydmm_map::{Coord3, EditError, GridMap, Op, Transaction};

use crate::tile_edit::TileDefaults;

/// The contents of a new tile: the default turf and area, in map order.
fn fill(defaults: &TileDefaults) -> Vec<sleepydmm_map::Prefab> {
    vec![defaults.turf.clone(), defaults.area.clone()]
}

/// Resizes the map to `size`. Coordinates stay put: the map grows or shrinks at the top, the
/// right and the last z-levels, and new tiles get the default turf and area.
pub fn resize(size: Coord3, defaults: &TileDefaults) -> Transaction {
    let mut tx = Transaction::new();
    tx.push(Op::Resize {
        size,
        fill: fill(defaults),
    });
    tx
}

/// A new map of `size` with the default turf and area on every tile. Fails if the size is too
/// small (under 1) or too big.
pub fn new_map(size: Coord3, defaults: &TileDefaults) -> Result<GridMap, EditError> {
    let mut map = GridMap::new(Coord3::new(1, 1, 1), fill(defaults));
    map.apply(resize(size, defaults))?;
    Ok(map)
}

#[cfg(test)]
mod tests {
    use sleepydmm_map::Prefab;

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

        let changes = doc
            .apply("Resize", resize(Coord3::new(5, 4, 2), &defaults()))
            .unwrap();
        assert!(changes.whole_map);
        assert_eq!(doc.map().size(), Coord3::new(5, 4, 2));
        assert_eq!(
            doc.map().grid().get(Coord3::new(2, 2, 1)).unwrap().prefabs,
            marked
        );
        let new_tile = &doc.map().grid().get(Coord3::new(5, 4, 2)).unwrap().prefabs;
        assert_eq!(new_tile[0].path, "/turf/space");

        doc.apply("Resize", resize(Coord3::new(2, 2, 1), &defaults()))
            .unwrap();
        assert_eq!(doc.map().size(), Coord3::new(2, 2, 1));
        assert_eq!(
            doc.map().grid().get(Coord3::new(2, 2, 1)).unwrap().prefabs,
            marked
        );

        // Too small: an error, and nothing changes.
        assert!(
            doc.apply("Resize", resize(Coord3::new(0, 2, 1), &defaults()))
                .is_err()
        );
        assert_eq!(doc.map().size(), Coord3::new(2, 2, 1));

        doc.undo();
        doc.undo();
        assert_eq!(doc.map().grid(), marked_map.grid());
        doc.undo();
        assert_eq!(doc.map().grid(), before.grid());
    }
}
