//! Aurora's mapmanip (see `DESIGN.md`, "Mapmanip"): run a map's `.jsonc` config on it, as the
//! game does when it loads the map, to see what it could look like; and check the config.
//!
//! The manipulations themselves are Aurora's code, copied into `sleepydmm-mapmanip`. This module
//! converts maps to and from its `GridMap`, runs it with a seed, pinned variants and open maps in
//! place of files, and reports what it inserted where.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use sleepydmm_map::{
    AtomKind, Constant, Coord3, GridMap, MapError, Op, Prefab, Tile, TileGrid, Transaction,
    atom_kind,
};
use sleepydmm_mapmanip::hooks::{self, Session};
use sleepydmm_mapmanip::mapmanip::{self as upstream, core as up};

pub use sleepydmm_mapmanip::hooks::Inserted;
pub use sleepydmm_mapmanip::mapmanip::MapManipulation as Manipulation;

/// What went wrong reading a config or running it. Upstream errors carry their chain of causes,
/// joined into the message.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct MapmanipError(pub String);

impl MapmanipError {
    fn from_eyre(error: &eyre::Report) -> MapmanipError {
        let causes: Vec<String> = error.chain().map(ToString::to_string).collect();
        MapmanipError(causes.join(": "))
    }
}

impl From<MapError> for MapmanipError {
    fn from(error: MapError) -> MapmanipError {
        MapmanipError(error.to_string())
    }
}

/// The config of the map at `map_path`, read as the game finds it: `x.jsonc` beside `x.dmm`.
pub fn config_path(map_path: &Path) -> PathBuf {
    map_path.with_extension("jsonc")
}

/// Reads a config as the game does (`//` comments are stripped, to the end of the line).
pub fn read_config(path: &Path) -> Result<Vec<Manipulation>, MapmanipError> {
    upstream::mapmanip_config_parse(path).map_err(|e| MapmanipError::from_eyre(&e))
}

/// Pinned variants: for an insert marker type and the bottom-left corner of the region it fills
/// ([`Inserted::at`]), the bottom-left corner of the submap to put there ([`Inserted::from`]).
pub type Picks = HashMap<(String, Coord3), Coord3>;

/// How to run a config.
#[derive(Clone, Debug, Default)]
pub struct Options<'a> {
    pub seed: u64,
    pub picks: Picks,
    /// Maps to use in place of reading their files (open maps, with their unsaved edits).
    pub open: Vec<(&'a Path, &'a GridMap)>,
    /// Leave out `RandomOrientation` (a preview drawn over the map can't be turned).
    pub skip_orientation: bool,
}

/// What a run made.
#[derive(Clone, Debug)]
pub struct Outcome {
    /// The map after the manipulations. Tiles keep the source map's keys where its size is
    /// unchanged, so saving it changes only what was manipulated.
    pub map: GridMap,
    /// The submaps inserted, in order.
    pub inserted: Vec<Insertion>,
    /// Manipulations left out, by name.
    pub skipped: Vec<String>,
}

/// A submap inserted, and which of its marker's variants it is.
#[derive(Clone, Debug, PartialEq)]
pub struct Insertion {
    pub inserted: Inserted,
    /// Every submap its marker could have had ([`variants`]), and its place among them.
    pub choices: Vec<Variant>,
    pub variant: usize,
}

impl Insertion {
    /// Which variant it is, counting from 1: `2/3`.
    pub fn variant_label(&self) -> String {
        format!("{}/{}", self.variant + 1, self.choices.len())
    }

    /// The pin that would keep this insertion as it is, for [`Picks`].
    pub fn pick_key(&self) -> (String, Coord3) {
        (self.inserted.marker_insert.clone(), self.inserted.at)
    }

    /// The last part of the insert marker's path (`mid` for `.../insert/ship/main/mid`).
    pub fn short_name(&self) -> &str {
        short_name(&self.inserted.marker_insert)
    }

    /// The tiles filled on the map, corner to corner.
    pub fn region(&self) -> (Coord3, Coord3) {
        let (at, size) = (self.inserted.at, self.inserted.size);
        (at, corner(at, size))
    }

    /// The tiles taken from the submaps file, corner to corner.
    pub fn source_region(&self) -> (Coord3, Coord3) {
        let (from, size) = (self.inserted.from, self.inserted.size);
        (from, corner(from, size))
    }
}

/// The last part of a type path.
pub fn short_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn corner(min: Coord3, size: Coord3) -> Coord3 {
    Coord3::new(min.x + size.x - 1, min.y + size.y - 1, min.z + size.z - 1)
}

/// A submap that can be picked for an insert marker: an extract marker in the submaps file.
#[derive(Clone, Debug, PartialEq)]
pub struct Variant {
    /// The marker's tile: the bottom-left corner of the submap.
    pub at: Coord3,
    pub weight: i32,
    pub singleton_id: Option<String>,
}

/// The extract markers of type `marker` in `submaps`, in the order runs consider them.
pub fn variants(submaps: &GridMap, marker: &str) -> Vec<Variant> {
    let mut found: Vec<Variant> = Vec::new();
    for (coord, tile) in submaps.grid().iter() {
        // As upstream, one per tile (the last).
        if let Some(prefab) = tile.prefabs.iter().rev().find(|p| p.path == marker) {
            found.push(Variant {
                at: coord,
                weight: prefab
                    .vars
                    .get("weight")
                    .and_then(Constant::to_int)
                    .unwrap_or(1),
                singleton_id: prefab
                    .vars
                    .get("singleton_id")
                    .filter(|v| !v.is_null())
                    .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_owned)),
            });
        }
    }
    found.sort_by_key(|v| (v.at.z, v.at.y, v.at.x));
    found
}

/// Every `SubmapExtractInsert` in `config`, with those inside `RepeatManipulations`, each once.
pub fn submap_inserts(config: &[Manipulation]) -> Vec<SubmapInsert<'_>> {
    let mut found = Vec::new();
    for manipulation in config {
        match manipulation {
            Manipulation::SubmapExtractInsert {
                submap_size_x,
                submap_size_y,
                submap_size_z,
                submaps_dmm,
                marker_extract,
                marker_insert,
                submaps_can_repeat,
            } => found.push(SubmapInsert {
                size: Coord3::new(
                    *submap_size_x as i32,
                    *submap_size_y as i32,
                    *submap_size_z as i32,
                ),
                submaps_dmm,
                marker_extract,
                marker_insert,
                can_repeat: *submaps_can_repeat,
            }),
            Manipulation::RepeatManipulations { what, .. } => found.extend(submap_inserts(what)),
            Manipulation::RandomOrientation | Manipulation::MazegenHauberk(..) => {}
        }
    }
    found
}

/// A `SubmapExtractInsert` manipulation.
#[derive(Clone, Copy, Debug)]
pub struct SubmapInsert<'a> {
    pub size: Coord3,
    /// As the config names it, relative to the map's folder.
    pub submaps_dmm: &'a str,
    pub marker_extract: &'a str,
    pub marker_insert: &'a str,
    pub can_repeat: bool,
}

/// The name of a manipulation, for lists.
pub fn describe(manipulation: &Manipulation) -> String {
    match manipulation {
        Manipulation::SubmapExtractInsert {
            marker_insert,
            submap_size_x,
            submap_size_y,
            submap_size_z,
            ..
        } => {
            let z = if *submap_size_z == 1 {
                String::new()
            } else {
                format!("×{submap_size_z}")
            };
            format!(
                "Submaps: {} ({submap_size_x}×{submap_size_y}{z})",
                short_name(marker_insert)
            )
        }
        Manipulation::RandomOrientation => "Random orientation".to_owned(),
        Manipulation::MazegenHauberk(..) => "Maze generation".to_owned(),
        Manipulation::RepeatManipulations { times, what } => {
            format!("Repeat {times} times: {} manipulations", what.len())
        }
    }
}

/// The submaps files a config reads, joined to `map_dir`, each once.
pub fn submaps_files(map_dir: &Path, config: &[Manipulation]) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = Vec::new();
    for insert in submap_inserts(config) {
        let path = map_dir.join(insert.submaps_dmm);
        if !files.contains(&path) {
            files.push(path);
        }
    }
    files
}

/// The open map of the file at `path`, if `open` has it.
fn find_open<'a>(path: &Path, open: &[(&Path, &'a GridMap)]) -> Option<&'a GridMap> {
    let canonical = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let wanted = canonical(path);
    open.iter()
        .find(|(p, _)| canonical(p) == wanted)
        .map(|(_, map)| *map)
}

fn read(path: &Path) -> Result<GridMap, MapmanipError> {
    GridMap::from_file(path).map_err(|e| MapmanipError(format!("{}: {e}", path.display())))
}

/// Runs `config` on `map`, whose file is in `map_dir` (submaps files are found from there).
pub fn run(
    map: &GridMap,
    map_dir: &Path,
    config: &[Manipulation],
    options: &Options,
) -> Result<Outcome, MapmanipError> {
    Job::new(map, map_dir, config, options).run()
}

/// A run made ready to go to another thread: it owns copies of what it needs. Runs take a while
/// on big maps (half a second for the largest of Aurora's), so the editor runs them aside.
#[derive(Clone, Debug)]
pub struct Job {
    map: GridMap,
    map_dir: PathBuf,
    config: Vec<Manipulation>,
    skipped: Vec<String>,
    seed: u64,
    picks: Picks,
    /// The submaps files, with their maps if they are open; the rest are read by [`Job::run`].
    submaps: Vec<(PathBuf, Option<GridMap>)>,
}

impl Job {
    pub fn new(map: &GridMap, map_dir: &Path, config: &[Manipulation], options: &Options) -> Job {
        let mut skipped = Vec::new();
        let config = if options.skip_orientation {
            without_orientation(config, &mut skipped)
        } else {
            config.to_vec()
        };
        let submaps = submaps_files(map_dir, &config)
            .into_iter()
            .map(|path| {
                let open = find_open(&path, &options.open).cloned();
                (path, open)
            })
            .collect();
        Job {
            map: map.clone(),
            map_dir: map_dir.to_path_buf(),
            config,
            skipped,
            seed: options.seed,
            picks: options.picks.clone(),
            submaps,
        }
    }

    pub fn run(self) -> Result<Outcome, MapmanipError> {
        let mut submaps: Vec<(PathBuf, GridMap)> = Vec::new();
        for (path, open) in self.submaps {
            let loaded = match open {
                Some(map) => map,
                None => read(&path)?,
            };
            submaps.push((path, loaded));
        }

        let mut session = Session::new(self.seed);
        session.picks = self.picks;
        // Read once here rather than by every manipulation that names them.
        session.maps = submaps
            .iter()
            .map(|(path, map)| (path.clone(), to_upstream(map)))
            .collect();
        let mut manipulated = to_upstream(&self.map);
        let (result, session) = hooks::run(session, || {
            upstream::apply_manipulations(
                &self.map_dir,
                &mut manipulated,
                &mut Vec::new(),
                &self.config,
            )
        });
        result.map_err(|e| MapmanipError::from_eyre(&e))?;

        let mut known: HashMap<(PathBuf, String), Vec<Variant>> = HashMap::new();
        let mut inserted = Vec::new();
        for record in session.inserted {
            let all = known
                .entry((record.submaps_dmm.clone(), record.marker_extract.clone()))
                .or_insert_with(|| {
                    submaps
                        .iter()
                        .find(|(path, _)| *path == record.submaps_dmm)
                        .map(|(_, submaps)| variants(submaps, &record.marker_extract))
                        .unwrap_or_default()
                });
            inserted.push(Insertion {
                variant: all.iter().position(|v| v.at == record.from).unwrap_or(0),
                choices: all.clone(),
                inserted: record,
            });
        }
        Ok(Outcome {
            map: from_upstream(self.map, &manipulated),
            inserted,
            skipped: self.skipped,
        })
    }
}

/// `config` without `RandomOrientation`, whose names go to `skipped`.
fn without_orientation(config: &[Manipulation], skipped: &mut Vec<String>) -> Vec<Manipulation> {
    let mut kept = Vec::new();
    for manipulation in config {
        match manipulation {
            Manipulation::RandomOrientation => skipped.push(describe(manipulation)),
            Manipulation::RepeatManipulations { times, what } => {
                kept.push(Manipulation::RepeatManipulations {
                    times: *times,
                    what: without_orientation(what, skipped),
                });
            }
            other => kept.push(other.clone()),
        }
    }
    kept
}

fn to_upstream(map: &GridMap) -> up::GridMap {
    let size = map.size();
    let mut grid = up::TileGrid::new(size.x, size.y, size.z);
    for (coord, tile) in map.grid().iter() {
        grid.insert(
            &coord,
            up::Tile {
                key_suggestion: Default::default(),
                prefabs: tile.prefabs.clone(),
            },
        );
    }
    up::GridMap { size, grid }
}

/// `source` with the tiles of `manipulated`, keeping `source`'s keys where it can.
fn from_upstream(mut source: GridMap, manipulated: &up::GridMap) -> GridMap {
    let same_size = manipulated.size == source.size();
    let grid = TileGrid::from_fn(manipulated.size, |coord| {
        let prefabs = manipulated
            .grid
            .get(&coord)
            .map(|t| t.prefabs.clone())
            .unwrap_or_default();
        let key = same_size
            .then(|| source.grid().get(coord).and_then(|t| t.key_suggestion))
            .flatten();
        Tile {
            key_suggestion: key,
            prefabs,
        }
    });
    let mut tx = Transaction::new();
    tx.push(Op::SetGrid(Box::new(grid)));
    // The grid is whole and every tile came from a map, so this can't fail.
    source
        .apply(tx)
        .expect("a manipulated grid is a valid grid");
    source
}

/// Something wrong with a config, found without running it.
#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    /// The `SubmapExtractInsert` it is about (as [`submap_inserts`] lists them), if any.
    pub manipulation: Option<usize>,
    pub message: String,
}

/// Checks `config` for `map` (in `map_dir`) without running it: submaps files that can't be
/// read, markers with no submaps, submaps off the edge of their file or with a tile lacking a turf
/// or area, insert regions off the map, and insert markers found nowhere (a misspelt type does
/// nothing in game, silently). With `known`, marker types it doesn't know are reported too.
///
/// Running too few submaps for the insert points is not checked: earlier submaps cover insert
/// markers and bring others, so only a run can tell. [`run`] reports it.
pub fn check(
    map: &GridMap,
    map_dir: &Path,
    config: &[Manipulation],
    open: &[(&Path, &GridMap)],
    known: Option<&dyn Fn(&str) -> bool>,
) -> Vec<Problem> {
    let mut problems = Vec::new();
    let mut submaps: HashMap<PathBuf, Option<GridMap>> = HashMap::new();
    for path in submaps_files(map_dir, config) {
        let loaded = match find_open(&path, open).map_or_else(|| read(&path), |m| Ok(m.clone())) {
            Ok(loaded) => Some(loaded),
            Err(error) => {
                problems.push(Problem {
                    manipulation: None,
                    message: format!("Can't read the submaps file: {error}"),
                });
                None
            }
        };
        submaps.insert(path, loaded);
    }
    // Insert markers can come from a submaps file, put in by an earlier manipulation.
    let count_markers = |m: &GridMap, marker: &str| {
        m.grid()
            .tiles()
            .iter()
            .filter(|t| t.prefabs.iter().any(|p| p.path == marker))
            .count()
    };

    for (n, insert) in submap_inserts(config).iter().enumerate() {
        let mut problem = |message: String| {
            problems.push(Problem {
                manipulation: Some(n),
                message,
            })
        };
        let name = short_name(insert.marker_insert);
        if let Some(known) = known {
            for marker in [insert.marker_extract, insert.marker_insert] {
                if !known(marker) {
                    problem(format!("{marker} is not a type in the code"));
                }
            }
        }
        if insert.size.x < 1 || insert.size.y < 1 || insert.size.z < 1 {
            problem(format!(
                "{name}: submap size {} is not positive",
                insert.size
            ));
            continue;
        }
        let Some(Some(source)) = submaps.get(&map_dir.join(insert.submaps_dmm)) else {
            continue;
        };

        let found = variants(source, insert.marker_extract);
        if found.is_empty() {
            problem(format!(
                "{name}: no {} markers in {}",
                short_name(insert.marker_extract),
                insert.submaps_dmm
            ));
        }
        for variant in &found {
            let far = corner(variant.at, insert.size);
            if !source.grid().contains(far) {
                problem(format!(
                    "{name}: the submap at {} goes off the edge of {}",
                    variant.at, insert.submaps_dmm
                ));
                continue;
            }
            if let Some(coord) = first_incomplete(source, variant.at, far) {
                problem(format!(
                    "{name}: the submap at {} has a tile without a turf or area, at {coord}",
                    variant.at
                ));
            }
        }

        let mut in_map = 0;
        for (coord, tile) in map.grid().iter() {
            let Some(marker) = tile.prefabs.iter().find(|p| p.path == insert.marker_insert) else {
                continue;
            };
            in_map += 1;
            let at = insert_corner(coord, marker_dir(marker), insert.size);
            if !map.grid().contains(at) || !map.grid().contains(corner(at, insert.size)) {
                problem(format!(
                    "{name}: the insert marker at {coord} fills tiles off the map"
                ));
            }
        }
        let in_submaps: usize = submaps
            .values()
            .flatten()
            .map(|m| count_markers(m, insert.marker_insert))
            .sum();
        if in_map + in_submaps == 0 {
            problem(format!(
                "{name}: no {name} insert markers on the map or in its submaps, so it does nothing"
            ));
        }
    }
    problems
}

/// The first tile between `min` and `max` (corners) without a turf or an area.
fn first_incomplete(map: &GridMap, min: Coord3, max: Coord3) -> Option<Coord3> {
    for z in min.z..=max.z {
        for y in min.y..=max.y {
            for x in min.x..=max.x {
                let coord = Coord3::new(x, y, z);
                let tile = map.grid().get(coord)?;
                let has = |kind| tile.prefabs.iter().any(|p| atom_kind(&p.path) == kind);
                if !has(AtomKind::Turf) || !has(AtomKind::Area) {
                    return Some(coord);
                }
            }
        }
    }
    None
}

/// An insert marker's `dir`; NORTHEAST if unset, as upstream.
fn marker_dir(marker: &Prefab) -> i32 {
    marker
        .vars
        .get("dir")
        .and_then(Constant::to_int)
        .unwrap_or(NORTHEAST)
}

const NORTH: i32 = 1;
const SOUTH: i32 = 2;
const EAST: i32 = 4;
const WEST: i32 = 8;
const NORTHEAST: i32 = NORTH | EAST;
const NORTHWEST: i32 = NORTH | WEST;
const SOUTHEAST: i32 = SOUTH | EAST;
const SOUTHWEST: i32 = SOUTH | WEST;

/// The bottom-left corner of the region an insert marker at `marker` with direction `dir` fills.
/// The same as upstream's `mapmanip_submap_extract_insert` (an unknown `dir` counts as NORTHEAST),
/// which runs don't need: they record the corner. Checks do.
pub fn insert_corner(marker: Coord3, dir: i32, size: Coord3) -> Coord3 {
    let (mut x, mut y) = (marker.x, marker.y);
    match dir {
        NORTH => x -= size.x / 2,
        SOUTH => {
            x -= size.x / 2;
            y -= size.y - 1;
        }
        EAST => y -= size.y / 2,
        WEST => {
            x -= size.x - 1;
            y -= size.y / 2;
        }
        NORTHWEST => x -= size.x - 1,
        SOUTHEAST => y -= size.y - 1,
        SOUTHWEST => {
            x -= size.x - 1;
            y -= size.y - 1;
        }
        _ => {}
    }
    Coord3::new(x, y, marker.z)
}

#[cfg(test)]
mod tests;
