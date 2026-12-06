//! Smoothing: atoms drawn as four corners, each picked by which neighbours they smooth with, as
//! the game's `cardinal_smooth` draws them (Aurora's `code/__HELPERS/icon_smoothing.dm`).
//!
//! What smooths with what is read from the code: `smoothing_flags`, `smoothing_hints` and
//! `canSmoothWith`. The codebase config ([`Smoothing`]) says which types are drawn smoothed, what
//! the flag bits mean, and what the code sets only in `Initialize()`: the material that gives a
//! wall its real icon, colour and reinforcement overlay.

use std::collections::HashMap;

use sleepydmm_env::{Environment, IconCache, Layer, Smoothing, TypeId, is_subpath, parse_color};
use sleepydmm_map::{Constant, Coord3, GridMap, Prefab};

/// Bits of a neighbour mask: which of the eight neighbours an atom smooths with.
pub const NORTH: u8 = 1;
pub const SOUTH: u8 = 2;
pub const EAST: u8 = 4;
pub const WEST: u8 = 8;
pub const NORTHEAST: u8 = 16;
pub const NORTHWEST: u8 = 32;
pub const SOUTHEAST: u8 = 64;
pub const SOUTHWEST: u8 = 128;

/// The corner states for a neighbour mask, as `cardinal_smooth` picks them: `1-` to `4-` for the
/// north-west, north-east, south-west and south-east corners, then `i` (alone), `n`/`s` or `e`/`w`
/// (a neighbour on that side only), the diagonal (both sides but not the corner) or `f` (full).
/// With `cut_f`, full corners are left out.
pub fn corner_states(mask: u8, cut_f: bool) -> Vec<String> {
    let corners = [
        (1, (NORTH, "n"), (WEST, "w"), (NORTHWEST, "nw")),
        (2, (NORTH, "n"), (EAST, "e"), (NORTHEAST, "ne")),
        (3, (SOUTH, "s"), (WEST, "w"), (SOUTHWEST, "sw")),
        (4, (SOUTH, "s"), (EAST, "e"), (SOUTHEAST, "se")),
    ];
    let mut states = Vec::with_capacity(4);
    for (number, vertical, horizontal, diagonal) in corners {
        let state = match (mask & vertical.0 != 0, mask & horizontal.0 != 0) {
            (true, true) if mask & diagonal.0 != 0 => "f",
            (true, true) => diagonal.1,
            (true, false) => vertical.1,
            (false, true) => horizontal.1,
            (false, false) => "i",
        };
        if !(cut_f && state == "f") {
            states.push(format!("{number}-{state}"));
        }
    }
    states
}

/// How the atoms of one type are smoothed.
#[derive(Debug)]
struct Rule {
    /// `canSmoothWith`, as types.
    with: Vec<TypeId>,
    /// Subtypes of `with` count too.
    subtypes: bool,
    only_turfs: bool,
    /// The map's edge counts as a neighbour it smooths with.
    border: bool,
    cut_f: bool,
    /// The icon holding the corner states.
    icon: String,
    reinforcement: Option<Reinforcement>,
    /// The colour of an atom that has none of its own: its material's `wall_colour`.
    material_color: Option<[u8; 3]>,
    /// Whether a neighbour's type (by path) is one it smooths with.
    matches: HashMap<String, bool>,
}

/// The overlay a reinforcing material adds, drawn under the corners.
#[derive(Debug, Clone)]
enum Reinforcement {
    /// Corners of their own, from this icon (`multipart_reinf_icon`).
    Smoothed(String),
    /// One frame, tinted.
    Overlay(Layer),
}

/// The smoothing rules of the types drawn so far.
#[derive(Debug, Default)]
pub struct Smoother {
    config: Option<Smoothing>,
    rules: Vec<Rule>,
    by_path: HashMap<String, Option<usize>>,
}

/// How a smoothed atom is drawn.
#[derive(Debug, Clone, PartialEq)]
pub struct Smoothed {
    /// The frames drawn over each other, the first at the bottom.
    pub layers: Vec<Layer>,
    /// The atom's colour if it has none of its own.
    pub material_color: Option<[u8; 3]>,
}

impl Smoother {
    /// Smooths as `config` says; without one, nothing is smoothed.
    pub fn new(config: Option<Smoothing>) -> Smoother {
        Smoother {
            config,
            ..Smoother::default()
        }
    }

    /// How the atom `prefab` on `coord` is drawn smoothed, or `None` if it isn't smoothed.
    pub fn smoothed(
        &mut self,
        env: &Environment,
        icons: &mut IconCache,
        map: &GridMap,
        coord: Coord3,
        prefab: &Prefab,
    ) -> Option<(u8, Smoothed)> {
        let index = self.rule(env, icons, &prefab.path)?;
        let mask = self.mask(env, index, map, coord);
        let rule = &self.rules[index];
        let corners = |icon: &str| {
            corner_states(mask, rule.cut_f)
                .into_iter()
                .map(|icon_state| Layer {
                    icon: icon.to_owned(),
                    icon_state,
                    color: [255; 3],
                })
                .collect::<Vec<_>>()
        };
        let mut layers = match &rule.reinforcement {
            Some(Reinforcement::Smoothed(icon)) => corners(icon),
            Some(Reinforcement::Overlay(layer)) => vec![layer.clone()],
            None => Vec::new(),
        };
        layers.extend(corners(&rule.icon));
        Some((
            mask,
            Smoothed {
                layers,
                material_color: rule.material_color,
            },
        ))
    }

    /// The neighbour mask of the atom of rule `index` on `coord`, as `calculate_adjacencies`
    /// works it out: a diagonal counts only if both sides next to it do.
    pub fn mask_of(
        &mut self,
        env: &Environment,
        icons: &mut IconCache,
        map: &GridMap,
        coord: Coord3,
        path: &str,
    ) -> Option<u8> {
        let index = self.rule(env, icons, path)?;
        Some(self.mask(env, index, map, coord))
    }

    fn mask(&mut self, env: &Environment, index: usize, map: &GridMap, coord: Coord3) -> u8 {
        let mut mask = 0;
        for (bit, dx, dy) in [(NORTH, 0, 1), (SOUTH, 0, -1), (EAST, 1, 0), (WEST, -1, 0)] {
            if self.joins(env, index, map, coord, dx, dy) {
                mask |= bit;
            }
        }
        let diagonals = [
            (NORTHEAST, NORTH | EAST, 1, 1),
            (NORTHWEST, NORTH | WEST, -1, 1),
            (SOUTHEAST, SOUTH | EAST, 1, -1),
            (SOUTHWEST, SOUTH | WEST, -1, -1),
        ];
        for (bit, sides, dx, dy) in diagonals {
            if mask & sides == sides && self.joins(env, index, map, coord, dx, dy) {
                mask |= bit;
            }
        }
        mask
    }

    /// Whether the atom of rule `index` on `coord` smooths with the tile `(dx, dy)` from it.
    fn joins(
        &mut self,
        env: &Environment,
        index: usize,
        map: &GridMap,
        coord: Coord3,
        dx: i32,
        dy: i32,
    ) -> bool {
        let at = Coord3::new(coord.x + dx, coord.y + dy, coord.z);
        let Some(tile) = map.grid().get(at) else {
            return self.rules[index].border;
        };
        tile.prefabs
            .iter()
            .any(|prefab| self.matches(env, index, prefab))
    }

    /// Whether the atom of rule `index` smooths with `prefab`: its type is one of `canSmoothWith`,
    /// and if it is an obj or mob, it is anchored.
    fn matches(&mut self, env: &Environment, index: usize, prefab: &Prefab) -> bool {
        let rule = &mut self.rules[index];
        let path = prefab.path.as_str();
        let type_matches = match rule.matches.get(path) {
            Some(&matches) => matches,
            None => {
                let matches = env.find(path).is_some_and(|id| {
                    (!rule.only_turfs || is_subpath(path, "/turf"))
                        && rule.with.iter().any(|&with| {
                            if rule.subtypes {
                                env.is_subtype(id, with)
                            } else {
                                id == with
                            }
                        })
                });
                rule.matches.insert(path.to_owned(), matches);
                matches
            }
        };
        if !type_matches {
            return false;
        }
        if is_subpath(path, "/obj") || is_subpath(path, "/mob") {
            return env
                .instance_var(prefab, "anchored")
                .constant()
                .and_then(Constant::to_int)
                .is_some_and(|anchored| anchored != 0);
        }
        true
    }

    /// The rule of a type, worked out once.
    fn rule(&mut self, env: &Environment, icons: &mut IconCache, path: &str) -> Option<usize> {
        if let Some(&index) = self.by_path.get(path) {
            return index;
        }
        let index = self.build(env, icons, path).map(|rule| {
            self.rules.push(rule);
            self.rules.len() - 1
        });
        self.by_path.insert(path.to_owned(), index);
        index
    }

    fn build(&self, env: &Environment, icons: &mut IconCache, path: &str) -> Option<Rule> {
        let config = self.config.as_ref()?;
        if !config.types.iter().any(|base| is_subpath(path, base)) {
            return None;
        }
        let id = env.find(path)?;
        let int = |name: &str| {
            env.type_var(id, name)
                .constant()
                .and_then(Constant::to_int)
                .unwrap_or(0)
        };
        let (flags, hints) = (int("smoothing_flags"), int("smoothing_hints"));
        if flags & (config.flags.exact | config.flags.subtypes) == 0 {
            return None;
        }
        let material = config
            .materials
            .iter()
            .filter_map(|rule| {
                let base = rule.types.iter().filter(|base| is_subpath(path, base));
                Some((base.map(String::len).max()?, rule))
            })
            .max_by_key(|(length, _)| *length)
            .map(|(_, rule)| rule);
        let material_id = material.and_then(|rule| env.find(&rule.material));
        let material_var =
            |id: Option<TypeId>, name: &str| id.and_then(|id| env.type_var(id, name).constant());

        let with: Vec<String> = match material.and_then(|rule| rule.smooth_with.clone()) {
            Some(with) => with,
            None => match env.type_var(id, "canSmoothWith").constant() {
                Some(Constant::List(entries)) => entries
                    .iter()
                    .filter_map(|(entry, _)| type_path(entry))
                    .collect(),
                _ => vec![path.to_owned()],
            },
        };
        fn icon_of(value: Option<&Constant>) -> Option<&str> {
            value
                .and_then(Constant::as_path_str)
                .filter(|icon| !icon.is_empty())
        }
        // A material whose `wall_icon` is null leaves the type's icon.
        let icon = icon_of(material_var(material_id, "wall_icon"))
            .or_else(|| icon_of(env.type_var(id, "icon").constant()))?
            .to_owned();
        icons.exact_sprite(&icon, "1-i")?;

        let reinforced = material
            .and_then(|rule| rule.reinforced.as_deref())
            .and_then(|path| env.find(path));
        let reinforcement = reinforced.and_then(|reinforced| {
            let var = |name| material_var(Some(reinforced), name);
            if let Some(icon) = var("multipart_reinf_icon").and_then(Constant::as_path_str) {
                return Some(Reinforcement::Smoothed(icon.to_owned()));
            }
            let icon_state = var("reinf_icon").and_then(Constant::as_str)?.to_owned();
            let color = var("icon_colour")
                .and_then(Constant::as_str)
                .and_then(parse_color)
                .unwrap_or([255; 3]);
            Some(Reinforcement::Overlay(Layer {
                icon: config.reinf_masks.clone(),
                icon_state,
                color,
            }))
        });
        let material_color = material_var(material_id, "wall_colour")
            .and_then(Constant::as_str)
            .and_then(parse_color);

        Some(Rule {
            with: with.iter().filter_map(|path| env.find(path)).collect(),
            subtypes: flags & config.flags.subtypes != 0,
            only_turfs: hints & config.hints.only_turfs != 0,
            border: flags & config.flags.border != 0,
            cut_f: hints & config.hints.cut_f != 0,
            icon,
            reinforcement,
            material_color,
            matches: HashMap::new(),
        })
    }
}

/// The type path a constant names, e.g. `/turf/wall` for the list entry `/turf/wall`.
fn type_path(constant: &Constant) -> Option<String> {
    match constant {
        Constant::Prefab(pop) if pop.vars.is_empty() => Some(
            pop.path
                .iter()
                .flat_map(|segment| ["/", segment.as_str()])
                .collect(),
        ),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corners_follow_the_neighbours() {
        assert_eq!(corner_states(0, false), ["1-i", "2-i", "3-i", "4-i"]);
        let all = NORTH | SOUTH | EAST | WEST | NORTHEAST | NORTHWEST | SOUTHEAST | SOUTHWEST;
        assert_eq!(corner_states(all, false), ["1-f", "2-f", "3-f", "4-f"]);
        assert!(corner_states(all, true).is_empty());
        // Both sides of a corner but not the corner itself.
        assert_eq!(
            corner_states(NORTH | WEST, false),
            ["1-nw", "2-n", "3-w", "4-i"]
        );
        assert_eq!(
            corner_states(SOUTH | EAST | SOUTHEAST, true),
            ["1-i", "2-e", "3-s"]
        );
    }
}
