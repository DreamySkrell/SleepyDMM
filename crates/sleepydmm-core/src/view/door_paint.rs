//! Painted doors: drawn from their colour vars as the game draws them (Aurora's airlock
//! `set_airlock_overlays()`), after paint markers on their tile have set those vars. Which vars,
//! icons and markers is the codebase config's [`DoorPaint`].

use std::collections::HashMap;

use sleepydmm_env::{
    DoorPaint, Environment, IconCache, Layer, PaintMarker, is_subpath, parse_color,
};
use sleepydmm_map::{Constant, Coord3, GridMap, Prefab};

/// Draws doors as they are painted.
#[derive(Debug, Default)]
pub struct Painter {
    config: Option<DoorPaint>,
    /// Whether a type (by path) is a door drawn painted.
    is_door: HashMap<String, bool>,
}

impl Painter {
    /// Paints as `config` says; without one, no door is drawn painted.
    pub fn new(config: Option<DoorPaint>) -> Painter {
        Painter {
            config,
            is_door: HashMap::new(),
        }
    }

    /// The frames of the door `prefab` on `coord`, painted: its icon's closed or open state, then
    /// its overlays. `None` if it isn't a door drawn painted, or its icon has no such state.
    pub fn painted(
        &mut self,
        env: &Environment,
        icons: &mut IconCache,
        map: &GridMap,
        coord: Coord3,
        prefab: &Prefab,
    ) -> Option<Vec<Layer>> {
        if !self.is_door(&prefab.path) {
            return None;
        }
        let config = self.config.as_ref()?;
        let painted = paint(config, env, map, coord);
        let var = |name: &str| {
            painted
                .get(name)
                .copied()
                .or_else(|| env.instance_var(prefab, name).constant())
        };
        let set = |name: &str| {
            var(name).is_some_and(|value| {
                value.to_bool()
                    && value
                        .as_str()
                        .is_none_or(|text| Some(text) != config.none.as_deref())
            })
        };
        let vars = env.render_vars(prefab);
        let icon = vars.icon.as_deref()?;
        let open = var("density").is_some_and(|density| !density.to_bool());
        let state = if open {
            &config.open_state
        } else {
            &config.closed_state
        };
        icons.exact_sprite(icon, state, vars.dir)?;
        let mut layers = vec![Layer {
            dir: vars.dir,
            ..Layer::new(icon, state)
        }];
        for layer in &config.layers {
            if !layer.when.iter().all(|name| set(name)) || layer.unless.iter().any(|name| set(name))
            {
                continue;
            }
            let Some(icon) = var(&layer.icon).and_then(Constant::as_path_str) else {
                continue;
            };
            let [r, g, b] = layer
                .color
                .as_deref()
                .filter(|name| set(name))
                .and_then(&var)
                .and_then(Constant::as_str)
                .and_then(parse_color)
                .unwrap_or([255; 3]);
            layers.push(Layer {
                dir: vars.dir,
                color: [r, g, b, 255],
                ..Layer::new(icon, state)
            });
        }
        Some(layers)
    }

    fn is_door(&mut self, path: &str) -> bool {
        if let Some(&door) = self.is_door.get(path) {
            return door;
        }
        let door = self
            .config
            .as_ref()
            .is_some_and(|config| config.doors.iter().any(|base| is_subpath(path, base)));
        self.is_door.insert(path.to_owned(), door);
        door
    }
}

/// The door vars the markers on `coord` set, the later markers over the earlier.
fn paint<'a>(
    config: &DoorPaint,
    env: &'a Environment,
    map: &'a GridMap,
    coord: Coord3,
) -> HashMap<String, &'a Constant> {
    let mut painted = HashMap::new();
    let Some(tile) = map.grid().get(coord) else {
        return painted;
    };
    for marker in &tile.prefabs {
        // The rules covering the marker, the most specific first.
        let mut rules: Vec<(usize, &PaintMarker)> = config
            .markers
            .iter()
            .filter_map(|rule| {
                let base = rule
                    .types
                    .iter()
                    .filter(|base| is_subpath(&marker.path, base));
                Some((base.map(String::len).max()?, rule))
            })
            .collect();
        if rules.is_empty() {
            continue;
        }
        rules.sort_by_key(|(length, _)| std::cmp::Reverse(*length));
        let door_vars = rules.iter().flat_map(|(_, rule)| rule.sets.keys());
        let mut decided: Vec<&str> = Vec::new();
        for door_var in door_vars {
            if decided.contains(&door_var.as_str()) {
                continue;
            }
            decided.push(door_var);
            // The most specific rule naming it decides.
            let Some(from) = rules.iter().find_map(|(_, rule)| rule.sets.get(door_var)) else {
                continue;
            };
            let value = from.iter().find_map(|name| {
                env.instance_var(marker, name)
                    .constant()
                    .filter(|value| value.to_bool())
            });
            if let Some(value) = value {
                painted.insert(door_var.clone(), value);
            }
        }
    }
    painted
}
