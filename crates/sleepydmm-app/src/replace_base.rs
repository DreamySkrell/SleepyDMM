//! The Replace Base Type dialog: moves the atoms at or under a type to the same subpaths of
//! another type (`sleepydmm_core::rebase`), in the selection or on the whole map. It lists what
//! would change and only the new bases that have every subpath needed. It follows the current map
//! and selection while open.

use eframe::egui::{self, vec2};
use sleepydmm_core::rebase::{Candidates, candidates, rebased, replace_base, types_under};
use sleepydmm_core::selection::Selection;
use sleepydmm_core::workspace::DocId;

use crate::env_state::EnvState;
use crate::map_tab::{MapTab, edit_error};

const ICON: f32 = 16.0;
const TYPES_HEIGHT: f32 = 160.0;
const LIST_HEIGHT: f32 = 260.0;

/// What the lists were worked out from.
#[derive(Debug, Clone, PartialEq)]
struct Key {
    map: DocId,
    revision: u64,
    base: String,
    within: Option<Selection>,
}

struct Lists {
    key: Key,
    /// The types to be replaced, with their numbers of atoms.
    types: Vec<(String, usize)>,
    candidates: Candidates,
}

/// A line of the candidates list.
#[derive(Clone, Copy)]
enum Line {
    /// The candidate at this index.
    Candidate(usize),
    /// Between the siblings and the rest.
    Separator,
}

pub struct ReplaceBaseDialog {
    /// The type it was opened from; the base is it or one of its parents.
    origin: String,
    base: String,
    /// Only the selected tiles. Decided when first shown: yes if there is a selection.
    in_selection: Option<bool>,
    filter: String,
    /// The new base.
    chosen: Option<String>,
    lists: Option<Lists>,
}

impl ReplaceBaseDialog {
    pub fn new(path: String) -> ReplaceBaseDialog {
        ReplaceBaseDialog {
            origin: path.clone(),
            base: path,
            in_selection: None,
            filter: String::new(),
            chosen: None,
            lists: None,
        }
    }

    /// Shows the dialog for the current map. Returns `false` once it is closed, and an error to
    /// report if the replacement failed.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        tab: &mut MapTab,
        env: &mut EnvState,
    ) -> (bool, Option<String>) {
        let mut open = true;
        let mut apply = false;
        egui::Window::new("Replace Base Type")
            .open(&mut open)
            .collapsible(false)
            .default_width(640.0)
            .show(ctx, |ui| {
                self.base_row(ui);
                self.scope_row(ui, tab);
                self.refresh(tab, env);
                ui.separator();
                apply = self.body(ui, env);
            });
        if !apply {
            return (open, None);
        }
        let (Some(lists), Some(chosen)) = (&self.lists, &self.chosen) else {
            return (open, None);
        };
        tab.view.tools.end_stroke(tab.doc);
        let tx = replace_base(tab.doc.map(), &self.base, chosen, lists.key.within.as_ref());
        let result = tab.doc.apply("Replace Base Type", tx);
        (false, edit_error(result))
    }

    /// The path it was opened from, each segment a base to choose.
    fn base_row(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label("Base:").on_hover_text(
                "Atoms of this type and its subtypes are replaced; click a segment to change it",
            );
            ui.spacing_mut().item_spacing.x = 0.0;
            let segments: Vec<&str> = self.origin.split('/').skip(1).collect();
            let mut end = 0;
            let mut chosen = None;
            for (i, segment) in segments.iter().enumerate() {
                end += segment.len() + 1;
                let prefix = &self.origin[..end];
                let text = format!("/{segment}");
                if prefix.len() > self.base.len() {
                    // Below the base: not part of it.
                    let button = egui::Button::new(egui::RichText::new(text).weak()).frame(false);
                    if ui.add(button).on_hover_text(prefix).clicked() {
                        chosen = Some(prefix.to_owned());
                    }
                } else if i == 0 && segments.len() > 1 {
                    // Replacing all of `/obj` means nothing.
                    ui.strong(text);
                } else {
                    let button = egui::Button::new(egui::RichText::new(text).strong()).frame(false);
                    if ui.add(button).on_hover_text(prefix).clicked() {
                        chosen = Some(prefix.to_owned());
                    }
                }
            }
            if let Some(base) = chosen
                && base != self.base
            {
                self.base = base;
                self.chosen = None;
            }
        });
    }

    fn scope_row(&mut self, ui: &mut egui::Ui, tab: &MapTab) {
        let tiles = tab.view.tools.selection().len();
        let in_selection = self.in_selection.get_or_insert(tiles > 0);
        ui.horizontal(|ui| {
            ui.label("In:");
            ui.add_enabled_ui(tiles > 0, |ui| {
                ui.radio_value(in_selection, true, format!("Selection ({tiles} tiles)"))
                    .on_disabled_hover_text("Nothing is selected (Select tool)");
            });
            ui.radio_value(in_selection, false, "Whole map");
        });
    }

    fn refresh(&mut self, tab: &MapTab, env: &EnvState) {
        let key = Key {
            map: tab.map,
            revision: tab.doc.revision(),
            base: self.base.clone(),
            within: (self.in_selection == Some(true)).then(|| tab.view.tools.selection().clone()),
        };
        if self.lists.as_ref().is_some_and(|lists| lists.key == key) {
            return;
        }
        let types = types_under(tab.doc.map(), &key.base, key.within.as_ref());
        let candidates = candidates(
            &env.env,
            &key.base,
            types.iter().map(|(path, _)| path.as_str()),
        );
        self.chosen = self
            .chosen
            .take()
            .filter(|chosen| candidates.paths.contains(chosen));
        self.lists = Some(Lists {
            key,
            types,
            candidates,
        });
    }

    /// The types to replace, the candidates and the button. Returns whether it was clicked.
    fn body(&mut self, ui: &mut egui::Ui, env: &mut EnvState) -> bool {
        let Some(lists) = &self.lists else {
            return false;
        };
        if lists.types.is_empty() {
            ui.weak("No atoms of this type or its subtypes there.");
            return false;
        }
        let count: usize = lists.types.iter().map(|(_, count)| count).sum();
        ui.strong("Replacing");
        egui::ScrollArea::both()
            .id_salt("replaced")
            .max_height(TYPES_HEIGHT)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                egui::Grid::new("replaced_types")
                    .striped(true)
                    .show(ui, |ui| {
                        for (path, count) in &lists.types {
                            typed(ui, env, path, &format!("{path}  ×{count}"));
                            let new = self
                                .chosen
                                .as_ref()
                                .and_then(|new| rebased(path, &lists.key.base, new));
                            match new {
                                Some(new) => typed(ui, env, &new, &format!("→  {new}")),
                                None => {
                                    ui.weak("→  ?");
                                }
                            }
                            ui.end_row();
                        }
                    });
            });
        ui.separator();
        ui.horizontal(|ui| {
            ui.strong("New base");
            ui.add(
                egui::TextEdit::singleline(&mut self.filter)
                    .hint_text("Filter")
                    .desired_width(f32::INFINITY),
            );
        });
        let found = &lists.candidates;
        let filter = self.filter.trim();
        let mut lines = Vec::new();
        for (index, path) in found.paths.iter().enumerate() {
            if !path.contains(filter) {
                continue;
            }
            let after_siblings = index >= found.siblings
                && matches!(lines.last(), Some(&Line::Candidate(last)) if last < found.siblings);
            if after_siblings {
                lines.push(Line::Separator);
            }
            lines.push(Line::Candidate(index));
        }
        let row_height = ui.spacing().interact_size.y.max(ICON + 2.0);
        let mut chosen = None;
        let mut twice = false;
        egui::ScrollArea::both()
            .id_salt("candidates")
            .max_height(LIST_HEIGHT)
            .auto_shrink(false)
            .show_rows(ui, row_height, lines.len(), |ui, range| {
                for &line in &lines[range] {
                    let Line::Candidate(index) = line else {
                        ui.add_sized(
                            vec2(ui.available_width(), row_height),
                            egui::Separator::default(),
                        )
                        .on_hover_text("Below: types that aren't next to the base");
                        continue;
                    };
                    let path = &found.paths[index];
                    ui.horizontal(|ui| {
                        // The icon of the first type it would give.
                        let shown = rebased(&lists.types[0].0, &lists.key.base, path);
                        icon(ui, env, shown.as_deref().unwrap_or(path));
                        let selected = self.chosen.as_ref() == Some(path);
                        let label = ui.selectable_label(selected, path);
                        if label.clicked() {
                            chosen = Some(path.clone());
                        }
                        twice |= label.double_clicked();
                    });
                }
            });
        if found.paths.is_empty() {
            ui.weak("No other type has all of these subpaths.");
        }
        if let Some(path) = chosen {
            self.chosen = Some(path);
        }
        ui.separator();
        let button = egui::Button::new(format!("Replace {count} atoms"));
        let clicked = ui.add_enabled(self.chosen.is_some(), button).clicked();
        clicked || (twice && self.chosen.is_some())
    }
}

fn icon(ui: &mut egui::Ui, env: &mut EnvState, path: &str) {
    match env.type_icon(ui.ctx(), path, ICON) {
        Some(image) => {
            ui.add(image);
        }
        None => ui.add_space(ICON),
    }
}

/// A type's icon and a text about it.
fn typed(ui: &mut egui::Ui, env: &mut EnvState, path: &str, text: &str) {
    ui.horizontal(|ui| {
        icon(ui, env, path);
        ui.label(text);
    });
}
