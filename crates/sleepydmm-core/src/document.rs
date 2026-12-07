//! An open map with its undo history.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use sleepydmm_map::{Applied, Changes, EditError, GridMap, MapError, Transaction};

/// How many changes a document remembers, for views catching up.
const CHANGE_LOG: usize = 256;

/// One undo (or redo) step: the transaction that reverses it, and a name for menus.
#[derive(Clone, Debug)]
struct Step {
    /// Identifies the map state this step leads back to from. Used to tell whether the map
    /// differs from the saved file.
    id: u64,
    name: String,
    inverse: Transaction,
}

/// An open map: the map, the file it came from, and undo/redo history.
///
/// Every change goes through [`apply`](Document::apply) (one undo step per call) or through
/// [`begin`](Document::begin), [`edit`](Document::edit) and [`commit`](Document::commit), which
/// apply changes immediately but make one undo step of all of them. The latter is for tools that
/// change the map while the mouse is dragged and finish on release, as StrongDMM does.
#[derive(Debug)]
pub struct Document {
    map: GridMap,
    path: Option<PathBuf>,
    undo: Vec<Step>,
    redo: Vec<Step>,
    pending: Option<Step>,
    next_id: u64,
    /// The state id of the map when it was last loaded or saved. `None` if that state can no
    /// longer be reached by undo/redo.
    saved_state: Option<u64>,
    /// Counts changes to the map, for views that cache what they show of it.
    revision: u64,
    /// What the last revisions changed, oldest first; the last entry led to `revision`.
    log: VecDeque<Changes>,
    /// Why the map can't be edited just now, if it can't.
    lock: Option<String>,
}

impl Document {
    /// A document for a map that has no file yet.
    pub fn new(map: GridMap) -> Document {
        Document {
            map,
            path: None,
            undo: Vec::new(),
            redo: Vec::new(),
            pending: None,
            next_id: 1,
            saved_state: Some(0),
            revision: 0,
            log: VecDeque::new(),
            lock: None,
        }
    }

    pub fn open(path: &Path) -> Result<Document, MapError> {
        let mut doc = Document::new(GridMap::from_file(path)?);
        doc.path = Some(path.to_owned());
        Ok(doc)
    }

    pub fn map(&self) -> &GridMap {
        &self.map
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Changes whenever the map does (edits, undo, redo, cancel), so a view can tell whether
    /// what it cached is out of date.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Everything that changed since the map was at `revision`, so that each view of the map can
    /// redraw its own copy, whoever made the edits. `None` if that is longer ago than the
    /// document remembers: redraw everything.
    pub fn changes_since(&self, revision: u64) -> Option<Changes> {
        let behind = usize::try_from(self.revision.checked_sub(revision)?).ok()?;
        let first = self.log.len().checked_sub(behind)?;
        let mut all = Changes::default();
        for changes in self.log.range(first..) {
            all.merge(changes.clone());
        }
        Some(all)
    }

    /// Saves to the document's file. Panics if it has none; use [`save_as`](Document::save_as).
    pub fn save(&mut self) -> Result<(), MapError> {
        let path = self
            .path
            .clone()
            .expect("document has no file; use save_as");
        self.save_as(&path)
    }

    /// Saves to `path`, which becomes the document's file. Commits an edit in progress first.
    pub fn save_as(&mut self, path: &Path) -> Result<(), MapError> {
        self.commit();
        self.map.save(path)?;
        self.path = Some(path.to_owned());
        self.saved_state = Some(self.state());
        Ok(())
    }

    /// As [`save`](Document::save), but writes a file next to the map's and then renames it over
    /// it, so that a crash part way can't leave half a map. For files saved without being asked.
    pub fn save_replacing(&mut self) -> Result<(), MapError> {
        let path = self
            .path
            .clone()
            .expect("document has no file; use save_as");
        let part = path.with_extension("dmm.part");
        self.commit();
        self.map.save(&part)?;
        std::fs::rename(&part, &path).map_err(|source| MapError::Io {
            path: path.clone(),
            source,
        })?;
        self.saved_state = Some(self.state());
        Ok(())
    }

    /// True if the map differs from its file (or, for a new map, has been edited).
    pub fn is_modified(&self) -> bool {
        self.pending.as_ref().is_some_and(|p| !p.inverse.is_empty())
            || self.saved_state != Some(self.state())
    }

    /// Stops all edits, undo and redo until unlocked (with `None`); `reason` says why, in edit
    /// errors. An edit in progress is committed first. Saving is still allowed.
    pub fn set_lock(&mut self, reason: Option<String>) {
        if reason.is_some() {
            self.commit();
        }
        self.lock = reason;
    }

    /// Why the map can't be edited, if it is locked.
    pub fn lock(&self) -> Option<&str> {
        self.lock.as_deref()
    }

    fn check_lock(&self) -> Result<(), EditError> {
        match &self.lock {
            Some(reason) => Err(EditError::Locked(reason.clone())),
            None => Ok(()),
        }
    }

    /// Applies a transaction as one undo step named `name`. A transaction that changes nothing
    /// adds no step. Commits an edit in progress first.
    pub fn apply(&mut self, name: &str, transaction: Transaction) -> Result<Changes, EditError> {
        self.check_lock()?;
        self.commit();
        let applied = self.apply_map(transaction)?;
        if !applied.inverse.is_empty() {
            let id = self.new_id();
            self.push_undo(Step {
                id,
                name: name.to_owned(),
                inverse: applied.inverse,
            });
        }
        Ok(applied.changes)
    }

    /// Starts an edit that will become one undo step named `name`. Commits an edit in progress.
    pub fn begin(&mut self, name: &str) {
        self.commit();
        let id = self.new_id();
        self.pending = Some(Step {
            id,
            name: name.to_owned(),
            inverse: Transaction::new(),
        });
    }

    /// True while an edit started by [`begin`](Document::begin) is in progress.
    pub fn is_editing(&self) -> bool {
        self.pending.is_some()
    }

    /// Tells the edit in progress apart from any other, so that whoever began it can tell whether
    /// it is still the one running.
    pub fn edit_id(&self) -> Option<u64> {
        self.pending.as_ref().map(|step| step.id)
    }

    /// Applies a transaction now, as part of the edit in progress. Panics if there is none.
    pub fn edit(&mut self, transaction: Transaction) -> Result<Changes, EditError> {
        assert!(self.pending.is_some(), "edit() without begin()");
        self.check_lock()?;
        let applied = self.apply_map(transaction)?;
        let pending = self.pending.as_mut().expect("checked above");
        // Later changes are undone first.
        pending.inverse = applied.inverse.then(std::mem::take(&mut pending.inverse));
        Ok(applied.changes)
    }

    /// Ends the edit in progress, making it one undo step if it changed anything.
    /// Returns true if a step was added.
    pub fn commit(&mut self) -> bool {
        match self.pending.take() {
            Some(step) if !step.inverse.is_empty() => {
                self.push_undo(step);
                true
            }
            _ => false,
        }
    }

    /// Ends the edit in progress and reverts everything it changed. (A locked map has none: locking
    /// commits it.)
    pub fn cancel(&mut self) -> Changes {
        match self.pending.take() {
            Some(step) => self.revert(step.inverse),
            None => Changes::default(),
        }
    }

    pub fn can_undo(&self) -> bool {
        self.lock.is_none() && !self.undo.is_empty()
            || self.pending.as_ref().is_some_and(|p| !p.inverse.is_empty())
    }

    pub fn can_redo(&self) -> bool {
        self.lock.is_none() && self.pending.is_none() && !self.redo.is_empty()
    }

    /// Name of the step [`undo`](Document::undo) would undo.
    pub fn undo_name(&self) -> Option<&str> {
        match &self.pending {
            Some(p) if !p.inverse.is_empty() => Some(&p.name),
            _ => self.undo.last().map(|s| s.name.as_str()),
        }
    }

    /// Name of the step [`redo`](Document::redo) would redo.
    pub fn redo_name(&self) -> Option<&str> {
        self.redo.last().map(|s| s.name.as_str())
    }

    /// Undoes the last step (committing an edit in progress first). `None` if there is nothing
    /// to undo, or the map is locked.
    pub fn undo(&mut self) -> Option<Changes> {
        if self.lock.is_some() {
            return None;
        }
        self.commit();
        let step = self.undo.pop()?;
        let applied = self
            .apply_map(step.inverse)
            .expect("an undo step applies to the state it was made from");
        self.redo.push(Step {
            id: step.id,
            name: step.name,
            inverse: applied.inverse,
        });
        Some(applied.changes)
    }

    /// Redoes the last undone step. `None` if there is nothing to redo, or the map is locked.
    pub fn redo(&mut self) -> Option<Changes> {
        if self.lock.is_some() {
            return None;
        }
        self.commit();
        let step = self.redo.pop()?;
        let applied = self
            .apply_map(step.inverse)
            .expect("a redo step applies to the state it was undone from");
        self.undo.push(Step {
            id: step.id,
            name: step.name,
            inverse: applied.inverse,
        });
        Some(applied.changes)
    }

    /// The id of the current map state: that of the last undo step, 0 for the state on loading.
    fn state(&self) -> u64 {
        self.undo.last().map_or(0, |s| s.id)
    }

    fn new_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn push_undo(&mut self, step: Step) {
        // A new step makes the redo steps unreachable; if the saved state was among them, no
        // undo/redo can get back to it.
        if self
            .saved_state
            .is_some_and(|saved| self.redo.iter().any(|s| s.id == saved))
        {
            self.saved_state = None;
        }
        self.redo.clear();
        self.undo.push(step);
    }

    fn revert(&mut self, inverse: Transaction) -> Changes {
        self.apply_map(inverse)
            .expect("an inverse applies to the state it was made from")
            .changes
    }

    /// Applies a transaction to the map, counting the change in [`revision`](Document::revision).
    fn apply_map(&mut self, transaction: Transaction) -> Result<Applied, EditError> {
        let applied = self.map.apply(transaction)?;
        if !applied.changes.is_empty() {
            self.revision += 1;
            if self.log.len() == CHANGE_LOG {
                self.log.pop_front();
            }
            self.log.push_back(applied.changes.clone());
        }
        Ok(applied)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sleepydmm_map::{Coord3, Prefab};

    fn prefabs(paths: &[&str]) -> Vec<Prefab> {
        paths.iter().map(|&p| Prefab::from_path(p)).collect()
    }

    #[test]
    fn views_can_catch_up_on_changes() {
        let mut doc = doc();
        let start = doc.revision();
        assert_eq!(doc.changes_since(start), Some(Changes::default()));
        let set = |doc: &mut Document, x: i32, path: &str| {
            let mut tx = Transaction::new();
            tx.push(sleepydmm_map::Op::SetTile {
                coord: Coord3::new(x, 1, 1),
                prefabs: prefabs(&[path, "/turf/floor", "/area/a"]),
            });
            doc.apply("Set", tx).unwrap();
        };
        set(&mut doc, 1, "/obj/a");
        let middle = doc.revision();
        set(&mut doc, 2, "/obj/b");
        doc.undo();
        let since_start = doc.changes_since(start).unwrap();
        assert_eq!(
            since_start.tiles,
            [Coord3::new(1, 1, 1), Coord3::new(2, 1, 1)]
        );
        let since_middle = doc.changes_since(middle).unwrap();
        assert_eq!(since_middle.tiles, [Coord3::new(2, 1, 1)]);
        assert_eq!(doc.changes_since(doc.revision() + 1), None);
        for i in 0..CHANGE_LOG {
            set(&mut doc, 1, if i % 2 == 0 { "/obj/c" } else { "/obj/d" });
        }
        assert_eq!(doc.changes_since(start), None);
        assert!(doc.changes_since(doc.revision() - 1).is_some());
    }

    fn doc() -> Document {
        Document::new(GridMap::new(
            Coord3::new(3, 3, 1),
            prefabs(&["/turf/floor", "/area/hall"]),
        ))
    }

    fn set(coord: Coord3, path: &str) -> Transaction {
        let mut tx = Transaction::new();
        tx.set_tile(coord, prefabs(&[path, "/area/hall"]));
        tx
    }

    #[test]
    fn a_locked_map_takes_no_edits_undo_or_redo() {
        let mut doc = doc();
        let a = Coord3::new(1, 1, 1);
        doc.apply("first", set(a, "/turf/wall")).unwrap();
        doc.apply("second", set(a, "/turf/grass")).unwrap();
        doc.undo().unwrap();
        // A stroke in progress is committed by locking.
        doc.begin("stroke");
        doc.edit(set(Coord3::new(2, 1, 1), "/turf/wall")).unwrap();
        let before = doc.map().grid().clone();
        let revision = doc.revision();

        doc.set_lock(Some("previewing".to_owned()));
        assert!(!doc.is_editing());
        assert_eq!(doc.lock(), Some("previewing"));
        assert!(matches!(
            doc.apply("third", set(a, "/turf/floor")),
            Err(EditError::Locked(reason)) if reason == "previewing"
        ));
        doc.begin("another stroke");
        assert!(doc.edit(set(a, "/turf/floor")).is_err());
        doc.commit();
        assert!(!doc.can_undo() && !doc.can_redo());
        assert!(doc.undo().is_none());
        assert!(doc.redo().is_none());
        assert_eq!(doc.map().grid(), &before);
        assert_eq!(doc.revision(), revision);

        // Unlocked, it is as it was: the stroke, then "first", can be undone.
        doc.set_lock(None);
        assert_eq!(doc.undo_name(), Some("stroke"));
        doc.undo().unwrap();
        assert_eq!(doc.undo_name(), Some("first"));
        doc.apply("third", set(a, "/turf/floor")).unwrap();
    }

    fn turf_at(doc: &Document, coord: Coord3) -> &str {
        &doc.map().grid().get(coord).unwrap().prefabs[0].path
    }

    const A: Coord3 = Coord3 { x: 1, y: 1, z: 1 };
    const B: Coord3 = Coord3 { x: 2, y: 1, z: 1 };

    #[test]
    fn revision_counts_every_change() {
        let mut doc = doc();
        assert_eq!(doc.revision(), 0);
        doc.apply("set", set(A, "/turf/wall")).unwrap();
        assert_eq!(doc.revision(), 1);
        // No change, no new revision.
        doc.apply("same", set(A, "/turf/wall")).unwrap();
        assert_eq!(doc.revision(), 1);
        doc.undo();
        doc.redo();
        assert_eq!(doc.revision(), 3);
        doc.begin("drag");
        doc.edit(set(B, "/turf/wall")).unwrap();
        doc.cancel();
        assert_eq!(doc.revision(), 5);
    }

    #[test]
    fn undo_and_redo_restore_states() {
        let mut doc = doc();
        doc.apply("first", set(A, "/turf/wall")).unwrap();
        doc.apply("second", set(A, "/turf/space")).unwrap();
        assert_eq!(doc.undo_name(), Some("second"));

        let changes = doc.undo().unwrap();
        assert_eq!(changes.tiles, vec![A]);
        assert_eq!(turf_at(&doc, A), "/turf/wall");
        doc.undo().unwrap();
        assert_eq!(turf_at(&doc, A), "/turf/floor");
        assert!(doc.undo().is_none());

        assert_eq!(doc.redo_name(), Some("first"));
        doc.redo().unwrap();
        doc.redo().unwrap();
        assert_eq!(turf_at(&doc, A), "/turf/space");
        assert!(doc.redo().is_none());
    }

    #[test]
    fn new_edit_clears_redo() {
        let mut doc = doc();
        doc.apply("first", set(A, "/turf/wall")).unwrap();
        doc.undo();
        assert!(doc.can_redo());
        doc.apply("other", set(B, "/turf/wall")).unwrap();
        assert!(!doc.can_redo());
    }

    #[test]
    fn edits_that_change_nothing_add_no_step() {
        let mut doc = doc();
        doc.apply("noop", set(A, "/turf/floor")).unwrap();
        assert!(!doc.can_undo());
        assert!(!doc.is_modified());
    }

    #[test]
    fn failed_apply_changes_nothing() {
        let mut doc = doc();
        let bad = set(Coord3::new(9, 9, 9), "/turf/wall");
        assert!(doc.apply("bad", bad).is_err());
        assert!(!doc.can_undo());
    }

    #[test]
    fn a_drag_is_one_undo_step() {
        let mut doc = doc();
        doc.begin("paint");
        doc.edit(set(A, "/turf/wall")).unwrap();
        doc.edit(set(B, "/turf/wall")).unwrap();
        doc.edit(set(A, "/turf/space")).unwrap();
        assert_eq!(turf_at(&doc, A), "/turf/space");
        assert!(doc.is_modified());
        assert_eq!(doc.undo_name(), Some("paint"));
        assert!(doc.commit());

        doc.undo().unwrap();
        assert_eq!(turf_at(&doc, A), "/turf/floor");
        assert_eq!(turf_at(&doc, B), "/turf/floor");
        doc.redo().unwrap();
        assert_eq!(turf_at(&doc, A), "/turf/space");
        assert_eq!(turf_at(&doc, B), "/turf/wall");
    }

    #[test]
    fn undo_during_a_drag_commits_it_first() {
        let mut doc = doc();
        doc.apply("first", set(B, "/turf/wall")).unwrap();
        doc.begin("paint");
        doc.edit(set(A, "/turf/wall")).unwrap();
        doc.undo().unwrap();
        assert!(!doc.is_editing());
        assert_eq!(turf_at(&doc, A), "/turf/floor");
        assert_eq!(turf_at(&doc, B), "/turf/wall");
    }

    #[test]
    fn cancel_reverts_the_drag() {
        let mut doc = doc();
        doc.begin("paint");
        doc.edit(set(A, "/turf/wall")).unwrap();
        doc.edit(set(B, "/turf/wall")).unwrap();
        let changes = doc.cancel();
        assert_eq!(changes.tiles.len(), 2);
        assert_eq!(turf_at(&doc, A), "/turf/floor");
        assert!(!doc.can_undo());
        assert!(!doc.is_modified());
    }

    #[test]
    fn empty_drag_adds_no_step() {
        let mut doc = doc();
        doc.begin("paint");
        assert!(!doc.commit());
        assert!(!doc.can_undo());
    }

    #[test]
    fn modified_tracks_the_saved_state() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("map.dmm");
        let mut doc = doc();
        assert!(!doc.is_modified());

        doc.apply("first", set(A, "/turf/wall")).unwrap();
        assert!(doc.is_modified());
        doc.save_as(&path).unwrap();
        assert!(!doc.is_modified());

        doc.apply("second", set(B, "/turf/wall")).unwrap();
        assert!(doc.is_modified());
        doc.undo();
        assert!(!doc.is_modified(), "back at the saved state");
        doc.undo();
        assert!(doc.is_modified());
        doc.redo();
        assert!(!doc.is_modified());

        // Undo past the save, then make a new edit: the saved state is gone for good.
        doc.undo();
        doc.apply("other", set(B, "/turf/space")).unwrap();
        assert!(doc.is_modified());
        doc.undo();
        assert!(doc.is_modified());
    }

    #[test]
    fn open_and_save_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("map.dmm");
        let mut doc = doc();
        doc.apply("edit", set(A, "/turf/wall")).unwrap();
        doc.save_as(&path).unwrap();

        let mut reopened = Document::open(&path).unwrap();
        assert_eq!(reopened.path(), Some(path.as_path()));
        assert_eq!(turf_at(&reopened, A), "/turf/wall");
        reopened.apply("edit", set(B, "/turf/wall")).unwrap();
        reopened.save().unwrap();
        assert!(!reopened.is_modified());
    }
}
