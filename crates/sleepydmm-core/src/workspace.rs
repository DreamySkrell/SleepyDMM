//! The open maps, and the panes that show them.
//!
//! Panes sit side by side, each with its own tabs, as VS Code's editor groups. A tab is a view of
//! an open map: several views, in one pane or in different ones, can show the same map. They share
//! its [`Document`], so also its undo history, and each has its own state `V` (camera, selection
//! and whatever else the UI keeps per view). A map stays open as long as a view shows it.
//!
//! One pane is focused: the one the tools, menus and shortcuts act on.

use crate::Document;

/// How many panes there can be.
pub const MAX_PANES: usize = 2;

/// An open map; unique for the life of the workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DocId(u64);

/// A tab; unique for the life of the workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ViewId(u64);

/// One tab of a pane.
#[derive(Debug)]
pub struct View<V> {
    pub id: ViewId,
    pub doc: DocId,
    pub state: V,
}

/// Tabs, one of them shown.
#[derive(Debug)]
pub struct Pane<V> {
    views: Vec<View<V>>,
    active: usize,
}

impl<V> Pane<V> {
    fn new() -> Pane<V> {
        Pane {
            views: Vec::new(),
            active: 0,
        }
    }

    /// The tabs, left to right.
    pub fn views(&self) -> &[View<V>] {
        &self.views
    }

    /// The tab shown; `None` only if the pane has none.
    pub fn shown(&self) -> Option<&View<V>> {
        self.views.get(self.active)
    }

    fn index_of(&self, doc: DocId) -> Option<usize> {
        self.views.iter().position(|view| view.doc == doc)
    }

    fn push(&mut self, view: View<V>) {
        self.views.push(view);
        self.active = self.views.len() - 1;
    }
}

/// A view together with the map it shows.
#[derive(Debug)]
pub struct Tab<'a, V> {
    pub id: ViewId,
    pub doc_id: DocId,
    pub doc: &'a mut Document,
    pub state: &'a mut V,
}

/// The open maps and their views. There is always at least one pane, possibly without tabs.
#[derive(Debug)]
pub struct Workspace<V> {
    /// In the order they were opened.
    docs: Vec<(DocId, Document)>,
    panes: Vec<Pane<V>>,
    focused: usize,
    next_id: u64,
}

impl<V> Default for Workspace<V> {
    fn default() -> Workspace<V> {
        Workspace::new()
    }
}

impl<V> Workspace<V> {
    pub fn new() -> Workspace<V> {
        Workspace {
            docs: Vec::new(),
            panes: vec![Pane::new()],
            focused: 0,
            next_id: 0,
        }
    }

    /// True if no map is open.
    pub fn is_empty(&self) -> bool {
        self.docs.is_empty()
    }

    /// The panes, left to right.
    pub fn panes(&self) -> &[Pane<V>] {
        &self.panes
    }

    /// The index of the focused pane.
    pub fn focused(&self) -> usize {
        self.focused
    }

    /// Focuses a pane; out of range does nothing.
    pub fn focus(&mut self, pane: usize) {
        if pane < self.panes.len() {
            self.focused = pane;
        }
    }

    /// The open maps, in the order they were opened.
    pub fn docs(&self) -> impl Iterator<Item = (DocId, &Document)> {
        self.docs.iter().map(|(id, doc)| (*id, doc))
    }

    pub fn doc(&self, id: DocId) -> Option<&Document> {
        self.docs().find(|(own, _)| *own == id).map(|(_, doc)| doc)
    }

    /// The open maps that have no tab in `pane`, in the order they were opened.
    pub fn docs_not_in(&self, pane: usize) -> impl Iterator<Item = (DocId, &Document)> {
        let pane = self.panes.get(pane);
        self.docs()
            .filter(move |(id, _)| pane.is_none_or(|pane| pane.index_of(*id).is_none()))
    }

    /// Every view, pane by pane.
    pub fn views(&self) -> impl Iterator<Item = &View<V>> {
        self.panes.iter().flat_map(|pane| &pane.views)
    }

    /// The views of a map.
    pub fn views_of(&self, doc: DocId) -> Vec<ViewId> {
        let of = self.views().filter(|view| view.doc == doc);
        of.map(|view| view.id).collect()
    }

    /// The pane and place in it of a view.
    fn place(&self, id: ViewId) -> Option<(usize, usize)> {
        self.panes.iter().enumerate().find_map(|(p, pane)| {
            let index = pane.views.iter().position(|view| view.id == id)?;
            Some((p, index))
        })
    }

    /// A view with its map.
    pub fn tab_mut(&mut self, id: ViewId) -> Option<Tab<'_, V>> {
        let (pane, index) = self.place(id)?;
        let view = &mut self.panes[pane].views[index];
        let (_, doc) = self.docs.iter_mut().find(|(own, _)| *own == view.doc)?;
        Some(Tab {
            id,
            doc_id: view.doc,
            doc,
            state: &mut view.state,
        })
    }

    /// The tab shown in a pane.
    pub fn shown_mut(&mut self, pane: usize) -> Option<Tab<'_, V>> {
        let id = self.panes.get(pane)?.shown()?.id;
        self.tab_mut(id)
    }

    /// The tab shown in the focused pane.
    pub fn focused_mut(&mut self) -> Option<Tab<'_, V>> {
        self.shown_mut(self.focused)
    }

    /// The focused pane's shown view, and its map.
    pub fn current(&self) -> Option<(&View<V>, &Document)> {
        let view = self.panes[self.focused].shown()?;
        Some((view, self.doc(view.doc)?))
    }

    fn new_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    /// Opens a map in a new tab of `pane`, and focuses it. A pane past the last one is added at
    /// the right, as far as there may be more.
    pub fn open(
        &mut self,
        pane: usize,
        doc: Document,
        state: impl FnOnce(&Document) -> V,
    ) -> DocId {
        let id = DocId(self.new_id());
        self.docs.push((id, doc));
        self.show(pane, id, state);
        id
    }

    /// Shows an open map in `pane` and focuses it: its tab there if it has one, or else a new one
    /// with the state `state` makes. `None` if the map isn't open.
    pub fn show(
        &mut self,
        pane: usize,
        doc: DocId,
        state: impl FnOnce(&Document) -> V,
    ) -> Option<ViewId> {
        self.doc(doc)?;
        let pane = pane.min(MAX_PANES - 1);
        while self.panes.len() <= pane {
            self.panes.push(Pane::new());
        }
        self.focused = pane;
        if let Some(index) = self.panes[pane].index_of(doc) {
            self.panes[pane].active = index;
            return Some(self.panes[pane].views[index].id);
        }
        let state = state(self.doc(doc)?);
        let id = ViewId(self.new_id());
        self.panes[pane].push(View { id, doc, state });
        Some(id)
    }

    /// Shows a tab in its pane and focuses it.
    pub fn activate(&mut self, id: ViewId) {
        if let Some((pane, index)) = self.place(id) {
            self.panes[pane].active = index;
            self.focused = pane;
        }
    }

    /// Split Editor Right: shows the focused tab's map to the right of it, in a new pane, and
    /// focuses that. With as many panes as there may be, the next pane (wrapping around) shows it
    /// instead. `state` makes a new view's state from the one it comes from. `None` if the focused
    /// pane has no tab.
    pub fn split(&mut self, state: impl FnOnce(&Document, &V) -> V) -> Option<ViewId> {
        let from = self.panes[self.focused].shown()?;
        let (from, doc) = (from.id, from.doc);
        let target = if self.panes.len() < MAX_PANES {
            self.panes.insert(self.focused + 1, Pane::new());
            self.focused + 1
        } else {
            (self.focused + 1) % self.panes.len()
        };
        if let Some(index) = self.panes[target].index_of(doc) {
            self.panes[target].active = index;
            self.focused = target;
            return Some(self.panes[target].views[index].id);
        }
        let (pane, index) = self.place(from)?;
        let state = state(self.doc(doc)?, &self.panes[pane].views[index].state);
        let id = ViewId(self.new_id());
        self.panes[target].push(View { id, doc, state });
        self.focused = target;
        Some(id)
    }

    /// True if closing the view would close its map.
    pub fn is_last_view(&self, id: ViewId) -> bool {
        self.views()
            .find(|view| view.id == id)
            .is_some_and(|view| self.views_of(view.doc).len() == 1)
    }

    /// Closes a tab, and its map if no other view shows it. A pane left without tabs goes too,
    /// unless it is the only one.
    pub fn close(&mut self, id: ViewId) {
        let Some((pane, index)) = self.place(id) else {
            return;
        };
        let tabs = &mut self.panes[pane];
        let doc = tabs.views.remove(index).doc;
        // The same tab stays shown; if it was the one closed, its right neighbour.
        if tabs.active > index || tabs.active >= tabs.views.len() {
            tabs.active = tabs.active.saturating_sub(1);
        }
        if self.views_of(doc).is_empty() {
            self.docs.retain(|(own, _)| *own != doc);
        }
        self.drop_empty_panes();
    }

    /// Removes panes without tabs, keeping at least one.
    pub fn drop_empty_panes(&mut self) {
        let mut index = 0;
        while index < self.panes.len() && self.panes.len() > 1 {
            if self.panes[index].views.is_empty() {
                self.panes.remove(index);
                if self.focused > index || self.focused >= self.panes.len() {
                    self.focused = self.focused.saturating_sub(1);
                }
            } else {
                index += 1;
            }
        }
    }

    /// Closes every map, leaving one empty pane.
    pub fn close_all(&mut self) {
        self.docs.clear();
        self.panes = vec![Pane::new()];
        self.focused = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sleepydmm_map::{Coord3, GridMap, Prefab, Transaction};

    fn doc() -> Document {
        Document::new(GridMap::new(
            Coord3::new(3, 3, 1),
            vec![
                Prefab::from_path("/turf/floor"),
                Prefab::from_path("/area/a"),
            ],
        ))
    }

    /// A view's state in these tests: a name.
    fn named(name: &'static str) -> impl FnOnce(&Document) -> &'static str {
        move |_| name
    }

    /// The panes' tabs by name, the shown one starred, the focused pane marked `>`.
    fn layout(workspace: &Workspace<&'static str>) -> Vec<String> {
        let panes = workspace.panes().iter().enumerate();
        panes
            .map(|(p, pane)| {
                let shown = pane.shown().map(|view| view.id);
                let tabs: Vec<String> = pane
                    .views()
                    .iter()
                    .map(|view| {
                        let star = if Some(view.id) == shown { "*" } else { "" };
                        format!("{}{star}", view.state)
                    })
                    .collect();
                let mark = if p == workspace.focused() { ">" } else { "" };
                format!("{mark}{}", tabs.join(" "))
            })
            .collect()
    }

    fn view_named(workspace: &Workspace<&'static str>, name: &str) -> ViewId {
        workspace.views().find(|v| v.state == name).unwrap().id
    }

    #[test]
    fn opening_adds_tabs_to_a_pane() {
        let mut ws = Workspace::new();
        assert_eq!(layout(&ws), [">"]);
        assert!(ws.focused_mut().is_none());
        let a = ws.open(0, doc(), named("a"));
        ws.open(0, doc(), named("b"));
        assert_eq!(layout(&ws), [">a b*"]);
        // Showing a map that has a tab there activates it, without a new state.
        ws.show(0, a, named("unused"));
        assert_eq!(layout(&ws), [">a* b"]);
        assert_eq!(ws.docs().count(), 2);
    }

    #[test]
    fn a_pane_can_list_the_maps_it_lacks() {
        let mut ws = Workspace::new();
        let a = ws.open(0, doc(), named("a"));
        let b = ws.open(0, doc(), named("b"));
        let c = ws.open(1, doc(), named("c"));
        let lacks = |ws: &Workspace<&str>, pane| -> Vec<DocId> {
            ws.docs_not_in(pane).map(|(id, _)| id).collect()
        };
        assert_eq!(lacks(&ws, 0), [c]);
        assert_eq!(lacks(&ws, 1), [a, b]);
        ws.show(1, a, named("a2"));
        assert_eq!(lacks(&ws, 1), [b]);
        // A pane that isn't there yet has none of them.
        assert_eq!(lacks(&ws, 5), [a, b, c]);
    }

    #[test]
    fn split_shows_the_same_map_to_the_right() {
        let mut ws = Workspace::new();
        assert_eq!(ws.split(|_, _: &&str| "none"), None);
        let a = ws.open(0, doc(), named("a"));
        let copy = ws.split(|_, from| {
            assert_eq!(*from, "a");
            "a2"
        });
        assert_eq!(layout(&ws), ["a*", ">a2*"]);
        assert_eq!(ws.views_of(a).len(), 2);
        assert_eq!(ws.docs().count(), 1);
        assert_eq!(ws.tab_mut(copy.unwrap()).unwrap().doc_id, a);
        // No third pane: splitting from the right shows the map on the left.
        ws.open(1, doc(), named("b"));
        ws.split(|_, _| "b2");
        assert_eq!(layout(&ws), [">a b2*", "a2 b*"]);
        // A map already there is only activated.
        ws.activate(view_named(&ws, "a2"));
        ws.split(|_, _| "unused");
        assert_eq!(layout(&ws), [">a* b2", "a2* b"]);
    }

    #[test]
    fn views_of_a_map_share_its_document() {
        let mut ws = Workspace::new();
        ws.open(0, doc(), named("a"));
        ws.split(|_, _| "a2");
        let coord = Coord3::new(1, 1, 1);
        let mut tx = Transaction::new();
        tx.set_tile(coord, vec![Prefab::from_path("/turf/wall")]);
        ws.shown_mut(0).unwrap().doc.apply("edit", tx).unwrap();
        let right = ws.shown_mut(1).unwrap();
        assert_eq!(right.doc.undo_name(), Some("edit"));
        assert!(right.doc.is_modified());
    }

    #[test]
    fn a_map_closes_with_its_last_view() {
        let mut ws = Workspace::new();
        let a = ws.open(0, doc(), named("a"));
        ws.split(|_, _| "a2");
        let first = view_named(&ws, "a");
        assert!(!ws.is_last_view(first));
        ws.close(first);
        // The emptied pane is gone, the map isn't.
        assert_eq!(layout(&ws), [">a2*"]);
        assert!(ws.doc(a).is_some());
        let last = view_named(&ws, "a2");
        assert!(ws.is_last_view(last));
        ws.close(last);
        assert_eq!(layout(&ws), [">"]);
        assert!(ws.is_empty());
    }

    #[test]
    fn closing_keeps_the_shown_tab_and_focus() {
        let mut ws = Workspace::new();
        for name in ["a", "b", "c"] {
            ws.open(0, doc(), named(name));
        }
        ws.open(1, doc(), named("d"));
        ws.activate(view_named(&ws, "b"));
        ws.close(view_named(&ws, "a"));
        assert_eq!(layout(&ws), [">b* c", "d*"]);
        ws.close(view_named(&ws, "b"));
        assert_eq!(layout(&ws), [">c*", "d*"]);
        // Closing the other pane's only tab keeps the focus on the same pane.
        ws.focus(1);
        ws.close(view_named(&ws, "c"));
        assert_eq!(layout(&ws), [">d*"]);
        ws.close_all();
        assert_eq!(layout(&ws), [">"]);
    }

    #[test]
    fn a_later_pane_can_be_filled_first() {
        let mut ws = Workspace::new();
        ws.open(1, doc(), named("right"));
        assert_eq!(layout(&ws), ["", ">right*"]);
        // Panes past the maximum go in the last one.
        ws.open(7, doc(), named("more"));
        assert_eq!(layout(&ws), ["", ">right more*"]);
        ws.drop_empty_panes();
        assert_eq!(layout(&ws), [">right more*"]);
    }
}
