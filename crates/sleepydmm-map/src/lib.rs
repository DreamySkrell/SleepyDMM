//! SleepyDMM map model.
//!
//! A map is held as a [`GridMap`]: a grid of [`Tile`]s, each with its list of prefabs and the
//! dictionary key it had when the map was loaded. Saving assigns keys so that unchanged tiles keep
//! their keys and the diff stays small (see `DESIGN.md`, "Saving and keys").
//!
//! Parsing is done by SpacemanDMM (`dmm-tools`). Writing is a port of its TGM writer that keeps the
//! original key length, line endings and value spellings, and avoids SpacemanDMM's value
//! formatting bugs (see [`format_value`]).

mod diff;
mod edit;
mod error;
mod grid_map;
mod key;
mod load;
mod path;
pub mod roundtrip;
mod save;
mod tile;
mod values;

pub use diff::{
    MapDiff, PrefabChange, Presence, TileChange, TileDiff, diff_maps, diff_tiles, format_prefab,
};
pub use edit::{Applied, Changes, EditError, MAX_TILES, Op, Transaction, insert_prefab};
pub use error::MapError;
pub use grid_map::{GridMap, LineEnding};
pub use key::{MAX_KEY_LENGTH, MAX_KEYS, TileKey, key_length_for};
pub use path::{AtomKind, TypeFilter, atom_kind, is_subtype};
pub use save::{KeyAssignment, assign_keys, new_key_for, write_tgm};
pub use tile::{Tile, TileGrid};
pub use values::{ParseValueError, ValueSpellings, format_value, parse_prefabs, parse_value};

pub use dmm_tools::dmm::{Coord3, Prefab};
pub use dreammaker::constants::Constant;
