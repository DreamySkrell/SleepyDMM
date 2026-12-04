//! Autowire: a marker cable becomes the cables joining it to every cable of its colour that points
//! at its tile, and to every marker of its colour beside it. Junctions are several cables with an
//! end in common. It places a knot only at a dead end.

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

fn is_cable(config: &Autowire, prefab: &Prefab) -> bool {
    is_subpath(&prefab.path, &config.cable)
}

fn is_marker(env: &Environment, config: &Autowire, prefab: &Prefab) -> bool {
    is_cable(config, prefab) && text(env, prefab, "icon_state") == Some(&config.marker_state)
}

fn same_color(env: &Environment, a: &Prefab, b: &Prefab) -> bool {
    match (text(env, a, "color"), text(env, b, "color")) {
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
        (a, b) => a == b,
    }
}

/// The ends of a cable, from an `icon_state` of the form `"d1-d2"`.
fn parse_ends(state: &str) -> Option<(u8, u8)> {
    let (a, b) = state.split_once('-')?;
    Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
}

fn ends(env: &Environment, prefab: &Prefab) -> Option<(u8, u8)> {
    text(env, prefab, "icon_state").and_then(parse_ends)
}

/// The ends of the cables that together join exactly these sides. Cables on one tile connect if
/// they share an end, so junctions are segments with one in common; no knots, which would also
/// connect to machinery on the tile.
fn segments(sides: u8) -> Vec<(u8, u8)> {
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
fn cable_type(env: &Environment, base: TypeId, wanted: (u8, u8)) -> Option<&str> {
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

/// Replaces the markers in scope with the cables their neighbours call for. Markers of the types
/// in `skip` are left alone, though others still join them.
pub fn autowire(
    map: &GridMap,
    env: &Environment,
    config: &Autowire,
    scope: &Scope,
    skip: &BTreeSet<String>,
) -> Outcome {
    run(
        map,
        scope,
        |coord: Coord3, tile: &[Prefab], index: usize| {
            let marker = &tile[index];
            if skip.contains(&marker.path) || !is_marker(env, config, marker) {
                return Fate::Keep;
            }
            let sides = connected_sides(map, coord, |prefabs, side| {
                prefabs.iter().any(|other| {
                    is_cable(config, other)
                        && same_color(env, marker, other)
                        && (is_marker(env, config, other)
                            || ends(env, other).is_some_and(|(a, b)| a == side || b == side))
                })
            });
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
            let mut new = Vec::new();
            for wanted in segments(sides) {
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
                let mut cable = marker.clone();
                cable.path = path.to_owned();
                // The type says where it goes now.
                for var in ["icon_state", "d1", "d2"] {
                    cable.vars.shift_remove(var);
                }
                new.push(cable);
            }
            Fate::Replace(new)
        },
    )
}
