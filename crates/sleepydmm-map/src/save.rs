use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{Hash, Hasher};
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

/// Chooses a key for every tile, keeping the diff against the source file small.
///
/// The rules follow StrongDMM's save and Aurora's mapmerge2 (see DESIGN.md, "Saving and keys"):
///
/// 1. A tile whose prefabs still match the source dictionary's entry for its key keeps that key.
///    Duplicate dictionary entries (same prefabs under two keys) are kept as they are.
/// 2. Otherwise, if its prefabs are already used under some key, or match any entry of the source
///    dictionary (even one no tile uses any more), it reuses that key. With duplicates, the lowest
///    key wins.
/// 3. Otherwise it claims its own (location's) original key if no one else has that key yet, so
///    editing the only tile that used a key changes only that key's dictionary entry.
/// 4. Otherwise it gets a new key, chosen from a hash of its prefabs ([`new_key_for`]). This
///    spreads new keys out like StrongDMM's random keys do, but is deterministic.
///
/// Keys no tile uses are dropped. The key length never shrinks below the source file's and grows
/// only when the keys of the current length run out. Each pass visits tiles in index order, so the
/// result is deterministic.
pub fn assign_keys(map: &GridMap) -> Result<KeyAssignment<'_>, MapError> {
    let tiles = map.grid().tiles();
    if let Some(i) = tiles.iter().position(|t| t.prefabs.is_empty()) {
        return Err(MapError::EmptyTile(map.grid().coord_of(i)));
    }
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

    // Pass 2: reuse a key that has (or had, in the source file) exactly these prefabs.
    let mut source_by_prefabs: HashMap<&[Prefab], TileKey> = HashMap::new();
    for (&key, prefabs) in &map.source_dictionary {
        if (key.0 as usize) < MAX_KEYS {
            // BTreeMap iterates keys in order, so the lowest key is kept.
            source_by_prefabs.entry(prefabs).or_insert(key);
        }
    }
    for (i, tile) in tiles.iter().enumerate() {
        if tile_keys[i].is_some() {
            continue;
        }
        let prefabs = tile.prefabs.as_slice();
        if let Some(&key) = by_prefabs.get(prefabs) {
            tile_keys[i] = Some(key);
        } else if let Some(&key) = source_by_prefabs.get(prefabs)
            && owner[key.0 as usize].is_none()
        {
            owner[key.0 as usize] = Some(prefabs);
            by_prefabs.insert(prefabs, key);
            tile_keys[i] = Some(key);
        }
    }

    // Pass 3: claim the tile's own original key if it is free.
    for (i, tile) in tiles.iter().enumerate() {
        if tile_keys[i].is_some() {
            continue;
        }
        let prefabs = tile.prefabs.as_slice();
        if let Some(&key) = by_prefabs.get(prefabs) {
            tile_keys[i] = Some(key);
        } else if let Some(key) = tile.key_suggestion
            && (key.0 as usize) < MAX_KEYS
            && owner[key.0 as usize].is_none()
        {
            owner[key.0 as usize] = Some(prefabs);
            by_prefabs.insert(prefabs, key);
            tile_keys[i] = Some(key);
        }
    }

    // Pass 4: new keys. First decide the key length, so new keys are picked from the right range.
    let mut new_contents: Vec<&[Prefab]> = Vec::new();
    {
        let mut seen: HashSet<&[Prefab]> = HashSet::new();
        for (i, tile) in tiles.iter().enumerate() {
            let prefabs = tile.prefabs.as_slice();
            if tile_keys[i].is_none() && !by_prefabs.contains_key(prefabs) && seen.insert(prefabs) {
                new_contents.push(prefabs);
            }
        }
    }
    let used = owner.iter().filter(|o| o.is_some()).count();
    let highest_used = owner
        .iter()
        .rposition(Option::is_some)
        .map(|k| TileKey(k as u16));
    let mut key_length = map
        .key_length
        .max(highest_used.map_or(1, key_length_for))
        .clamp(1, MAX_KEY_LENGTH);
    while key_capacity(key_length) < used + new_contents.len() {
        if key_length == MAX_KEY_LENGTH {
            return Err(MapError::OutOfKeys);
        }
        key_length += 1;
    }
    for prefabs in new_contents {
        let key = new_key_for(prefabs, key_length, |k| owner[k.0 as usize].is_some())
            .expect("capacity was checked above");
        owner[key.0 as usize] = Some(prefabs);
        by_prefabs.insert(prefabs, key);
    }
    for (i, tile) in tiles.iter().enumerate() {
        if tile_keys[i].is_none() {
            tile_keys[i] = Some(by_prefabs[tile.prefabs.as_slice()]);
        }
    }

    let dictionary: BTreeMap<TileKey, &[Prefab]> = owner
        .iter()
        .enumerate()
        .filter_map(|(k, p)| p.map(|p| (TileKey(k as u16), p)))
        .collect();

    Ok(KeyAssignment {
        key_length,
        dictionary,
        tile_keys: tile_keys
            .into_iter()
            .map(|k| k.expect("every tile gets a key"))
            .collect(),
    })
}

/// How many keys fit in `key_length` characters (BYOND's limit applies to 3-character keys).
fn key_capacity(key_length: u8) -> usize {
    52usize.pow(key_length as u32).min(MAX_KEYS)
}

/// Picks a key for new tile contents: a stable hash of the prefabs gives a starting key among
/// those that fit in `key_length` characters, then the next key that `taken` says is free.
///
/// Like StrongDMM's random keys, this scatters new keys over the dictionary, so two branches that
/// add different tiles rarely add the same key. Unlike random keys, the result is reproducible,
/// and two branches that add the same contents pick the same key.
///
/// Returns `None` if every key of that length is taken.
pub fn new_key_for(
    prefabs: &[Prefab],
    key_length: u8,
    taken: impl Fn(TileKey) -> bool,
) -> Option<TileKey> {
    let capacity = key_capacity(key_length);
    let start = (content_hash(prefabs) % capacity as u64) as usize;
    (0..capacity)
        .map(|offset| TileKey(((start + offset) % capacity) as u16))
        .find(|&key| !taken(key))
}

/// A hash of tile contents that is the same on every run (unlike `std`'s `RandomState`).
/// `Prefab`'s `Hash` sorts vars by name, so var order does not matter, as for equality.
fn content_hash(prefabs: &[Prefab]) -> u64 {
    let mut hasher = Fnv1a::default();
    prefabs.hash(&mut hasher);
    hasher.finish()
}

/// 64-bit FNV-1a.
struct Fnv1a(u64);

impl Default for Fnv1a {
    fn default() -> Self {
        Fnv1a(0xcbf2_9ce4_8422_2325)
    }
}

impl Hasher for Fnv1a {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= b as u64;
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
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
                    .grid()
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
