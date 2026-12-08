//! The Unknown Types window: the types a map uses that the codebase doesn't have
//! (`sleepydmm_core::unknown_types`), one by one, each to remove or to replace with a type typed
//! in. It opens by itself when a map with any is loaded, and from Map > Unknown Types. Each edit
//! is an undo step; the window closes once none are left.

use eframe::egui;
use sleepydmm_core::env::Environment;
use sleepydmm_core::map::{AtomKind, atom_kind};
use sleepydmm_core::unknown_types::{UnknownType, remove_unknown, replace_unknown, unknown_types};
use sleepydmm_core::workspace::{DocId, Workspace};

use crate::env_state::file_name;
use crate::map_tab::{MapTab, MapView, edit_error};

const REPLACEMENT_WIDTH: f32 = 280.0;
const LIST_HEIGHT: f32 = 400.0;

struct Row {
    found: UnknownType,
    /// The type typed in to replace it with.
    replacement: String,
}

/// The window of one map.
pub struct UnknownTypesWindow {
    map: DocId,
    /// The map revision the rows were found at.
    revision: u64,
    rows: Vec<Row>,
}

enum Action {
    Remove(String),
    Replace(String, String),
}

impl UnknownTypesWindow {
    /// The window for `map`, if it has unknown types.
    pub fn open(
        workspace: &Workspace<MapView>,
        env: &Environment,
        map: DocId,
    ) -> Option<UnknownTypesWindow> {
        let mut window = UnknownTypesWindow {
            map,
            revision: 0,
            rows: Vec::new(),
        };
        window.refresh(workspace, env);
        (!window.rows.is_empty()).then_some(window)
    }

    pub fn map(&self) -> DocId {
        self.map
    }

    /// Finds the types again if the map changed, keeping what was typed. False if the map is
    /// closed.
    fn refresh(&mut self, workspace: &Workspace<MapView>, env: &Environment) -> bool {
        let Some(doc) = workspace.doc(self.map) else {
            return false;
        };
        if doc.revision() == self.revision && !self.rows.is_empty() {
            return true;
        }
        self.revision = doc.revision();
        let mut old = std::mem::take(&mut self.rows);
        self.rows = unknown_types(doc.map(), env)
            .into_iter()
            .map(|found| {
                let typed = old
                    .iter_mut()
                    .find(|row| row.found.path == found.path)
                    .map(|row| std::mem::take(&mut row.replacement));
                Row {
                    found,
                    replacement: typed.unwrap_or_default(),
                }
            })
            .collect();
        true
    }

    /// Shows the window. `selected_type`: the type chosen in the types panel, to replace with.
    /// Returns false once it is closed (or nothing is left to fix), and an error to report.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        workspace: &mut Workspace<MapView>,
        env: &Environment,
        selected_type: Option<&str>,
    ) -> (bool, Option<String>) {
        if !self.refresh(workspace, env) || self.rows.is_empty() {
            return (false, None);
        }
        let name = workspace
            .doc(self.map)
            .and_then(|doc| doc.path())
            .map_or_else(|| "new map".to_owned(), file_name);
        let mut open = true;
        let mut action = None;
        egui::Window::new(format!("Unknown Types: {name}"))
            .id(egui::Id::unique(("unknown types", self.map)))
            .open(&mut open)
            .collapsible(false)
            .default_width(640.0)
            .show(ctx, |ui| {
                ui.label(
                    "The map uses these types, which the codebase doesn't have. Remove their \
                     atoms, or replace them with a type that it has (they keep their vars).",
                );
                ui.separator();
                egui::ScrollArea::vertical()
                    .max_height(LIST_HEIGHT)
                    .show(ui, |ui| {
                        for row in &mut self.rows {
                            if let Some(chosen) = row_ui(ui, row, env, selected_type) {
                                action = Some(chosen);
                            }
                        }
                    });
            });
        let Some(action) = action else {
            return (open, None);
        };
        let error = self.act(workspace, env, action);
        (open, error)
    }

    fn act(
        &mut self,
        workspace: &mut Workspace<MapView>,
        env: &Environment,
        action: Action,
    ) -> Option<String> {
        // A stroke in progress in a view of the map ends first, as its own undo step.
        for view in workspace.views_of(self.map) {
            if let Some(tab) = workspace.tab_mut(view) {
                let tab = MapTab::from(tab);
                tab.view.tools.end_stroke(tab.doc);
            }
        }
        let doc = workspace.doc_mut(self.map)?;
        let (name, result) = match &action {
            Action::Remove(path) => ("Remove Unknown Type", remove_unknown(doc.map(), env, path)),
            Action::Replace(path, to) => (
                "Replace Unknown Type",
                replace_unknown(doc.map(), env, path, to),
            ),
        };
        match result {
            Ok(tx) => edit_error(doc.apply(name, tx)),
            Err(error) => Some(format!("Unknown types: {error}")),
        }
    }
}

/// One unknown type: its path and count, Remove, and the replacement box with Replace.
fn row_ui(
    ui: &mut egui::Ui,
    row: &mut Row,
    env: &Environment,
    selected_type: Option<&str>,
) -> Option<Action> {
    let mut action = None;
    let path = &row.found.path;
    ui.horizontal(|ui| {
        ui.monospace(path);
        let atoms = if row.found.count == 1 {
            "atom"
        } else {
            "atoms"
        };
        ui.weak(format!("{} {atoms}", row.found.count));
    });
    ui.horizontal(|ui| {
        let kind = atom_kind(path);
        let typed = row.replacement.trim().to_owned();
        let problem = replacement_problem(env, kind, &typed);
        let mut edit = egui::TextEdit::singleline(&mut row.replacement)
            .hint_text("type to replace it with")
            .desired_width(REPLACEMENT_WIDTH)
            .font(egui::TextStyle::Monospace);
        if problem.is_some() && !typed.is_empty() {
            edit = edit.text_color(ui.visuals().warn_fg_color);
        }
        let response = ui.add(edit);
        if let Some(problem) = problem.filter(|_| !typed.is_empty()) {
            response.on_hover_text(problem);
        }
        let usable = selected_type.filter(|t| replacement_problem(env, kind, t).is_none());
        if ui
            .add_enabled(usable.is_some(), egui::Button::new("Selected"))
            .on_hover_text("Type in the type chosen in the types panel")
            .on_disabled_hover_text(format!(
                "Choose a {} in the types panel to type it in",
                kind_name(kind)
            ))
            .clicked()
            && let Some(chosen) = usable
        {
            row.replacement = chosen.to_owned();
        }
        let typed = row.replacement.trim().to_owned();
        if ui
            .add_enabled(
                replacement_problem(env, kind, &typed).is_none(),
                egui::Button::new("Replace"),
            )
            .on_hover_text("Give its atoms the type typed in, in one undo step")
            .clicked()
        {
            action = Some(Action::Replace(path.clone(), typed));
        }
        let remove_hover = match kind {
            AtomKind::Movable => "Remove its atoms, in one undo step",
            AtomKind::Turf => "Remove its atoms, putting the default turf in their place",
            AtomKind::Area => "Remove its atoms, putting the default area in their place",
        };
        if ui.button("Remove").on_hover_text(remove_hover).clicked() {
            action = Some(Action::Remove(path.clone()));
        }
    });
    ui.add_space(4.0);
    action
}

/// Why `typed` can't replace a type of `kind`, if it can't.
fn replacement_problem(env: &Environment, kind: AtomKind, typed: &str) -> Option<String> {
    if typed.is_empty() {
        return Some("Type a type to replace it with".to_owned());
    }
    if env.find(typed).is_none() {
        return Some(format!("{typed} is not a type of the codebase"));
    }
    let typed_kind = atom_kind(typed);
    (typed_kind != kind).then(|| format!("{typed} is not a {}", kind_name(kind)))
}

fn kind_name(kind: AtomKind) -> &'static str {
    match kind {
        AtomKind::Movable => "movable (obj or mob)",
        AtomKind::Turf => "turf",
        AtomKind::Area => "area",
    }
}
