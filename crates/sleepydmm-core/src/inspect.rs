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
    names
        .into_iter()
        .filter(|name| !BUILT_IN_VARS.contains(name) || prefab.vars.contains_key(*name))
        .map(|name| var_row(env, prefab, name))
        .collect()
}

/// The vars set on a prefab (its instance vars), in its order: what the tile inspector lists.
pub fn instance_vars(env: &Environment, prefab: &Prefab) -> Vec<VarRow> {
    (prefab.vars.keys())
        .map(|name| var_row(env, prefab, name))
        .collect()
}

/// The row of the var `name` of `prefab`.
fn var_row(env: &Environment, prefab: &Prefab, name: &str) -> VarRow {
    let id = env.find(&prefab.path);
    let text = |value: VarValue| match value {
        VarValue::Value(value) => format_value(value),
        VarValue::NotConstant => NOT_CONSTANT.to_owned(),
        VarValue::Missing => "null".to_owned(),
    };
    VarRow {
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
    }
}

/// What the variables panel lists, and how.
#[derive(Debug, Clone, Copy)]
pub struct VarListing<'a> {
    /// Pinned vars in a section of their own at the top; otherwise they are listed in their
    /// place among the others.
    pub pins_first: bool,
    /// Vars set on the instance or prefab in a section of their own, after the pinned ones.
    pub modified_first: bool,
    /// Leave out vars not set on the instance or prefab (pinned ones are listed anyway).
    pub hide_unmodified: bool,
    /// Also `tmp`, `const` and `static` vars (pinned or set ones are listed anyway).
    pub show_tmp: bool,
    /// Group vars by the type that declares them.
    pub by_type: bool,
    /// Pinned vars, listed first in this order.
    pub pins: &'a [String],
    /// Only var names containing this, case ignored.
    pub name_filter: &'a str,
    /// When grouping by type, only types containing this, case ignored.
    pub type_filter: &'a str,
}

impl Default for VarListing<'_> {
    fn default() -> Self {
        VarListing {
            pins_first: true,
            modified_first: false,
            hide_unmodified: false,
            show_tmp: false,
            by_type: false,
            pins: &[],
            name_filter: "",
            type_filter: "",
        }
    }
}

/// A line of the variables list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VarLine {
    /// A section's title: Pinned, Modified, then Unmodified (or Other, when the modified vars
    /// aren't listed apart).
    Section(String),
    /// Space before a section: a bigger one before the last.
    Break { big: bool },
    /// The title of a group of vars declared by one type.
    Header(String),
    /// The var row at this index.
    Row(usize),
    /// A pinned var the prefab doesn't have.
    Missing(String),
}

/// The lines of the variables list for these rows. With `pins_first`, pinned vars come first,
/// whatever the toggles and the type filter say, and those the prefab lacks come last among them.
/// With `modified_first`, the vars set on the instance or prefab come next. The rest follow,
/// grouped by declaring type if asked: the type's own vars first, then its parents', then
/// instance-only ones.
pub fn var_lines(rows: &[VarRow], listing: &VarListing) -> Vec<VarLine> {
    let name_filter = listing.name_filter.to_lowercase();
    let named = |name: &str| name.to_lowercase().contains(&name_filter);
    let mut pinned = Vec::new();
    let mut missing = Vec::new();
    if listing.pins_first {
        for pin in listing.pins.iter().filter(|pin| named(pin)) {
            match rows.iter().position(|row| row.name == *pin) {
                Some(index) => pinned.push(index),
                None => missing.push(pin.clone()),
            }
        }
    }
    let (modified, rest): (Vec<usize>, Vec<usize>) = (0..rows.len())
        .filter(|&i| {
            let row = &rows[i];
            let pin = listing.pins.contains(&row.name);
            !pinned.contains(&i)
                && (listing.show_tmp || !row.tmp_const_static || row.instance || pin)
                && (!listing.hide_unmodified || row.instance || pin)
                && named(&row.name)
        })
        .partition(|&i| listing.modified_first && rows[i].instance);

    let mut lines = Vec::new();
    if !pinned.is_empty() || !missing.is_empty() {
        lines.push(VarLine::Section("Pinned".to_owned()));
        lines.extend(pinned.into_iter().map(VarLine::Row));
        lines.extend(missing.into_iter().map(VarLine::Missing));
    }
    if !modified.is_empty() {
        if !lines.is_empty() {
            lines.push(VarLine::Break { big: false });
        }
        lines.push(VarLine::Section("Modified".to_owned()));
        lines.extend(modified.into_iter().map(VarLine::Row));
    }
    // The rest gets a title only below other sections, and only if it lists something.
    let mut last_section = (!lines.is_empty()).then(|| {
        let title = if listing.modified_first {
            "Unmodified"
        } else {
            "Other"
        };
        [
            VarLine::Break { big: true },
            VarLine::Section(title.to_owned()),
        ]
    });
    if !listing.by_type {
        if !rest.is_empty() {
            lines.extend(last_section.into_iter().flatten());
        }
        lines.extend(rest.into_iter().map(VarLine::Row));
        return lines;
    }
    let mut groups: Vec<Option<&str>> = Vec::new();
    for row in rows {
        let group = row.declared_by.as_deref();
        if !groups.contains(&group) {
            groups.push(group);
        }
    }
    groups.sort_by_key(|group| group.is_none());
    let declared = groups.iter().filter(|g| g.is_some()).count();
    groups[..declared].reverse();
    let type_filter = listing.type_filter.to_lowercase();
    for group in groups {
        let title = group.unwrap_or("Instance only");
        if !title.to_lowercase().contains(&type_filter) {
            continue;
        }
        let indexes: Vec<usize> = rest
            .iter()
            .copied()
            .filter(|&i| rows[i].declared_by.as_deref() == group)
            .collect();
        if !indexes.is_empty() {
            lines.extend(last_section.take().into_iter().flatten());
            lines.push(VarLine::Header(format!("{title} ({})", indexes.len())));
            lines.extend(indexes.into_iter().map(VarLine::Row));
        }
    }
    lines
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

    fn row(name: &str, declared_by: Option<&str>) -> VarRow {
        VarRow {
            name: name.to_owned(),
            value: "null".to_owned(),
            default: "null".to_owned(),
            instance: false,
            modified: false,
            type_sets: false,
            tmp_const_static: false,
            read_only: false,
            declared_by: declared_by.map(str::to_owned),
        }
    }

    /// Rows `color`, `dir` (set on the instance), `name`, `secret` (tmp) and `extra` (instance
    /// only).
    fn rows() -> Vec<VarRow> {
        let mut rows = vec![
            row("color", Some("/atom")),
            row("dir", Some("/atom")),
            row("name", Some("/obj")),
            row("secret", Some("/obj")),
            row("extra", None),
        ];
        rows[1].instance = true;
        rows[3].tmp_const_static = true;
        rows[4].instance = true;
        rows
    }

    /// The lines as text: `# title`, a var's name, or `name?` for a missing pin.
    fn listed(listing: VarListing) -> Vec<String> {
        let rows = rows();
        var_lines(&rows, &listing)
            .into_iter()
            .map(|line| match line {
                VarLine::Section(title) => format!("## {title}"),
                VarLine::Break { big: false } => "-".to_owned(),
                VarLine::Break { big: true } => "--".to_owned(),
                VarLine::Header(title) => format!("# {title}"),
                VarLine::Row(i) => rows[i].name.clone(),
                VarLine::Missing(name) => format!("{name}?"),
            })
            .collect()
    }

    fn pins(names: &[&str]) -> Vec<String> {
        names.iter().map(|&n| n.to_owned()).collect()
    }

    #[test]
    fn vars_without_pins() {
        let all = listed(VarListing::default());
        assert_eq!(all, ["color", "dir", "name", "extra"]);
        let modified = listed(VarListing {
            modified_first: true,
            ..Default::default()
        });
        assert_eq!(
            modified,
            [
                "## Modified",
                "dir",
                "extra",
                "--",
                "## Unmodified",
                "color",
                "name"
            ]
        );
    }

    #[test]
    fn pins_are_listed_whatever_the_toggles_say() {
        let pins = pins(&["absent", "color", "dir", "secret"]);
        let lines = listed(VarListing {
            modified_first: true,
            pins: &pins,
            ..Default::default()
        });
        assert_eq!(
            lines,
            [
                "## Pinned",
                "color",
                "dir",
                "secret",
                "absent?",
                "-",
                "## Modified",
                "extra",
                "--",
                "## Unmodified",
                "name"
            ]
        );
        // The name filter still applies to them.
        let lines = listed(VarListing {
            pins: &pins,
            name_filter: "SE",
            ..Default::default()
        });
        assert_eq!(lines, ["## Pinned", "secret", "absent?"]);
    }

    #[test]
    fn unmodified_hidden() {
        let pins = pins(&["color"]);
        let lines = listed(VarListing {
            modified_first: true,
            hide_unmodified: true,
            pins: &pins,
            ..Default::default()
        });
        assert_eq!(
            lines,
            ["## Pinned", "color", "-", "## Modified", "dir", "extra"]
        );
        // Pinned vars in their place are still listed.
        let lines = listed(VarListing {
            pins_first: false,
            hide_unmodified: true,
            pins: &pins,
            ..Default::default()
        });
        assert_eq!(lines, ["color", "dir", "extra"]);
    }

    #[test]
    fn pins_in_their_place() {
        let pins = pins(&["absent", "name", "secret"]);
        let lines = listed(VarListing {
            pins_first: false,
            pins: &pins,
            ..Default::default()
        });
        // A pinned tmp var is still listed; a missing one isn't.
        assert_eq!(lines, ["color", "dir", "name", "secret", "extra"]);
        let lines = listed(VarListing {
            pins_first: false,
            modified_first: true,
            pins: &pins,
            ..Default::default()
        });
        assert_eq!(
            lines,
            [
                "## Modified",
                "dir",
                "extra",
                "--",
                "## Unmodified",
                "color",
                "name",
                "secret"
            ]
        );
    }

    #[test]
    fn modified_lead_the_groups_by_type() {
        let lines = listed(VarListing {
            by_type: true,
            modified_first: true,
            ..Default::default()
        });
        assert_eq!(
            lines,
            [
                "## Modified",
                "dir",
                "extra",
                "--",
                "## Unmodified",
                "# /obj (1)",
                "name",
                "# /atom (1)",
                "color"
            ]
        );
    }

    #[test]
    fn pins_lead_the_groups_by_type() {
        let pins = pins(&["name", "absent"]);
        let listing = VarListing {
            by_type: true,
            pins: &pins,
            ..Default::default()
        };
        assert_eq!(
            listed(listing),
            [
                "## Pinned",
                "name",
                "absent?",
                "--",
                "## Other",
                "# /atom (2)",
                "color",
                "dir",
                "# Instance only (1)",
                "extra"
            ]
        );
        // The type filter leaves the pins alone.
        let filtered = listed(VarListing {
            type_filter: "instance",
            ..listing
        });
        assert_eq!(
            filtered,
            [
                "## Pinned",
                "name",
                "absent?",
                "--",
                "## Other",
                "# Instance only (1)",
                "extra"
            ]
        );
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
