//! Tiles and the tile grid.
//!
//! Adapted from Aurora's mapmanip (`Aurora.3/rust/bapi/src/mapmanip/core/mod.rs`),
//! by the same author.

use dmm_tools::dmm::{Coord3, Prefab};

use crate::{AtomKind, TileKey, atom_kind};

/// One tile of a map: the prefabs on it, and the key it had in the file it came from.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tile {
    /// The key this tile had when loaded. Saving keeps it when it can, so unchanged tiles keep
    /// their keys. `None` for tiles that never had one.
    pub key_suggestion: Option<TileKey>,
    /// The prefabs on the tile, in map order (usually objs and mobs, then the turf, then the area).
    pub prefabs: Vec<Prefab>,
}

impl Tile {
    pub fn new(prefabs: Vec<Prefab>) -> Tile {
        Tile {
            key_suggestion: None,
            prefabs,
        }
    }

    /// The first `/area` on the tile.
    pub fn get_area(&self) -> Option<&Prefab> {
        self.prefabs
            .iter()
            .find(|p| atom_kind(&p.path) == AtomKind::Area)
    }

    /// Removes and returns the first `/area` on the tile; any other areas are removed too.
    pub fn remove_area(&mut self) -> Option<Prefab> {
        let area = self.get_area().cloned();
        if area.is_some() {
            self.prefabs
                .retain(|p| atom_kind(&p.path) != AtomKind::Area);
        }
        area
    }

    /// The first `/turf` on the tile.
    pub fn get_turf(&self) -> Option<&Prefab> {
        self.prefabs
            .iter()
            .find(|p| atom_kind(&p.path) == AtomKind::Turf)
    }

    /// Removes and returns the first `/turf` on the tile; any other turfs are removed too.
    pub fn remove_turf(&mut self) -> Option<Prefab> {
        let turf = self.get_turf().cloned();
        if turf.is_some() {
            self.prefabs
                .retain(|p| atom_kind(&p.path) != AtomKind::Turf);
        }
        turf
    }
}

/// A flat grid of tiles addressed by 1-based `Coord3`, matching in-game and StrongDMM coordinates.
///
/// Outside this crate a grid can be built but not changed; a map's grid changes only through
/// [`GridMap::apply`](crate::GridMap::apply).
#[derive(Clone, Debug, PartialEq)]
pub struct TileGrid {
    size: Coord3,
    tiles: Vec<Tile>,
}

impl TileGrid {
    /// A grid of the given size filled with copies of `tile`.
    pub fn new(size: Coord3, tile: Tile) -> TileGrid {
        assert!(
            size.x > 0 && size.y > 0 && size.z > 0,
            "invalid map size {size}"
        );
        let len = (size.x * size.y * size.z) as usize;
        TileGrid {
            size,
            tiles: vec![tile; len],
        }
    }

    /// A grid of the given size with `tile(coord)` at each coordinate.
    pub fn from_fn(size: Coord3, mut tile: impl FnMut(Coord3) -> Tile) -> TileGrid {
        let mut grid = TileGrid::new(size, Tile::default());
        for (i, slot) in grid.tiles.iter_mut().enumerate() {
            *slot = tile(coord_at(size, i));
        }
        grid
    }

    /// The map size: x and y dimensions and the number of z-levels.
    pub fn size(&self) -> Coord3 {
        self.size
    }

    pub fn len(&self) -> usize {
        self.tiles.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tiles.is_empty()
    }

    pub fn contains(&self, coord: Coord3) -> bool {
        (1..=self.size.x).contains(&coord.x)
            && (1..=self.size.y).contains(&coord.y)
            && (1..=self.size.z).contains(&coord.z)
    }

    /// Index into the flat tile list. x varies fastest, then y (from the bottom), then z.
    pub fn index_of(&self, coord: Coord3) -> Option<usize> {
        if !self.contains(coord) {
            return None;
        }
        let (x, y, z) = (coord.x - 1, coord.y - 1, coord.z - 1);
        Some((x + y * self.size.x + z * self.size.x * self.size.y) as usize)
    }

    pub fn coord_of(&self, index: usize) -> Coord3 {
        coord_at(self.size, index)
    }

    pub fn get(&self, coord: Coord3) -> Option<&Tile> {
        self.index_of(coord).map(|i| &self.tiles[i])
    }

    pub(crate) fn get_mut(&mut self, coord: Coord3) -> Option<&mut Tile> {
        self.index_of(coord).map(|i| &mut self.tiles[i])
    }

    /// All tiles with their coordinates, in index order.
    pub fn iter(&self) -> impl Iterator<Item = (Coord3, &Tile)> {
        self.tiles
            .iter()
            .enumerate()
            .map(|(i, t)| (self.coord_of(i), t))
    }

    /// All tiles in index order.
    pub fn tiles(&self) -> &[Tile] {
        &self.tiles
    }

    pub(crate) fn tiles_mut(&mut self) -> &mut [Tile] {
        &mut self.tiles
    }
}

fn coord_at(size: Coord3, index: usize) -> Coord3 {
    let index = index as i32;
    Coord3::new(
        index % size.x + 1,
        (index / size.x) % size.y + 1,
        index / (size.x * size.y) + 1,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid() -> TileGrid {
        TileGrid::new(Coord3::new(3, 4, 2), Tile::default())
    }

    #[test]
    fn index_and_coord_round_trip() {
        let grid = grid();
        for i in 0..grid.len() {
            assert_eq!(grid.index_of(grid.coord_of(i)), Some(i));
        }
        assert_eq!(grid.coord_of(0), Coord3::new(1, 1, 1));
        assert_eq!(grid.coord_of(grid.len() - 1), Coord3::new(3, 4, 2));
    }

    #[test]
    fn out_of_bounds_is_none_not_wrapped() {
        let grid = grid();
        assert_eq!(grid.index_of(Coord3::new(4, 1, 1)), None);
        assert_eq!(grid.index_of(Coord3::new(0, 1, 1)), None);
        assert_eq!(grid.index_of(Coord3::new(1, 5, 1)), None);
        assert_eq!(grid.index_of(Coord3::new(1, 1, 3)), None);
        assert!(grid.get(Coord3::new(4, 1, 1)).is_none());
    }

    #[test]
    fn from_fn_puts_each_tile_at_its_coordinate() {
        let grid = TileGrid::from_fn(Coord3::new(2, 3, 2), |c| {
            Tile::new(vec![Prefab::from_path(format!(
                "/obj/t{}{}{}",
                c.x, c.y, c.z
            ))])
        });
        for (coord, tile) in grid.iter() {
            let expected = format!("/obj/t{}{}{}", coord.x, coord.y, coord.z);
            assert_eq!(tile.prefabs[0].path, expected);
        }
    }

    #[test]
    fn area_and_turf_helpers() {
        let mut tile = Tile::new(vec![
            Prefab::from_path("/obj/item"),
            Prefab::from_path("/turf/floor"),
            Prefab::from_path("/area/hall"),
        ]);
        assert_eq!(tile.get_turf().unwrap().path, "/turf/floor");
        assert_eq!(tile.remove_area().unwrap().path, "/area/hall");
        assert!(tile.get_area().is_none());
        assert_eq!(tile.remove_turf().unwrap().path, "/turf/floor");
        assert_eq!(tile.prefabs.len(), 1);
    }
}
