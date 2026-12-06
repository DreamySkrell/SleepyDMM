//! Loading `.dmi` files and picking the frame an atom shows.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use dmm_tools::dmi::{Dirs, IconFile, State, StateIndex};

/// An icon file loaded by an [`IconCache`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct IconId(u32);

/// One frame of an icon: which file, and where in its sheet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Sprite {
    pub icon: IconId,
    /// Index of the frame in the sheet, counting left to right, then top to bottom.
    pub frame: u32,
}

/// Loads icon files on first use and keeps them. Failures are remembered too, so a missing file
/// is looked for once.
pub struct IconCache {
    root: PathBuf,
    ids: HashMap<String, Option<IconId>>,
    icons: Vec<IconFile>,
}

/// Why an atom has no sprite.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpriteError {
    /// The icon file is missing or isn't a valid PNG/DMI.
    BadIcon,
    /// The icon has neither the state nor a `""` state.
    MissingState,
}

impl IconCache {
    /// `root` is the folder icon paths are relative to (the `.dme`'s folder).
    pub fn new(root: &Path) -> IconCache {
        IconCache {
            root: root.to_owned(),
            ids: HashMap::new(),
            icons: Vec::new(),
        }
    }

    /// Loads an icon file, or returns it if it's already loaded. `None` if it can't be read.
    pub fn load(&mut self, icon: &str) -> Option<IconId> {
        if let Some(&id) = self.ids.get(icon) {
            return id;
        }
        let path = self.root.join(icon);
        let id = match IconFile::from_file(&path) {
            Ok(file) => {
                self.icons.push(file);
                Some(IconId(self.icons.len() as u32 - 1))
            }
            Err(_) => None,
        };
        self.ids.insert(icon.to_owned(), id);
        id
    }

    pub fn get(&self, id: IconId) -> &IconFile {
        &self.icons[id.0 as usize]
    }

    /// Number of icon files loaded (successfully).
    pub fn len(&self) -> usize {
        self.icons.len()
    }

    pub fn is_empty(&self) -> bool {
        self.icons.is_empty()
    }

    /// The frame an atom with this icon, `icon_state` and `dir` shows on the map.
    pub fn sprite(
        &mut self,
        icon: &str,
        icon_state: &str,
        dir: i32,
    ) -> Result<Sprite, SpriteError> {
        let id = self.load(icon).ok_or(SpriteError::BadIcon)?;
        let frame = select_frame(self.get(id), icon_state, dir)?;
        Ok(Sprite { icon: id, frame })
    }

    /// The `dir` frame (the south one if the state has fewer directions) of exactly the state
    /// `icon_state`, with no fallback to the `""` state; `None` if the icon or state is missing.
    pub fn exact_sprite(&mut self, icon: &str, icon_state: &str, dir: i32) -> Option<Sprite> {
        let id = self.load(icon)?;
        let state = self
            .get(id)
            .metadata
            .get_icon_state(&StateIndex::from(icon_state))?;
        Some(Sprite {
            icon: id,
            frame: state.offset as u32 + dir_index(state, dir),
        })
    }

    /// How many directions (1, 4 or 8) the state shown for this icon and `icon_state` has, picked
    /// as [`select_frame`] picks it. `None` if the icon or state is missing.
    pub fn state_dirs(&mut self, icon: &str, icon_state: &str) -> Option<u32> {
        let id = self.load(icon)?;
        let metadata = &self.get(id).metadata;
        if metadata.states.is_empty() {
            return Some(1);
        }
        let find = |name: &str| metadata.get_icon_state(&StateIndex::from(name));
        let state = find(icon_state).or_else(|| find(""))?;
        Some(dir_count(state))
    }

    /// The names of the icon's states, in file order, each once; movement states are left out.
    /// Empty for a plain PNG, `None` if the icon can't be read.
    pub fn state_names(&mut self, icon: &str) -> Option<Vec<String>> {
        let id = self.load(icon)?;
        let mut names: Vec<String> = Vec::new();
        for state in &self.get(id).metadata.states {
            if !state.movement && !names.contains(&state.name) {
                names.push(state.name.clone());
            }
        }
        Some(names)
    }

    /// The pixel rectangle `(x, y, width, height)` of a sprite in its icon's sheet.
    pub fn rect(&self, sprite: Sprite) -> (u32, u32, u32, u32) {
        self.get(sprite.icon).rect_of_index(sprite.frame)
    }
}

/// Picks the frame shown on the map, as StrongDMM does (`dmicon/dmi.go`):
/// - the state named `icon_state`, or failing that the `""` state;
/// - the frame for `dir` (south for anything a 1-dir state, or a 4-dir state given a diagonal,
///   doesn't have);
/// - the first frame of an animation.
///
/// An icon with no DMI metadata (a plain PNG) is a single frame.
pub fn select_frame(icon: &IconFile, icon_state: &str, dir: i32) -> Result<u32, SpriteError> {
    let metadata = &icon.metadata;
    if metadata.states.is_empty() {
        return Ok(0);
    }
    let find = |name: &str| metadata.get_icon_state(&StateIndex::from(name));
    let state = find(icon_state)
        .or_else(|| find(""))
        .ok_or(SpriteError::MissingState)?;
    Ok(state.offset as u32 + dir_index(state, dir))
}

/// Position of `dir`'s frame within a state's block of frames.
fn dir_index(state: &State, dir: i32) -> u32 {
    // BYOND's order in a .dmi: S, N, E, W, SE, SW, NE, NW.
    let index = match dir {
        2 => 0,
        1 => 1,
        4 => 2,
        8 => 3,
        6 => 4,
        10 => 5,
        5 => 6,
        9 => 7,
        _ => 0,
    };
    if index < dir_count(state) { index } else { 0 }
}

fn dir_count(state: &State) -> u32 {
    match state.dirs {
        Dirs::One => 1,
        Dirs::Four => 4,
        Dirs::Eight => 8,
    }
}
