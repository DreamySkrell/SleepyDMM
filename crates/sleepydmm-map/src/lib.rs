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
mod error;
mod grid_map;
mod key;
mod load;
pub mod roundtrip;
mod save;
mod tile;
mod values;

pub use diff::{TileDiff, diff_tiles};
pub use error::MapError;
pub use grid_map::{GridMap, LineEnding};
pub use key::{MAX_KEY_LENGTH, MAX_KEYS, TileKey, key_length_for};
pub use save::{KeyAssignment, assign_keys, write_tgm};
pub use tile::{Tile, TileGrid};
pub use values::{ValueSpellings, format_value};

pub use dmm_tools::dmm::{Coord3, Prefab};
pub use dreammaker::constants::Constant;
