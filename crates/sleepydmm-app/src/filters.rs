//! The filters panel, below the environment tree: preset filters that hide or show groups of
//! types with one click. First Areas, Turfs, Objects and Mobs, then the codebase config's
//! (`[[filters]]`), listed as plain clickable text: an eye and normal text while their types
//! show, greyed out while they are hidden.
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
const TURFS: [&str; 1] = ["/turf"];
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
    // One clickable line of plain text, with a background only under the mouse: an eye in a
    // slot of its own (so names line up), then the name, greyed out while hidden.
    let height = ui.spacing().interact_size.y;
    let (rect, label) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), height),
        egui::Sense::click(),
    );
    let label = label.on_hover_text(hover);
    if ui.is_rect_visible(rect) {
        let visuals = ui.style().interact(&label);
        if label.hovered() {
            ui.painter()
                .rect_filled(rect, visuals.corner_radius, visuals.weak_bg_fill);
        }
        let color = if on {
            visuals.text_color()
        } else {
            ui.visuals().weak_text_color()
        };
        let font = egui::TextStyle::Body.resolve(ui.style());
        let left = rect.left() + ui.spacing().button_padding.x;
        if on {
            ui.painter().text(
                egui::pos2(left, rect.center().y),
                egui::Align2::LEFT_CENTER,
                "👁",
                font.clone(),
                color,
            );
        }
        ui.painter().text(
            egui::pos2(left + font.size * 1.5, rect.center().y),
            egui::Align2::LEFT_CENTER,
            &preset.name,
            font,
            color,
        );
    }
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
                .on_hover_text("Hide other objs and mobs, and show turfs; areas stay as they are")
                .clicked()
        {
            visibility.show_only(&preset.paths, &MOVABLES);
            // What the objects stand on, for context; as a click on Turfs would.
            if visibility.all_hidden(&TURFS) {
                visibility.toggle_all(&TURFS);
            }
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
