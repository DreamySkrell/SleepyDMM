//! The search panel, as StrongDMM's (`cpsearch`): finds atoms on the current map by exact type
//! (typed) or by prefab (from the prefabs and tile menus), and jumps to, picks, deletes or
//! replaces them, one at a time or all at once. Results can be limited to the selection.
//!
//! Results are worked out again whenever the map, the tab or the selection changes, so they never
//! point at atoms that have gone.

use eframe::egui::{self, RichText, vec2};
use sleepydmm_core::map::{Prefab, format_prefab};
use sleepydmm_core::search::{Query, delete_found, find, replace_found};
use sleepydmm_core::selection::Selection;
use sleepydmm_core::tile_edit::{TileDefaults, remove_atom, replace_atom};
use sleepydmm_core::tools::{AtomRef, edit_atom};

use crate::map_tab::{MapTab, TabOutput};

/// What the results were found for: the tab and its map revision, and the selection they were
/// limited to.
#[derive(Debug, Clone, PartialEq)]
struct Found {
    tab: u64,
    revision: u64,
    within: Option<Selection>,
}

#[derive(Default)]
pub struct SearchPanel {
    /// The search box.
    text: String,
    query: Option<Query>,
    /// Only atoms on the selected tiles (when there is a selection).
    limit: bool,
    found: Option<Found>,
    results: Vec<AtomRef>,
    /// The result last jumped to.
    current: Option<usize>,
    /// The search box's text isn't a type path.
    bad_text: bool,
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
        let selection = tab.tools.selection();
        let found = Found {
            tab: tab.id(),
            revision: tab.doc.revision(),
            within: (self.limit && !selection.is_empty()).then(|| selection.clone()),
        };
        if self.found.as_ref() != Some(&found) {
            self.results = find(tab.doc.map(), query, found.within.as_ref());
            if self.found.as_ref().is_none_or(|f| f.tab != found.tab) {
                self.current = None;
            }
            self.current = self.current.filter(|&i| i < self.results.len());
            self.found = Some(found);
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
        tab.focus(self.results[next].coord);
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
        egui::ScrollArea::both()
            .id_salt("search")
            .auto_shrink(false)
            .show_rows(ui, row_height, self.results.len(), |ui, range| {
                for index in range {
                    let atom = &self.results[index];
                    ui.allocate_ui(vec2(ui.available_width(), row_height), |ui| {
                        ui.horizontal(|ui| {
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
