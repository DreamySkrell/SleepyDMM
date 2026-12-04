//! The search panel: finds atoms on the current map by exact type (typed) or by prefab (from the
//! prefabs and tile menus), and jumps to, picks, deletes or replaces them, one at a time or all at
//! once. Results can be limited to the selection and to the focus, and grouped by area (most results first; each
//! group can be collapsed). The map can show only what was found (among objs and mobs), or hide
//! it.
//!
//! Results are worked out again whenever the map, the tab or the selection changes, so they never
//! point at atoms that have gone.

use std::collections::HashSet;
use std::ops::Range;

use eframe::egui::{self, RichText, vec2};
use sleepydmm_core::map::{Prefab, format_prefab};
use sleepydmm_core::search::{Query, delete_found, find, group_by_area, replace_found};
use sleepydmm_core::selection::Selection;
use sleepydmm_core::tile_edit::{TileDefaults, remove_atom, replace_atom};
use sleepydmm_core::tools::{AtomRef, edit_atom};
use sleepydmm_core::view::AtomFilter;

use crate::map_tab::{MapTab, TabOutput};

/// What the results were found for: the tab and its map revision, and the tiles they were
/// limited to (selection, focus, or the tiles in both).
#[derive(Debug, Clone, PartialEq)]
struct Found {
    tab: u64,
    revision: u64,
    within: Option<Selection>,
    by_area: bool,
}

/// A line of the results list.
#[derive(Clone, Copy)]
enum Row {
    /// An area's header: the index of its group.
    Group(usize),
    /// A result: its index.
    Atom(usize),
}

/// What the map shows of the results.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum FoundFilter {
    /// Everything, as the type filters say.
    #[default]
    All,
    /// Among objs and mobs, only what was found.
    Only,
    /// Everything but what was found.
    Hide,
}

#[derive(Default)]
pub struct SearchPanel {
    /// The search box.
    text: String,
    query: Option<Query>,
    /// Only atoms on the selected tiles (when there is a selection).
    limit: bool,
    /// Only atoms on the tiles in focus (when there is a focus).
    in_focus: bool,
    found: Option<Found>,
    /// Group the results by area.
    pub by_area: bool,
    /// With `by_area`: each area's path and its results' range in `results`, which are then in
    /// group order.
    groups: Vec<(String, Range<usize>)>,
    /// Areas whose results are folded away.
    collapsed: HashSet<String>,
    results: Vec<AtomRef>,
    /// The result last jumped to.
    current: Option<usize>,
    /// The search box's text isn't a type path.
    bad_text: bool,
    found_filter: FoundFilter,
    /// What `found_filter` hides of `results`, rebuilt when `filter_dirty`.
    atom_filter: AtomFilter,
    filter_dirty: bool,
}

/// What a button in the results did.
enum Action {
    Jump(usize),
    Pick(usize),
    Delete(usize),
    Replace(usize),
    DeleteAll,
    ReplaceAll,
}

impl SearchPanel {
    /// Searches for `query` (from a menu).
    pub fn search(&mut self, query: Query) {
        self.text = match &query {
            Query::Type(path) => path.clone(),
            Query::Prefab(prefab) => format_prefab(prefab),
        };
        self.query = Some(query);
        self.found = None;
        self.current = None;
        self.bad_text = false;
    }

    /// Searches for what is typed in the box: a type path.
    fn search_text(&mut self) {
        let text = self.text.trim();
        if text.is_empty() {
            self.query = None;
            self.results.clear();
            self.filter_dirty = true;
        } else if text.starts_with('/') {
            self.search(Query::Type(text.to_owned()));
        } else {
            self.bad_text = true;
        }
    }

    /// Brings the results up to date with the tab's map and selection.
    fn refresh(&mut self, tab: &MapTab) {
        let Some(query) = &self.query else {
            return;
        };
        let found = Found {
            tab: tab.id(),
            revision: tab.doc.revision(),
            within: self.within(tab),
            by_area: self.by_area,
        };
        if self.found.as_ref() != Some(&found) {
            let map = tab.doc.map();
            self.results = find(map, query, found.within.as_ref());
            self.groups.clear();
            if self.by_area {
                let groups = group_by_area(map, std::mem::take(&mut self.results));
                for (area, atoms) in groups {
                    let start = self.results.len();
                    self.results.extend(atoms);
                    self.groups.push((area, start..self.results.len()));
                }
            }
            if self
                .found
                .as_ref()
                .is_some_and(|f| f.by_area != found.by_area)
            {
                self.current = None;
            }
            if self.found.as_ref().is_none_or(|f| f.tab != found.tab) {
                self.current = None;
            }
            self.current = self.current.filter(|&i| i < self.results.len());
            self.found = Some(found);
            self.filter_dirty = true;
        }
    }

    /// The atoms to hide on `tab`'s map, so it shows only what was found or all but that.
    pub fn atom_filter(&mut self, tab: &MapTab) -> &AtomFilter {
        self.refresh(tab);
        if self.filter_dirty {
            self.filter_dirty = false;
            let places = || self.results.iter().map(|a| (a.coord, a.index)).collect();
            self.atom_filter = match self.found_filter {
                _ if self.query.is_none() => AtomFilter::Off,
                FoundFilter::All => AtomFilter::Off,
                FoundFilter::Only => AtomFilter::Only(places()),
                FoundFilter::Hide => AtomFilter::Hide(places()),
            };
        }
        &self.atom_filter
    }

    /// The tiles the results are limited to: the selection and/or the focus, as ticked and
    /// where there is one; `None` for the whole map.
    fn within(&self, tab: &MapTab) -> Option<Selection> {
        let selection = tab.tools.selection();
        let selection = (self.limit && !selection.is_empty()).then_some(selection);
        let focus = tab.focused_tiles().filter(|_| self.in_focus);
        match (selection, focus) {
            (Some(a), Some(b)) => Some(a.intersection(b)),
            (a, b) => a.or(b).cloned(),
        }
    }

    /// Jumps to the next result (`step` 1) or the previous one (-1), wrapping around, as
    /// StrongDMM's F3 and Shift+F3.
    pub fn step(&mut self, tab: &mut MapTab, step: isize) {
        self.refresh(tab);
        let count = self.results.len() as isize;
        if count == 0 {
            return;
        }
        let next = match self.current {
            Some(i) => (i as isize + step).rem_euclid(count),
            None if step > 0 => 0,
            None => count - 1,
        } as usize;
        self.current = Some(next);
        // Unfold its group, so it shows in the list.
        if let Some((area, _)) = self.groups.iter().find(|(_, range)| range.contains(&next)) {
            self.collapsed.remove(area);
        }
        tab.focus(self.results[next].coord);
    }

    /// The lines of the results list: every result, or groups with their unfolded results.
    fn rows(&self) -> Vec<Row> {
        if !self.by_area {
            return (0..self.results.len()).map(Row::Atom).collect();
        }
        let mut rows = Vec::new();
        for (group, (area, range)) in self.groups.iter().enumerate() {
            rows.push(Row::Group(group));
            if !self.collapsed.contains(area) {
                rows.extend(range.clone().map(Row::Atom));
            }
        }
        rows
    }

    /// Shows the panel for the current map. `prefab` is the selected prefab, which Replace puts
    /// in.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        tab: Option<&mut MapTab>,
        prefab: Option<&Prefab>,
        defaults: &TileDefaults,
    ) -> TabOutput {
        let Some(tab) = tab else {
            ui.weak("Open a map to search it.");
            return TabOutput::default();
        };
        ui.horizontal(|ui| {
            let search = ui.button("Search").on_hover_text("Find atoms of this type");
            let edit = ui.add(
                egui::TextEdit::singleline(&mut self.text)
                    .hint_text("Type path, e.g. /obj/item/pen")
                    .desired_width(f32::INFINITY),
            );
            if edit.changed() {
                self.bad_text = false;
            }
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if search.clicked() || enter {
                self.search_text();
            }
        });
        if self.bad_text {
            ui.colored_label(
                ui.visuals().error_fg_color,
                "Type a type path, starting with /",
            );
        }
        self.refresh(tab);
        let mut action = None;
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.limit, "In selection")
                .on_hover_text("Only atoms on the selected tiles (Select tool)");
            ui.checkbox(&mut self.in_focus, "In focus").on_hover_text(
                "Only atoms on the tiles in focus (View > Focus on Selection);                  with In selection, on tiles both selected and in focus",
            );
            ui.checkbox(&mut self.by_area, "By area")
                .on_hover_text("Group the results by area, the area with the most first");
            let before = self.found_filter;
            egui::ComboBox::from_id_salt("found_filter")
                .selected_text(match self.found_filter {
                    FoundFilter::All => "Show all",
                    FoundFilter::Only => "Show only found",
                    FoundFilter::Hide => "Hide found",
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.found_filter, FoundFilter::All, "Show all")
                        .on_hover_text("Show the map as the type filters say");
                    ui.selectable_value(&mut self.found_filter, FoundFilter::Only, "Show only found")
                        .on_hover_text(
                            "Hide the objs and mobs that weren't found; turfs and areas stay                              as the type filters say",
                        );
                    ui.selectable_value(&mut self.found_filter, FoundFilter::Hide, "Hide found")
                        .on_hover_text("Hide what was found");
                });
            self.filter_dirty |= self.found_filter != before;
            ui.separator();
            let any = !self.results.is_empty();
            if ui
                .add_enabled(any, egui::Button::new("Delete All"))
                .clicked()
            {
                action = Some(Action::DeleteAll);
            }
            if ui
                .add_enabled(any && prefab.is_some(), egui::Button::new("Replace All"))
                .on_hover_text("Replace them all with the selected prefab")
                .clicked()
            {
                action = Some(Action::ReplaceAll);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(any, egui::Button::new("⏷"))
                    .on_hover_text("Next result (F3)")
                    .clicked()
                {
                    self.step(tab, 1);
                }
                if ui
                    .add_enabled(any, egui::Button::new("⏶"))
                    .on_hover_text("Previous result (Shift+F3)")
                    .clicked()
                {
                    self.step(tab, -1);
                }
                let at = self.current.map_or("-".to_owned(), |i| (i + 1).to_string());
                ui.label(format!("{at}/{}", self.results.len()));
            });
        });
        ui.separator();

        let row_height = ui.spacing().interact_size.y;
        let show_prefab = matches!(self.query, Some(Query::Type(_)));
        let rows = self.rows();
        let mut fold = None;
        egui::ScrollArea::both()
            .id_salt("search")
            .auto_shrink(false)
            .show_rows(ui, row_height, rows.len(), |ui, range| {
                for &row in &rows[range] {
                    let index = match row {
                        Row::Group(group) => {
                            let (area, atoms) = &self.groups[group];
                            let open = !self.collapsed.contains(area);
                            let arrow = if open { "⏷" } else { "⏵" };
                            let name = if area.is_empty() { "(no area)" } else { area };
                            let label = format!("{arrow} {name} ({})", atoms.len());
                            ui.allocate_ui(vec2(ui.available_width(), row_height), |ui| {
                                if ui.selectable_label(false, label).clicked() {
                                    fold = Some(area.clone());
                                }
                            });
                            continue;
                        }
                        Row::Atom(index) => index,
                    };
                    let atom = &self.results[index];
                    ui.allocate_ui(vec2(ui.available_width(), row_height), |ui| {
                        ui.horizontal(|ui| {
                            if self.by_area {
                                ui.add_space(row_height);
                            }
                            let c = atom.coord;
                            let mut text =
                                RichText::new(format!("X:{:03} Y:{:03} Z:{}", c.x, c.y, c.z))
                                    .monospace();
                            if self.current == Some(index) {
                                text = text.color(egui::Color32::GOLD);
                            }
                            ui.label(text);
                            let buttons = [
                                ("Jump", "Show it on the map", Action::Jump(index), true),
                                (
                                    "Select",
                                    "Show it and edit its vars (instance mode)",
                                    Action::Pick(index),
                                    true,
                                ),
                                ("Delete", "Delete it", Action::Delete(index), true),
                                (
                                    "Replace",
                                    "Replace it with the selected prefab",
                                    Action::Replace(index),
                                    prefab.is_some(),
                                ),
                            ];
                            for (label, hover, chosen, enabled) in buttons {
                                if ui
                                    .add_enabled(enabled, egui::Button::new(label).small())
                                    .on_hover_text(hover)
                                    .clicked()
                                {
                                    action = Some(chosen);
                                }
                            }
                            if show_prefab {
                                ui.weak(format_prefab(&atom.prefab));
                            }
                        });
                    });
                }
            });
        if let Some(area) = fold
            && !self.collapsed.remove(&area)
        {
            self.collapsed.insert(area);
        }
        match action {
            Some(action) => self.act(tab, action, prefab, defaults),
            None => TabOutput::default(),
        }
    }

    fn act(
        &mut self,
        tab: &mut MapTab,
        action: Action,
        prefab: Option<&Prefab>,
        defaults: &TileDefaults,
    ) -> TabOutput {
        let mut output = TabOutput::default();
        tab.tools.end_stroke(&mut tab.doc);
        let result = match action {
            Action::Jump(index) => {
                self.current = Some(index);
                tab.focus(self.results[index].coord);
                return output;
            }
            Action::Pick(index) => {
                self.current = Some(index);
                let atom = self.results[index].clone();
                tab.focus(atom.coord);
                output.picked = Some(atom);
                return output;
            }
            Action::Delete(index) => {
                self.current = None;
                edit_atom(
                    &mut tab.doc,
                    &self.results[index],
                    "Delete Instance",
                    false,
                    |p, i| remove_atom(p, i, defaults),
                )
            }
            Action::Replace(index) => {
                let Some(prefab) = prefab else {
                    return output;
                };
                self.current = None;
                edit_atom(
                    &mut tab.doc,
                    &self.results[index],
                    "Replace Instance",
                    false,
                    |p, i| replace_atom(p, i, prefab, defaults),
                )
            }
            Action::DeleteAll => {
                self.current = None;
                let tx = delete_found(tab.doc.map(), &self.results, defaults);
                tab.doc.apply("Delete All", tx)
            }
            Action::ReplaceAll => {
                let Some(prefab) = prefab else {
                    return output;
                };
                self.current = None;
                let tx = replace_found(tab.doc.map(), &self.results, prefab, defaults);
                tab.doc.apply("Replace All", tx)
            }
        };
        output.error = tab.changed(result);
        output
    }
}
