//! Autopipe and autowire: marker atoms become the pipes or cables that join what is around them,
//! as Aurora's `rust/bapi` tools do, with the rules of the codebase config.
//!
//! Only markers on the tiles in scope that the view shows are replaced, but every atom around them
//! is read, so a part of a map joins up with the rest. Neighbours are judged as the map was before
//! the run. Like [`bulk`](crate::bulk), these only build a [`Transaction`].

mod network;
mod pipes;
mod route;
mod wire_route;
pub(crate) mod wires;

use sleepydmm_env::{Environment, VarValue};
use sleepydmm_map::{Constant, Coord3, GridMap, Prefab, Transaction};

use crate::selection::Selection;
use crate::view::{AtomFilter, Visibility};

pub use network::{Plan, Target};
pub use pipes::{PipeSkip, autopipe, pipe_families};
pub use route::{RouteOptions, route};
pub use wire_route::{WireOptions, wire_route};
pub use wires::{autowire, cable_markers};

/// A kind of pipe or cable that a run can be limited by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    /// What the run is told to skip it by.
    pub key: String,
    pub label: String,
    /// The `color` var of its type, if it has one.
    pub color: Option<String>,
}

pub(crate) const NORTH: u8 = 1;
pub(crate) const SOUTH: u8 = 2;
pub(crate) const EAST: u8 = 4;
pub(crate) const WEST: u8 = 8;

/// The sides of a tile, with the step to the neighbour there.
const SIDES: [(u8, i32, i32); 4] = [(NORTH, 0, 1), (SOUTH, 0, -1), (EAST, 1, 0), (WEST, -1, 0)];

/// The direction opposite a cardinal one.
pub(crate) fn opposite(dir: u8) -> u8 {
    match dir {
        NORTH => SOUTH,
        SOUTH => NORTH,
        EAST => WEST,
        WEST => EAST,
        _ => 0,
    }
}

/// Which markers a run replaces.
pub struct Scope<'a> {
    /// Only markers on these tiles; every tile of every z-level if `None`.
    pub tiles: Option<&'a Selection>,
    /// Markers of hidden types are left alone: the mapper couldn't see what happens to them.
    pub visibility: &'a Visibility,
    /// So are atoms the view hides one by one.
    pub atom_filter: &'a AtomFilter,
}

impl Scope<'_> {
    fn covers(&self, coord: Coord3) -> bool {
        self.tiles.is_none_or(|tiles| tiles.contains(coord))
    }

    fn shows(&self, coord: Coord3, index: usize, path: &str) -> bool {
        self.visibility.is_visible(path) && !self.atom_filter.hides(coord, index, path)
    }
}

/// Why an atom was left for the mapper to look at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// Nothing around it connects to it.
    Unconnected,
    /// The codebase lacks the type it would become.
    MissingType(String),
    /// A pipe that shares some sides with what a marker beside it on the tile becomes, but has
    /// others too.
    Overlap,
    /// No route can reach it within the tiles it was given.
    Unroutable,
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Problem::Unconnected => f.write_str("nothing to connect to"),
            Problem::MissingType(what) => write!(f, "the codebase has no {what}"),
            Problem::Overlap => f.write_str("overlaps the new pipe"),
            Problem::Unroutable => f.write_str("no route to it on the selected tiles"),
        }
    }
}

/// An atom left for the mapper to look at: a marker that couldn't be replaced, or what is in a
/// replaced one's way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unresolved {
    pub coord: Coord3,
    pub path: String,
    pub problem: Problem,
}

/// What a run does.
#[derive(Debug, Default)]
pub struct Outcome {
    /// The edit; empty if nothing changes.
    pub transaction: Transaction,
    /// Markers that become something else.
    pub replaced: usize,
    /// Atoms removed as redundant beside what a marker becomes.
    pub removed: usize,
    /// New pipes or cables laid by routing.
    pub laid: usize,
    /// Pipes routing gave another side.
    pub reshaped: usize,
    pub unresolved: Vec<Unresolved>,
    /// Atoms in scope that would be changed or reported, left alone because the view hides them.
    pub hidden: usize,
}

/// What becomes of an atom.
enum Fate {
    /// It is as it should be.
    Keep,
    /// A marker becomes these.
    Replace(Vec<Prefab>),
    /// What a marker becomes makes it redundant.
    Remove,
    /// It stays, for the mapper to look at.
    Unresolved(Problem),
}

/// Runs over the tiles in scope, asking `judge` about each atom, given its tile and place in it.
/// What it would change or report of an atom the view hides is only counted.
fn run(map: &GridMap, scope: &Scope, judge: impl Fn(Coord3, &[Prefab], usize) -> Fate) -> Outcome {
    let mut outcome = Outcome::default();
    for (coord, tile) in map.grid().iter() {
        if !scope.covers(coord) {
            continue;
        }
        let mut prefabs = Vec::with_capacity(tile.prefabs.len());
        for (index, prefab) in tile.prefabs.iter().enumerate() {
            let mut fate = judge(coord, &tile.prefabs, index);
            if !matches!(fate, Fate::Keep) && !scope.shows(coord, index, &prefab.path) {
                outcome.hidden += 1;
                fate = Fate::Keep;
            }
            match fate {
                Fate::Keep => prefabs.push(prefab.clone()),
                Fate::Replace(new) => {
                    outcome.replaced += 1;
                    prefabs.extend(new);
                }
                Fate::Remove => outcome.removed += 1,
                Fate::Unresolved(problem) => {
                    outcome.unresolved.push(Unresolved {
                        coord,
                        path: prefab.path.clone(),
                        problem,
                    });
                    prefabs.push(prefab.clone());
                }
            }
        }
        if prefabs != tile.prefabs {
            outcome.transaction.set_tile(coord, prefabs);
        }
    }
    outcome
}

/// The sides of `coord` where `connects` finds something in the neighbouring tile. It is given the
/// neighbour's atoms and the side of the neighbour that faces `coord`.
fn connected_sides(map: &GridMap, coord: Coord3, connects: impl Fn(&[Prefab], u8) -> bool) -> u8 {
    SIDES
        .iter()
        .filter(|&&(side, dx, dy)| {
            let at = Coord3::new(coord.x + dx, coord.y + dy, coord.z);
            map.grid()
                .get(at)
                .is_some_and(|tile| connects(&tile.prefabs, opposite(side)))
        })
        .fold(0, |sides, &(side, ..)| sides | side)
}

/// The `color` var of a type.
fn type_color(env: &Environment, path: &str) -> Option<String> {
    match env.type_var(env.find(path)?, "color") {
        VarValue::Value(value) => value.as_str().map(str::to_owned),
        _ => None,
    }
}

/// A var of an atom as a whole number.
fn number(env: &Environment, prefab: &Prefab, name: &str) -> Option<i32> {
    env.instance_var(prefab, name)
        .constant()
        .and_then(Constant::to_int)
}
