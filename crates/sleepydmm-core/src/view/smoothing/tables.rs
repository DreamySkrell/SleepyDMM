//! Tables, as Aurora's table `update_connections()` and `update_icon()` draw them: each quarter
//! (an image of one direction's frame) is picked by which of the eight tables around it the table
//! joins, and drawn from its material, then its reinforcement and carpet.

use std::collections::HashMap;

use sleepydmm_env::{Environment, IconCache, Layer, TypeId, is_subpath, parse_color};
use sleepydmm_map::{Constant, Coord3, GridMap, Prefab};

use super::{Smoother, key_of, type_path};

/// BYOND's directions.
const NORTH: i32 = 1;
const SOUTH: i32 = 2;
const EAST: i32 = 4;
const WEST: i32 = 8;
const CARDINALS: [i32; 4] = [NORTH, SOUTH, EAST, WEST];
const DIAGONALS: [i32; 4] = [NORTH | EAST, NORTH | WEST, SOUTH | EAST, SOUTH | WEST];

/// A table, from its vars.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Table {
    material: Option<TypeId>,
    reinforced: Option<TypeId>,
    carpeted: bool,
}

/// What a material's table looks like.
#[derive(Debug)]
pub(super) struct TableMaterial {
    name: String,
    icon_base: String,
    table_icon: Option<String>,
    icon_colour: Option<[u8; 3]>,
    reinf_icon: Option<String>,
}

/// A set of directions, as bits `1 << dir`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Dirs(u16);

impl Dirs {
    pub fn has(self, dir: i32) -> bool {
        self.0 & (1 << dir) != 0
    }

    pub fn add(&mut self, dir: i32) {
        self.0 |= 1 << dir;
    }
}

impl FromIterator<i32> for Dirs {
    fn from_iter<I: IntoIterator<Item = i32>>(dirs: I) -> Dirs {
        let mut set = Dirs::default();
        for dir in dirs {
            set.add(dir);
        }
        set
    }
}

/// The corner states (`0` to `7`) of a table joined to the tables in `dirs`, as
/// `dirs_to_corner_states` gives them: for the north-west, south-east, north-east and south-west
/// corners, 2 for the table on the diagonal, 1 for the one counter-clockwise of it and 4 for the
/// one clockwise.
pub fn table_corners(dirs: Dirs) -> [u8; 4] {
    [NORTH | WEST, SOUTH | EAST, NORTH | EAST, SOUTH | WEST].map(|corner| {
        let mut state = 0;
        if dirs.has(corner) {
            state |= 2;
        }
        if dirs.has(turn(corner, 45)) {
            state |= 1;
        }
        if dirs.has(turn(corner, -45)) {
            state |= 4;
        }
        state
    })
}

/// The frame each corner of [`table_corners`] is drawn with (`fixed_direction_image`'s
/// `1 << (i - 1)`).
const CORNER_DIRS: [i32; 4] = [NORTH, SOUTH, EAST, WEST];

/// `dir` turned counter-clockwise by `angle` (a multiple of 45), as BYOND's `turn()`.
fn turn(dir: i32, angle: i32) -> i32 {
    const ORDER: [i32; 8] = [
        NORTH,
        NORTH | WEST,
        WEST,
        SOUTH | WEST,
        SOUTH,
        SOUTH | EAST,
        EAST,
        NORTH | EAST,
    ];
    let Some(index) = ORDER.iter().position(|&d| d == dir) else {
        return dir;
    };
    ORDER[(index as i32 + angle / 45).rem_euclid(8) as usize]
}

fn reverse(dir: i32) -> i32 {
    ((dir & NORTH) << 1) | ((dir & SOUTH) >> 1) | ((dir & EAST) << 1) | ((dir & WEST) >> 1)
}

fn step(coord: Coord3, dir: i32) -> Coord3 {
    let dx = i32::from(dir & EAST != 0) - i32::from(dir & WEST != 0);
    let dy = i32::from(dir & NORTH != 0) - i32::from(dir & SOUTH != 0);
    Coord3::new(coord.x + dx, coord.y + dy, coord.z)
}

fn full_tile(dir: i32) -> bool {
    dir & (dir - 1) != 0
}

impl Smoother {
    /// The table `prefab` is, if it is one drawn joined: of the config's table types and not
    /// flipped (racks aren't either).
    pub(super) fn table(&mut self, env: &Environment, prefab: &Prefab) -> Option<Table> {
        let config = self.config.as_ref()?.tables.as_ref()?;
        if !config
            .types
            .iter()
            .any(|base| is_subpath(&prefab.path, base))
        {
            return None;
        }
        let key = key_of(prefab);
        if let Some(&table) = self.tables.get(&key) {
            return table;
        }
        let (material_var, reinforced_var) = (config.material.clone(), config.reinforced.clone());
        let var = |name: &str| env.instance_var(prefab, name).constant();
        let int = |name: &str| var(name).and_then(Constant::to_int).unwrap_or(0);
        let table = (int("flipped") == 0).then(|| Table {
            material: self.material_of(env, var(&material_var)),
            reinforced: self.material_of(env, var(&reinforced_var)),
            carpeted: var("carpeted").is_some_and(Constant::to_bool),
        });
        self.tables.insert(key, table);
        table
    }

    /// The material a var names: its type, or its `name`.
    fn material_of(&mut self, env: &Environment, value: Option<&Constant>) -> Option<TypeId> {
        let value = value?;
        if let Some(path) = type_path(value) {
            return env.find(&path);
        }
        let name = value.as_str()?.to_lowercase();
        if self.material_names.is_none() {
            let root = self.config.as_ref()?.tables.as_ref()?.materials.clone();
            let root = env.find(&root)?;
            let mut names = HashMap::new();
            for id in env.types().filter(|&id| env.is_subtype(id, root)) {
                if let Some(name) = env
                    .type_var(id, "name")
                    .constant()
                    .and_then(Constant::as_str)
                {
                    names.entry(name.to_lowercase()).or_insert(id);
                }
            }
            self.material_names = Some(names);
        }
        self.material_names.as_ref()?.get(&name).copied()
    }

    fn table_material(&mut self, env: &Environment, id: TypeId) -> &TableMaterial {
        self.table_materials.entry(id).or_insert_with(|| {
            let var = |name: &str| env.type_var(id, name).constant();
            let text = |name: &str| var(name).and_then(Constant::as_str).map(str::to_owned);
            TableMaterial {
                name: text("name").unwrap_or_default(),
                icon_base: text("icon_base").unwrap_or_default(),
                table_icon: var("table_icon")
                    .and_then(Constant::as_path_str)
                    .filter(|icon| !icon.is_empty())
                    .map(str::to_owned),
                icon_colour: var("icon_colour")
                    .and_then(Constant::as_str)
                    .and_then(parse_color),
                reinf_icon: text("reinf_icon"),
            }
        })
    }

    /// The directions of the windows on a tile: those on the map, those spawners there spawn,
    /// and the quarter windows of a quarter-window spawner (one facing each side without another
    /// spawner).
    fn windows_on(&mut self, env: &Environment, map: &GridMap, at: Coord3) -> Vec<i32> {
        let Some(tile) = map.grid().get(at) else {
            return Vec::new();
        };
        let mut dirs = Vec::new();
        for prefab in &tile.prefabs {
            if self.is_window(&prefab.path) {
                dirs.push(dir_of(env, prefab));
            } else if let Some(parts) = self.parts(env, prefab) {
                for part in parts.iter() {
                    if self.is_window(&part.path) {
                        dirs.push(dir_of(env, &Prefab::from_path(&part.path)));
                    }
                }
            } else if let Some(spawner) = self.spawner_index(&prefab.path) {
                let quarter = self
                    .config
                    .as_ref()
                    .and_then(|config| config.spawners[spawner].quarter.as_deref());
                if quarter.is_none() {
                    continue;
                }
                for dir in CARDINALS {
                    let has_spawner = map.grid().get(step(at, dir)).is_some_and(|tile| {
                        tile.prefabs
                            .iter()
                            .any(|other| self.spawner_index(&other.path) == Some(spawner))
                    });
                    if !has_spawner {
                        dirs.push(dir);
                    }
                }
            }
        }
        dirs
    }

    fn is_window(&mut self, path: &str) -> bool {
        if let Some(&window) = self.is_window.get(path) {
            return window;
        }
        let window = self
            .config
            .as_ref()
            .and_then(|config| config.tables.as_ref())
            .is_some_and(|tables| tables.windows.iter().any(|base| is_subpath(path, base)));
        self.is_window.insert(path.to_owned(), window);
        window
    }

    /// The tables around the one on `coord` that it joins, as `update_connections()` finds them:
    /// those of the same material, unless a window is in the way.
    pub(super) fn table_connections(
        &mut self,
        env: &Environment,
        map: &GridMap,
        coord: Coord3,
        table: Table,
    ) -> Dirs {
        let Some(material) = table.material else {
            return Dirs::default();
        };
        let mut blocked = Dirs::default();
        for dir in self.windows_on(env, map, coord) {
            if full_tile(dir) {
                return Dirs::default();
            }
            blocked.add(dir);
        }
        for dir in CARDINALS {
            if blocked.has(dir) {
                continue;
            }
            for window in self.windows_on(env, map, step(coord, dir)) {
                if full_tile(window) || window == reverse(dir) {
                    blocked.add(dir);
                    break;
                } else if window != dir {
                    // Off to the side: it blocks the diagonal.
                    blocked.add(window | dir);
                }
            }
        }
        for dir in DIAGONALS {
            if blocked.has(dir) {
                continue;
            }
            let windows = self.windows_on(env, map, step(coord, dir));
            if windows
                .iter()
                .any(|&window| full_tile(window) || window & reverse(dir) != 0)
            {
                blocked.add(dir);
            }
        }
        for vertical in [NORTH, SOUTH] {
            for horizontal in [EAST, WEST] {
                if blocked.has(vertical) || blocked.has(horizontal) {
                    blocked.add(vertical | horizontal);
                }
            }
        }
        let mut joined = Dirs::default();
        for dir in CARDINALS.into_iter().chain(DIAGONALS) {
            if blocked.has(dir) {
                continue;
            }
            let Some(tile) = map.grid().get(step(coord, dir)) else {
                continue;
            };
            let joins = tile.prefabs.iter().any(|prefab| {
                self.table(env, prefab)
                    .is_some_and(|other| other.material == Some(material))
            });
            if joins {
                joined.add(dir);
            }
        }
        joined
    }

    /// The frames of a table joined to the tables in `dirs`: its material's corners (or its
    /// frame's, without one), then its reinforcement's and its carpet's.
    pub(super) fn table_layers(
        &mut self,
        env: &Environment,
        icons: &mut IconCache,
        table: Table,
        dirs: Dirs,
    ) -> Vec<Layer> {
        let Some(config) = self
            .config
            .as_ref()
            .and_then(|config| config.tables.clone())
        else {
            return Vec::new();
        };
        let corners = table_corners(dirs);
        let quarters = |icon: &str, states: [String; 4], color: [u8; 3]| {
            states
                .into_iter()
                .zip(CORNER_DIRS)
                .map(|(state, dir)| Layer {
                    dir,
                    color: [color[0], color[1], color[2], 255],
                    ..Layer::new(icon, &state)
                })
                .collect::<Vec<_>>()
        };
        let mut layers = match table.material {
            None => quarters(&config.icon, corners.map(|c| c.to_string()), [255; 3]),
            Some(material) => {
                let material = self.table_material(env, material);
                let (icon, color) = match &material.table_icon {
                    Some(icon) => (icon.clone(), [255; 3]),
                    None => (
                        config.icon.clone(),
                        material.icon_colour.unwrap_or([255; 3]),
                    ),
                };
                let base = material.icon_base.clone();
                let states = corners.map(|corner| {
                    let reinf = format!("reinf_{base}_{corner}");
                    let has_reinf = icons.exact_sprite(&icon, &reinf, SOUTH).is_some();
                    if table.reinforced.is_some() && has_reinf {
                        reinf
                    } else {
                        format!("{base}_{corner}")
                    }
                });
                quarters(&icon, states, color)
            }
        };
        if let Some(reinforced) = table.reinforced {
            let reinforced = self.table_material(env, reinforced);
            let (name, reinf_icon) = (
                reinforced.name.clone(),
                reinforced.reinf_icon.clone().unwrap_or_default(),
            );
            // Its own reinforcement if the icon has one, otherwise the generic one, tinted.
            let tint = reinforced
                .icon_colour
                .filter(|_| format!("reinf_{name}") == reinf_icon)
                .unwrap_or([255; 3]);
            for (&corner, dir) in corners.iter().zip(CORNER_DIRS) {
                let own = format!("reinf_{name}_{corner}");
                let state = if icons
                    .exact_sprite(&config.reinf_icon, &own, SOUTH)
                    .is_some()
                {
                    own
                } else {
                    format!("{reinf_icon}_{corner}")
                };
                layers.push(Layer {
                    dir,
                    color: [tint[0], tint[1], tint[2], 255],
                    ..Layer::new(&config.reinf_icon, &state)
                });
            }
        }
        if table.carpeted {
            let states = corners.map(|corner| format!("carpet_{corner}"));
            layers.extend(quarters(&config.icon, states, [255; 3]));
        }
        layers
    }
}

/// An atom's `dir`.
fn dir_of(env: &Environment, prefab: &Prefab) -> i32 {
    env.instance_var(prefab, "dir")
        .constant()
        .and_then(Constant::to_int)
        .unwrap_or(SOUTH)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corners_follow_the_tables_around() {
        assert_eq!(table_corners(Dirs::default()), [0; 4]);
        // A table to the north: the north-west corner has it clockwise, the north-east one
        // counter-clockwise.
        assert_eq!(table_corners([NORTH].into_iter().collect()), [4, 0, 1, 0]);
        let all: Dirs = CARDINALS.into_iter().chain(DIAGONALS).collect();
        assert_eq!(table_corners(all), [7; 4]);
        // West and south-west: the north-west corner has west counter-clockwise; the south-west
        // one has west clockwise and the diagonal.
        assert_eq!(
            table_corners([WEST, SOUTH | WEST].into_iter().collect()),
            [1, 0, 0, 6]
        );
    }

    #[test]
    fn turning_is_counter_clockwise() {
        assert_eq!(turn(NORTH | WEST, 45), WEST);
        assert_eq!(turn(NORTH | WEST, -45), NORTH);
        assert_eq!(turn(NORTH, -45), NORTH | EAST);
        assert_eq!(reverse(NORTH | EAST), SOUTH | WEST);
        assert!(full_tile(5) && !full_tile(2));
    }
}
