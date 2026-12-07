//! Where SleepyDMM reaches into the copied mapmanip code. The copy calls these functions at the
//! lines marked `// sleepydmm:`.
//!
//! Outside [`run`] they do what bapi does: random numbers from `thread_rng`, submaps files read
//! from disk, candidates as they come. Inside it they take a [`Session`]: a seeded random number
//! generator, maps to use in place of files (open maps with unsaved edits), variants pinned to
//! insert points, and a record of every submap inserted.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use dmmtools::dmm::{Coord3, Prefab};
use rand::{RngCore, SeedableRng};
use rand_chacha::ChaCha8Rng;

use crate::mapmanip::core::GridMap;

/// What one [`run`] of the manipulations uses and records.
pub struct Session {
    rng: ChaCha8Rng,
    /// Maps to use in place of reading these files.
    pub maps: Vec<(PathBuf, GridMap)>,
    /// Pinned variants: for an insert marker type and the corner of the region it fills (as
    /// [`Inserted::at`]), the corner of the extract region to use (as [`Inserted::from`]).
    pub picks: HashMap<(String, Coord3), Coord3>,
    /// The submaps inserted, in order.
    pub inserted: Vec<Inserted>,
}

impl Session {
    pub fn new(seed: u64) -> Session {
        Session {
            rng: ChaCha8Rng::seed_from_u64(seed),
            maps: Vec::new(),
            picks: HashMap::new(),
            inserted: Vec::new(),
        }
    }
}

/// A submap inserted into the map.
#[derive(Clone, Debug, PartialEq)]
pub struct Inserted {
    pub marker_insert: String,
    pub marker_extract: String,
    /// The submaps file, as the config names it joined to the map's folder.
    pub submaps_dmm: PathBuf,
    /// The bottom-left corner of the region filled, on the map.
    pub at: Coord3,
    /// The bottom-left corner of the region copied, in the submaps file.
    pub from: Coord3,
    pub size: Coord3,
}

thread_local! {
    static SESSION: RefCell<Option<Session>> = const { RefCell::new(None) };
}

/// Runs `f` (which runs manipulations) with `session`, and gives the session back after.
pub fn run<R>(session: Session, f: impl FnOnce() -> R) -> (R, Session) {
    /// Takes the session back out even if `f` panics, so the next run starts clean.
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            SESSION.with(|s| s.borrow_mut().take());
        }
    }
    SESSION.with(|s| *s.borrow_mut() = Some(session));
    let reset = Reset;
    let result = f();
    let session = SESSION
        .with(|s| s.borrow_mut().take())
        .expect("the session is only taken out here");
    std::mem::forget(reset);
    (result, session)
}

fn with_session<R>(f: impl FnOnce(&mut Session) -> R) -> Option<R> {
    SESSION.with(|s| s.borrow_mut().as_mut().map(f))
}

/// Stands in for `rand::thread_rng()`: the session's seeded generator, or else `thread_rng`.
pub fn thread_rng() -> HookRng {
    HookRng
}

/// See [`thread_rng`].
pub struct HookRng;

impl HookRng {
    fn next<R>(
        &mut self,
        seeded: impl FnOnce(&mut ChaCha8Rng) -> R,
        thread: impl FnOnce(&mut rand::rngs::ThreadRng) -> R,
    ) -> R {
        with_session(|s| seeded(&mut s.rng)).unwrap_or_else(|| thread(&mut rand::thread_rng()))
    }
}

impl RngCore for HookRng {
    fn next_u32(&mut self) -> u32 {
        self.next(|r| r.next_u32(), |r| r.next_u32())
    }

    fn next_u64(&mut self) -> u64 {
        self.next(|r| r.next_u64(), |r| r.next_u64())
    }

    fn fill_bytes(&mut self, dest: &mut [u8]) {
        // Both closures need `dest`; only one of them runs.
        let dest = RefCell::new(dest);
        self.next(
            |r| r.fill_bytes(&mut dest.borrow_mut()),
            |r| r.fill_bytes(&mut dest.borrow_mut()),
        )
    }

    fn try_fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), rand::Error> {
        self.fill_bytes(dest);
        Ok(())
    }
}

/// Stands in for `GridMap::from_file` on a submaps file: the session's map for it, if it has one.
pub fn submaps_map(path: &Path) -> eyre::Result<GridMap> {
    let canonical = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let wanted = canonical(path);
    let given = with_session(|s| {
        s.maps
            .iter()
            .find(|(p, _)| canonical(p) == wanted)
            .map(|(_, map)| map.clone())
    })
    .flatten();
    match given {
        Some(map) => Ok(map),
        None => GridMap::from_file(path),
    }
}

/// The candidate submaps for an insert point, put in a fixed order (bapi takes them from a
/// `HashMap`, whose order changes from run to run). In a session with a variant pinned to this
/// point, only that one if it is still there; without, those pinned elsewhere are left out
/// (unless nothing else is left), so they are still there for their own points.
pub fn candidates<'a>(
    marker_insert: &str,
    at: Coord3,
    mut candidates: Vec<(Coord3, &'a Prefab)>,
) -> Vec<(Coord3, &'a Prefab)> {
    candidates.sort_by_key(|(coord, _)| (coord.z, coord.y, coord.x));
    with_session(|s| {
        let key = (marker_insert.to_owned(), at);
        if let Some(pick) = s.picks.get(&key) {
            if let Some(found) = candidates.iter().find(|(coord, _)| coord == pick) {
                return vec![*found];
            }
        }
        let elsewhere: Vec<Coord3> = s
            .picks
            .iter()
            .filter(|((marker, point), _)| marker == marker_insert && *point != at)
            .map(|(_, pick)| *pick)
            .collect();
        let rest: Vec<_> = candidates
            .iter()
            .filter(|(coord, _)| !elsewhere.contains(coord))
            .copied()
            .collect();
        if rest.is_empty() {
            candidates.clone()
        } else {
            rest
        }
    })
    .unwrap_or(candidates)
}

/// Records a submap inserted.
pub fn inserted(
    marker_insert: &str,
    marker_extract: &str,
    submaps_dmm: &Path,
    at: Coord3,
    from: Coord3,
    size: Coord3,
) {
    with_session(|s| {
        s.inserted.push(Inserted {
            marker_insert: marker_insert.to_owned(),
            marker_extract: marker_extract.to_owned(),
            submaps_dmm: submaps_dmm.to_path_buf(),
            at,
            from,
            size,
        })
    });
}
