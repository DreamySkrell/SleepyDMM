use std::collections::BTreeMap;
use std::path::Path;

use dmm_tools::dmm::{self, Coord3};

use crate::{GridMap, LineEnding, MapError, Tile, TileGrid, TileKey, ValueSpellings};

impl GridMap {
    /// Loads a `.dmm` file (TGM or classic DMM format).
    pub fn from_file(path: &Path) -> Result<GridMap, MapError> {
        let dict_map = dmm::Map::from_file(path).map_err(|e| MapError::Parse {
            path: path.to_owned(),
            message: e.to_string(),
        })?;
        let bytes = std::fs::read(path).map_err(|e| MapError::io(path, e))?;
        let text = String::from_utf8_lossy(&bytes);

        let mut map = GridMap::from_dict_map(&dict_map);
        map.line_ending = detect_line_ending(&text);
        if text.starts_with("//MAP CONVERTED BY dmm2tgm.py") {
            map.value_spellings = ValueSpellings::scan_tgm(&text);
        }
        Ok(map)
    }

    /// Converts a SpacemanDMM map. Each tile remembers its key.
    pub fn from_dict_map(dict_map: &dmm::Map) -> GridMap {
        let (x, y, z) = dict_map.dim_xyz();
        let size = Coord3::new(x as i32, y as i32, z as i32);
        let mut grid = TileGrid::new(size, Tile::default());

        for index in 0..grid.len() {
            let coord = grid.coord_of(index);
            let key = dict_map[coord];
            grid.tiles_mut()[index] = Tile {
                key_suggestion: Some(TileKey::from_dmm(key)),
                prefabs: dict_map.dictionary[&key].clone(),
            };
        }

        let source_dictionary: BTreeMap<_, _> = dict_map
            .dictionary
            .iter()
            .map(|(&key, prefabs)| (TileKey::from_dmm(key), prefabs.clone()))
            .collect();

        GridMap {
            grid,
            key_length: dict_map.key_length(),
            source_dictionary,
            line_ending: LineEnding::Lf,
            value_spellings: ValueSpellings::default(),
        }
    }
}

/// Looks at the first line break of the file.
fn detect_line_ending(text: &str) -> LineEnding {
    match text.find('\n') {
        Some(i) if text[..i].ends_with('\r') => LineEnding::CrLf,
        _ => LineEnding::Lf,
    }
}
