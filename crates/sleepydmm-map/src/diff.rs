use dmm_tools::dmm::Coord3;

use crate::GridMap;

/// Tile-by-tile difference between two maps. Keys are ignored; only prefabs matter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TileDiff {
    pub size_before: Coord3,
    pub size_after: Coord3,
    /// Coordinates (within both maps) whose prefab lists differ, in index order of `before`.
    pub changed: Vec<Coord3>,
}

impl TileDiff {
    /// True if the maps have the same size and every tile has the same prefabs.
    pub fn is_empty(&self) -> bool {
        self.size_before == self.size_after && self.changed.is_empty()
    }
}

/// Compares two maps tile by tile over the area they share.
///
/// Prefabs compare by path and vars; var order is ignored, prefab order is not.
pub fn diff_tiles(before: &GridMap, after: &GridMap) -> TileDiff {
    let changed = before
        .grid
        .iter()
        .filter(|(coord, tile)| {
            after
                .grid
                .get(*coord)
                .is_some_and(|other| other.prefabs != tile.prefabs)
        })
        .map(|(coord, _)| coord)
        .collect();
    TileDiff {
        size_before: before.size(),
        size_after: after.size(),
        changed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Prefab;

    #[test]
    fn detects_changed_tiles_and_ignores_keys() {
        let size = Coord3::new(2, 2, 1);
        let a = GridMap::new(size, vec![Prefab::from_path("/turf/a")]);
        let mut b = a.clone();
        b.grid.get_mut(Coord3::new(1, 1, 1)).unwrap().key_suggestion = Some(crate::TileKey(9));
        assert!(diff_tiles(&a, &b).is_empty());

        b.grid.get_mut(Coord3::new(2, 1, 1)).unwrap().prefabs = vec![Prefab::from_path("/turf/b")];
        let diff = diff_tiles(&a, &b);
        assert_eq!(diff.changed, vec![Coord3::new(2, 1, 1)]);
        assert!(!diff.is_empty());
    }

    #[test]
    fn size_change_is_not_empty() {
        let a = GridMap::new(Coord3::new(2, 2, 1), vec![]);
        let b = GridMap::new(Coord3::new(3, 2, 1), vec![]);
        let diff = diff_tiles(&a, &b);
        assert!(diff.changed.is_empty());
        assert!(!diff.is_empty());
    }
}
