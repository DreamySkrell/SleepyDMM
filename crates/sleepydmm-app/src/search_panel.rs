//! The search panel: finds atoms on the current map by type (exact or with subtypes) and one var,
//! or by prefab (from the prefabs and tile menus), and jumps to, picks, deletes or replaces them,
//! one at a time or all at once. Results can be limited to the selection and to the focus, and
//! grouped by area, by type, or by type within each area (most results first; each group can be
//! collapsed, or unticked to leave it out of the actions on all, F3 and the map filter). A var
//! can be set or reset on all results. The map can show only what
//! was found (among objs and mobs), or hide it.
//!
//! Results are worked out again whenever the map, the tab or the selection changes, so they never
//! point at atoms that have gone.

use std::collections::HashSet;

use eframe::egui::{self, RichText, vec2};
use sleepydmm_core::env::Environment;
use sleepydmm_core::map::{Prefab, format_prefab, format_value};
use sleepydmm_core::search::{
    AtomQuery, Excluded, Group, GroupBy, Query, TypeMatch, VarQuery, VarScope, VarTest,
    change_found, delete_found, find, find_var, group, replace_found,
};
use sleepydmm_core::selection::Selection;
use sleepydmm_core::tile_edit::{TileDefaults, remove_atom, replace_atom};
use sleepydmm_core::tools::{AtomRef, edit_atom};
use sleepydmm_core::var_edit::{VarChange, parse_var_text};
use sleepydmm_core::view::AtomFilter;
use sleepydmm_core::workspace::DocId;

use crate::map_tab::{MapTab, TabOutput, edit_error};

/// What the results were found for: the tab and its map revision, and the tiles they were
/// limited to (selection, focus, or the tiles in both).
#[derive(Debug, Clone, PartialEq)]
struct Found {
    map: DocId,
    revision: u64,
    within: Option<Selection>,
    grouping: Vec<GroupBy>,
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
    /// The type box.
    text: String,
    types: TypeMatch,
    /// The var search's boxes: no var test without a name; any value without a value.
    var_name: String,
    var_value: String,
    var_not: bool,
    var_scope: VarScope,
    query: Option<Query>,
    /// Only atoms on the selected tiles (when there is a selection).
    limit: bool,
    /// Only atoms on the tiles in focus (when there is a focus).
    in_focus: bool,
    found: Option<Found>,
    /// Group the results by area.
    pub by_area: bool,
    /// Group the results by type, within their area if `by_area` too.
    pub by_type: bool,
    /// The groups of `results`, which are in group order; empty when not grouping.
    groups: Vec<Group>,
    /// The paths of the groups whose contents are folded away.
    collapsed: HashSet<Vec<String>>,
    results: Vec<AtomRef>,
    /// The groups unticked.
    excluded: Excluded,
    /// Which of `results` are in: not in an unticked group.
    kept: Vec<bool>,
    /// The row for editing a var of all results, when open: its name and value boxes.
    var_edit: Option<(String, String)>,
    /// How the last var edit of all results went.
    note: Option<String>,
    /// The result last jumped to.
    current: Option<usize>,
    /// Why what is in the boxes can't be searched for.
    bad_input: Option<String>,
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
    /// Set a var on all results, or reset it.
    EditAll(String, VarChange),
}

impl SearchPanel {
    /// Searches for `query` (from a menu).
    pub fn search(&mut self, query: Query) {
        self.var_name.clear();
        self.var_value.clear();
        self.var_not = false;
        match &query {
            Query::Atoms(atoms) => {
                self.text = atoms.path.clone();
                self.types = atoms.types;
                if let Some(var) = &atoms.var {
                    self.var_name = var.name.clone();
                    self.var_scope = var.scope;
                    self.var_not = matches!(var.test, VarTest::IsNot(_));
                    if let VarTest::Is(value) | VarTest::IsNot(value) = &var.test {
                        self.var_value = format_value(value);
                    }
                }
            }
            Query::Prefab(prefab) => {
                self.text = format_prefab(prefab);
                self.types = TypeMatch::Exact;
            }
        }
        self.run(query);
    }

    fn run(&mut self, query: Query) {
        self.query = Some(query);
        self.excluded.clear();
        self.note = None;
        self.found = None;
        self.current = None;
        self.bad_input = None;
    }

    /// Searches for what is in the boxes: a type path, a var, or both.
    fn search_boxes(&mut self) {
        match self.typed_query() {
            Ok(Some(query)) => self.run(query),
            Ok(None) => {
                self.query = None;
                self.results.clear();
                self.groups.clear();
                self.kept.clear();
                self.bad_input = None;
                self.filter_dirty = true;
            }
            Err(error) => self.bad_input = Some(error),
        }
    }

    /// The query in the boxes; `None` if they are empty.
    fn typed_query(&self) -> Result<Option<Query>, String> {
        let mut path = self.text.trim();
        let name = self.var_name.trim();
        // A prefab searched from a menu stays one until its box or a var is typed in.
        if let Some(Query::Prefab(prefab)) = &self.query
            && name.is_empty()
            && path == format_prefab(prefab)
        {
            return Ok(self.query.clone());
        }
        // With a var typed, a prefab left in the box stands for its type.
        if let Some((before, _)) = path.split_once('{') {
            if name.is_empty() {
                return Err("Prefabs can only be searched from the menus".to_owned());
            }
            path = before;
        }
        if !path.is_empty() && !path.starts_with('/') {
            return Err("Type a type path, starting with /".to_owned());
        }
        let value = self.var_value.trim();
        let var = if name.is_empty() {
            if !value.is_empty() {
                return Err("Name the var whose value to look for".to_owned());
            }
            None
        } else {
            let test = if value.is_empty() {
                VarTest::Any
            } else {
                let value = parse_var_text(value)
                    .map_err(|e| format!("Value: {} (text needs quotes)", e.message))?;
                if self.var_not {
                    VarTest::IsNot(value)
                } else {
                    VarTest::Is(value)
                }
            };
            Some(VarQuery {
                name: name.to_owned(),
                test,
                scope: self.var_scope,
            })
        };
        if path.is_empty() && var.is_none() {
            return Ok(None);
        }
        Ok(Some(Query::Atoms(AtomQuery {
            path: path.to_owned(),
            types: self.types,
            var,
        })))
    }

    /// The type and var boxes, which Enter or the button search for.
    fn query_boxes(&mut self, ui: &mut egui::Ui) {
        let before = (self.types, self.var_scope, self.var_not);
        let mut go = false;
        let mut changed = false;
        let mut entered = |ui: &egui::Ui, edit: egui::Response| {
            changed |= edit.changed();
            go |= edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        };
        let mut search = false;
        ui.horizontal(|ui| {
            search = ui.button("Search").clicked();
            egui::ComboBox::from_id_salt("type_match")
                .selected_text(type_match_label(self.types))
                .show_ui(ui, |ui| {
                    for types in [
                        TypeMatch::Exact,
                        TypeMatch::WithSubtypes,
                        TypeMatch::SubtypesOnly,
                    ] {
                        ui.selectable_value(&mut self.types, types, type_match_label(types));
                    }
                });
            let edit = ui.add(
                egui::TextEdit::singleline(&mut self.text)
                    .hint_text("Type path (empty: all)")
                    .desired_width(f32::INFINITY),
            );
            entered(ui, edit);
        });
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("var_scope")
                .selected_text(var_scope_label(self.var_scope))
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut self.var_scope,
                        VarScope::Effective,
                        var_scope_label(VarScope::Effective),
                    )
                    .on_hover_text("The var's value, set on the map or inherited from the type");
                    ui.selectable_value(
                        &mut self.var_scope,
                        VarScope::OnMap,
                        var_scope_label(VarScope::OnMap),
                    )
                    .on_hover_text("Only values set on the map");
                });
            let edit = ui.add(
                egui::TextEdit::singleline(&mut self.var_name)
                    .hint_text("Var")
                    .desired_width(ui.available_width() * 0.4),
            );
            entered(ui, edit);
            let op = if self.var_not { "≠" } else { "=" };
            if ui.button(op).on_hover_text("Is / is not").clicked() {
                self.var_not = !self.var_not;
            }
            let edit = ui.add(
                egui::TextEdit::singleline(&mut self.var_value)
                    .hint_text("Value (empty: any)")
                    .desired_width(f32::INFINITY),
            );
            entered(ui, edit);
        });
        if changed {
            self.bad_input = None;
        }
        // The choices apply at once to a search already made.
        let chosen = before != (self.types, self.var_scope, self.var_not) && self.query.is_some();
        if search || go || chosen {
            self.search_boxes();
        }
        if let Some(error) = &self.bad_input {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
    }

    /// The levels to group the results by, outermost first.
    fn grouping(&self) -> Vec<GroupBy> {
        let mut by = Vec::new();
        if self.by_area {
            by.push(GroupBy::Area);
        }
        if self.by_type {
            by.push(GroupBy::Type);
        }
        by
    }

    /// Brings the results up to date with the tab's map and selection.
    fn refresh(&mut self, tab: &MapTab, env: &Environment) {
        let Some(query) = &self.query else {
            return;
        };
        let found = Found {
            map: tab.map,
            revision: tab.doc.revision(),
            within: self.within(tab),
            grouping: self.grouping(),
        };
        if self.found.as_ref() != Some(&found) {
            let map = tab.doc.map();
            self.results = find(map, query, Some(env), found.within.as_ref());
            if self
                .found
                .as_ref()
                .is_some_and(|f| f.map != found.map || f.grouping != found.grouping)
            {
                self.excluded.clear();
                self.note = None;
            }
            (self.results, self.groups) =
                group(map, std::mem::take(&mut self.results), &found.grouping);
            if self
                .found
                .as_ref()
                .is_some_and(|f| f.grouping != found.grouping)
            {
                self.current = None;
            }
            if self.found.as_ref().is_none_or(|f| f.map != found.map) {
                self.current = None;
            }
            self.current = self.current.filter(|&i| i < self.results.len());
            self.found = Some(found);
            self.kept = self.excluded.kept(&self.groups, self.results.len());
            self.filter_dirty = true;
        }
    }

    /// The atoms to hide on `tab`'s map, so it shows only what was found or all but that.
    pub fn atom_filter(&mut self, tab: &MapTab, env: &Environment) -> &AtomFilter {
        self.refresh(tab, env);
        if self.filter_dirty {
            self.filter_dirty = false;
            let places = || self.kept_results().map(|a| (a.coord, a.index)).collect();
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
        let selection = tab.view.tools.selection();
        let selection = (self.limit && !selection.is_empty()).then_some(selection);
        let focus = tab.focused_tiles().filter(|_| self.in_focus);
        match (selection, focus) {
            (Some(a), Some(b)) => Some(a.intersection(b)),
            (a, b) => a.or(b).cloned(),
        }
    }

    /// The results still in.
    fn kept_results(&self) -> impl Iterator<Item = &AtomRef> {
        self.results
            .iter()
            .zip(&self.kept)
            .filter(|(_, kept)| **kept)
            .map(|(atom, _)| atom)
    }

    /// Jumps to the next result (`step` 1) or the previous one (-1) of those in, wrapping around,
    /// as StrongDMM's F3 and Shift+F3.
    pub fn step(&mut self, tab: &mut MapTab, env: &Environment, step: isize) {
        self.refresh(tab, env);
        let kept = |&i: &usize| self.kept[i];
        let mut all = (0..self.results.len()).filter(kept);
        let next = match self.current {
            Some(current) if step > 0 => all.clone().find(|&i| i > current).or_else(|| all.next()),
            Some(current) => all
                .clone()
                .rfind(|&i| i < current)
                .or_else(|| all.next_back()),
            None if step > 0 => all.next(),
            None => all.next_back(),
        };
        let Some(next) = next else {
            return;
        };
        self.current = Some(next);
        // Unfold its groups, so it shows in the list.
        for group in self.groups.iter().filter(|g| g.atoms.contains(&next)) {
            self.collapsed.remove(&group.path);
        }
        tab.focus(self.results[next].coord);
    }

    /// The lines of the results list: every result, or the groups with what is unfolded in them.
    fn rows(&self) -> Vec<Row> {
        if self.groups.is_empty() {
            return (0..self.results.len()).map(Row::Atom).collect();
        }
        let mut rows = Vec::new();
        for (index, group) in self.groups.iter().enumerate() {
            let depth = group.path.len();
            if (1..depth).any(|outer| self.collapsed.contains(&group.path[..outer])) {
                continue;
            }
            rows.push(Row::Group(index));
            // Only the innermost groups list atoms; the others are followed by their subgroups.
            if group.innermost && !self.collapsed.contains(&group.path) {
                rows.extend(group.atoms.clone().map(Row::Atom));
            }
        }
        rows
    }

    /// Shows the panel for the current map. `prefab` is the selected prefab, which Replace puts
    /// in.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        tab: Option<&mut MapTab<'_>>,
        prefab: Option<&Prefab>,
        env: &Environment,
        defaults: &TileDefaults,
    ) -> TabOutput {
        let Some(tab) = tab else {
            ui.weak("Open a map to search it.");
            return TabOutput::default();
        };
        self.query_boxes(ui);
        self.refresh(tab, env);
        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut self.limit, "In selection")
                .on_hover_text("Only atoms on the selected tiles (Select tool)");
            ui.checkbox(&mut self.in_focus, "In focus").on_hover_text(
                "Only atoms on the tiles in focus (View > Focus on Selection); with In \
                 selection, on tiles both selected and in focus",
            );
            ui.checkbox(&mut self.by_area, "By area")
                .on_hover_text("Group the results by area, the area with the most first");
            ui.checkbox(&mut self.by_type, "By type").on_hover_text(
                "Group the results by type, the type with the most first; with By area, within each area",
            );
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
                            "Hide the objs and mobs that weren't found; turfs and areas stay as \
                             the type filters say",
                        );
                    ui.selectable_value(&mut self.found_filter, FoundFilter::Hide, "Hide found")
                        .on_hover_text("Hide what was found");
                });
            self.filter_dirty |= self.found_filter != before;
        });
        ui.horizontal(|ui| {
            let count = self.kept.iter().filter(|kept| **kept).count();
            let any = count > 0;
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
            if ui
                .selectable_label(self.var_edit.is_some(), "Edit Var")
                .on_hover_text("Set or reset a var on all results")
                .clicked()
            {
                self.var_edit = match self.var_edit {
                    Some(_) => None,
                    // Most likely the var searched for.
                    None => Some((self.var_name.trim().to_owned(), String::new())),
                };
                self.note = None;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(any, egui::Button::new("⏷"))
                    .on_hover_text("Next result (F3)")
                    .clicked()
                {
                    self.step(tab, env, 1);
                }
                if ui
                    .add_enabled(any, egui::Button::new("⏶"))
                    .on_hover_text("Previous result (Shift+F3)")
                    .clicked()
                {
                    self.step(tab, env, -1);
                }
                // The current result's place among those in.
                let at = self.current.filter(|&i| self.kept.get(i) == Some(&true));
                let at = at.map_or("-".to_owned(), |i| {
                    self.kept[..=i]
                        .iter()
                        .filter(|kept| **kept)
                        .count()
                        .to_string()
                });
                let label = ui.label(format!("{at}/{count}"));
                if count < self.results.len() {
                    label.on_hover_text(format!("{} left out", self.results.len() - count));
                }
            });
        });
        self.var_edit_row(ui, &mut action);
        ui.separator();

        let row_height = ui.spacing().interact_size.y;
        // After each result, what tells them apart: the var searched for, or else the vars.
        let query = self.query.clone();
        let tell = match &query {
            Some(Query::Atoms(atoms)) => Some(atoms.var.as_ref()),
            _ => None,
        };
        let rows = self.rows();
        let levels = self.grouping();
        let mut fold = None;
        let mut tick = None;
        egui::ScrollArea::both()
            .id_salt("search")
            .auto_shrink(false)
            .show_rows(ui, row_height, rows.len(), |ui, range| {
                for &row in &rows[range] {
                    let index = match row {
                        Row::Group(index) => {
                            let group = &self.groups[index];
                            let depth = group.path.len() - 1;
                            let open = !self.collapsed.contains(&group.path);
                            let arrow = if open { "⏷" } else { "⏵" };
                            let name = match group.path.last().map(String::as_str) {
                                Some("") | None => "(no area)",
                                Some(path) => path,
                            };
                            let kept = &self.kept[group.atoms.clone()];
                            let count = kept.iter().filter(|kept| **kept).count();
                            let mut all = count == kept.len();
                            let partly = count > 0 && !all;
                            let size = if count == kept.len() {
                                count.to_string()
                            } else {
                                format!("{count} of {}", kept.len())
                            };
                            let label = format!("{arrow} {name} ({size})");
                            ui.allocate_ui(vec2(ui.available_width(), row_height), |ui| {
                                ui.horizontal(|ui| {
                                    ui.add_space(depth as f32 * row_height);
                                    let checkbox = egui::Checkbox::without_text(&mut all)
                                        .indeterminate(partly);
                                    if ui
                                        .add(checkbox)
                                        .on_hover_text(
                                            "Untick to leave these out of the actions on all",
                                        )
                                        .changed()
                                    {
                                        tick = Some(index);
                                    }
                                    if ui.selectable_label(false, label).clicked() {
                                        fold = Some(group.path.clone());
                                    }
                                });
                            });
                            continue;
                        }
                        Row::Atom(index) => index,
                    };
                    let atom = &self.results[index];
                    ui.allocate_ui(vec2(ui.available_width(), row_height), |ui| {
                        ui.horizontal(|ui| {
                            ui.add_space(levels.len() as f32 * row_height);
                            let c = atom.coord;
                            let mut text =
                                RichText::new(format!("X:{:03} Y:{:03} Z:{}", c.x, c.y, c.z))
                                    .monospace();
                            if self.current == Some(index) {
                                text = text.color(egui::Color32::GOLD);
                            } else if !self.kept[index] {
                                text = text.weak();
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
                            let text = match tell {
                                Some(Some(var)) => describe_var(&atom.prefab, var, env),
                                Some(None) => format_prefab(&atom.prefab),
                                None => return,
                            };
                            // Under a type's header, the type needn't be repeated.
                            let text = match text.strip_prefix(&atom.prefab.path) {
                                Some(rest) if levels.contains(&GroupBy::Type) => rest.trim_start(),
                                _ => &text,
                            };
                            ui.weak(text);
                        });
                    });
                }
            });
        if let Some(path) = fold
            && !self.collapsed.remove(&path)
        {
            self.collapsed.insert(path);
        }
        if let Some(group) = tick {
            self.excluded.toggle(&self.groups, group);
            self.kept = self.excluded.kept(&self.groups, self.results.len());
            self.filter_dirty = true;
            // The map's filter was worked out before the click.
            ui.ctx().request_repaint();
        }
        match action {
            Some(action) => self.act(tab, action, prefab, env, defaults),
            None => TabOutput::default(),
        }
    }

    /// The boxes and buttons that set or reset a var on all results, when open.
    fn var_edit_row(&mut self, ui: &mut egui::Ui, action: &mut Option<Action>) {
        let any = self.kept.contains(&true);
        let Some((name, value)) = &mut self.var_edit else {
            return;
        };
        let mut error = None;
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(name)
                    .id_salt("edit_all_name")
                    .hint_text("Var")
                    .desired_width(ui.available_width() * 0.3),
            );
            ui.add(
                egui::TextEdit::singleline(value)
                    .id_salt("edit_all_value")
                    .hint_text("New value")
                    .desired_width(ui.available_width() * 0.4),
            );
            let name = name.trim();
            let ready = any && !name.is_empty();
            if ui
                .add_enabled(
                    ready && !value.trim().is_empty(),
                    egui::Button::new("Set on All"),
                )
                .on_hover_text("Set the var to this value on all results")
                .clicked()
            {
                match parse_var_text(value) {
                    Ok(value) => {
                        *action = Some(Action::EditAll(name.to_owned(), VarChange::Set(value)));
                    }
                    Err(e) => error = Some(format!("Value: {} (text needs quotes)", e.message)),
                }
            }
            if ui
                .add_enabled(ready, egui::Button::new("Reset on All"))
                .on_hover_text("Remove the var from all results, so their types' values apply")
                .clicked()
            {
                *action = Some(Action::EditAll(name.to_owned(), VarChange::Reset));
            }
        });
        if error.is_some() {
            self.note = error;
        }
        if let Some(note) = &self.note {
            ui.label(note);
        }
    }

    fn act(
        &mut self,
        tab: &mut MapTab,
        action: Action,
        prefab: Option<&Prefab>,
        env: &Environment,
        defaults: &TileDefaults,
    ) -> TabOutput {
        let mut output = TabOutput::default();
        tab.view.tools.end_stroke(tab.doc);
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
                    tab.doc,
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
                    tab.doc,
                    &self.results[index],
                    "Replace Instance",
                    false,
                    |p, i| replace_atom(p, i, prefab, defaults),
                )
            }
            Action::DeleteAll => {
                self.current = None;
                let found: Vec<AtomRef> = self.kept_results().cloned().collect();
                let tx = delete_found(tab.doc.map(), &found, defaults);
                tab.doc.apply("Delete All", tx)
            }
            Action::ReplaceAll => {
                let Some(prefab) = prefab else {
                    return output;
                };
                self.current = None;
                let found: Vec<AtomRef> = self.kept_results().cloned().collect();
                let tx = replace_found(tab.doc.map(), &found, prefab, defaults);
                tab.doc.apply("Replace All", tx)
            }
            Action::EditAll(name, change) => {
                self.current = None;
                let found: Vec<AtomRef> = self.kept_results().cloned().collect();
                let edit = change_found(tab.doc.map(), &found, env, &name, &change);
                let (label, done) = match change {
                    VarChange::Set(_) => ("Set Var on All", "Set"),
                    VarChange::Reset => ("Reset Var on All", "Reset"),
                };
                let mut note = format!("{done} {name} on {} atoms", edit.changed);
                if edit.skipped > 0 {
                    note += &format!("; skipped {} that can't set it", edit.skipped);
                }
                self.note = Some(note);
                tab.doc.apply(label, edit.tx)
            }
        };
        output.error = edit_error(result);
        output
    }
}

fn type_match_label(types: TypeMatch) -> &'static str {
    match types {
        TypeMatch::Exact => "Exact",
        TypeMatch::WithSubtypes => "+ Subtypes",
        TypeMatch::SubtypesOnly => "Subtypes only",
    }
}

fn var_scope_label(scope: VarScope) -> &'static str {
    match scope {
        VarScope::Effective => "Any value",
        VarScope::OnMap => "Set on map",
    }
}

/// A result of a var search: its type and the var's value there.
fn describe_var(prefab: &Prefab, var: &VarQuery, env: &Environment) -> String {
    let Some(found) = find_var(prefab, &var.name, var.scope, Some(env)) else {
        return prefab.path.clone();
    };
    let value = found
        .value
        .map_or_else(|| "(not constant)".to_owned(), format_value);
    let inherited = if found.inherited { " (inherited)" } else { "" };
    format!("{}  {} = {value}{inherited}", prefab.path, var.name)
}
