//! Read-only views of types and prefabs, for the prefabs and variables panels.

use std::collections::HashMap;

use sleepydmm_env::{Environment, VarValue};
use sleepydmm_map::{GridMap, Prefab, format_value};

use crate::var_edit::{BUILT_IN_VARS, is_modified};

/// One var of a type or prefab, as the variables panel shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VarRow {
    pub name: String,
    /// The value as written in a map; `(not constant)` for an expression the parser couldn't
    /// evaluate.
    pub value: String,
    /// The type's value, written the same way: what resetting the var gives.
    pub default: String,
    /// Set on the map instance itself (prefab vars).
    pub instance: bool,
    /// Set on the instance to something other than the type's value.
    pub modified: bool,
    /// Declared or set by the type itself rather than inherited.
    pub type_sets: bool,
    /// Declared `tmp`, `const` or `static`: hidden unless asked for, as in StrongDMM.
    pub tmp_const_static: bool,
    /// Declared `const` or `static`: shown but not editable, as in StrongDMM.
    pub read_only: bool,
    /// The type that declares the var (`var/name`), for grouping vars by type. `None` for a var
    /// only the instance has.
    pub declared_by: Option<String>,
}

/// Text shown for a var whose value isn't a compile-time constant.
pub const NOT_CONSTANT: &str = "(not constant)";

/// Every var of a prefab: its type's (inherited ones included, built-in vars first), then any
/// instance var the type doesn't have. Vars BYOND manages itself ([`BUILT_IN_VARS`]) are left
/// out, as in StrongDMM, unless the instance sets them.
pub fn prefab_vars(env: &Environment, prefab: &Prefab) -> Vec<VarRow> {
    let id = env.find(&prefab.path);
    let mut names: Vec<&str> = id.map(|id| env.var_names(id)).unwrap_or_default();
    for name in prefab.vars.keys() {
        if !names.contains(&name.as_str()) {
            names.push(name);
        }
    }
    let text = |value: VarValue| match value {
        VarValue::Value(value) => format_value(value),
        VarValue::NotConstant => NOT_CONSTANT.to_owned(),
        VarValue::Missing => "null".to_owned(),
    };
    names
        .into_iter()
        .filter(|name| !BUILT_IN_VARS.contains(name) || prefab.vars.contains_key(*name))
        .map(|name| VarRow {
            name: name.to_owned(),
            value: text(env.instance_var(prefab, name)),
            default: text(id.map_or(VarValue::Missing, |id| env.type_var(id, name))),
            instance: prefab.vars.contains_key(name),
            modified: is_modified(env, prefab, name),
            type_sets: id.is_some_and(|id| env.sets_var(id, name)),
            tmp_const_static: id.is_some_and(|id| env.is_tmp_const_or_static(id, name)),
            read_only: id.is_some_and(|id| env.is_read_only(id, name)),
            declared_by: id
                .and_then(|id| env.declared_in(id, name))
                .map(|ty| env.path(ty).to_owned()),
        })
        .collect()
}

/// A prefab in the prefabs panel, with how many times it is placed.
#[derive(Debug, Clone, PartialEq)]
pub struct PrefabUse {
    pub prefab: Prefab,
    /// On the current map.
    pub here: usize,
    /// On all the open maps, the current one included.
    pub total: usize,
}

/// The prefabs panel's list for one type, by where the prefabs are used.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TypePrefabs {
    /// The plain type (always, even if unused), then the prefabs used on the current map, most
    /// used first.
    pub here: Vec<PrefabUse>,
    /// Prefabs used only on other open maps, most used first, then `extra` ones no map uses.
    pub elsewhere: Vec<PrefabUse>,
}

/// The prefabs of exactly this type in the open `maps` (`current` is the index of the current
/// one), plus `extra` prefabs made in the editor that may not be placed anywhere yet (those of
/// other types are skipped).
pub fn type_prefabs(
    maps: &[&GridMap],
    current: Option<usize>,
    path: &str,
    extra: &[Prefab],
) -> TypePrefabs {
    let mut found: Vec<PrefabUse> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut entry = |prefab: &Prefab| -> usize {
        *index.entry(prefab.to_string()).or_insert_with(|| {
            found.push(PrefabUse {
                prefab: prefab.clone(),
                here: 0,
                total: 0,
            });
            found.len() - 1
        })
    };
    entry(&Prefab::from_path(path));
    let mut counts = Vec::new();
    for (i, map) in maps.iter().enumerate() {
        for tile in map.grid().tiles() {
            for prefab in tile.prefabs.iter().filter(|p| p.path == path) {
                counts.push((entry(prefab), Some(i) == current));
            }
        }
    }
    for prefab in extra.iter().filter(|p| p.path == path) {
        entry(prefab);
    }
    for (i, here) in counts {
        found[i].total += 1;
        if here {
            found[i].here += 1;
        }
    }
    let mut rest = found.split_off(1);
    rest.sort_by(|a, b| {
        (b.here, b.total)
            .cmp(&(a.here, a.total))
            .then_with(|| a.prefab.to_string().cmp(&b.prefab.to_string()))
    });
    let elsewhere = rest.split_off(rest.partition_point(|p| p.here > 0));
    found.extend(rest);
    TypePrefabs {
        here: found,
        elsewhere,
    }
}

#[cfg(test)]
mod tests {
    use sleepydmm_map::{Constant, Coord3, Transaction};

    use super::*;

    fn with_var(path: &str, name: &str, value: Constant) -> Prefab {
        let mut prefab = Prefab::from_path(path);
        prefab.vars.insert(name.to_owned(), value);
        prefab
    }

    #[test]
    fn prefabs_of_a_type() {
        let base = vec![
            Prefab::from_path("/turf/floor"),
            Prefab::from_path("/area/a"),
        ];
        let mut a = GridMap::new(Coord3::new(3, 1, 1), base.clone());
        let mut b = GridMap::new(Coord3::new(2, 1, 1), base.clone());
        let red = with_var("/obj/lamp", "color", Constant::string("#f00"));
        let blue = with_var("/obj/lamp", "color", Constant::string("#00f"));
        let tile =
            |extra: &[Prefab]| -> Vec<Prefab> { extra.iter().chain(&base).cloned().collect() };
        let mut tx = Transaction::new();
        tx.set_tile(Coord3::new(1, 1, 1), tile(&[red.clone(), blue.clone()]));
        tx.set_tile(Coord3::new(2, 1, 1), tile(std::slice::from_ref(&blue)));
        // A subtype is not the type.
        tx.set_tile(
            Coord3::new(3, 1, 1),
            tile(&[Prefab::from_path("/obj/lamp/small")]),
        );
        a.apply(tx).unwrap();
        let mut tx = Transaction::new();
        tx.set_tile(Coord3::new(1, 1, 1), tile(std::slice::from_ref(&blue)));
        b.apply(tx).unwrap();

        let use_ = |prefab: &Prefab, here, total| PrefabUse {
            prefab: prefab.clone(),
            here,
            total,
        };
        let plain = Prefab::from_path("/obj/lamp");
        let green = with_var("/obj/lamp", "color", Constant::string("#0f0"));
        let extra = [green.clone(), blue.clone(), Prefab::from_path("/obj/other")];

        // On map a: blue twice, red once; map b has one more blue.
        let found = type_prefabs(&[&a, &b], Some(0), "/obj/lamp", &extra);
        assert_eq!(
            found.here,
            vec![use_(&plain, 0, 0), use_(&blue, 2, 3), use_(&red, 1, 1)]
        );
        // The extra blue is already listed; the extra of another type is not.
        assert_eq!(found.elsewhere, vec![use_(&green, 0, 0)]);

        // From map b, red is only elsewhere.
        let found = type_prefabs(&[&a, &b], Some(1), "/obj/lamp", &[]);
        assert_eq!(found.here, vec![use_(&plain, 0, 0), use_(&blue, 1, 3)]);
        assert_eq!(found.elsewhere, vec![use_(&red, 0, 1)]);

        // No current map: everything is elsewhere, but the plain type leads.
        let found = type_prefabs(&[&a], None, "/turf/floor", &[]);
        let floor = Prefab::from_path("/turf/floor");
        assert_eq!(found.here, vec![use_(&floor, 0, 3)]);
        assert!(found.elsewhere.is_empty());
    }
}
