//! Comparing maps tile by tile. Keys are ignored: only what is on each tile matters.

use std::fmt;

use dmm_tools::dmm::{Coord3, Prefab};

use crate::{GridMap, format_value};

/// Which tiles differ between two maps. Keys are ignored; only prefabs matter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TileDiff {
    pub size_before: Coord3,
    pub size_after: Coord3,
    /// Coordinates (within both maps) whose prefab lists differ, in index order of `before`.
    pub changed: Vec<Coord3>,
}

impl TileDiff {
    /// True if the maps have the same size and every tile has the same prefabs.
    pub fn is_empty(&self) -> bool {
        self.size_before == self.size_after && self.changed.is_empty()
    }
}

/// Compares two maps tile by tile over the area they share. See [`diff_maps`] for the details of
/// each change.
///
/// Prefabs compare by path and vars; var order is ignored, prefab order is not.
pub fn diff_tiles(before: &GridMap, after: &GridMap) -> TileDiff {
    let changed = before
        .grid()
        .iter()
        .filter(|(coord, tile)| {
            after
                .grid()
                .get(*coord)
                .is_some_and(|other| other.prefabs != tile.prefabs)
        })
        .map(|(coord, _)| coord)
        .collect();
    TileDiff {
        size_before: before.size(),
        size_after: after.size(),
        changed,
    }
}

/// Every difference between two maps, tile by tile.
#[derive(Debug, Clone, PartialEq)]
pub struct MapDiff {
    pub size_before: Coord3,
    pub size_after: Coord3,
    /// Tiles that differ, ordered by z, then y, then x. Tiles that exist in only one map (after a
    /// resize) are included, with everything on them added or removed.
    pub tiles: Vec<TileChange>,
}

/// How one tile differs.
#[derive(Debug, Clone, PartialEq)]
pub struct TileChange {
    pub coord: Coord3,
    /// The tile exists in only one of the maps.
    pub presence: Presence,
    /// Prefab changes: removed and changed prefabs in their order before, then added ones in their
    /// order after.
    pub changes: Vec<PrefabChange>,
    /// The tile has the same prefabs, in a different order.
    pub reordered: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    Both,
    /// The tile is outside the map before (the map grew).
    OnlyAfter,
    /// The tile is outside the map after (the map shrank).
    OnlyBefore,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PrefabChange {
    Added(Prefab),
    Removed(Prefab),
    /// Same path, different vars.
    Changed {
        before: Prefab,
        after: Prefab,
    },
}

impl MapDiff {
    pub fn is_empty(&self) -> bool {
        self.size_before == self.size_after && self.tiles.is_empty()
    }
}

/// Compares two maps tile by tile, including tiles that exist in only one of them.
///
/// On each tile, prefabs that are equal (path and vars) on both sides are matched up first. Of the
/// rest, prefabs with the same path are paired as [`PrefabChange::Changed`], in order; everything
/// else is added or removed.
pub fn diff_maps(before: &GridMap, after: &GridMap) -> MapDiff {
    let (sb, sa) = (before.size(), after.size());
    let mut tiles = Vec::new();
    for z in 1..=sb.z.max(sa.z) {
        for y in 1..=sb.y.max(sa.y) {
            for x in 1..=sb.x.max(sa.x) {
                let coord = Coord3::new(x, y, z);
                let old = before.grid().get(coord).map(|t| t.prefabs.as_slice());
                let new = after.grid().get(coord).map(|t| t.prefabs.as_slice());
                let presence = match (old, new) {
                    (Some(_), Some(_)) => Presence::Both,
                    (None, Some(_)) => Presence::OnlyAfter,
                    (Some(_), None) => Presence::OnlyBefore,
                    (None, None) => continue,
                };
                let (old, new) = (old.unwrap_or_default(), new.unwrap_or_default());
                if presence == Presence::Both && old == new {
                    continue;
                }
                let changes = diff_prefabs(old, new);
                tiles.push(TileChange {
                    coord,
                    presence,
                    reordered: changes.is_empty() && old != new,
                    changes,
                });
            }
        }
    }
    MapDiff {
        size_before: sb,
        size_after: sa,
        tiles,
    }
}

fn diff_prefabs(before: &[Prefab], after: &[Prefab]) -> Vec<PrefabChange> {
    // Match equal prefabs.
    let mut after_used = vec![false; after.len()];
    let mut before_left = Vec::new();
    for prefab in before {
        match (0..after.len()).find(|&j| !after_used[j] && after[j] == *prefab) {
            Some(j) => after_used[j] = true,
            None => before_left.push(prefab),
        }
    }
    // Pair the rest by path.
    let mut changes = Vec::new();
    for prefab in before_left {
        match (0..after.len()).find(|&j| !after_used[j] && after[j].path == prefab.path) {
            Some(j) => {
                after_used[j] = true;
                changes.push(PrefabChange::Changed {
                    before: prefab.clone(),
                    after: after[j].clone(),
                });
            }
            None => changes.push(PrefabChange::Removed(prefab.clone())),
        }
    }
    for (j, prefab) in after.iter().enumerate() {
        if !after_used[j] {
            changes.push(PrefabChange::Added(prefab.clone()));
        }
    }
    changes
}

/// Writes a prefab as `path{name = value; ...}`, with values formatted as they would be saved.
pub fn format_prefab(prefab: &Prefab) -> String {
    if prefab.vars.is_empty() {
        return prefab.path.clone();
    }
    let vars: Vec<String> = prefab
        .vars
        .iter()
        .map(|(name, value)| format!("{name} = {}", format_value(value)))
        .collect();
    format!("{}{{{}}}", prefab.path, vars.join("; "))
}

impl fmt::Display for MapDiff {
    /// One block per changed tile:
    ///
    /// ```text
    /// (3,4,1)
    ///   - /obj/item/a{name = "x"}
    ///   + /obj/item/b
    ///   ~ /obj/door: name = "a" -> "b"; + dir = 4; - pixel_x = 3
    /// ```
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.size_before != self.size_after {
            writeln!(f, "size {} -> {}", self.size_before, self.size_after)?;
        }
        for tile in &self.tiles {
            write!(f, "{}", tile)?;
        }
        Ok(())
    }
}

impl fmt::Display for TileChange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.presence {
            Presence::Both => writeln!(f, "{}", self.coord)?,
            Presence::OnlyAfter => writeln!(f, "{} (new tile)", self.coord)?,
            Presence::OnlyBefore => writeln!(f, "{} (removed tile)", self.coord)?,
        }
        if self.reordered {
            writeln!(f, "  order changed")?;
        }
        for change in &self.changes {
            match change {
                PrefabChange::Added(p) => writeln!(f, "  + {}", format_prefab(p))?,
                PrefabChange::Removed(p) => writeln!(f, "  - {}", format_prefab(p))?,
                PrefabChange::Changed { before, after } => {
                    let mut parts = Vec::new();
                    for (name, old) in &before.vars {
                        match after.vars.get(name) {
                            Some(new) if new == old => {}
                            Some(new) => parts.push(format!(
                                "{name} = {} -> {}",
                                format_value(old),
                                format_value(new)
                            )),
                            None => parts.push(format!("- {name} = {}", format_value(old))),
                        }
                    }
                    for (name, new) in &after.vars {
                        if !before.vars.contains_key(name) {
                            parts.push(format!("+ {name} = {}", format_value(new)));
                        }
                    }
                    writeln!(f, "  ~ {}: {}", before.path, parts.join("; "))?;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Constant, Op, Transaction};

    fn prefabs(paths: &[&str]) -> Vec<Prefab> {
        paths.iter().map(|&p| Prefab::from_path(p)).collect()
    }

    fn with_var(path: &str, name: &str, value: Constant) -> Prefab {
        let mut prefab = Prefab::from_path(path);
        prefab.vars.insert(name.into(), value);
        prefab
    }

    fn set(map: &mut GridMap, coord: Coord3, prefabs: Vec<Prefab>) {
        let mut tx = Transaction::new();
        tx.set_tile(coord, prefabs);
        map.apply(tx).unwrap();
    }

    #[test]
    fn detects_changed_tiles_and_ignores_keys() {
        let size = Coord3::new(2, 2, 1);
        let a = GridMap::new(size, vec![Prefab::from_path("/turf/a")]);
        let mut b = a.clone();
        b.grid.get_mut(Coord3::new(1, 1, 1)).unwrap().key_suggestion = Some(crate::TileKey(9));
        assert!(diff_tiles(&a, &b).is_empty());
        assert!(diff_maps(&a, &b).is_empty());

        set(&mut b, Coord3::new(2, 1, 1), prefabs(&["/turf/b"]));
        let diff = diff_tiles(&a, &b);
        assert_eq!(diff.changed, vec![Coord3::new(2, 1, 1)]);
        assert!(!diff.is_empty());
    }

    #[test]
    fn size_change_is_not_empty() {
        let a = GridMap::new(Coord3::new(2, 2, 1), vec![]);
        let b = GridMap::new(Coord3::new(3, 2, 1), vec![]);
        let diff = diff_tiles(&a, &b);
        assert!(diff.changed.is_empty());
        assert!(!diff.is_empty());
    }

    #[test]
    fn prefab_changes_are_added_removed_or_changed() {
        let base = prefabs(&["/obj/a", "/obj/b", "/turf/floor", "/area/hall"]);
        let before = GridMap::new(Coord3::new(1, 1, 1), base);
        let mut after = before.clone();
        let coord = Coord3::new(1, 1, 1);
        set(
            &mut after,
            coord,
            vec![
                with_var("/obj/b", "name", Constant::string("bee")),
                Prefab::from_path("/obj/c"),
                Prefab::from_path("/turf/floor"),
                Prefab::from_path("/area/hall"),
            ],
        );
        let diff = diff_maps(&before, &after);
        assert_eq!(diff.tiles.len(), 1);
        let tile = &diff.tiles[0];
        assert_eq!(tile.coord, coord);
        assert!(!tile.reordered);
        assert_eq!(
            tile.changes,
            vec![
                PrefabChange::Removed(Prefab::from_path("/obj/a")),
                PrefabChange::Changed {
                    before: Prefab::from_path("/obj/b"),
                    after: with_var("/obj/b", "name", Constant::string("bee")),
                },
                PrefabChange::Added(Prefab::from_path("/obj/c")),
            ]
        );
        assert_eq!(
            diff.to_string(),
            "(1, 1, 1)\n  - /obj/a\n  ~ /obj/b: + name = \"bee\"\n  + /obj/c\n"
        );
    }

    #[test]
    fn reordering_is_reported() {
        let before = GridMap::new(Coord3::new(1, 1, 1), prefabs(&["/obj/a", "/obj/b"]));
        let mut after = before.clone();
        set(
            &mut after,
            Coord3::new(1, 1, 1),
            prefabs(&["/obj/b", "/obj/a"]),
        );
        let diff = diff_maps(&before, &after);
        assert!(diff.tiles[0].reordered);
        assert!(diff.tiles[0].changes.is_empty());
    }

    #[test]
    fn resized_tiles_are_added_or_removed() {
        let before = GridMap::new(Coord3::new(1, 1, 1), prefabs(&["/turf/a"]));
        let mut after = before.clone();
        after
            .apply(Transaction::from_iter([Op::Resize {
                size: Coord3::new(2, 1, 1),
                fill: prefabs(&["/turf/space"]),
            }]))
            .unwrap();
        let diff = diff_maps(&before, &after);
        assert_eq!(diff.tiles.len(), 1);
        assert_eq!(diff.tiles[0].presence, Presence::OnlyAfter);
        assert_eq!(
            diff.tiles[0].changes,
            vec![PrefabChange::Added(Prefab::from_path("/turf/space"))]
        );

        let back = diff_maps(&after, &before);
        assert_eq!(back.tiles[0].presence, Presence::OnlyBefore);
        assert!(
            back.to_string()
                .starts_with("size (2, 1, 1) -> (1, 1, 1)\n")
        );
    }

    #[test]
    fn var_changes_are_described() {
        let mut old = with_var("/obj/door", "name", Constant::string("a"));
        old.vars.insert("pixel_x".into(), Constant::Float(3.0));
        let mut new = with_var("/obj/door", "name", Constant::string("b"));
        new.vars.insert("dir".into(), Constant::Float(4.0));
        let before = GridMap::new(Coord3::new(1, 1, 1), vec![old]);
        let after = GridMap::new(Coord3::new(1, 1, 1), vec![new]);
        assert_eq!(
            diff_maps(&before, &after).to_string(),
            "(1, 1, 1)\n  ~ /obj/door: name = \"a\" -> \"b\"; - pixel_x = 3; + dir = 4\n"
        );
    }
}
