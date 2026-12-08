//! Types a map uses that the codebase doesn't have (renamed or deleted since the map was made),
//! and the edits that get rid of them: removing their atoms, or replacing their type.
//!
//! Like [`crate::bulk`], the edits only build a [`Transaction`].

use std::collections::BTreeMap;

use sleepydmm_env::Environment;
use sleepydmm_map::{AtomKind, GridMap, Transaction, TypeFilter, atom_kind};

use crate::bulk::{BulkError, delete_type, replace_type};
use crate::tile_edit::TileDefaults;

/// A type the map uses that isn't in the codebase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownType {
    pub path: String,
    /// How many atoms of it the map has.
    pub count: usize,
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum UnknownTypeError {
    #[error("`{0}` is not a type of the codebase")]
    NotAType(String),
    #[error(transparent)]
    Bulk(#[from] BulkError),
}

/// The map's types that `env` doesn't have, by path.
pub fn unknown_types(map: &GridMap, env: &Environment) -> Vec<UnknownType> {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for (_, tile) in map.grid().iter() {
        for prefab in &tile.prefabs {
            *counts.entry(&prefab.path).or_default() += 1;
        }
    }
    counts
        .into_iter()
        .filter(|(path, _)| env.find(path).is_none())
        .map(|(path, count)| UnknownType {
            path: path.to_owned(),
            count,
        })
        .collect()
}

/// Removes every atom of type `path` (not its subtypes). A turf or area removed gets the
/// codebase's default turf or area in its place.
pub fn remove_unknown(
    map: &GridMap,
    env: &Environment,
    path: &str,
) -> Result<Transaction, UnknownTypeError> {
    let defaults = TileDefaults::from_env(env);
    let replacement = match atom_kind(path) {
        AtomKind::Turf => Some(&defaults.turf),
        AtomKind::Area => Some(&defaults.area),
        AtomKind::Movable => None,
    };
    Ok(delete_type(map, &TypeFilter::exact(path), replacement)?)
}

/// Gives every atom of type `path` (not its subtypes) the type `to`, which must be in the
/// codebase and the same kind of atom. They keep their vars.
pub fn replace_unknown(
    map: &GridMap,
    env: &Environment,
    path: &str,
    to: &str,
) -> Result<Transaction, UnknownTypeError> {
    if env.find(to).is_none() {
        return Err(UnknownTypeError::NotAType(to.to_owned()));
    }
    Ok(replace_type(map, &TypeFilter::exact(path), to, true)?)
}
