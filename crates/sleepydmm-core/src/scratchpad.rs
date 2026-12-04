//! The scratchpad: one map per codebase for common prefabs and trial edits, an ordinary `.dmm` in
//! the editor's data folder that saves itself.
//!
//! The codebase it was made in may since have changed (mappers switch branches): atoms of types it
//! no longer has stay on the map with their vars, as on any map. So it is never sanitized, and a
//! file that can't be read is left as it is.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sleepydmm_map::{Coord3, MapError};

use crate::Document;
use crate::map_size::new_map;
use crate::tile_edit::TileDefaults;

/// The size of a new scratchpad.
pub const SIZE: Coord3 = Coord3 { x: 64, y: 64, z: 1 };

/// How long the map must be left unchanged before it saves itself.
pub const QUIET: Duration = Duration::from_secs(1);

/// Where a codebase's scratchpad is kept, under the editor's data folder. A codebase with a config
/// has one scratchpad, whichever checkout of it is open; any other has one per `.dme` file.
pub fn path(data_dir: &Path, dme: &Path, codebase: Option<&str>) -> PathBuf {
    let name = match codebase {
        Some(codebase) => safe_name(codebase),
        None => {
            let full = std::path::absolute(dme).unwrap_or_else(|_| dme.to_owned());
            // Spelled as Windows compares paths.
            let spelled = full.to_string_lossy().to_lowercase().replace('\\', "/");
            let stem = dme.file_stem().unwrap_or_default().to_string_lossy();
            format!("{}-{:08x}", safe_name(&stem), hash(&spelled))
        }
    };
    data_dir.join("scratchpads").join(format!("{name}.dmm"))
}

/// `text` in lower case, with anything a file name might not take replaced.
fn safe_name(text: &str) -> String {
    let safe = |c: char| if c.is_alphanumeric() { c } else { '_' };
    text.to_lowercase().chars().map(safe).collect()
}

/// FNV-1a: unlike the standard library's hashes, the same in every build.
fn hash(text: &str) -> u32 {
    text.bytes().fold(0x811c_9dc5, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    })
}

/// Opens the scratchpad at `path`, first making an empty one if there is no file. A file that is
/// there but can't be read is an error, and stays untouched.
pub fn open(path: &Path, defaults: &TileDefaults) -> Result<Document, MapError> {
    let io = |source| MapError::Io {
        path: path.to_owned(),
        source,
    };
    if !path.try_exists().map_err(io)? {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(io)?;
        }
        let map = new_map(SIZE, defaults).expect("the scratchpad's size is a valid one");
        map.save(path)?;
    }
    Document::open(path)
}

/// What [`Autosave::poll`] asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Due {
    /// There is nothing to save, or nothing to do about it until the map changes.
    Nothing,
    /// Ask again after this long.
    Later(Duration),
    /// Save now.
    Now,
}

/// Decides when the scratchpad saves itself: once it has been left alone for [`QUIET`], and no
/// edit is in progress.
#[derive(Debug, Default)]
pub struct Autosave {
    /// The last revision seen with unsaved changes, and since when.
    changed: Option<(u64, Instant)>,
    /// The revision that couldn't be saved.
    failed: Option<u64>,
}

impl Autosave {
    pub fn poll(&mut self, doc: &Document, now: Instant) -> Due {
        if !doc.is_modified() {
            *self = Autosave::default();
            return Due::Nothing;
        }
        let revision = doc.revision();
        if doc.is_editing() {
            self.changed = None;
            return Due::Later(QUIET);
        }
        if self.failed == Some(revision) {
            return Due::Nothing;
        }
        let since = match self.changed {
            Some((seen, since)) if seen == revision => since,
            _ => {
                self.changed = Some((revision, now));
                now
            }
        };
        match QUIET.checked_sub(now.saturating_duration_since(since)) {
            Some(left) if !left.is_zero() => Due::Later(left),
            _ => Due::Now,
        }
    }

    /// Saving failed: don't try again before the map changes.
    pub fn failed(&mut self, doc: &Document) {
        self.failed = Some(doc.revision());
    }
}

#[cfg(test)]
mod tests {
    use sleepydmm_map::{Constant, Prefab, Transaction};

    use super::*;

    fn defaults() -> TileDefaults {
        TileDefaults {
            turf: Prefab::from_path("/turf/space"),
            area: Prefab::from_path("/area/space"),
        }
    }

    const A: Coord3 = Coord3 { x: 1, y: 1, z: 1 };
    const B: Coord3 = Coord3 { x: 2, y: 1, z: 1 };

    fn set(coord: Coord3, prefabs: Vec<Prefab>) -> Transaction {
        let mut tx = Transaction::new();
        tx.set_tile(coord, prefabs);
        tx
    }

    fn with(atom: Prefab) -> Vec<Prefab> {
        vec![atom, defaults().turf, defaults().area]
    }

    #[test]
    fn each_codebase_has_its_own_file() {
        let data = Path::new("D:/data");
        let of = |dme: &str, codebase| path(data, Path::new(dme), codebase);
        // A configured codebase: the same file from every checkout.
        let aurora = of("D:/Aurora/aurorastation.dme", Some("Aurora"));
        assert_eq!(aurora, data.join("scratchpads").join("aurora.dmm"));
        assert_eq!(of("E:/other/aurorastation.dme", Some("Aurora")), aurora);
        // Others go by the file, however its path is written.
        let one = of("D:/one/station.dme", None);
        assert_eq!(of("d:\\One\\Station.dme", None), one);
        assert_ne!(of("D:/two/station.dme", None), one);
        let name = one.file_name().unwrap().to_str().unwrap();
        assert!(
            name.starts_with("station-") && name.ends_with(".dmm"),
            "{name}"
        );
        assert_eq!(safe_name("My Station/2"), "my_station_2");
        // Stable between builds.
        assert_eq!(hash("a"), 0xe40c_292c);
    }

    #[test]
    fn a_new_scratchpad_is_made_and_kept() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("scratchpads").join("x.dmm");
        let mut doc = open(&file, &defaults()).unwrap();
        assert!(file.is_file());
        assert_eq!(doc.path(), Some(file.as_path()));
        assert_eq!(doc.map().size(), SIZE);
        assert!(!doc.is_modified());

        doc.apply("add", set(A, with(Prefab::from_path("/obj/table"))))
            .unwrap();
        doc.save_replacing().unwrap();
        assert!(!doc.is_modified());
        let again = open(&file, &defaults()).unwrap();
        // Tiles differ only in the keys they were saved with.
        let contents = |doc: &Document| {
            let tiles = doc.map().grid().tiles().iter();
            tiles.map(|t| t.prefabs.clone()).collect::<Vec<_>>()
        };
        assert_eq!(contents(&again), contents(&doc));
        // Nothing but the scratchpad is left in the folder.
        assert_eq!(
            std::fs::read_dir(file.parent().unwrap()).unwrap().count(),
            1
        );
    }

    #[test]
    fn atoms_of_types_a_codebase_lacks_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("x.dmm");
        let mut gone = Prefab::from_path("/obj/from/another/branch");
        gone.vars.insert("charge".to_owned(), Constant::from(5));
        let mut doc = open(&file, &defaults()).unwrap();
        doc.apply("add", set(A, with(gone.clone()))).unwrap();
        doc.save_replacing().unwrap();

        let mut doc = open(&file, &defaults()).unwrap();
        doc.apply("other", set(B, with(Prefab::from_path("/obj/table"))))
            .unwrap();
        doc.save_replacing().unwrap();
        let doc = open(&file, &defaults()).unwrap();
        assert_eq!(doc.map().grid().get(A).unwrap().prefabs, with(gone));
    }

    #[test]
    fn an_unreadable_scratchpad_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("x.dmm");
        // Junk, a file cut off in its dictionary, an empty one, and a key that isn't there.
        let broken = [
            "not a map\n",
            "\"a\" = (/obj/broken\n",
            "",
            "\"a\" = (/turf,/area)\n\n(1,1,1) = {\"\nb\n\"}\n",
        ];
        for text in broken {
            std::fs::write(&file, text).unwrap();
            assert!(open(&file, &defaults()).is_err(), "{text:?}");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
        }
    }

    #[test]
    fn it_saves_once_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let mut doc = open(&dir.path().join("x.dmm"), &defaults()).unwrap();
        let mut autosave = Autosave::default();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        assert_eq!(autosave.poll(&doc, at(0)), Due::Nothing);

        doc.apply("add", set(A, with(Prefab::from_path("/obj/a"))))
            .unwrap();
        assert_eq!(autosave.poll(&doc, at(0)), Due::Later(QUIET));
        assert_eq!(
            autosave.poll(&doc, at(400)),
            Due::Later(Duration::from_millis(600))
        );
        // Another change starts the wait over.
        doc.apply("add", set(B, with(Prefab::from_path("/obj/b"))))
            .unwrap();
        assert_eq!(autosave.poll(&doc, at(900)), Due::Later(QUIET));
        assert_eq!(autosave.poll(&doc, at(1900)), Due::Now);

        // Not during a drag.
        doc.begin("drag");
        assert_eq!(autosave.poll(&doc, at(5000)), Due::Later(QUIET));
        doc.commit();

        assert_eq!(autosave.poll(&doc, at(6000)), Due::Later(QUIET));
        autosave.failed(&doc);
        assert_eq!(autosave.poll(&doc, at(8000)), Due::Nothing);
        doc.undo();
        assert_eq!(autosave.poll(&doc, at(9000)), Due::Later(QUIET));
        doc.save_replacing().unwrap();
        assert_eq!(autosave.poll(&doc, at(9000)), Due::Nothing);
    }
}
