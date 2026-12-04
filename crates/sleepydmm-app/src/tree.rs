//! The environment panel: the atom type tree.
//!
//! It shows `/area`, `/turf`, `/obj` and `/mob`, each type with its icon. Typing in the filter box
//! turns it into a flat list of paths containing the text. In visibility mode each type has a
//! checkbox that hides it (and its subtypes) on the map; a partly checked box means some subtype
//! is hidden. Right click on a type: find it on the map, copy its path, or open its definition in
//! VS Code.
//!
//! Above the tree, preset filters (Area, Turf, Obj, Mob, then the codebase config's) hide or show
//! groups of types with one click.
//!
//! The tree is flattened into rows and drawn with `show_rows`, so only rows on screen are laid out.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;

use eframe::egui::{self, TextEdit};
use sleepydmm_core::env::TypeId;
use sleepydmm_core::map::is_subtype;
use sleepydmm_core::view::Visibility;

use crate::env_state::EnvState;

const ROOTS: [&str; 4] = ["/area", "/turf", "/obj", "/mob"];
/// Objs and mobs, for "Show Only This Among Objects".
const MOVABLES: [&str; 2] = ["/obj", "/mob"];

/// A preset filter: a name and the types it hides or shows.
pub struct Preset {
    pub name: String,
    pub paths: Vec<String>,
    /// Shortcut, for the tooltip.
    pub shortcut: Option<&'static str>,
}

/// The preset filters as toggle buttons. Click: hide or show (lit while not all hidden). Right
/// click: show only this, among everything or among objs and mobs.
pub fn preset_buttons(ui: &mut egui::Ui, presets: &[Preset], visibility: &mut Visibility) {
    ui.horizontal_wrapped(|ui| {
        for preset in presets {
            let on = !visibility.all_hidden(&preset.paths);
            let mut hover = format!("Hide or show {}", preset.paths.join(", "));
            if let Some(shortcut) = preset.shortcut {
                hover.push_str(&format!(" ({shortcut})"));
            }
            hover.push_str(
                "
Right click: show only these",
            );
            let button = ui.selectable_label(on, &preset.name).on_hover_text(hover);
            if button.clicked() {
                visibility.toggle_all(&preset.paths);
            }
            button.context_menu(|ui| {
                if ui.button("Show Only This").clicked() {
                    visibility.show_only(&preset.paths, &ROOTS);
                }
                let movables = preset
                    .paths
                    .iter()
                    .all(|p| MOVABLES.iter().any(|m| is_subtype(p, m)));
                if movables
                    && ui
                        .button("Show Only This Among Objects")
                        .on_hover_text("Hide other objs and mobs; turfs and areas stay as they are")
                        .clicked()
                {
                    visibility.show_only(&preset.paths, &MOVABLES);
                }
                if ui.button("Show All").clicked() {
                    visibility.clear();
                }
            });
        }
    });
}
/// Icon size and indent per depth at text scale 1.
const ICON: f32 = 16.0;
const INDENT: f32 = 14.0;
/// Width of the expand arrow's slot at text scale 1, kept empty for types without subtypes.
const ARROW: f32 = 12.0;

/// What a type's right-click menu asks the app to do.
#[derive(Debug, Clone, PartialEq)]
pub enum TreeAction {
    /// Search the map for this type.
    Find(String),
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
        // Buttons first, right to left, so the filter box takes exactly the width that is left.
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("⊟").on_hover_text("Collapse all").clicked() {
                    self.expanded.clear();
                    self.rows = None;
                }
                ui.toggle_value(&mut self.visibility_mode, "👁")
                    .on_hover_text("Visibility: check types to show on the map");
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
                        ui.add(image);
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
            let label = ui.selectable_label(is_selected, text);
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
                    self.action = Some(TreeAction::Find(path.clone()));
                }
                if ui.button("Copy Type").clicked() {
                    ui.ctx().copy_text(path.clone());
                }
                let definition = env.env.definition(id);
                let button = ui
                    .add_enabled(definition.is_some(), egui::Button::new("Go to Definition"))
                    .on_disabled_hover_text("Built into BYOND, not defined in the code");
                if let Some((file, line)) = definition {
                    let button = button.on_hover_text(format!("{}:{line}", file.display()));
                    if button.clicked() {
                        self.action = Some(TreeAction::OpenDefinition(file, line));
                    }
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

/// Opens `file` at `line` in VS Code (`code -g`), which must be on `PATH`.
pub fn open_in_vscode(file: &Path, line: u32) -> Result<(), String> {
    let mut target = file.as_os_str().to_owned();
    target.push(format!(":{line}"));
    // `code` is a batch file; Rust only finds it on PATH under its full name.
    Command::new("code.cmd")
        .arg("-g")
        .arg(target)
        .spawn()
        .map(drop)
        .map_err(|e| format!("Couldn't start VS Code (code.cmd on PATH): {e}"))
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
