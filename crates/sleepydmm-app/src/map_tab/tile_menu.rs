//! The right-click tile menu, as StrongDMM's (`pmap/tilemenu`, `pquickedit`): the tile's
//! coordinates, undo/redo, the clipboard actions, then every atom on the tile (hidden ones too)
//! with a submenu of quick edits and atom actions.
//!
//! The menu acts on the tile that was right-clicked. Its edits are core calls; quick edits that are
//! dragged change the map live and become one undo step when let go, as StrongDMM's.

use eframe::egui::{self, PopupCloseBehavior, Response, TextWrapMode};
use sleepydmm_core::map::{AtomKind, Constant, Coord3, atom_kind};
use sleepydmm_core::search::Query;
use sleepydmm_core::selection::{RoomBounds, area_of, select_area, select_room};
use sleepydmm_core::tile_edit::{
    MoveTo, int_var, move_atom, remove_atom, replace_atom, reset_atom, set_atom_var, type_default,
};
use sleepydmm_core::tools::{AtomRef, Tool, edit_atom};

use super::{EditInput, MapTab, TabOutput, TileAction, edit_error};
use crate::env_state::EnvState;

/// The widest the menu gets, in points; longer atom labels are shortened to fit.
const MENU_WIDTH: f32 = 320.0;

/// Dirs in the order StrongDMM's dir slider steps through them: a 4-dir icon uses the first four.
const DIRS: [(i32, &str); 8] = [
    (1, "N"),
    (2, "S"),
    (4, "E"),
    (8, "W"),
    (5, "NE"),
    (10, "SW"),
    (9, "NW"),
    (6, "SE"),
];

fn text_width(ui: &egui::Ui, text: &str) -> f32 {
    let font = egui::TextStyle::Button.resolve(ui.style());
    ui.painter()
        .layout_no_wrap(text.to_owned(), font, egui::Color32::WHITE)
        .size()
        .x
}

/// `name [path]`, leaving out as few of the path's middle segments as makes it fit: the root and
/// the end tell atoms apart best. The shortest form is returned even if it doesn't fit.
fn elide_label(name: &str, path: &str, fits: impl Fn(&str) -> bool) -> String {
    let mut label = format!("{name} [{path}]");
    let segments: Vec<&str> = path.split('/').skip(1).collect();
    // `kept` is how many segments stay after the root.
    for kept in (1..segments.len().saturating_sub(1)).rev() {
        if fits(&label) {
            break;
        }
        let tail = segments[segments.len() - kept..].join("/");
        label = format!("{name} [/{}/…/{tail}]", segments[0]);
    }
    label
}

impl MapTab<'_> {
    /// Shows the menu of `menu_tile` while it is open.
    pub(super) fn tile_menu(
        &mut self,
        response: &Response,
        env: &mut EnvState,
        edit: &EditInput,
    ) -> TabOutput {
        let mut output = TabOutput::default();
        let shown = egui::Popup::context_menu(response)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| self.menu_contents(ui, env, edit, &mut output));
        if shown.is_none() {
            self.view.menu_tile = None;
        }
        output
    }

    fn menu_contents(
        &mut self,
        ui: &mut egui::Ui,
        env: &mut EnvState,
        edit: &EditInput,
        output: &mut TabOutput,
    ) {
        let Some(coord) = self.view.menu_tile else {
            return;
        };
        let Some(tile) = self.doc.map().grid().get(coord) else {
            ui.close();
            return;
        };
        let count = tile.prefabs.len();
        ui.set_max_width(MENU_WIDTH);
        ui.add_enabled(
            false,
            egui::Button::new(format!("X:{:03} Y:{:03} Z:{}", coord.x, coord.y, coord.z)),
        );
        ui.separator();
        if ui
            .add_enabled(
                self.doc.can_undo(),
                egui::Button::new("Undo").shortcut_text("Ctrl+Z"),
            )
            .clicked()
        {
            self.undo();
            ui.close();
        }
        if ui
            .add_enabled(
                self.doc.can_redo(),
                egui::Button::new("Redo").shortcut_text("Ctrl+Shift+Z"),
            )
            .clicked()
        {
            self.redo();
            ui.close();
        }
        ui.separator();
        let actions = [
            ("Copy", "Ctrl+C", TileAction::Copy, true),
            (
                "Paste",
                "Ctrl+V",
                TileAction::Paste,
                edit.clipboard.is_some(),
            ),
            ("Cut", "Ctrl+X", TileAction::Cut, true),
            ("Delete", "Delete", TileAction::Delete, true),
        ];
        for (label, shortcut, action, enabled) in actions {
            if ui
                .add_enabled(enabled, egui::Button::new(label).shortcut_text(shortcut))
                .clicked()
            {
                output.merge(self.tile_action(action, Some(coord), edit, env));
                ui.close();
            }
        }
        ui.separator();
        self.select_menus(ui, env, coord, output);
        self.focus_buttons(ui);
        ui.separator();
        let icon_size = ui.text_style_height(&egui::TextStyle::Button);
        for index in 0..count {
            let Some(atom) = AtomRef::at(self.doc.map(), coord, index) else {
                break;
            };
            let name = env
                .env
                .instance_var(&atom.prefab, "name")
                .constant()
                .and_then(Constant::as_str)
                .map(str::to_owned)
                .unwrap_or_default();
            let full = format!("{name} [{}]", atom.prefab.path);
            // What is left beside the button's padding, icon and submenu arrow.
            let spacing = ui.spacing();
            let room = MENU_WIDTH
                - 2.0 * spacing.button_padding.x
                - 2.0 * (icon_size + spacing.icon_spacing);
            let label = elide_label(&name, &atom.prefab.path, |text| {
                text_width(ui, text) <= room
            });
            let shortened = label != full;
            let look = env.looks.look(&env.env, &atom.prefab);
            let icon = env.icon_of(ui.ctx(), look, icon_size);
            let submenu = |ui: &mut egui::Ui| self.atom_menu(ui, env, edit, &atom, output);
            // A name too long even beside the shortest path is cut off at the end.
            let response = ui
                .scope(|ui| {
                    ui.style_mut().wrap_mode = Some(TextWrapMode::Truncate);
                    match icon {
                        Some(icon) => ui.menu_image_text_button(icon, label, submenu).response,
                        None => ui.menu_button(label, submenu).response,
                    }
                })
                .inner;
            if shortened {
                response.on_hover_text(full);
            }
        }
    }

    /// Select Room and Select Area, each without or with the walls around.
    fn select_menus(
        &mut self,
        ui: &mut egui::Ui,
        env: &EnvState,
        coord: Coord3,
        output: &mut TabOutput,
    ) {
        let bounds = env
            .config
            .as_ref()
            .map(|config| RoomBounds::new(&config.select_room))
            .unwrap_or_default();
        let prefabs = self
            .doc
            .map()
            .grid()
            .get(coord)
            .map_or(&[][..], |t| &t.prefabs);
        let entries = [
            (
                "Select Room",
                !bounds.bounds_tile(prefabs),
                "The tiles reached from here without crossing a wall or door",
                "This tile bounds a room",
            ),
            (
                "Select Area",
                area_of(prefabs).is_some(),
                "The tiles of this tile's area reached from here",
                "This tile has no area",
            ),
        ];
        for (label, enabled, help, disabled_help) in entries {
            if !enabled {
                ui.add_enabled(false, egui::Button::new(label))
                    .on_disabled_hover_text(disabled_help);
                continue;
            }
            let mut chosen = None;
            ui.menu_button(label, |ui| {
                if ui.button("Without Walls").on_hover_text(help).clicked() {
                    chosen = Some(false);
                }
                if ui
                    .button("With Walls")
                    .on_hover_text("Also the ring of tiles around it, whatever is on them")
                    .clicked()
                {
                    chosen = Some(true);
                }
            });
            if let Some(walls) = chosen {
                let map = self.doc.map();
                let mut selection = if label == "Select Room" {
                    select_room(map, coord, &bounds)
                } else {
                    select_area(map, coord)
                };
                if walls {
                    selection = selection.with_ring(map.size());
                }
                self.view.tools.select(self.doc, selection);
                output.tool = Some(Tool::Select);
                ui.close();
            }
        }
    }

    /// Focus on Selection and Clear Focus (also in the View menu).
    pub(crate) fn focus_buttons(&mut self, ui: &mut egui::Ui) {
        if ui
            .add_enabled(
                !self.view.tools.selection().is_empty(),
                egui::Button::new("Focus on Selection"),
            )
            .on_hover_text("Dim everything outside the selected tiles; the focus stays on them")
            .clicked()
        {
            self.focus_on_selection();
            ui.close();
        }
        if ui
            .add_enabled(self.has_focus(), egui::Button::new("Clear Focus"))
            .on_hover_text("Stop dimming what is outside the focus")
            .clicked()
        {
            self.clear_focus();
            ui.close();
        }
    }

    /// The submenu of one atom.
    fn atom_menu(
        &mut self,
        ui: &mut egui::Ui,
        env: &mut EnvState,
        edit: &EditInput,
        atom: &AtomRef,
        output: &mut TabOutput,
    ) {
        let movable = atom_kind(&atom.prefab.path) == AtomKind::Movable;
        let mut error = None;
        ui.add_enabled_ui(movable, |ui| {
            for (label, var) in [("Nudge X", "pixel_x"), ("Nudge Y", "pixel_y")] {
                let mut value = int_var(Some(&env.env), &atom.prefab, var);
                let response = ui
                    .horizontal(|ui| {
                        let response = ui.add(egui::DragValue::new(&mut value));
                        ui.label(label);
                        response
                    })
                    .inner;
                error = error
                    .take()
                    .or(self.quick_edit(&response, env, atom, label, var, value));
            }
        });
        error = error.or(self.dir_field(ui, env, atom));
        ui.separator();

        let edit_with = |this: &mut MapTab, name: &str, f: &dyn Fn(&[_], usize) -> Vec<_>| {
            let result = edit_atom(this.doc, atom, name, false, f);
            edit_error(result)
        };
        if movable {
            let moves = [
                ("Move to Top", MoveTo::Top),
                ("Move Up", MoveTo::Up),
                ("Move Down", MoveTo::Down),
                ("Move to Bottom", MoveTo::Bottom),
            ];
            for (name, to) in moves {
                if ui.button(name).clicked() {
                    error = error.or(edit_with(self, name, &|p, i| move_atom(p, i, to)));
                    ui.close();
                }
            }
            ui.separator();
        }
        if ui
            .button("Select")
            .on_hover_text("Pick this atom")
            .clicked()
        {
            output.picked = Some(atom.clone());
            ui.close();
        }
        if ui
            .button("Search by Type")
            .on_hover_text("Find every atom of this type on the map")
            .clicked()
        {
            output.search = Some(Query::of_type(atom.prefab.path.clone()));
            ui.close();
        }
        if ui
            .button("Search by Prefab")
            .on_hover_text("Find every copy of this prefab on the map")
            .clicked()
        {
            output.search = Some(Query::Prefab(atom.prefab.clone()));
            ui.close();
        }
        if ui
            .button("Replace Base Type...")
            .on_hover_text("Move atoms of this type, or a parent of it, to another type's subpaths")
            .clicked()
        {
            output.replace_base = Some(atom.prefab.path.clone());
            ui.close();
        }
        let defaults = &env.defaults;
        if ui.button("Delete").clicked() {
            error = error.or(edit_with(self, "Delete Instance", &|p, i| {
                remove_atom(p, i, defaults)
            }));
            ui.close();
        }
        if ui
            .add_enabled(edit.prefab.is_some(), egui::Button::new("Replace"))
            .on_hover_text("Replace with the selected prefab")
            .clicked()
            && let Some(prefab) = edit.prefab
        {
            error = error.or(edit_with(self, "Replace Instance", &|p, i| {
                replace_atom(p, i, prefab, defaults)
            }));
            ui.close();
        }
        if ui
            .button("Reset to Default")
            .on_hover_text("Remove every var set on this atom")
            .clicked()
        {
            error = error.or(edit_with(self, "Reset Instance", &reset_atom));
            ui.close();
        }
        output.error = output.error.take().or(error);
    }

    /// The dir slider: steps through the dirs the atom's icon state has.
    fn dir_field(
        &mut self,
        ui: &mut egui::Ui,
        env: &mut EnvState,
        atom: &AtomRef,
    ) -> Option<String> {
        let vars = env.env.render_vars(&atom.prefab);
        let count = vars
            .icon
            .as_deref()
            .and_then(|icon| {
                env.looks
                    .sprites_mut()
                    .icons()
                    .state_dirs(icon, &vars.icon_state)
            })
            .unwrap_or(1) as usize;
        let dir = int_var(Some(&env.env), &atom.prefab, "dir");
        let mut step = DIRS.iter().position(|&(d, _)| d == dir).unwrap_or(1) + 1;
        let response = ui.add_enabled(
            count > 1,
            egui::Slider::new(&mut step, 1..=count.max(1))
                .text("Dir")
                .custom_formatter(|v, _| {
                    let (dir, name) = DIRS[(v as usize).clamp(1, 8) - 1];
                    format!("{name} ({dir})")
                }),
        );
        let new_dir = DIRS[step.clamp(1, 8) - 1].0;
        self.quick_edit(&response, env, atom, "Dir", "dir", new_dir)
    }

    /// Applies a quick-edit field's change: live while it is dragged, one undo step otherwise.
    /// A value equal to the type's default removes the var.
    fn quick_edit(
        &mut self,
        response: &Response,
        env: &EnvState,
        atom: &AtomRef,
        label: &str,
        var: &str,
        value: i32,
    ) -> Option<String> {
        if response.dragged() {
            self.view.quick_drag = true;
        }
        let mut error = None;
        if response.changed() {
            let default = type_default(&env.env, &atom.prefab, var);
            let name = format!("Quick Edit: {label}");
            let result = edit_atom(self.doc, atom, &name, response.dragged(), |p, i| {
                set_atom_var(p, i, var, Constant::Float(value as f32), default.as_ref())
            });
            error = edit_error(result);
        }
        if response.drag_stopped() {
            self.doc.commit();
        }
        error
    }
}

#[cfg(test)]
mod tests {
    use super::elide_label;

    fn elide(path: &str, max: usize) -> String {
        elide_label("cup", path, |text| text.chars().count() <= max)
    }

    #[test]
    fn short_labels_are_kept() {
        assert_eq!(elide("/obj/item/cup", 40), "cup [/obj/item/cup]");
    }

    #[test]
    fn long_paths_lose_their_middle() {
        let path = "/obj/item/drinks/glass/coffeecup/green/dark";
        assert_eq!(elide(path, 36), "cup [/obj/…/coffeecup/green/dark]");
        assert_eq!(elide(path, 5), "cup [/obj/…/dark]");
    }

    #[test]
    fn paths_with_no_middle_are_kept() {
        assert_eq!(elide("/obj/item", 5), "cup [/obj/item]");
    }
}
