use std::collections::{BTreeMap, HashMap};
use std::io::{self, Write};
use std::path::Path;

use dmm_tools::dmm::Prefab;

use crate::{GridMap, MAX_KEY_LENGTH, MAX_KEYS, MapError, TileKey, format_value, key_length_for};

const TGM_HEADER: &str =
    "//MAP CONVERTED BY dmm2tgm.py THIS HEADER COMMENT PREVENTS RECONVERSION, DO NOT REMOVE";

/// The result of choosing a key for every tile before saving.
#[derive(Debug)]
pub struct KeyAssignment<'a> {
    pub key_length: u8,
    /// Key to prefabs, for every key used by at least one tile.
    pub dictionary: BTreeMap<TileKey, &'a [Prefab]>,
    /// The key of each tile, in `TileGrid` index order.
    pub tile_keys: Vec<TileKey>,
}

/// Chooses a key for every tile, keeping the diff against the source file small:
///
/// 1. A tile whose prefabs still match the source dictionary's entry for its key keeps that key.
///    Duplicate dictionary entries (same prefabs under two keys) are kept as they are.
/// 2. Otherwise the tile reuses a key that already has exactly its prefabs.
/// 3. Otherwise it claims its suggested key if no one else has that key yet
///    (e.g. tiles copied from another map).
/// 4. Otherwise it gets the lowest free key.
///
/// Keys no tile uses are dropped. The key length never shrinks below the source file's.
/// Tiles are visited in index order, so the result is deterministic.
pub fn assign_keys(map: &GridMap) -> Result<KeyAssignment<'_>, MapError> {
    let tiles = map.grid.tiles();
    let mut tile_keys: Vec<Option<TileKey>> = vec![None; tiles.len()];
    let mut owner: Vec<Option<&[Prefab]>> = vec![None; MAX_KEYS];
    let mut by_prefabs: HashMap<&[Prefab], TileKey> = HashMap::new();

    // Pass 1: unchanged tiles keep their keys.
    for (i, tile) in tiles.iter().enumerate() {
        let Some(key) = tile.key_suggestion else {
            continue;
        };
        if (key.0 as usize) < MAX_KEYS
            && map.source_dictionary.get(&key).map(Vec::as_slice) == Some(tile.prefabs.as_slice())
        {
            tile_keys[i] = Some(key);
            owner[key.0 as usize] = Some(&tile.prefabs);
            by_prefabs.entry(&tile.prefabs).or_insert(key);
        }
    }

    // Pass 2: everything else.
    let mut next_free = 0usize;
    for (i, tile) in tiles.iter().enumerate() {
        if tile_keys[i].is_some() {
            continue;
        }
        let prefabs = tile.prefabs.as_slice();
        let key = if let Some(&key) = by_prefabs.get(prefabs) {
            key
        } else {
            let key = match tile.key_suggestion {
                Some(key) if (key.0 as usize) < MAX_KEYS && owner[key.0 as usize].is_none() => key,
                _ => {
                    while next_free < MAX_KEYS && owner[next_free].is_some() {
                        next_free += 1;
                    }
                    if next_free == MAX_KEYS {
                        return Err(MapError::OutOfKeys);
                    }
                    TileKey(next_free as u16)
                }
            };
            owner[key.0 as usize] = Some(prefabs);
            by_prefabs.insert(prefabs, key);
            key
        };
        tile_keys[i] = Some(key);
    }

    let dictionary: BTreeMap<TileKey, &[Prefab]> = owner
        .iter()
        .enumerate()
        .filter_map(|(k, p)| p.map(|p| (TileKey(k as u16), p)))
        .collect();

    let needed = dictionary
        .keys()
        .next_back()
        .map_or(1, |&k| key_length_for(k));
    let key_length = needed.max(map.key_length).clamp(1, MAX_KEY_LENGTH);

    Ok(KeyAssignment {
        key_length,
        dictionary,
        tile_keys: tile_keys
            .into_iter()
            .map(|k| k.expect("every tile gets a key"))
            .collect(),
    })
}

/// Writes the map in TGM format. Port of SpacemanDMM's `save_tgm`, using our key length and line
/// ending. Var values use the source file's spelling when there is one, else [`format_value`].
pub fn write_tgm(map: &GridMap, keys: &KeyAssignment<'_>, w: &mut impl Write) -> io::Result<()> {
    let nl = map.line_ending.as_str();
    let len = keys.key_length;
    let mut f = io::BufWriter::new(w);

    write!(f, "{TGM_HEADER}{nl}")?;

    for (&key, prefabs) in &keys.dictionary {
        write!(f, "\"{}\" = ({nl}", key.display(len))?;
        for (i, prefab) in prefabs.iter().enumerate() {
            write!(f, "{}", prefab.path)?;
            if !prefab.vars.is_empty() {
                write!(f, "{{")?;
                for (j, (name, value)) in prefab.vars.iter().enumerate() {
                    match map.value_spellings.get(name, value) {
                        Some(raw) => write!(f, "{nl}\t{name} = {raw}")?,
                        None => write!(f, "{nl}\t{name} = {}", format_value(value))?,
                    }
                    if j + 1 != prefab.vars.len() {
                        write!(f, ";")?;
                    }
                }
                write!(f, "{nl}\t}}")?;
            }
            if i + 1 != prefabs.len() {
                write!(f, ",{nl}")?;
            }
        }
        write!(f, "){nl}")?;
    }

    let size = map.size();
    for z in 1..=size.z {
        write!(f, "{nl}")?;
        for x in 1..=size.x {
            write!(f, "({x},1,{z}) = {{\"{nl}")?;
            for y in (1..=size.y).rev() {
                let index = map
                    .grid
                    .index_of(dmm_tools::dmm::Coord3::new(x, y, z))
                    .expect("coordinate inside map");
                write!(f, "{}{nl}", keys.tile_keys[index].display(len))?;
            }
            write!(f, "\"}}{nl}")?;
        }
    }

    f.flush()
}

impl GridMap {
    /// The map as TGM text.
    pub fn to_tgm_string(&self) -> Result<String, MapError> {
        let keys = assign_keys(self)?;
        let mut out = Vec::new();
        write_tgm(self, &keys, &mut out).expect("writing to a Vec cannot fail");
        Ok(String::from_utf8(out).expect("TGM output is built from Rust strings"))
    }

    /// Saves the map in TGM format.
    pub fn save(&self, path: &Path) -> Result<(), MapError> {
        let text = self.to_tgm_string()?;
        std::fs::write(path, text).map_err(|e| MapError::io(path, e))
    }
}
