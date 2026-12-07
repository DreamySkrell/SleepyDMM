//! Turning and flipping: what a selection or a whole map becomes when rotated or mirrored.
//!
//! [`Orientation`] is one of the eight ways a square can be turned or flipped, and turns
//! directions, pixel offsets and tile positions. [`Reorienter`] turns one atom with its tile, by
//! the first of these that applies:
//!
//! - a cable (the config's `[orient] cables`): the ends in its `icon_state` (`"1-2"`) turn, and a
//!   named cable type that set them becomes the type of its family with the new ends;
//! - a type named by a dir (`apc/north`): it becomes its sibling named by the new dir (`apc/east`),
//!   which has the right `dir` and pixel offsets; vars the map sets that only repeated the old
//!   type's are dropped, others turn;
//! - anything else: its `dir` turns if its icon state has several dirs or the map sets it, and its
//!   pixel offsets turn as a vector. Offsets the config's `[[pixel_offsets]]` gives for its dir
//!   become those for the new dir.
//!
//! Mirroring also swaps the config's `mirror_pairs`, and mirrors the dirs of `mirror_dirs` types
//! by their tables (floor decals, whose dir names a corner). Areas never change. What can't be
//! turned right (no sibling for the new dir, an atom larger than a tile) is turned as well as it
//! can be and listed in a [`Report`] for the mapper to check.

use std::collections::{BTreeMap, HashMap};

use sleepydmm_env::{
    DIR_NAMES, Environment, IconCache, Orient, PixelOffsets, SOUTH, VarValue, is_subpath,
};
use sleepydmm_map::{
    AtomKind, Constant, Coord3, GridMap, Op, Prefab, Tile, TileGrid, Transaction, atom_kind,
    format_value,
};

use crate::autoconnect::wires::{cable_type, parse_ends};

use crate::view::dir_offsets::DirOffsets;

/// A tile's size in pixels.
const TILE_PIXELS: i32 = 32;

/// One of the eight ways to turn or flip a square: mirrored left to right (if `mirrored`), then
/// turned clockwise by `turns` quarter turns. They combine ([`then`](Orientation::then)) and
/// undo ([`inverse`](Orientation::inverse)).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Orientation {
    mirrored: bool,
    turns: u8,
}

impl Orientation {
    pub const IDENTITY: Orientation = Orientation::new(false, 0);
    pub const CLOCKWISE: Orientation = Orientation::new(false, 1);
    pub const HALF_TURN: Orientation = Orientation::new(false, 2);
    pub const ANTICLOCKWISE: Orientation = Orientation::new(false, 3);
    /// Left and right swapped.
    pub const FLIP_HORIZONTAL: Orientation = Orientation::new(true, 0);
    /// Top and bottom swapped.
    pub const FLIP_VERTICAL: Orientation = Orientation::new(true, 2);

    pub const ALL: [Orientation; 8] = [
        Orientation::new(false, 0),
        Orientation::new(false, 1),
        Orientation::new(false, 2),
        Orientation::new(false, 3),
        Orientation::new(true, 0),
        Orientation::new(true, 1),
        Orientation::new(true, 2),
        Orientation::new(true, 3),
    ];

    /// Mirrored left to right (if `mirrored`), then turned clockwise `turns` times.
    pub const fn new(mirrored: bool, turns: u8) -> Orientation {
        Orientation {
            mirrored,
            turns: turns % 4,
        }
    }

    pub fn is_mirrored(self) -> bool {
        self.mirrored
    }

    /// Clockwise quarter turns after the mirror.
    pub fn turns(self) -> u8 {
        self.turns
    }

    /// The same turns without the mirror.
    fn turn_only(self) -> Orientation {
        Orientation::new(false, self.turns)
    }

    /// A short name, for undo steps and the CLI.
    pub fn name(self) -> &'static str {
        match (self.mirrored, self.turns) {
            (false, 0) => "Identity",
            (false, 1) => "Rotate Clockwise",
            (false, 2) => "Rotate 180°",
            (false, _) => "Rotate Anticlockwise",
            (true, 0) => "Flip Horizontally",
            (true, 1) => "Flip Across the Anti-Diagonal",
            (true, 2) => "Flip Vertically",
            (true, _) => "Flip Across the Diagonal",
        }
    }

    /// A vector (x right, y up), such as a pixel offset.
    pub fn vector(self, x: i32, y: i32) -> (i32, i32) {
        let (mut x, mut y) = if self.mirrored { (-x, y) } else { (x, y) };
        for _ in 0..self.turns {
            (x, y) = (y, -x);
        }
        (x, y)
    }

    /// `self`, then `next`.
    pub fn then(self, next: Orientation) -> Orientation {
        // Find the orientation that moves two independent vectors as the pair does.
        let moved = |o: Orientation, (x, y)| o.vector(x, y);
        let target = [(1, 0), (0, 1)].map(|v| moved(next, moved(self, v)));
        *Orientation::ALL
            .iter()
            .find(|o| [(1, 0), (0, 1)].map(|v| moved(**o, v)) == target)
            .expect("orientations form a group")
    }

    /// The orientation that undoes this one.
    pub fn inverse(self) -> Orientation {
        *Orientation::ALL
            .iter()
            .find(|o| self.then(**o) == Orientation::IDENTITY)
            .expect("orientations form a group")
    }

    /// A BYOND `dir` (bit flags: 1 north, 2 south, 4 east, 8 west). Up and down (16, 32) and
    /// dirs that aren't a direction (0; north and south, or east and west, together) stay as
    /// they are.
    pub fn dir(self, dir: i32) -> i32 {
        if !is_direction(dir) {
            return dir;
        }
        let has = |bit: i32| i32::from(dir & bit != 0);
        let (x, y) = (has(4) - has(8), has(1) - has(2));
        if (x, y) == (0, 0) {
            return dir;
        }
        let (x, y) = self.vector(x, y);
        let bits = match x {
            1 => 4,
            -1 => 8,
            _ => 0,
        } | match y {
            1 => 1,
            -1 => 2,
            _ => 0,
        };
        (dir & !15) | bits
    }

    /// The width and height of a `width` × `height` box once turned.
    pub fn size(self, width: i32, height: i32) -> (i32, i32) {
        if self.turns % 2 == 1 {
            (height, width)
        } else {
            (width, height)
        }
    }

    /// Where cell (`x`, `y`) of a `width` × `height` box (from 0, y up) goes in the turned box.
    pub fn cell(self, (x, y): (i32, i32), (width, height): (i32, i32)) -> (i32, i32) {
        // From the box's centre, in half cells.
        let (dx, dy) = self.vector(2 * x - (width - 1), 2 * y - (height - 1));
        let (new_width, new_height) = self.size(width, height);
        ((dx + new_width - 1) / 2, (dy + new_height - 1) / 2)
    }
}

/// True if the low four bits of a `dir` name a direction: not 0, and not both north and south or
/// both east and west.
fn is_direction(dir: i32) -> bool {
    dir & 15 != 0 && dir & 3 != 3 && dir & 12 != 12
}

/// The point a selection turns about, in half tiles (so it can be a tile's centre or a corner
/// between tiles). A floating selection keeps its pivot, so turning it back and forth puts it
/// back where it was even when the centre falls between tiles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pivot {
    x2: i32,
    y2: i32,
    z: i32,
}

impl Pivot {
    /// The centre of the tiles' bounding box; `None` without tiles.
    pub fn of(tiles: impl IntoIterator<Item = Coord3>) -> Option<Pivot> {
        let (min, max) = bounds(tiles)?;
        Some(Pivot {
            x2: min.x + max.x,
            y2: min.y + max.y,
            z: min.z,
        })
    }

    /// The pivot moved by whole tiles.
    pub fn translated(self, dx: i32, dy: i32) -> Pivot {
        Pivot {
            x2: self.x2 + 2 * dx,
            y2: self.y2 + 2 * dy,
            z: self.z,
        }
    }
}

/// The lowest and highest x and y of the tiles (the z of the first).
fn bounds(tiles: impl IntoIterator<Item = Coord3>) -> Option<(Coord3, Coord3)> {
    let mut tiles = tiles.into_iter();
    let first = tiles.next()?;
    Some(tiles.fold((first, first), |(min, max), c| {
        (
            Coord3::new(min.x.min(c.x), min.y.min(c.y), min.z),
            Coord3::new(max.x.max(c.x), max.y.max(c.y), max.z),
        )
    }))
}

/// Where each of `tiles` (all on one z-level) goes when their bounding box turns about `pivot`:
/// the turned box is centred on the pivot, rounded down where it falls between tiles. In the
/// order given.
pub fn turn_tiles(tiles: &[Coord3], orientation: Orientation, pivot: Pivot) -> Vec<Coord3> {
    let Some((min, max)) = bounds(tiles.iter().copied()) else {
        return Vec::new();
    };
    let size = (max.x - min.x + 1, max.y - min.y + 1);
    let (width, height) = orientation.size(size.0, size.1);
    let new_min = (
        (pivot.x2 - (width - 1)).div_euclid(2),
        (pivot.y2 - (height - 1)).div_euclid(2),
    );
    tiles
        .iter()
        .map(|c| {
            let (x, y) = orientation.cell((c.x - min.x, c.y - min.y), size);
            Coord3::new(new_min.0 + x, new_min.1 + y, pivot.z)
        })
        .collect()
}

/// What a turn did that the mapper should check: messages, each with the tiles (where they ended
/// up) of the atoms it is about.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Report {
    pub check: BTreeMap<String, Vec<Coord3>>,
}

impl Report {
    /// Adds what the reorienter noted since it was last asked, for atoms now on `tile`.
    pub fn add(&mut self, reorienter: &mut Reorienter, tile: Coord3) {
        for message in reorienter.take_notes().into_keys() {
            self.check.entry(message).or_default().push(tile);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.check.is_empty()
    }
}

/// A `mirror_dirs` rule, ready to use.
#[derive(Debug)]
struct MirrorTable {
    types: Vec<String>,
    when: Vec<(String, String)>,
    dirs: HashMap<i32, i32>,
}

/// Turns atoms by the codebase's rules (see the [module docs](self)), noting what to check.
pub struct Reorienter<'a> {
    env: &'a Environment,
    rules: &'a Orient,
    icons: &'a mut IconCache,
    offsets: DirOffsets,
    mirror_tables: Vec<MirrorTable>,
    noted: BTreeMap<String, usize>,
    /// Atoms already turned, by orientation and prefab (as text), with what they noted: maps
    /// repeat the same prefabs a lot.
    cache: HashMap<(Orientation, String), (Prefab, Vec<String>)>,
    /// What the atom being turned notes.
    notes: Vec<String>,
}

fn dir_of_name(name: &str) -> Option<i32> {
    DIR_NAMES.iter().find(|(n, _)| *n == name).map(|&(_, d)| d)
}

fn name_of_dir(dir: i32) -> Option<&'static str> {
    DIR_NAMES.iter().find(|&&(_, d)| d == dir).map(|&(n, _)| n)
}

/// A prefab as text, exactly (not SpacemanDMM's lossy formatting).
fn prefab_key(prefab: &Prefab) -> String {
    let mut key = prefab.path.clone();
    for (name, value) in &prefab.vars {
        key.push(';');
        key.push_str(name);
        key.push('=');
        key.push_str(&format_value(value));
    }
    key
}

/// BYOND's values of the vars turned, for types the code lacks.
fn builtin_default(name: &str) -> Option<i32> {
    match name {
        "dir" => Some(SOUTH),
        "pixel_x" | "pixel_y" => Some(0),
        _ => None,
    }
}

fn int(value: VarValue<'_>) -> Option<i32> {
    value.constant().and_then(Constant::to_int)
}

impl<'a> Reorienter<'a> {
    /// `rules` from the codebase config's `[orient]`, `offsets` from its `[[pixel_offsets]]`;
    /// `icons` says how many dirs an atom's icon state has.
    pub fn new(
        env: &'a Environment,
        rules: &'a Orient,
        offsets: &[PixelOffsets],
        icons: &'a mut IconCache,
    ) -> Reorienter<'a> {
        let mirror_tables = rules
            .mirror_dirs
            .iter()
            .map(|rule| MirrorTable {
                types: rule.types.clone(),
                when: rule.when.clone().into_iter().collect(),
                dirs: (rule.dirs.iter())
                    .filter_map(|(from, to)| Some((dir_of_name(from)?, dir_of_name(to)?)))
                    .collect(),
            })
            .collect();
        Reorienter {
            env,
            rules,
            icons,
            offsets: DirOffsets::new(offsets.to_vec()),
            mirror_tables,
            noted: BTreeMap::new(),
            cache: HashMap::new(),
            notes: Vec::new(),
        }
    }

    /// What was noted since last asked, each message with the number of atoms it is about.
    pub fn take_notes(&mut self) -> BTreeMap<String, usize> {
        std::mem::take(&mut self.noted)
    }

    /// The atom as it is once its tile turns.
    pub fn atom(&mut self, prefab: &Prefab, orientation: Orientation) -> Prefab {
        if orientation == Orientation::IDENTITY || atom_kind(&prefab.path) == AtomKind::Area {
            return prefab.clone();
        }
        let key = (orientation, prefab_key(prefab));
        if let Some((turned, notes)) = self.cache.get(&key) {
            for note in notes {
                *self.noted.entry(note.clone()).or_default() += 1;
            }
            return turned.clone();
        }
        let turned = self.turn_atom(prefab, orientation);
        let notes = std::mem::take(&mut self.notes);
        for note in &notes {
            *self.noted.entry(note.clone()).or_default() += 1;
        }
        self.cache.insert(key, (turned.clone(), notes));
        turned
    }

    fn turn_atom(&mut self, prefab: &Prefab, orientation: Orientation) -> Prefab {
        let mut prefab = prefab.clone();
        self.check_size(&prefab);
        if orientation.is_mirrored() {
            self.swap_mirror_pair(&mut prefab);
        }
        if !self.cable(&mut prefab, orientation) && !self.named(&mut prefab, orientation) {
            self.dir_and_offsets(&mut prefab, orientation);
        }
        prefab
    }

    /// The atoms of a tile, each turned.
    pub fn atoms(&mut self, prefabs: &[Prefab], orientation: Orientation) -> Vec<Prefab> {
        prefabs.iter().map(|p| self.atom(p, orientation)).collect()
    }

    /// Notes atoms that cover more than their tile: they stay at their tile, so what they cover
    /// moves.
    fn check_size(&mut self, prefab: &Prefab) {
        let env = self.env;
        let var = |name: &str| int(env.instance_var(prefab, name));
        let bounds = ["bound_width", "bound_height"]
            .iter()
            .any(|name| var(name).is_some_and(|v| v > TILE_PIXELS));
        let tiles =
            (self.rules.tile_count_vars.iter()).any(|name| var(name).is_some_and(|v| v > 1));
        if bounds || tiles {
            self.notes
                .push(format!("{} covers more than its tile", prefab.path));
        }
    }

    /// How many dirs the atom's icon state has (1 if it has no icon).
    fn dir_count(&mut self, prefab: &Prefab) -> u32 {
        let vars = self.env.render_vars(prefab);
        vars.icon
            .as_deref()
            .and_then(|icon| self.icons.state_dirs(icon, &vars.icon_state))
            .unwrap_or(1)
    }

    /// Sets an int var, or removes it if that is the type's value.
    fn set_int(&self, prefab: &mut Prefab, name: &str, value: i32) {
        self.set_int_keeping(prefab, name, value, false);
    }

    /// Sets an int var; if it is the type's value, removes it unless `keep`. A type the code
    /// lacks counts as having BYOND's values (`dir` south, offsets 0).
    fn set_int_keeping(&self, prefab: &mut Prefab, name: &str, value: i32, keep: bool) {
        let default = match self.env.find(&prefab.path) {
            Some(id) => int(self.env.type_var(id, name)),
            None => builtin_default(name),
        };
        if default == Some(value) && !keep {
            prefab.vars.shift_remove(name);
        } else if let Some(old) = prefab.vars.get_mut(name) {
            *old = Constant::Float(value as f32);
        } else {
            prefab
                .vars
                .insert(name.to_owned(), Constant::Float(value as f32));
        }
    }

    /// An int var of the atom: its own, else its type's, else `default`.
    fn int_var(&self, prefab: &Prefab, name: &str, default: i32) -> i32 {
        int(self.env.instance_var(prefab, name)).unwrap_or(default)
    }

    /// The dir an atom with `dir` gets, by its `mirror_dirs` table when mirrored.
    fn turn_dir(&self, prefab: &Prefab, dir: i32, orientation: Orientation) -> i32 {
        if orientation.is_mirrored()
            && let Some(table) = self.mirror_table(prefab)
            && let Some(&mirrored) = table.dirs.get(&dir)
        {
            return orientation.turn_only().dir(mirrored);
        }
        orientation.dir(dir)
    }

    /// The `mirror_dirs` rule of the longest type path that covers the atom.
    fn mirror_table(&self, prefab: &Prefab) -> Option<&MirrorTable> {
        let env = self.env;
        let text = |name: &str| {
            env.instance_var(prefab, name)
                .constant()
                .and_then(Constant::as_str)
        };
        self.mirror_tables
            .iter()
            .filter(|table| {
                table
                    .when
                    .iter()
                    .all(|(var, value)| text(var) == Some(value))
            })
            .filter_map(|table| {
                let base = table.types.iter().filter(|t| is_subpath(&prefab.path, t));
                Some((base.map(String::len).max()?, table))
            })
            .max_by_key(|&(length, _)| length)
            .map(|(_, table)| table)
    }

    /// A type of a `mirror_pairs` pair (or a subtype of one) becomes the other's.
    fn swap_mirror_pair(&mut self, prefab: &mut Prefab) {
        let swapped = self.rules.mirror_pairs.iter().find_map(|[a, b]| {
            // The longer path first: one of a pair is often under the other.
            let (long, short) = if b.len() >= a.len() { (b, a) } else { (a, b) };
            [(long, short), (short, long)]
                .into_iter()
                .find_map(|(from, to)| {
                    is_subpath(&prefab.path, from)
                        .then(|| format!("{to}{}", &prefab.path[from.len()..]))
                })
        });
        let Some(swapped) = swapped else {
            return;
        };
        if self.env.find(&swapped).is_some() {
            prefab.path = swapped;
        } else {
            self.notes.push(format!("{}: no {swapped}", prefab.path));
        }
    }

    /// Turns a cable's ends; false if the atom isn't a cable with ends.
    fn cable(&mut self, prefab: &mut Prefab, orientation: Orientation) -> bool {
        let env = self.env;
        let Some(base) = self
            .rules
            .cables
            .iter()
            .find(|c| is_subpath(&prefab.path, c))
        else {
            return false;
        };
        let state = env.instance_var(prefab, "icon_state");
        let Some((a, b)) = state
            .constant()
            .and_then(Constant::as_str)
            .and_then(parse_ends)
        else {
            return false;
        };
        let turn = |end: u8| orientation.dir(i32::from(end)) as u8;
        // `d1` and `d2` are worked out from the state in game; any on the map turn as they are.
        for var in ["d1", "d2"] {
            if let Some(end) = prefab.vars.get(var).and_then(Constant::to_int) {
                self.set_int_keeping(prefab, var, orientation.dir(end), true);
            }
        }
        let (new_a, new_b) = (turn(a), turn(b));
        if (new_a, new_b) == (a, b) || (new_a, new_b) == (b, a) {
            return true;
        }
        let ends = (new_a.min(new_b), new_a.max(new_b));
        // Cable states have the lower end first; one spelled otherwise keeps its order.
        let new_state = if a <= b {
            format!("{}-{}", ends.0, ends.1)
        } else {
            format!("{new_a}-{new_b}")
        };
        // Its family: the type one segment under the cable base, holding its colour. A type under
        // it that sets its own state is named by its ends, and becomes the one with the new ends.
        let family_len = prefab.path[base.len()..]
            .match_indices('/')
            .nth(1)
            .map_or(prefab.path.len(), |(i, _)| base.len() + i);
        let named = prefab.path.len() > family_len
            && env
                .find(&prefab.path)
                .is_some_and(|id| env.sets_var(id, "icon_state"));
        if named
            && !prefab.vars.contains_key("icon_state")
            && let Some(path) = env
                .find(&prefab.path[..family_len])
                .and_then(|family| cable_type(env, family, ends))
        {
            prefab.path = path.to_owned();
            return true;
        }
        let default = env
            .find(&prefab.path)
            .and_then(|id| match env.type_var(id, "icon_state") {
                VarValue::Value(value) => Some(value.clone()),
                _ => None,
            });
        let state = Constant::String(new_state.into());
        crate::tile_edit::set_var(prefab, "icon_state", state, default.as_ref());
        true
    }

    /// Swaps a type named by a dir for its sibling named by the turned dir; false if the type
    /// isn't named by a dir, or some of its siblings are missing.
    fn named(&mut self, prefab: &mut Prefab, orientation: Orientation) -> bool {
        let env = self.env;
        let Some((parent, last)) = prefab.path.rsplit_once('/') else {
            return false;
        };
        let (Some(dir), Some(old)) = (dir_of_name(last), env.find(&prefab.path)) else {
            return false;
        };
        // Only a whole set of siblings (the four straight dirs, or the four diagonals): with some
        // missing, turning back and forth wouldn't come back to the same types.
        let set: [i32; 4] = if dir.count_ones() == 1 {
            [1, 2, 4, 8]
        } else {
            [5, 6, 9, 10]
        };
        let sibling = |dir: i32| format!("{parent}/{}", name_of_dir(dir).expect("a dir name"));
        let mut ids = Vec::new();
        for dir in set {
            match env.find(&sibling(dir)) {
                Some(id) => ids.push((dir, id)),
                None => {
                    self.notes
                        .push(format!("{}: no {}", prefab.path, sibling(dir)));
                    return false;
                }
            }
        }
        let new_path = sibling(orientation.dir(dir));
        let old_int = |name: &str, default: i32| int(env.type_var(old, name)).unwrap_or(default);
        // Whether the types' dirs are those of their names (an APC's are; some types only use
        // their name in `Initialize()`). If not, the atom's dir is its own, and turns as any.
        let dirs_named = (ids.iter()).all(|&(dir, id)| int(env.type_var(id, "dir")) == Some(dir));
        let new_dir = if dirs_named {
            // A dir repeating the old type's goes; another turns.
            prefab
                .vars
                .get("dir")
                .and_then(Constant::to_int)
                .map(|own| {
                    (own != old_int("dir", SOUTH))
                        .then(|| (self.turn_dir(prefab, own, orientation), false))
                })
        } else {
            self.own_dir(prefab, orientation).map(Some)
        };
        // An offset repeating the old type's goes; another turns.
        let sets_offset =
            prefab.vars.contains_key("pixel_x") || prefab.vars.contains_key("pixel_y");
        let offset = (
            self.int_var(prefab, "pixel_x", 0),
            self.int_var(prefab, "pixel_y", 0),
        );
        let old_offset = (old_int("pixel_x", 0), old_int("pixel_y", 0));
        let new_offset =
            (sets_offset && offset != old_offset).then(|| orientation.vector(offset.0, offset.1));
        prefab.path = new_path;
        match new_dir {
            Some(Some((dir, keep))) => self.set_int_keeping(prefab, "dir", dir, keep),
            Some(None) => {
                prefab.vars.shift_remove("dir");
            }
            None => {}
        }
        if sets_offset {
            match new_offset {
                Some((x, y)) => {
                    self.set_int(prefab, "pixel_x", x);
                    self.set_int(prefab, "pixel_y", y);
                }
                None => {
                    prefab.vars.shift_remove("pixel_x");
                    prefab.vars.shift_remove("pixel_y");
                }
            }
        }
        true
    }

    /// The new `dir` of an atom whose dir is its own, and whether to keep it set at its type's
    /// value; `None` if it doesn't turn. It turns if its sprite shows dirs or the map sets it. A
    /// dir the sprite doesn't show stays set even at the type's value, so that later turns still
    /// turn it (saving drops it if it ends there).
    fn own_dir(&mut self, prefab: &Prefab, orientation: Orientation) -> Option<(i32, bool)> {
        let own = prefab.vars.get("dir");
        // A dir set to what isn't a number (null) is left alone.
        if own.is_some_and(|dir| dir.to_int().is_none()) {
            return None;
        }
        let shows_dir = self.dir_count(prefab) > 1;
        if !shows_dir && own.is_none() {
            return None;
        }
        let dir = self.int_var(prefab, "dir", SOUTH);
        let new_dir = self.turn_dir(prefab, dir, orientation);
        (new_dir != dir).then_some((new_dir, !shows_dir))
    }

    /// Turns the atom's own `dir` and its pixel offsets.
    fn dir_and_offsets(&mut self, prefab: &mut Prefab, orientation: Orientation) {
        let dir = self.int_var(prefab, "dir", SOUTH);
        let turned = self.own_dir(prefab, orientation);
        let new_dir = turned.map_or(dir, |(new_dir, _)| new_dir);
        let (x, y) = (
            self.int_var(prefab, "pixel_x", 0),
            self.int_var(prefab, "pixel_y", 0),
        );
        let (new_x, new_y) = if self.offsets.covers(&prefab.path) {
            // The game sets these offsets by dir: those for the old dir become those for the new
            // one, and any others (which the game replaces) stay.
            let old = self.offsets.offset_at(&prefab.path, dir);
            match self.offsets.offset_at(&prefab.path, new_dir) {
                Some([new_x, new_y]) if old == Some([x, y]) => (new_x, new_y),
                _ => (x, y),
            }
        } else if self.unknown_offset(prefab) {
            (x, y)
        } else {
            orientation.vector(x, y)
        };
        if let Some((new_dir, keep)) = turned {
            self.set_int_keeping(prefab, "dir", new_dir, keep);
        }
        if new_x != x {
            self.set_int(prefab, "pixel_x", new_x);
        }
        if new_y != y {
            self.set_int(prefab, "pixel_y", new_y);
        }
    }

    /// True if an offset of the atom is set by its type to what isn't a constant (`rand()`):
    /// such offsets are left alone.
    fn unknown_offset(&self, prefab: &Prefab) -> bool {
        ["pixel_x", "pixel_y"].iter().any(|name| {
            !prefab.vars.contains_key(*name)
                && matches!(self.env.instance_var(prefab, name), VarValue::NotConstant)
        })
    }
}

/// The whole map turned, as one transaction, and what to check. Each tile's key stays with its
/// place, as for any edit; every atom is turned, hidden ones too.
pub fn orient_map(
    map: &GridMap,
    orientation: Orientation,
    reorienter: &mut Reorienter,
) -> (Transaction, Report) {
    let mut report = Report::default();
    let grid = map.grid();
    let old = grid.size();
    let (width, height) = orientation.size(old.x, old.y);
    let size = Coord3::new(width, height, old.z);
    let back = orientation.inverse();
    let new = TileGrid::from_fn(size, |c| {
        let (x, y) = back.cell((c.x - 1, c.y - 1), (width, height));
        let from = grid
            .get(Coord3::new(x + 1, y + 1, c.z))
            .expect("inside the old map");
        let prefabs = reorienter.atoms(&from.prefabs, orientation);
        report.add(reorienter, c);
        Tile {
            key_suggestion: grid.get(c).and_then(|t| t.key_suggestion),
            prefabs,
        }
    });
    (Transaction::from_iter([Op::SetGrid(Box::new(new))]), report)
}
