//! Edits of one tile's prefab list, as the tools make them (StrongDMM's `tools/tool.go`,
//! `editor/instance.go`, `editor/tile.go`).
//!
//! Each takes the tile's prefabs and returns the new list, keeping map order (movables, turfs,
//! areas). The tools turn the result into an `Op::SetTile`.

use sleepydmm_env::{Environment, VarValue};
use sleepydmm_map::{AtomKind, Constant, Prefab, atom_kind, insert_prefab, is_subtype};

use crate::view::Visibility;

/// What a tile gets when an edit takes away its last turf or area: `/world`'s `turf` and `area`,
/// as StrongDMM's `BaseTurf` and `BaseArea`.
#[derive(Debug, Clone, PartialEq)]
pub struct TileDefaults {
    pub turf: Prefab,
    pub area: Prefab,
}

impl TileDefaults {
    /// The environment's defaults; DM's own (`/turf`, `/area`) where `/world` doesn't set them.
    pub fn from_env(env: &Environment) -> TileDefaults {
        TileDefaults {
            turf: Prefab::from_path(env.default_turf().as_deref().unwrap_or("/turf")),
            area: Prefab::from_path(env.default_area().as_deref().unwrap_or("/area")),
        }
    }
}

impl Default for TileDefaults {
    fn default() -> TileDefaults {
        TileDefaults {
            turf: Prefab::from_path("/turf"),
            area: Prefab::from_path("/area"),
        }
    }
}

/// Adds a prefab as StrongDMM's Add and Fill tools do. Normally a turf or area replaces the
/// tile's turfs or areas and a movable goes on top. With `alt` it is the other way round: an obj
/// replaces every obj on the tile, and a turf or area is stacked on the others.
pub fn add_prefab(prefabs: &[Prefab], prefab: &Prefab, alt: bool) -> Vec<Prefab> {
    let kind = atom_kind(&prefab.path);
    let replaced = |p: &Prefab| {
        if alt {
            is_subtype(&prefab.path, "/obj") && is_subtype(&p.path, "/obj")
        } else {
            kind != AtomKind::Movable && atom_kind(&p.path) == kind
        }
    };
    let mut out: Vec<Prefab> = prefabs.iter().filter(|p| !replaced(p)).cloned().collect();
    insert_prefab(&mut out, prefab.clone());
    out
}

/// Removes the prefab at `index`. A tile left without a turf or area gets the default one.
pub fn remove_atom(prefabs: &[Prefab], index: usize, defaults: &TileDefaults) -> Vec<Prefab> {
    let mut out = prefabs.to_vec();
    if index < out.len() {
        out.remove(index);
    }
    restore_defaults(prefabs, out, defaults)
}

/// Puts `prefab` in place of the prefab at `index`, as StrongDMM's Replace tool. If it is of
/// another kind (a turf replacing an obj) it moves to its kind's place in the map order.
pub fn replace_atom(
    prefabs: &[Prefab],
    index: usize,
    prefab: &Prefab,
    defaults: &TileDefaults,
) -> Vec<Prefab> {
    let mut out = prefabs.to_vec();
    let Some(old) = out.get(index) else {
        return out;
    };
    if atom_kind(&old.path) == atom_kind(&prefab.path) {
        out[index] = prefab.clone();
    } else {
        out.remove(index);
        insert_prefab(&mut out, prefab.clone());
    }
    restore_defaults(prefabs, out, defaults)
}

/// Removes the prefabs at `indexes` (search's Delete All). A tile left without a turf or area
/// gets the default one.
pub fn remove_atoms(prefabs: &[Prefab], indexes: &[usize], defaults: &TileDefaults) -> Vec<Prefab> {
    let out = prefabs
        .iter()
        .enumerate()
        .filter(|(i, _)| !indexes.contains(i))
        .map(|(_, p)| p.clone())
        .collect();
    restore_defaults(prefabs, out, defaults)
}

/// Puts `prefab` in place of each prefab at `indexes`, as [`replace_atom`] does for one (search's
/// Replace All): in place where the kind is the same, else at its kind's place in the map order.
pub fn replace_atoms(
    prefabs: &[Prefab],
    indexes: &[usize],
    prefab: &Prefab,
    defaults: &TileDefaults,
) -> Vec<Prefab> {
    let kind = atom_kind(&prefab.path);
    let mut out = Vec::with_capacity(prefabs.len());
    let mut moved = 0;
    for (i, p) in prefabs.iter().enumerate() {
        if !indexes.contains(&i) {
            out.push(p.clone());
        } else if atom_kind(&p.path) == kind {
            out.push(prefab.clone());
        } else {
            moved += 1;
        }
    }
    for _ in 0..moved {
        insert_prefab(&mut out, prefab.clone());
    }
    restore_defaults(prefabs, out, defaults)
}

/// Removes every atom the visibility filter shows, as StrongDMM's tile delete: hidden ones stay.
/// A tile left without a turf or area gets the default one.
pub fn clear_visible(
    prefabs: &[Prefab],
    visibility: &Visibility,
    defaults: &TileDefaults,
) -> Vec<Prefab> {
    replace_visible(prefabs, &[], visibility, defaults)
}

/// Puts the visible atoms of `new` in place of the visible atoms of `prefabs`, as StrongDMM's
/// `TileReplace` (moving a selection) and paste: hidden atoms stay where they are, and hidden
/// atoms of `new` are not brought along. A tile left without a turf or area gets the default one.
pub fn replace_visible(
    prefabs: &[Prefab],
    new: &[Prefab],
    visibility: &Visibility,
    defaults: &TileDefaults,
) -> Vec<Prefab> {
    let mut out: Vec<Prefab> = prefabs
        .iter()
        .filter(|p| visibility.is_hidden(&p.path))
        .cloned()
        .collect();
    for prefab in new.iter().filter(|p| visibility.is_visible(&p.path)) {
        insert_prefab(&mut out, prefab.clone());
    }
    restore_defaults(prefabs, out, defaults)
}

/// The atoms of a tile the visibility filter shows.
pub fn visible_atoms(prefabs: &[Prefab], visibility: &Visibility) -> Vec<Prefab> {
    prefabs
        .iter()
        .filter(|p| visibility.is_visible(&p.path))
        .cloned()
        .collect()
}

/// Adds a prefab as the Add tool does (without Alt) and says where it went, for the Move tool.
pub fn place_atom(prefabs: &[Prefab], prefab: &Prefab) -> (Vec<Prefab>, usize) {
    let out = add_prefab(prefabs, prefab, false);
    let kind = atom_kind(&prefab.path);
    // It goes last among its kind.
    let index = out
        .iter()
        .rposition(|p| atom_kind(&p.path) == kind && p == prefab)
        .expect("add_prefab adds the prefab");
    (out, index)
}

/// Where the tile menu moves an obj or mob among the tile's movables. Later movables are drawn
/// over earlier ones of the same layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveTo {
    /// One place up: swapped with the next movable (StrongDMM's "Move to Top").
    Up,
    /// One place down: swapped with the previous movable (StrongDMM's "Move to Bottom").
    Down,
    /// Above every other movable.
    Top,
    /// Below every other movable.
    Bottom,
}

/// Moves the movable at `index` among the tile's movables. Turfs and areas don't move.
pub fn move_atom(prefabs: &[Prefab], index: usize, to: MoveTo) -> Vec<Prefab> {
    let mut out = prefabs.to_vec();
    let movable = |i: usize| {
        out.get(i)
            .is_some_and(|p| atom_kind(&p.path) == AtomKind::Movable)
    };
    if !movable(index) {
        return out;
    }
    // Movables come first in map order; tolerate a tile that isn't in order.
    let first = (0..index)
        .rev()
        .take_while(|&i| movable(i))
        .last()
        .unwrap_or(index);
    let last = (index + 1..out.len())
        .take_while(|&i| movable(i))
        .last()
        .unwrap_or(index);
    match to {
        MoveTo::Up if index < last => out.swap(index, index + 1),
        MoveTo::Down if index > first => out.swap(index, index - 1),
        MoveTo::Top => {
            let atom = out.remove(index);
            out.insert(last, atom);
        }
        MoveTo::Bottom => {
            let atom = out.remove(index);
            out.insert(first, atom);
        }
        _ => {}
    }
    out
}

/// Whether [`move_atom`] would change the tile.
pub fn can_move(prefabs: &[Prefab], index: usize, to: MoveTo) -> bool {
    move_atom(prefabs, index, to) != prefabs
}

/// The indexes of a tile's atoms in the order the tile menu lists them: objs and mobs topmost
/// first (the reverse of map order, so one moved [`MoveTo::Up`] goes up the list), then the turfs
/// and areas in map order.
pub fn menu_order(prefabs: &[Prefab]) -> Vec<usize> {
    let movable = |i: &usize| atom_kind(&prefabs[*i].path) == AtomKind::Movable;
    let all = 0..prefabs.len();
    let mut order: Vec<usize> = all.clone().rev().filter(movable).collect();
    order.extend(all.filter(|i| !movable(i)));
    order
}

/// Drops every instance var of the atom at `index` (StrongDMM's "Reset to Default").
pub fn reset_atom(prefabs: &[Prefab], index: usize) -> Vec<Prefab> {
    let mut out = prefabs.to_vec();
    if let Some(prefab) = out.get_mut(index) {
        prefab.vars.clear();
    }
    out
}

/// Sets a var on the atom at `index`. A value equal to the type's default (`default`, if known)
/// removes the var instead, as StrongDMM's quick edit does.
pub fn set_atom_var(
    prefabs: &[Prefab],
    index: usize,
    name: &str,
    value: Constant,
    default: Option<&Constant>,
) -> Vec<Prefab> {
    let mut out = prefabs.to_vec();
    if let Some(prefab) = out.get_mut(index) {
        set_var(prefab, name, value, default);
    }
    out
}

/// Sets a var on a prefab, or removes it if `value` is the type's default.
pub fn set_var(prefab: &mut Prefab, name: &str, value: Constant, default: Option<&Constant>) {
    if default == Some(&value) {
        prefab.vars.shift_remove(name);
    } else if let Some(old) = prefab.vars.get_mut(name) {
        *old = value;
    } else {
        prefab.vars.insert(name.to_owned(), value);
    }
}

/// The value of a var on the type of `prefab` (not its instance vars), if it is a constant.
pub fn type_default(env: &Environment, prefab: &Prefab, name: &str) -> Option<Constant> {
    let id = env.find(&prefab.path)?;
    match env.type_var(id, name) {
        VarValue::Value(value) => Some(value.clone()),
        _ => None,
    }
}

/// A var of `prefab` as a whole number: its own value, else its type's, else 0.
pub fn int_var(env: Option<&Environment>, prefab: &Prefab, name: &str) -> i32 {
    let value = match env {
        Some(env) => env.instance_var(prefab, name).constant().cloned(),
        None => prefab.vars.get(name).cloned(),
    };
    value.as_ref().and_then(Constant::to_int).unwrap_or(0)
}

/// Gives `new` the default turf (area) if `old` had a turf (area) and `new` has none. Tiles that
/// had none to begin with are left alone, so an edit changes no more than it has to; but a tile is
/// never left empty, which maps can't store.
fn restore_defaults(old: &[Prefab], mut new: Vec<Prefab>, defaults: &TileDefaults) -> Vec<Prefab> {
    let has = |list: &[Prefab], kind| list.iter().any(|p| atom_kind(&p.path) == kind);
    let empty = new.is_empty();
    for (kind, default) in [
        (AtomKind::Turf, &defaults.turf),
        (AtomKind::Area, &defaults.area),
    ] {
        if (has(old, kind) || empty) && !has(&new, kind) {
            insert_prefab(&mut new, default.clone());
        }
    }
    new
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prefabs(paths: &[&str]) -> Vec<Prefab> {
        paths.iter().map(|&p| Prefab::from_path(p)).collect()
    }

    fn paths(prefabs: &[Prefab]) -> Vec<&str> {
        prefabs.iter().map(|p| p.path.as_str()).collect()
    }

    fn defaults() -> TileDefaults {
        TileDefaults {
            turf: Prefab::from_path("/turf/space"),
            area: Prefab::from_path("/area/space"),
        }
    }

    const TILE: [&str; 4] = ["/obj/a", "/mob/m", "/turf/floor", "/area/hall"];

    #[test]
    fn add_stacks_movables_and_replaces_turfs_and_areas() {
        let tile = prefabs(&TILE);
        let add = |path| paths(&add_prefab(&tile, &Prefab::from_path(path), false)).join(" ");
        assert_eq!(add("/obj/b"), "/obj/a /mob/m /obj/b /turf/floor /area/hall");
        assert_eq!(add("/turf/wall"), "/obj/a /mob/m /turf/wall /area/hall");
        assert_eq!(
            add("/area/office"),
            "/obj/a /mob/m /turf/floor /area/office"
        );
    }

    #[test]
    fn alt_add_replaces_objs_and_stacks_turfs_and_areas() {
        let tile = prefabs(&["/obj/a", "/obj/b", "/mob/m", "/turf/floor", "/area/hall"]);
        let add = |path| paths(&add_prefab(&tile, &Prefab::from_path(path), true)).join(" ");
        // Mobs stay: only objs are replaced.
        assert_eq!(add("/obj/c"), "/mob/m /obj/c /turf/floor /area/hall");
        assert_eq!(
            add("/turf/wall"),
            "/obj/a /obj/b /mob/m /turf/floor /turf/wall /area/hall"
        );
        assert_eq!(
            add("/mob/n"),
            "/obj/a /obj/b /mob/m /mob/n /turf/floor /area/hall"
        );
    }

    #[test]
    fn removing_the_last_turf_or_area_restores_the_default() {
        let tile = prefabs(&TILE);
        assert_eq!(
            paths(&remove_atom(&tile, 0, &defaults())),
            ["/mob/m", "/turf/floor", "/area/hall"]
        );
        assert_eq!(
            paths(&remove_atom(&tile, 2, &defaults())),
            ["/obj/a", "/mob/m", "/turf/space", "/area/hall"]
        );
        assert_eq!(
            paths(&remove_atom(&tile, 3, &defaults())),
            ["/obj/a", "/mob/m", "/turf/floor", "/area/space"]
        );
        // One of two stacked turfs: no default needed.
        let stacked = prefabs(&["/turf/floor", "/turf/wall", "/area/hall"]);
        assert_eq!(
            paths(&remove_atom(&stacked, 1, &defaults())),
            ["/turf/floor", "/area/hall"]
        );
        // Out of range: unchanged.
        assert_eq!(remove_atom(&tile, 9, &defaults()), tile);
    }

    #[test]
    fn tiles_without_a_turf_get_none_but_never_end_up_empty() {
        let only_area = prefabs(&["/obj/a", "/area/hall"]);
        assert_eq!(
            paths(&remove_atom(&only_area, 0, &defaults())),
            ["/area/hall"]
        );
        let only_obj = prefabs(&["/obj/a"]);
        assert_eq!(
            paths(&remove_atom(&only_obj, 0, &defaults())),
            ["/turf/space", "/area/space"]
        );
    }

    #[test]
    fn replace_keeps_the_place_or_moves_to_its_kind() {
        let tile = prefabs(&TILE);
        let replace = |index, path| {
            paths(&replace_atom(
                &tile,
                index,
                &Prefab::from_path(path),
                &defaults(),
            ))
            .join(" ")
        };
        assert_eq!(replace(0, "/obj/b"), "/obj/b /mob/m /turf/floor /area/hall");
        assert_eq!(
            replace(2, "/turf/wall"),
            "/obj/a /mob/m /turf/wall /area/hall"
        );
        // An obj replacing the turf: the default turf comes back.
        assert_eq!(
            replace(2, "/obj/b"),
            "/obj/a /mob/m /obj/b /turf/space /area/hall"
        );
        assert_eq!(
            replace(0, "/turf/wall"),
            "/mob/m /turf/floor /turf/wall /area/hall"
        );
    }

    #[test]
    fn several_atoms_are_removed_or_replaced_at_once() {
        let tile = prefabs(&["/obj/a", "/obj/b", "/obj/a", "/turf/floor", "/area/hall"]);
        let d = defaults();
        assert_eq!(
            paths(&remove_atoms(&tile, &[0, 2], &d)),
            ["/obj/b", "/turf/floor", "/area/hall"]
        );
        assert_eq!(
            paths(&remove_atoms(&tile, &[3], &d)),
            ["/obj/a", "/obj/b", "/obj/a", "/turf/space", "/area/hall"]
        );
        let lamp = Prefab::from_path("/obj/lamp");
        assert_eq!(
            paths(&replace_atoms(&tile, &[0, 2], &lamp, &d)),
            [
                "/obj/lamp",
                "/obj/b",
                "/obj/lamp",
                "/turf/floor",
                "/area/hall"
            ]
        );
        // Turfs replaced by objs move up among the movables, and the tile keeps a turf.
        let two_turfs = prefabs(&["/obj/b", "/turf/floor", "/turf/grass", "/area/hall"]);
        assert_eq!(
            paths(&replace_atoms(&two_turfs, &[1, 2], &lamp, &d)),
            [
                "/obj/b",
                "/obj/lamp",
                "/obj/lamp",
                "/turf/space",
                "/area/hall"
            ]
        );
    }

    #[test]
    fn clear_keeps_hidden_atoms() {
        let tile = prefabs(&TILE);
        let mut visibility = Visibility::new();
        assert_eq!(
            paths(&clear_visible(&tile, &visibility, &defaults())),
            ["/turf/space", "/area/space"]
        );
        visibility.set_hidden("/area", true);
        visibility.set_hidden("/mob", true);
        assert_eq!(
            paths(&clear_visible(&tile, &visibility, &defaults())),
            ["/mob/m", "/turf/space", "/area/hall"]
        );
    }

    #[test]
    fn replace_visible_keeps_hidden_atoms_on_both_sides() {
        let tile = prefabs(&["/obj/a", "/mob/m", "/turf/floor", "/area/hall"]);
        let new = prefabs(&["/obj/b", "/mob/n", "/turf/wall", "/area/office"]);
        let mut visibility = Visibility::new();
        visibility.set_hidden("/mob", true);
        visibility.set_hidden("/area", true);
        // The tile's mob and area stay; the new mob and area aren't brought along.
        assert_eq!(
            paths(&replace_visible(&tile, &new, &visibility, &defaults())),
            ["/mob/m", "/obj/b", "/turf/wall", "/area/hall"]
        );
        // Nothing hidden: the new list as it is.
        assert_eq!(
            replace_visible(&tile, &new, &Visibility::new(), &defaults()),
            new
        );
        // A new list without a turf: the default comes back.
        assert_eq!(
            paths(&replace_visible(
                &tile,
                &prefabs(&["/obj/b"]),
                &Visibility::new(),
                &defaults()
            )),
            ["/obj/b", "/turf/space", "/area/space"]
        );
    }

    #[test]
    fn place_atom_says_where_it_went() {
        let tile = prefabs(&["/obj/a", "/obj/b", "/turf/floor", "/area/hall"]);
        let (out, index) = place_atom(&tile, &Prefab::from_path("/obj/a"));
        assert_eq!(
            paths(&out),
            ["/obj/a", "/obj/b", "/obj/a", "/turf/floor", "/area/hall"]
        );
        assert_eq!(index, 2);
        let (out, index) = place_atom(&tile, &Prefab::from_path("/turf/wall"));
        assert_eq!(
            paths(&out),
            ["/obj/a", "/obj/b", "/turf/wall", "/area/hall"]
        );
        assert_eq!(index, 2);
    }

    #[test]
    fn move_atom_moves_among_movables_only() {
        let tile = prefabs(&["/obj/a", "/mob/m", "/obj/b", "/turf/floor", "/area/hall"]);
        let moved = |index, to| paths(&move_atom(&tile, index, to)).join(" ");
        assert_eq!(
            moved(0, MoveTo::Up),
            "/mob/m /obj/a /obj/b /turf/floor /area/hall"
        );
        assert_eq!(
            moved(1, MoveTo::Down),
            "/mob/m /obj/a /obj/b /turf/floor /area/hall"
        );
        assert_eq!(
            moved(0, MoveTo::Top),
            "/mob/m /obj/b /obj/a /turf/floor /area/hall"
        );
        assert_eq!(
            moved(2, MoveTo::Bottom),
            "/obj/b /obj/a /mob/m /turf/floor /area/hall"
        );
        // Already at the end: unchanged.
        assert_eq!(move_atom(&tile, 2, MoveTo::Up), tile);
        assert_eq!(move_atom(&tile, 2, MoveTo::Top), tile);
        assert_eq!(move_atom(&tile, 0, MoveTo::Down), tile);
        assert_eq!(move_atom(&tile, 0, MoveTo::Bottom), tile);
        // Turfs and areas don't move, nor does anything out of range.
        assert_eq!(move_atom(&tile, 3, MoveTo::Down), tile);
        assert_eq!(move_atom(&tile, 9, MoveTo::Up), tile);
    }

    #[test]
    fn can_move_says_whether_the_tile_would_change() {
        let tile = prefabs(&["/obj/a", "/obj/a", "/obj/b", "/turf/floor", "/area/hall"]);
        assert!(can_move(&tile, 1, MoveTo::Up));
        assert!(can_move(&tile, 2, MoveTo::Down));
        // At the end of the movables.
        assert!(!can_move(&tile, 2, MoveTo::Up));
        assert!(!can_move(&tile, 0, MoveTo::Down));
        // Swapping two copies changes nothing.
        assert!(!can_move(&tile, 0, MoveTo::Up));
        assert!(!can_move(&tile, 3, MoveTo::Up));
        assert!(!can_move(&tile, 9, MoveTo::Up));
    }

    #[test]
    fn menu_lists_movables_topmost_first() {
        let tile = prefabs(&[
            "/obj/a",
            "/mob/m",
            "/obj/b",
            "/turf/a",
            "/turf/b",
            "/area/hall",
        ]);
        assert_eq!(menu_order(&tile), [2, 1, 0, 3, 4, 5]);
        assert_eq!(menu_order(&prefabs(&["/turf/a", "/area/hall"])), [0, 1]);
        assert!(menu_order(&[]).is_empty());
    }

    #[test]
    fn set_var_removes_the_type_default() {
        let mut tile = prefabs(&["/obj/a", "/turf/floor"]);
        tile[0].vars.insert("name".into(), Constant::string("lamp"));
        let set = set_atom_var(
            &tile,
            0,
            "dir",
            Constant::Float(4.0),
            Some(&Constant::Float(2.0)),
        );
        assert_eq!(set[0].vars.get("dir"), Some(&Constant::Float(4.0)));
        // Changing a var keeps its place.
        let set = set_atom_var(&set, 0, "name", Constant::string("x"), None);
        assert_eq!(set[0].vars.keys().collect::<Vec<_>>(), ["name", "dir"]);
        let back = set_atom_var(
            &set,
            0,
            "dir",
            Constant::Float(2.0),
            Some(&Constant::Float(2.0)),
        );
        assert!(!back[0].vars.contains_key("dir"));
        assert_eq!(reset_atom(&set, 0)[0].vars.len(), 0);
        assert_eq!(int_var(None, &set[0], "dir"), 4);
        assert_eq!(int_var(None, &set[0], "pixel_x"), 0);
    }
}
