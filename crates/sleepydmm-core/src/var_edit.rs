//! Editing vars from the variables panel, as StrongDMM's (`cpvareditor`).
//!
//! In instance mode an edit changes one atom on the map; in prefab mode it changes every copy of
//! the prefab on the map at once. Either way the new value is typed as it is written in a map,
//! and a value equal to the type's default removes the var.

use sleepydmm_env::Environment;
use sleepydmm_map::{
    Changes, Constant, EditError, GridMap, ParseValueError, Prefab, Transaction, parse_value,
};

use crate::Document;
use crate::tile_edit::{set_var, type_default};
use crate::tools::AtomRef;

/// Vars BYOND manages itself, which a map can't usefully set. StrongDMM leaves them out of its
/// variables panel (`cpvareditor/collect.go`).
pub const BUILT_IN_VARS: [&str; 22] = [
    "type",
    "parent_type",
    "vars",
    "x",
    "y",
    "z",
    "loc",
    "locs",
    "pixloc",
    "maptext",
    "maptext_width",
    "maptext_height",
    "maptext_x",
    "maptext_y",
    "verbs",
    "appearance",
    "vis_locs",
    "vis_contents",
    "bounds",
    "particles",
    "render_source",
    "render_target",
];

/// What to do to a var.
#[derive(Debug, Clone, PartialEq)]
pub enum VarChange {
    /// Set it to this value (removes it if that is the type's default).
    Set(Constant),
    /// Remove it, so the type's value applies.
    Reset,
}

/// Reads a value typed into the variables panel. Empty text is `null`, and an unclosed string or
/// list is closed, as StrongDMM does (`correctVarIssue`).
pub fn parse_var_text(text: &str) -> Result<Constant, ParseValueError> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(Constant::Null(None));
    }
    let closed = if text.starts_with('"') && (text.len() == 1 || !text.ends_with('"')) {
        format!("{text}\"")
    } else if text.starts_with("list(") && !text.ends_with(')') {
        format!("{text})")
    } else {
        text.to_owned()
    };
    parse_value(&closed)
}

/// `prefab` with `change` made to its var `name`.
pub fn change_var(env: &Environment, prefab: &Prefab, name: &str, change: VarChange) -> Prefab {
    let mut out = prefab.clone();
    match change {
        VarChange::Set(value) => {
            let default = type_default(env, prefab, name);
            set_var(&mut out, name, value, default.as_ref());
        }
        VarChange::Reset => {
            out.vars.shift_remove(name);
        }
    }
    out
}

/// True if the prefab sets `name` to something other than its type's value.
pub fn is_modified(env: &Environment, prefab: &Prefab, name: &str) -> bool {
    match (prefab.vars.get(name), type_default(env, prefab, name)) {
        (Some(value), Some(default)) => *value != default,
        (Some(_), None) => true,
        (None, _) => false,
    }
}

/// Replaces the atom with `prefab` (an instance-mode edit), as one undo step named `name`.
/// Returns the atom as it is now, or `None` if it was no longer on the map (nothing changes then).
pub fn edit_instance(
    doc: &mut Document,
    atom: &AtomRef,
    prefab: Prefab,
    name: &str,
) -> Result<Option<(AtomRef, Changes)>, EditError> {
    if !atom.is_current(doc.map()) {
        return Ok(None);
    }
    let mut prefabs = doc
        .map()
        .grid()
        .get(atom.coord)
        .expect("checked")
        .prefabs
        .clone();
    prefabs[atom.index] = prefab.clone();
    let mut tx = Transaction::new();
    tx.set_tile(atom.coord, prefabs);
    let changes = doc.apply(name, tx)?;
    let atom = AtomRef {
        prefab,
        ..atom.clone()
    };
    Ok(Some((atom, changes)))
}

/// Replaces every copy of `old` on the map with `new` (a prefab-mode edit, StrongDMM's
/// `ReplacePrefab`). Copies are equal prefabs: the same path and vars.
pub fn replace_prefab(map: &GridMap, old: &Prefab, new: &Prefab) -> Transaction {
    let mut tx = Transaction::new();
    for (coord, tile) in map.grid().iter() {
        if tile.prefabs.contains(old) {
            let prefabs = tile
                .prefabs
                .iter()
                .map(|p| if p == old { new.clone() } else { p.clone() })
                .collect();
            tx.set_tile(coord, prefabs);
        }
    }
    tx
}

/// [`replace_prefab`] on a document, as one undo step named `name` (nothing if there are no
/// copies).
pub fn edit_prefab(
    doc: &mut Document,
    old: &Prefab,
    new: &Prefab,
    name: &str,
) -> Result<Changes, EditError> {
    let tx = replace_prefab(doc.map(), old, new);
    if tx.is_empty() {
        return Ok(Changes::default());
    }
    doc.apply(name, tx)
}

/// `prefab` without the vars set to their type's value, or `None` if it has none (StrongDMM's
/// "sanitize variables"). Vars whose type value isn't a constant, and prefabs of types the
/// codebase lacks, are left alone.
pub fn sanitized(env: &Environment, prefab: &Prefab) -> Option<Prefab> {
    if prefab.vars.is_empty() {
        return None;
    }
    let mut out = prefab.clone();
    out.vars
        .retain(|name, value| type_default(env, prefab, name).as_ref() != Some(value));
    (out.vars.len() != prefab.vars.len()).then_some(out)
}

/// Removes every instance var on the map that is set to its type's value.
pub fn sanitize(map: &GridMap, env: &Environment) -> Transaction {
    let mut tx = Transaction::new();
    let mut seen = std::collections::HashMap::new();
    for (coord, tile) in map.grid().iter() {
        let mut changed = false;
        let prefabs: Vec<Prefab> = tile
            .prefabs
            .iter()
            .map(|prefab| {
                let clean = seen
                    .entry(prefab.clone())
                    .or_insert_with(|| sanitized(env, prefab))
                    .clone();
                changed |= clean.is_some();
                clean.unwrap_or_else(|| prefab.clone())
            })
            .collect();
        if changed {
            tx.set_tile(coord, prefabs);
        }
    }
    tx
}

/// [`sanitize`] on a document, as its own undo step, as StrongDMM does on save.
pub fn sanitize_document(doc: &mut Document, env: &Environment) -> Result<Changes, EditError> {
    let tx = sanitize(doc.map(), env);
    doc.apply("Sanitize Variables", tx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_text() {
        assert_eq!(parse_var_text("  ").unwrap(), Constant::Null(None));
        assert_eq!(parse_var_text("5").unwrap(), Constant::Float(5.0));
        assert_eq!(parse_var_text("\"lamp").unwrap(), Constant::string("lamp"));
        assert_eq!(parse_var_text("\"").unwrap(), Constant::string(""));
        assert_eq!(
            parse_var_text("list(1, 2").unwrap(),
            parse_value("list(1, 2)").unwrap()
        );
        assert!(parse_var_text("5 6").is_err());
        assert_eq!(
            parse_var_text("list(").unwrap(),
            parse_value("list()").unwrap()
        );
        assert!(parse_var_text("5 +").is_err());
    }
}
