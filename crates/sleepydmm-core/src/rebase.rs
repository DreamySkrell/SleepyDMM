//! Replace Base Type: swaps the base of a set of types, keeping their subpaths, so that
//! `/obj/corner/green` and `/obj/corner/green/full` become `/obj/corner/blue` and
//! `/obj/corner/blue/full`. Vars set on the map stay.

use std::collections::BTreeMap;

use sleepydmm_env::Environment;
use sleepydmm_map::{AtomKind, Coord3, GridMap, Prefab, Transaction, atom_kind, is_subtype};

use crate::selection::Selection;

/// The new bases that can stand in for one.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Candidates {
    /// Their paths: the old base's siblings first, then the rest, each part sorted.
    pub paths: Vec<String>,
    /// How many of them are siblings.
    pub siblings: usize,
}

/// The types at or under `base` on the map (on the tiles of `within`, if given), sorted by path,
/// each with its number of atoms.
pub fn types_under(map: &GridMap, base: &str, within: Option<&Selection>) -> Vec<(String, usize)> {
    let mut types: BTreeMap<&str, usize> = BTreeMap::new();
    for (_, prefabs) in tiles(map, within) {
        for prefab in prefabs.iter().filter(|p| is_subtype(&p.path, base)) {
            *types.entry(&prefab.path).or_default() += 1;
        }
    }
    types
        .into_iter()
        .map(|(path, count)| (path.to_owned(), count))
        .collect()
}

/// The types that can replace `base` for the `types` at or under it: other types under which each
/// of the same subpaths exists, as an atom of the same kind (movable, turf or area). None if
/// there are no types.
pub fn candidates<'a>(
    env: &Environment,
    base: &str,
    types: impl IntoIterator<Item = &'a str>,
) -> Candidates {
    let wanted: Vec<(&str, AtomKind)> = types
        .into_iter()
        .filter_map(|path| Some((path.strip_prefix(base)?, atom_kind(path))))
        .collect();
    if wanted.is_empty() {
        return Candidates::default();
    }
    let parent_of = |path: &str| path.rsplit_once('/').map(|(parent, _)| parent.to_owned());
    let base_parent = parent_of(base);
    let mut siblings = Vec::new();
    let mut others = Vec::new();
    let mut new = String::new();
    for id in env.types() {
        let path = env.path(id);
        if path.is_empty() || path == base {
            continue;
        }
        let fits = wanted.iter().all(|&(subpath, kind)| {
            new.clear();
            new.push_str(path);
            new.push_str(subpath);
            is_atom(&new)
                && atom_kind(&new) == kind
                && env.find(&new).is_some()
                && !env.is_abstract(&new)
        });
        if !fits {
            continue;
        }
        if parent_of(path) == base_parent {
            siblings.push(path.to_owned());
        } else {
            others.push(path.to_owned());
        }
    }
    siblings.sort();
    others.sort();
    let count = siblings.len();
    siblings.append(&mut others);
    Candidates {
        paths: siblings,
        siblings: count,
    }
}

/// `path`, which is at or under `base`, moved to be at or under `new_base`.
pub fn rebased(path: &str, base: &str, new_base: &str) -> Option<String> {
    is_subtype(path, base).then(|| format!("{new_base}{}", &path[base.len()..]))
}

/// Moves every atom at or under `base` (on the tiles of `within`, if given) to the same subpath of
/// `new_base`, keeping its vars and its place on the tile. `new_base` should come from
/// [`candidates`], which keeps each atom's kind.
pub fn replace_base(
    map: &GridMap,
    base: &str,
    new_base: &str,
    within: Option<&Selection>,
) -> Transaction {
    let mut tx = Transaction::new();
    for (coord, prefabs) in tiles(map, within) {
        if !prefabs.iter().any(|p| is_subtype(&p.path, base)) {
            continue;
        }
        let new: Vec<Prefab> = prefabs
            .iter()
            .map(|prefab| {
                let mut prefab = prefab.clone();
                if let Some(path) = rebased(&prefab.path, base, new_base) {
                    prefab.path = path;
                }
                prefab
            })
            .collect();
        if new != prefabs {
            tx.set_tile(coord, new);
        }
    }
    tx
}

fn tiles<'a>(
    map: &'a GridMap,
    within: Option<&'a Selection>,
) -> impl Iterator<Item = (Coord3, &'a [Prefab])> {
    map.grid()
        .iter()
        .filter(move |(coord, _)| within.is_none_or(|selection| selection.contains(*coord)))
        .map(|(coord, tile)| (coord, tile.prefabs.as_slice()))
}

fn is_atom(path: &str) -> bool {
    ["/area", "/turf", "/obj", "/mob"]
        .iter()
        .any(|root| is_subtype(path, root))
}

#[cfg(test)]
mod tests {
    use sleepydmm_map::Constant;

    use super::*;

    fn tile(atoms: &[&str]) -> Vec<Prefab> {
        atoms
            .iter()
            .chain(&["/turf/floor", "/area/a"])
            .map(|&path| Prefab::from_path(path))
            .collect()
    }

    fn paths(map: &GridMap, x: i32) -> Vec<&str> {
        let tile = map.grid().get(Coord3::new(x, 1, 1)).unwrap();
        tile.prefabs.iter().map(|p| p.path.as_str()).collect()
    }

    #[test]
    fn replaces_the_base_and_keeps_subpaths_and_vars() {
        let mut map = GridMap::new(Coord3::new(3, 1, 1), tile(&[]));
        let mut turned = tile(&["/obj/corner/green/full", "/obj/corner/greenish"]);
        turned[0]
            .vars
            .insert("dir".to_owned(), Constant::Float(4.0));
        let mut tx = Transaction::new();
        tx.set_tile(Coord3::new(1, 1, 1), turned);
        tx.set_tile(
            Coord3::new(2, 1, 1),
            tile(&["/obj/corner/green", "/obj/corner/green"]),
        );
        tx.set_tile(Coord3::new(3, 1, 1), tile(&["/obj/corner/green"]));
        map.apply(tx).unwrap();
        let before = map.clone();
        let base = "/obj/corner/green";

        let left = Selection::rect(Coord3::new(1, 1, 1), Coord3::new(2, 1, 1));
        let owned = |path: &str, count| (path.to_owned(), count);
        assert_eq!(
            types_under(&map, base, Some(&left)),
            [owned(base, 2), owned("/obj/corner/green/full", 1)]
        );
        assert_eq!(types_under(&map, base, None)[0], owned(base, 3));

        let tx = replace_base(&map, base, "/obj/corner/blue", Some(&left));
        assert_eq!(tx.len(), 2);
        let undo = map.apply(tx).unwrap().inverse;
        assert_eq!(
            paths(&map, 1),
            [
                "/obj/corner/blue/full",
                "/obj/corner/greenish",
                "/turf/floor",
                "/area/a"
            ]
        );
        assert_eq!(paths(&map, 2)[..2], ["/obj/corner/blue"; 2]);
        // Outside the selection.
        assert_eq!(paths(&map, 3)[0], base);
        let turned = &map.grid().get(Coord3::new(1, 1, 1)).unwrap().prefabs[0];
        assert_eq!(turned.vars.get("dir"), Some(&Constant::Float(4.0)));
        map.apply(undo).unwrap();
        assert_eq!(map.grid(), before.grid());

        // Into a subtype of the base: each atom moves once.
        let tx = replace_base(&map, base, "/obj/corner/green/dark", None);
        let undo = map.apply(tx).unwrap().inverse;
        assert_eq!(paths(&map, 1)[0], "/obj/corner/green/dark/full");
        map.apply(undo).unwrap();
        assert_eq!(map.grid(), before.grid());
    }
}
