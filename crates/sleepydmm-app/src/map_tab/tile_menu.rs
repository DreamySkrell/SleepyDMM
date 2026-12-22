//! The right-click tile menu, as StrongDMM's (`pmap/tilemenu`, `pquickedit`): the tile's
//! coordinates, undo/redo, the clipboard actions, then every atom on the tile (hidden ones too)
//! with a submenu of quick edits and atom actions. Objs and mobs are listed topmost first, each
//! row with buttons that move it up and down.
//!
//! The menu acts on the tile that was right-clicked. Its edits are core calls; quick edits that are
//! dragged change the map live and become one undo step when let go, as StrongDMM's.

use eframe::egui::containers::menu::{MenuState, SubMenu, SubMenuButton};
use eframe::egui::{self, Atom, PopupCloseBehavior, Response, Sense};
use sleepydmm_core::map::{AtomKind, Constant, Coord3, atom_kind};
use sleepydmm_core::search::Query;
use sleepydmm_core::selection::{RoomBounds, area_of, select_area, select_room};
use sleepydmm_core::tile_edit::{
    MoveTo, can_move, int_var, menu_order, move_atom, remove_atom, replace_atom, reset_atom,
    set_atom_var, type_default,
};
use sleepydmm_core::tools::{AtomRef, Tool, edit_atom};

use super::{
    EditInput, ManipShown, MapTab, ORIENT_HELP, ORIENTATIONS, TabOutput, TileAction, edit_error,
};
use crate::connect::Connect;
use crate::decals;
use crate::env_state::EnvState;
use crate::tree::definition_button;

/// The widest the menu gets, in points; longer atom labels are shortened to fit.
const MENU_WIDTH: f32 = 320.0;

/// The width of a row's move up and move down buttons, in points.
const MOVE_WIDTH: f32 = 18.0;

/// The move buttons of an obj or mob row, left to right.
const ROW_MOVES: [(MoveTo, &str, &str, &str); 2] = [
    (
        MoveTo::Up,
        "⏶",
        "Move Up",
        "Move up: drawn over the atom above",
    ),
    (
        MoveTo::Down,
        "⏷",
        "Move Down",
        "Move down: drawn under the atom below",
    ),
];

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

/// A row of the tile menu that opens a submenu. With `moves` (whether the atom can move up and
/// down) it has the [`ROW_MOVES`] buttons left of the arrow; also returns the one clicked.
fn atom_row(
    ui: &mut egui::Ui,
    icon: Option<egui::Image<'_>>,
    label: String,
    moves: Option<[bool; 2]>,
    submenu: impl FnOnce(&mut egui::Ui),
) -> (Response, Option<MoveTo>) {
    // `SubMenuButton` doesn't say where its atoms went, so this does what it does around a button
    // that does.
    let id = ui.next_auto_id();
    let open = MenuState::from_ui(ui, |state, _| {
        state.open_item == Some(SubMenu::id_from_widget_id(id))
    });
    let button = match icon {
        Some(icon) => egui::Button::image_and_text(icon, label),
        None => egui::Button::new(label),
    };
    let slots = ROW_MOVES.map(|(_, _, name, _)| egui::IdSalt::new(("tile menu", name)));
    let mut right = egui::Atoms::default();
    if moves.is_some() {
        let size = egui::vec2(MOVE_WIDTH, ui.spacing().icon_width);
        for slot in slots {
            right.push_right(Atom::custom(slot, size));
        }
    }
    right.push_right(SubMenuButton::arrow_atom(None));
    let inactive = ui.style().visuals.widgets.inactive;
    if open {
        ui.style_mut().visuals.widgets.inactive = ui.style().visuals.widgets.open;
    }
    let shown = button.right_text(right).truncate().atom_ui(ui);
    ui.style_mut().visuals.widgets.inactive = inactive;
    SubMenu::new().show(ui, &shown.response, submenu);

    let mut clicked = None;
    if let Some(enabled) = moves {
        for (((to, arrow, _, help), slot), enabled) in ROW_MOVES.into_iter().zip(slots).zip(enabled)
        {
            let Some(rect) = shown.rect(slot) else {
                continue;
            };
            let rect = egui::Rect::from_x_y_ranges(rect.x_range(), shown.response.rect.y_range());
            // Added after the row's button, so on top of it: a click here doesn't reach the row.
            let sense = if enabled {
                Sense::click()
            } else {
                Sense::hover()
            };
            let button = ui.interact(rect, shown.response.id.with(arrow), sense);
            let color = if enabled {
                let visuals = ui.style().interact(&button);
                if button.hovered() {
                    ui.painter()
                        .rect_filled(rect, visuals.corner_radius, visuals.weak_bg_fill);
                }
                visuals.text_color()
            } else {
                ui.visuals().weak_text_color().gamma_multiply(0.5)
            };
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                arrow,
                egui::TextStyle::Button.resolve(ui.style()),
                color,
            );
            if button.on_hover_text(help).clicked() {
                clicked = Some(to);
            }
        }
    }
    (shown.response, clicked)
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
        if let Some(manip) = &edit.manip {
            manip_menu(ui, manip, coord, output);
            return;
        }
        let Some(tile) = self.doc.map().grid().get(coord) else {
            ui.close();
            return;
        };
        let order = menu_order(&tile.prefabs);
        ui.set_max_width(MENU_WIDTH);
        ui.add_enabled(
            false,
            egui::Button::new(format!("X:{:03} Y:{:03} Z:{}", coord.x, coord.y, coord.z)),
        );
        if ui
            .button("Inspect")
            .on_hover_text("Show this tile in the tile inspector, beside Prefabs and Search")
            .clicked()
        {
            output.inspect = Some(coord);
            ui.close();
        }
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
            ("Copy", "Ctrl+C", TileAction::Copy),
            ("Paste", "Ctrl+V", TileAction::Paste),
            ("Cut", "Ctrl+X", TileAction::Cut),
            ("Delete", "Delete", TileAction::Delete),
        ];
        for (label, shortcut, action) in actions {
            if ui
                .add(egui::Button::new(label).shortcut_text(shortcut))
                .clicked()
            {
                if action == TileAction::Paste {
                    // The app looks at the system clipboard first.
                    output.paste = Some(coord);
                } else {
                    output.merge(self.tile_action(action, Some(coord), edit, env));
                }
                ui.close();
            }
        }
        ui.menu_button("Rotate or Flip", |ui| {
            for (orientation, shortcut) in ORIENTATIONS {
                let button = egui::Button::new(orientation.name()).shortcut_text(shortcut);
                if ui.add(button).on_hover_text(ORIENT_HELP).clicked() {
                    let action = TileAction::Orient(orientation);
                    output.merge(self.tile_action(action, Some(coord), edit, env));
                    ui.close();
                }
            }
        });
        ui.separator();
        self.select_menus(ui, env, coord, output);
        self.focus_buttons(ui, Some(coord));
        ui.separator();
        self.connect_buttons(ui, env, coord, output);
        ui.separator();
        let icon_size = ui.text_style_height(&egui::TextStyle::Button);
        // Made after the rows are drawn, so they all show the tile as it was.
        let mut moved = None;
        for index in order {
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
            let moves = (atom_kind(&atom.prefab.path) == AtomKind::Movable).then(|| {
                let tile = self.doc.map().grid().get(coord);
                let prefabs = tile.map_or(&[][..], |t| &t.prefabs);
                ROW_MOVES.map(|(to, ..)| can_move(prefabs, index, to))
            });
            // What is left beside the button's padding, icon, submenu arrow and move buttons.
            let spacing = ui.spacing();
            let mut room = MENU_WIDTH
                - 2.0 * spacing.button_padding.x
                - 2.0 * (icon_size + spacing.icon_spacing);
            if moves.is_some() {
                room -= 2.0 * (MOVE_WIDTH + spacing.icon_spacing);
            }
            let label = elide_label(&name, &atom.prefab.path, |text| {
                text_width(ui, text) <= room
            });
            let shortened = label != full;
            let look = env.looks.look(&env.env, &atom.prefab);
            let icon = env.icon_of(ui.ctx(), look, icon_size);
            let submenu = |ui: &mut egui::Ui| self.atom_menu(ui, env, edit, &atom, output);
            // A name too long even beside the shortest path is cut off at the end.
            let (response, clicked) = atom_row(ui, icon, label, moves, submenu);
            if shortened {
                response.on_hover_text(full);
            }
            if let Some(to) = clicked {
                moved = Some((atom, to));
            }
        }
        if let Some((atom, to)) = moved {
            let name = ROW_MOVES.iter().find(|m| m.0 == to).map_or("Move", |m| m.2);
            let result = edit_atom(self.doc, &atom, name, false, |p, i| move_atom(p, i, to));
            output.error = output.error.take().or(edit_error(result));
            ui.ctx().request_repaint();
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

    /// The auto-tools on the selection, when the menu's tile is in it.
    fn connect_buttons(
        &mut self,
        ui: &mut egui::Ui,
        env: &EnvState,
        coord: Coord3,
        output: &mut TabOutput,
    ) {
        for tool in Connect::ALL {
            let enabled = self.can_act_on_selection(Some(coord)) && tool.is_configured(env);
            let label = format!("{} Selection...", tool.name());
            if ui
                .add_enabled(enabled, egui::Button::new(label))
                .on_hover_text(tool.help())
                .on_disabled_hover_text(if tool.is_configured(env) {
                    "Right-click inside a selection of several tiles"
                } else {
                    "This codebase has no config for it"
                })
                .clicked()
            {
                output.connect = Some(tool);
                ui.close();
            }
        }
        let configured = decals::is_configured(env);
        let enabled = self.can_act_on_selection(Some(coord)) && configured;
        if ui
            .add_enabled(enabled, egui::Button::new("Autodecals Selection..."))
            .on_hover_text(decals::HELP)
            .on_disabled_hover_text(if configured {
                "Right-click inside a selection of several tiles"
            } else {
                "This codebase has no config for it"
            })
            .clicked()
        {
            output.autodecals = true;
            ui.close();
        }
    }

    /// Focus on Selection and Clear Focus (also in the View menu). `at` is the tile menu's tile.
    pub(crate) fn focus_buttons(&mut self, ui: &mut egui::Ui, at: Option<Coord3>) {
        if ui
            .add_enabled(
                self.can_act_on_selection(at),
                egui::Button::new("Focus on Selection"),
            )
            .on_hover_text(
                "Dim everything outside the selected tiles and keep the tools to them; the focus \
                 stays on them",
            )
            .on_disabled_hover_text("Needs a selection of several tiles")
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
        if let Some(definition) = definition_button(ui, env, &atom.prefab.path) {
            output.definition = Some(definition);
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
            .on_disabled_hover_text("Select a type that can be placed first")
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
        let count = env.dir_count(&atom.prefab) as usize;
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

/// The tile menu while a mapmanip preview is shown: the map can't be edited, and what is drawn
/// is not the map's own atoms.
fn manip_menu(ui: &mut egui::Ui, manip: &ManipShown, coord: Coord3, output: &mut TabOutput) {
    ui.set_max_width(MENU_WIDTH);
    ui.add_enabled(
        false,
        egui::Button::new(format!("X:{:03} Y:{:03} Z:{}", coord.x, coord.y, coord.z)),
    );
    if let Some(index) = manip.region_at(coord) {
        let label = &manip.regions[index].2;
        if ui
            .button(format!("Edit Source ({label})"))
            .on_hover_text("Open the submaps file this submap came from, and show it there")
            .clicked()
        {
            output.manip_source = Some(index);
            ui.close();
        }
    }
    if ui
        .button("Stop Mapmanip Preview")
        .on_hover_text("Stop the preview, to edit the map again")
        .clicked()
    {
        output.stop_manip = true;
        ui.close();
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::{self, Event, PointerButton, Pos2, Rect};
    use sleepydmm_core::tile_edit::MoveTo;

    use super::{atom_row, elide_label};

    /// What one frame of a menu with a single movable row (it can only move up) showed.
    #[derive(Default)]
    struct Frame {
        row: Option<egui::Response>,
        clicked: Option<MoveTo>,
        submenu: bool,
        closing: bool,
    }

    fn frame(ctx: &egui::Context, events: Vec<Event>) -> Frame {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0))),
            events,
            ..Default::default()
        };
        let mut out = Frame::default();
        let output = ctx.run_ui(input, |ui| {
            let anchor = ui.button("anchor");
            let shown = egui::Popup::menu(&anchor)
                .open(true)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| {
                    ui.set_min_width(200.0);
                    let mut submenu = false;
                    let (row, clicked) =
                        atom_row(ui, None, "cup".into(), Some([true, false]), |ui| {
                            submenu = true;
                            ui.label("inside");
                        });
                    (row, clicked, submenu)
                });
            if let Some(shown) = shown {
                out.closing = shown.response.should_close();
                let (row, clicked, submenu) = shown.inner;
                (out.row, out.clicked, out.submenu) = (Some(row), clicked, submenu);
            }
        });
        output.drop_without_applying_deltas();
        out
    }

    fn click(ctx: &egui::Context, pos: Pos2) -> Frame {
        let button = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        frame(ctx, vec![Event::PointerMoved(pos)]);
        frame(ctx, vec![button(true)]);
        frame(ctx, vec![button(false)])
    }

    #[test]
    fn move_buttons_click_without_closing_the_menu() {
        let ctx = egui::Context::default();
        frame(&ctx, vec![]);
        let row = frame(&ctx, vec![]).row.expect("the menu is shown");
        let button = |arrow: &str| {
            let response = ctx.read_response(row.id.with(arrow));
            response.expect("the row has the button").rect
        };
        let (up, down) = (button("⏶"), button("⏷"));
        assert!(row.rect.contains_rect(up) && row.rect.contains_rect(down));
        assert!(up.right() <= down.left());

        let after = click(&ctx, up.center());
        assert_eq!(after.clicked, Some(MoveTo::Up));
        assert!(!after.closing);
        // The atom can't move down.
        let after = click(&ctx, down.center());
        assert_eq!(after.clicked, None);
        assert!(!after.closing);
        // The rest of the row opens the submenu.
        let after = click(&ctx, row.rect.left_center() + egui::vec2(10.0, 0.0));
        assert_eq!(after.clicked, None);
        assert!(after.submenu);
    }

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
