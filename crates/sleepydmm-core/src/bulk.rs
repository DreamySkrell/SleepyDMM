//! Edits over the whole map by type: set or remove a var, replace a type, delete a type.
//!
//! Each function only builds a [`Transaction`]; apply it with [`Document::apply`] or
//! [`GridMap::apply`]. They need no loaded codebase.
//!
//! [`Document::apply`]: crate::Document::apply

use sleepydmm_map::{
    AtomKind, Constant, Coord3, GridMap, Prefab, Transaction, TypeFilter, atom_kind, insert_prefab,
};

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum BulkError {
    #[error("`{filter}` can match more than one kind of atom (movable, turf, area)")]
    MixedKinds { filter: String },
    #[error("cannot replace {from:?} `{filter}` with {to:?} `{path}`")]
    KindMismatch {
        filter: String,
        from: AtomKind,
        path: String,
        to: AtomKind,
    },
    #[error(
        "deleting would leave {coord} without a {kind:?}; give a replacement {kind:?} to put there"
    )]
    NeedsReplacement { coord: Coord3, kind: AtomKind },
    #[error("deleting would leave {coord} empty")]
    WouldEmpty { coord: Coord3 },
}

/// Sets var `name` to `value` on every prefab matching `filter`.
pub fn set_var(map: &GridMap, filter: &TypeFilter, name: &str, value: &Constant) -> Transaction {
    edit_tiles(map, filter, |_, prefabs| {
        for prefab in prefabs.iter_mut().filter(|p| filter.matches(&p.path)) {
            prefab.vars.insert(name.to_owned(), value.clone());
        }
        Ok(())
    })
    .expect("setting a var cannot fail")
}

/// Removes var `name` from every prefab matching `filter`, so it goes back to the type's default.
pub fn remove_var(map: &GridMap, filter: &TypeFilter, name: &str) -> Transaction {
    edit_tiles(map, filter, |_, prefabs| {
        for prefab in prefabs.iter_mut().filter(|p| filter.matches(&p.path)) {
            // shift_remove keeps the order of the other vars, so their lines don't move.
            prefab.vars.shift_remove(name);
        }
        Ok(())
    })
    .expect("removing a var cannot fail")
}

/// Changes the type of every prefab matching `filter` to `to`, in place. With `keep_vars`, the
/// prefabs keep their vars; otherwise they lose them.
///
/// The new type must be the same kind of atom (movable, turf or area) as everything the filter
/// can match, so tiles keep their order and their one turf and area.
pub fn replace_type(
    map: &GridMap,
    filter: &TypeFilter,
    to: &str,
    keep_vars: bool,
) -> Result<Transaction, BulkError> {
    let from = filter_kind(filter)?;
    let kind = atom_kind(to);
    if kind != from {
        return Err(BulkError::KindMismatch {
            filter: filter.path.clone(),
            from,
            path: to.to_owned(),
            to: kind,
        });
    }
    edit_tiles(map, filter, |_, prefabs| {
        for prefab in prefabs.iter_mut().filter(|p| filter.matches(&p.path)) {
            prefab.path = to.to_owned();
            if !keep_vars {
                prefab.vars.clear();
            }
        }
        Ok(())
    })
}

/// Deletes every prefab matching `filter`.
///
/// A tile that loses its turf or area gets `replacement` instead, which must be a turf or area
/// respectively; without one, deleting a turf or area is an error. StrongDMM puts the codebase's
/// default turf and area there, but that needs a loaded codebase.
pub fn delete_type(
    map: &GridMap,
    filter: &TypeFilter,
    replacement: Option<&Prefab>,
) -> Result<Transaction, BulkError> {
    edit_tiles(map, filter, |coord, prefabs| {
        let had = |prefabs: &[Prefab], kind| prefabs.iter().any(|p| atom_kind(&p.path) == kind);
        let lost: Vec<AtomKind> = [AtomKind::Turf, AtomKind::Area]
            .into_iter()
            .filter(|&kind| had(prefabs, kind))
            .collect();
        prefabs.retain(|p| !filter.matches(&p.path));
        for kind in lost {
            if had(prefabs, kind) {
                continue;
            }
            match replacement {
                Some(r) if atom_kind(&r.path) == kind => insert_prefab(prefabs, r.clone()),
                _ => return Err(BulkError::NeedsReplacement { coord, kind }),
            }
        }
        if prefabs.is_empty() {
            return Err(BulkError::WouldEmpty { coord });
        }
        Ok(())
    })
}

fn filter_kind(filter: &TypeFilter) -> Result<AtomKind, BulkError> {
    filter.kind().ok_or_else(|| BulkError::MixedKinds {
        filter: filter.path.clone(),
    })
}

/// Calls `edit` on a copy of the prefabs of every tile with a prefab matching `filter`, and adds
/// a `SetTile` for each tile it changed.
fn edit_tiles(
    map: &GridMap,
    filter: &TypeFilter,
    mut edit: impl FnMut(Coord3, &mut Vec<Prefab>) -> Result<(), BulkError>,
) -> Result<Transaction, BulkError> {
    let mut tx = Transaction::new();
    for (coord, tile) in map.grid().iter() {
        if !tile.prefabs.iter().any(|p| filter.matches(&p.path)) {
            continue;
        }
        let mut prefabs = tile.prefabs.clone();
        edit(coord, &mut prefabs)?;
        if prefabs != tile.prefabs {
            tx.set_tile(coord, prefabs);
        }
    }
    Ok(tx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sleepydmm_map::Tile;
    use sleepydmm_map::TileGrid;

    fn prefab(path: &str) -> Prefab {
        Prefab::from_path(path)
    }

    /// 2x1 map: (1,1) has a light and an item on a floor, (2,1) a wall. Both in /area/hall.
    fn map() -> GridMap {
        let grid = TileGrid::from_fn(Coord3::new(2, 1, 1), |c| {
            let prefabs = if c.x == 1 {
                vec![
                    prefab("/obj/machinery/light"),
                    prefab("/obj/item/a"),
                    prefab("/turf/floor"),
                    prefab("/area/hall"),
                ]
            } else {
                vec![prefab("/turf/wall"), prefab("/area/hall")]
            };
            Tile::new(prefabs)
        });
        GridMap::from_grid(grid)
    }

    fn paths(map: &GridMap, x: i32) -> Vec<String> {
        let tile = map.grid().get(Coord3::new(x, 1, 1)).unwrap();
        tile.prefabs.iter().map(|p| p.path.clone()).collect()
    }

    /// Applies `tx`, checks undo restores the map, and returns the edited map.
    fn apply(map: &GridMap, tx: Transaction) -> GridMap {
        let mut edited = map.clone();
        let applied = edited.apply(tx).unwrap();
        let mut undone = edited.clone();
        undone.apply(applied.inverse).unwrap();
        assert_eq!(undone.grid(), map.grid(), "undo restores the map");
        edited
    }

    #[test]
    fn set_and_remove_var() {
        let map = map();
        let filter = TypeFilter::with_subtypes("/obj");
        let tx = set_var(&map, &filter, "name", &Constant::string("x"));
        assert_eq!(tx.len(), 1);
        let edited = apply(&map, tx);
        let tile = edited.grid().get(Coord3::new(1, 1, 1)).unwrap();
        assert!(
            tile.prefabs[..2]
                .iter()
                .all(|p| p.vars.contains_key("name"))
        );
        assert!(tile.prefabs[2].vars.is_empty());

        let tx = remove_var(&edited, &filter, "name");
        let removed = apply(&edited, tx);
        assert_eq!(removed.grid(), map.grid());
    }

    #[test]
    fn exact_filter_skips_subtypes() {
        let map = map();
        let tx = set_var(
            &map,
            &TypeFilter::exact("/obj"),
            "name",
            &Constant::Null(None),
        );
        assert!(tx.is_empty());
    }

    #[test]
    fn replace_keeps_position_and_optionally_vars() {
        let map = map();
        let named = apply(
            &map,
            set_var(
                &map,
                &TypeFilter::exact("/obj/item/a"),
                "name",
                &Constant::string("x"),
            ),
        );
        let filter = TypeFilter::exact("/obj/item/a");
        let kept = apply(
            &named,
            replace_type(&named, &filter, "/obj/item/b", true).unwrap(),
        );
        assert_eq!(paths(&kept, 1)[1], "/obj/item/b");
        let tile = kept.grid().get(Coord3::new(1, 1, 1)).unwrap();
        assert!(tile.prefabs[1].vars.contains_key("name"));

        let dropped = apply(
            &named,
            replace_type(&named, &filter, "/obj/item/b", false).unwrap(),
        );
        let tile = dropped.grid().get(Coord3::new(1, 1, 1)).unwrap();
        assert!(tile.prefabs[1].vars.is_empty());
    }

    #[test]
    fn replace_must_keep_the_atom_kind() {
        let map = map();
        let err = replace_type(&map, &TypeFilter::exact("/turf/wall"), "/obj/wall", true);
        assert!(matches!(err, Err(BulkError::KindMismatch { .. })));
        let err = replace_type(&map, &TypeFilter::with_subtypes("/atom"), "/obj/x", true);
        assert!(matches!(err, Err(BulkError::MixedKinds { .. })));
        let tx = replace_type(&map, &TypeFilter::exact("/turf/wall"), "/turf/rwall", true);
        assert_eq!(paths(&apply(&map, tx.unwrap()), 2)[0], "/turf/rwall");
    }

    #[test]
    fn delete_movables() {
        let map = map();
        let tx = delete_type(&map, &TypeFilter::with_subtypes("/obj"), None).unwrap();
        let edited = apply(&map, tx);
        assert_eq!(paths(&edited, 1), ["/turf/floor", "/area/hall"]);
    }

    #[test]
    fn deleting_a_turf_needs_a_replacement_turf() {
        let map = map();
        let filter = TypeFilter::exact("/turf/wall");
        assert_eq!(
            delete_type(&map, &filter, None),
            Err(BulkError::NeedsReplacement {
                coord: Coord3::new(2, 1, 1),
                kind: AtomKind::Turf
            })
        );
        assert!(delete_type(&map, &filter, Some(&prefab("/area/space"))).is_err());

        let tx = delete_type(&map, &filter, Some(&prefab("/turf/space"))).unwrap();
        let edited = apply(&map, tx);
        assert_eq!(paths(&edited, 2), ["/turf/space", "/area/hall"]);
    }

    #[test]
    fn deleting_an_area_puts_the_replacement_last() {
        let map = map();
        let filter = TypeFilter::exact("/area/hall");
        let tx = delete_type(&map, &filter, Some(&prefab("/area/space"))).unwrap();
        let edited = apply(&map, tx);
        assert_eq!(paths(&edited, 1).last().unwrap(), "/area/space");
        assert_eq!(paths(&edited, 2), ["/turf/wall", "/area/space"]);
    }
}
