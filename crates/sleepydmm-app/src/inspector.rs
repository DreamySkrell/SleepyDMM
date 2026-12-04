//! The right-hand panels: the prefabs of the selected type found in the open
//! maps (the selected one is what tools place), and the variables of the selected prefab.

use eframe::egui::{self, Rect, RichText, pos2, vec2};
use sleepydmm_core::inspect::{VarRow, prefab_vars, type_prefabs};
use sleepydmm_core::map::{Prefab, format_prefab};

use crate::env_state::EnvState;
use crate::map_tab::MapTab;

/// Prefab icon size at text scale 1.
const ICON: f32 = 16.0;
/// Share of the variables list's width the name column starts with.
const NAME_FRACTION: f32 = 0.5;

/// Prefabs of a type with their use counts, for that type and those open tabs (id and map
/// revision).
type PrefabList = (String, Vec<(u64, u64)>, Vec<(Prefab, usize)>);

pub struct Inspector {
    /// Prefabs of the selected type, for that type and set of open tabs.
    prefabs: Option<PrefabList>,
    pub selected_prefab: Option<Prefab>,
    /// Var rows of `selected_prefab`, by its text form.
    vars: Option<(String, Vec<VarRow>)>,
    modified_only: bool,
    /// Also list `tmp`, `const` and `static` vars (StrongDMM hides them by default too).
    show_tmp: bool,
    /// Share of the variables list's width taken by the name column; the user drags the divider.
    name_fraction: f32,
}

impl Default for Inspector {
    fn default() -> Inspector {
        Inspector {
            prefabs: None,
            selected_prefab: None,
            vars: None,
            modified_only: false,
            show_tmp: false,
            name_fraction: NAME_FRACTION,
        }
    }
}

impl Inspector {
    /// Forgets everything (another environment was loaded).
    pub fn reset(&mut self) {
        *self = Inspector::default();
    }

    /// Puts the variables panel's column divider back in the middle.
    pub fn reset_layout(&mut self) {
        self.name_fraction = NAME_FRACTION;
    }

    pub fn show_prefabs(
        &mut self,
        ui: &mut egui::Ui,
        env: &mut EnvState,
        tabs: &[MapTab],
        selected_type: Option<&str>,
        scale: f32,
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
        let tab_ids: Vec<(u64, u64)> = tabs
            .iter()
            .map(|tab| (tab.id(), tab.doc.revision()))
            .collect();
        let stale = self
            .prefabs
            .as_ref()
            .is_none_or(|(ty, ids, _)| ty != path || *ids != tab_ids);
        // Counting goes through every tile, so not on every frame of a stroke.
        let stroke = tabs.iter().any(|tab| tab.tools.is_active());
        let type_changed = self.prefabs.as_ref().is_none_or(|(ty, _, _)| ty != path);
        if stale && (!stroke || type_changed) {
            let found = type_prefabs(tabs.iter().map(|tab| tab.doc.map()), path);
            self.prefabs = Some((path.to_owned(), tab_ids, found));
        }
        let Some((_, _, prefabs)) = &self.prefabs else {
            return;
        };
        let icon = ICON * scale;
        let row_height = ui.spacing().interact_size.y.max(icon + 2.0);
        let mut clicked = None;
        egui::ScrollArea::both()
            .id_salt("prefabs")
            .auto_shrink(false)
            .show_rows(ui, row_height, prefabs.len(), |ui, range| {
                for (prefab, count) in &prefabs[range] {
                    ui.horizontal(|ui| {
                        let look = env.looks.look(&env.env, prefab);
                        match env.icon_of(ui.ctx(), look, icon) {
                            Some(image) => {
                                ui.add(image);
                            }
                            None => ui.add_space(icon),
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
                ui.checkbox(&mut self.show_tmp, "tmp/const/static")
                    .on_hover_text("Also list vars declared tmp, const or static");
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
            .filter(|row| self.show_tmp || !row.tmp_const_static || row.instance)
            .collect();

        // Two columns split at a fixed share of the width, so filtering doesn't move them; the
        // divider between them can be dragged.
        let list = ui.available_rect_before_wrap();
        let split = list.left() + list.width() * self.name_fraction;
        let row_height = ui.spacing().interact_size.y;
        let pad = ui.spacing().item_spacing.x;
        let stripe = ui.visuals().faint_bg_color;
        egui::ScrollArea::vertical()
            .id_salt("vars")
            .auto_shrink(false)
            .show_rows(ui, row_height, rows.len(), |ui, range| {
                let first = range.start;
                for (i, row) in rows[range].iter().enumerate() {
                    let (rect, _) = ui.allocate_exact_size(
                        vec2(ui.available_width(), row_height),
                        egui::Sense::hover(),
                    );
                    if (first + i) % 2 == 1 {
                        ui.painter().rect_filled(rect, 0.0, stripe);
                    }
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
                    let name_rect = Rect::from_min_max(
                        pos2(rect.left() + pad, rect.top()),
                        pos2(split - pad, rect.bottom()),
                    );
                    let value_rect = Rect::from_min_max(
                        pos2(split + pad, rect.top()),
                        pos2(rect.right() - pad, rect.bottom()),
                    );
                    cell(ui, name_rect, name);
                    cell(ui, value_rect, value.monospace());
                }
            });

        let handle = Rect::from_x_y_ranges(split - 3.0..=split + 3.0, list.y_range());
        let response = ui
            .interact(
                handle,
                ui.make_persistent_id("vars-divider"),
                egui::Sense::drag(),
            )
            .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
        if response.dragged()
            && let Some(pointer) = response.interact_pointer_pos()
        {
            self.name_fraction = ((pointer.x - list.left()) / list.width()).clamp(0.1, 0.9);
        }
        let stroke = if response.hovered() || response.dragged() {
            ui.visuals().widgets.active.fg_stroke
        } else {
            ui.visuals().widgets.noninteractive.bg_stroke
        };
        ui.painter().vline(split, list.y_range(), stroke);
    }
}

/// A one-line label in `rect`, cut short with "…" (full text on hover) if it doesn't fit.
fn cell(ui: &mut egui::Ui, rect: Rect, text: RichText) {
    if rect.width() <= 0.0 {
        return;
    }
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
        |ui| ui.add(egui::Label::new(text).truncate()),
    );
}
