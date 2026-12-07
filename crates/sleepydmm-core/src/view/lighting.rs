//! Lighting: how lit the map would be in game, for View > Lighting.
//!
//! Worked out as Aurora's static lighting does (`code/modules/lighting/lighting_static/`), from
//! the lights atoms get when they are made (the codebase config's `[lighting]`):
//!
//! - A light lights the corners of the tiles its atom's tile sees within `ceil(range)` tiles
//!   (opaque tiles are seen but block the view, and get no light of their own). The light comes
//!   from that tile, or the next one if the atom is offset 16 pixels or more towards it.
//! - A corner gets `power × colour × (1 − clamp(d / (range + 1)))`, with the octagonal
//!   `d = dx + dy + 0.4 |dx − dy|`, at least 1. What lights give a corner adds up; if its
//!   brightest channel is over 1, all three are scaled down by it, then rounded to 1/64.
//! - Turfs give off starlight in starlit areas, or if space next to the ship.
//! - A tile is lit by its corners, blended across it, if its area has static lighting, plus its
//!   area's base light. What is drawn on it is multiplied by that.
//!
//! Each z-level is worked out when first asked for, then kept up to date edit by edit: only the
//! lights on changed tiles, or that see a tile whose opacity changed, are worked out again.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use sleepydmm_env::{Environment, LightFixture, Lighting as Rules, PixelOffsets, parse_color};
use sleepydmm_env::{VarValue, is_subpath};
use sleepydmm_map::{Constant, Coord3, GridMap, Prefab};

use super::camera::TILE_SIZE;
use super::chunks::{CHUNK_TILES, ChunkId};
use super::dir_offsets::DirOffsets;
use super::geom::Point;
use crate::Document;

/// Light below this range is raised to it (`MINIMUM_USEFUL_LIGHT_RANGE`).
const MINIMUM_RANGE: f32 = 1.4;
/// The least distance falloff is worked out with (`LIGHTING_HEIGHT`).
const HEIGHT: f32 = 1.0;
/// What corner light is rounded to (`LIGHTING_ROUND_VALUE`).
const ROUND: f32 = 1.0 / 64.0;
/// Fixed point of the light corners add up, so taking a light away leaves exactly what was there.
const SCALE: f32 = 65536.0;

/// Source of chunk light versions: unique across all lighting, so a view never mistakes a new
/// version for one it has a mesh of.
static NEXT_VERSION: AtomicU64 = AtomicU64::new(1);

/// One light on a z-level.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Light {
    /// The tile it shines from.
    pub from: (i32, i32),
    pub range: f32,
    pub power: f32,
    /// 0 to 1 a channel.
    pub color: [f32; 3],
}

/// What a tile's area does to its light.
#[derive(Debug, Clone, Copy, PartialEq)]
struct AreaLight {
    /// Lights light the tile (`static_lighting`).
    lit: bool,
    /// Light every tile of the area gets.
    base: [f32; 3],
}

impl Default for AreaLight {
    fn default() -> AreaLight {
        AreaLight {
            lit: true,
            base: [0.0; 3],
        }
    }
}

/// What lighting needs of one atom, the same wherever it is.
#[derive(Debug, Clone, PartialEq)]
struct AtomLight {
    opaque: bool,
    emitter: Option<Emitter>,
}

/// An atom's light before its area and place have their say.
#[derive(Debug, Clone, PartialEq)]
struct Emitter {
    range: f32,
    power: f32,
    color: [f32; 3],
    /// Tiles the light comes from, from the atom's tile.
    step: (i32, i32),
    /// The fixture rule, if a fixture.
    fixture: Option<usize>,
    /// A fixture's colour is picked from its area's palette.
    random_color: bool,
    /// A fixture that supports night mode: its night range and power, and whether it is in
    /// night mode whatever its area.
    night: Option<(f32, f32, bool)>,
}

/// The lighting of one z-level.
struct Level {
    width: i32,
    height: i32,
    /// By tile, `(y - 1) * width + (x - 1)`.
    opaque: Vec<bool>,
    area: Vec<AreaLight>,
    /// The lights of each tile's atoms, for tiles that have any.
    lights: HashMap<usize, Vec<Light>>,
    /// What those lights add to each corner.
    applied: HashMap<usize, Vec<(usize, [i64; 3])>>,
    /// By corner, `j * (width + 1) + i`: corner (i, j) is the north-east one of tile (i, j).
    sum: Vec<[i64; 3]>,
    /// The light of each corner as drawn: scaled down and rounded.
    corners: Vec<[f32; 3]>,
    /// By chunk: changes whenever the light in it does.
    versions: Vec<u64>,
    columns: i32,
}

impl Level {
    fn tile(&self, x: i32, y: i32) -> Option<usize> {
        let inside = (1..=self.width).contains(&x) && (1..=self.height).contains(&y);
        inside.then(|| ((y - 1) * self.width + (x - 1)) as usize)
    }

    fn corner(&self, i: i32, j: i32) -> usize {
        (j * (self.width + 1) + i) as usize
    }

    fn is_opaque(&self, x: i32, y: i32) -> bool {
        self.tile(x, y).is_none_or(|index| self.opaque[index])
    }

    /// What a tile's lights add to each corner.
    fn contributions(&self, owner: usize, lights: &[Light]) -> Vec<(usize, [i64; 3])> {
        let (x, y) = (owner as i32 % self.width + 1, owner as i32 / self.width + 1);
        let mut out = Vec::new();
        for light in lights {
            let mut corners = Vec::new();
            for (tx, ty) in visible(self, x, y, light.range.ceil() as i32) {
                if self.is_opaque(tx, ty) {
                    continue;
                }
                for (i, j) in [(tx - 1, ty - 1), (tx, ty - 1), (tx - 1, ty), (tx, ty)] {
                    corners.push((i, j));
                }
            }
            corners.sort_unstable();
            corners.dedup();
            let (fx, fy) = (light.from.0 as f32, light.from.1 as f32);
            for (i, j) in corners {
                // Corner (i, j) is at (i + 0.5, j + 0.5) in tile coordinates.
                let dx = (i as f32 + 0.5 - fx).abs();
                let dy = (j as f32 + 0.5 - fy).abs();
                let distance = (dx + dy + (dx - dy).abs() * 0.4).max(HEIGHT);
                let falloff = 1.0 - (distance / (light.range + 1.0).max(1.0)).clamp(0.0, 1.0);
                let strength = falloff * light.power;
                if strength != 0.0 {
                    let channel = |c: f32| (strength * c * SCALE).round() as i64;
                    let [r, g, b] = light.color;
                    out.push((self.corner(i, j), [channel(r), channel(g), channel(b)]));
                }
            }
        }
        out
    }

    fn add(&mut self, applied: &[(usize, [i64; 3])], sign: i64) {
        for (corner, value) in applied {
            for (sum, value) in self.sum[*corner].iter_mut().zip(value) {
                *sum += sign * value;
            }
        }
    }

    /// Works out the drawn light of these corners again, and marks the chunks around them as
    /// changed.
    fn refresh(&mut self, corners: &[usize]) {
        let stride = (self.width + 1) as usize;
        let mut bounds: Option<(i32, i32, i32, i32)> = None;
        for &corner in corners {
            let lum = self.sum[corner].map(|v| v as f32 / SCALE);
            let largest = lum[0].max(lum[1]).max(lum[2]);
            let factor = if largest > 1.0 { 1.0 / largest } else { 1.0 };
            self.corners[corner] = lum.map(|v| (v * factor / ROUND).round() * ROUND);
            let (i, j) = ((corner % stride) as i32, (corner / stride) as i32);
            bounds = Some(match bounds {
                None => (i, j, i, j),
                Some((x0, y0, x1, y1)) => (x0.min(i), y0.min(j), x1.max(i), y1.max(j)),
            });
        }
        if let Some((x0, y0, x1, y1)) = bounds {
            // The tiles around those corners, and one more for sprites reaching over.
            self.bump(x0 - 1, y0 - 1, x1 + 2, y1 + 2);
        }
    }

    /// Marks the chunks of these tiles as changed.
    fn bump(&mut self, x0: i32, y0: i32, x1: i32, y1: i32) {
        let rows = (self.height + CHUNK_TILES - 1) / CHUNK_TILES;
        let chunk = |v: i32, last: i32| (v.clamp(1, last.max(1)) - 1) / CHUNK_TILES;
        for cy in chunk(y0, self.height)..=chunk(y1, self.height).min(rows - 1) {
            for cx in chunk(x0, self.width)..=chunk(x1, self.width).min(self.columns - 1) {
                let index = (cy * self.columns + cx) as usize;
                self.versions[index] = NEXT_VERSION.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    /// Takes away the lights of a tile and puts these in their place; returns the corners
    /// that changed.
    fn set_lights(&mut self, owner: usize, lights: Vec<Light>, changed: &mut Vec<usize>) {
        if let Some(old) = self.applied.remove(&owner) {
            self.add(&old, -1);
            changed.extend(old.iter().map(|(corner, _)| corner));
        }
        if lights.is_empty() {
            self.lights.remove(&owner);
            return;
        }
        let new = self.contributions(owner, &lights);
        self.add(&new, 1);
        changed.extend(new.iter().map(|(corner, _)| corner));
        self.applied.insert(owner, new);
        self.lights.insert(owner, lights);
    }
}

/// Tiles (x, y) seen from (x, y) within `radius` tiles (a square), as BYOND's `view()` sees
/// them, roughly: recursive shadowcasting, where opaque tiles are seen but hide what is behind
/// them. The tile itself is always seen.
fn visible(level: &Level, x: i32, y: i32, radius: i32) -> Vec<(i32, i32)> {
    // Octant transforms: (xx, xy, yx, yy).
    const OCTANTS: [(i32, i32, i32, i32); 8] = [
        (1, 0, 0, 1),
        (0, 1, 1, 0),
        (0, -1, 1, 0),
        (-1, 0, 0, 1),
        (-1, 0, 0, -1),
        (0, -1, -1, 0),
        (0, 1, -1, 0),
        (1, 0, 0, -1),
    ];
    let mut out = vec![(x, y)];
    for octant in OCTANTS {
        cast(level, (x, y), radius, 1, 1.0, 0.0, octant, &mut out);
    }
    out.retain(|&(x, y)| level.tile(x, y).is_some());
    out
}

/// One octant of [`visible`], from row `row` between slopes `start` and `end`.
#[allow(clippy::too_many_arguments)]
fn cast(
    level: &Level,
    origin: (i32, i32),
    radius: i32,
    row: i32,
    mut start: f32,
    end: f32,
    (xx, xy, yx, yy): (i32, i32, i32, i32),
    out: &mut Vec<(i32, i32)>,
) {
    if start < end {
        return;
    }
    let mut next_start = start;
    for distance in row..=radius {
        let mut blocked = false;
        let dy = -distance;
        for dx in -distance..=0 {
            let left = (dx as f32 - 0.5) / (dy as f32 + 0.5);
            let right = (dx as f32 + 0.5) / (dy as f32 - 0.5);
            if start < right {
                continue;
            }
            if end > left {
                break;
            }
            let x = origin.0 + dx * xx + dy * xy;
            let y = origin.1 + dx * yx + dy * yy;
            out.push((x, y));
            let opaque = level.is_opaque(x, y);
            if blocked {
                if opaque {
                    next_start = right;
                } else {
                    blocked = false;
                    start = next_start;
                }
            } else if opaque && distance < radius {
                blocked = true;
                cast(
                    level,
                    origin,
                    radius,
                    distance + 1,
                    start,
                    left,
                    (xx, xy, yx, yy),
                    out,
                );
                next_start = right;
            }
        }
        if blocked {
            break;
        }
    }
}

/// The lighting of a map, z-level by z-level as they are asked for.
pub struct Lighting {
    rules: Rules,
    offsets: DirOffsets,
    size: Coord3,
    /// The document revision the levels are up to date with ([`Lighting::sync`]).
    revision: u64,
    levels: Vec<Option<Level>>,
    /// By prefab: its path if it sets no vars, else its text form.
    atoms: HashMap<String, AtomLight>,
    areas: HashMap<String, AreaLight>,
}

impl Lighting {
    /// Lighting by the config's `[lighting]` rules, with atoms offset by `[[pixel_offsets]]` as
    /// they are in game.
    pub fn new(rules: Rules, pixel_offsets: Vec<PixelOffsets>) -> Lighting {
        Lighting {
            rules,
            offsets: DirOffsets::new(pixel_offsets),
            size: Coord3::new(0, 0, 0),
            revision: 0,
            levels: Vec::new(),
            atoms: HashMap::new(),
            areas: HashMap::new(),
        }
    }

    /// Atoms on this plane or above are drawn unlit.
    pub fn plane(&self) -> i32 {
        self.rules.plane
    }

    /// Brings the levels worked out so far up to date with `doc`, however it was changed.
    pub fn sync(&mut self, env: &Environment, doc: &Document) {
        let map = doc.map();
        match doc.changes_since(self.revision) {
            Some(changes) if changes.is_empty() && map.size() == self.size => {}
            Some(changes) if !changes.whole_map && map.size() == self.size => {
                self.update(env, map, &changes.tiles);
            }
            _ => self.reset(map.size()),
        }
        self.revision = doc.revision();
    }

    /// Forgets every level, for a map of `size`.
    fn reset(&mut self, size: Coord3) {
        self.size = size;
        self.levels = (0..size.z.max(0)).map(|_| None).collect();
    }

    /// Works out z-level `z` of `map` if it isn't yet. `map` must be the one last synced.
    pub fn prepare(&mut self, env: &Environment, map: &GridMap, z: i32) {
        if map.size() != self.size {
            self.reset(map.size());
        }
        let Some(slot) = z.checked_sub(1).and_then(|i| self.levels.get(i as usize)) else {
            return;
        };
        if slot.is_none() {
            let level = self.build(env, map, z);
            self.levels[(z - 1) as usize] = Some(level);
        }
    }

    fn build(&mut self, env: &Environment, map: &GridMap, z: i32) -> Level {
        let size = map.size();
        let (width, height) = (size.x, size.y);
        let tiles = (width * height) as usize;
        let corners = ((width + 1) * (height + 1)) as usize;
        let columns = (width + CHUNK_TILES - 1) / CHUNK_TILES;
        let rows = (height + CHUNK_TILES - 1) / CHUNK_TILES;
        let mut level = Level {
            width,
            height,
            opaque: vec![false; tiles],
            area: vec![AreaLight::default(); tiles],
            lights: HashMap::new(),
            applied: HashMap::new(),
            sum: vec![[0; 3]; corners],
            corners: vec![[0.0; 3]; corners],
            versions: (0..columns * rows)
                .map(|_| NEXT_VERSION.fetch_add(1, Ordering::Relaxed))
                .collect(),
            columns,
        };
        let mut lit = Vec::new();
        for y in 1..=height {
            for x in 1..=width {
                let (opaque, area, lights) = self.tile_state(env, map, Coord3::new(x, y, z));
                let index = level.tile(x, y).expect("inside");
                level.opaque[index] = opaque;
                level.area[index] = area;
                if !lights.is_empty() {
                    lit.push((index, lights));
                }
            }
        }
        let mut changed = Vec::new();
        for (index, lights) in lit {
            level.set_lights(index, lights, &mut changed);
        }
        let all: Vec<usize> = (0..corners).collect();
        level.refresh(&all);
        level
    }

    /// Takes edits of these tiles into the levels worked out so far.
    fn update(&mut self, env: &Environment, map: &GridMap, tiles: &[Coord3]) {
        // Starlight of space depends on the turfs around it.
        let mut tiles = tiles.to_vec();
        if self.rules.starlight.is_some() {
            let around = tiles.iter().flat_map(|c| {
                NEIGHBOURS
                    .iter()
                    .map(move |&(dx, dy)| Coord3::new(c.x + dx, c.y + dy, c.z))
            });
            tiles = tiles.iter().copied().chain(around).collect();
            tiles.sort_unstable_by_key(|c| (c.z, c.y, c.x));
            tiles.dedup();
        }
        for z in 1..=self.size.z {
            let Some(mut level) = self.levels[(z - 1) as usize].take() else {
                continue;
            };
            let mut relit = Vec::new();
            let mut blockers = Vec::new();
            for &coord in tiles.iter().filter(|c| c.z == z) {
                let Some(index) = level.tile(coord.x, coord.y) else {
                    continue;
                };
                let (opaque, area, lights) = self.tile_state(env, map, coord);
                if opaque != level.opaque[index] {
                    level.opaque[index] = opaque;
                    blockers.push((coord.x, coord.y));
                }
                if area != level.area[index] {
                    level.area[index] = area;
                    level.bump(coord.x - 1, coord.y - 1, coord.x + 1, coord.y + 1);
                }
                if !lights.is_empty() || level.lights.contains_key(&index) {
                    relit.push((index, lights));
                }
            }
            // Lights that see a tile that now hides more or less.
            if !blockers.is_empty() {
                let stride = level.width;
                for (&owner, lights) in &level.lights {
                    if relit.iter().any(|(index, _)| *index == owner) {
                        continue;
                    }
                    let (x, y) = (owner as i32 % stride + 1, owner as i32 / stride + 1);
                    let reach = lights.iter().map(|l| l.range.ceil() as i32).max();
                    let reach = reach.unwrap_or(0) + 1;
                    if blockers
                        .iter()
                        .any(|&(bx, by)| (bx - x).abs() <= reach && (by - y).abs() <= reach)
                    {
                        relit.push((owner, lights.clone()));
                    }
                }
            }
            let mut changed = Vec::new();
            for (index, lights) in relit {
                level.set_lights(index, lights, &mut changed);
            }
            changed.sort_unstable();
            changed.dedup();
            level.refresh(&changed);
            self.levels[(z - 1) as usize] = Some(level);
        }
    }

    /// A tile's opacity, its area's light, and the lights of its atoms.
    fn tile_state(
        &mut self,
        env: &Environment,
        map: &GridMap,
        coord: Coord3,
    ) -> (bool, AreaLight, Vec<Light>) {
        let Some(tile) = map.grid().get(coord) else {
            return (false, AreaLight::default(), Vec::new());
        };
        let area = tile.prefabs.iter().find(|p| is_area(p));
        let area_light = area.map_or_else(AreaLight::default, |area| self.area_light(env, area));
        let mut opaque = false;
        let mut lights = Vec::new();
        for (index, prefab) in tile.prefabs.iter().enumerate() {
            if is_area(prefab) {
                continue;
            }
            let atom = self.atom_light(env, prefab);
            opaque |= atom.opaque;
            if let Some(emitter) = &atom.emitter
                && let Some(light) = self.light(env, emitter, area, coord, index)
            {
                lights.push(light);
            }
        }
        if let Some(light) = self.starlight(env, map, coord, area) {
            lights.push(light);
        }
        (opaque, area_light, lights)
    }

    /// The starlight a tile's turf gives off, if any.
    fn starlight(
        &self,
        env: &Environment,
        map: &GridMap,
        coord: Coord3,
        area: Option<&Prefab>,
    ) -> Option<Light> {
        let star = self.rules.starlight.as_ref()?;
        let turf = turf_of(map, coord)?;
        if !constant(env, turf, &star.turf_var).is_some_and(Constant::to_bool) {
            return None;
        }
        let of = |prefab: &Prefab, types: &[String]| {
            types.iter().any(|base| is_subpath(&prefab.path, base))
        };
        let starlit = area
            .and_then(|area| constant(env, area, &star.area_var))
            .is_some_and(Constant::to_bool)
            || (of(turf, &star.space)
                && NEIGHBOURS.iter().any(|&(dx, dy)| {
                    let near = Coord3::new(coord.x + dx, coord.y + dy, coord.z);
                    turf_of(map, near).is_some_and(|turf| of(turf, &star.next_to))
                }));
        if !starlit || star.range <= 0.0 || star.power == 0.0 {
            return None;
        }
        Some(Light {
            from: (coord.x, coord.y),
            range: star.range.max(MINIMUM_RANGE),
            power: star.power,
            color: parse_color(&star.color).map_or([1.0; 3], lum),
        })
    }

    /// An emitter's light where it is, in its area.
    fn light(
        &self,
        env: &Environment,
        emitter: &Emitter,
        area: Option<&Prefab>,
        coord: Coord3,
        index: usize,
    ) -> Option<Light> {
        let rule = emitter.fixture.map(|rule| &self.rules.fixtures[rule]);
        let area_var = |name: &str| area.and_then(|area| constant(env, area, name));
        let (mut range, mut power) = (emitter.range, emitter.power);
        if let (Some(rule), Some((night_range, night_power, own))) = (rule, emitter.night) {
            let area_night = rule.night.as_ref().is_some_and(|night| {
                area_var(&night.area_night).is_some_and(|value| value.to_bool())
            });
            if own || area_night {
                (range, power) = (night_range, night_power);
            }
        }
        let mut color = emitter.color;
        if emitter.random_color
            && let Some(Constant::List(list)) = rule
                .and_then(|rule| rule.area_colors.as_deref())
                .and_then(area_var)
        {
            let colors: Vec<[f32; 3]> = list
                .iter()
                .filter_map(|(value, _)| value.as_str().and_then(parse_color))
                .map(lum)
                .collect();
            if !colors.is_empty() {
                color = colors[stable_pick(coord, index, colors.len())];
            }
        }
        if range <= 0.0 || power == 0.0 {
            return None;
        }
        let from = (coord.x + emitter.step.0, coord.y + emitter.step.1);
        Some(Light {
            from,
            range: range.max(MINIMUM_RANGE),
            power,
            color,
        })
    }

    fn area_light(&mut self, env: &Environment, area: &Prefab) -> AreaLight {
        let key = key(area);
        if let Some(&light) = self.areas.get(&key) {
            return light;
        }
        let rules = &self.rules;
        let lit = constant(env, area, &rules.area_static).is_none_or(Constant::to_bool);
        let alpha = constant(env, area, &rules.area_base_alpha)
            .and_then(Constant::to_float)
            .unwrap_or(0.0)
            .clamp(0.0, 255.0)
            / 255.0;
        let color = constant(env, area, &rules.area_base_color)
            .and_then(Constant::as_str)
            .and_then(parse_color)
            .map_or([1.0; 3], lum);
        let light = AreaLight {
            lit,
            base: color.map(|c| c * alpha),
        };
        self.areas.insert(key, light);
        light
    }

    fn atom_light(&mut self, env: &Environment, prefab: &Prefab) -> AtomLight {
        let key = key(prefab);
        if let Some(light) = self.atoms.get(&key) {
            return light.clone();
        }
        let opaque = constant(env, prefab, &self.rules.opacity).is_some_and(Constant::to_bool);
        let emitter = self.emitter(env, prefab);
        let light = AtomLight { opaque, emitter };
        self.atoms.insert(key, light.clone());
        light
    }

    fn emitter(&mut self, env: &Environment, prefab: &Prefab) -> Option<Emitter> {
        let number = |name: &str| constant(env, prefab, name).and_then(Constant::to_float);
        let truthy = |name: &str| constant(env, prefab, name).is_some_and(Constant::to_bool);
        let color = |name: &str| {
            constant(env, prefab, name)
                .and_then(Constant::as_str)
                .and_then(parse_color)
                .map_or([1.0; 3], lum)
        };
        let rules = &self.rules;
        let fixture = rules.fixtures.iter().position(|rule: &LightFixture| {
            rule.types.iter().any(|base| is_subpath(&prefab.path, base))
        });
        let mut emitter = match fixture {
            Some(index) => {
                let rule = &rules.fixtures[index];
                if let Some(on) = &rule.on
                    && number(&on.var) != Some(on.value as f32)
                {
                    return None;
                }
                let night = rule.night.as_ref().and_then(|night| {
                    truthy(&night.night_supported).then(|| {
                        (
                            number(&night.night_range).unwrap_or(0.0),
                            number(&night.night_power).unwrap_or(0.0),
                            truthy(&night.night),
                        )
                    })
                });
                Emitter {
                    range: number(&rule.range).unwrap_or(0.0),
                    power: number(&rule.power).unwrap_or(0.0),
                    color: color(&rule.color),
                    step: (0, 0),
                    fixture: Some(index),
                    random_color: rule.random_color.as_deref().is_some_and(truthy),
                    night,
                }
            }
            None => {
                if number(&rules.system.var) != Some(rules.system.value as f32) {
                    return None;
                }
                let (range, power) = (number(&rules.range)?, number(&rules.power)?);
                if range <= 0.0 || power == 0.0 {
                    return None;
                }
                Emitter {
                    range,
                    power,
                    color: color(&rules.color),
                    step: (0, 0),
                    fixture: None,
                    random_color: false,
                    night: None,
                }
            }
        };
        // GET_APPROXIMATE_PIXEL_DIR: offset 16 pixels or more, the light is on the next tile.
        let [px, py] = self.offsets.offset(env, prefab).unwrap_or_else(|| {
            let pixel = |name| number(name).unwrap_or(0.0) as i32;
            [pixel("pixel_x"), pixel("pixel_y")]
        });
        let step = |pixels: i32| match pixels {
            16.. => 1,
            ..=-16 => -1,
            _ => 0,
        };
        emitter.step = (step(px), step(py));
        Some(emitter)
    }

    fn level(&self, z: i32) -> Option<&Level> {
        self.levels.get(usize::try_from(z - 1).ok()?)?.as_ref()
    }

    /// Changes whenever the light in a chunk does (0 until its level is worked out).
    pub fn version(&self, id: ChunkId) -> u64 {
        let Some(level) = self.level(id.z) else {
            return 0;
        };
        let index = id.cy * level.columns + id.cx;
        usize::try_from(index)
            .ok()
            .and_then(|index| level.versions.get(index))
            .copied()
            .unwrap_or(0)
    }

    /// The light at `world` (world pixels) on something standing on `tile` of z-level `z`,
    /// 0 to 1 a channel; `None` if the level isn't worked out.
    pub fn light_at(&self, z: i32, tile: [i32; 2], world: Point) -> Option<[f32; 3]> {
        let level = self.level(z)?;
        let area = level.area[level.tile(tile[0], tile[1])?];
        let mut light = area.base;
        if area.lit {
            let gx = (world.x / TILE_SIZE).clamp(0.0, level.width as f32);
            let gy = (level.height as f32 - world.y / TILE_SIZE).clamp(0.0, level.height as f32);
            let (i, j) = (
                (gx.floor() as i32).min(level.width - 1),
                (gy.floor() as i32).min(level.height - 1),
            );
            let (fx, fy) = (gx - i as f32, gy - j as f32);
            let at = |i, j| level.corners[level.corner(i, j)];
            let (sw, se, nw, ne) = (at(i, j), at(i + 1, j), at(i, j + 1), at(i + 1, j + 1));
            for c in 0..3 {
                let south = sw[c] + (se[c] - sw[c]) * fx;
                let north = nw[c] + (ne[c] - nw[c]) * fx;
                light[c] += south + (north - south) * fy;
            }
        }
        Some(light.map(|c| c.clamp(0.0, 1.0)))
    }

    /// A tile's light at its middle; `None` if its level isn't worked out.
    pub fn tile_light(&self, coord: Coord3) -> Option<[f32; 3]> {
        let height = self.level(coord.z)?.height;
        let world = Point::new(
            (coord.x as f32 - 0.5) * TILE_SIZE,
            (height as f32 - coord.y as f32 + 0.5) * TILE_SIZE,
        );
        self.light_at(coord.z, [coord.x, coord.y], world)
    }

    /// The lights on z-level `z`, if it is worked out, in no order.
    pub fn lights(&self, z: i32) -> Vec<Light> {
        self.level(z)
            .map(|level| level.lights.values().flatten().copied().collect())
            .unwrap_or_default()
    }
}

/// The eight tiles around one.
const NEIGHBOURS: [(i32, i32); 8] = [
    (-1, -1),
    (0, -1),
    (1, -1),
    (-1, 0),
    (1, 0),
    (-1, 1),
    (0, 1),
    (1, 1),
];

/// The turf of a tile.
fn turf_of(map: &GridMap, coord: Coord3) -> Option<&Prefab> {
    let tile = map.grid().get(coord)?;
    tile.prefabs.iter().find(|p| is_subpath(&p.path, "/turf"))
}

fn is_area(prefab: &Prefab) -> bool {
    is_subpath(&prefab.path, "/area")
}

/// What lighting caches a prefab's results by.
fn key(prefab: &Prefab) -> String {
    if prefab.vars.is_empty() {
        prefab.path.clone()
    } else {
        prefab.to_string()
    }
}

fn constant<'a>(env: &'a Environment, prefab: &'a Prefab, name: &str) -> Option<&'a Constant> {
    match env.instance_var(prefab, name) {
        VarValue::Value(value) => Some(value),
        _ => None,
    }
}

/// A colour as light: 0 to 1 a channel.
fn lum(color: [u8; 3]) -> [f32; 3] {
    color.map(|c| c as f32 / 255.0)
}

/// One of `count`, picked by an atom's place so it is the same every time.
fn stable_pick(coord: Coord3, index: usize, count: usize) -> usize {
    // FNV-1a over the place.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for value in [coord.x, coord.y, coord.z, index as i32] {
        for byte in value.to_le_bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
    (hash % count as u64) as usize
}
