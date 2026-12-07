//! Autowire: a marker cable becomes the cables joining it to every cable of its colour that points
//! at its tile, and to every marker of its colour beside it. Junctions are several cables with an
//! end in common. It places a knot only at a dead end, and under an APC that has none.

use std::collections::BTreeSet;

use sleepydmm_env::{Autowire, Environment, TypeId, VarValue, is_subpath};
use sleepydmm_map::{Constant, Coord3, GridMap, Prefab};

use super::{
    Choice, EAST, Fate, NORTH, Outcome, Problem, SOUTH, Scope, WEST, connected_sides, run,
    type_color,
};

fn text<'a>(env: &'a Environment, prefab: &'a Prefab, name: &str) -> Option<&'a str> {
    env.instance_var(prefab, name)
        .constant()
        .and_then(Constant::as_str)
}

pub(super) fn is_cable(config: &Autowire, prefab: &Prefab) -> bool {
    is_subpath(&prefab.path, &config.cable)
}

pub(super) fn is_marker(env: &Environment, config: &Autowire, prefab: &Prefab) -> bool {
    is_cable(config, prefab) && text(env, prefab, "icon_state") == Some(&config.marker_state)
}

/// The `color` var of an atom.
pub(super) fn color<'a>(env: &'a Environment, prefab: &'a Prefab) -> Option<&'a str> {
    text(env, prefab, "color")
}

fn same_color(env: &Environment, a: &Prefab, b: &Prefab) -> bool {
    match (color(env, a), color(env, b)) {
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
        (a, b) => a == b,
    }
}

/// The ends of a cable, from an `icon_state` of the form `"d1-d2"`.
pub(crate) fn parse_ends(state: &str) -> Option<(u8, u8)> {
    let (a, b) = state.split_once('-')?;
    Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
}

pub(super) fn ends(env: &Environment, prefab: &Prefab) -> Option<(u8, u8)> {
    text(env, prefab, "icon_state").and_then(parse_ends)
}

pub(super) fn is_apc(config: &Autowire, prefab: &Prefab) -> bool {
    config.apcs.iter().any(|apc| is_subpath(&prefab.path, apc))
}

/// True if one of the cables of a tile is a knot: has an end in its middle, which is what
/// connects to machinery there.
pub(super) fn has_knot(env: &Environment, config: &Autowire, tile: &[Prefab]) -> bool {
    tile.iter()
        .filter(|p| is_cable(config, p))
        .any(|p| ends(env, p).is_some_and(|(a, b)| a == 0 || b == 0))
}

/// A marker without the vars that say where it goes: the type of what it becomes does.
pub(super) fn strip_ends(marker: &Prefab) -> Prefab {
    let mut cable = marker.clone();
    for var in ["icon_state", "d1", "d2"] {
        cable.vars.shift_remove(var);
    }
    cable
}

/// The ends of the cables that together join exactly these sides. Cables on one tile connect if
/// they share an end, so junctions are segments with one in common; no knots, which would also
/// connect to machinery on the tile.
pub(super) fn segments(sides: u8) -> Vec<(u8, u8)> {
    let has = |side| sides & side != 0;
    let list: Vec<u8> = [NORTH, SOUTH, EAST, WEST]
        .into_iter()
        .filter(|&side| has(side))
        .collect();
    let pair = |a: u8, b: u8| (a.min(b), a.max(b));
    match list[..] {
        [] => Vec::new(),
        [end] => vec![(0, end)],
        [a, b] => vec![pair(a, b)],
        // A straight through, and a bend off one of its ends.
        [_, _, _] if has(NORTH) && has(SOUTH) => {
            let side = if has(EAST) { EAST } else { WEST };
            vec![(NORTH, SOUTH), pair(NORTH, side)]
        }
        [_, _, _] => {
            let side = if has(NORTH) { NORTH } else { SOUTH };
            vec![(EAST, WEST), pair(side, EAST)]
        }
        // North to south, and a bend off each end of it.
        _ => vec![(NORTH, SOUTH), (NORTH, EAST), (SOUTH, WEST)],
    }
}

/// The type under `base` whose `icon_state` gives these ends: one without subtypes if there is
/// such a one, and of those the shortest path.
pub(crate) fn cable_type(env: &Environment, base: TypeId, wanted: (u8, u8)) -> Option<&str> {
    let mut found = Vec::new();
    let mut open = vec![base];
    while let Some(id) = open.pop() {
        open.extend_from_slice(env.children(id));
        let state = match env.type_var(id, "icon_state") {
            VarValue::Value(value) => value.as_str(),
            _ => None,
        };
        if state.and_then(parse_ends) == Some(wanted) {
            found.push((
                !env.children(id).is_empty(),
                env.path(id).len(),
                env.path(id),
            ));
        }
    }
    found.into_iter().min().map(|(.., path)| path)
}

/// The codebase's marker types, to choose among, named by the folder each is in (its colour);
/// their keys are their paths.
pub fn cable_markers(env: &Environment, config: &Autowire) -> Vec<Choice> {
    let mut found = Vec::new();
    let mut open: Vec<TypeId> = env.find(&config.cable).into_iter().collect();
    while let Some(id) = open.pop() {
        open.extend_from_slice(env.children(id));
        let is_marker = matches!(
            env.type_var(id, "icon_state"),
            VarValue::Value(value) if value.as_str() == Some(&config.marker_state)
        );
        if is_marker {
            let path = env.path(id);
            let label = env.parent(id).map_or("", |parent| env.name(parent));
            found.push(Choice {
                key: path.to_owned(),
                label: label.to_owned(),
                color: type_color(env, path),
            });
        }
    }
    found.sort_by(|a, b| (&a.label, &a.key).cmp(&(&b.label, &b.key)));
    found
}

/// The sides where a marker finds what to join.
fn marker_sides(
    map: &GridMap,
    env: &Environment,
    config: &Autowire,
    coord: Coord3,
    marker: &Prefab,
) -> u8 {
    connected_sides(map, coord, |prefabs, side| {
        prefabs.iter().any(|other| {
            is_cable(config, other)
                && same_color(env, marker, other)
                && (is_marker(env, config, other)
                    || ends(env, other).is_some_and(|(a, b)| a == side || b == side))
        })
    })
}

/// Replaces the markers in scope with the cables their neighbours call for. Markers of the types
/// in `skip` are left alone, though others still join them.
pub fn autowire(
    map: &GridMap,
    env: &Environment,
    config: &Autowire,
    scope: &Scope,
    skip: &BTreeSet<String>,
) -> Outcome {
    let chosen = |prefab: &Prefab| !skip.contains(&prefab.path) && is_marker(env, config, prefab);
    run(
        map,
        scope,
        |coord: Coord3, tile: &[Prefab], index: usize| {
            let marker = &tile[index];
            if !chosen(marker) {
                return Fate::Keep;
            }
            let sides = marker_sides(map, env, config, coord, marker);
            if sides == 0 {
                return Fate::Unresolved(Problem::Unconnected);
            }
            // The cable types are beside the marker's, e.g. `green/straight/...` by `green/autowire`.
            let parent = marker
                .path
                .rsplit_once('/')
                .map_or("", |(parent, _)| parent);
            let Some(base) = env.find(parent) else {
                return Fate::Unresolved(Problem::MissingType(parent.to_owned()));
            };
            let mut wanted = segments(sides);
            // An APC needs a knot under it. The first marker there that is replaced sees to it:
            // knots of two colours would connect them.
            let first = || {
                tile.iter().enumerate().position(|(at, other)| {
                    chosen(other)
                        && scope.shows(coord, at, &other.path)
                        && marker_sides(map, env, config, coord, other) != 0
                })
            };
            if tile.iter().any(|p| is_apc(config, p))
                && !has_knot(env, config, tile)
                && wanted.iter().all(|&(a, _)| a != 0)
                && first() == Some(index)
            {
                wanted.push((0, wanted[0].0));
            }
            let mut new = Vec::new();
            for wanted in wanted {
                // A cable that is there already isn't laid twice.
                let there = tile.iter().any(|other| {
                    is_cable(config, other)
                        && same_color(env, marker, other)
                        && ends(env, other) == Some(wanted)
                });
                if there {
                    continue;
                }
                let Some(path) = cable_type(env, base, wanted) else {
                    let (a, b) = wanted;
                    return Fate::Unresolved(Problem::MissingType(format!(
                        "{parent} cable {a}-{b}"
                    )));
                };
                let mut cable = strip_ends(marker);
                cable.path = path.to_owned();
                new.push(cable);
            }
            Fate::Replace(new)
        },
    )
}
