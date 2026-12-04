//! Autopipe: a 4-way manifold becomes the straight pipe, bend or manifold that joins the sides its
//! neighbours connect to. With all four it stays; with one it becomes a straight pipe, which a
//! later run can connect beyond. Pipes of the marker's family under it that the result covers are
//! removed.

use std::collections::BTreeSet;

use sleepydmm_env::{Autopipe, Environment, PortShape, is_subpath};
use sleepydmm_map::{Constant, Coord3, GridMap, Prefab};

use super::{
    Choice, EAST, Fate, NORTH, Outcome, Problem, SOUTH, Scope, WEST, connected_sides, number, run,
    type_color,
};
use crate::tile_edit::{set_var, type_default};

const ALL: u8 = NORTH | SOUTH | EAST | WEST;

/// The markers a run leaves alone by their kind.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PipeSkip {
    /// Families, as the config names them.
    pub families: BTreeSet<String>,
    /// Variants (hidden, visible).
    pub variants: BTreeSet<String>,
}

/// The config's pipe families, to choose among; their keys are the config's names.
pub fn pipe_families(env: &Environment, config: &Autopipe) -> Vec<Choice> {
    config
        .families
        .iter()
        .map(|family| {
            let color = config.variants.iter().find_map(|variant| {
                let path = type_path(&config.manifold4w, Pipe { variant, family });
                type_color(env, &path)
            });
            Choice {
                key: family.clone(),
                label: match family.as_str() {
                    "" => "generic".to_owned(),
                    name => name.to_owned(),
                },
                color,
            }
        })
        .collect()
}

/// The family and variant of a pipe type.
#[derive(Clone, Copy)]
pub(super) struct Pipe<'a> {
    pub(super) variant: &'a str,
    pub(super) family: &'a str,
}

pub(super) fn type_path(shape: &str, marker: Pipe) -> String {
    match marker.family {
        "" => format!("{shape}/{}", marker.variant),
        family => format!("{shape}/{}/{family}", marker.variant),
    }
}

/// The family and variant of the pipe of this shape that `path` is, if it is one.
fn of_shape<'a>(config: &'a Autopipe, shape: &str, path: &str) -> Option<Pipe<'a>> {
    let rest = path.strip_prefix(shape)?.strip_prefix('/')?;
    let (variant, family) = rest.split_once('/').unwrap_or((rest, ""));
    Some(Pipe {
        variant: config.variants.iter().find(|v| *v == variant)?,
        family: config.families.iter().find(|f| *f == family)?,
    })
}

/// The family and variant of a 4-way manifold, if `path` is one.
fn marker<'a>(config: &'a Autopipe, path: &str) -> Option<Pipe<'a>> {
    of_shape(config, &config.manifold4w, path)
}

/// The family and variant of a pipe of any shape.
pub(super) fn pipe<'a>(config: &'a Autopipe, path: &str) -> Option<Pipe<'a>> {
    [&config.simple, &config.manifold, &config.manifold4w]
        .into_iter()
        .find_map(|shape| of_shape(config, shape, path))
}

/// True if `path` is a 4-way manifold.
pub(super) fn is_marker(config: &Autopipe, path: &str) -> bool {
    marker(config, path).is_some()
}

/// The bits of an atom's kinds of connection.
pub(super) fn kinds(env: &Environment, config: &Autopipe, prefab: &Prefab) -> i32 {
    number(env, prefab, &config.connect_var).unwrap_or(0)
}

/// Sets the dir of a pipe, leaving the var out if it is the type's own.
pub(super) fn set_dir(env: &Environment, prefab: &mut Prefab, dir: u8) {
    let default = type_default(env, prefab, "dir");
    set_var(
        prefab,
        "dir",
        Constant::Float(f32::from(dir)),
        default.as_ref(),
    );
}

fn cardinal(dir: i32) -> u8 {
    u8::try_from(dir)
        .ok()
        .filter(|dir| matches!(*dir, NORTH | SOUTH | EAST | WEST))
        .unwrap_or(0)
}

/// A cardinal dir turned a quarter clockwise.
fn clockwise(dir: u8) -> u8 {
    match dir {
        NORTH => EAST,
        EAST => SOUTH,
        SOUTH => WEST,
        WEST => NORTH,
        _ => 0,
    }
}

/// The sides an atom is open on; none if no rule covers its type.
pub(super) fn ports(env: &Environment, config: &Autopipe, prefab: &Prefab) -> u8 {
    let rule = config
        .ports
        .iter()
        .flat_map(|rule| rule.types.iter().map(move |path| (path, rule)))
        .filter(|(path, _)| is_subpath(&prefab.path, path))
        .max_by_key(|(path, _)| path.len());
    let Some((_, rule)) = rule else {
        return 0;
    };
    let dir = number(env, prefab, "dir").unwrap_or(i32::from(SOUTH));
    let ahead = cardinal(dir);
    let back = super::opposite(ahead);
    match rule.shape {
        PortShape::Segment => match dir {
            1 | 2 => NORTH | SOUTH,
            4 | 8 => EAST | WEST,
            5 | 6 | 9 | 10 => dir as u8,
            _ => 0,
        },
        PortShape::Manifold if ahead != 0 => ALL & !ahead,
        PortShape::Manifold => 0,
        PortShape::All => ALL,
        PortShape::Forward => ahead,
        PortShape::Backward => back,
        PortShape::Axis => ahead | back,
        PortShape::Tee if ahead != 0 => ahead | back | clockwise(ahead),
        PortShape::TeeMirrored if ahead != 0 => ahead | back | clockwise(back),
        PortShape::Tee | PortShape::TeeMirrored => 0,
        PortShape::ZPipe => match dir {
            5 => NORTH,
            9 => WEST,
            6 => EAST,
            10 => SOUTH,
            _ => ahead,
        },
        PortShape::Vars => rule
            .vars
            .iter()
            .zip([NORTH, SOUTH, EAST, WEST])
            .filter(|(var, _)| number(env, prefab, var).is_some_and(|mode| mode > 0))
            .fold(0, |sides, (_, side)| sides | side),
    }
}

/// True if an atom of a neighbouring tile joins the marker `from` across the neighbour's side
/// `side`. Markers join the markers of their own family and no others, so that runs marked side
/// by side stay apart; everything else connects as in game.
fn joins(
    env: &Environment,
    config: &Autopipe,
    from: &Prefab,
    family: &str,
    other: &Prefab,
    side: u8,
) -> bool {
    if let Some(other) = marker(config, &other.path) {
        return other.family == family;
    }
    ports(env, config, other) & side != 0
        && kinds(env, config, from) & kinds(env, config, other) != 0
}

/// The shape and dir of the pipe joining `sides`; `None` for all four.
pub(super) fn piece(config: &Autopipe, sides: u8) -> Option<(&str, u8)> {
    Some(match sides.count_ones() {
        1 | 2 => {
            let dir = if sides & (EAST | WEST) == 0 {
                SOUTH
            } else if sides & (NORTH | SOUTH) == 0 {
                EAST
            } else {
                sides
            };
            (&config.simple, dir)
        }
        3 => (&config.manifold, ALL & !sides),
        _ => return None,
    })
}

/// What the marker becomes by what is around it; itself if all four sides connect.
fn resolve(
    map: &GridMap,
    env: &Environment,
    config: &Autopipe,
    coord: Coord3,
    prefab: &Prefab,
) -> Result<Prefab, Problem> {
    let found = marker(config, &prefab.path).expect("only markers are resolved");
    let sides = connected_sides(map, coord, |prefabs, side| {
        prefabs
            .iter()
            .any(|other| joins(env, config, prefab, found.family, other, side))
    });
    if sides == 0 {
        return Err(Problem::Unconnected);
    }
    let mut new = prefab.clone();
    let Some((shape, dir)) = piece(config, sides) else {
        return Ok(new);
    };
    new.path = type_path(shape, found);
    if env.find(&new.path).is_none() {
        return Err(Problem::MissingType(new.path));
    }
    set_dir(env, &mut new, dir);
    Ok(new)
}

/// Replaces the markers in scope with the pipes their neighbours call for, and removes the pipes
/// they make redundant. Markers in `skip` are no markers to this run, though others still join
/// them.
pub fn autopipe(
    map: &GridMap,
    env: &Environment,
    config: &Autopipe,
    scope: &Scope,
    skip: &PipeSkip,
) -> Outcome {
    let chosen =
        |pipe: Pipe| !skip.families.contains(pipe.family) && !skip.variants.contains(pipe.variant);
    run(map, scope, |coord, tile, index| {
        let prefab = &tile[index];
        let Some(own) = pipe(config, &prefab.path).map(|pipe| pipe.family) else {
            return Fate::Keep;
        };
        let found = marker(config, &prefab.path);
        if found.is_some_and(|found| !chosen(found)) {
            return Fate::Keep;
        }
        let is_marker = found.is_some();
        // The marker that decides this family's pipe on the tile: the first one shown that can
        // be resolved.
        let owner = tile.iter().enumerate().find_map(|(at, other)| {
            let found = marker(config, &other.path)?;
            if found.family != own || !chosen(found) || !scope.shows(coord, at, &other.path) {
                return None;
            }
            Some((at, resolve(map, env, config, coord, other).ok()?))
        });
        match owner {
            Some((at, new)) if at != index => {
                if is_marker {
                    return Fate::Remove;
                }
                let (open, covered) = (ports(env, config, prefab), ports(env, config, &new));
                if open != 0 && open & !covered == 0 {
                    Fate::Remove
                } else if open & covered != 0 {
                    Fate::Unresolved(Problem::Overlap)
                } else {
                    Fate::Keep
                }
            }
            _ if is_marker => match resolve(map, env, config, coord, prefab) {
                Ok(new) if new == *prefab => Fate::Keep,
                Ok(new) => Fate::Replace(vec![new]),
                Err(problem) => Fate::Unresolved(problem),
            },
            _ => Fate::Keep,
        }
    })
}
