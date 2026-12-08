//! The Autodecals window: the pattern and colours, running it on the focused map's selection, and
//! what that would look like.

use eframe::egui;
use sleepydmm_core::autodecal::{self, Options, Outcome, Pattern, autodecal};
use sleepydmm_core::env::AutoDecals;
use sleepydmm_core::map::{Coord3, Prefab};
use sleepydmm_core::selection::Selection;
use sleepydmm_core::view::{AtomFilter, Visibility};
use sleepydmm_core::workspace::DocId;

use crate::env_state::EnvState;
use crate::map_tab::{MapTab, edit_error};

pub const NAME: &str = "Autodecals";
pub const HELP: &str = "Paint a pattern of corner floor decals over the selection";

const ICON: f32 = 16.0;
const LIST_HEIGHT: f32 = 220.0;

/// True if the codebase config has rules for the tool.
pub fn is_configured(env: &EnvState) -> bool {
    env.config
        .as_ref()
        .is_some_and(|config| config.autodecals.is_some())
}

/// The window. Its choices last until the environment is closed.
pub struct DecalWindow {
    open: bool,
    pattern: Pattern,
    /// The types of the two colours.
    colors: [Option<String>; 2],
    /// The colour a click in the list sets.
    slot: usize,
    filter: String,
    replace: bool,
    /// Door markings, and their colour.
    doors: bool,
    door_color: Option<String>,
    show_preview: bool,
    /// What can be picked; read from the codebase when first shown.
    choices: Option<Vec<String>>,
    door_choices: Option<Vec<String>>,
    preview: Option<Preview>,
    /// What the last run did.
    report: Option<Outcome>,
}

/// What a run would do, and what that was worked out from.
struct Preview {
    key: Key,
    tiles: Vec<(Coord3, Vec<Prefab>)>,
}

#[derive(PartialEq)]
struct Key {
    map: DocId,
    revision: u64,
    selection: Selection,
    visibility: u64,
    atom_filter: AtomFilter,
    options: Options,
}

impl Default for DecalWindow {
    fn default() -> DecalWindow {
        DecalWindow {
            open: false,
            pattern: Pattern::Borders,
            colors: [None, None],
            slot: 0,
            filter: String::new(),
            replace: true,
            doors: false,
            door_color: None,
            show_preview: true,
            choices: None,
            door_choices: None,
            preview: None,
            report: None,
        }
    }
}

impl DecalWindow {
    pub fn open(&mut self) {
        self.open = true;
    }

    /// The options, once every colour the pattern uses is picked.
    fn options(&self) -> Option<Options> {
        let first = self.colors[0].clone()?;
        let second = if self.pattern.two_colors() {
            self.colors[1].clone()?
        } else {
            String::new()
        };
        let doors = match self.doors {
            true => Some(self.door_color.clone()?),
            false => None,
        };
        Some(Options {
            pattern: self.pattern,
            colors: [first, second],
            replace: self.replace,
            doors,
        })
    }

    /// Works out what a run would do on `tab`, the focused view, for the map to show. It is only
    /// worked out again when something it depends on changes.
    pub fn update_preview(&mut self, tab: Option<MapTab>, env: &EnvState, visibility: &Visibility) {
        let rules = env
            .config
            .as_ref()
            .and_then(|config| config.autodecals.as_ref())
            .filter(|_| self.open && self.show_preview);
        let (Some(rules), Some(tab), Some(options)) = (rules, tab, self.options()) else {
            self.preview = None;
            return;
        };
        if !tab.can_act_on_selection(None) {
            self.preview = None;
            return;
        }
        // Not while a drag is shaping the selection or editing the map.
        if tab.view.tools.is_active() {
            return;
        }
        let key = Key {
            map: tab.map,
            revision: tab.doc.revision(),
            selection: tab.view.tools.selection().clone(),
            visibility: visibility.generation(),
            atom_filter: tab.view.atom_filter().clone(),
            options,
        };
        if self.preview.as_ref().is_some_and(|old| old.key == key) {
            return;
        }
        let outcome = autodecal(
            tab.doc.map(),
            &env.env,
            rules,
            &key.selection,
            visibility,
            &key.atom_filter,
            &key.options,
        );
        self.preview = outcome.ok().map(|outcome| Preview {
            key,
            tiles: outcome.tiles,
        });
    }

    /// The tiles to show as a run would leave them on the focused view, if it shows `map`.
    pub fn preview(&self, map: DocId) -> &[(Coord3, Vec<Prefab>)] {
        match &self.preview {
            Some(preview) if preview.key.map == map => &preview.tiles,
            _ => &[],
        }
    }

    /// Shows the window if it is open; it acts on `tab`, the focused one. Returns the error of a
    /// run that failed.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        mut tab: Option<MapTab>,
        env: &mut EnvState,
        visibility: &Visibility,
    ) -> Option<String> {
        if !self.open {
            return None;
        }
        let rules = env.config.as_ref()?.autodecals.clone()?;
        let mut open = true;
        let mut error = None;
        egui::Window::new(NAME)
            .open(&mut open)
            .resizable(false)
            .default_pos([360.0, 100.0])
            .show(ctx, |ui| {
                ui.set_width(320.0);
                ui.label(HELP);
                ui.separator();
                for pattern in Pattern::ALL {
                    ui.radio_value(&mut self.pattern, pattern, pattern.name());
                }
                ui.separator();
                self.color_options(ui, env, &rules);
                ui.separator();
                self.door_options(ui, env, &rules);
                ui.checkbox(&mut self.replace, "Replace existing corner decals")
                    .on_hover_text(
                        "On every selected tile, whatever the pattern puts there                          (and door markings, with those)",
                    );
                ui.checkbox(&mut self.show_preview, "Preview");
                ui.separator();
                let blocked = match &tab {
                    None => Some("Open a map first"),
                    Some(tab) if !tab.can_act_on_selection(None) => {
                        Some("Select several tiles first")
                    }
                    Some(_) if self.options().is_none() => Some("Pick the colours first"),
                    Some(_) => None,
                };
                if let Some(why) = blocked {
                    ui.weak(why);
                }
                let run = ui.add_enabled(blocked.is_none(), egui::Button::new("Run"));
                if run.clicked()
                    && let (Some(tab), Some(options)) = (tab.as_mut(), self.options())
                {
                    match run_on(tab, env, &rules, visibility, &options) {
                        Ok(outcome) => self.report = Some(outcome),
                        Err(failed) => error = Some(failed),
                    }
                }
                if let Some(report) = &self.report {
                    ui.separator();
                    ui.label(format!("Decals placed: {}", report.added));
                    if report.removed > 0 {
                        ui.label(format!("Decals replaced: {}", report.removed));
                    }
                    if report.hidden > 0 {
                        ui.label(format!("Left alone because hidden: {}", report.hidden));
                    }
                }
            });
        if !open {
            self.open = false;
            self.preview = None;
            self.report = None;
        }
        error
    }

    /// The picked colours and the list to pick them from.
    fn color_options(&mut self, ui: &mut egui::Ui, env: &mut EnvState, rules: &AutoDecals) {
        let two = self.pattern.two_colors();
        if !two {
            self.slot = 0;
        }
        ui.horizontal(|ui| {
            for (slot, title) in [(0, "A"), (1, "B")] {
                if slot == 1 && !two {
                    break;
                }
                let color = self.colors[slot].as_deref();
                if let Some(color) = color {
                    icon(ui, env, color);
                }
                let text = format!("{title}: {}", color.map_or("pick below", label));
                if ui.selectable_label(self.slot == slot, text).clicked() {
                    self.slot = slot;
                }
            }
            if two && ui.button("Swap").clicked() {
                self.colors.swap(0, 1);
            }
        });
        ui.add(
            egui::TextEdit::singleline(&mut self.filter)
                .hint_text("Filter colours")
                .desired_width(f32::INFINITY),
        );
        let choices = self
            .choices
            .get_or_insert_with(|| autodecal::colors(&env.env, rules));
        let filter = self.filter.trim();
        let shown: Vec<&String> = choices
            .iter()
            .filter(|path| label(path).contains(filter))
            .collect();
        let row_height = ui.spacing().interact_size.y.max(ICON + 2.0);
        let mut picked = None;
        egui::ScrollArea::vertical()
            .id_salt("decal colours")
            .max_height(LIST_HEIGHT)
            .auto_shrink([false, true])
            .show_rows(ui, row_height, shown.len(), |ui, rows| {
                for &path in &shown[rows] {
                    ui.horizontal(|ui| {
                        icon(ui, env, path);
                        let selected = self.colors[self.slot].as_ref() == Some(path);
                        if ui
                            .selectable_label(selected, label(path))
                            .on_hover_text(path)
                            .clicked()
                        {
                            picked = Some(path.clone());
                        }
                    });
                }
            });
        if choices.is_empty() {
            ui.weak("The codebase has no colours for it.");
        }
        if let Some(path) = picked {
            self.colors[self.slot] = Some(path);
            // On to the second colour while it has none.
            if two && self.slot == 0 && self.colors[1].is_none() {
                self.slot = 1;
            }
        }
    }
}

impl DecalWindow {
    /// The door markings checkbox and colour, if the config has door markings.
    fn door_options(&mut self, ui: &mut egui::Ui, env: &mut EnvState, rules: &AutoDecals) {
        let Some(doors) = &rules.doors else {
            return;
        };
        let choices = self
            .door_choices
            .get_or_insert_with(|| autodecal::door_colors(&env.env, rules));
        if choices.is_empty() {
            return;
        }
        if self.door_color.is_none() {
            let red = choices.iter().find(|color| *color == "red");
            self.door_color = red.or(choices.first()).cloned();
        }
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.doors, "Door markings").on_hover_text(
                "Hatching on the selected doors, outlines in front of them and along the walls                  beside them; corner decals keep off them",
            );
            if let Some(color) = &self.door_color {
                icon(ui, env, &format!("{}/{color}", doors.hatch));
            }
            let current = self.door_color.clone().unwrap_or_default();
            egui::ComboBox::from_id_salt("door marking colour")
                .selected_text(current)
                .show_ui(ui, |ui| {
                    for color in choices.iter() {
                        ui.selectable_value(&mut self.door_color, Some(color.clone()), color);
                    }
                });
        });
        ui.separator();
    }
}

/// Runs on the tab's selection as one undo step.
fn run_on(
    tab: &mut MapTab,
    env: &EnvState,
    rules: &AutoDecals,
    visibility: &Visibility,
    options: &Options,
) -> Result<Outcome, String> {
    tab.view.tools.end_stroke(tab.doc);
    let mut outcome = autodecal(
        tab.doc.map(),
        &env.env,
        rules,
        tab.view.tools.selection(),
        visibility,
        tab.view.atom_filter(),
        options,
    )
    .map_err(|error| error.to_string())?;
    let transaction = std::mem::take(&mut outcome.transaction);
    match edit_error(tab.doc.apply(NAME, transaction)) {
        Some(error) => Err(error),
        None => Ok(outcome),
    }
}

/// A colour's name: the last part of its path.
fn label(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

fn icon(ui: &mut egui::Ui, env: &mut EnvState, path: &str) {
    match env.type_icon(ui.ctx(), path, ICON) {
        Some(image) => {
            ui.add(image);
        }
        None => ui.add_space(ICON),
    }
}
