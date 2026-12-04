//! The prefabs panel's menu, as StrongDMM's (`cpprefabs/menu.go`): prefabs generated from a
//! prefab's icon states or directions, and deleting every copy of a prefab.

use sleepydmm_env::Environment;
use sleepydmm_map::{Constant, GridMap, Prefab, Transaction};

use crate::tile_edit::{TileDefaults, int_var, remove_atom};
use crate::var_edit::{VarChange, change_var};

/// The dirs of a 4-direction icon state, in StrongDMM's order: north, south, east, west.
pub const CARDINAL_DIRS: [i32; 4] = [1, 2, 4, 8];
/// The dirs of an 8-direction icon state: the cardinal ones, then northeast, northwest,
/// southeast and southwest.
pub const ALL_DIRS: [i32; 8] = [1, 2, 4, 8, 5, 9, 6, 10];

/// A copy of `prefab` for each of `states` (the states of its icon) with that `icon_state`,
/// except the one it has. Setting the type's own state removes the var instead.
pub fn icon_state_variants(env: &Environment, prefab: &Prefab, states: &[String]) -> Vec<Prefab> {
    variants(
        prefab,
        states.iter().map(|state| {
            let value = Constant::string(state.as_str());
            change_var(env, prefab, "icon_state", VarChange::Set(value))
        }),
    )
}

/// A copy of `prefab` for each direction its icon state has (`dirs` is 1, 4 or 8), except the
/// one it faces. Nothing for a 1-direction state.
pub fn dir_variants(env: &Environment, prefab: &Prefab, dirs: u32) -> Vec<Prefab> {
    let list: &[i32] = match dirs {
        4 => &CARDINAL_DIRS,
        8 => &ALL_DIRS,
        _ => &[],
    };
    let current = int_var(Some(env), prefab, "dir");
    variants(
        prefab,
        list.iter().filter(|&&dir| dir != current).map(|&dir| {
            let value = Constant::Float(dir as f32);
            change_var(env, prefab, "dir", VarChange::Set(value))
        }),
    )
}

/// The new prefabs among `made`, each once.
fn variants(prefab: &Prefab, made: impl Iterator<Item = Prefab>) -> Vec<Prefab> {
    let mut out: Vec<Prefab> = Vec::new();
    for variant in made {
        if variant != *prefab && !out.contains(&variant) {
            out.push(variant);
        }
    }
    out
}

/// Removes every copy of `prefab` from the map (StrongDMM's `InstancesDeleteByPrefab`). A tile
/// that loses its last turf or area gets the default one.
pub fn delete_prefab(map: &GridMap, prefab: &Prefab, defaults: &TileDefaults) -> Transaction {
    let mut tx = Transaction::new();
    for (coord, tile) in map.grid().iter() {
        if !tile.prefabs.contains(prefab) {
            continue;
        }
        let mut prefabs = tile.prefabs.clone();
        // From the end, so the indexes still to visit stay valid.
        for index in (0..prefabs.len()).rev() {
            if prefabs[index] == *prefab {
                prefabs = remove_atom(&prefabs, index, defaults);
            }
        }
        tx.set_tile(coord, prefabs);
    }
    tx
}

#[cfg(test)]
mod tests {
    use sleepydmm_map::Coord3;

    use super::*;

    fn prefabs(paths: &[&str]) -> Vec<Prefab> {
        paths.iter().map(|&p| Prefab::from_path(p)).collect()
    }

    fn paths(map: &GridMap, x: i32) -> Vec<String> {
        let tile = map.grid().get(Coord3::new(x, 1, 1)).unwrap();
        tile.prefabs.iter().map(|p| p.path.clone()).collect()
    }

    #[test]
    fn deleting_a_prefab_removes_every_copy() {
        let defaults = TileDefaults {
            turf: Prefab::from_path("/turf/space"),
            area: Prefab::from_path("/area/space"),
        };
        let mut map = GridMap::new(Coord3::new(3, 1, 1), prefabs(&["/turf/floor", "/area/a"]));
        let mut tx = Transaction::new();
        tx.set_tile(
            Coord3::new(1, 1, 1),
            prefabs(&[
                "/obj/lamp",
                "/obj/chair",
                "/obj/lamp",
                "/turf/floor",
                "/area/a",
            ]),
        );
        tx.set_tile(
            Coord3::new(2, 1, 1),
            prefabs(&["/obj/lamp", "/turf/floor", "/area/a"]),
        );
        map.apply(tx).unwrap();
        let before = map.clone();

        let tx = delete_prefab(&map, &Prefab::from_path("/obj/lamp"), &defaults);
        assert_eq!(tx.len(), 2);
        let undo = map.apply(tx).unwrap().inverse;
        assert_eq!(paths(&map, 1), ["/obj/chair", "/turf/floor", "/area/a"]);
        assert_eq!(paths(&map, 2), ["/turf/floor", "/area/a"]);

        // Deleting a turf puts the default back.
        let tx = delete_prefab(&map, &Prefab::from_path("/turf/floor"), &defaults);
        assert_eq!(tx.len(), 3);
        let undo_floor = map.apply(tx).unwrap().inverse;
        assert_eq!(paths(&map, 3), ["/turf/space", "/area/a"]);

        map.apply(undo_floor).unwrap();
        map.apply(undo).unwrap();
        assert_eq!(map.grid(), before.grid());
    }
}
