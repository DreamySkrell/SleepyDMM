//! Editing a map: every change is an [`Op`], grouped into a [`Transaction`] and applied with
//! [`GridMap::apply`], which returns the transaction that undoes it.
//!
//! There are few ops on purpose: [`Op::SetTile`] for anything that changes what is on a tile
//! (finer edits like adding a prefab or setting a var build a new prefab list and use it), and
//! [`Op::Resize`] / [`Op::SetGrid`] for the map as a whole. StrongDMM's undo works the same way,
//! with per-tile before/after contents.

use std::collections::HashSet;

use dmm_tools::dmm::{Coord3, Prefab};

use crate::{GridMap, Tile, TileGrid, atom_kind};

/// Largest number of tiles a map may have after a resize (16 million, far above any real map).
pub const MAX_TILES: i64 = 1 << 24;

/// One atomic change to a map.
#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    /// Replaces the prefabs on one tile. The tile keeps its original key: keys belong to the
    /// location, as in StrongDMM and mapmerge2.
    SetTile { coord: Coord3, prefabs: Vec<Prefab> },
    /// Changes the map size. Coordinates stay where they are: tiles inside both sizes keep their
    /// contents and keys, the map grows or shrinks at its top, right and last z-levels, and new
    /// tiles get `fill`.
    Resize { size: Coord3, fill: Vec<Prefab> },
    /// Replaces the whole grid, keys included. This is what undoes a resize.
    SetGrid(Box<TileGrid>),
}

/// A list of ops applied in order as one step, e.g. one undo step.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Transaction {
    pub ops: Vec<Op>,
}

impl Transaction {
    pub fn new() -> Transaction {
        Transaction::default()
    }

    pub fn push(&mut self, op: Op) {
        self.ops.push(op);
    }

    /// Adds an [`Op::SetTile`].
    pub fn set_tile(&mut self, coord: Coord3, prefabs: Vec<Prefab>) {
        self.push(Op::SetTile { coord, prefabs });
    }

    pub fn is_empty(&self) -> bool {
        self.ops.is_empty()
    }

    pub fn len(&self) -> usize {
        self.ops.len()
    }

    /// This transaction followed by `next`.
    pub fn then(mut self, next: Transaction) -> Transaction {
        self.ops.extend(next.ops);
        self
    }
}

impl FromIterator<Op> for Transaction {
    fn from_iter<I: IntoIterator<Item = Op>>(iter: I) -> Self {
        Transaction {
            ops: iter.into_iter().collect(),
        }
    }
}

/// What applying a transaction changed, for redrawing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Changes {
    /// Tiles whose contents changed, each once, in the order they were first changed.
    pub tiles: Vec<Coord3>,
    /// The map was resized or its whole grid replaced: treat every tile as changed.
    pub whole_map: bool,
}

impl Changes {
    pub fn is_empty(&self) -> bool {
        self.tiles.is_empty() && !self.whole_map
    }

    /// Adds the changes of a later transaction.
    pub fn merge(&mut self, other: Changes) {
        let mut seen: HashSet<Coord3> = self.tiles.iter().copied().collect();
        self.tiles
            .extend(other.tiles.into_iter().filter(|c| seen.insert(*c)));
        self.whole_map |= other.whole_map;
    }
}

/// The result of [`GridMap::apply`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Applied {
    /// Applying this undoes the transaction. Empty if nothing changed.
    pub inverse: Transaction,
    pub changes: Changes,
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum EditError {
    #[error("op {op}: {coord} is outside the map ({size})")]
    OutOfBounds {
        op: usize,
        coord: Coord3,
        size: Coord3,
    },
    #[error("op {op}: invalid map size {size}")]
    InvalidSize { op: usize, size: Coord3 },
    /// A tile would have no prefabs. Maps can't store that (SpacemanDMM reads `()` as one prefab
    /// with an empty path), and in game every tile has a turf and an area.
    #[error("op {op}: a tile would have no prefabs")]
    EmptyTile { op: usize },
    /// The map can't be edited just now; the text says why.
    #[error("{0}")]
    Locked(String),
}

impl GridMap {
    /// Applies a transaction and returns the transaction that undoes it.
    ///
    /// Every op is checked before any is applied, so on error the map is unchanged. Ops that
    /// change nothing (setting a tile to what it already has, resizing to the same size) are
    /// skipped and leave nothing in the inverse.
    pub fn apply(&mut self, transaction: Transaction) -> Result<Applied, EditError> {
        self.check(&transaction)?;

        let mut inverse = Vec::new();
        let mut tiles = Vec::new();
        let mut seen = HashSet::new();
        let mut whole_map = false;

        for op in transaction.ops {
            match op {
                Op::SetTile { coord, prefabs } => {
                    let tile = self.grid.get_mut(coord).expect("checked above");
                    if tile.prefabs == prefabs {
                        continue;
                    }
                    let old = std::mem::replace(&mut tile.prefabs, prefabs);
                    inverse.push(Op::SetTile {
                        coord,
                        prefabs: old,
                    });
                    if seen.insert(coord) {
                        tiles.push(coord);
                    }
                }
                Op::Resize { size, fill } => {
                    if size == self.grid.size() {
                        continue;
                    }
                    let resized = TileGrid::from_fn(size, |coord| {
                        self.grid
                            .get(coord)
                            .cloned()
                            .unwrap_or_else(|| Tile::new(fill.clone()))
                    });
                    let old = std::mem::replace(&mut self.grid, resized);
                    inverse.push(Op::SetGrid(Box::new(old)));
                    whole_map = true;
                }
                Op::SetGrid(grid) => {
                    if *grid == self.grid {
                        continue;
                    }
                    let old = std::mem::replace(&mut self.grid, *grid);
                    inverse.push(Op::SetGrid(Box::new(old)));
                    whole_map = true;
                }
            }
        }

        inverse.reverse();
        Ok(Applied {
            inverse: Transaction { ops: inverse },
            changes: Changes { tiles, whole_map },
        })
    }

    /// Checks every op against the map size it will see when applied.
    fn check(&self, transaction: &Transaction) -> Result<(), EditError> {
        let mut size = self.grid.size();
        for (op, item) in transaction.ops.iter().enumerate() {
            match item {
                Op::SetTile { coord, prefabs } => {
                    if prefabs.is_empty() {
                        return Err(EditError::EmptyTile { op });
                    }
                    let inside = (1..=size.x).contains(&coord.x)
                        && (1..=size.y).contains(&coord.y)
                        && (1..=size.z).contains(&coord.z);
                    if !inside {
                        return Err(EditError::OutOfBounds {
                            op,
                            coord: *coord,
                            size,
                        });
                    }
                }
                Op::Resize { size: new, fill } => {
                    let tiles = new.x as i64 * new.y as i64 * new.z as i64;
                    if new.x < 1 || new.y < 1 || new.z < 1 || tiles > MAX_TILES {
                        return Err(EditError::InvalidSize { op, size: *new });
                    }
                    let grows = new.x > size.x || new.y > size.y || new.z > size.z;
                    if grows && fill.is_empty() {
                        return Err(EditError::EmptyTile { op });
                    }
                    size = *new;
                }
                Op::SetGrid(grid) => {
                    if grid.tiles().iter().any(|t| t.prefabs.is_empty()) {
                        return Err(EditError::EmptyTile { op });
                    }
                    size = grid.size();
                }
            }
        }
        Ok(())
    }
}

/// Inserts `prefab` into a tile's prefab list at the end of its group, keeping the map order of
/// movables, then turfs, then areas. A new movable goes on top of the others.
pub fn insert_prefab(prefabs: &mut Vec<Prefab>, prefab: Prefab) {
    let kind = atom_kind(&prefab.path);
    let index = prefabs
        .iter()
        .position(|p| atom_kind(&p.path) > kind)
        .unwrap_or(prefabs.len());
    prefabs.insert(index, prefab);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TileKey;

    fn prefabs(paths: &[&str]) -> Vec<Prefab> {
        paths.iter().map(|&p| Prefab::from_path(p)).collect()
    }

    fn map() -> GridMap {
        let mut map = GridMap::new(
            Coord3::new(3, 3, 2),
            prefabs(&["/turf/floor", "/area/hall"]),
        );
        for (i, tile) in map.grid.tiles_mut().iter_mut().enumerate() {
            tile.key_suggestion = Some(TileKey(i as u16));
        }
        map
    }

    /// Applies `tx`, then its inverse, and checks the map is back where it started, and that the
    /// inverse of the inverse redoes the change.
    fn assert_undo_restores(map: &mut GridMap, tx: Transaction) -> Applied {
        let before = map.grid.clone();
        let applied = map.apply(tx).unwrap();
        let after = map.grid.clone();
        let undone = map.apply(applied.inverse.clone()).unwrap();
        assert_eq!(map.grid, before, "undo restores the map");
        map.apply(undone.inverse).unwrap();
        assert_eq!(map.grid, after, "redo restores the edit");
        map.apply(applied.inverse.clone()).unwrap();
        applied
    }

    #[test]
    fn set_tile_changes_prefabs_and_keeps_key() {
        let mut map = map();
        let coord = Coord3::new(2, 3, 1);
        let mut tx = Transaction::new();
        tx.set_tile(coord, prefabs(&["/obj/a", "/turf/floor", "/area/hall"]));
        let applied = map.apply(tx).unwrap();
        let tile = map.grid().get(coord).unwrap();
        assert_eq!(tile.prefabs[0].path, "/obj/a");
        assert_eq!(tile.key_suggestion, Some(TileKey(7)));
        assert_eq!(applied.changes.tiles, vec![coord]);
        assert!(!applied.changes.whole_map);
    }

    #[test]
    fn set_tile_undo_restores() {
        let mut map = map();
        let mut tx = Transaction::new();
        tx.set_tile(Coord3::new(1, 1, 1), prefabs(&["/turf/wall", "/area/hall"]));
        tx.set_tile(
            Coord3::new(3, 2, 2),
            prefabs(&["/turf/space", "/area/space"]),
        );
        let applied = assert_undo_restores(&mut map, tx);
        assert_eq!(applied.inverse.len(), 2);
    }

    #[test]
    fn same_tile_set_twice_undoes_to_the_original() {
        let mut map = map();
        let coord = Coord3::new(1, 1, 1);
        let mut tx = Transaction::new();
        tx.set_tile(coord, prefabs(&["/turf/a"]));
        tx.set_tile(coord, prefabs(&["/turf/b"]));
        let applied = assert_undo_restores(&mut map, tx);
        assert_eq!(applied.changes.tiles, vec![coord]);
    }

    #[test]
    fn no_op_edits_leave_an_empty_inverse() {
        let mut map = map();
        let mut tx = Transaction::new();
        tx.set_tile(
            Coord3::new(1, 1, 1),
            prefabs(&["/turf/floor", "/area/hall"]),
        );
        tx.push(Op::Resize {
            size: map.size(),
            fill: prefabs(&["/turf/space"]),
        });
        let applied = map.apply(tx).unwrap();
        assert!(applied.inverse.is_empty());
        assert!(applied.changes.is_empty());
    }

    #[test]
    fn out_of_bounds_fails_without_changing_anything() {
        let mut map = map();
        let before = map.grid.clone();
        let mut tx = Transaction::new();
        tx.set_tile(Coord3::new(1, 1, 1), prefabs(&["/turf/wall"]));
        tx.set_tile(Coord3::new(4, 1, 1), prefabs(&["/turf/wall"]));
        let err = map.apply(tx).unwrap_err();
        assert!(matches!(err, EditError::OutOfBounds { op: 1, .. }));
        assert_eq!(map.grid, before);
    }

    #[test]
    fn resize_grows_keeping_tiles_and_keys() {
        let mut map = map();
        let fill = prefabs(&["/turf/space", "/area/space"]);
        let tx = Transaction::from_iter([Op::Resize {
            size: Coord3::new(4, 5, 3),
            fill: fill.clone(),
        }]);
        let applied = assert_undo_restores(&mut map, tx.clone());
        assert!(applied.changes.whole_map);

        map.apply(tx).unwrap();
        assert_eq!(map.size(), Coord3::new(4, 5, 3));
        let kept = map.grid().get(Coord3::new(3, 3, 2)).unwrap();
        assert_eq!(kept.key_suggestion, Some(TileKey(17)));
        assert_eq!(kept.prefabs[0].path, "/turf/floor");
        let new = map.grid().get(Coord3::new(4, 5, 3)).unwrap();
        assert_eq!(new.prefabs, fill);
        assert_eq!(new.key_suggestion, None);
    }

    #[test]
    fn resize_shrinks_and_undo_brings_tiles_back() {
        let mut map = map();
        let mut tx = Transaction::new();
        tx.set_tile(Coord3::new(3, 3, 2), prefabs(&["/obj/far"]));
        map.apply(tx).unwrap();
        let shrink = Transaction::from_iter([Op::Resize {
            size: Coord3::new(2, 2, 1),
            fill: vec![],
        }]);
        assert_undo_restores(&mut map, shrink);
        assert_eq!(
            map.grid().get(Coord3::new(3, 3, 2)).unwrap().prefabs,
            prefabs(&["/obj/far"])
        );
    }

    #[test]
    fn ops_after_a_resize_are_checked_against_the_new_size() {
        let mut map = map();
        let mut tx = Transaction::from_iter([Op::Resize {
            size: Coord3::new(5, 5, 2),
            fill: prefabs(&["/turf/space"]),
        }]);
        tx.set_tile(Coord3::new(5, 5, 2), prefabs(&["/turf/a"]));
        assert_undo_restores(&mut map, tx);

        let mut tx = Transaction::from_iter([Op::Resize {
            size: Coord3::new(1, 1, 1),
            fill: vec![],
        }]);
        tx.set_tile(Coord3::new(2, 1, 1), prefabs(&["/turf/a"]));
        assert!(matches!(
            map.apply(tx),
            Err(EditError::OutOfBounds { op: 1, .. })
        ));
    }

    #[test]
    fn invalid_sizes_are_rejected() {
        let mut map = map();
        for size in [Coord3::new(0, 1, 1), Coord3::new(5000, 5000, 5)] {
            let fill = prefabs(&["/turf/space"]);
            let tx = Transaction::from_iter([Op::Resize { size, fill }]);
            assert!(matches!(map.apply(tx), Err(EditError::InvalidSize { .. })));
        }
    }

    #[test]
    fn empty_tiles_are_rejected() {
        let mut map = map();
        let mut tx = Transaction::new();
        tx.set_tile(Coord3::new(1, 1, 1), vec![]);
        assert_eq!(map.apply(tx), Err(EditError::EmptyTile { op: 0 }));

        let grow = Op::Resize {
            size: Coord3::new(4, 3, 2),
            fill: vec![],
        };
        assert_eq!(
            map.apply(Transaction::from_iter([grow])),
            Err(EditError::EmptyTile { op: 0 })
        );
        // Shrinking needs no fill.
        let shrink = Op::Resize {
            size: Coord3::new(2, 3, 2),
            fill: vec![],
        };
        assert!(map.apply(Transaction::from_iter([shrink])).is_ok());

        let empty = TileGrid::new(Coord3::new(1, 1, 1), Tile::default());
        let set = Op::SetGrid(Box::new(empty));
        assert_eq!(
            map.apply(Transaction::from_iter([set])),
            Err(EditError::EmptyTile { op: 0 })
        );
    }

    #[test]
    fn set_grid_undo_restores() {
        let mut map = map();
        let grid = TileGrid::new(Coord3::new(1, 2, 1), Tile::new(prefabs(&["/turf/x"])));
        let tx = Transaction::from_iter([Op::SetGrid(Box::new(grid.clone()))]);
        assert_undo_restores(&mut map, tx.clone());
        map.apply(tx).unwrap();
        assert_eq!(map.grid, grid);
    }

    #[test]
    fn changes_merge_without_duplicates() {
        let a = Coord3::new(1, 1, 1);
        let b = Coord3::new(2, 1, 1);
        let mut changes = Changes {
            tiles: vec![a],
            whole_map: false,
        };
        changes.merge(Changes {
            tiles: vec![b, a],
            whole_map: true,
        });
        assert_eq!(changes.tiles, vec![a, b]);
        assert!(changes.whole_map);
    }

    #[test]
    fn insert_prefab_keeps_map_order() {
        let mut list = prefabs(&["/obj/a", "/turf/floor", "/area/hall"]);
        insert_prefab(&mut list, Prefab::from_path("/obj/b"));
        insert_prefab(&mut list, Prefab::from_path("/area/other"));
        insert_prefab(&mut list, Prefab::from_path("/turf/plating"));
        let paths: Vec<_> = list.iter().map(|p| p.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "/obj/a",
                "/obj/b",
                "/turf/floor",
                "/turf/plating",
                "/area/hall",
                "/area/other"
            ]
        );
        let mut empty = Vec::new();
        insert_prefab(&mut empty, Prefab::from_path("/obj/a"));
        assert_eq!(empty.len(), 1);
    }
}
