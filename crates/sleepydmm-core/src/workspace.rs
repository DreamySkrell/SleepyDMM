//! The open maps, and the panes that show them.
//!
//! Panes are arranged by a [`PaneLayout`], each with its own tabs, as VS Code's editor groups. A
//! tab is a view of an open map: several panes can show the same map. Its views share its
//! [`Document`], so also its undo history, and each has its own state `V` (camera, selection and
//! whatever else the UI keeps per view). A map stays open as long as a view shows it. The layout
//! alone says how many panes there are: a pane without tabs stays.
//!
//! One pane is focused: the one the tools, menus and shortcuts act on.

use crate::Document;
use crate::layout::PaneLayout;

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

    /// Takes a tab out. The same tab stays shown; if it was the one taken, its right neighbour.
    fn remove(&mut self, index: usize) -> View<V> {
        let view = self.views.remove(index);
        if self.active > index || self.active >= self.views.len() {
            self.active = self.active.saturating_sub(1);
        }
        view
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

/// The open maps and their views, in as many panes as the layout has.
#[derive(Debug)]
pub struct Workspace<V> {
    /// In the order they were opened.
    docs: Vec<(DocId, Document)>,
    layout: PaneLayout,
    panes: Vec<Pane<V>>,
    focused: usize,
    /// The pane that can't be closed.
    main: usize,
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
            layout: PaneLayout::Single,
            panes: vec![Pane::new()],
            focused: 0,
            main: 0,
            next_id: 0,
        }
    }

    /// True if no map is open.
    pub fn is_empty(&self) -> bool {
        self.docs.is_empty()
    }

    pub fn layout(&self) -> PaneLayout {
        self.layout
    }

    /// The panes, as the layout numbers them.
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

    /// True if [`close_pane`](Self::close_pane) would close it: any but the main pane, of several.
    pub fn can_close_pane(&self, pane: usize) -> bool {
        pane != self.main && self.layout.without(pane).is_some()
    }

    /// The open maps, in the order they were opened.
    pub fn docs(&self) -> impl Iterator<Item = (DocId, &Document)> {
        self.docs.iter().map(|(id, doc)| (*id, doc))
    }

    pub fn doc(&self, id: DocId) -> Option<&Document> {
        self.docs().find(|(own, _)| *own == id).map(|(_, doc)| doc)
    }

    pub fn doc_mut(&mut self, id: DocId) -> Option<&mut Document> {
        self.docs
            .iter_mut()
            .find(|(own, _)| *own == id)
            .map(|(_, doc)| doc)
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

    /// Opens a map in a new tab of `pane`, and focuses it. A pane past the last one means the
    /// last one.
    pub fn open(
        &mut self,
        pane: usize,
        doc: Document,
        state: impl FnOnce(&Document) -> V,
    ) -> DocId {
        let id = DocId(self.new_id());
        self.docs.push((id, doc));
        self.show(pane, id, |doc, _| state(doc));
        id
    }

    /// Shows an open map in `pane` and focuses it: its tab there if it has one, or else a new one
    /// with the state `state` makes, from that of another view of the map if there is one (the
    /// focused pane's, or else one on show, before others). `None` if the map isn't open.
    pub fn show(
        &mut self,
        pane: usize,
        doc: DocId,
        state: impl FnOnce(&Document, Option<&V>) -> V,
    ) -> Option<ViewId> {
        self.doc(doc)?;
        let pane = pane.min(self.panes.len() - 1);
        if let Some(index) = self.panes[pane].index_of(doc) {
            self.focused = pane;
            self.panes[pane].active = index;
            return Some(self.panes[pane].views[index].id);
        }
        let shows = |pane: &&Pane<V>| pane.shown().is_some_and(|view| view.doc == doc);
        let focused = Some(&self.panes[self.focused]).filter(shows);
        let from = focused
            .or_else(|| self.panes.iter().find(shows))
            .and_then(Pane::shown)
            .or_else(|| self.views().find(|view| view.doc == doc));
        let state = state(self.doc(doc)?, from.map(|view| &view.state));
        let id = ViewId(self.new_id());
        self.focused = pane;
        self.panes[pane].push(View { id, doc, state });
        Some(id)
    }

    /// Rearranges the panes. Each pane's tabs go where [`PaneLayout::moves_to`] says; where panes
    /// merge, a map keeps one tab, and the tab on show is the focused pane's if it is among them,
    /// or else the first of their shown ones. The focus goes with the focused pane's tabs. Returns
    /// where each old pane went.
    pub fn set_layout(&mut self, layout: PaneLayout) -> Vec<usize> {
        let order: Vec<usize> = (0..self.panes.len()).collect();
        let shown: Vec<usize> = std::iter::once(self.focused)
            .chain(order.iter().copied())
            .collect();
        let moves = self.rearrange(layout, &order, &shown);
        self.main = layout.main_pane();
        moves
    }

    /// Closes a pane, going to the layout without it ([`PaneLayout::without`]). No map closes: its
    /// tabs go after those of the pane that takes its room, which keeps showing what it did. The
    /// main pane stays the main one wherever that leaves it. Returns where each old pane went, or
    /// `None` if this one can't be closed.
    pub fn close_pane(&mut self, pane: usize) -> Option<Vec<usize>> {
        let layout = self.layout.without(pane)?;
        if !self.can_close_pane(pane) {
            return None;
        }
        let others = (0..self.panes.len()).filter(|&other| other != pane);
        let order: Vec<usize> = others.chain([pane]).collect();
        let moves = self.rearrange(layout, &order, &order);
        self.main = moves[self.main];
        Some(moves)
    }

    /// Moves the panes' tabs into a new layout, taking the panes in `order`. A merged pane shows
    /// the tab of the first pane in `shown` that goes there and has one.
    fn rearrange(&mut self, layout: PaneLayout, order: &[usize], shown: &[usize]) -> Vec<usize> {
        let moves = self.layout.moves_to(layout);
        let mut old: Vec<Pane<V>> = std::mem::take(&mut self.panes);
        // The tab to show in each new pane.
        let mut show: Vec<Option<ViewId>> = vec![None; layout.panes()];
        for &pane in shown {
            if let Some(view) = old[pane].shown() {
                show[moves[pane]].get_or_insert(view.id);
            }
        }
        self.panes = (0..layout.panes()).map(|_| Pane::new()).collect();
        for &pane in order {
            let target = moves[pane];
            let into = &mut self.panes[target];
            for view in std::mem::take(&mut old[pane].views) {
                match into.index_of(view.doc) {
                    None => into.views.push(view),
                    // Of two tabs of a map, the one to be shown stays, or else the first.
                    Some(index) if show[target] == Some(view.id) => into.views[index] = view,
                    Some(_) => {}
                }
            }
        }
        for (pane, show) in self.panes.iter_mut().zip(show) {
            let index = show.and_then(|id| pane.views.iter().position(|view| view.id == id));
            pane.active = index.unwrap_or(0);
        }
        self.focused = moves[self.focused];
        self.layout = layout;
        moves
    }

    /// Moves a tab to another pane and shows it there; the focus stays. Does nothing if that pane
    /// already has a tab of the map, or isn't there.
    pub fn move_view(&mut self, id: ViewId, to: usize) {
        let Some((pane, index)) = self.place(id) else {
            return;
        };
        let doc = self.panes[pane].views[index].doc;
        if to >= self.panes.len() || self.panes[to].index_of(doc).is_some() {
            return;
        }
        let view = self.panes[pane].remove(index);
        self.panes[to].push(view);
    }

    /// Shows a tab in its pane and focuses it.
    pub fn activate(&mut self, id: ViewId) {
        if let Some((pane, index)) = self.place(id) {
            self.panes[pane].active = index;
            self.focused = pane;
        }
    }

    /// True if closing the view would close its map.
    pub fn is_last_view(&self, id: ViewId) -> bool {
        self.views()
            .find(|view| view.id == id)
            .is_some_and(|view| self.views_of(view.doc).len() == 1)
    }

    /// Closes a tab, and its map if no other view shows it.
    pub fn close(&mut self, id: ViewId) {
        let Some((pane, index)) = self.place(id) else {
            return;
        };
        let doc = self.panes[pane].remove(index).doc;
        if self.views_of(doc).is_empty() {
            self.docs.retain(|(own, _)| *own != doc);
        }
    }

    /// Closes every map, leaving the layout's panes empty.
    pub fn close_all(&mut self) {
        self.docs.clear();
        self.panes = (0..self.layout.panes()).map(|_| Pane::new()).collect();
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

    /// An empty workspace in a layout.
    fn arranged(layout: PaneLayout) -> Workspace<&'static str> {
        let mut ws = Workspace::new();
        ws.set_layout(layout);
        ws
    }

    /// Shows an open map in a pane under a new name, expecting its state to come from `from`.
    fn show(
        ws: &mut Workspace<&'static str>,
        pane: usize,
        doc: DocId,
        name: &'static str,
        from: &str,
    ) {
        ws.show(pane, doc, |_, other| {
            assert_eq!(other.copied(), Some(from));
            name
        });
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
        ws.show(0, a, |_, _| "unused");
        assert_eq!(layout(&ws), [">a* b"]);
        assert_eq!(ws.docs().count(), 2);
        // A pane past the last one means the last one.
        ws.open(7, doc(), named("c"));
        assert_eq!(layout(&ws), [">a b c*"]);
    }

    #[test]
    fn a_pane_can_list_the_maps_it_lacks() {
        let mut ws = arranged(PaneLayout::SideBySide);
        let a = ws.open(0, doc(), named("a"));
        let b = ws.open(0, doc(), named("b"));
        let c = ws.open(1, doc(), named("c"));
        let lacks = |ws: &Workspace<&str>, pane| -> Vec<DocId> {
            ws.docs_not_in(pane).map(|(id, _)| id).collect()
        };
        assert_eq!(lacks(&ws, 0), [c]);
        assert_eq!(lacks(&ws, 1), [a, b]);
        show(&mut ws, 1, a, "a2", "a");
        assert_eq!(lacks(&ws, 1), [b]);
        // A pane that isn't there has none of them.
        assert_eq!(lacks(&ws, 5), [a, b, c]);
    }

    #[test]
    fn a_new_view_starts_from_the_one_most_in_sight() {
        let mut ws = arranged(PaneLayout::Grid);
        let a = ws.open(0, doc(), named("hidden"));
        ws.open(0, doc(), named("b"));
        show(&mut ws, 1, a, "right", "hidden");
        show(&mut ws, 2, a, "low", "right");
        // The focused pane's, over an earlier pane's.
        ws.focus(2);
        show(&mut ws, 3, a, "last", "low");
        // One on show, over one behind another tab.
        ws.focus(0);
        ws.close(view_named(&ws, "right"));
        ws.close(view_named(&ws, "low"));
        show(&mut ws, 1, a, "again", "last");
    }

    #[test]
    fn views_of_a_map_share_its_document() {
        let mut ws = arranged(PaneLayout::SideBySide);
        let a = ws.open(0, doc(), named("a"));
        show(&mut ws, 1, a, "a2", "a");
        let coord = Coord3::new(1, 1, 1);
        let mut tx = Transaction::new();
        tx.set_tile(coord, vec![Prefab::from_path("/turf/wall")]);
        ws.shown_mut(0).unwrap().doc.apply("edit", tx).unwrap();
        let right = ws.shown_mut(1).unwrap();
        assert_eq!(right.doc.undo_name(), Some("edit"));
        assert!(right.doc.is_modified());
    }

    #[test]
    fn a_map_closes_with_its_last_view_and_panes_stay() {
        let mut ws = arranged(PaneLayout::SideBySide);
        let a = ws.open(0, doc(), named("a"));
        show(&mut ws, 1, a, "a2", "a");
        ws.focus(0);
        let first = view_named(&ws, "a");
        assert!(!ws.is_last_view(first));
        ws.close(first);
        assert_eq!(layout(&ws), [">", "a2*"]);
        assert!(ws.doc(a).is_some());
        let last = view_named(&ws, "a2");
        assert!(ws.is_last_view(last));
        ws.close(last);
        assert_eq!(layout(&ws), [">", ""]);
        assert!(ws.is_empty());
    }

    #[test]
    fn closing_keeps_the_shown_tab() {
        let mut ws = arranged(PaneLayout::SideBySide);
        for name in ["a", "b", "c"] {
            ws.open(0, doc(), named(name));
        }
        ws.open(1, doc(), named("d"));
        ws.activate(view_named(&ws, "b"));
        ws.close(view_named(&ws, "a"));
        assert_eq!(layout(&ws), [">b* c", "d*"]);
        ws.close(view_named(&ws, "b"));
        assert_eq!(layout(&ws), [">c*", "d*"]);
        ws.focus(1);
        ws.close_all();
        assert_eq!(layout(&ws), [">", ""]);
        assert_eq!(ws.layout(), PaneLayout::SideBySide);
    }

    #[test]
    fn a_new_layout_keeps_every_map() {
        let mut ws = arranged(PaneLayout::Grid);
        for (pane, name) in ["a", "b", "c", "d"].into_iter().enumerate() {
            ws.open(pane, doc(), named(name));
        }
        ws.focus(2);
        let moves = ws.set_layout(PaneLayout::SideBySide);
        assert_eq!(moves, [0, 1, 0, 1]);
        // The focused pane's tab stays on show, and focused.
        assert_eq!(layout(&ws), [">a c*", "b* d"]);
        ws.set_layout(PaneLayout::Single);
        assert_eq!(layout(&ws), [">a c* b d"]);
        ws.set_layout(PaneLayout::TwoAndOne);
        assert_eq!(layout(&ws), ["", "", ">a c* b d"]);
        assert_eq!(ws.docs().count(), 4);
    }

    #[test]
    fn merged_panes_keep_one_tab_of_a_map() {
        let two_tabs_and_a_copy = || {
            let mut ws = arranged(PaneLayout::SideBySide);
            let a = ws.open(0, doc(), named("a"));
            ws.open(0, doc(), named("b"));
            show(&mut ws, 1, a, "a2", "a");
            (ws, a)
        };
        // The focused view of the map is the one kept.
        let (mut ws, a) = two_tabs_and_a_copy();
        ws.set_layout(PaneLayout::Single);
        assert_eq!(layout(&ws), [">a2* b"]);
        assert_eq!(ws.views_of(a).len(), 1);
        // With another tab on show in the focused pane, the first view stays.
        let (mut ws, _) = two_tabs_and_a_copy();
        ws.activate(view_named(&ws, "b"));
        ws.set_layout(PaneLayout::Single);
        assert_eq!(layout(&ws), [">a b*"]);
    }

    #[test]
    fn closing_a_pane_hands_its_tabs_to_a_neighbour() {
        let mut ws = arranged(PaneLayout::SideBySide);
        let a = ws.open(0, doc(), named("a"));
        ws.open(1, doc(), named("b"));
        show(&mut ws, 1, a, "a2", "a");
        // The main pane stays.
        assert_eq!(ws.close_pane(0), None);
        // The closed pane was focused and showed the map too: the main one's view stays on show.
        assert_eq!(ws.close_pane(1), Some(vec![0, 0]));
        assert_eq!(layout(&ws), [">a* b"]);
        assert_eq!(ws.close_pane(0), None);

        // An empty neighbour shows what comes to it.
        let mut ws = arranged(PaneLayout::SideBySide);
        ws.open(1, doc(), named("b"));
        ws.close_pane(1);
        assert_eq!(layout(&ws), [">b*"]);
    }

    #[test]
    fn the_main_pane_stays_main_as_panes_close() {
        let mut ws = arranged(PaneLayout::TwoAndOne);
        ws.open(0, doc(), named("top"));
        ws.open(2, doc(), named("main"));
        ws.focus(2);
        assert!(!ws.can_close_pane(2));
        ws.close_pane(0);
        assert_eq!(ws.layout(), PaneLayout::SideBySide);
        assert_eq!(layout(&ws), ["top*", ">main*"]);
        // The big pane is now on the right of two, and still the main one.
        assert!(!ws.can_close_pane(1));
        ws.close_pane(0);
        assert_eq!(layout(&ws), [">main* top"]);
        // Picking a layout starts over.
        ws.set_layout(PaneLayout::SideBySide);
        assert!(!ws.can_close_pane(0));
        assert!(ws.can_close_pane(1));
    }

    #[test]
    fn a_tab_can_move_to_another_pane() {
        let mut ws = arranged(PaneLayout::SideBySide);
        let a = ws.open(0, doc(), named("a"));
        ws.open(0, doc(), named("b"));
        ws.focus(0);
        ws.move_view(view_named(&ws, "b"), 1);
        assert_eq!(layout(&ws), [">a*", "b*"]);
        // Not to a pane that isn't there, or one that has the map.
        ws.move_view(view_named(&ws, "b"), 2);
        show(&mut ws, 1, a, "a2", "a");
        ws.move_view(view_named(&ws, "a"), 1);
        assert_eq!(layout(&ws), ["a*", ">b a2*"]);
    }
}
