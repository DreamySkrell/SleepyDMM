//! The right-hand panels, read-only for now: the prefabs of the selected type found in the open
//! maps, and the variables of the selected prefab.

use eframe::egui::{self, RichText};
use sleepydmm_core::inspect::{VarRow, prefab_vars, type_prefabs};
use sleepydmm_core::map::{Prefab, format_prefab};

use crate::env_state::EnvState;
use crate::map_tab::MapTab;

const ICON: f32 = 16.0;

/// Prefabs of a type with their use counts, for that type and those open tabs.
type PrefabList = (String, Vec<u64>, Vec<(Prefab, usize)>);

#[derive(Default)]
pub struct Inspector {
    /// Prefabs of the selected type, for that type and set of open tabs.
    prefabs: Option<PrefabList>,
    pub selected_prefab: Option<Prefab>,
    /// Var rows of `selected_prefab`, by its text form.
    vars: Option<(String, Vec<VarRow>)>,
    modified_only: bool,
}

impl Inspector {
    /// Forgets everything (another environment was loaded).
    pub fn reset(&mut self) {
        *self = Inspector::default();
    }

    pub fn show_prefabs(
        &mut self,
        ui: &mut egui::Ui,
        env: &mut EnvState,
        tabs: &[MapTab],
        selected_type: Option<&str>,
    ) {
        ui.strong("Prefabs");
        ui.separator();
        let Some(path) = selected_type else {
            self.selected_prefab = None;
            ui.weak("Select a type in the environment tree.");
            return;
        };
        if self
            .selected_prefab
            .as_ref()
            .is_none_or(|prefab| prefab.path != path)
        {
            self.selected_prefab = Some(Prefab::from_path(path));
        }
        let tab_ids: Vec<u64> = tabs.iter().map(MapTab::id).collect();
        let stale = self
            .prefabs
            .as_ref()
            .is_none_or(|(ty, ids, _)| ty != path || *ids != tab_ids);
        if stale {
            let found = type_prefabs(tabs.iter().map(|tab| tab.doc.map()), path);
            self.prefabs = Some((path.to_owned(), tab_ids, found));
        }
        let Some((_, _, prefabs)) = &self.prefabs else {
            return;
        };
        let row_height = ui.spacing().interact_size.y.max(ICON + 2.0);
        let mut clicked = None;
        egui::ScrollArea::both()
            .id_salt("prefabs")
            .auto_shrink(false)
            .show_rows(ui, row_height, prefabs.len(), |ui, range| {
                for (prefab, count) in &prefabs[range] {
                    ui.horizontal(|ui| {
                        let look = env.looks.look(&env.env, prefab);
                        match env.icon_of(ui.ctx(), look, ICON) {
                            Some(image) => {
                                ui.add(image);
                            }
                            None => ui.add_space(ICON),
                        }
                        let selected = self.selected_prefab.as_ref() == Some(prefab);
                        let text = format!("{}  ×{count}", format_prefab(prefab));
                        if ui
                            .selectable_label(selected, text)
                            .on_hover_text("Placed this many times in the open maps")
                            .clicked()
                        {
                            clicked = Some(prefab.clone());
                        }
                    });
                }
            });
        if clicked.is_some() {
            self.selected_prefab = clicked;
        }
    }

    pub fn show_vars(&mut self, ui: &mut egui::Ui, env: &EnvState) {
        ui.horizontal(|ui| {
            ui.strong("Variables");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.checkbox(&mut self.modified_only, "Modified only")
                    .on_hover_text("Only vars set on the instance or by its type");
            });
        });
        ui.separator();
        let Some(prefab) = &self.selected_prefab else {
            ui.weak("Select a type or prefab.");
            return;
        };
        let key = prefab.to_string();
        if self.vars.as_ref().is_none_or(|(k, _)| *k != key) {
            self.vars = Some((key, prefab_vars(&env.env, prefab)));
        }
        let Some((_, rows)) = &self.vars else {
            return;
        };
        ui.label(RichText::new(format_prefab(prefab)).monospace());
        if env.env.find(&prefab.path).is_none() {
            ui.colored_label(ui.visuals().warn_fg_color, "Type not in the environment");
        }
        let rows: Vec<&VarRow> = rows
            .iter()
            .filter(|row| !self.modified_only || row.instance || row.type_sets)
            .collect();
        egui::ScrollArea::both()
            .id_salt("vars")
            .auto_shrink(false)
            .show(ui, |ui| {
                egui::Grid::new("vars-grid")
                    .num_columns(2)
                    .striped(true)
                    .show(ui, |ui| {
                        for row in rows {
                            let (name, value) = if row.instance {
                                (
                                    RichText::new(&row.name).strong(),
                                    RichText::new(&row.value).strong(),
                                )
                            } else if row.type_sets {
                                (RichText::new(&row.name), RichText::new(&row.value))
                            } else {
                                (
                                    RichText::new(&row.name).weak(),
                                    RichText::new(&row.value).weak(),
                                )
                            };
                            ui.label(name);
                            ui.label(value.monospace());
                            ui.end_row();
                        }
                    });
            });
    }
}
