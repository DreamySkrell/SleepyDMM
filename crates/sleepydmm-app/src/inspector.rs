//! The right-hand panels, as StrongDMM's `cpprefabs` and `cpvareditor`: the prefabs of the
//! selected type in the open maps (the selected one is what tools place), and the variables of
//! the picked atom or the selected prefab, which can be edited.
//!
//! Variables are edited in one of two modes. Instance mode (after a Pick) changes that one atom;
//! prefab mode changes every copy of the prefab on the current map, or, if it has none, just makes
//! the new prefab and selects it. Either way it is one undo step, and the new prefab is selected.
//!
//! Some vars have an input beside their text box (`var_inputs`).

mod var_inputs;

use eframe::egui::{self, Color32, Key, Rect, RichText, pos2, vec2};
use sleepydmm_core::inspect::{
    PrefabUse, TypePrefabs, VarLine, VarListing, VarRow, prefab_vars, type_prefabs, var_lines,
};
use sleepydmm_core::map::{Constant, GridMap, Prefab, format_prefab, format_value};
use sleepydmm_core::prefabs::{delete_prefab, dir_variants, icon_state_variants};
use sleepydmm_core::search::{AtomQuery, Query, TypeMatch, VarQuery};
use sleepydmm_core::tools::AtomRef;
use sleepydmm_core::var_edit::{VarChange, change_var, edit_instance, edit_prefab, parse_var_text};
use sleepydmm_core::var_input::{VarInput, text_of, text_value, turned, var_input};
use sleepydmm_core::workspace::{DocId, Workspace};

use std::path::PathBuf;

use self::var_inputs::{InputEvents, Live};
use crate::access_view::{self, AccessEdit};
use crate::env_state::EnvState;
use crate::map_tab::{MapTab, MapView, edit_error};
use crate::settings::VarsView;
use crate::tree::ABSTRACT_HINT;

/// Prefab icon size at text scale 1.
const ICON: f32 = 16.0;
/// Share of the variables list's width the name column starts with.
const NAME_FRACTION: f32 = 0.5;
/// Names of vars that differ from their type's value, as StrongDMM's green.
const MODIFIED: Color32 = Color32::from_rgb(110, 220, 110);

/// What the variables panel edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// The picked atom.
    Instance,
    /// Every copy of the selected prefab on the current map.
    Prefab,
}

/// What the prefabs list was worked out from: the type, the open tabs (id and map revision),
/// the current tab and the extra prefabs.
#[derive(Debug, Clone, PartialEq)]
struct PrefabsKey {
    path: String,
    maps: Vec<(DocId, u64)>,
    current: Option<DocId>,
    extras: usize,
}

/// A line of the prefabs list.
enum PrefabLine<'a> {
    /// The new prefab being made.
    Staged(&'a Prefab),
    /// A prefab, and whether it is on the current map.
    Used(&'a PrefabUse, bool),
    /// Between the current map's prefabs and the others.
    Separator,
}

/// What was chosen in the prefabs list.
enum PrefabAction {
    Select(Prefab),
    New(Prefab),
    Delete(Prefab),
    IconStates(Prefab),
    Dirs(Prefab),
    CopyType(String),
    Search(Query),
    ReplaceBase(String),
}

/// The right-click menu of a prefab, as StrongDMM's.
/// A prefabs list line: `first` (the type), and below it the prefab's vars, smaller and greyed.
fn prefab_text(ui: &egui::Ui, first: RichText, prefab: &Prefab) -> egui::WidgetText {
    let mut job = egui::text::LayoutJob::default();
    let style = ui.style();
    let font = egui::FontSelection::Default;
    first.append_to(&mut job, style, font.clone(), egui::Align::Center);
    let vars: Vec<String> = prefab
        .vars
        .iter()
        .map(|(name, value)| format!("{name} = {}", format_value(value)))
        .collect();
    RichText::new(format!("\n{}", vars.join("; ")))
        .small()
        .weak()
        .append_to(&mut job, style, font, egui::Align::Center);
    job.into()
}

fn prefab_menu(ui: &mut egui::Ui, prefab: &Prefab) -> Option<PrefabAction> {
    let mut action = None;
    let mut item = |ui: &mut egui::Ui, label: &str, hover: &str, chosen: PrefabAction| {
        if ui.button(label).on_hover_text(hover).clicked() {
            action = Some(chosen);
            ui.close();
        }
    };
    item(
        ui,
        "Search by Type",
        "Find every atom of this type on the current map",
        PrefabAction::Search(Query::of_type(prefab.path.clone())),
    );
    item(
        ui,
        "Search by Prefab",
        "Find every copy of this prefab on the current map",
        PrefabAction::Search(Query::Prefab(prefab.clone())),
    );
    item(
        ui,
        "Replace Base Type...",
        "Move atoms of this type, or a parent of it, to another type's subpaths",
        PrefabAction::ReplaceBase(prefab.path.clone()),
    );
    ui.separator();
    item(
        ui,
        "New",
        "Start a new prefab from this one: editing its vars makes it, and leaves the map alone",
        PrefabAction::New(prefab.clone()),
    );
    item(
        ui,
        "Delete",
        "Delete every copy on the current map",
        PrefabAction::Delete(prefab.clone()),
    );
    ui.separator();
    item(
        ui,
        "Generate Icon States",
        "Add a prefab for each state of its icon",
        PrefabAction::IconStates(prefab.clone()),
    );
    item(
        ui,
        "Generate Directions",
        "Add a prefab for each direction of its icon state",
        PrefabAction::Dirs(prefab.clone()),
    );
    ui.separator();
    item(
        ui,
        "Copy Type",
        "Copy its type path",
        PrefabAction::CopyType(prefab.path.clone()),
    );
    action
}

pub struct Inspector {
    /// A search asked for from the prefabs menu or a var's menu, for the app to run.
    pub search: Option<Query>,
    /// A type to open Replace Base Type on, asked for from the prefabs menu.
    pub replace_base: Option<String>,
    /// A file and line to open in VS Code (an access list's Go to).
    pub definition: Option<(PathBuf, u32)>,
    /// The access var whose list is shown above the vars, and its search box's text.
    access_open: Option<String>,
    access_search: String,
    prefabs: Option<(PrefabsKey, TypePrefabs)>,
    pub selected_prefab: Option<Prefab>,
    /// Prefabs made in this session that may not be on any map (edited in prefab mode), so the
    /// prefabs list still shows them. Forgotten with the environment.
    extra_prefabs: Vec<Prefab>,
    /// A copy of a prefab made with "New": prefab-mode edits to it make a new prefab instead of
    /// changing the copies on the map (StrongDMM's staged prefab).
    staged: Option<Prefab>,
    /// The picked atom and the id of the tab it is on.
    instance: Option<(DocId, AtomRef)>,
    mode: Mode,
    /// Var rows of the prefab shown, by its text form.
    vars: Option<(String, Vec<VarRow>)>,
    /// The var whose value is being typed, and the text so far.
    editing: Option<(String, String)>,
    /// Text vars typed as written (in quotes) rather than as text.
    raw_text: Vec<String>,
    /// Why the last typed value wasn't taken.
    error: Option<String>,
    /// A pixel offset being dragged or a colour being picked.
    live: Option<Live>,
    /// Vars set on the instance or prefab listed after the pinned ones, in a section of their own.
    modified_first: bool,
    /// Vars not set on the instance or prefab left out (pinned ones are listed anyway).
    hide_unmodified: bool,
    /// Pinned vars listed first, in a section of their own.
    pins_first: bool,
    /// Also list `tmp`, `const` and `static` vars (StrongDMM hides them by default too).
    show_tmp: bool,
    /// Group vars by the type that declares them.
    by_type: bool,
    /// Show the pin toggles (StrongDMM shows them by default).
    show_pins: bool,
    /// Vars listed first.
    pins: Vec<String>,
    name_filter: String,
    type_filter: String,
    /// Share of the variables list's width taken by the name column; the user drags the divider.
    name_fraction: f32,
}

impl Default for Inspector {
    fn default() -> Inspector {
        Inspector {
            search: None,
            replace_base: None,
            definition: None,
            access_open: None,
            access_search: String::new(),
            prefabs: None,
            selected_prefab: None,
            extra_prefabs: Vec::new(),
            staged: None,
            instance: None,
            mode: Mode::Prefab,
            vars: None,
            editing: None,
            raw_text: Vec::new(),
            error: None,
            live: None,
            modified_first: false,
            hide_unmodified: false,
            pins_first: true,
            show_tmp: false,
            by_type: false,
            show_pins: true,
            pins: Vec::new(),
            name_filter: String::new(),
            type_filter: String::new(),
            name_fraction: NAME_FRACTION,
        }
    }
}

impl Inspector {
    /// Forgets everything (another environment was loaded) but the view options and pins.
    pub fn reset(&mut self) {
        let view = self.vars_view();
        *self = Inspector::default();
        self.set_vars_view(view);
    }

    /// The view options and pins, to save.
    pub fn vars_view(&self) -> VarsView {
        VarsView {
            modified_first: self.modified_first,
            hide_unmodified: self.hide_unmodified,
            pins_first: self.pins_first,
            show_tmp: self.show_tmp,
            by_type: self.by_type,
            show_pins: self.show_pins,
            pins: self.pins.clone(),
            name_fraction: self.name_fraction,
        }
    }

    pub fn set_vars_view(&mut self, view: VarsView) {
        self.modified_first = view.modified_first;
        self.hide_unmodified = view.hide_unmodified;
        self.pins_first = view.pins_first;
        self.show_tmp = view.show_tmp;
        self.by_type = view.by_type;
        self.show_pins = view.show_pins;
        self.pins = view.pins;
        self.name_fraction = view.name_fraction.clamp(0.1, 0.9);
    }

    /// Puts the variables panel's column divider back in the middle.
    pub fn reset_layout(&mut self) {
        self.name_fraction = NAME_FRACTION;
    }

    /// Edits the atom Pick picked on the tab `tab` (instance mode), selecting its prefab.
    pub fn pick(&mut self, map: DocId, atom: AtomRef) {
        self.selected_prefab = Some(atom.prefab.clone());
        self.staged = None;
        self.instance = Some((map, atom));
        self.mode = Mode::Instance;
        self.editing = None;
        self.error = None;
    }

    /// Selects a prefab to place and edit (prefab mode).
    fn select_prefab(&mut self, prefab: Prefab) {
        self.selected_prefab = Some(prefab);
        self.staged = None;
        self.instance = None;
        self.mode = Mode::Prefab;
        self.editing = None;
        self.error = None;
    }

    /// The atom picked on `map` whose vars are shown (instance mode), if there is one.
    pub fn picked_on(&self, map: DocId) -> Option<&Prefab> {
        match (&self.instance, self.mode) {
            (Some((id, atom)), Mode::Instance) if *id == map => Some(&atom.prefab),
            _ => None,
        }
    }

    /// The status bar's dir control: turns the picked atom to `dir` (an undo step), or with none
    /// picked, selects the prefab to place turned. Unlike a `dir` edit of a prefab in the
    /// variables panel, that leaves the map's copies alone: the turned one is a prefab of its own.
    /// Returns an error to report, if the edit failed.
    pub fn turn(
        &mut self,
        env: &EnvState,
        workspace: &mut Workspace<MapView>,
        dir: i32,
    ) -> Option<String> {
        if let (Some((map, atom)), Mode::Instance) = (&self.instance, self.mode) {
            let (map, prefab) = (*map, atom.prefab.clone());
            let view = workspace.views_of(map).into_iter().next()?;
            let mut tab = workspace.tab_mut(view).map(MapTab::from);
            let change = VarChange::Set(Constant::Float(dir as f32));
            return self.apply(env, tab.as_mut(), &prefab, "dir", change);
        }
        let prefab = self.selected_prefab.as_ref()?;
        let new = turned(&env.env, prefab, dir);
        if new != *prefab {
            self.add_extras([new.clone()]);
            self.select_prefab(new);
        }
        None
    }

    /// Follows the picked atom through edits to its tile. If it is gone, or its map isn't the
    /// current one, the panel goes back to prefab mode, as StrongDMM's `Sync`.
    pub fn sync(&mut self, current: Option<&MapTab>) {
        let Some((id, atom)) = &self.instance else {
            return;
        };
        let found = current
            .filter(|tab| tab.map == *id)
            .and_then(|tab| atom.find_again(tab.doc.map()));
        match found {
            Some(atom) => self.instance = Some((*id, atom)),
            None => {
                self.instance = None;
                self.mode = Mode::Prefab;
            }
        }
    }

    /// The prefab whose vars are shown.
    fn shown_prefab(&self) -> Option<&Prefab> {
        match (&self.instance, self.mode) {
            (Some((_, atom)), Mode::Instance) => Some(&atom.prefab),
            _ => self.selected_prefab.as_ref(),
        }
    }

    /// The prefabs panel. Returns an error to report, if an edit from its menu failed.
    pub fn show_prefabs(
        &mut self,
        ui: &mut egui::Ui,
        env: &mut EnvState,
        workspace: &mut Workspace<MapView>,
        selected_type: Option<&str>,
        scale: f32,
    ) -> Option<String> {
        let Some(path) = selected_type else {
            self.selected_prefab = None;
            ui.weak("Select a type in the environment tree.");
            return None;
        };
        if self
            .selected_prefab
            .as_ref()
            .is_none_or(|prefab| prefab.path != path)
        {
            self.select_prefab(Prefab::from_path(path));
        }
        if env.env.is_abstract(path) {
            ui.colored_label(ui.visuals().warn_fg_color, ABSTRACT_HINT);
        }
        let current = workspace.current().map(|(view, _)| view.doc);
        let key = PrefabsKey {
            path: path.to_owned(),
            maps: workspace
                .docs()
                .map(|(id, doc)| (id, doc.revision()))
                .collect(),
            current,
            extras: self.extra_prefabs.len(),
        };
        let stale = self.prefabs.as_ref().is_none_or(|(k, _)| *k != key);
        // Counting goes through every tile, so not on every frame of a stroke.
        let stroke = workspace.views().any(|view| view.state.tools.is_active())
            || workspace.docs().any(|(_, doc)| doc.is_editing());
        let type_changed = self.prefabs.as_ref().is_none_or(|(k, _)| k.path != path);
        if stale && (!stroke || type_changed) {
            let maps: Vec<&GridMap> = workspace.docs().map(|(_, doc)| doc.map()).collect();
            let current = workspace.docs().position(|(id, _)| Some(id) == current);
            let found = type_prefabs(&maps, current, path, &self.extra_prefabs);
            self.prefabs = Some((key, found));
        }
        let (_, found) = self.prefabs.clone()?;
        // A new prefab being made, the current map's prefabs, a line, then the rest.
        let mut lines: Vec<PrefabLine> = Vec::new();
        if let Some(staged) = &self.staged {
            lines.push(PrefabLine::Staged(staged));
        }
        lines.extend(found.here.iter().map(|p| PrefabLine::Used(p, true)));
        if !found.elsewhere.is_empty() {
            lines.push(PrefabLine::Separator);
            lines.extend(found.elsewhere.iter().map(|p| PrefabLine::Used(p, false)));
        }
        let icon = ICON * scale;
        // Two lines each: the type, then its vars (rows in `show_rows` are all one height).
        let text_height = ui.text_style_height(&egui::TextStyle::Body)
            + ui.text_style_height(&egui::TextStyle::Small)
            + ui.spacing().button_padding.y * 2.0;
        let row_height = ui
            .spacing()
            .interact_size
            .y
            .max(icon + 2.0)
            .max(text_height);
        let mut action = None;
        egui::ScrollArea::both()
            .id_salt("prefabs")
            .auto_shrink(false)
            .show_rows(ui, row_height, lines.len(), |ui, range| {
                for line in &lines[range] {
                    let (prefab, text, hover, selected) = match line {
                        PrefabLine::Separator => {
                            ui.add_sized(
                                vec2(ui.available_width(), row_height),
                                egui::Separator::default(),
                            )
                            .on_hover_text("Below: prefabs not on the current map");
                            continue;
                        }
                        PrefabLine::Staged(prefab) => (
                            *prefab,
                            prefab_text(
                                ui,
                                RichText::new(format!("[new] {}", prefab.path)).italics(),
                                prefab,
                            ),
                            "A new prefab: edit its vars to make it".to_owned(),
                            true,
                        ),
                        PrefabLine::Used(used, here) => {
                            let (count, hover) = if *here {
                                (
                                    used.here,
                                    format!(
                                        "{} on this map, {} in all open maps",
                                        used.here, used.total
                                    ),
                                )
                            } else if used.total > 0 {
                                (used.total, format!("{} on other open maps", used.total))
                            } else {
                                (0, "Not on any open map".to_owned())
                            };
                            let mut first =
                                RichText::new(format!("{}  ×{count}", used.prefab.path));
                            if !here {
                                first = first.weak();
                            }
                            let text = prefab_text(ui, first, &used.prefab);
                            let selected = self.staged.is_none()
                                && self.selected_prefab.as_ref() == Some(&used.prefab);
                            (&used.prefab, text, hover, selected)
                        }
                    };
                    ui.horizontal(|ui| {
                        let look = env.looks.look(&env.env, prefab);
                        match env.icon_of(ui.ctx(), look, icon) {
                            Some(image) => {
                                ui.add(image);
                            }
                            None => ui.add_space(icon),
                        }
                        let response = ui.selectable_label(selected, text).on_hover_text(hover);
                        if response.clicked() {
                            action = Some(PrefabAction::Select(prefab.clone()));
                        }
                        response.context_menu(|ui| {
                            if let Some(chosen) = prefab_menu(ui, prefab) {
                                action = Some(chosen);
                            }
                        });
                    });
                }
            });
        let action = action?;
        let mut tab = workspace.focused_mut().map(MapTab::from);
        self.prefab_action(ui.ctx(), env, tab.as_mut(), action)
    }

    /// Does what was chosen in the prefabs list. Returns an error to report, if an edit failed.
    fn prefab_action(
        &mut self,
        ctx: &egui::Context,
        env: &mut EnvState,
        tab: Option<&mut MapTab<'_>>,
        action: PrefabAction,
    ) -> Option<String> {
        match action {
            PrefabAction::Select(prefab) => self.select_prefab(prefab),
            PrefabAction::New(prefab) => {
                self.select_prefab(prefab.clone());
                self.staged = Some(prefab);
            }
            PrefabAction::Delete(prefab) => {
                self.extra_prefabs.retain(|p| *p != prefab);
                if self.selected_prefab.as_ref() == Some(&prefab) {
                    self.select_prefab(Prefab::from_path(&prefab.path));
                }
                if let Some(tab) = tab {
                    tab.view.tools.end_stroke(tab.doc);
                    let tx = delete_prefab(tab.doc.map(), &prefab, &env.defaults);
                    if !tx.is_empty() {
                        let result = tab.doc.apply("Delete Instances", tx);
                        return edit_error(result);
                    }
                }
            }
            PrefabAction::IconStates(prefab) => {
                let vars = env.env.render_vars(&prefab);
                let states = vars
                    .icon
                    .as_deref()
                    .and_then(|icon| env.looks.sprites_mut().icons().state_names(icon))
                    .unwrap_or_default();
                let made = icon_state_variants(&env.env, &prefab, &states);
                self.add_extras(made);
            }
            PrefabAction::Dirs(prefab) => {
                let dirs = env.dir_count(&prefab);
                let made = dir_variants(&env.env, &prefab, dirs);
                self.add_extras(made);
            }
            PrefabAction::CopyType(path) => ctx.copy_text(path),
            PrefabAction::Search(query) => self.search = Some(query),
            PrefabAction::ReplaceBase(path) => self.replace_base = Some(path),
        }
        None
    }

    /// Lists prefabs made in the editor, unless they are plain types or listed already.
    fn add_extras(&mut self, prefabs: impl IntoIterator<Item = Prefab>) {
        for prefab in prefabs {
            if !prefab.vars.is_empty() && !self.extra_prefabs.contains(&prefab) {
                self.extra_prefabs.push(prefab);
            }
        }
    }

    /// The variables panel. Edits apply to the focused map of `workspace`. Returns an error to
    /// report, if an edit failed.
    pub fn show_vars(
        &mut self,
        ui: &mut egui::Ui,
        env: &mut EnvState,
        workspace: &mut Workspace<MapView>,
    ) -> Option<String> {
        ui.horizontal(|ui| {
            ui.strong("Variables");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.menu_button("Show", |ui| {
                    ui.checkbox(&mut self.pins_first, "Pins first")
                        .on_hover_text("List pinned vars first, in a section of their own");
                    ui.checkbox(&mut self.modified_first, "Modified first").on_hover_text(
                        "List vars set on the instance or prefab next, in a section of their own",
                    );
                    ui.checkbox(&mut self.hide_unmodified, "Hide unmodified")
                        .on_hover_text(
                            "Leave out vars not set on the instance or prefab (pinned ones stay)",
                        );
                    ui.checkbox(&mut self.by_type, "Types")
                        .on_hover_text("Group vars by the type that declares them");
                    ui.checkbox(&mut self.show_pins, "Pins")
                        .on_hover_text("Show the toggles that pin vars to the top");
                    ui.checkbox(&mut self.show_tmp, "tmp, const and static")
                        .on_hover_text("Also list vars declared tmp, const or static");
                });
            });
        });
        ui.separator();
        let Some(prefab) = self.shown_prefab().cloned() else {
            self.end_live(workspace);
            ui.weak("Select a type or prefab, or pick an atom.");
            return None;
        };

        ui.horizontal(|ui| {
            let has_instance = self.instance.is_some();
            ui.add_enabled_ui(has_instance, |ui| {
                if ui
                    .selectable_label(self.mode == Mode::Instance, "Instance")
                    .on_hover_text("Edit the picked atom only")
                    .on_disabled_hover_text("Pick an atom to edit it alone")
                    .clicked()
                {
                    self.mode = Mode::Instance;
                }
            });
            if ui
                .selectable_label(self.mode == Mode::Prefab, "Prefab")
                .on_hover_text("Edit every copy of this prefab on the current map")
                .clicked()
            {
                self.mode = Mode::Prefab;
            }
            if let (Mode::Instance, Some((_, atom)), Some(mut tab)) = (
                self.mode,
                &self.instance,
                workspace.focused_mut().map(MapTab::from),
            ) && ui
                .button("Find")
                .on_hover_text("Show the picked atom on the map")
                .clicked()
            {
                tab.focus(atom.coord);
            }
            ui.add(
                egui::TextEdit::singleline(&mut self.name_filter)
                    .hint_text(if self.by_type {
                        "Filter name"
                    } else {
                        "Filter"
                    })
                    .desired_width(f32::INFINITY),
            );
        });
        if self.by_type {
            ui.add(
                egui::TextEdit::singleline(&mut self.type_filter)
                    .hint_text("Filter type")
                    .desired_width(f32::INFINITY),
            );
        }
        // The prefab shown changed: start over.
        let key = prefab.to_string();
        if self.vars.as_ref().is_none_or(|(k, _)| *k != key) {
            self.vars = Some((key, prefab_vars(&env.env, &prefab)));
            self.editing = None;
        }
        let rows = self
            .vars
            .as_ref()
            .map(|(_, rows)| rows.clone())
            .unwrap_or_default();
        ui.label(RichText::new(format_prefab(&prefab)).monospace());
        if env.env.find(&prefab.path).is_none() {
            ui.colored_label(ui.visuals().warn_fg_color, "Type not in the environment");
        }
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        let access_change = self.access_list(ui, env, &rows);
        let lines = var_lines(
            &rows,
            &VarListing {
                pins_first: self.pins_first,
                modified_first: self.modified_first,
                hide_unmodified: self.hide_unmodified,
                show_tmp: self.show_tmp,
                by_type: self.by_type,
                pins: &self.pins,
                name_filter: &self.name_filter,
                type_filter: &self.type_filter,
            },
        );

        // Two columns split at a fixed share of the width, so filtering doesn't move them; the
        // divider between them can be dragged.
        let list = ui.available_rect_before_wrap();
        let split = list.left() + list.width() * self.name_fraction;
        let row_height = ui.spacing().interact_size.y;
        let pad = ui.spacing().item_spacing.x;
        let stripe = ui.visuals().faint_bg_color;
        let escape = ui.input(|i| i.key_pressed(Key::Escape));
        let mut typed = None;
        let mut reset = None;
        let mut toggle_pin = None;
        let mut search_var = None;
        let mut toggle_access = None;
        let dir_count = env.dir_count(&prefab);
        let mut events = InputEvents::default();
        // Lines are a row high, but for the breaks between sections.
        let height = |line: &VarLine| match line {
            VarLine::Break { big: false } => row_height * 0.5,
            VarLine::Break { big: true } => row_height * 1.25,
            _ => row_height,
        };
        let tops: Vec<f32> = lines
            .iter()
            .scan(0.0, |y, line| {
                let top = *y;
                *y += height(line);
                Some(top)
            })
            .collect();
        let total = lines
            .last()
            .map_or(0.0, |last| tops[lines.len() - 1] + height(last));
        egui::ScrollArea::vertical()
            .id_salt("vars")
            .auto_shrink(false)
            .show_viewport(ui, |ui, viewport| {
                let (full, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), total), egui::Sense::hover());
                for (i, line) in lines.iter().enumerate() {
                    let (top, line_height) = (tops[i], height(line));
                    if top + line_height < viewport.min.y || top > viewport.max.y {
                        continue;
                    }
                    let rect = Rect::from_min_size(
                        full.min + vec2(0.0, top),
                        vec2(full.width(), line_height),
                    );
                    let title = match line {
                        VarLine::Section(title) => {
                            Some(RichText::new(title).strong().color(Color32::GOLD))
                        }
                        VarLine::Header(title) => Some(RichText::new(title).color(Color32::GOLD)),
                        _ => None,
                    };
                    if let Some(title) = title {
                        cell(ui, rect.shrink2(vec2(pad, 0.0)), title);
                        continue;
                    }
                    if matches!(line, VarLine::Break { .. }) {
                        continue;
                    }
                    if i % 2 == 1 {
                        ui.painter().rect_filled(rect, 0.0, stripe);
                    }
                    // `None` for a pinned var the prefab lacks.
                    let (var, row) = match line {
                        VarLine::Section(_) | VarLine::Break { .. } | VarLine::Header(_) => {
                            continue;
                        }
                        VarLine::Row(index) => (&rows[*index].name, Some(&rows[*index])),
                        VarLine::Missing(name) => (name, None),
                    };
                    let mut name_left = rect.left() + pad;
                    if self.show_pins {
                        let size = row_height;
                        let pin_rect =
                            Rect::from_min_size(pos2(name_left, rect.top()), vec2(size, size));
                        let pinned = self.pins.contains(var);
                        if ui
                            .put(pin_rect, egui::RadioButton::new(pinned, ""))
                            .on_hover_text(if pinned { "Unpin" } else { "Pin to the top" })
                            .clicked()
                        {
                            toggle_pin = Some(var.clone());
                        }
                        name_left += size;
                    }
                    let name_rect = Rect::from_min_max(
                        pos2(name_left, rect.top()),
                        pos2(split - pad, rect.bottom()),
                    );
                    let Some(row) = row else {
                        cell(ui, name_rect, RichText::new(var).weak());
                        let value_rect = Rect::from_min_max(
                            pos2(split + pad, rect.top()),
                            pos2(rect.right() - pad, rect.bottom()),
                        );
                        cell(ui, value_rect, RichText::new("not on this type").weak());
                        continue;
                    };
                    let mut name = RichText::new(&row.name);
                    if row.modified {
                        name = name.color(MODIFIED);
                    } else if !row.instance && !row.type_sets {
                        name = name.weak();
                    }
                    if row.instance {
                        name = name.strong();
                    }
                    cell(ui, name_rect, name);
                    // Over the label, which would otherwise take the click to select its text.
                    ui.interact(
                        name_rect,
                        ui.make_persistent_id(("var-name", &row.name)),
                        egui::Sense::click(),
                    )
                    .on_hover_text(&row.name)
                    .context_menu(|ui| {
                        if ui
                            .button("Search for This Var")
                            .on_hover_text("Find atoms of any type with this value in this var")
                            .clicked()
                        {
                            search_var = Some(row.name.clone());
                            ui.close();
                        }
                    });

                    let mut value_right = rect.right() - pad;
                    let input = var_input(row);
                    if row.instance && !row.read_only {
                        let button_rect = Rect::from_min_max(
                            pos2(value_right - row_height, rect.top()),
                            pos2(value_right, rect.bottom()),
                        );
                        if ui
                            .put(button_rect, egui::Button::new("↺").small())
                            .on_hover_text(format!("Reset to the type's value: {}", row.default))
                            .clicked()
                        {
                            reset = Some(row.name.clone());
                        }
                    }
                    // Vars with an input keep room for the reset button, so that the input
                    // doesn't move when an edit brings the button up.
                    if row.instance && !row.read_only || input.is_some() {
                        value_right -= row_height + pad / 2.0;
                    }
                    if let Some(input) = &input {
                        value_right -= var_inputs::show(
                            ui,
                            pos2(value_right, rect.top()),
                            row_height,
                            row,
                            input,
                            dir_count,
                            self.raw_text.contains(&row.name),
                            &mut events,
                        ) + pad / 2.0;
                    }
                    let access = env
                        .access
                        .is_access_var(&row.name)
                        .then(|| access_view::ids_of(&row.value))
                        .flatten();
                    if access.is_some() {
                        let button_rect = Rect::from_min_max(
                            pos2(value_right - row_height, rect.top()),
                            pos2(value_right, rect.bottom()),
                        );
                        let open = self.access_open.as_ref() == Some(&row.name);
                        if ui
                            .put(button_rect, egui::Button::new("🔑").small().selected(open))
                            .on_hover_text("Show the access list above, to edit it")
                            .clicked()
                        {
                            toggle_access = Some(row.name.clone());
                        }
                        value_right -= row_height + pad / 2.0;
                    }
                    let value_rect = Rect::from_min_max(
                        pos2(split + pad, rect.top()),
                        pos2(value_right, rect.bottom()),
                    );
                    // A text var is typed without quotes, unless it is set to be typed as written.
                    let shown = (input == Some(VarInput::Text(true))
                        && !self.raw_text.contains(&row.name))
                    .then(|| text_of(&row.value))
                    .flatten();
                    let as_text = shown.is_some();
                    let shown = shown.unwrap_or_else(|| row.value.clone());
                    let mut text = match &self.editing {
                        Some((name, text)) if *name == row.name => text.clone(),
                        _ => shown.clone(),
                    };
                    let mut edit = egui::TextEdit::singleline(&mut text)
                        .id(ui.make_persistent_id(("var", &row.name)))
                        .font(egui::TextStyle::Monospace)
                        .interactive(!row.read_only)
                        .desired_width(value_rect.width());
                    if !row.instance && !row.type_sets {
                        edit = edit.text_color(ui.visuals().weak_text_color());
                    }
                    let response = ui.put(value_rect, edit);
                    let response = if row.read_only {
                        response.on_hover_text("Declared const or static: a map can't set it")
                    } else if let Some(ids) = &access
                        && !response.has_focus()
                    {
                        response.on_hover_text(access_view::hover_text(&env.access, ids))
                    } else {
                        response
                    };
                    if response.has_focus() {
                        self.editing = Some((row.name.clone(), text.clone()));
                    }
                    if response.lost_focus() {
                        self.editing = None;
                        if !escape && text != shown {
                            typed = Some((row.name.clone(), text, as_text));
                        }
                    }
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

        if let Some(name) = search_var {
            self.search = Some(Query::Atoms(AtomQuery {
                path: String::new(),
                types: TypeMatch::Exact,
                var: Some(VarQuery::same_as(&env.env, &prefab, &name)),
            }));
        }
        if let Some(name) = events.raw_toggle.take() {
            match self.raw_text.iter().position(|raw| *raw == name) {
                Some(index) => {
                    self.raw_text.remove(index);
                }
                None => self.raw_text.push(name),
            }
        }
        if let Some(name) = toggle_access {
            self.access_search.clear();
            self.access_open = match &self.access_open {
                Some(open) if *open == name => None,
                _ => Some(name),
            };
        }
        if let Some(name) = toggle_pin {
            match self.pins.iter().position(|pin| *pin == name) {
                Some(index) => {
                    self.pins.remove(index);
                }
                None => {
                    self.pins.push(name);
                    self.pins.sort();
                }
            }
        }
        let live_error = self.run_live(ui, env, workspace, &prefab, &mut events);
        let change = if let Some(change) = access_change {
            Some(change)
        } else if let Some(name) = reset {
            Some((name, VarChange::Reset))
        } else if let Some((name, text, as_text)) = typed {
            let value = if as_text {
                Ok(text_value(&text))
            } else {
                parse_var_text(&text)
            };
            match value {
                Ok(value) => Some((name, VarChange::Set(value))),
                Err(error) => {
                    self.error = Some(format!("{name}: {} ({text})", error.message));
                    None
                }
            }
        } else {
            events
                .dir
                .take()
                .map(|(name, dir)| (name, VarChange::Set(Constant::Float(dir as f32))))
        };
        let Some((name, change)) = change else {
            return live_error;
        };
        self.error = None;
        let mut tab = workspace.focused_mut().map(MapTab::from);
        self.apply(env, tab.as_mut(), &prefab, &name, change)
            .or(live_error)
    }

    /// The access list opened with a var's 🔑 button, if the prefab shown has that var. Returns
    /// the change made to it, if any.
    fn access_list(
        &mut self,
        ui: &mut egui::Ui,
        env: &EnvState,
        rows: &[VarRow],
    ) -> Option<(String, VarChange)> {
        let name = self.access_open.clone()?;
        let row = rows.iter().find(|row| row.name == name);
        let Some((row, ids)) = row.and_then(|row| Some((row, access_view::ids_of(&row.value)?)))
        else {
            self.access_open = None;
            return None;
        };
        let mut change = None;
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.strong(&name);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("×").on_hover_text("Close").clicked() {
                        self.access_open = None;
                    }
                });
            });
            egui::ScrollArea::vertical()
                .id_salt("access list")
                .max_height(ui.available_height() / 2.0)
                .show(ui, |ui| {
                    match access_view::show(ui, env, &ids, &mut self.access_search, row.read_only) {
                        Some(AccessEdit::Set(value)) => {
                            change = Some((name.clone(), VarChange::Set(value)));
                        }
                        Some(AccessEdit::Definition(file, line)) => {
                            self.definition = Some((file, line));
                        }
                        None => {}
                    }
                });
        });
        change
    }

    /// Makes `change` to the var `name` of `prefab` (the one shown), in the current mode.
    fn apply(
        &mut self,
        env: &EnvState,
        tab: Option<&mut MapTab<'_>>,
        prefab: &Prefab,
        name: &str,
        change: VarChange,
    ) -> Option<String> {
        let new = change_var(&env.env, prefab, name, change);
        if new == *prefab {
            return None;
        }
        match (self.mode, &self.instance, tab) {
            (Mode::Instance, Some((id, atom)), Some(tab)) if tab.map == *id => {
                tab.view.tools.end_stroke(tab.doc);
                match edit_instance(tab.doc, atom, new.clone(), "Edit Variable") {
                    Ok(Some((atom, _))) => {
                        self.instance = Some((*id, atom));
                        self.selected_prefab = Some(new);
                        None
                    }
                    // The atom has gone: nothing changed.
                    Ok(None) => {
                        self.instance = None;
                        self.mode = Mode::Prefab;
                        None
                    }
                    Err(error) => Some(format!("Edit failed: {error}")),
                }
            }
            (Mode::Instance, ..) => None,
            (Mode::Prefab, _, tab) => {
                if self.staged.take().is_some() {
                    // A new prefab: the map's copies of the one it came from stay.
                } else if let Some(tab) = tab {
                    tab.view.tools.end_stroke(tab.doc);
                    let result = edit_prefab(tab.doc, prefab, &new, "Replace Prefab");
                    if let Some(error) = edit_error(result) {
                        return Some(error);
                    }
                }
                self.add_extras([new.clone()]);
                self.selected_prefab = Some(new);
                None
            }
        }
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
