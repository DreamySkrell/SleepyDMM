//! The filters panel, below the environment tree: preset filters that hide or show groups of
//! types with one click. First Areas, Turfs, Objects and Mobs, then the codebase config's
//! (`[[filters]]`), listed as plain clickable text, lit while their types show.
//!
//! Right click: show only this (among everything, or among objs and mobs), Show All (areas stay
//! hidden: they are usually placed last) or Show All (incl. Areas).

use eframe::egui;
use sleepydmm_core::map::is_subtype;
use sleepydmm_core::view::Visibility;

/// Every type the map shows.
const ROOTS: [&str; 4] = ["/area", "/turf", "/obj", "/mob"];
/// Objs and mobs, for "Show Only This Among Objects".
const MOVABLES: [&str; 2] = ["/obj", "/mob"];
/// What "Show All" keeps hidden.
pub const HIDDEN_BY_DEFAULT: [&str; 1] = ["/area"];

/// A preset filter: a name and the types it hides or shows.
pub struct Preset {
    pub name: String,
    pub paths: Vec<String>,
    /// Shortcut, for the tooltip.
    pub shortcut: Option<&'static str>,
}

/// The panel: `main` (Areas, Turfs, Objects, Mobs), a line, then `extra` (the config's).
pub fn show(ui: &mut egui::Ui, main: &[Preset], extra: &[Preset], visibility: &mut Visibility) {
    ui.strong("Filters");
    ui.separator();
    egui::ScrollArea::vertical()
        .id_salt("filters")
        .auto_shrink(false)
        .show(ui, |ui| {
            for preset in main {
                row(ui, preset, visibility);
            }
            if !extra.is_empty() {
                ui.separator();
            }
            for preset in extra {
                row(ui, preset, visibility);
            }
        });
}

fn row(ui: &mut egui::Ui, preset: &Preset, visibility: &mut Visibility) {
    let on = !visibility.all_hidden(&preset.paths);
    let mut hover = format!("Hide or show {}", preset.paths.join(", "));
    if let Some(shortcut) = preset.shortcut {
        hover.push_str(&format!(" ({shortcut})"));
    }
    hover.push_str("\nRight click: show only these");
    let label = ui.selectable_label(on, &preset.name).on_hover_text(hover);
    if label.clicked() {
        visibility.toggle_all(&preset.paths);
    }
    label.context_menu(|ui| {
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
        ui.separator();
        show_all_buttons(ui, visibility);
    });
}

/// "Show All" (but areas) and "Show All (incl. Areas)", for menus.
pub fn show_all_buttons(ui: &mut egui::Ui, visibility: &mut Visibility) {
    if ui
        .button("Show All")
        .on_hover_text("Show everything but areas")
        .clicked()
    {
        visibility.show_all_except(&HIDDEN_BY_DEFAULT);
    }
    if ui.button("Show All (incl. Areas)").clicked() {
        visibility.clear();
    }
}
