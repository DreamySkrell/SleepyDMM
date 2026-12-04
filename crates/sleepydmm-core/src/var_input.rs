//! Inputs of the variables panel beyond the text box: a list of dirs for `dir`, a colour picker
//! for `color`, and dragging for `pixel_x` and `pixel_y`.
//!
//! The picker and the dragging change the map as they go and make one undo step ([`LiveEdit`]).

use sleepydmm_env::{Environment, parse_color};
use sleepydmm_map::{Constant, Coord3, EditError, GridMap, Prefab, Transaction};

use crate::Document;
use crate::inspect::VarRow;
use crate::tools::AtomRef;
use crate::var_edit::{VarChange, change_var, parse_var_text};

/// The extra input a var gets.
#[derive(Debug, Clone, PartialEq)]
pub enum VarInput {
    /// `dir`, with its value if it is a whole number.
    Dir(Option<i32>),
    /// `color` holding a hex colour (`Some`) or nothing.
    Color(Option<[u8; 3]>),
    /// `pixel_x` or `pixel_y`.
    Pixels(f32),
}

/// The extra input of a var's row, if it has one: only for vars a map can set, and only for
/// values the input can show. Other values are edited as text.
pub fn var_input(row: &VarRow) -> Option<VarInput> {
    if row.read_only || !matches!(row.name.as_str(), "dir" | "color" | "pixel_x" | "pixel_y") {
        return None;
    }
    let value = parse_var_text(&row.value).ok();
    let number = match &value {
        Some(Constant::Float(number)) => Some(*number),
        Some(Constant::Null(_)) => Some(0.0),
        _ => None,
    };
    match row.name.as_str() {
        "dir" => Some(VarInput::Dir(
            number.filter(|n| n.fract() == 0.0).map(|n| n as i32),
        )),
        "color" => match value? {
            Constant::Null(_) => Some(VarInput::Color(None)),
            value => {
                let text = value.as_str()?;
                text.starts_with('#')
                    .then(|| parse_color(text))?
                    .map(|rgb| VarInput::Color(Some(rgb)))
            }
        },
        _ => number.map(VarInput::Pixels),
    }
}

/// Dirs clockwise from south, so that stepping forward turns clockwise.
const CARDINALS: [i32; 4] = [2, 8, 1, 4];
const ALL_DIRS: [i32; 8] = [2, 10, 8, 9, 1, 5, 4, 6];
const SOUTH_ONLY: [i32; 1] = [2];

/// The dirs of an icon state with `count` of them (1, 4 or 8).
pub fn dirs(count: u32) -> &'static [i32] {
    match count {
        8.. => &ALL_DIRS,
        4..=7 => &CARDINALS,
        _ => &SOUTH_ONLY,
    }
}

/// A dir with its arrow and name, as `↓ S (2)`; just the number if it isn't one of the eight.
pub fn dir_label(dir: i32) -> String {
    let (arrow, name) = match dir {
        1 => ("↑", "N"),
        2 => ("↓", "S"),
        4 => ("→", "E"),
        8 => ("←", "W"),
        5 => ("↗", "NE"),
        6 => ("↘", "SE"),
        9 => ("↖", "NW"),
        10 => ("↙", "SW"),
        _ => return dir.to_string(),
    };
    format!("{arrow} {name} ({dir})")
}

/// The dir after (`forward`, clockwise) or before `current` among those of an icon state with
/// `count` dirs. From a dir that isn't among them, the first or the last.
pub fn step_dir(current: Option<i32>, count: u32, forward: bool) -> i32 {
    let dirs = dirs(count);
    let len = dirs.len();
    let at = current.and_then(|current| dirs.iter().position(|&d| d == current));
    let next = match (at, forward) {
        (Some(at), true) => (at + 1) % len,
        (Some(at), false) => (at + len - 1) % len,
        (None, true) => 0,
        (None, false) => len - 1,
    };
    dirs[next]
}

/// The value of a picked colour: `"#rrggbb"`, keeping the alpha digits of the value it replaces
/// (`old`, as written) if that had any.
pub fn color_value(old: &str, rgb: [u8; 3]) -> Constant {
    let old = parse_var_text(old).ok();
    let alpha = old
        .as_ref()
        .and_then(Constant::as_str)
        .and_then(|text| text.strip_prefix('#'))
        .filter(|hex| hex.is_ascii())
        .and_then(|hex| match hex.len() {
            4 => Some(hex[3..].repeat(2)),
            8 => Some(hex[6..].to_owned()),
            _ => None,
        })
        .unwrap_or_default();
    let [r, g, b] = rgb;
    Constant::string(format!("#{r:02x}{g:02x}{b:02x}{alpha}"))
}

/// A pixel offset dragged `distance` pixels from `start`, in whole steps.
pub fn dragged_pixels(start: f32, distance: f32) -> Constant {
    Constant::Float(start + distance.round())
}

/// One var of some atoms changing as an input is worked, as a single undo step.
///
/// The atoms are chosen when it starts, so a value passing through that of another prefab doesn't
/// pick up that prefab's copies. Anything else that commits the document (undo, save, a tool)
/// ends it: what it had changed by then is already its own step.
#[derive(Debug)]
pub struct LiveEdit {
    var: String,
    /// The prefab as it was at the start, and as it is now.
    start: Prefab,
    prefab: Prefab,
    atoms: Vec<(Coord3, usize)>,
    /// The document's edit in progress that holds the changes, once there are any.
    edit: Option<u64>,
}

impl LiveEdit {
    /// Changes the var of one atom (instance mode).
    pub fn instance(atom: &AtomRef, var: &str) -> LiveEdit {
        LiveEdit::new(atom.prefab.clone(), var, vec![(atom.coord, atom.index)])
    }

    /// Changes the var of every copy of `prefab` on `map` (prefab mode). Without a map, only
    /// the prefab changes.
    pub fn copies(map: Option<&GridMap>, prefab: &Prefab, var: &str) -> LiveEdit {
        let atoms = map
            .into_iter()
            .flat_map(|map| map.grid().iter())
            .flat_map(|(coord, tile)| {
                let copies = tile.prefabs.iter().enumerate();
                copies
                    .filter(|(_, p)| *p == prefab)
                    .map(move |(index, _)| (coord, index))
            })
            .collect();
        LiveEdit::new(prefab.clone(), var, atoms)
    }

    fn new(prefab: Prefab, var: &str, atoms: Vec<(Coord3, usize)>) -> LiveEdit {
        LiveEdit {
            var: var.to_owned(),
            start: prefab.clone(),
            prefab,
            atoms,
            edit: None,
        }
    }

    pub fn var(&self) -> &str {
        &self.var
    }

    /// The prefab as it is now.
    pub fn prefab(&self) -> &Prefab {
        &self.prefab
    }

    /// True once the var differs from how it was at the start.
    pub fn is_changed(&self) -> bool {
        self.prefab != self.start
    }

    /// Sets the var (the type's default removes it). Returns false, changing nothing, if the
    /// edit is over: something else committed the document, or the atoms are no longer there.
    /// `doc` must be the same document every time.
    pub fn set(
        &mut self,
        env: &Environment,
        doc: Option<&mut Document>,
        name: &str,
        value: Constant,
    ) -> Result<bool, EditError> {
        let new = change_var(env, &self.start, &self.var, VarChange::Set(value));
        if self.edit.is_some() && doc.as_ref().and_then(|doc| doc.edit_id()) != self.edit {
            return Ok(false);
        }
        if new == self.prefab {
            return Ok(true);
        }
        let Some(doc) = doc.filter(|_| !self.atoms.is_empty()) else {
            self.prefab = new;
            return Ok(true);
        };
        let mut tiles: Vec<(Coord3, Vec<Prefab>)> = Vec::new();
        for &(coord, index) in &self.atoms {
            if tiles.last().is_none_or(|(last, _)| *last != coord) {
                let Some(tile) = doc.map().grid().get(coord) else {
                    return Ok(false);
                };
                tiles.push((coord, tile.prefabs.clone()));
            }
            let (_, prefabs) = tiles.last_mut().expect("just pushed");
            match prefabs.get_mut(index) {
                Some(prefab) if *prefab == self.prefab => *prefab = new.clone(),
                _ => return Ok(false),
            }
        }
        let mut tx = Transaction::new();
        for (coord, prefabs) in tiles {
            tx.set_tile(coord, prefabs);
        }
        if self.edit.is_none() {
            doc.begin(name);
            self.edit = doc.edit_id();
        }
        doc.edit(tx)?;
        self.prefab = new;
        Ok(true)
    }

    /// Ends the edit, making it one undo step, or none if the var is back where it started.
    pub fn finish(self, doc: Option<&mut Document>) {
        if let Some(doc) = doc
            && self.edit.is_some()
            && doc.edit_id() == self.edit
        {
            if self.is_changed() {
                doc.commit();
            } else {
                doc.cancel();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(name: &str, value: &str) -> Option<VarInput> {
        var_input(&VarRow {
            name: name.to_owned(),
            value: value.to_owned(),
            default: "null".to_owned(),
            instance: false,
            modified: false,
            type_sets: false,
            tmp_const_static: false,
            read_only: false,
            declared_by: None,
        })
    }

    #[test]
    fn which_vars_get_inputs() {
        assert_eq!(input("dir", "4"), Some(VarInput::Dir(Some(4))));
        assert_eq!(input("dir", "NORTH + 1"), Some(VarInput::Dir(None)));
        assert_eq!(input("color", "null"), Some(VarInput::Color(None)));
        assert_eq!(
            input("color", "\"#102030\""),
            Some(VarInput::Color(Some([16, 32, 48])))
        );
        // Named colours and matrices are text only, and so are other colour vars.
        assert_eq!(input("color", "\"red\""), None);
        assert_eq!(input("color", "list(1, 0, 0)"), None);
        assert_eq!(input("light_color", "\"#fff\""), None);
        assert_eq!(input("pixel_x", "-8"), Some(VarInput::Pixels(-8.0)));
        assert_eq!(input("pixel_y", "null"), Some(VarInput::Pixels(0.0)));
        assert_eq!(input("pixel_y", "\"up\""), None);
        assert_eq!(input("layer", "3"), None);
    }

    #[test]
    fn dirs_turn_clockwise() {
        let turn = |from, count| step_dir(Some(from), count, true);
        assert_eq!(
            [turn(2, 4), turn(8, 4), turn(1, 4), turn(4, 4)],
            [8, 1, 4, 2]
        );
        assert_eq!(turn(2, 8), 10);
        assert_eq!(step_dir(Some(2), 8, false), 6);
        // A diagonal isn't among four dirs.
        assert_eq!(turn(5, 4), 2);
        assert_eq!(step_dir(None, 4, false), 4);
        assert_eq!(turn(2, 1), 2);
        assert_eq!(dir_label(10), "↙ SW (10)");
        assert_eq!(dir_label(3), "3");
    }

    #[test]
    fn picked_colours() {
        let picked = |old| color_value(old, [1, 171, 255]);
        assert_eq!(picked("null"), Constant::string("#01abff"));
        assert_eq!(picked("\"#FFF\""), Constant::string("#01abff"));
        assert_eq!(picked("\"#00000080\""), Constant::string("#01abff80"));
        assert_eq!(picked("\"#0008\""), Constant::string("#01abff88"));
    }
}
