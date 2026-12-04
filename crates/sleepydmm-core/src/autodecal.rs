//! Autodecals: paints a pattern of corner floor decals over a selection, of any shape.
//!
//! A tile has four quarters, each named by the `dir` of the base decal that paints it: north west
//! (1), north east (4), south east (2) and south west (8). A pattern says which quarters of each
//! tile take which colour, and the quarters of one colour become as few decals as possible:
//!
//! - one quarter: the colour's type, with that dir;
//! - two quarters along a side: the colour's type, with the two dirs combined (5, 6, 9, 10);
//! - two opposite quarters: its `diagonal` subtype, dir 2 or 4;
//! - three: its `full` subtype, with the dir of the quarter clockwise from the missing one;
//! - all four: the north and south sides.
//!
//! Selections get no special treatment: whatever is outside them is an edge. Like
//! [`bulk`](crate::bulk), this only builds a [`Transaction`].

use sleepydmm_env::{AutoDecals, Environment, VarValue};
use sleepydmm_map::{Constant, Coord3, GridMap, Prefab, Transaction, is_subtype};

use crate::selection::Selection;
use crate::view::{AtomFilter, Visibility};

const NORTH_WEST: u8 = 1;
const SOUTH_EAST: u8 = 2;
const NORTH_EAST: u8 = 4;
const SOUTH_WEST: u8 = 8;
const ALL: u8 = NORTH_WEST | NORTH_EAST | SOUTH_EAST | SOUTH_WEST;

/// Each quarter, with the step towards its corner of the tile.
const QUARTERS: [(u8, i32, i32); 4] = [
    (NORTH_WEST, -1, 1),
    (NORTH_EAST, 1, 1),
    (SOUTH_EAST, 1, -1),
    (SOUTH_WEST, -1, -1),
];

/// What is painted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pattern {
    /// The quarters along the edges of the selection.
    Borders,
    /// The north west and south east quarters of every tile.
    Checkerboard,
    /// The north east and south west quarters of every tile.
    InverseCheckerboard,
    /// As [`Borders`](Pattern::Borders), the north west and south east quarters in the first
    /// colour and the others in the second.
    TwoColorBorders,
    /// North west in the first colour, south east in the second.
    TwoColorCheckerboard,
    /// North east in the first colour, south west in the second.
    TwoColorInverseCheckerboard,
}

impl Pattern {
    pub const ALL: [Pattern; 6] = [
        Pattern::Borders,
        Pattern::Checkerboard,
        Pattern::InverseCheckerboard,
        Pattern::TwoColorBorders,
        Pattern::TwoColorCheckerboard,
        Pattern::TwoColorInverseCheckerboard,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Pattern::Borders => "Borders",
            Pattern::Checkerboard => "Checkerboard",
            Pattern::InverseCheckerboard => "Inverse checkerboard",
            Pattern::TwoColorBorders => "Two-colour borders",
            Pattern::TwoColorCheckerboard => "Two-colour checkerboard",
            Pattern::TwoColorInverseCheckerboard => "Two-colour inverse checkerboard",
        }
    }

    pub fn two_colors(self) -> bool {
        matches!(
            self,
            Pattern::TwoColorBorders
                | Pattern::TwoColorCheckerboard
                | Pattern::TwoColorInverseCheckerboard
        )
    }

    /// The quarters of a tile in each of the two colours, given those along the selection's edge.
    fn quarters(self, edge: u8) -> [u8; 2] {
        let falling = NORTH_WEST | SOUTH_EAST;
        let rising = NORTH_EAST | SOUTH_WEST;
        match self {
            Pattern::Borders => [edge, 0],
            Pattern::Checkerboard => [falling, 0],
            Pattern::InverseCheckerboard => [rising, 0],
            Pattern::TwoColorBorders => [edge & falling, edge & rising],
            Pattern::TwoColorCheckerboard => [NORTH_WEST, SOUTH_EAST],
            Pattern::TwoColorInverseCheckerboard => [NORTH_EAST, SOUTH_WEST],
        }
    }
}

/// What a run paints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    pub pattern: Pattern,
    /// The types of the two colours, from [`colors`]; one-colour patterns use only the first.
    pub colors: [String; 2],
    /// Remove the decals at or under the config's base from the tiles first.
    pub replace: bool,
}

/// What a run does.
#[derive(Debug, Default)]
pub struct Outcome {
    /// The edit; empty if nothing changes.
    pub transaction: Transaction,
    /// The tiles the edit changes, as it leaves them, to show beforehand.
    pub tiles: Vec<(Coord3, Vec<Prefab>)>,
    /// Decals the pattern places.
    pub added: usize,
    /// Decals that were there and are removed, to be replaced.
    pub removed: usize,
    /// Decals that would be removed, left alone because the view hides them.
    pub hidden: usize,
}

/// A colour the codebase lacks, or lacks a subtype of.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the codebase has no {0}")]
pub struct MissingType(pub String);

/// The colours that can be painted: the types right under the config's base that have both the
/// diagonal and the full subtype, sorted.
pub fn colors(env: &Environment, rules: &AutoDecals) -> Vec<String> {
    let Some(base) = env.find(&rules.base) else {
        return Vec::new();
    };
    let mut colors: Vec<String> = env
        .children(base)
        .iter()
        .map(|&child| env.path(child))
        .filter(|path| missing_subtype(env, rules, path).is_none())
        .map(str::to_owned)
        .collect();
    colors.sort();
    colors
}

/// The first of `color` and its two subtypes that the codebase lacks.
fn missing_subtype(env: &Environment, rules: &AutoDecals, color: &str) -> Option<String> {
    [
        color.to_owned(),
        format!("{color}/{}", rules.diagonal),
        format!("{color}/{}", rules.full),
    ]
    .into_iter()
    .find(|path| env.find(path).is_none())
}

/// Paints `options`'s pattern over the selected tiles. Existing decals the view hides are left
/// alone, even when replacing.
pub fn autodecal(
    map: &GridMap,
    env: &Environment,
    rules: &AutoDecals,
    selection: &Selection,
    visibility: &Visibility,
    atom_filter: &AtomFilter,
    options: &Options,
) -> Result<Outcome, MissingType> {
    let used = if options.pattern.two_colors() { 2 } else { 1 };
    for color in &options.colors[..used] {
        if let Some(path) = missing_subtype(env, rules, color) {
            return Err(MissingType(path));
        }
    }
    let mut outcome = Outcome::default();
    for coord in selection.tiles() {
        let Some(tile) = map.grid().get(coord) else {
            continue;
        };
        let quarters = options.pattern.quarters(edge(selection, coord));
        let new: Vec<Prefab> = quarters
            .into_iter()
            .zip(&options.colors)
            .flat_map(|(quarters, color)| decals(env, rules, color, quarters))
            .collect();

        let mut prefabs = Vec::with_capacity(tile.prefabs.len() + new.len());
        // New decals go where the old ones were, or after those that stay. Without any they go
        // first, so that whatever else is on the tile draws over them.
        let mut at = None;
        for (index, prefab) in tile.prefabs.iter().enumerate() {
            if is_subtype(&prefab.path, &rules.base) {
                if options.replace {
                    let shown = visibility.is_visible(&prefab.path)
                        && !atom_filter.hides(coord, index, &prefab.path);
                    if shown {
                        at.get_or_insert(prefabs.len());
                        outcome.removed += 1;
                        continue;
                    }
                    outcome.hidden += 1;
                } else {
                    at = Some(prefabs.len() + 1);
                }
            }
            prefabs.push(prefab.clone());
        }
        outcome.added += new.len();
        let at = at.unwrap_or(0);
        prefabs.splice(at..at, new);
        if prefabs != tile.prefabs {
            outcome.tiles.push((coord, prefabs.clone()));
            outcome.transaction.set_tile(coord, prefabs);
        }
    }
    Ok(outcome)
}

/// The quarters of a selected tile that lie along the selection's edge: those with a side on it,
/// and those whose corner is all that touches the outside, as at the bend of an L.
fn edge(selection: &Selection, coord: Coord3) -> u8 {
    let outside =
        |dx: i32, dy: i32| !selection.contains(Coord3::new(coord.x + dx, coord.y + dy, coord.z));
    QUARTERS
        .iter()
        .filter(|&&(_, dx, dy)| outside(dx, 0) || outside(0, dy) || outside(dx, dy))
        .fold(0, |edge, &(quarter, ..)| edge | quarter)
}

/// The decals of one colour that paint `quarters`.
fn decals(env: &Environment, rules: &AutoDecals, color: &str, quarters: u8) -> Vec<Prefab> {
    let decal = |subtype: Option<&str>, dir: u8| {
        let path = match subtype {
            Some(subtype) => format!("{color}/{subtype}"),
            None => color.to_owned(),
        };
        let default = env
            .find(&path)
            .and_then(|id| match env.type_var(id, "dir") {
                VarValue::Value(value) => value.to_int(),
                _ => None,
            })
            .unwrap_or(sleepydmm_env::SOUTH);
        let mut prefab = Prefab::from_path(&path);
        if i32::from(dir) != default {
            prefab
                .vars
                .insert("dir".to_owned(), Constant::Float(f32::from(dir)));
        }
        prefab
    };
    match quarters.count_ones() {
        0 => Vec::new(),
        2 if quarters == NORTH_WEST | SOUTH_EAST => vec![decal(Some(&rules.diagonal), SOUTH_EAST)],
        2 if quarters == NORTH_EAST | SOUTH_WEST => vec![decal(Some(&rules.diagonal), NORTH_EAST)],
        1 | 2 => vec![decal(None, quarters)],
        3 => {
            let dir = match ALL & !quarters {
                NORTH_WEST => NORTH_EAST,
                NORTH_EAST => SOUTH_EAST,
                SOUTH_EAST => SOUTH_WEST,
                _ => NORTH_WEST,
            };
            vec![decal(Some(&rules.full), dir)]
        }
        _ => vec![
            decal(None, NORTH_WEST | NORTH_EAST),
            decal(None, SOUTH_WEST | SOUTH_EAST),
        ],
    }
}
