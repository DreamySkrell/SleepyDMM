use std::collections::BTreeMap;
use std::path::Path;

use dmm_tools::dmm::{self, Coord3};

use crate::{GridMap, LineEnding, MapError, Tile, TileGrid, TileKey, ValueSpellings};

impl GridMap {
    /// Loads a `.dmm` file (TGM or classic DMM format).
    pub fn from_file(path: &Path) -> Result<GridMap, MapError> {
        let broken = |message: String| MapError::Parse {
            path: path.to_owned(),
            message,
        };
        let dict_map = dmm::Map::from_file(path).map_err(|e| broken(e.to_string()))?;
        // The parser lets some broken files through: cut short, say.
        check(&dict_map).map_err(|message| broken(message.to_owned()))?;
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

/// That the parsed map has tiles, each with a dictionary entry.
fn check(map: &dmm::Map) -> Result<(), &'static str> {
    let (x, y, z) = map.dim_xyz();
    if x == 0 || y == 0 || z == 0 {
        return Err("it has no tiles");
    }
    for z in 1..=z as i32 {
        for y in 1..=y as i32 {
            for x in 1..=x as i32 {
                if !map.dictionary.contains_key(&map[Coord3::new(x, y, z)]) {
                    return Err("a tile uses a key the dictionary lacks");
                }
            }
        }
    }
    Ok(())
}

/// Looks at the first line break of the file.
fn detect_line_ending(text: &str) -> LineEnding {
    match text.find('\n') {
        Some(i) if text[..i].ends_with('\r') => LineEnding::CrLf,
        _ => LineEnding::Lf,
    }
}
