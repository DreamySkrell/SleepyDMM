//! Read-only views of types and prefabs, for the prefabs and variables panels.

use std::collections::HashMap;

use sleepydmm_env::{Environment, VarValue};
use sleepydmm_map::{GridMap, Prefab, format_value};

/// One var of a type or prefab, as the variables panel shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VarRow {
    pub name: String,
    /// The value as written in a map; `(not constant)` for an expression the parser couldn't
    /// evaluate.
    pub value: String,
    /// Set on the map instance itself (prefab vars).
    pub instance: bool,
    /// Declared or set by the type itself rather than inherited.
    pub type_sets: bool,
    /// Declared `tmp`, `const` or `static`: hidden unless asked for, as in StrongDMM.
    pub tmp_const_static: bool,
}

/// Text shown for a var whose value isn't a compile-time constant.
pub const NOT_CONSTANT: &str = "(not constant)";

/// Every var of a prefab: its type's (inherited ones included, built-in vars first), then any
/// instance var the type doesn't have.
pub fn prefab_vars(env: &Environment, prefab: &Prefab) -> Vec<VarRow> {
    let id = env.find(&prefab.path);
    let mut names: Vec<&str> = id.map(|id| env.var_names(id)).unwrap_or_default();
    for name in prefab.vars.keys() {
        if !names.contains(&name.as_str()) {
            names.push(name);
        }
    }
    names
        .into_iter()
        .map(|name| {
            let value = match env.instance_var(prefab, name) {
                VarValue::Value(value) => format_value(value),
                VarValue::NotConstant => NOT_CONSTANT.to_owned(),
                VarValue::Missing => "null".to_owned(),
            };
            VarRow {
                name: name.to_owned(),
                value,
                instance: prefab.vars.contains_key(name),
                type_sets: id.is_some_and(|id| env.sets_var(id, name)),
                tmp_const_static: id.is_some_and(|id| env.is_tmp_const_or_static(id, name)),
            }
        })
        .collect()
}

/// The prefabs of exactly this type used in the maps, with how many times each is placed:
/// the plain type first (even if unused), then the rest by use, most used first.
pub fn type_prefabs<'a>(
    maps: impl IntoIterator<Item = &'a GridMap>,
    path: &str,
) -> Vec<(Prefab, usize)> {
    let plain = Prefab::from_path(path);
    let mut found: Vec<(Prefab, usize)> = vec![(plain.clone(), 0)];
    let mut index: HashMap<String, usize> = HashMap::from([(plain.to_string(), 0)]);
    for map in maps {
        for tile in map.grid().tiles() {
            for prefab in tile.prefabs.iter().filter(|p| p.path == path) {
                let key = prefab.to_string();
                let i = *index.entry(key).or_insert_with(|| {
                    found.push((prefab.clone(), 0));
                    found.len() - 1
                });
                found[i].1 += 1;
            }
        }
    }
    found[1..].sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| a.0.to_string().cmp(&b.0.to_string()))
    });
    found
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

        let found = type_prefabs([&a, &b], "/obj/lamp");
        assert_eq!(
            found,
            vec![(Prefab::from_path("/obj/lamp"), 0), (blue, 3), (red, 1)]
        );
        assert_eq!(
            type_prefabs([&a], "/turf/floor"),
            vec![(Prefab::from_path("/turf/floor"), 3)]
        );
    }
}
