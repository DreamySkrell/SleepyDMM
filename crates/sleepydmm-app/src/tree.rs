//! The environment panel: the atom type tree.
//!
//! It shows `/area`, `/turf`, `/obj` and `/mob`, each type with its icon. Typing in the filter box
//! turns it into a flat list of paths containing the text. In visibility mode each type has a
//! checkbox that hides it (and its subtypes) on the map; a partly checked box means some subtype
//! is hidden. Right click on a type: find it (or its subtypes too) on the map, replace it as a
//! base type, copy its path, or open its definition in VS Code. Abstract types are greyed out:
//! they can be selected, but not placed.
//!
//! The tree is flattened into rows and drawn with `show_rows`, so only rows on screen are laid out.

use std::collections::HashSet;
use std::path::PathBuf;

use eframe::egui::{self, TextEdit};
use sleepydmm_core::env::TypeId;
use sleepydmm_core::search::TypeMatch;
use sleepydmm_core::view::Visibility;

use crate::env_state::EnvState;

const ROOTS: [&str; 4] = ["/area", "/turf", "/obj", "/mob"];
/// Icon size and indent per depth at text scale 1.
const ICON: f32 = 16.0;
const INDENT: f32 = 14.0;
/// Width of the expand arrow's slot at text scale 1, kept empty for types without subtypes.
const ARROW: f32 = 12.0;
const ABSTRACT_OPACITY: f32 = 0.4;
/// Why an abstract type is greyed out.
pub const ABSTRACT_HINT: &str = "Abstract type: it can't be placed";

/// What a type's right-click menu asks the app to do.
#[derive(Debug, Clone, PartialEq)]
pub enum TreeAction {
    /// Search the map for this type, or its subtypes too.
    Find(String, TypeMatch),
    /// Open Replace Base Type on this type.
    ReplaceBase(String),
    /// Open this file at this line in VS Code.
    OpenDefinition(PathBuf, u32),
}

#[derive(Default)]
pub struct EnvTree {
    /// Chosen in a right-click menu this frame.
    action: Option<TreeAction>,
    filter: String,
    /// Checkbox mode: toggle visibility instead of showing icons.
    pub visibility_mode: bool,
    expanded: HashSet<TypeId>,
    /// Rows of the tree as expanded now: type and depth. `None` when it must be rebuilt.
    rows: Option<Vec<(TypeId, usize)>>,
    /// Every type under the roots, in tree order, for filtering.
    all: Option<Vec<TypeId>>,
    /// The filter text the `filtered` rows are for.
    filtered: Option<(String, Vec<TypeId>)>,
    /// A type to scroll to on the next frame.
    scroll_to: Option<TypeId>,
}

impl EnvTree {
    /// Expands the tree down to `path` and scrolls to it (after Pick selects a type).
    pub fn reveal(&mut self, env: &EnvState, path: &str) {
        let Some(id) = env.env.find(path) else { return };
        let mut parent = env.env.parent(id);
        while let Some(ancestor) = parent {
            self.expanded.insert(ancestor);
            parent = env.env.parent(ancestor);
        }
        self.rows = None;
        self.filter.clear();
        self.scroll_to = Some(id);
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        env: &mut EnvState,
        visibility: &mut Visibility,
        selected: &mut Option<String>,
        scale: f32,
    ) -> Option<TreeAction> {
        self.show_tree(ui, env, visibility, selected, scale);
        self.action.take()
    }

    fn show_tree(
        &mut self,
        ui: &mut egui::Ui,
        env: &mut EnvState,
        visibility: &mut Visibility,
        selected: &mut Option<String>,
        scale: f32,
    ) {
        // F over the tree toggles visibility mode: F, hide a type or two, F again. Not while
        // typing (in the filter box or anywhere else).
        let pointer_over = ui.rect_contains_pointer(ui.max_rect());
        if pointer_over
            && !ui.ctx().egui_wants_keyboard_input()
            && ui.input(|i| i.key_pressed(egui::Key::F) && i.modifiers.is_none())
        {
            self.visibility_mode = !self.visibility_mode;
        }
        // Buttons first, right to left, so the filter box takes exactly the width that is left.
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("⊟").on_hover_text("Collapse all").clicked() {
                    self.expanded.clear();
                    self.rows = None;
                }
                ui.toggle_value(&mut self.visibility_mode, "👁")
                    .on_hover_text("Visibility: check types to show on the map (F)");
                ui.add(
                    TextEdit::singleline(&mut self.filter)
                        .hint_text("Filter types")
                        .desired_width(ui.available_width()),
                );
            });
        });
        ui.separator();

        let filter = self.filter.trim().to_owned();
        let row_height = ui.spacing().interact_size.y.max(ICON * scale + 2.0);
        if filter.is_empty() {
            let rows = self.rows.get_or_insert_with(|| {
                let mut rows = Vec::new();
                for root in ROOTS {
                    if let Some(id) = env.env.find(root) {
                        flatten(env, &self.expanded, id, 0, &mut rows);
                    }
                }
                rows
            });
            let rows = rows.clone();
            let mut scroll = egui::ScrollArea::both().auto_shrink(false);
            if let Some(target) = self.scroll_to.take()
                && let Some(index) = rows.iter().position(|&(id, _)| id == target)
            {
                let spaced = row_height + ui.spacing().item_spacing.y;
                let offset = index as f32 * spaced - ui.available_height() / 2.0;
                scroll = scroll.vertical_scroll_offset(offset.max(0.0));
            }
            scroll.show_rows(ui, row_height, rows.len(), |ui, range| {
                for &(id, depth) in &rows[range] {
                    self.row(ui, env, visibility, selected, scale, id, depth, false);
                }
            });
        } else {
            if self
                .filtered
                .as_ref()
                .is_none_or(|(text, _)| *text != filter)
            {
                let all = self.all.get_or_insert_with(|| {
                    let mut all = Vec::new();
                    for root in ROOTS {
                        if let Some(id) = env.env.find(root) {
                            descendants(env, id, &mut all);
                        }
                    }
                    all
                });
                let matches = all
                    .iter()
                    .copied()
                    .filter(|&id| env.env.path(id).contains(filter.as_str()))
                    .collect();
                self.filtered = Some((filter, matches));
            }
            let rows = self
                .filtered
                .as_ref()
                .map(|(_, rows)| rows.clone())
                .unwrap_or_default();
            ui.weak(format!("{} types", rows.len()));
            egui::ScrollArea::both().auto_shrink(false).show_rows(
                ui,
                row_height,
                rows.len(),
                |ui, range| {
                    for &id in &rows[range] {
                        self.row(ui, env, visibility, selected, scale, id, 0, true);
                    }
                },
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn row(
        &mut self,
        ui: &mut egui::Ui,
        env: &mut EnvState,
        visibility: &mut Visibility,
        selected: &mut Option<String>,
        scale: f32,
        id: TypeId,
        depth: usize,
        full_path: bool,
    ) {
        let path = env.env.path(id).to_owned();
        let icon = ICON * scale;
        let is_abstract = env.env.is_abstract(&path);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0 * scale;
            ui.add_space(depth as f32 * INDENT * scale);
            if self.visibility_mode {
                let visible = visibility.is_visible(&path);
                let partly = visible && visibility.has_hidden_subtype(&path);
                let mut checked = visible && !partly;
                let checkbox = egui::Checkbox::without_text(&mut checked).indeterminate(partly);
                if ui.add(checkbox).changed() {
                    visibility.toggle(&path);
                }
            } else {
                match env.type_icon(ui.ctx(), &path, icon) {
                    Some(image) => {
                        ui.scope(|ui| {
                            if is_abstract {
                                ui.multiply_opacity(ABSTRACT_OPACITY);
                            }
                            ui.add(image);
                        });
                    }
                    None => ui.add_space(icon),
                }
            }
            let has_children = !env.env.children(id).is_empty();
            if !full_path {
                let arrow_size = egui::vec2(ARROW * scale, ui.spacing().interact_size.y);
                if has_children {
                    let open = self.expanded.contains(&id);
                    let arrow = if open { "⏷" } else { "⏵" };
                    let button = egui::Button::new(arrow).frame(false).small();
                    if ui.add_sized(arrow_size, button).clicked() {
                        self.toggle(id);
                    }
                } else {
                    ui.add_space(arrow_size.x);
                }
            }
            let text = if full_path {
                path.clone()
            } else {
                env.env.name(id).to_owned()
            };
            let is_selected = selected.as_deref() == Some(path.as_str());
            let mut text = egui::RichText::new(text);
            if is_abstract {
                text = text.weak();
            }
            let mut label = ui.selectable_label(is_selected, text);
            if is_abstract {
                label = label.on_hover_text(ABSTRACT_HINT);
            }
            if label.clicked() {
                *selected = Some(path.clone());
            }
            if label.double_clicked() && has_children && !full_path {
                self.toggle(id);
            }
            label.context_menu(|ui| {
                ui.label(egui::RichText::new(&path).monospace().weak());
                ui.separator();
                if ui
                    .button("Find on Map")
                    .on_hover_text("Search the current map for this type")
                    .clicked()
                {
                    self.action = Some(TreeAction::Find(path.clone(), TypeMatch::Exact));
                }
                if ui
                    .add_enabled(has_children, egui::Button::new("Find with Subtypes"))
                    .on_hover_text("Search the current map for this type and its subtypes")
                    .clicked()
                {
                    self.action = Some(TreeAction::Find(path.clone(), TypeMatch::WithSubtypes));
                }
                if ui
                    .button("Replace Base Type...")
                    .on_hover_text(
                        "Move the map's atoms of this type and its subtypes to another type's \
                         subpaths",
                    )
                    .clicked()
                {
                    self.action = Some(TreeAction::ReplaceBase(path.clone()));
                }
                if ui.button("Copy Type").clicked() {
                    ui.ctx().copy_text(path.clone());
                }
                if let Some((file, line)) = definition_button(ui, env, &path) {
                    self.action = Some(TreeAction::OpenDefinition(file, line));
                }
            });
        });
    }

    fn toggle(&mut self, id: TypeId) {
        if !self.expanded.remove(&id) {
            self.expanded.insert(id);
        }
        self.rows = None;
    }
}

/// A menu's Go to Definition on a type; returns the file and line to open once clicked.
pub fn definition_button(ui: &mut egui::Ui, env: &EnvState, path: &str) -> Option<(PathBuf, u32)> {
    let id = env.env.find(path);
    let definition = id.and_then(|id| env.env.definition(id));
    let why_not = match id {
        Some(_) => "Built into BYOND, not defined in the code",
        None => "The loaded code has no such type",
    };
    let button = ui
        .add_enabled(definition.is_some(), egui::Button::new("Go to Definition"))
        .on_disabled_hover_text(why_not);
    let (file, line) = definition?;
    let button = button.on_hover_text(format!("{}:{line}", file.display()));
    button.clicked().then_some((file, line))
}

fn flatten(
    env: &EnvState,
    expanded: &HashSet<TypeId>,
    id: TypeId,
    depth: usize,
    rows: &mut Vec<(TypeId, usize)>,
) {
    rows.push((id, depth));
    if expanded.contains(&id) {
        for &child in env.env.children(id) {
            flatten(env, expanded, child, depth + 1, rows);
        }
    }
}

fn descendants(env: &EnvState, id: TypeId, out: &mut Vec<TypeId>) {
    out.push(id);
    for &child in env.env.children(id) {
        descendants(env, child, out);
    }
}
