//! Edits of one tile's prefab list, as the tools make them (StrongDMM's `tools/tool.go`,
//! `editor/instance.go`, `editor/tile.go`).
//!
//! Each takes the tile's prefabs and returns the new list, keeping map order (movables, turfs,
//! areas). The tools turn the result into an `Op::SetTile`.

use sleepydmm_env::Environment;
use sleepydmm_map::{AtomKind, Prefab, atom_kind, insert_prefab, is_subtype};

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

/// Removes every atom the visibility filter shows, as StrongDMM's tile delete: hidden ones stay.
/// A tile left without a turf or area gets the default one.
pub fn clear_visible(
    prefabs: &[Prefab],
    visibility: &Visibility,
    defaults: &TileDefaults,
) -> Vec<Prefab> {
    let out = prefabs
        .iter()
        .filter(|p| visibility.is_hidden(&p.path))
        .cloned()
        .collect();
    restore_defaults(prefabs, out, defaults)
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
}
