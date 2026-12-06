//! Smoothing: atoms drawn as four corners, each picked by which neighbours they smooth with, as
//! the game's `cardinal_smooth` draws them (Aurora's `code/__HELPERS/icon_smoothing.dm`).
//!
//! What smooths with what is read from the code: `smoothing_flags`, `smoothing_hints`,
//! `canSmoothWith`, and for blending (window corners that meet a wall) `can_blend_with`,
//! `blend_overlay` and `attach_overlay`. The codebase config ([`Smoothing`]) says which types are
//! drawn smoothed, what the flag bits mean, and what the code sets only at runtime: the material
//! that gives a wall its real icon, colour and reinforcement, and what spawners spawn.
//!
//! Tables join in their own way ([`tables`]).

mod tables;

use std::collections::HashMap;
use std::sync::Arc;

use sleepydmm_env::{
    DrawOrder, Environment, IconCache, Layer, Smoothing, TypeId, is_subpath, parse_color,
};
use sleepydmm_map::{Constant, Coord3, GridMap, Prefab};

pub use tables::{Dirs, table_corners};
use tables::{Table, TableMaterial};

/// Bits of a neighbour mask: which of the eight neighbours an atom smooths with.
pub const NORTH: u8 = 1;
pub const SOUTH: u8 = 2;
pub const EAST: u8 = 4;
pub const WEST: u8 = 8;
pub const NORTHEAST: u8 = 16;
pub const NORTHWEST: u8 = 32;
pub const SOUTHEAST: u8 = 64;
pub const SOUTHWEST: u8 = 128;

/// A direction's bit in the mask and its letters in state names.
type Side = (u8, &'static str);

/// The four corners: number, side north or south (and its letter), side east or west (and its
/// letter), the corner between them (and its letters).
const CORNERS: [(u8, Side, Side, Side); 4] = [
    (1, (NORTH, "n"), (WEST, "w"), (NORTHWEST, "nw")),
    (2, (NORTH, "n"), (EAST, "e"), (NORTHEAST, "ne")),
    (3, (SOUTH, "s"), (WEST, "w"), (SOUTHWEST, "sw")),
    (4, (SOUTH, "s"), (EAST, "e"), (SOUTHEAST, "se")),
];

/// How an atom's corners blend where they meet a wall: which sides have one (bits of the mask),
/// and its `blend_overlay`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Blending<'a> {
    pub walls: u8,
    pub overlay: &'a str,
}

/// The corner states for a neighbour mask, as `cardinal_smooth` picks them: `1-` to `4-` for the
/// north-west, north-east, south-west and south-east corners, then `i` (alone), `n`/`s` or `e`/`w`
/// (a neighbour on that side only), the diagonal (both sides but not the corner) or `f` (full).
///
/// With blending (`handle_blending`), a corner next to a wall gets a suffix: for both of its sides
/// with a wall on either, `-nwall-nwin` (`n` or `s` for its row; `wall` or `win` for its
/// north/south and then its east/west side), otherwise `-` and the blend overlay for its side
/// with a wall. With `cut_f`, corners that are exactly `f` are left out.
pub fn corner_states(mask: u8, blending: Option<Blending>, cut_f: bool) -> Vec<String> {
    let mut states = Vec::with_capacity(4);
    for (number, vertical, horizontal, diagonal) in CORNERS {
        let state = match (mask & vertical.0 != 0, mask & horizontal.0 != 0) {
            (true, true) if mask & diagonal.0 != 0 => "f",
            (true, true) => diagonal.1,
            (true, false) => vertical.1,
            (false, true) => horizontal.1,
            (false, false) => "i",
        };
        let suffix = blending.map_or(String::new(), |blending| {
            let wall = |bit: u8| blending.walls & bit != 0;
            let kind = |bit: u8| if wall(bit) { "wall" } else { "win" };
            let both = mask & vertical.0 != 0 && mask & horizontal.0 != 0;
            let row = vertical.1;
            if both && (wall(vertical.0) || wall(horizontal.0)) {
                format!("-{row}{}-{row}{}", kind(vertical.0), kind(horizontal.0))
            } else if wall(vertical.0) || wall(horizontal.0) {
                format!("-{}", blending.overlay)
            } else {
                String::new()
            }
        });
        if !(cut_f && state == "f" && suffix.is_empty()) {
            states.push(format!("{number}-{state}{suffix}"));
        }
    }
    states
}

/// The attach overlays of an atom that blends, as `handle_blending` adds them: one per side with a
/// wall (`1_attach` for north, by BYOND's dir), then one per corner whose sides both smooth and
/// one of them is a wall (`nn_attach`... as the code names them, which icons don't have).
pub fn attach_states(mask: u8, walls: u8, attach: &str) -> Vec<String> {
    let mut states = Vec::new();
    for (bit, dir) in [(NORTH, 1), (EAST, 4), (SOUTH, 2), (WEST, 8)] {
        if walls & bit != 0 {
            states.push(format!("{dir}_{attach}"));
        }
    }
    for (vertical, row) in [(NORTH, "n"), (SOUTH, "s")] {
        for horizontal in [WEST, EAST] {
            let sides = vertical | horizontal;
            if mask & sides == sides && walls & sides != 0 {
                states.push(format!("{row}{row}_{attach}"));
            }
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
    blend: Option<Blend>,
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

/// Blending: corners that meet a turf of `with` (with subtypes) get other states.
#[derive(Debug)]
struct Blend {
    /// `can_blend_with`, as types.
    with: Vec<TypeId>,
    /// `blend_overlay`.
    overlay: String,
    /// `attach_overlay`.
    attach: Option<String>,
    /// Whether a turf type (by path) is one it blends with.
    matches: HashMap<String, bool>,
}

/// One atom a spawner puts on its tile.
#[derive(Debug, Clone, PartialEq)]
struct Part {
    path: String,
    /// Its colour if the spawner gives it one.
    color: Option<[u8; 3]>,
}

/// The smoothing rules of the types drawn so far.
#[derive(Debug, Default)]
pub struct Smoother {
    config: Option<Smoothing>,
    rules: Vec<Rule>,
    by_path: HashMap<String, Option<usize>>,
    /// Which spawner rule a type (by path) falls under.
    spawner_of: HashMap<String, Option<usize>>,
    /// What spawners spawn, by prefab (its path if it has no vars of its own); `None` for one
    /// that is drawn as itself.
    spawned: HashMap<String, Option<Arc<[Part]>>>,
    /// Tables by prefab (as `spawned`); `None` for an atom that isn't a table drawn joined.
    tables: HashMap<String, Option<Table>>,
    table_materials: HashMap<TypeId, TableMaterial>,
    /// Materials by lowercase `name`, for tables whose material is a name.
    material_names: Option<HashMap<String, TypeId>>,
    /// Whether a type (by path) is a window that keeps tables apart.
    is_window: HashMap<String, bool>,
}

/// How a smoothed atom is drawn.
#[derive(Debug, Clone, PartialEq)]
pub struct Smoothed {
    /// The frames drawn over each other, the first at the bottom.
    pub layers: Vec<Layer>,
    /// The atom's colour if it has none of its own.
    pub material_color: Option<[u8; 3]>,
    /// For a spawner: the type whose draw order it takes, the topmost of what it spawns.
    pub spawner_order: Option<String>,
    /// The atom's own colour and alpha aren't drawn: what colours it has are in the layers (a
    /// spawner's parts; a table, whose colour `Initialize()` resets).
    pub plain: bool,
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
    ) -> Option<Smoothed> {
        if let Some(parts) = self.parts(env, prefab) {
            return Some(self.spawned_layers(env, icons, map, coord, &parts));
        }
        if let Some(table) = self.table(env, prefab) {
            let dirs = self.table_connections(env, map, coord, table);
            return Some(Smoothed {
                layers: self.table_layers(env, icons, table, dirs),
                material_color: None,
                spawner_order: None,
                plain: true,
            });
        }
        let index = self.rule(env, icons, &prefab.path)?;
        Some(Smoothed {
            layers: self.atom_layers(env, index, map, coord),
            material_color: self.rules[index].material_color,
            spawner_order: None,
            plain: false,
        })
    }

    /// What a spawner's parts look like together: each smoothed (or as itself if it doesn't
    /// smooth) and tinted with its colour, in their draw order.
    fn spawned_layers(
        &mut self,
        env: &Environment,
        icons: &mut IconCache,
        map: &GridMap,
        coord: Coord3,
        parts: &[Part],
    ) -> Smoothed {
        let mut drawn: Vec<(DrawOrder, &str, Vec<Layer>)> = Vec::new();
        for part in parts {
            let vars = env.render_vars(&Prefab::from_path(&part.path));
            let [r, g, b, a] = vars.color;
            let [r, g, b] = part.color.unwrap_or([r, g, b]);
            let layers = match self.rule(env, icons, &part.path) {
                Some(index) => self.atom_layers(env, index, map, coord),
                None => vars
                    .icon
                    .iter()
                    .map(|icon| Layer {
                        dir: vars.dir,
                        ..Layer::new(icon, &vars.icon_state)
                    })
                    .collect(),
            };
            let tinted = layers
                .into_iter()
                .map(|layer| Layer {
                    color: multiply(layer.color, [r, g, b, a]),
                    ..layer
                })
                .collect();
            drawn.push((vars.draw_order(&part.path), &part.path, tinted));
        }
        drawn.sort_by_key(|(order, _, _)| *order);
        Smoothed {
            spawner_order: drawn.last().map(|(_, path, _)| (*path).to_owned()),
            layers: drawn
                .into_iter()
                .flat_map(|(_, _, layers)| layers)
                .collect(),
            material_color: None,
            plain: true,
        }
    }

    /// The frames of the atom of rule `index` on `coord`, untinted but for its reinforcement:
    /// reinforcement, attach overlays, then corners.
    fn atom_layers(
        &mut self,
        env: &Environment,
        index: usize,
        map: &GridMap,
        coord: Coord3,
    ) -> Vec<Layer> {
        let mask = self.mask(env, index, map, coord);
        let walls = self.walls(env, index, map, coord, mask);
        let rule = &self.rules[index];
        let layer = |icon: &str, icon_state: String| Layer::new(icon, &icon_state);
        let blending = rule.blend.as_ref().map(|blend| Blending {
            walls,
            overlay: &blend.overlay,
        });
        let mut layers: Vec<Layer> = match &rule.reinforcement {
            Some(Reinforcement::Smoothed(icon)) => corner_states(mask, None, rule.cut_f)
                .into_iter()
                .map(|state| layer(icon, state))
                .collect(),
            Some(Reinforcement::Overlay(overlay)) => vec![overlay.clone()],
            None => Vec::new(),
        };
        if let Some(attach) = rule.blend.as_ref().and_then(|blend| blend.attach.as_ref()) {
            let states = attach_states(mask, walls, attach);
            layers.extend(states.into_iter().map(|state| layer(&rule.icon, state)));
        }
        let corners = corner_states(mask, blending, rule.cut_f);
        layers.extend(corners.into_iter().map(|state| layer(&rule.icon, state)));
        layers
    }

    /// The neighbour mask of an atom of type `path` on `coord`, as `calculate_adjacencies` works
    /// it out: a diagonal counts only if both sides next to it do. `None` if it doesn't smooth.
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

    /// The sides of `mask` where the atom of rule `index` on `coord` blends: the turf there is
    /// one of `can_blend_with` (only the turf counts, as `handle_blending` checks the turf).
    fn walls(
        &mut self,
        env: &Environment,
        index: usize,
        map: &GridMap,
        coord: Coord3,
        mask: u8,
    ) -> u8 {
        let Some(blend) = &mut self.rules[index].blend else {
            return 0;
        };
        let mut walls = 0;
        for (bit, dx, dy) in [(NORTH, 0, 1), (SOUTH, 0, -1), (EAST, 1, 0), (WEST, -1, 0)] {
            if mask & bit == 0 {
                continue;
            }
            let at = Coord3::new(coord.x + dx, coord.y + dy, coord.z);
            let Some(tile) = map.grid().get(at) else {
                continue;
            };
            let turfs = tile.prefabs.iter().filter(|p| is_subpath(&p.path, "/turf"));
            for turf in turfs {
                let blends = match blend.matches.get(&turf.path) {
                    Some(&blends) => blends,
                    None => {
                        let blends = env.find(&turf.path).is_some_and(|id| {
                            blend.with.iter().any(|&with| env.is_subtype(id, with))
                        });
                        blend.matches.insert(turf.path.clone(), blends);
                        blends
                    }
                };
                if blends {
                    walls |= bit;
                }
            }
        }
        walls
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
    /// and if it is an obj or mob, it is anchored. A spawner matches if what it spawns does.
    fn matches(&mut self, env: &Environment, index: usize, prefab: &Prefab) -> bool {
        if let Some(parts) = self.parts(env, prefab) {
            return parts.iter().any(|part| {
                self.type_matches(env, index, &part.path)
                    && anchored(env, &Prefab::from_path(&part.path))
            });
        }
        self.type_matches(env, index, &prefab.path) && anchored(env, prefab)
    }

    fn type_matches(&mut self, env: &Environment, index: usize, path: &str) -> bool {
        let rule = &mut self.rules[index];
        if let Some(&matches) = rule.matches.get(path) {
            return matches;
        }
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

    /// What a spawner prefab puts on its tile, or `None` if it isn't a spawner or is drawn as
    /// itself.
    fn parts(&mut self, env: &Environment, prefab: &Prefab) -> Option<Arc<[Part]>> {
        let spawner = self.spawner_index(&prefab.path)?;
        let key = key_of(prefab);
        if let Some(parts) = self.spawned.get(&key) {
            return parts.clone();
        }
        let rule = &self.config.as_ref()?.spawners[spawner];
        let var = |name: &str| env.instance_var(prefab, name).constant();
        let set = |name: &str| var(name).is_some_and(Constant::to_bool);
        let parts = set(&rule.when).then(|| {
            rule.parts
                .iter()
                .filter(|part| part.when.as_deref().is_none_or(set))
                .filter_map(|part| {
                    let path = var(&part.path).and_then(type_path)?;
                    let color = part.color.iter().find_map(|name| {
                        var(name).and_then(Constant::as_str).and_then(parse_color)
                    });
                    Some(Part { path, color })
                })
                .collect::<Arc<[Part]>>()
        });
        self.spawned.insert(key, parts.clone());
        parts
    }

    /// Which spawner rule a type falls under.
    fn spawner_index(&mut self, path: &str) -> Option<usize> {
        if let Some(&spawner) = self.spawner_of.get(path) {
            return spawner;
        }
        let spawners = self.config.iter().flat_map(|config| &config.spawners);
        let spawner = spawners
            .enumerate()
            .find(|(_, rule)| rule.types.iter().any(|base| is_subpath(path, base)))
            .map(|(index, _)| index);
        self.spawner_of.insert(path.to_owned(), spawner);
        spawner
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
        let var = |name: &str| env.type_var(id, name).constant();
        let int = |name: &str| var(name).and_then(Constant::to_int).unwrap_or(0);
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
            None => type_paths(var("canSmoothWith")).unwrap_or_else(|| vec![path.to_owned()]),
        };
        fn icon_of(value: Option<&Constant>) -> Option<&str> {
            value
                .and_then(Constant::as_path_str)
                .filter(|icon| !icon.is_empty())
        }
        // A material whose `wall_icon` is null leaves the type's icon.
        let icon = icon_of(material_var(material_id, "wall_icon"))
            .or_else(|| icon_of(var("icon")))?
            .to_owned();
        icons.exact_sprite(&icon, "1-i", sleepydmm_env::SOUTH)?;

        let reinforced = material
            .and_then(|rule| rule.reinforced.as_deref())
            .and_then(|path| env.find(path));
        let reinforcement = reinforced.and_then(|reinforced| {
            let var = |name| material_var(Some(reinforced), name);
            if let Some(icon) = var("multipart_reinf_icon").and_then(Constant::as_path_str) {
                return Some(Reinforcement::Smoothed(icon.to_owned()));
            }
            let icon_state = var("reinf_icon").and_then(Constant::as_str)?.to_owned();
            let [r, g, b] = var("icon_colour")
                .and_then(Constant::as_str)
                .and_then(parse_color)
                .unwrap_or([255; 3]);
            Some(Reinforcement::Overlay(Layer {
                color: [r, g, b, 255],
                ..Layer::new(&config.reinf_masks, &icon_state)
            }))
        });
        let material_color = material_var(material_id, "wall_colour")
            .and_then(Constant::as_str)
            .and_then(parse_color);
        let blend = type_paths(var("can_blend_with")).map(|with| Blend {
            with: with.iter().filter_map(|path| env.find(path)).collect(),
            overlay: var("blend_overlay")
                .and_then(Constant::as_str)
                .unwrap_or_default()
                .to_owned(),
            attach: var("attach_overlay")
                .and_then(Constant::as_str)
                .map(str::to_owned),
            matches: HashMap::new(),
        });

        Some(Rule {
            with: with.iter().filter_map(|path| env.find(path)).collect(),
            subtypes: flags & config.flags.subtypes != 0,
            only_turfs: hints & config.hints.only_turfs != 0,
            border: flags & config.flags.border != 0,
            cut_f: hints & config.hints.cut_f != 0,
            icon,
            reinforcement,
            blend,
            material_color,
            matches: HashMap::new(),
        })
    }
}

/// A key for what is worked out per prefab: its path if it has no vars of its own.
fn key_of(prefab: &Prefab) -> String {
    if prefab.vars.is_empty() {
        prefab.path.clone()
    } else {
        prefab.to_string()
    }
}

/// Whether an atom counts as a neighbour to smooth with: turfs always, objs and mobs if anchored.
fn anchored(env: &Environment, prefab: &Prefab) -> bool {
    if !(is_subpath(&prefab.path, "/obj") || is_subpath(&prefab.path, "/mob")) {
        return true;
    }
    env.instance_var(prefab, "anchored")
        .constant()
        .and_then(Constant::to_int)
        .is_some_and(|anchored| anchored != 0)
}

fn multiply(a: [u8; 4], b: [u8; 4]) -> [u8; 4] {
    let mut out = [0; 4];
    for i in 0..4 {
        out[i] = ((a[i] as u16 * b[i] as u16 + 127) / 255) as u8;
    }
    out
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

/// The types of a list of type paths; `None` if it isn't a list.
fn type_paths(constant: Option<&Constant>) -> Option<Vec<String>> {
    match constant? {
        Constant::List(entries) => Some(
            entries
                .iter()
                .filter_map(|(entry, _)| type_path(entry))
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
        assert_eq!(corner_states(0, None, false), ["1-i", "2-i", "3-i", "4-i"]);
        let all = NORTH | SOUTH | EAST | WEST | NORTHEAST | NORTHWEST | SOUTHEAST | SOUTHWEST;
        assert_eq!(
            corner_states(all, None, false),
            ["1-f", "2-f", "3-f", "4-f"]
        );
        assert!(corner_states(all, None, true).is_empty());
        // Both sides of a corner but not the corner itself.
        assert_eq!(
            corner_states(NORTH | WEST, None, false),
            ["1-nw", "2-n", "3-w", "4-i"]
        );
        assert_eq!(
            corner_states(SOUTH | EAST | SOUTHEAST, None, true),
            ["1-i", "2-e", "3-s"]
        );
    }

    #[test]
    fn corners_blend_into_walls() {
        let blending = |walls| {
            Some(Blending {
                walls,
                overlay: "wall",
            })
        };
        // A window between walls west and east: its corners meet them.
        assert_eq!(
            corner_states(EAST | WEST, blending(EAST | WEST), false),
            ["1-w-wall", "2-e-wall", "3-w-wall", "4-e-wall"]
        );
        // Wall to the north, window to the west: the north-west corner says which is which.
        assert_eq!(
            corner_states(NORTH | WEST, blending(NORTH), false),
            ["1-nw-nwall-nwin", "2-n-wall", "3-w", "4-i"]
        );
        assert_eq!(
            corner_states(SOUTH | WEST | SOUTHWEST, blending(WEST), true),
            ["1-w-wall", "2-i", "3-f-swin-swall", "4-s"]
        );
        // Without walls, nothing changes.
        assert_eq!(
            corner_states(NORTH, blending(0), false),
            corner_states(NORTH, None, false)
        );
    }

    #[test]
    fn attach_overlays_face_the_walls() {
        assert_eq!(attach_states(EAST | WEST, WEST, "attach"), ["8_attach"]);
        assert_eq!(
            attach_states(NORTH | EAST, NORTH | EAST, "attach"),
            ["1_attach", "4_attach", "nn_attach"]
        );
        assert!(attach_states(NORTH, 0, "attach").is_empty());
    }
}
