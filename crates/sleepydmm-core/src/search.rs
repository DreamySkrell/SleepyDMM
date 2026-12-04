//! Finding atoms on a map by type or prefab, grouping them by area, and editing what was found.
//! A type search matches the exact type.

use std::collections::BTreeMap;

use sleepydmm_map::{AtomKind, Coord3, GridMap, Prefab, Transaction, atom_kind};

use crate::selection::Selection;
use crate::tile_edit::{TileDefaults, remove_atoms, replace_atoms};
use crate::tools::AtomRef;

/// What to look for.
#[derive(Debug, Clone, PartialEq)]
pub enum Query {
    /// Atoms of exactly this type, whatever their vars.
    Type(String),
    /// Copies of this prefab: the same type and vars.
    Prefab(Prefab),
}

impl Query {
    pub fn matches(&self, prefab: &Prefab) -> bool {
        match self {
            Query::Type(path) => prefab.path == *path,
            Query::Prefab(wanted) => prefab == wanted,
        }
    }
}

/// The atoms on the map that match, by coordinates (z, then y, then x, all ascending), then in
/// the tile's order. With `within`, only those on its tiles.
pub fn find(map: &GridMap, query: &Query, within: Option<&Selection>) -> Vec<AtomRef> {
    let mut found = Vec::new();
    for (coord, tile) in map.grid().iter() {
        if within.is_some_and(|selection| !selection.contains(coord)) {
            continue;
        }
        for (index, prefab) in tile.prefabs.iter().enumerate() {
            if query.matches(prefab) {
                found.push(AtomRef {
                    coord,
                    index,
                    prefab: prefab.clone(),
                });
            }
        }
    }
    found
}

/// Found atoms grouped by the area on their tile: (area path, atoms), the area with the most
/// atoms first, ties by path. Atoms keep their order within a group. Atoms on a tile without an
/// area are grouped under `""`.
pub fn group_by_area(map: &GridMap, found: Vec<AtomRef>) -> Vec<(String, Vec<AtomRef>)> {
    let mut groups: BTreeMap<String, Vec<AtomRef>> = BTreeMap::new();
    for atom in found {
        let area = map
            .grid()
            .get(atom.coord)
            .and_then(|tile| {
                tile.prefabs
                    .iter()
                    .rev()
                    .find(|p| atom_kind(&p.path) == AtomKind::Area)
            })
            .map_or(String::new(), |area| area.path.clone());
        groups.entry(area).or_default().push(atom);
    }
    let mut groups: Vec<(String, Vec<AtomRef>)> = groups.into_iter().collect();
    // Stable, so equal counts stay in path order.
    groups.sort_by_key(|(_, atoms)| std::cmp::Reverse(atoms.len()));
    groups
}

/// Deletes the atoms (those still on the map). A tile that loses its last turf or area gets the
/// default one.
pub fn delete_found(map: &GridMap, found: &[AtomRef], defaults: &TileDefaults) -> Transaction {
    edit_found(map, found, |prefabs, indexes| {
        remove_atoms(prefabs, indexes, defaults)
    })
}

/// Replaces the atoms (those still on the map) with `prefab`.
pub fn replace_found(
    map: &GridMap,
    found: &[AtomRef],
    prefab: &Prefab,
    defaults: &TileDefaults,
) -> Transaction {
    edit_found(map, found, |prefabs, indexes| {
        replace_atoms(prefabs, indexes, prefab, defaults)
    })
}

/// One `SetTile` per tile with found atoms, from `edit` given the tile and the atoms' indexes.
fn edit_found(
    map: &GridMap,
    found: &[AtomRef],
    edit: impl Fn(&[Prefab], &[usize]) -> Vec<Prefab>,
) -> Transaction {
    let mut by_tile: BTreeMap<(i32, i32, i32), (Coord3, Vec<usize>)> = BTreeMap::new();
    for atom in found.iter().filter(|atom| atom.is_current(map)) {
        let c = atom.coord;
        by_tile
            .entry((c.z, c.y, c.x))
            .or_insert((c, Vec::new()))
            .1
            .push(atom.index);
    }
    let mut tx = Transaction::new();
    for (coord, indexes) in by_tile.into_values() {
        let prefabs = &map
            .grid()
            .get(coord)
            .expect("current atoms are on the map")
            .prefabs;
        tx.set_tile(coord, edit(prefabs, &indexes));
    }
    tx
}

#[cfg(test)]
mod tests {
    use sleepydmm_map::Constant;

    use super::*;

    fn lamp(color: Option<&str>) -> Prefab {
        let mut prefab = Prefab::from_path("/obj/lamp");
        if let Some(color) = color {
            prefab
                .vars
                .insert("color".to_owned(), Constant::string(color));
        }
        prefab
    }

    fn tile(extra: &[Prefab]) -> Vec<Prefab> {
        let base = [
            Prefab::from_path("/turf/floor"),
            Prefab::from_path("/area/a"),
        ];
        extra.iter().chain(&base).cloned().collect()
    }

    /// 3×2: (1,1) a plain and a red lamp, (3,1) a plain lamp, (2,2) a lamp subtype, (1,2) a plain
    /// lamp.
    fn map() -> GridMap {
        let mut map = GridMap::new(Coord3::new(3, 2, 1), tile(&[]));
        let mut tx = Transaction::new();
        tx.set_tile(Coord3::new(1, 1, 1), tile(&[lamp(None), lamp(Some("red"))]));
        tx.set_tile(Coord3::new(3, 1, 1), tile(&[lamp(None)]));
        tx.set_tile(Coord3::new(1, 2, 1), tile(&[lamp(None)]));
        tx.set_tile(
            Coord3::new(2, 2, 1),
            tile(&[Prefab::from_path("/obj/lamp/small")]),
        );
        map.apply(tx).unwrap();
        map
    }

    fn places(found: &[AtomRef]) -> Vec<(i32, i32, usize)> {
        found
            .iter()
            .map(|a| (a.coord.x, a.coord.y, a.index))
            .collect()
    }

    #[test]
    fn finds_by_exact_type_or_prefab() {
        let map = map();
        let by_type = find(&map, &Query::Type("/obj/lamp".to_owned()), None);
        assert_eq!(
            places(&by_type),
            [(1, 1, 0), (1, 1, 1), (3, 1, 0), (1, 2, 0)]
        );
        let by_prefab = find(&map, &Query::Prefab(lamp(None)), None);
        assert_eq!(places(&by_prefab), [(1, 1, 0), (3, 1, 0), (1, 2, 0)]);
        let red = find(&map, &Query::Prefab(lamp(Some("red"))), None);
        assert_eq!(places(&red), [(1, 1, 1)]);
        let small = find(&map, &Query::Type("/obj/lamp/small".to_owned()), None);
        assert_eq!(places(&small), [(2, 2, 0)]);

        let left = Selection::rect(Coord3::new(1, 1, 1), Coord3::new(2, 2, 1));
        let within = find(&map, &Query::Type("/obj/lamp".to_owned()), Some(&left));
        assert_eq!(places(&within), [(1, 1, 0), (1, 1, 1), (1, 2, 0)]);
    }

    #[test]
    fn groups_by_area_most_first() {
        let mut map = map();
        // (3,1) is in /area/b, (1,2) in /area/c; (1,1) keeps /area/a with two lamps.
        let mut tx = Transaction::new();
        tx.set_tile(
            Coord3::new(3, 1, 1),
            vec![
                lamp(None),
                Prefab::from_path("/turf/floor"),
                Prefab::from_path("/area/b"),
            ],
        );
        tx.set_tile(
            Coord3::new(1, 2, 1),
            vec![lamp(None), Prefab::from_path("/turf/floor")],
        );
        map.apply(tx).unwrap();
        let found = find(&map, &Query::Type("/obj/lamp".to_owned()), None);
        let groups = group_by_area(&map, found);
        let summary: Vec<_> = groups
            .iter()
            .map(|(area, atoms)| (area.as_str(), places(atoms)))
            .collect();
        assert_eq!(
            summary,
            [
                ("/area/a", vec![(1, 1, 0), (1, 1, 1)]),
                // One each: by path, no area first.
                ("", vec![(1, 2, 0)]),
                ("/area/b", vec![(3, 1, 0)]),
            ]
        );
        assert!(group_by_area(&map, Vec::new()).is_empty());
    }

    #[test]
    fn deletes_and_replaces_what_was_found() {
        let mut map = map();
        let before = map.clone();
        let defaults = TileDefaults::default();
        let found = find(&map, &Query::Type("/obj/lamp".to_owned()), None);

        let tx = delete_found(&map, &found, &defaults);
        assert_eq!(tx.len(), 3, "one op per tile");
        let undo = map.apply(tx).unwrap().inverse;
        assert!(find(&map, &Query::Type("/obj/lamp".to_owned()), None).is_empty());
        // Stale results change nothing.
        assert!(delete_found(&map, &found, &defaults).is_empty());
        map.apply(undo).unwrap();
        assert_eq!(map.grid(), before.grid());

        let chair = Prefab::from_path("/obj/chair");
        let undo = map
            .apply(replace_found(&map, &found, &chair, &defaults))
            .unwrap()
            .inverse;
        assert_eq!(
            places(&find(&map, &Query::Prefab(chair), None)),
            [(1, 1, 0), (1, 1, 1), (3, 1, 0), (1, 2, 0)]
        );
        map.apply(undo).unwrap();
        assert_eq!(map.grid(), before.grid());
    }
}
