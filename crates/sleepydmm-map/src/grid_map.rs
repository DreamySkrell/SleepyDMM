use std::collections::BTreeMap;

use dmm_tools::dmm::{Coord3, Prefab};

use crate::{Tile, TileGrid, TileKey, ValueSpellings};

/// Line ending style of a map file. Kept on save so the whole file doesn't show as changed.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum LineEnding {
    #[default]
    Lf,
    CrLf,
}

impl LineEnding {
    pub fn as_str(self) -> &'static str {
        match self {
            LineEnding::Lf => "\n",
            LineEnding::CrLf => "\r\n",
        }
    }
}

/// A map as a grid of tiles, plus what is needed to save it with a minimal diff.
///
/// Unlike SpacemanDMM's `dmm::Map` (a key dictionary plus a grid of keys), each tile holds its
/// prefabs directly, so tiles can be edited independently.
///
/// The grid can only be changed by applying a [`Transaction`](crate::Transaction) with
/// [`GridMap::apply`], so every edit can be undone.
#[derive(Clone, Debug)]
pub struct GridMap {
    pub(crate) grid: TileGrid,
    /// Key length of the source file. Saving never shrinks it, because shrinking rewrites every
    /// key in the file.
    pub key_length: u8,
    /// The dictionary of the source file. Saving keeps a tile's key if its prefabs still match
    /// this dictionary's entry for that key.
    pub source_dictionary: BTreeMap<TileKey, Vec<Prefab>>,
    pub line_ending: LineEnding,
    /// How var values were written in the source file, so unchanged values are saved the same way.
    pub value_spellings: ValueSpellings,
}

impl GridMap {
    /// A new map of the given size where every tile has `prefabs`.
    pub fn new(size: Coord3, prefabs: Vec<Prefab>) -> GridMap {
        GridMap::from_grid(TileGrid::new(size, Tile::new(prefabs)))
    }

    /// A map with the given tiles and no source file.
    pub fn from_grid(grid: TileGrid) -> GridMap {
        GridMap {
            grid,
            key_length: 1,
            source_dictionary: BTreeMap::new(),
            line_ending: LineEnding::Lf,
            value_spellings: ValueSpellings::default(),
        }
    }

    pub fn grid(&self) -> &TileGrid {
        &self.grid
    }

    pub fn size(&self) -> Coord3 {
        self.grid.size()
    }
}
