//! The tile inspector, a tab beside Prefabs and Search: one tile (chosen with Inspect in the tile
//! menu) with every atom on it, as the tile menu orders them, and the vars set on each. Vars can
//! be typed in and reset, objs and mobs moved up and down, and a click on an atom selects it for
//! the variables panel, where other vars can be set.

use std::collections::HashMap;

use eframe::egui::{self, Color32, Key, RichText};
use sleepydmm_core::inspect::{VarRow, instance_vars};
use sleepydmm_core::map::{AtomKind, Constant, Coord3, atom_kind};
use sleepydmm_core::tile_edit::{MoveTo, can_move, menu_order, move_atom};
use sleepydmm_core::tools::{AtomRef, edit_atom};
use sleepydmm_core::var_edit::{VarChange, change_var, edit_instance, parse_var_text};
use sleepydmm_core::var_input::{VarInput, text_of, text_value, var_input};
use sleepydmm_core::view::Visibility;
use sleepydmm_core::workspace::{DocId, Workspace};

use crate::access_view::{self, AccessEdit};
use crate::env_state::{EnvState, file_name};
use crate::map_tab::{MapTab, MapView, TabOutput, edit_error};

/// Names of vars that differ from their type's value, as the variables panel's.
const MODIFIED: Color32 = Color32::from_rgb(110, 220, 110);

/// One atom of the tile, as listed.
struct AtomEntry {
    atom: AtomRef,
    name: String,
    vars: Vec<VarRow>,
    /// Whether it can move up and down; `None` for turfs and areas.
    moves: Option<[bool; 2]>,
}

/// What was done in the inspector this frame.
enum Action {
    Pick(AtomRef),
    Move(AtomRef, MoveTo),
    Change(AtomRef, String, VarChange),
}

#[derive(Default)]
pub struct TileInspector {
    /// The tile inspected, and the map it is on.
    tile: Option<(DocId, Coord3)>,
    /// The atoms listed, and the map revision they were read at.
    entries: Option<(u64, Vec<AtomEntry>)>,
    /// The var being typed (atom index, var name) and the text so far.
    editing: Option<((usize, String), String)>,
    /// Why the last typed value wasn't taken.
    error: Option<String>,
    /// The text of each access list's search box, by atom index and var.
    access_search: HashMap<(usize, String), String>,
}

impl TileInspector {
    /// Inspects the tile at `coord` of the map `map`.
    pub fn inspect(&mut self, map: DocId, coord: Coord3) {
        *self = TileInspector {
            tile: Some((map, coord)),
            ..TileInspector::default()
        };
    }

    /// Forgets the tile (another environment was loaded).
    pub fn reset(&mut self) {
        *self = TileInspector::default();
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        env: &mut EnvState,
        workspace: &mut Workspace<MapView>,
        visibility: &Visibility,
        scale: f32,
    ) -> TabOutput {
        let mut output = TabOutput::default();
        let Some((map, coord)) = self.tile else {
            ui.weak("Right-click a tile and choose Inspect.");
            return output;
        };
        let Some(doc) = workspace.doc(map) else {
            ui.weak("The inspected map was closed.");
            self.tile = None;
            return output;
        };
        let Some(tile) = doc.map().grid().get(coord) else {
            ui.weak("The inspected tile is no longer on the map.");
            return output;
        };
        let revision = doc.revision();
        if self.entries.as_ref().is_none_or(|(r, _)| *r != revision) {
            let prefabs = &tile.prefabs;
            let entries = menu_order(prefabs)
                .into_iter()
                .filter_map(|index| {
                    let atom = AtomRef::at(doc.map(), coord, index)?;
                    let name = (env.env.instance_var(&atom.prefab, "name").constant())
                        .and_then(Constant::as_str)
                        .map(str::to_owned)
                        .unwrap_or_default();
                    let vars = instance_vars(&env.env, &atom.prefab);
                    let moves = (atom_kind(&atom.prefab.path) == AtomKind::Movable)
                        .then(|| [MoveTo::Up, MoveTo::Down].map(|to| can_move(prefabs, index, to)));
                    Some(AtomEntry {
                        atom,
                        name,
                        vars,
                        moves,
                    })
                })
                .collect();
            self.entries = Some((revision, entries));
        }
        let file = doc.path().map_or("untitled".to_owned(), file_name);

        let mut action = None;
        ui.horizontal(|ui| {
            ui.monospace(format!("X:{:03} Y:{:03} Z:{}", coord.x, coord.y, coord.z));
            ui.weak(file);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .button("Find")
                    .on_hover_text("Show the tile on the map")
                    .clicked()
                    && let Some(view) = workspace.views_of(map).first().copied()
                    && let Some(tab) = workspace.tab_mut(view)
                {
                    MapTab::from(tab).focus(coord);
                }
            });
        });
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        ui.separator();
        let escape = ui.input(|i| i.key_pressed(Key::Escape));
        let icon_size = 32.0 * scale.max(0.5);
        // Taken out while shown, so the var rows can change the rest of `self`.
        let shown = self.entries.take();
        let entries = shown.as_ref().map_or(&[][..], |(_, e)| e);
        egui::ScrollArea::vertical()
            .id_salt("tile inspector")
            .auto_shrink(false)
            .show(ui, |ui| {
                for entry in entries {
                    let atom = &entry.atom;
                    let hidden = visibility.is_hidden(&atom.prefab.path);
                    ui.horizontal(|ui| {
                        let look = env.looks.look(&env.env, &atom.prefab);
                        match env.icon_of(ui.ctx(), look, icon_size) {
                            Some(icon) => ui.add(icon),
                            None => {
                                ui.allocate_exact_size(
                                    egui::vec2(icon_size, icon_size),
                                    egui::Sense::hover(),
                                )
                                .1
                            }
                        };
                        ui.vertical(|ui| {
                            let mut name = RichText::new(if entry.name.is_empty() {
                                "(no name)"
                            } else {
                                &entry.name
                            });
                            let mut path = RichText::new(&atom.prefab.path).monospace().small();
                            if hidden {
                                name = name.weak();
                                path = path.weak();
                            } else {
                                name = name.strong();
                            }
                            let clicked = ui
                                .add(egui::Label::new(name).sense(egui::Sense::click()))
                                .on_hover_text("Select it for the variables panel")
                                .clicked();
                            let clicked = clicked
                                | ui.add(egui::Label::new(path).sense(egui::Sense::click()))
                                    .on_hover_text(if hidden {
                                        "Hidden by the type filters; click to select it"
                                    } else {
                                        "Select it for the variables panel"
                                    })
                                    .clicked();
                            if clicked {
                                action = Some(Action::Pick(atom.clone()));
                            }
                        });
                        if let Some([up, down]) = entry.moves {
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let moves = [
                                        (down, "⏷", MoveTo::Down, "Move down: drawn under"),
                                        (up, "⏶", MoveTo::Up, "Move up: drawn over"),
                                    ];
                                    for (enabled, arrow, to, help) in moves {
                                        if ui
                                            .add_enabled(enabled, egui::Button::new(arrow).small())
                                            .on_hover_text(help)
                                            .clicked()
                                        {
                                            action = Some(Action::Move(atom.clone(), to));
                                        }
                                    }
                                },
                            );
                        }
                    });
                    if !entry.vars.is_empty() {
                        egui::Grid::new(("tile inspector vars", atom.index))
                            .num_columns(3)
                            .striped(true)
                            .show(ui, |ui| {
                                for row in &entry.vars {
                                    let change = self.var_row(ui, atom.index, row, escape);
                                    if let Some(change) = change {
                                        action = Some(Action::Change(
                                            atom.clone(),
                                            row.name.clone(),
                                            change,
                                        ));
                                    }
                                    ui.end_row();
                                    if !env.access.is_access_var(&row.name) {
                                        continue;
                                    }
                                    let Some(ids) = access_view::ids_of(&row.value) else {
                                        continue;
                                    };
                                    ui.label("");
                                    let key = (atom.index, row.name.clone());
                                    let search = self.access_search.entry(key).or_default();
                                    let edit = ui
                                        .vertical(|ui| {
                                            access_view::show(ui, env, &ids, search, row.read_only)
                                        })
                                        .inner;
                                    match edit {
                                        Some(AccessEdit::Set(value)) => {
                                            action = Some(Action::Change(
                                                atom.clone(),
                                                row.name.clone(),
                                                VarChange::Set(value),
                                            ));
                                        }
                                        Some(AccessEdit::Definition(file, line)) => {
                                            output.definition = Some((file, line));
                                        }
                                        None => {}
                                    }
                                    ui.end_row();
                                }
                            });
                    }
                    ui.separator();
                }
            });
        self.entries = shown;

        let Some(action) = action else {
            return output;
        };
        let Some(tab) = workspace
            .views_of(map)
            .first()
            .copied()
            .and_then(|view| workspace.tab_mut(view))
        else {
            return output;
        };
        let tab = MapTab::from(tab);
        match action {
            Action::Pick(atom) => output.picked = Some(atom),
            Action::Move(atom, to) => {
                tab.view.tools.end_stroke(tab.doc);
                let name = match to {
                    MoveTo::Up => "Move Up",
                    _ => "Move Down",
                };
                let result = edit_atom(tab.doc, &atom, name, false, |p, i| move_atom(p, i, to));
                output.error = edit_error(result);
            }
            Action::Change(atom, name, change) => {
                let new = change_var(&env.env, &atom.prefab, &name, change);
                if new != atom.prefab {
                    tab.view.tools.end_stroke(tab.doc);
                    let result = edit_instance(tab.doc, &atom, new, "Edit Variable");
                    output.error = result.err().map(|error| format!("Edit failed: {error}"));
                }
            }
        }
        output
    }

    /// One var of an atom: its name, its value (typed in), and a button that resets it. Returns
    /// the change made, if any.
    fn var_row(
        &mut self,
        ui: &mut egui::Ui,
        index: usize,
        row: &VarRow,
        escape: bool,
    ) -> Option<VarChange> {
        let mut name = RichText::new(&row.name);
        if row.modified {
            name = name.color(MODIFIED);
        }
        ui.label(name);
        let key = (index, row.name.clone());
        // A text var holding text is typed without quotes (the variables panel can type it as
        // written).
        let shown = (var_input(row) == Some(VarInput::Text(true)))
            .then(|| text_of(&row.value))
            .flatten();
        let as_text = shown.is_some();
        let shown = shown.unwrap_or_else(|| row.value.clone());
        let mut text = match &self.editing {
            Some((editing, text)) if *editing == key => text.clone(),
            _ => shown.clone(),
        };
        let response = ui.add(
            egui::TextEdit::singleline(&mut text)
                .id(ui.make_persistent_id(("tile var", index, &row.name)))
                .font(egui::TextStyle::Monospace)
                .interactive(!row.read_only)
                .desired_width(ui.available_width() - ui.spacing().interact_size.y * 1.5),
        );
        let mut change = None;
        if response.has_focus() {
            self.editing = Some((key.clone(), text.clone()));
        }
        if response.lost_focus() {
            self.editing = None;
            if !escape && text != shown {
                let value = if as_text {
                    Ok(text_value(&text))
                } else {
                    parse_var_text(&text)
                };
                match value {
                    Ok(value) => {
                        self.error = None;
                        change = Some(VarChange::Set(value));
                    }
                    Err(error) => {
                        self.error = Some(format!("{}: {} ({text})", row.name, error.message));
                    }
                }
            }
        }
        if ui
            .add_enabled(!row.read_only, egui::Button::new("↺").small())
            .on_hover_text(format!("Reset to the type's value: {}", row.default))
            .clicked()
        {
            change = Some(VarChange::Reset);
        }
        change
    }
}
