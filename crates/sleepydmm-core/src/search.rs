//! Finding atoms on a map by type and var, or by prefab, grouping them by area, and editing what
//! was found. Groups nest, e.g. by area and within each area by type, and can be left out.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;

use sleepydmm_env::{Environment, VarValue};
use sleepydmm_map::{Constant, Coord3, GridMap, Prefab, Transaction, is_subtype};

use crate::selection::{Selection, area_of};
use crate::tile_edit::{TileDefaults, remove_atoms, replace_atoms};
use crate::tools::AtomRef;
use crate::var_edit::{BUILT_IN_VARS, VarChange, change_var};

/// What to look for.
#[derive(Debug, Clone, PartialEq)]
pub enum Query {
    /// Atoms by type and var.
    Atoms(AtomQuery),
    /// Copies of this prefab: the same type and vars.
    Prefab(Prefab),
}

/// Atoms of some types, optionally only those whose var passes a test.
#[derive(Debug, Clone, PartialEq)]
pub struct AtomQuery {
    /// The type path; empty for atoms of every type.
    pub path: String,
    /// Which types `path` stands for.
    pub types: TypeMatch,
    pub var: Option<VarQuery>,
}

/// Which types a type path stands for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TypeMatch {
    /// Only that type.
    #[default]
    Exact,
    /// That type and its subtypes.
    WithSubtypes,
    /// Its subtypes, not the type itself.
    SubtypesOnly,
}

/// A test of one var.
#[derive(Debug, Clone, PartialEq)]
pub struct VarQuery {
    pub name: String,
    pub test: VarTest,
    pub scope: VarScope,
}

#[derive(Debug, Clone, PartialEq)]
pub enum VarTest {
    /// The atom has the var, with whatever value.
    Any,
    /// It has this value.
    Is(Constant),
    /// It has a value, and not this one.
    IsNot(Constant),
}

/// Which values of a var count.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum VarScope {
    /// The atom's value: set on the map, or else inherited from its type.
    #[default]
    Effective,
    /// Only values set on the map.
    OnMap,
}

/// A var as a search sees it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FoundVar<'a> {
    /// `None` if the type's value isn't a constant.
    pub value: Option<&'a Constant>,
    /// The map doesn't set it: it is the type's value.
    pub inherited: bool,
}

impl Query {
    /// Atoms of exactly this type, whatever their vars.
    pub fn of_type(path: impl Into<String>) -> Query {
        Query::Atoms(AtomQuery {
            path: path.into(),
            types: TypeMatch::Exact,
            var: None,
        })
    }

    /// Whether the prefab is searched for. Without an environment, only vars set on the map are
    /// known.
    pub fn matches(&self, prefab: &Prefab, env: Option<&Environment>) -> bool {
        match self {
            Query::Atoms(query) => {
                query.matches_type(&prefab.path)
                    && query
                        .var
                        .as_ref()
                        .is_none_or(|var| var.matches(prefab, env))
            }
            Query::Prefab(wanted) => prefab == wanted,
        }
    }
}

impl AtomQuery {
    fn matches_type(&self, path: &str) -> bool {
        let wanted = self.path.trim_end_matches('/');
        if wanted.is_empty() {
            return true;
        }
        match self.types {
            TypeMatch::Exact => path == wanted,
            TypeMatch::WithSubtypes => is_subtype(path, wanted),
            TypeMatch::SubtypesOnly => path != wanted && is_subtype(path, wanted),
        }
    }
}

impl VarQuery {
    /// Atoms with the value `prefab` has in its var `name`, set on the map or inherited; any value
    /// if it has none that is a constant.
    pub fn same_as(env: &Environment, prefab: &Prefab, name: &str) -> VarQuery {
        let scope = VarScope::Effective;
        let test = match find_var(prefab, name, scope, Some(env)).and_then(|var| var.value) {
            Some(value) => VarTest::Is(value.clone()),
            None => VarTest::Any,
        };
        VarQuery {
            name: name.to_owned(),
            test,
            scope,
        }
    }

    fn matches(&self, prefab: &Prefab, env: Option<&Environment>) -> bool {
        let Some(var) = find_var(prefab, &self.name, self.scope, env) else {
            return false;
        };
        match &self.test {
            VarTest::Any => true,
            VarTest::Is(wanted) => var.value.is_some_and(|v| same_value(v, wanted)),
            VarTest::IsNot(unwanted) => var.value.is_some_and(|v| !same_value(v, unwanted)),
        }
    }
}

/// The var `name` of `prefab` as a search in `scope` sees it, or `None` if it has no such var
/// there.
pub fn find_var<'a>(
    prefab: &'a Prefab,
    name: &str,
    scope: VarScope,
    env: Option<&'a Environment>,
) -> Option<FoundVar<'a>> {
    if let Some(value) = prefab.vars.get(name) {
        return Some(FoundVar {
            value: Some(value),
            inherited: false,
        });
    }
    let env = env.filter(|_| scope == VarScope::Effective)?;
    let value = match env.type_var(env.find(&prefab.path)?, name) {
        VarValue::Value(value) => Some(value),
        VarValue::NotConstant => None,
        VarValue::Missing => return None,
    };
    Some(FoundVar {
        value,
        inherited: true,
    })
}

/// Equality of var values as a mapper means it: every `null` is the same, whatever type the code
/// gave it.
fn same_value(a: &Constant, b: &Constant) -> bool {
    match (a, b) {
        (Constant::Null(_), Constant::Null(_)) => true,
        (Constant::List(a), Constant::List(b)) => {
            a.len() == b.len()
                && a.iter().zip(b.iter()).all(|((k1, v1), (k2, v2))| {
                    same_value(k1, k2)
                        && match (v1, v2) {
                            (Some(v1), Some(v2)) => same_value(v1, v2),
                            (None, None) => true,
                            _ => false,
                        }
                })
        }
        _ => a == b,
    }
}

/// The atoms on the map that match, by coordinates (z, then y, then x, all ascending), then in
/// the tile's order. With `within`, only those on its tiles. See [`Query::matches`] for `env`.
pub fn find(
    map: &GridMap,
    query: &Query,
    env: Option<&Environment>,
    within: Option<&Selection>,
) -> Vec<AtomRef> {
    let mut found = Vec::new();
    // Each prefab is tested once: looking up inherited vars on every atom of a big map is slow.
    let mut tested: HashMap<&Prefab, bool> = HashMap::new();
    for (coord, tile) in map.grid().iter() {
        if within.is_some_and(|selection| !selection.contains(coord)) {
            continue;
        }
        for (index, prefab) in tile.prefabs.iter().enumerate() {
            let matches = *tested
                .entry(prefab)
                .or_insert_with(|| query.matches(prefab, env));
            if matches {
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

/// What found atoms can be grouped by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupBy {
    /// The area on their tile; `""` for a tile without one.
    Area,
    /// Their type.
    Type,
}

/// A group of found atoms.
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    /// The paths that name it, one per level down to its own: an area, then a type within it.
    pub path: Vec<String>,
    /// Its atoms (those of its subgroups included) in the ordered results.
    pub atoms: Range<usize>,
    /// It has no subgroups.
    pub innermost: bool,
}

/// Found atoms put in the order of nested groups, `by` the outermost level first. At each level
/// the group with the most atoms comes first, ties by path; within an innermost group atoms keep
/// their order. The groups are listed as they are read, each followed by its subgroups. Without
/// levels, the atoms are returned as they are.
pub fn group(map: &GridMap, found: Vec<AtomRef>, by: &[GroupBy]) -> (Vec<AtomRef>, Vec<Group>) {
    let mut ordered = Vec::with_capacity(found.len());
    let mut groups = Vec::new();
    add_groups(map, found, by, &[], &mut ordered, &mut groups);
    (ordered, groups)
}

fn add_groups(
    map: &GridMap,
    found: Vec<AtomRef>,
    by: &[GroupBy],
    outer: &[String],
    ordered: &mut Vec<AtomRef>,
    groups: &mut Vec<Group>,
) {
    let Some((&level, inner)) = by.split_first() else {
        ordered.extend(found);
        return;
    };
    let mut split: BTreeMap<String, Vec<AtomRef>> = BTreeMap::new();
    for atom in found {
        let key = match level {
            GroupBy::Area => map
                .grid()
                .get(atom.coord)
                .and_then(|tile| area_of(&tile.prefabs))
                .map_or(String::new(), |area| area.path.clone()),
            GroupBy::Type => atom.prefab.path.clone(),
        };
        split.entry(key).or_default().push(atom);
    }
    let mut split: Vec<(String, Vec<AtomRef>)> = split.into_iter().collect();
    // Stable, so equal counts stay in path order.
    split.sort_by_key(|(_, atoms)| std::cmp::Reverse(atoms.len()));
    for (key, atoms) in split {
        let mut path = outer.to_vec();
        path.push(key);
        let start = ordered.len();
        groups.push(Group {
            path: path.clone(),
            atoms: start..start + atoms.len(),
            innermost: inner.is_empty(),
        });
        add_groups(map, atoms, inner, &path, ordered, groups);
    }
}

/// The groups of results left out, e.g. of Delete All. It remembers innermost groups by path, so
/// it still holds when the results are found again with the same grouping.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Excluded(HashSet<Vec<String>>);

impl Excluded {
    /// For each of the `count` results grouped as `groups`, whether it is still in.
    pub fn kept(&self, groups: &[Group], count: usize) -> Vec<bool> {
        let mut kept = vec![true; count];
        for group in groups {
            if group.innermost && self.0.contains(&group.path) {
                kept[group.atoms.clone()].fill(false);
            }
        }
        kept
    }

    /// Leaves out the group `groups[index]` with its subgroups if all of it is in; otherwise puts
    /// all of it back.
    pub fn toggle(&mut self, groups: &[Group], index: usize) {
        let Some(group) = groups.get(index) else {
            return;
        };
        // Subgroups follow their group.
        let innermost: Vec<&Vec<String>> = groups[index..]
            .iter()
            .take_while(|g| g.path.starts_with(&group.path))
            .filter(|g| g.innermost)
            .map(|g| &g.path)
            .collect();
        if innermost.iter().any(|path| self.0.contains(*path)) {
            for path in innermost {
                self.0.remove(path);
            }
        } else {
            self.0.extend(innermost.into_iter().cloned());
        }
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }
}

/// A var edit of many atoms.
#[derive(Debug)]
pub struct FoundEdit {
    pub tx: Transaction,
    /// Atoms the edit changes.
    pub changed: usize,
    /// Atoms left alone because a map can't set the var on them.
    pub skipped: usize,
}

/// Sets or resets var `name` on the atoms (those still on the map), as the variables panel does
/// for one: a value equal to the type's default removes the var. Setting skips atoms whose type
/// lacks the var (unless the map sets it on them already) or declares it `const` or `static`.
pub fn change_found(
    map: &GridMap,
    found: &[AtomRef],
    env: &Environment,
    name: &str,
    change: &VarChange,
) -> FoundEdit {
    let mut skipped = 0;
    let mut changing = Vec::new();
    for atom in found.iter().filter(|atom| atom.is_current(map)) {
        if matches!(change, VarChange::Set(_)) && !can_set(env, &atom.prefab, name) {
            skipped += 1;
        } else if change_var(env, &atom.prefab, name, change.clone()) != atom.prefab {
            changing.push(atom.clone());
        }
    }
    let tx = edit_found(map, &changing, |prefabs, indexes| {
        let mut out = prefabs.to_vec();
        for &index in indexes {
            out[index] = change_var(env, &out[index], name, change.clone());
        }
        out
    });
    FoundEdit {
        tx,
        changed: changing.len(),
        skipped,
    }
}

/// Whether a map can set var `name` on this prefab.
fn can_set(env: &Environment, prefab: &Prefab, name: &str) -> bool {
    if BUILT_IN_VARS.contains(&name) {
        return false;
    }
    let id = env.find(&prefab.path);
    if id.is_some_and(|id| env.is_read_only(id, name)) {
        return false;
    }
    prefab.vars.contains_key(name)
        || id.is_some_and(|id| env.type_var(id, name) != VarValue::Missing)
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
        let by_type = find(&map, &Query::of_type("/obj/lamp"), None, None);
        assert_eq!(
            places(&by_type),
            [(1, 1, 0), (1, 1, 1), (3, 1, 0), (1, 2, 0)]
        );
        let by_prefab = find(&map, &Query::Prefab(lamp(None)), None, None);
        assert_eq!(places(&by_prefab), [(1, 1, 0), (3, 1, 0), (1, 2, 0)]);
        let red = find(&map, &Query::Prefab(lamp(Some("red"))), None, None);
        assert_eq!(places(&red), [(1, 1, 1)]);
        let small = find(&map, &Query::of_type("/obj/lamp/small"), None, None);
        assert_eq!(places(&small), [(2, 2, 0)]);

        let left = Selection::rect(Coord3::new(1, 1, 1), Coord3::new(2, 2, 1));
        let within = find(&map, &Query::of_type("/obj/lamp"), None, Some(&left));
        assert_eq!(places(&within), [(1, 1, 0), (1, 1, 1), (1, 2, 0)]);
    }

    fn atoms(path: &str, types: TypeMatch, var: Option<(&str, VarTest)>) -> Query {
        Query::Atoms(AtomQuery {
            path: path.to_owned(),
            types,
            var: var.map(|(name, test)| VarQuery {
                name: name.to_owned(),
                test,
                scope: VarScope::OnMap,
            }),
        })
    }

    #[test]
    fn finds_subtypes_with_or_without_the_base() {
        let map = map();
        let count = |query| find(&map, &query, None, None).len();
        assert_eq!(count(atoms("/obj/lamp", TypeMatch::Exact, None)), 4);
        assert_eq!(count(atoms("/obj/lamp", TypeMatch::WithSubtypes, None)), 5);
        assert_eq!(count(atoms("/obj/lamp/", TypeMatch::SubtypesOnly, None)), 1);
        assert_eq!(count(atoms("/obj/lam", TypeMatch::WithSubtypes, None)), 0);
        // No type: every atom, turfs and areas too.
        assert_eq!(count(atoms("", TypeMatch::Exact, None)), 5 + 6 * 2);
    }

    #[test]
    fn finds_by_var_set_on_the_map() {
        let map = map();
        let found = |test| {
            let query = atoms("", TypeMatch::Exact, Some(("color", test)));
            places(&find(&map, &query, None, None))
        };
        assert_eq!(found(VarTest::Any), [(1, 1, 1)]);
        assert_eq!(found(VarTest::Is(Constant::string("red"))), [(1, 1, 1)]);
        assert!(found(VarTest::Is(Constant::string("blue"))).is_empty());
        assert!(found(VarTest::IsNot(Constant::string("red"))).is_empty());
        assert_eq!(found(VarTest::IsNot(Constant::string("blue"))), [(1, 1, 1)]);
    }

    /// Each group's path (joined by spaces) and its atoms' places.
    type Summary = Vec<(String, Vec<(i32, i32, usize)>)>;

    fn grouped(map: &GridMap, found: &[AtomRef], by: &[GroupBy]) -> Summary {
        let (ordered, groups) = group(map, found.to_vec(), by);
        assert_eq!(ordered.len(), found.len());
        groups
            .into_iter()
            .map(|g| (g.path.join(" "), places(&ordered[g.atoms])))
            .collect()
    }

    /// The map of [`map`] with (3,1) in /area/b and (1,2) in no area; the rest in /area/a.
    fn map_with_areas() -> GridMap {
        let mut map = map();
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
        map
    }

    #[test]
    fn groups_by_area_most_first() {
        let map = map_with_areas();
        let found = find(&map, &Query::of_type("/obj/lamp"), None, None);
        assert_eq!(
            grouped(&map, &found, &[GroupBy::Area]),
            [
                ("/area/a".to_owned(), vec![(1, 1, 0), (1, 1, 1)]),
                // One each: by path, no area first.
                (String::new(), vec![(1, 2, 0)]),
                ("/area/b".to_owned(), vec![(3, 1, 0)]),
            ]
        );
        assert!(group(&map, Vec::new(), &[GroupBy::Area]).1.is_empty());
    }

    #[test]
    fn groups_by_type_within_areas() {
        let map = map_with_areas();
        let query = atoms("/obj/lamp", TypeMatch::WithSubtypes, None);
        let found = find(&map, &query, None, None);
        assert_eq!(
            grouped(&map, &found, &[GroupBy::Type]),
            [
                (
                    "/obj/lamp".to_owned(),
                    vec![(1, 1, 0), (1, 1, 1), (3, 1, 0), (1, 2, 0)]
                ),
                ("/obj/lamp/small".to_owned(), vec![(2, 2, 0)]),
            ]
        );
        assert_eq!(
            grouped(&map, &found, &[GroupBy::Area, GroupBy::Type]),
            [
                ("/area/a".to_owned(), vec![(1, 1, 0), (1, 1, 1), (2, 2, 0)]),
                ("/area/a /obj/lamp".to_owned(), vec![(1, 1, 0), (1, 1, 1)]),
                ("/area/a /obj/lamp/small".to_owned(), vec![(2, 2, 0)]),
                (String::new(), vec![(1, 2, 0)]),
                (" /obj/lamp".to_owned(), vec![(1, 2, 0)]),
                ("/area/b".to_owned(), vec![(3, 1, 0)]),
                ("/area/b /obj/lamp".to_owned(), vec![(3, 1, 0)]),
            ]
        );
        // No levels: as found.
        let (ordered, groups) = group(&map, found.clone(), &[]);
        assert_eq!((ordered, groups), (found, Vec::new()));
    }

    #[test]
    fn groups_can_be_left_out() {
        let map = map_with_areas();
        let query = atoms("/obj/lamp", TypeMatch::WithSubtypes, None);
        let found = find(&map, &query, None, None);
        let (ordered, groups) = group(&map, found, &[GroupBy::Area, GroupBy::Type]);
        let at = |path: &str| {
            groups
                .iter()
                .position(|g| g.path.join(" ") == path)
                .unwrap()
        };
        let mut excluded = Excluded::default();
        let left = |excluded: &Excluded| -> Vec<(i32, i32, usize)> {
            let kept = excluded.kept(&groups, ordered.len());
            let atoms: Vec<AtomRef> = ordered
                .iter()
                .zip(kept)
                .filter(|(_, kept)| *kept)
                .map(|(atom, _)| atom.clone())
                .collect();
            places(&atoms)
        };
        let all = left(&excluded);
        assert_eq!(all.len(), 5);

        // A type within an area: only there.
        excluded.toggle(&groups, at("/area/a /obj/lamp"));
        assert_eq!(left(&excluded), [(2, 2, 0), (1, 2, 0), (3, 1, 0)]);
        // The area, partly out: all of it back, then all of it out.
        excluded.toggle(&groups, at("/area/a"));
        assert_eq!(left(&excluded), all);
        excluded.toggle(&groups, at("/area/a"));
        assert_eq!(left(&excluded), [(1, 2, 0), (3, 1, 0)]);
        excluded.clear();
        assert_eq!(left(&excluded), all);
    }

    #[test]
    fn deletes_and_replaces_what_was_found() {
        let mut map = map();
        let before = map.clone();
        let defaults = TileDefaults::default();
        let found = find(&map, &Query::of_type("/obj/lamp"), None, None);

        let tx = delete_found(&map, &found, &defaults);
        assert_eq!(tx.len(), 3, "one op per tile");
        let undo = map.apply(tx).unwrap().inverse;
        assert!(find(&map, &Query::of_type("/obj/lamp"), None, None).is_empty());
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
            places(&find(&map, &Query::Prefab(chair), None, None)),
            [(1, 1, 0), (1, 1, 1), (3, 1, 0), (1, 2, 0)]
        );
        map.apply(undo).unwrap();
        assert_eq!(map.grid(), before.grid());
    }
}
